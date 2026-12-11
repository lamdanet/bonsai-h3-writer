//! Describe workspace: the model describes a video the way Claude watches one
//! ([`bh3::video_describe`]) - contact sheets of timed frames, one sheet a request in order, then
//! the description.
//!
//! - Left: the video (Choose or drop) with its shots, frames a second and frames per sheet,
//!   Describe / Stop / Start over with the progress.
//! - Middle: Sheets (what the model sees, the one being read marked), Notes (sheet by sheet, the
//!   answer being written) and Description (Copy, Open in Chat).
//! - Everything is saved per video (shared with `bh3 describe-video`): reopening a video shows it,
//!   and Describe goes on where it stopped.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::frames;
use bh3::gen::ThinkingMode;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, VideoInfo};
use bh3::video_describe::{self as vd, Ask, Prepared, Saved, Setup};
use eframe::egui::text::{LayoutJob, TextFormat};
use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, Ui};

use super::app::AppState;
use super::app::ToastKind;
use super::prompt_common;
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

type Slot<T> = Arc<Mutex<Option<T>>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Tab {
    #[default]
    Sheets,
    Notes,
    Description,
}

/// The request being answered.
struct Asking {
    id: JobId,
    ask: Ask,
    label: String,
    started: f64,
    live: String,
    /// The thinking so far.
    reasoning: String,
}

#[derive(Default)]
pub struct DescribeState {
    src: Option<PathBuf>,
    setup: Setup,
    info: Option<VideoInfo>,
    /// Reading the frames and making the sheets, on a thread.
    loading: Option<Slot<Result<(VideoInfo, Saved), String>>>,
    saved: Option<Saved>,
    error: Option<String>,
    /// Describe was clicked: requests follow each other until the description is done.
    running: bool,
    /// The next request being made (its sheet read), on a thread.
    preparing: Option<Slot<Result<Prepared, String>>>,
    asking: Option<Asking>,
    run_error: Option<String>,
    /// The request asked once more because its thinking used the whole limit (asked once only).
    retried: Option<Ask>,
    tab: Tab,
    /// Start over was clicked once: it waits for the second click.
    confirm_over: bool,
    /// `setup` was taken from the settings.
    setup_loaded: bool,
}

