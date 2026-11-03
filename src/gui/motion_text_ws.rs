//! Motion text workspace: the JSON the Frames page saves turned by Bonsai into a smooth, detailed
//! text of the video ([`bh3::motion_text`]) - per shot the person's look, everything they do and
//! the camera, with timed beats. Not connected to the other workspaces: copy or save the text.
//!
//! - Left: the input (Choose, drop or paste the JSON), what it holds (the video, its rate, the
//!   frames and shots), the frames per part, Write / Stop with progress and the GPU temperature.
//! - Middle: one card per part (a long shot is split into parts), its text editable, Write again;
//!   Copy all and Save .txt of the whole text. The texts are saved per input as they come.

use std::path::PathBuf;

use bh3::gen::ChatMessage;
use bh3::motion_text::{self, FramesDoc, Part, Piece, Saved};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use eframe::egui::{self, Align, Layout, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::theme::Palette;
use super::util;
use super::widgets::{self, icons};

pub struct MotionTextState {
    /// The JSON file read (`None` for a pasted one).
    input: Option<PathBuf>,
    /// The JSON's text.
    raw: String,
    paste: String,
    show_paste: bool,
    doc: Option<FramesDoc>,
    error: Option<String>,
    /// The saved texts' key (from the JSON's content).
    key: String,
    part_frames: usize,
    parts: Vec<Part>,
    texts: Vec<Option<String>>,
    saved: Saved,
    run: Option<Run>,
    run_error: Option<String>,
    /// A text was typed in: saved a moment later.
    dirty_since: Option<f64>,
    env_checked: bool,
    /// `BH3_MOTION_TEXT_START=1`: write once Bonsai's status is known.
    env_start: bool,
    /// Combining the parts into the complete text.
    combine: Option<Combine>,
    combine_error: Option<String>,
    /// The complete text being edited (the saved one, `Saved::combined(0)`).
    complete: String,
}

/// Combining, one request at a time: the shots with several parts merged first, then the shots
/// combined into the whole video (in groups when they do not fit one request).
struct Combine {
    ask: Option<CombineAsk>,
    started: f64,
    /// The key of the shots' texts the whole text is made from, the pieces of this round and the
    /// groups' texts written so far.
    from: String,
    round: Vec<Piece>,
    next: Vec<Piece>,
}

struct CombineAsk {
    id: JobId,
    kind: Kind,
    live: String,
}

/// What a combine request is for.
#[derive(Clone)]
enum Kind {
    /// A shot's parts merged (made from `from`).
    Shot { shot: usize, from: String },
    /// A group of the round's pieces.
    Group(std::ops::Range<usize>),
    /// The whole video.
    Final,
}

impl Kind {
    fn label(&self, round: &[Piece]) -> String {
        match self {
            Kind::Shot { shot, .. } => format!("joining the parts of shot {shot}"),
            Kind::Group(r) => {
                let (a, b) = (round[r.start].shots.0, round[r.end - 1].shots.1);
                format!("combining shots {a} to {b}")
            }
            Kind::Final => "writing the complete text".to_string(),
        }
    }
}

/// Where combining stands.
enum Next {
    /// A part is not written yet.
    NotWritten,
    /// This shot's parts are to be merged.
    MergeShot { shot: usize, from: String, messages: Vec<ChatMessage> },
    /// Every shot has its text.
    Pieces(Vec<Piece>),
}

/// The complete text against the parts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    NotWritten,
    NotCombined,
    /// Combined from parts that changed since.
    Stale,
    Current,
}

impl Default for MotionTextState {
    fn default() -> Self {
        Self {
            input: None,
            raw: String::new(),
            paste: String::new(),
            show_paste: false,
            doc: None,
            error: None,
            key: String::new(),
            part_frames: motion_text::PART_FRAMES,
            parts: Vec::new(),
            texts: Vec::new(),
            saved: Saved::default(),
            run: None,
            run_error: None,
            dirty_since: None,
            env_checked: false,
            env_start: false,
            combine: None,
            combine_error: None,
            complete: String::new(),
        }
    }
}

