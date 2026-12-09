//! Describe workspace: the model describes a video the way Claude watches one
//! ([`bh3::video_describe`]) - contact sheets of timed frames read in order, a closer look at
//! fast moments, then the description.
//!
//! - Left: the video (Choose or drop), frames a second and closer looks, Describe / Stop /
//!   Start over with the progress.
//! - Middle: Sheets (what the model sees), Notes (part by part, closer looks, the answer being
//!   written) and Description (Copy, Open in Chat).
//! - Everything is saved per video (shared with `bh3 describe-video`): reopening a video shows it,
//!   and Describe goes on where it stopped.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::frames;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames, VideoInfo};
use bh3::video_describe::{self as vd, Ask, Prepared, Saved, Setup};
use eframe::egui::{self, Margin, RichText, ScrollArea, Ui};

use super::app::AppState;
use super::prompt_common;
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::widgets::{self, icons};
use super::app::ToastKind;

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
    thinking: usize,
}

#[derive(Default)]
pub struct DescribeState {
    src: Option<PathBuf>,
    setup: Setup,
    info: Option<VideoInfo>,
    frames: Option<PlayFrames>,
    /// Reading the frames and making the sheets, on a thread.
    loading: Option<Slot<Result<(VideoInfo, PlayFrames, Saved), String>>>,
    saved: Option<Saved>,
    error: Option<String>,
    /// Describe was clicked: requests follow each other until the description is done.
    running: bool,
    /// The next request being made (a closer look's sheets), on a thread.
    preparing: Option<Slot<Result<Prepared, String>>>,
    asking: Option<Asking>,
    run_error: Option<String>,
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
    /// Make the sheets again at another frame rate.
    reload: bool,
    /// Frames a second or closer looks changed: remembered in the settings.
    setup_changed: bool,
    describe: bool,
    stop: bool,
    over: bool,
    copy: Option<String>,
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
        .default_width(330.0)
        .width_range(280.0..=440.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("describe-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left(ui, &mut app.describe, ffmpeg.is_some(), blocked.as_deref(), now, &model.mid(), &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.describe, now, &model.mid(), &mut acts));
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
    if let Some(text) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, "Copied the description.");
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
/// video opens at the frame rate it was last described at (a frame rate just picked does not).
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
    let slot: Slot<Result<(VideoInfo, PlayFrames, Saved), String>> = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let work = move || {
        let made = (|| {
            let (info, frames) = frames::decode(&ffmpeg, &path, frames::DEFAULT_SIDE)?;
            let cuts = vd::find_cuts(&ffmpeg, &path, &frames)?;
            let saved = match Saved::load(&path, setup, &cuts) {
                Some(saved) => saved,
                None => vd::make_parts(&info, &frames, &path, setup, &cuts)?,
            };
            saved.save()?;
            anyhow::Ok((info, frames, saved))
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
        Ok((info, frames, saved)) => {
            if saved.summary.is_some() {
                st.tab = Tab::Description;
            } else if saved.parts.iter().any(|p| p.notes.is_some()) {
                st.tab = Tab::Notes;
            }
            st.info = Some(info);
            st.frames = Some(frames);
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
    let frames = st.frames.clone();
    let slot: Slot<Result<Prepared, String>> = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let work = move || {
        let made = vd::prepare(&saved, ask, frames.as_ref()).map_err(|e| format!("{e:#}"));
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
    let label = match app.describe.saved.as_mut() {
        Some(saved) => {
            vd::keep_sheets(saved, &prepared);
            prepared.ask.label(saved)
        }
        None => return,
    };
    let id = app.submit(JobKind::Chat { messages: prepared.messages, params: prepared.params });
    let now = app.time;
    let st = &mut app.describe;
    st.asking = Some(Asking { id, ask: prepared.ask, label, started: now, live: String::new(), thinking: 0 });
    if st.tab == Tab::Sheets {
        st.tab = Tab::Notes;
    }
}

/// The model's answers.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.describe;
    let Some(ask_id) = st.asking.as_ref().map(|a| a.id) else { return };
    match ev {
        Event::JobDelta { id, content, reasoning } if *id == ask_id => {
            if let Some(a) = st.asking.as_mut() {
                a.live.push_str(content);
                a.thinking += reasoning.len();
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let Some(a) = st.asking.take() else { return };
            let text = result.content.trim();
            if text.is_empty() {
                st.running = false;
                st.run_error = Some(format!("{}: an empty answer (finish: {}).", a.label, result.finish_reason));
                return;
            }
            if result.finish_reason == "length" {
                st.run_error = Some(format!("{}: the answer hit the token limit and may be cut off.", a.label));
            }
            if let Some(saved) = st.saved.as_mut() {
                saved.take_answer(a.ask, text);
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

fn left(
    ui: &mut Ui,
    st: &mut DescribeState,
    has_ffmpeg: bool,
    blocked: Option<&str>,
    now: f64,
    model: &str,
    acts: &mut Acts,
) {
    ui.label(
        RichText::new(format!(
            "{model} watches the video the way Claude does: frames at a steady rate on sheets, each with its time, \
             read in order; a closer look where it moves fast; then the description."
        ))
        .small()
        .color(Palette::TEXT_DIM),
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
            let text = format!("{} s · {}x{} · {:.0} fps", vd::secs(i.length_s), i.width, i.height, i.fps);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if let Some(saved) = &st.saved {
            let text = match saved.cuts.len() {
                0 => "One shot (no cuts found)".to_string(),
                n => {
                    let at: Vec<String> = saved.cuts.iter().map(|&c| format!("{} s", vd::secs(c))).collect();
                    format!("{} shots · cuts at {}", n + 1, at.join(", "))
                }
            };
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM))
                .on_hover_text("The first frame of every shot is on the sheets, with a yellow border and SHOT n. The cuts are the ones Watch and Convert use: change them there and reopen the video.");
        }
        if st.loading.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                ui.label(RichText::new("Reading the frames, making the sheets...").small().color(Palette::TEXT_DIM));
            });
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
    });

    widgets::panel(ui, "describe-setup", "How it watches", true, |ui| {
        widgets::prop_row(ui, "Frames a second", |ui| {
            let options: Vec<(f32, String)> = vd::FPS_CHOICES.iter().map(|&f| (f, vd::secs(f))).collect();
            ui.add_enabled_ui(!busy, |ui| {
                for (f, label) in &options {
                    let on = (st.setup.fps - f).abs() < 0.01;
                    let resp = ui.selectable_label(on, label).on_hover_text(
                        "More frames catch quicker movements, but make more sheets and requests",
                    );
                    if resp.clicked() && !on {
                        st.setup.fps = *f;
                        acts.reload = st.src.is_some();
                        acts.setup_changed = true;
                    }
                }
            });
        });
        widgets::prop_row(ui, "Frames per sheet", |ui| {
            let (w, h) = st.info.as_ref().map(|i| (i.width, i.height)).unwrap_or((512, 768));
            ui.add_enabled_ui(!busy, |ui| {
                for per in vd::PER_SHEET_CHOICES {
                    let on = st.setup.sheet_size() == per;
                    let (cw, ch) = vd::cell_size(per, w, h);
                    let (cols, rows) = vd::layout(per, per, w, h);
                    let resp = ui.selectable_label(on, per.to_string()).on_hover_text(format!(
                        "{cols} x {rows} on a sheet, each frame about {cw}x{ch} px. Fewer frames on a sheet: \
                         smaller sheets and more requests; more: smaller frames, fine detail gets lost."
                    ));
                    if resp.clicked() && !on {
                        st.setup.per_sheet = per;
                        acts.reload = st.src.is_some();
                        acts.setup_changed = true;
                    }
                }
            });
        });
        widgets::prop_row(ui, "Closer looks", |ui| {
            let resp = ui.add_enabled(!busy, egui::Slider::new(&mut st.setup.closer, 0..=vd::CLOSER_MOST));
            if resp.changed() {
                acts.setup_changed = true;
                if let Some(saved) = st.saved.as_mut() {
                    saved.setup.closer = st.setup.closer;
                }
            }
            resp.on_hover_text(format!(
                "Spans of up to {} s that moved too fast, sent again at {} frames a second. The model names them; \
                 where it names none, the app takes a part's clear peak of change, and a video with none at all \
                 gets one at its fastest moment.",
                vd::secs(vd::CLOSER_MAX_S),
                vd::secs(st.setup.closer_fps())
            ));
        });
        if let Some(saved) = &st.saved {
            let sheets: usize = saved.parts.iter().map(|p| p.sheets.len()).sum();
            let (cw, ch) = st.info.as_ref().map(|i| vd::cell_size(saved.setup.sheet_size(), i.width, i.height)).unwrap_or_default();
            let text = format!(
                "{sheets} sheets of {} frames (each about {cw}x{ch} px) in {} parts: about {} requests with the \
                 closer looks and the description; with xhigh thinking each takes a minute or more.",
                saved.setup.sheet_size(),
                saved.parts.len(),
                saved.parts.len() + saved.setup.closer.min(saved.parts.len() * 2) + 1
            );
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
    });

    ui.add_space(8.0);
    let Some(saved) = &st.saved else { return };
    let (done, all) = saved.progress();
    let finished = saved.next().is_none();
    if st.running || st.asking.is_some() {
        let label = st.asking.as_ref().map_or_else(|| "Making the next sheets...".to_string(), |a| a.label.clone());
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
            .allocate_ui(egui::vec2(240.0, 36.0), |ui| widgets::primary_button(ui, &text, ready))
            .inner
            .on_disabled_hover_text(blocked.unwrap_or("Choose a video (and ffmpeg)"));
        if resp.clicked() {
            acts.describe = true;
        }
        if done > 0 {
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
    closer_status(ui, saved);
    if let Some(e) = &st.run_error {
        ui.add(egui::Label::new(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR)).wrap());
    }
}

/// How many closer looks were taken, and by whom.
fn closer_status(ui: &mut Ui, saved: &Saved) {
    let watched = saved.parts.iter().filter(|p| p.notes.is_some()).count();
    if watched == 0 {
        return;
    }
    let asked = saved.closer.iter().filter(|c| c.picked.is_none()).count();
    let picked = saved.closer.len() - asked;
    let text = match (saved.closer.len(), saved.setup.closer) {
        (_, 0) => "Closer looks are off (0).".to_string(),
        (0, _) if watched < saved.parts.len() => "No closer look yet.".to_string(),
        (0, _) => "No closer look: nothing moved fast enough.".to_string(),
        (n, allowed) => format!(
            "Closer looks: {n} of {allowed} ({asked} asked by the model, {picked} picked by the app), {} done.",
            saved.closer.iter().filter(|c| c.notes.is_some()).count()
        ),
    };
    ui.add_space(4.0);
    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
}

/// "asked by the model" or "picked by the app: <why>".
fn closer_who(c: &vd::Closer) -> String {
    match &c.picked {
        Some(why) => format!("picked by the app: {why}"),
        None => "asked by the model".to_string(),
    }
}

fn middle(ui: &mut Ui, st: &mut DescribeState, now: f64, model: &str, acts: &mut Acts) {
    let Some(saved) = st.saved.clone() else {
        ui.centered_and_justified(|ui| {
            let text = match st.loading {
                Some(_) => "Reading the video's frames and making the sheets...".to_string(),
                None => format!(
                    "Choose (or drop) a video. {model} looks at it as sheets of frames taken {} times a second, each \
                     with its time, part by part in order - the way Claude watches a video - and writes what happens.",
                    vd::secs(st.setup.fps)
                ),
            };
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    };
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Sheets, format!("{} Sheets", icons::FRAMES));
        ui.selectable_value(&mut st.tab, Tab::Notes, format!("{} Notes", icons::NOTE));
        ui.selectable_value(&mut st.tab, Tab::Description, format!("{} Description", icons::FILE_TEXT));
    });
    ui.add_space(6.0);
    match st.tab {
        Tab::Sheets => {
            ScrollArea::vertical()
                .id_salt("describe-sheets")
                .auto_shrink([false, false])
                .show(ui, |ui| sheets_tab(ui, &saved, acts));
        }
        Tab::Notes => {
            ScrollArea::vertical()
                .id_salt("describe-notes")
                .auto_shrink([false, false])
                .stick_to_bottom(st.asking.is_some())
                .show(ui, |ui| notes_tab(ui, &saved, st.asking.as_ref(), now, model));
        }
        Tab::Description => {
            ScrollArea::vertical()
                .id_salt("describe-text")
                .auto_shrink([false, false])
                .show(ui, |ui| description_tab(ui, &saved, model, acts));
        }
    }
}

/// Sheets side by side (one part, one request), sharing the page's width.
fn sheet_row(ui: &mut Ui, sheets: &[vd::Sheet], acts: &mut Acts) {
    // Every sheet the same size, also a part's lone last sheet.
    let n = sheets.len().max(vd::SHEETS_PER_PART) as f32;
    let gap = ui.spacing().item_spacing.x;
    let width = ((ui.available_width() - gap * (n - 1.0)) / n).clamp(120.0, vd::SHEET_SIDE as f32);
    ui.horizontal_wrapped(|ui| {
        for sheet in sheets {
            sheet_image(ui, sheet, width, acts);
        }
    });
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

/// The frames a second a closer look's sheet was made at (from its frame times; the setup's when
/// it holds one frame).
fn closer_rate(sheet: &vd::Sheet, setup: vd::Setup) -> f32 {
    match sheet.times.as_slice() {
        [a, b, ..] if b > a => (1.0 / (b - a)).round(),
        _ => setup.closer_fps(),
    }
}

fn sheets_tab(ui: &mut Ui, saved: &Saved, acts: &mut Acts) {
    ui.label(
        RichText::new(
            "What the model sees: each part is one request; read left to right, top to bottom, the time on every \
             frame.",
        )
        .small()
        .color(Palette::TEXT_DIM),
    );
    ui.add_space(6.0);
    for (n, part) in saved.parts.iter().enumerate() {
        let mark = if part.notes.is_some() { icons::CHECK } else { "" };
        let shots = match (saved.cuts.is_empty(), saved.shot_at(part.start_s), saved.shot_at(part.end_s - 0.001)) {
            (true, _, _) => String::new(),
            (false, a, b) if a == b => format!(" · shot {a}"),
            (false, a, b) => format!(" · shots {a} to {b}"),
        };
        let title =
            format!("Part {} · {} to {} s{shots} {mark}", n + 1, vd::secs(part.start_s), vd::secs(part.end_s));
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(title).strong());
            if let Some(c) = vd::fast_peak(&part.changes) {
                let text = format!(
                    "fast moment measured at {} to {} s ({} % of the picture changed)",
                    vd::secs(c.from_s),
                    vd::secs(c.to_s),
                    c.pct.round()
                );
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
        });
        sheet_row(ui, &part.sheets, acts);
        for c in saved.closer.iter().filter(|c| c.part == n) {
            let title = format!(
                "Closer look · {} to {} s at {} frames a second · {}",
                vd::secs(c.start_s),
                vd::secs(c.end_s),
                vd::secs(c.sheets.first().map_or(saved.setup.closer_fps(), |s| closer_rate(s, saved.setup))),
                closer_who(c)
            );
            ui.add(egui::Label::new(RichText::new(title).color(Palette::INFO)).wrap());
            match c.sheets.is_empty() {
                true => {
                    ui.label(RichText::new("Its sheets are made when it is asked.").small().color(Palette::TEXT_DIM));
                }
                false => sheet_row(ui, &c.sheets, acts),
            }
        }
        ui.add_space(10.0);
    }
}

fn notes_tab(ui: &mut Ui, saved: &Saved, asking: Option<&Asking>, now: f64, model: &str) {
    let mut any = false;
    for (n, part) in saved.parts.iter().enumerate() {
        if let Some(notes) = &part.notes {
            any = true;
            let title = format!("Part {} · {} to {} s", n + 1, vd::secs(part.start_s), vd::secs(part.end_s));
            ui.label(RichText::new(title).strong());
            ui.add(egui::Label::new(RichText::new(notes.trim()).color(Palette::TEXT)).selectable(true).wrap());
            ui.add_space(6.0);
        }
        for c in saved.closer.iter().filter(|c| c.part == n) {
            let title = format!("Closer look · {} to {} s · {}", vd::secs(c.start_s), vd::secs(c.end_s), closer_who(c));
            ui.add(egui::Label::new(RichText::new(title).color(Palette::INFO)).wrap());
            match &c.notes {
                Some(notes) => {
                    ui.add(egui::Label::new(RichText::new(notes.trim()).color(Palette::TEXT)).selectable(true).wrap());
                }
                None => {
                    ui.label(RichText::new("Asked for; comes next.").small().color(Palette::TEXT_DIM));
                }
            }
            ui.add_space(6.0);
        }
    }
    if let Some(a) = asking {
        any = true;
        ui.separator();
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0));
            let secs = widgets::fmt_secs((now - a.started).max(0.0) as u64);
            let what = if a.live.is_empty() { "thinking" } else { "writing" };
            ui.label(RichText::new(format!("{} · {model} is {what} · {secs}", a.label)).strong());
        });
        if a.live.is_empty() && a.thinking > 0 {
            let text = format!("about {} words of thinking so far", a.thinking / 6);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if !a.live.is_empty() {
            ui.add(egui::Label::new(RichText::new(a.live.trim()).color(Palette::TEXT_DIM)).wrap());
        }
    }
    if !any {
        ui.label(RichText::new("No notes yet: Describe (left) starts with part 1.").color(Palette::TEXT_DIM));
    }
}

fn description_tab(ui: &mut Ui, saved: &Saved, model: &str, acts: &mut Acts) {
    let Some(text) = &saved.summary else {
        let text = format!("No description yet: {model} writes it after the last part (Describe, left).");
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    };
    ui.horizontal(|ui| {
        if ui.button(format!("{} Copy", icons::COPY)).clicked() {
            acts.copy = Some(text.trim().to_string());
        }
        if ui.button(format!("{} Open in Chat", icons::CHAT)).on_hover_text("A new chat with it attached").clicked() {
            acts.open_in_chat = true;
        }
    });
    ui.add_space(6.0);
    ui.add(egui::Label::new(RichText::new(text.trim()).color(Palette::TEXT)).selectable(true).wrap());
}