impl DescribeState {
    fn busy(&self) -> bool {
        self.running || self.loading.is_some() || self.preparing.is_some() || self.asking.is_some()
    }
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose: bool,
    choose_ffmpeg: bool,
    /// Make the sheets again with another setup.
    reload: bool,
    /// Frames a second or frames per sheet changed: remembered in the settings.
    setup_changed: bool,
    describe: bool,
    stop: bool,
    over: bool,
    /// Text to copy, and what it is ("Sheet 3's notes").
    copy: Option<(String, String)>,
    open_in_chat: bool,
    reveal: Option<PathBuf>,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    if !app.describe.setup_loaded {
        app.describe.setup = app.config.describe.unwrap_or_default();
        app.describe.setup_loaded = true;
    }
    // `BH3_DESCRIBE_VIDEO=<file>` (screenshots): open that video once.
    if app.describe.src.is_none() && app.describe.error.is_none() {
        if let Some(path) = std::env::var_os("BH3_DESCRIBE_VIDEO").map(PathBuf::from) {
            open(app, ctx, path, ffmpeg.as_deref(), true);
        }
    }
    let dropped = ctx.input(|i| video_panel::dropped_video(&i.raw.dropped_files));
    if let Some(path) = dropped {
        if !app.describe.busy() {
            open(app, ctx, path, ffmpeg.as_deref(), true);
        }
    }
    poll_loading(app);
    poll_preparing(app);
    drive(app, ctx);
    if app.describe.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    let mut acts = Acts::default();
    let blocked = prompt_common::bonsai_blocked(app);
    let now = app.time;
    let model = app.model_name();
    egui::SidePanel::left("describe-left")
        .resizable(true)
        .default_width(350.0)
        .width_range(320.0..=460.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("describe-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left(ui, &mut app.describe, ffmpeg.is_some(), blocked.as_deref(), now, model.mid(), &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.describe, now, model.mid(), &mut acts));
    apply(app, ctx, ffmpeg.as_deref(), acts);
}

fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, acts: Acts) {
    if acts.choose {
        let start = app.describe.src.clone();
        let picked =
            util::pick_file("Choose a video to describe", "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref());
        if let Some(path) = picked {
            open(app, ctx, path, ffmpeg, true);
        }
    }
    if acts.choose_ffmpeg {
        let start = app.config.ffmpeg_path.clone();
        if let Some(path) = util::pick_file("Choose ffmpeg.exe", "ffmpeg", &["exe"], start.as_deref()) {
            app.config.ffmpeg_path = Some(path);
            app.save_config();
        }
    }
    if acts.setup_changed {
        app.config.describe = Some(app.describe.setup);
        app.save_config();
    }
    if acts.reload {
        if let Some(path) = app.describe.src.clone() {
            open(app, ctx, path, ffmpeg, false);
        }
    }
    if acts.describe {
        let st = &mut app.describe;
        st.run_error = None;
        st.retried = None;
        st.confirm_over = false;
        st.running = true;
        let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
        if stopped && !app.config.auto_start && app.status.install_ok {
            app.send(Command::StartForJob);
        }
    }
    if acts.stop {
        let st = &mut app.describe;
        st.running = false;
        if let Some(a) = st.asking.take() {
            app.cancel(a.id);
        }
    }
    if acts.over {
        let st = &mut app.describe;
        st.confirm_over = false;
        st.tab = Tab::Sheets;
        let saved = st.saved.as_mut().map(|saved| {
            saved.clear();
            saved.save()
        });
        if let Some(Err(e)) = saved {
            app.toast(ToastKind::Error, format!("{e:#}"));
        }
    }
    if let Some((text, what)) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, format!("Copied {what}."));
    }
    if acts.open_in_chat {
        let text = app.describe.saved.as_ref().and_then(|s| s.summary.clone()).unwrap_or_default();
        let name = app.describe.src.as_deref().and_then(Path::file_stem).map(|s| s.to_string_lossy().into_owned());
        let name = format!("Description of {}.txt", name.unwrap_or_else(|| "the video".to_string()));
        super::chat::open_text(app, &name, &text);
        app.workspace = super::app::Workspace::Chat;
    }
    if let Some(path) = acts.reveal {
        if let Err(e) = util::reveal_in_explorer(&path) {
            app.toast(ToastKind::Error, format!("{e:#}"));
        }
    }
}

/// Open `path`: read its frames and make (or reopen) its sheets on a thread. With `adopt` the
/// video opens with the setup it was last described with (a setup just picked stays).
fn open(app: &mut AppState, ctx: &egui::Context, path: PathBuf, ffmpeg: Option<&Path>, adopt: bool) {
    let mut setup = app.describe.setup;
    if adopt {
        if let Some(last) = Saved::last_setup(&path) {
            setup.fps = last.fps;
            setup.per_sheet = last.sheet_size();
        }
    }
    let tab = app.describe.tab;
    app.describe =
        DescribeState { setup, tab, setup_loaded: true, src: Some(path.clone()), ..DescribeState::default() };
    let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
        app.describe.error = Some(video::NO_FFMPEG.to_string());
        return;
    };
    let slot: Slot<Result<(VideoInfo, Saved), String>> = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let work = move || {
        let made = (|| {
            let (info, frames) = frames::decode(&ffmpeg, &path, frames::DEFAULT_SIDE)?;
            let cuts = vd::find_cuts(&ffmpeg, &path, &frames)?;
            let saved = match Saved::load(&path, setup, &cuts) {
                Some(saved) => saved,
                None => vd::make_saved(&info, &frames, &path, setup, &cuts)?,
            };
            saved.save()?;
            anyhow::Ok((info, saved))
        })()
        .map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(made);
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-describe-sheets".into()).spawn(work) {
        Ok(_) => app.describe.loading = Some(slot),
        Err(e) => app.describe.error = Some(format!("Could not start reading the video: {e}")),
    }
}

fn poll_loading(app: &mut AppState) {
    let st = &mut app.describe;
    let Some(slot) = &st.loading else { return };
    let Some(made) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
    st.loading = None;
    match made {
        Ok((info, saved)) => {
            if saved.summary.is_some() {
                st.tab = Tab::Description;
            } else if saved.sheets.iter().any(|s| s.notes.is_some()) {
                st.tab = Tab::Notes;
            }
            // `BH3_DESCRIBE_TAB=sheets|notes|description` (screenshots).
            match std::env::var("BH3_DESCRIBE_TAB").unwrap_or_default().as_str() {
                "sheets" => st.tab = Tab::Sheets,
                "notes" => st.tab = Tab::Notes,
                "description" => st.tab = Tab::Description,
                _ => {}
            }
            st.info = Some(info);
            st.saved = Some(saved);
        }
        Err(e) => st.error = Some(e),
    }
}