/// Writing parts one request at a time.
struct Run {
    /// The parts still to write, in order.
    queue: Vec<usize>,
    ask: Option<Ask>,
    started: f64,
    took: Vec<f64>,
    total: usize,
}

struct Ask {
    id: JobId,
    part: usize,
    since: f64,
    live: String,
}

impl MotionTextState {
    /// Read a JSON (from `path`, or pasted).
    fn load(&mut self, text: String, path: Option<PathBuf>) {
        match motion_text::parse_doc(&text) {
            Ok(doc) => {
                self.key = motion_text::key_of(&text);
                self.saved = Saved::load(&self.key);
                if path.is_some() {
                    self.saved.input.clone_from(&path);
                }
                self.doc = Some(doc);
                self.raw = text;
                self.input = path;
                self.error = None;
                self.run_error = None;
                self.show_paste = false;
                self.split();
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    fn load_file(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(text) => self.load(text, Some(path)),
            Err(e) => self.error = Some(format!("Could not read {}: {e}", path.display())),
        }
    }

    /// The parts at the current size, with the texts saved for them.
    fn split(&mut self) {
        let Some(doc) = &self.doc else { return };
        self.parts = motion_text::parts(doc, self.part_frames);
        self.texts = self.parts.iter().map(|p| self.saved.get(p).map(|s| s.text.clone())).collect();
        self.complete = self.saved.combined(0).map(|c| c.text.clone()).unwrap_or_default();
    }

    /// Each shot's text for combining (its parts merged, or its only part), or what is missing.
    fn next(&self) -> Next {
        let Some(doc) = &self.doc else { return Next::NotWritten };
        let mut pieces = Vec::new();
        for shot in doc.shots() {
            let Some(parts) = motion_text::shot_parts(&self.parts, &self.texts, shot) else { return Next::NotWritten };
            let (Some(first), Some(last)) = (parts.first(), parts.last()) else { return Next::NotWritten };
            let (start_s, end_s) = (first.0.start_s, last.0.end_s);
            let text = if parts.len() == 1 {
                first.1.to_string()
            } else {
                let from = motion_text::from_key(&parts.iter().map(|(_, t)| *t).collect::<Vec<_>>());
                match self.saved.combined(shot) {
                    Some(c) if c.from == from => c.text.clone(),
                    _ => {
                        let messages = motion_text::shot_messages(doc, shot, &parts);
                        return Next::MergeShot { shot, from, messages };
                    }
                }
            };
            pieces.push(Piece { shots: (shot, shot), start_s, end_s, text });
        }
        Next::Pieces(pieces)
    }

    fn status(&self) -> Status {
        let combined = self.saved.combined(0);
        match self.next() {
            Next::NotWritten => Status::NotWritten,
            _ if combined.is_none() => Status::NotCombined,
            Next::MergeShot { .. } => Status::Stale,
            Next::Pieces(p) => {
                let from = motion_text::from_key(&p.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
                if combined.is_some_and(|c| c.from == from) {
                    Status::Current
                } else {
                    Status::Stale
                }
            }
        }
    }

    fn save(&mut self) -> Result<(), String> {
        self.dirty_since = None;
        if self.key.is_empty() {
            return Ok(());
        }
        self.saved.save(&self.key).map_err(|e| format!("{e:#}"))
    }

    fn whole_text(&self) -> String {
        match &self.doc {
            Some(doc) => motion_text::assemble(doc, &self.parts, &self.texts),
            None => String::new(),
        }
    }
}

#[derive(Default)]
struct Acts {
    choose: bool,
    use_paste: bool,
    resplit: bool,
    write_all: bool,
    again: Option<usize>,
    stop: bool,
    copy_all: bool,
    save_txt: bool,
    /// Part `n`'s text was typed in.
    edited: Option<usize>,
    combine: bool,
    stop_combine: bool,
    /// The complete text was typed in.
    edited_complete: bool,
    copy_complete: bool,
    save_complete: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    // `BH3_MOTION_TEXT_JSON=<file>` (screenshots and tests): read that JSON once;
    // `BH3_MOTION_TEXT_START=1` also writes it once the first server status is in.
    if !app.motion_text.env_checked {
        app.motion_text.env_checked = true;
        if let Some(path) = std::env::var_os("BH3_MOTION_TEXT_JSON").map(PathBuf::from) {
            app.motion_text.load_file(path);
            app.motion_text.env_start = std::env::var("BH3_MOTION_TEXT_START").is_ok_and(|v| v.trim() == "1");
        }
    }
    let env_start = app.motion_text.env_start && app.status.install_ok && app.motion_text.doc.is_some();
    if env_start {
        app.motion_text.env_start = false;
    }
    let dropped: Option<PathBuf> = ctx.input(|i| {
        i.raw
            .dropped_files
            .iter()
            .filter_map(|f| f.path.clone())
            .find(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("json")))
    });
    if let Some(path) = dropped {
        if app.motion_text.run.is_none() {
            app.motion_text.load_file(path);
        }
    }
    drive(app);
    drive_combine(app);
    let now = app.time;
    if app.motion_text.run.is_some() || app.motion_text.combine.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    // The start switch writes the parts, or combines them when they are all written.
    let all_written = app.motion_text.texts.iter().all(Option::is_some);
    let mut acts = Acts { write_all: env_start && !all_written, combine: env_start && all_written, ..Acts::default() };
    egui::SidePanel::left("motion-text-left")
        .resizable(true)
        .default_width(330.0)
        .width_range(280.0..=460.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("motion-text-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left_panel(ui, &mut app.motion_text, temp, now, &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.motion_text, now, &mut acts));
    apply(app, ctx, acts);
    if app.motion_text.dirty_since.is_some_and(|t| now - t > 1.5) {
        if let Err(e) = app.motion_text.save() {
            app.toast(ToastKind::Error, e);
        }
    }
}

fn left_panel(ui: &mut Ui, st: &mut MotionTextState, temp: Option<u32>, now: f64, acts: &mut Acts) {
    let running = st.run.is_some();
    widgets::panel(ui, "motion-text-input", "Frame notes (JSON)", true, |ui| {
        ui.label(
            RichText::new("The .json the Frames page saves (Copy and save > .json).").small().color(Palette::TEXT_DIM),
        );
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!running, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
            if choose.on_hover_text("Or drop the .json on the window").clicked() {
                acts.choose = true;
            }
            let paste = ui.add_enabled(!running, egui::SelectableLabel::new(st.show_paste, "Paste"));
            if paste.clicked() {
                st.show_paste = !st.show_paste;
            }
        });
        if st.show_paste {
            ui.add(
                TextEdit::multiline(&mut st.paste)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste the JSON here"),
            );
            if ui.add_enabled(!st.paste.trim().is_empty(), egui::Button::new("Use this JSON")).clicked() {
                acts.use_paste = true;
            }
        }
        match (&st.input, &st.doc) {
            (Some(p), _) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
                    .on_hover_text(p.display().to_string());
            }
            (None, Some(_)) => {
                ui.label(RichText::new("Pasted JSON").strong());
            }
            _ => {}
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
    });
    let Some(doc) = &st.doc else { return };

    widgets::panel(ui, "motion-text-facts", "What it holds", true, |ui| {
        let rate = match doc.rate {
            Some(r) => format!("looked at {r} fps"),
            None if doc.fps > 0.0 => format!("every frame, {:.2} fps", doc.fps),
            None => "rate unknown".to_string(),
        };
        ui.label(RichText::new(doc.name()).strong());
        let details =
            doc.frames.iter().filter(|f| if f.tracked() { !f.short } else { !f.details.trim().is_empty() }).count();
        let text = format!("{} explained frames ({rate}); {details} with full details.", doc.frames.len());
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        let step = doc.step_s();
        for shot in doc.shots() {
            let frames: Vec<_> = doc.frames.iter().filter(|f| f.shot == shot).collect();
            let (a, b) = (frames.first().map_or(0.0, |f| f.time_s), frames.last().map_or(0.0, |f| f.time_s + step));
            let text = format!("Shot {shot} · {} frames · {a:.2} - {b:.2} s", frames.len());
            ui.label(RichText::new(text).small());
        }
    });

    widgets::panel(ui, "motion-text-settings", "Bonsai", true, |ui| {
        ui.add_enabled_ui(!running, |ui| {
            widgets::prop_row(ui, "Frames per part", |ui| {
                let resp = ui.add(egui::DragValue::new(&mut st.part_frames).range(motion_text::PART_FRAME_RANGE));
                if resp.changed() {
                    acts.resplit = true;
                }
            });
        });
        let text = "A shot longer than this (or with very long notes) is written in parts, each going on from the \
                    one before. Fewer frames per part: more detail, more requests.";
        ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        let left = st.texts.iter().filter(|t| t.is_none()).count();
        let text = format!(
            "{} parts, {left} not written: about {} (thinking off).",
            st.parts.len(),
            widgets::fmt_secs((left as f64 * 75.0) as u64)
        );
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });

    match &st.run {
        Some(run) => {
            let done = run.total - run.queue.len() - usize::from(run.ask.is_some());
            let fraction = if run.total > 0 { done as f32 / run.total as f32 } else { 0.0 };
            let used = widgets::fmt_secs((now - run.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("{done} of {} parts · {used}", run.total)));
            if let Some(ask) = &run.ask {
                let label = st.parts.get(ask.part).map(Part::label).unwrap_or_default();
                let secs = widgets::fmt_secs((now - ask.since).max(0.0) as u64);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(format!("Bonsai: {label} · {secs}")).small().color(Palette::TEXT_DIM));
                });
            }
            if ui.button(format!("{} Stop", icons::STOP)).on_hover_text("The parts written are kept").clicked() {
                acts.stop = true;
            }
        }
        None => {
            let left = st.texts.iter().filter(|t| t.is_none()).count();
            let label = match left {
                0 => format!("{} All written", icons::CHECK),
                n if n == st.parts.len() => format!("{} Write the motion text ({n} parts)", icons::PLAY),
                n => format!("{} Write the rest ({n} parts)", icons::PLAY),
            };
            if widgets::primary_button(ui, &label, left > 0).clicked() {
                acts.write_all = true;
            }
        }
    }
    // Combine: the parts into one complete text.
    ui.add_space(4.0);
    match &st.combine {
        Some(c) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let what = c.ask.as_ref().map_or_else(|| "starting".to_string(), |a| a.kind.label(&c.round));
                let secs = widgets::fmt_secs((now - c.started).max(0.0) as u64);
                ui.label(RichText::new(format!("Combining: {what} · {secs}")).small().color(Palette::TEXT_DIM));
            });
            if ui.button(format!("{} Stop combining", icons::STOP)).clicked() {
                acts.stop_combine = true;
            }
        }
        None => {
            let status = st.status();
            let label = match status {
                Status::Current => format!("{} Combine again", icons::RESTART),
                _ => format!("{} Combine into one text", icons::NOTE),
            };
            let tip = match status {
                Status::NotWritten => "Write every part first",
                Status::Current => "The complete text is up to date; combine it again anyway",
                _ => "Bonsai joins the parts of each shot, then the shots, into one smooth text of the whole video",
            };
            let ready = status != Status::NotWritten && st.run.is_none();
            if ui.add_enabled(ready, egui::Button::new(label)).on_hover_text(tip).on_disabled_hover_text(tip).clicked()
            {
                acts.combine = true;
            }
        }
    }
    if let Some(e) = &st.combine_error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    if let Some(t) = temp {
        let color = if t >= 87 {
            Palette::ERR
        } else if t >= 80 {
            Palette::WARN
        } else {
            Palette::TEXT_DIM
        };
        ui.label(RichText::new(format!("GPU {t} °C")).small().color(color));
    }
    if let Some(e) = &st.run_error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// The complete text of the whole video: being combined, editable, or what is missing.