/// Ask the next request while Describe runs; done when nothing is left.
fn drive(app: &mut AppState, ctx: &egui::Context) {
    let st = &mut app.describe;
    if !st.running || st.asking.is_some() || st.preparing.is_some() || st.loading.is_some() {
        return;
    }
    let Some(saved) = st.saved.clone() else {
        st.running = false;
        return;
    };
    let Some(ask) = saved.next() else {
        st.running = false;
        st.tab = Tab::Description;
        app.toast(ToastKind::Ok, "The description is done.");
        return;
    };
    let slot: Slot<Result<Prepared, String>> = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let work = move || {
        let made = vd::prepare(&saved, ask).map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(made);
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-describe-ask".into()).spawn(work) {
        Ok(_) => st.preparing = Some(slot),
        Err(e) => {
            st.running = false;
            st.run_error = Some(format!("Could not make the request: {e}"));
        }
    }
}

/// Send the prepared request.
fn poll_preparing(app: &mut AppState) {
    let Some(slot) = &app.describe.preparing else { return };
    let Some(made) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
    app.describe.preparing = None;
    let prepared = match made {
        Ok(p) => p,
        Err(e) => {
            app.describe.running = false;
            app.describe.run_error = Some(e);
            return;
        }
    };
    if !app.describe.running {
        return; // Stop came while it was made.
    }
    let Some(label) = app.describe.saved.as_ref().map(|saved| prepared.ask.label(saved)) else { return };
    let id = app.submit(JobKind::Chat { messages: prepared.messages, params: prepared.params });
    let now = app.time;
    let st = &mut app.describe;
    st.asking =
        Some(Asking { id, ask: prepared.ask, label, started: now, live: String::new(), reasoning: String::new() });
    if st.tab == Tab::Sheets {
        st.tab = Tab::Notes;
    }
}

/// The model's answers.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let now = app.time;
    let st = &mut app.describe;
    let Some(ask_id) = st.asking.as_ref().map(|a| a.id) else { return };
    match ev {
        Event::JobDelta { id, content, reasoning } if *id == ask_id => {
            if let Some(a) = st.asking.as_mut() {
                a.live.push_str(content);
                a.reasoning.push_str(reasoning);
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let Some(a) = st.asking.take() else { return };
            let text = result.content.trim();
            if vd::ran_out(text, &result.finish_reason) && st.retried != Some(a.ask) && st.running {
                // Thinking went round in circles until the limit: ask the same once more (Describe
                // goes on by itself); it most often finishes the second time.
                st.retried = Some(a.ask);
                st.run_error =
                    Some(format!("{}: thinking used the whole limit without an answer; asking once more.", a.label));
                return;
            }
            if text.is_empty() {
                st.running = false;
                let why = match result.finish_reason.as_str() {
                    "length" => "thinking used the whole limit twice without an answer; Go on asks again".to_string(),
                    reason => format!("an empty answer (finish: {reason})"),
                };
                st.run_error = Some(format!("{}: {why}.", a.label));
                return;
            }
            if st.retried.take().is_some() {
                st.run_error = None;
            }
            if result.finish_reason == "length" {
                st.run_error = Some(format!("{}: the answer hit the token limit and may be cut off.", a.label));
            }
            if let Some(saved) = st.saved.as_mut() {
                saved.take_answer_after(a.ask, text, (now - a.started).max(0.0) as f32);
                if let Err(e) = saved.save() {
                    app.toast(ToastKind::Error, format!("{e:#}"));
                }
            }
        }
        Event::JobFailed { id, error } if *id == ask_id => {
            let label = st.asking.take().map(|a| a.label).unwrap_or_default();
            st.running = false;
            st.run_error = Some(format!("{label}: the model could not answer: {error}"));
        }
        Event::JobCancelled(id) if *id == ask_id => {
            st.asking = None;
            st.running = false;
        }
        _ => {}
    }
}

fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text.into()).small().color(Palette::TEXT_DIM)
}

fn left(
    ui: &mut Ui,
    st: &mut DescribeState,
    has_ffmpeg: bool,
    blocked: Option<&str>,
    now: f64,
    model: &str,
    acts: &mut Acts,
) {
    ui.add(
        egui::Label::new(dim(format!(
            "{model} watches the video the way Claude does: frames at a steady rate on sheets, each frame with its \
             time, one sheet at a time in order; then it writes the description."
        )))
        .wrap(),
    );
    ui.add_space(8.0);
    if !has_ffmpeg {
        ui.label(RichText::new(format!("{} {}", icons::WARN, video::NO_FFMPEG)).color(Palette::WARN));
        if ui.button("Choose ffmpeg.exe...").clicked() {
            acts.choose_ffmpeg = true;
        }
        ui.add_space(6.0);
    }
    let busy = st.busy();
    widgets::panel(ui, "describe-video", "Video", true, |ui| {
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!busy, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
            if choose.on_hover_text("Or drop a video on the window").clicked() {
                acts.choose = true;
            }
            match &st.src {
                Some(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
                        .on_hover_text(p.display().to_string());
                }
                None => {
                    ui.label(RichText::new("No video yet").color(Palette::TEXT_DIM));
                }
            }
        });
        if let Some(i) = &st.info {
            ui.label(dim(format!("{} s · {}x{} · {:.0} fps", vd::secs(i.length_s), i.width, i.height, i.fps)));
        }
        if let Some(saved) = &st.saved {
            let text = match saved.cuts.len() {
                0 => "One shot (no cuts found)".to_string(),
                n => {
                    let at: Vec<String> = saved.cuts.iter().map(|&c| vd::secs(c)).collect();
                    format!("{} shots · cuts at {} s", n + 1, at.join(", "))
                }
            };
            ui.add(egui::Label::new(dim(text)).wrap()).on_hover_text(
                "The video is split at its cuts before the sheets are made: every sheet shows one shot. The cuts are the \
                 ones Watch and Convert use: change them there and reopen the video.",
            );
        }
        if st.loading.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                ui.label(dim("Reading the frames, making the sheets..."));
            });
        }
        if let Some(e) = &st.error {
            ui.add(egui::Label::new(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR)).wrap());
        }
    });

    widgets::panel(ui, "describe-setup", "How it watches", true, |ui| {
        ui.label(RichText::new("Frames a second").strong());
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.spacing_mut().button_padding.x = 9.0;
                for f in vd::FPS_CHOICES {
                    let on = (st.setup.fps - f).abs() < 0.01;
                    let resp = ui.selectable_label(on, vd::secs(f)).on_hover_text(
                        "At least this many frames a second: more catch quicker movements but make more sheets \
                             and requests. A shot's last sheet is filled up with more frames, so every sheet is full.",
                    );
                    if resp.clicked() && !on {
                        st.setup.fps = f;
                        acts.reload = st.src.is_some();
                        acts.setup_changed = true;
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Frames per sheet").strong());
        let (w, h) = st.info.as_ref().map(|i| (i.width, i.height)).unwrap_or((512, 768));
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                for per in vd::PER_SHEET_CHOICES {
                    let on = st.setup.sheet_size() == per;
                    let (cols, rows) = vd::layout(per, per, w, h);
                    let resp = ui.selectable_label(on, format!(" {per} ({cols}x{rows}) ")).on_hover_text(
                        "Fewer frames on a sheet: more requests; more: smaller frames, so fine detail gets lost",
                    );
                    if resp.clicked() && !on {
                        st.setup.per_sheet = per;
                        acts.reload = st.src.is_some();
                        acts.setup_changed = true;
                    }
                }
            });
        });
        ui.add_space(6.0);
        ui.label(RichText::new("Thinking for notes").strong());
        ui.horizontal(|ui| {
            for mode in ThinkingMode::all() {
                let on = st.setup.thinking == mode;
                let resp = ui.selectable_label(on, format!(" {} ", mode.label())).on_hover_text(
                    "How much the model thinks over each sheet before its notes. Off is fastest; xhigh follows \
                     movement most carefully but is slowest and can think in circles. Changing it during a run \
                     counts from the next sheet. The description always thinks at xhigh.",
                );
                if resp.clicked() && !on {
                    st.setup.thinking = mode;
                    acts.setup_changed = true;
                    if let Some(saved) = st.saved.as_mut() {
                        saved.setup.thinking = mode;
                    }
                }
            }
        });
        ui.add_space(6.0);
        let per = st.setup.sheet_size();
        let (cw, ch) = vd::cell_size(per, w, h);
        let text = match &st.saved {
            Some(saved) => format!(
                "{} sheets, each frame about {cw}x{ch} px. {} requests: one a sheet, then the description. {}",
                saved.sheets.len(),
                saved.sheets.len() + 1,
                match st.setup.thinking {
                    ThinkingMode::Off => "Notes without thinking: well under a minute a sheet.",
                    ThinkingMode::Low => "Notes with low thinking: a minute or two a sheet.",
                    _ => "Notes with thinking at High or xhigh: several minutes a sheet.",
                }
            ),
            None => format!("Each frame about {cw}x{ch} px on its sheet."),
        };
        ui.add(egui::Label::new(dim(text)).wrap());
    });

    ui.add_space(8.0);
    let Some(saved) = &st.saved else { return };
    let (done, all) = saved.progress();
    let finished = saved.next().is_none();
    if st.running || st.asking.is_some() {
        let label =
            st.asking.as_ref().map_or_else(|| "Getting the next sheet ready...".to_string(), |a| a.label.clone());
        let secs = st.asking.as_ref().map_or(0, |a| (now - a.started).max(0.0) as u64);
        ui.add(
            egui::ProgressBar::new(done as f32 / all.max(1) as f32)
                .text(format!("{label} · {} · {done} of {all}", widgets::fmt_secs(secs))),
        );
        if ui.button("Stop").on_hover_text("What is answered stays; Describe goes on from there").clicked() {
            acts.stop = true;
        }
    } else {
        let text = match (finished, done) {
            (true, _) => format!("{} Described", icons::CHECK),
            (false, 0) => format!("{} Describe", icons::PLAY),
            (false, _) => format!("{} Go on ({done} of {all} done)", icons::PLAY),
        };
        let ready = has_ffmpeg && blocked.is_none() && !finished && st.loading.is_none();
        let resp = ui
            .allocate_ui(egui::vec2(ui.available_width(), 36.0), |ui| widgets::primary_button(ui, &text, ready))
            .inner
            .on_disabled_hover_text(blocked.unwrap_or("Choose a video (and ffmpeg)"));
        if resp.clicked() {
            acts.describe = true;
        }
        if done > 0 {
            ui.add_space(4.0);
            let over = match st.confirm_over {
                true => "Click again to start over",
                false => "Start over",
            };
            if ui.small_button(over).on_hover_text("Drop the notes and the description (the sheets stay)").clicked() {
                if st.confirm_over {
                    acts.over = true;
                } else {
                    st.confirm_over = true;
                }
            }
        }
    }
    if let Some(e) = &st.run_error {
        ui.add(egui::Label::new(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR)).wrap());
    }
}