fn complete_card(ui: &mut Ui, st: &mut MotionTextState, now: f64, acts: &mut Acts) {
    let status = st.status();
    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Complete motion").strong());
            let (text, color) = match status {
                Status::NotWritten => ("write every part first", Palette::TEXT_FAINT),
                Status::NotCombined => ("not combined yet", Palette::TEXT_FAINT),
                Status::Stale => ("a part changed since: Combine again", Palette::WARN),
                Status::Current => ("the whole video in one text", Palette::TEXT_DIM),
            };
            ui.label(RichText::new(text).small().color(color));
            if st.saved.combined(0).is_some_and(|c| c.edited) {
                ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has = !st.complete.trim().is_empty();
                if ui.add_enabled(has, egui::Button::new(format!("{} Save .txt", icons::SAVE))).clicked() {
                    acts.save_complete = true;
                }
                if ui.add_enabled(has, egui::Button::new(format!("{} Copy", icons::COPY))).clicked() {
                    acts.copy_complete = true;
                }
            });
        });
        if let Some(c) = &st.combine {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let what = c.ask.as_ref().map_or_else(|| "starting".to_string(), |a| a.kind.label(&c.round));
                let secs = widgets::fmt_secs((now - c.started).max(0.0) as u64);
                ui.label(RichText::new(format!("Bonsai is {what}... {secs}")).small());
            });
            if let Some(a) = c.ask.as_ref().filter(|a| !a.live.is_empty()) {
                ui.label(RichText::new(a.live.trim()).small().color(Palette::TEXT_DIM));
            }
            return;
        }
        if st.complete.trim().is_empty() {
            let text = "Combine (left) joins the parts of each shot, then the shots, into one smooth text of the \
                        whole video: Look, Motion with each cut as a transition, Camera, Environment and timed Beats.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
            return;
        }
        let edit = TextEdit::multiline(&mut st.complete).desired_rows(14).desired_width(f32::INFINITY);
        if ui.add(edit).changed() {
            acts.edited_complete = true;
        }
    });
}