fn middle(ui: &mut Ui, st: &mut DescribeState, now: f64, model: &str, acts: &mut Acts) {
    let Some(saved) = st.saved.clone() else {
        ui.centered_and_justified(|ui| {
            let text = match st.loading {
                Some(_) => "Reading the video's frames and making the sheets...".to_string(),
                None => format!(
                    "Choose (or drop) a video. {model} looks at it as sheets of frames taken {} times a second, each \
                     with its time, one sheet at a time in order - the way Claude watches a video - and writes what \
                     happens.",
                    vd::secs(st.setup.fps)
                ),
            };
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    };
    let noted = saved.sheets.iter().filter(|s| s.notes.is_some()).count();
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Sheets, format!("{} Sheets ({})", icons::FRAMES, saved.sheets.len()));
        ui.selectable_value(&mut st.tab, Tab::Notes, format!("{} Notes ({noted})", icons::NOTE));
        let mark = if saved.summary.is_some() { format!(" {}", icons::CHECK) } else { String::new() };
        ui.selectable_value(&mut st.tab, Tab::Description, format!("{} Description{mark}", icons::FILE_TEXT));
    });
    ui.add_space(6.0);
    let reading = st.asking.as_ref().and_then(|a| match a.ask {
        Ask::Sheet(n) => Some(n),
        Ask::Summary => None,
    });
    match st.tab {
        Tab::Sheets => {
            ScrollArea::vertical()
                .id_salt("describe-sheets")
                .auto_shrink([false, false])
                .show(ui, |ui| sheets_tab(ui, &saved, reading, acts));
        }
        Tab::Notes => {
            ScrollArea::vertical()
                .id_salt("describe-notes")
                .auto_shrink([false, false])
                .stick_to_bottom(st.asking.is_some())
                .show(ui, |ui| notes_tab(ui, &saved, st.asking.as_ref(), now, model, acts));
        }
        Tab::Description => {
            ScrollArea::vertical()
                .id_salt("describe-text")
                .auto_shrink([false, false])
                .show(ui, |ui| description_tab(ui, &saved, st.asking.as_ref(), now, model, acts));
        }
    }
}