fn middle(ui: &mut Ui, st: &mut MotionTextState, now: f64, acts: &mut Acts) {
    if st.doc.is_none() {
        ui.centered_and_justified(|ui| {
            let text = "Choose (or drop) the .json the Frames page saved: its frame explanations become a smooth text \
                        of the video's motion";
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    }
    let written = st.texts.iter().filter(|t| t.is_some()).count();
    let running = st.run.is_some();
    let asking = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.part, a.live.clone(), a.since));
    let queued: Vec<usize> = st.run.as_ref().map_or_else(Vec::new, |r| r.queue.clone());
    ScrollArea::vertical().id_salt("motion-text-parts").auto_shrink([false, false]).show(ui, |ui| {
        complete_card(ui, st, now, acts);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Parts").strong());
            let text = format!("{written} of {} parts written", st.parts.len());
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save = ui.add_enabled(written > 0, egui::Button::new(format!("{} Save parts .txt", icons::SAVE)));
                if save.on_hover_text("The parts one after another, shot by shot").clicked() {
                    acts.save_txt = true;
                }
                if ui.add_enabled(written > 0, egui::Button::new(format!("{} Copy parts", icons::COPY))).clicked() {
                    acts.copy_all = true;
                }
            });
        });
        ui.add_space(6.0);
        let mut last_shot = None;
        for k in 0..st.parts.len() {
            let part = st.parts[k].clone();
            if last_shot.is_some() && last_shot != Some(part.shot) {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("--- cut ---").small().color(Palette::WARN));
                });
            }
            last_shot = Some(part.shot);
            ui.push_id(("motion-text-part", k), |ui| {
                widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(part.label()).strong());
                        let text = format!(
                            "{:.2} - {:.2} s · frames {} to {} ({})",
                            part.start_s,
                            part.end_s,
                            part.first_frame(),
                            part.last_frame(),
                            part.frames.len()
                        );
                        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                        if st.saved.get(&part).is_some_and(|s| s.edited) {
                            ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let label = if st.texts[k].is_some() { "Write again" } else { "Write" };
                            let tip = "Ask Bonsai for this part (replaces its text)";
                            let again = ui.add_enabled(
                                !running,
                                egui::Button::new(format!("{} {label}", icons::RESTART)).small(),
                            );
                            if again.on_hover_text(tip).clicked() {
                                acts.again = Some(k);
                            }
                        });
                    });
                    match (&asking, &mut st.texts[k]) {
                        (Some((p, live, since)), _) if *p == k => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(12.0));
                                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                                ui.label(RichText::new(format!("Bonsai is writing it... {secs}")).small());
                            });
                            if !live.is_empty() {
                                ui.label(RichText::new(live.trim()).small().color(Palette::TEXT_DIM));
                            }
                        }
                        (_, Some(text)) => {
                            let edit = TextEdit::multiline(text).desired_rows(6).desired_width(f32::INFINITY);
                            if ui.add(edit).changed() {
                                acts.edited = Some(k);
                            }
                        }
                        (_, None) => {
                            let text = if queued.contains(&k) { "Waiting for its turn" } else { "Not written yet" };
                            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
                        }
                    }
                });
            });
            ui.add_space(6.0);
        }
    });
}

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Acts) {
    let now = app.time;
    if acts.choose {
        let start = app.motion_text.input.clone();
        let path = util::pick_file("Choose the Frames page's JSON", "JSON", &["json"], start.as_deref());
        if let Some(path) = path {
            app.motion_text.load_file(path);
        }
    }
    let st = &mut app.motion_text;
    if acts.use_paste {
        let text = std::mem::take(&mut st.paste);
        st.load(text.clone(), None);
        if st.error.is_some() {
            st.paste = text;
        }
    }
    if acts.resplit {
        st.split();
    }
    if let Some(k) = acts.edited {
        if let (Some(part), Some(Some(text))) = (st.parts.get(k).cloned(), st.texts.get(k).cloned()) {
            st.saved.put(&part, text, true);
            st.dirty_since = Some(now);
        }
    }
    if acts.stop {
        if let Some(ask) = st.run.take().and_then(|r| r.ask) {
            app.cancel(ask.id);
        }
    }
    if acts.write_all || acts.again.is_some() {
        start_run(app, acts.again);
    }
    let st = &mut app.motion_text;
    if acts.edited_complete {
        let from = st.saved.combined(0).map(|c| c.from.clone()).unwrap_or_default();
        st.saved.put_combined(0, from, st.complete.clone(), true);
        st.dirty_since = Some(now);
    }
    if acts.stop_combine {
        if let Some(ask) = st.combine.take().and_then(|c| c.ask) {
            app.cancel(ask.id);
        }
    }
    if acts.combine {
        start_combine(app);
    }
    if acts.copy_complete || acts.save_complete {
        let st = &app.motion_text;
        let text = st.complete.trim().to_string();
        if acts.copy_complete {
            ctx.copy_text(text);
            app.toast(ToastKind::Ok, "Copied the complete motion text");
        } else if let Some(doc) = &st.doc {
            let name = motion_text::default_name(doc).replace(" - motion text.txt", " - complete motion.txt");
            if let Some(path) = util::pick_save_txt("Save the complete motion text", &name) {
                match util::write_text_for_windows(&path, &text) {
                    Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", path.display())),
                    Err(e) => app.toast(ToastKind::Error, format!("{e:#}")),
                }
            }
        }
    }
    if acts.copy_all || acts.save_txt {
        let st = &app.motion_text;
        let text = st.whole_text();
        if acts.copy_all {
            ctx.copy_text(text);
            app.toast(ToastKind::Ok, "Copied the motion text");
        } else if let Some(doc) = &st.doc {
            if let Some(path) = util::pick_save_txt("Save the motion text", &motion_text::default_name(doc)) {
                match util::write_text_for_windows(&path, &text) {
                    Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", path.display())),
                    Err(e) => app.toast(ToastKind::Error, format!("{e:#}")),
                }
            }
        }
    }
}