/// "Sheet 2 · 3 to 6 s" (and "· shot 1" in the Notes of a video with cuts).
fn sheet_title(saved: &Saved, n: usize, with_shot: bool) -> String {
    let (a, b) = saved.span(n);
    let shot = match (with_shot && !saved.cuts.is_empty(), saved.sheets.get(n)) {
        (true, Some(sheet)) => format!(" · shot {}", sheet.shot),
        _ => String::new(),
    };
    format!("Sheet {} · {} to {} s{shot}", n + 1, vd::secs(a), vd::secs(b))
}

/// Every sheet with its title, as many across as fit (each at least 300 px wide), all the same
/// size; with cuts, under a heading for each shot.
fn sheets_tab(ui: &mut Ui, saved: &Saved, reading: Option<usize>, acts: &mut Acts) {
    let text = match saved.cuts.is_empty() {
        true => {
            "What the model sees: one sheet a request, in order; read left to right, top to bottom, the time on \
                 every frame. Click a sheet to show its file."
        }
        false => {
            "What the model sees: the video split into its shots, one sheet a request, in order; read left to \
                  right, top to bottom, the time on every frame. Click a sheet to show its file."
        }
    };
    ui.add(egui::Label::new(dim(text)).wrap());
    ui.add_space(6.0);
    let gap = 12.0;
    let avail = ui.available_width();
    let cols = ((avail + gap) / (300.0 + gap)).floor().clamp(1.0, 3.0) as usize;
    let width = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).min(vd::SHEET_SIDE as f32);
    let shots = saved.shots();
    let mut first = 0;
    while first < saved.sheets.len() {
        let shot = saved.sheets[first].shot;
        let count = saved.sheets[first..].iter().take_while(|s| s.shot == shot).count();
        if !saved.cuts.is_empty() {
            let (a, b) = shots.get(shot - 1).copied().unwrap_or_default();
            let title = format!("Shot {shot} of {} · {} to {} s", shots.len(), vd::secs(a), vd::secs(b));
            ui.label(RichText::new(title).strong().size(15.0).color(Palette::INFO));
            ui.add_space(2.0);
        }
        sheet_grid(ui, saved, first, count, cols, width, reading, acts);
        first += count;
    }
}

/// Sheets `first..first + count` in rows of `cols`, each `width` wide with its title.
#[allow(clippy::too_many_arguments)]
fn sheet_grid(
    ui: &mut Ui,
    saved: &Saved,
    first: usize,
    count: usize,
    cols: usize,
    width: f32,
    reading: Option<usize>,
    acts: &mut Acts,
) {
    let gap = 12.0;
    for (row, group) in saved.sheets[first..first + count].chunks(cols).enumerate() {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for (k, sheet) in group.iter().enumerate() {
                let n = first + row * cols + k;
                ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                    ui.set_width(width);
                    ui.vertical(|ui| {
                        let (mark, color) = match (reading == Some(n), sheet.notes.is_some()) {
                            (true, _) => (format!(" · {} reading", icons::PLAY), Palette::INFO),
                            (false, true) => (format!(" {}", icons::CHECK), Palette::TEXT),
                            (false, false) => (String::new(), Palette::TEXT),
                        };
                        let title = format!("{}{mark}", sheet_title(saved, n, false));
                        ui.add(egui::Label::new(RichText::new(title).strong().color(color)).truncate());
                        sheet_image(ui, sheet, width, acts);
                    });
                });
            }
        });
        ui.add_space(10.0);
    }
}

/// One sheet `width` wide.
fn sheet_image(ui: &mut Ui, sheet: &vd::Sheet, width: f32, acts: &mut Acts) {
    // Sized by the width only: an image fitted to the space left would shrink every sheet after
    // the first to nothing in the scroll area.
    let image = egui::Image::new(util::file_uri(&sheet.path))
        .fit_to_exact_size(egui::vec2(width, f32::INFINITY))
        .sense(egui::Sense::click());
    let resp = ui.add(image);
    let (a, b) = (sheet.times[0], *sheet.times.last().unwrap_or(&sheet.times[0]));
    let tip = format!("{} to {} s, {} frames · click to show the file", vd::secs(a), vd::secs(b), sheet.times.len());
    if resp.on_hover_text(tip).clicked() {
        acts.reveal = Some(sheet.path.clone());
    }
}

/// One line of notes or of the description: its time or label in colour, the rest plain; a
/// "- " line as a bullet with its text indented; an empty line a small gap.
fn rich_line(ui: &mut Ui, line: &str) {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        ui.add_space(4.0);
        return;
    }
    let bulleted = ["- ", "* ", "\u{2022} "].iter().find_map(|b| trimmed.strip_prefix(b));
    let body = vd::plain(bulleted.unwrap_or(trimmed));
    let (lead, rest) = vd::lead(&body);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let mut job = LayoutJob::default();
    if let Some(lead) = lead {
        job.append(lead, 0.0, TextFormat { font_id: font.clone(), color: Palette::INFO, ..Default::default() });
    }
    job.append(rest, 0.0, TextFormat { font_id: font, color: Palette::TEXT, ..Default::default() });
    let label = egui::Label::new(job).wrap().selectable(true);
    match bulleted {
        Some(_) => {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(RichText::new("\u{2022}").color(Palette::TEXT_DIM));
                ui.add(label);
            });
        }
        None => {
            ui.add(label);
        }
    }
}

/// A heading (and a dim note after it) with a Copy button at the right.
fn card_head(ui: &mut Ui, title: RichText, info: Option<String>, copy: Option<(&str, String)>, acts: &mut Acts) {
    ui.horizontal(|ui| {
        ui.label(title);
        if let Some(info) = info {
            ui.label(dim(info));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((text, what)) = copy {
                if ui.small_button(format!("{} Copy", icons::COPY)).on_hover_text(format!("Copy {what}")).clicked() {
                    acts.copy = Some((text.to_string(), what));
                }
            }
        });
    });
}

/// A small sheet: hover shows it large, a click shows its file.
fn sheet_thumb(ui: &mut Ui, sheet: &vd::Sheet, width: f32, acts: &mut Acts) {
    let uri = util::file_uri(&sheet.path);
    let image = egui::Image::new(uri.clone())
        .fit_to_exact_size(egui::vec2(width, f32::INFINITY))
        .corner_radius(4)
        .sense(egui::Sense::click());
    let resp = ui.add(image).on_hover_ui(|ui| {
        ui.add(egui::Image::new(uri).fit_to_exact_size(egui::vec2(560.0, f32::INFINITY)));
    });
    if resp.clicked() {
        acts.reveal = Some(sheet.path.clone());
    }
}

/// The answer being written: who is thinking or writing, for how long, the thinking (open while
/// it thinks, as in Chat) and the text so far.
fn live_answer(ui: &mut Ui, a: &Asking, now: f64, model: &str) {
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(13.0));
        let secs = widgets::fmt_secs((now - a.started).max(0.0) as u64);
        let what = if a.live.is_empty() { "thinking" } else { "writing" };
        ui.label(RichText::new(format!("{model} is {what} · {secs}")).color(Palette::INFO));
    });
    if !a.reasoning.trim().is_empty() {
        let open = a.live.is_empty().then_some(true);
        let id = egui::Id::new(("describe-think", a.id));
        ScrollArea::vertical()
            .id_salt(("describe-think-scroll", a.id))
            .max_height(320.0)
            .stick_to_bottom(true)
            .show(ui, |ui| super::chat::reasoning_section(ui, id, &a.reasoning, open));
    }
    if !a.live.is_empty() {
        for line in a.live.lines() {
            rich_line(ui, line);
        }
    }
}