/// Write the parts not written (or `one` part again); Bonsai is started when it is stopped and
/// auto-start is off.
fn start_run(app: &mut AppState, one: Option<usize>) {
    if app.motion_text.run.is_some() || app.motion_text.doc.is_none() {
        return;
    }
    let st = &app.motion_text;
    let queue: Vec<usize> = match one {
        Some(k) => vec![k],
        None => (0..st.parts.len()).filter(|&k| st.texts[k].is_none()).collect(),
    };
    if queue.is_empty() {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let total = queue.len();
    let st = &mut app.motion_text;
    st.run_error = None;
    st.run = Some(Run { queue, ask: None, started: app.time, took: Vec::new(), total });
}

/// Send the next part when none is on its way (or finish the run).
fn drive(app: &mut AppState) {
    let st = &mut app.motion_text;
    let (Some(doc), Some(run)) = (st.doc.as_ref(), st.run.as_mut()) else { return };
    if run.ask.is_some() {
        return;
    }
    if run.queue.is_empty() {
        let n = run.total;
        st.run = None;
        // Every part written: combine them into the complete text.
        let combine = st.texts.iter().all(Option::is_some) && st.status() != Status::Current;
        app.toast(ToastKind::Ok, format!("Wrote {n} part{}", if n == 1 { "" } else { "s" }));
        if combine {
            start_combine(app);
        }
        return;
    }
    let k = run.queue.remove(0);
    let Some(part) = st.parts.get(k) else { return };
    // The text of the part before in the same shot, so this one goes on from it.
    let before = k
        .checked_sub(1)
        .filter(|&b| part.index > 1 && st.parts.get(b).is_some_and(|p| p.shot == part.shot))
        .and_then(|b| st.texts[b].clone());
    let messages = motion_text::part_messages(doc, part, before.as_deref());
    let id = app.submit(JobKind::Chat { messages, params: motion_text::params() });
    let now = app.time;
    if let Some(run) = app.motion_text.run.as_mut() {
        run.ask = Some(Ask { id, part: k, since: now, live: String::new() });
    }
}

/// Start combining the parts into the complete text (Bonsai started when stopped and auto-start
/// is off).
fn start_combine(app: &mut AppState) {
    if app.motion_text.combine.is_some() || app.motion_text.run.is_some() || app.motion_text.doc.is_none() {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let now = app.time;
    let st = &mut app.motion_text;
    st.combine_error = None;
    // A forced Combine again: forget the complete text's source so it is written anew.
    if st.status() == Status::Current {
        let text = st.complete.clone();
        st.saved.put_combined(0, String::new(), text, false);
    }
    st.combine = Some(Combine { ask: None, started: now, from: String::new(), round: Vec::new(), next: Vec::new() });
}

/// Send the next combine request when none is on its way (or finish).
fn drive_combine(app: &mut AppState) {
    let st = &mut app.motion_text;
    if st.run.is_some() || st.combine.as_ref().is_none_or(|c| c.ask.is_some()) {
        return;
    }
    let Some(doc) = st.doc.clone() else { return };
    let (kind, messages) = match st.next() {
        Next::NotWritten => {
            st.combine = None;
            st.combine_error = Some("Write every part first.".into());
            return;
        }
        Next::MergeShot { shot, from, messages } => (Kind::Shot { shot, from }, messages),
        Next::Pieces(pieces) => {
            let from = motion_text::from_key(&pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
            if st.saved.combined(0).is_some_and(|c| c.from == from) {
                st.combine = None;
                app.toast(ToastKind::Ok, "The complete motion text is ready");
                return;
            }
            let Some(c) = st.combine.as_mut() else { return };
            if c.from != from {
                c.from = from;
                c.round = pieces;
                c.next.clear();
            }
            // Groups until the pieces fit one request (one piece is written as it is).
            loop {
                if c.round.len() <= 1 || motion_text::fits(&c.round) {
                    break (Kind::Final, motion_text::video_messages(&doc, &c.round, true));
                }
                let ranges = motion_text::groups(&c.round);
                if let Some(r) = ranges.get(c.next.len()).cloned() {
                    break (Kind::Group(r.clone()), motion_text::video_messages(&doc, &c.round[r], false));
                }
                c.round = std::mem::take(&mut c.next);
            }
        }
    };
    let id = app.submit(JobKind::Chat { messages, params: motion_text::combine_params() });
    if let Some(c) = app.motion_text.combine.as_mut() {
        c.ask = Some(CombineAsk { id, kind, live: String::new() });
    }
}

/// A combine request's answer: a shot's merged text, a group's, or the complete text.
fn on_combine_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.motion_text;
    let Some((ask_id, kind)) = st.combine.as_ref().and_then(|c| c.ask.as_ref()).map(|a| (a.id, a.kind.clone())) else {
        return;
    };
    match ev {
        Event::JobDelta { id, content, .. } if *id == ask_id => {
            if let Some(a) = st.combine.as_mut().and_then(|c| c.ask.as_mut()) {
                a.live.push_str(content);
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let text = motion_text::clean_answer(&result.content);
            let Some(c) = st.combine.as_mut() else { return };
            c.ask = None;
            if text.is_empty() {
                st.combine = None;
                st.combine_error = Some("Bonsai gave an empty answer: Combine again.".into());
                return;
            }
            if result.finish_reason == "length" {
                st.combine_error = Some("The combined text hit the token limit and may end mid-sentence.".into());
            }
            match kind {
                Kind::Shot { shot, from } => st.saved.put_combined(shot, from, text, false),
                Kind::Group(r) => {
                    let piece = motion_text::group_piece(&c.round, r, text);
                    c.next.push(piece);
                    return;
                }
                Kind::Final => {
                    let from = c.from.clone();
                    st.saved.put_combined(0, from, text.clone(), false);
                    st.complete = text;
                }
            }
            if let Err(e) = st.save() {
                app.toast(ToastKind::Error, e);
            }
        }
        Event::JobFailed { id, error } if *id == ask_id => {
            st.combine = None;
            st.combine_error = Some(format!("Bonsai could not answer: {error}"));
        }
        Event::JobCancelled(id) if *id == ask_id => st.combine = None,
        _ => {}
    }
}

/// Bonsai's answers.
pub fn on_event(app: &mut AppState, ev: &Event) {
    on_combine_event(app, ev);
    let now = app.time;
    let st = &mut app.motion_text;
    let Some((ask_id, k)) = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.id, a.part)) else { return };
    match ev {
        Event::JobDelta { id, content, .. } if *id == ask_id => {
            if let Some(ask) = st.run.as_mut().and_then(|r| r.ask.as_mut()) {
                ask.live.push_str(content);
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let Some(run) = st.run.as_mut() else { return };
            if let Some(ask) = run.ask.take() {
                run.took.push(now - ask.since);
            }
            let text = motion_text::clean_answer(&result.content);
            if text.is_empty() {
                st.run = None;
                st.run_error = Some("Bonsai gave an empty answer: press Write again.".into());
                return;
            }
            if result.finish_reason == "length" {
                st.run_error = Some(format!(
                    "{}: the answer hit the token limit and may end mid-sentence.",
                    st.parts.get(k).map(Part::label).unwrap_or_default()
                ));
            }
            if let Some(part) = st.parts.get(k).cloned() {
                st.saved.put(&part, text.clone(), false);
            }
            if let Some(slot) = st.texts.get_mut(k) {
                *slot = Some(text);
            }
            if let Err(e) = st.save() {
                app.toast(ToastKind::Error, e);
            }
        }
        Event::JobFailed { id, error } if *id == ask_id => {
            st.run = None;
            st.run_error = Some(format!("Bonsai could not answer: {error}"));
        }
        Event::JobCancelled(id) if *id == ask_id => st.run = None,
        _ => {}
    }
}