/// The notes sheet by sheet (under their shots): each card with its sheet and Copy; the one
/// being written live.
fn notes_tab(ui: &mut Ui, saved: &Saved, asking: Option<&Asking>, now: f64, model: &str, acts: &mut Acts) {
    let noted = saved.sheets.iter().filter(|s| s.notes.is_some()).count();
    if noted == 0 && asking.is_none() {
        ui.label(RichText::new("No notes yet: Describe (left) starts with sheet 1.").color(Palette::TEXT_DIM));
        return;
    }
    ui.horizontal(|ui| {
        let all = saved.all_notes();
        if ui.add_enabled(!all.is_empty(), egui::Button::new(format!("{} Copy all notes", icons::COPY))).clicked() {
            acts.copy = Some((all, "all the notes".to_string()));
        }
        ui.label(dim(format!(
            "{noted} of {} sheets noted · hover a sheet to see it large, click to show its file",
            saved.sheets.len()
        )));
    });
    ui.add_space(8.0);
    let shots = saved.shots();
    let mut heading_shot = 0;
    for (n, sheet) in saved.sheets.iter().enumerate() {
        let live = asking.filter(|a| a.ask == Ask::Sheet(n));
        if sheet.notes.is_none() && live.is_none() {
            continue;
        }
        if !saved.cuts.is_empty() && sheet.shot != heading_shot {
            heading_shot = sheet.shot;
            let (a, b) = shots.get(sheet.shot - 1).copied().unwrap_or_default();
            let title = format!("Shot {} of {} · {} to {} s", sheet.shot, shots.len(), vd::secs(a), vd::secs(b));
            ui.add_space(4.0);
            ui.label(RichText::new(title).strong().size(15.0).color(Palette::INFO));
            ui.add_space(4.0);
        }
        widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let copy = sheet.notes.as_deref().map(|t| (t.trim(), format!("sheet {}'s notes", n + 1)));
            let info = match (sheet.thinking, sheet.took_s) {
                (Some(t), Some(s)) => Some(format!("thinking {} · {}", t.label(), widgets::fmt_secs(s as u64))),
                (Some(t), None) => Some(format!("thinking {}", t.label())),
                _ => None,
            };
            card_head(ui, RichText::new(sheet_title(saved, n, false)).strong(), info, copy, acts);
            ui.add_space(6.0);
            let thumb = (ui.available_width() * 0.22).clamp(110.0, 190.0);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                sheet_thumb(ui, sheet, thumb, acts);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    match (live, &sheet.notes) {
                        (Some(a), _) => live_answer(ui, a, now, model),
                        (None, Some(notes)) => {
                            for line in notes.lines() {
                                rich_line(ui, line);
                            }
                        }
                        (None, None) => {}
                    }
                });
            });
        });
        ui.add_space(8.0);
    }
    if let Some(a) = asking.filter(|a| a.ask == Ask::Summary) {
        widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Description").strong());
            live_answer(ui, a, now, model);
        });
    }
}

/// The description in its sections (Summary, Shots, Timeline...), each a card with its own Copy.
fn description_tab(ui: &mut Ui, saved: &Saved, asking: Option<&Asking>, now: f64, model: &str, acts: &mut Acts) {
    let Some(text) = &saved.summary else {
        match asking.filter(|a| a.ask == Ask::Summary) {
            Some(a) => {
                widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    live_answer(ui, a, now, model);
                });
            }
            None => {
                let text = format!("No description yet: {model} writes it after the last sheet (Describe, left).");
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
            }
        }
        return;
    };
    ui.horizontal(|ui| {
        if ui.button(format!("{} Copy all", icons::COPY)).clicked() {
            acts.copy = Some((vd::plain(text), "the description".to_string()));
        }
        if ui.button(format!("{} Open in Chat", icons::CHAT)).on_hover_text("A new chat with it attached").clicked() {
            acts.open_in_chat = true;
        }
    });
    ui.add_space(8.0);
    for (heading, body) in vd::sections(text) {
        widgets::card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !heading.is_empty() {
                let title = RichText::new(&heading).strong().size(15.0).color(Palette::INFO);
                card_head(ui, title, None, Some((body.as_str(), format!("the {heading}"))), acts);
                ui.add_space(4.0);
            }
            ui.spacing_mut().item_spacing.y = 3.0;
            for line in body.lines() {
                rich_line(ui, line);
            }
        });
        ui.add_space(8.0);
    }
}
