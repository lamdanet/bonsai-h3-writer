//! The Fix page's render check ([`bh3::improve`]): a ComfyUI render of a prompt beside the video
//! it copies, what is wrong in its prompt and what Bonsai sees differ, and those as a fix -
//! planned and versioned as every fix on the page.
//!
//! - **Open a render** (the welcome card, the From a render card, or drop it on the page): its
//!   ComfyUI metadata gives the prompt it was made from (v1 when the page is empty) and its motion
//!   video. The video it copies is that motion video when Watch watched it; else - a prompt Watch
//!   made without the video, or a motion video Watch never saw - the video Watch made the prompt
//!   from, found by the prompt ([`improve::watch_for_prompt`]); or one chosen.
//! - **The centre** (Show the render): **Side by side** (both play together: click or Space, a
//!   frame back / on, speed, Loop; the video from where the prompt's clip starts), **What Bonsai
//!   saw** (each piece's notes of the video and of the render beside the piece playing) and
//!   **To fix** (each with a tick and Show), in three groups: what is wrong in its prompt, what
//!   the render moves or frames otherwise, and the video's look in the render.
//! - **Its prompt's problems** are found as soon as the prompt is read, without Bonsai
//!   ([`bh3::prompt_check`]): a stretch of a shot no beat tells, a pose against its beat, the video
//!   person's clothes, hair or furniture in the shots.
//! - **Let Bonsai watch the render**: each piece's people from the clip and camera from still
//!   frames (Watch's own requests), then one request compares the notes and looks piece by piece
//!   and reads the prompt for the words that let each thing happen.
//! - **Use as the fix**: the ticked ones go into Your fix; Fix plans and writes it.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::gen::{ChatMessage, ImageAttachment, Mode};
use bh3::improve::{self, Kind, Pair};
use bh3::lint::LintContext;
use bh3::runtime::{self, ModelName};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames, RenderInfo};
use bh3::watch::{self, Piece, Step};
use eframe::egui::{self, CornerRadius, Key, Margin, Modifiers, RichText, ScrollArea, Sense, Stroke, Ui};

use crate::gui::app::{AppState, ToastKind};
use crate::gui::theme::Palette;
use crate::gui::util;
use crate::gui::video_panel;
use crate::gui::watch_ws::{self, Play};
use crate::gui::widgets::{self, icons};

type Slot<T> = Arc<Mutex<Option<T>>>;

const SPEEDS: [(f32, &str); 3] = [(1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// A piece's player beside its notes (points).
const PIECE_PLAYER: egui::Vec2 = egui::vec2(150.0, 220.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Tab {
    #[default]
    Side,
    Notes,
    Diffs,
}

/// A video and its frames for the player (decoded once on a thread).
struct Media {
    path: PathBuf,
    frames: Option<PlayFrames>,
    decoding: Option<Slot<Result<PlayFrames, String>>>,
    error: Option<String>,
}

/// Watching the render, one request at a time.
struct Run {
    ask: Option<Ask>,
    /// The clip of a piece being made for its people step.
    clip: Option<(usize, Slot<Result<PathBuf, String>>)>,
    started: f64,
    done: usize,
    total: usize,
}

struct Ask {
    id: JobId,
    piece: usize,
    step: Step,
    slow: u32,
    frames_sent: usize,
}

#[derive(Default)]
pub(crate) struct RenderCheck {
    /// The name texts use for the model (set every frame by the Fix page).
    pub(crate) model: ModelName,
    key: String,
    saved: improve::Saved,
    render: Option<Media>,
    reference: Option<Media>,
    /// How the video it copies was found.
    found: String,
    /// The render's ComfyUI metadata being read.
    info: Option<Slot<Result<RenderInfo, String>>>,
    /// Watch's notes of the video it copies.
    ref_notes: Option<watch::Saved>,
    pairs: Vec<Pair>,
    run: Option<Run>,
    run_error: Option<String>,
    compare: Option<(JobId, f64)>,
    compare_error: Option<String>,
    /// The pictures the render was made with (its metadata's Load Image files, found in ComfyUI's
    /// input folder), and its motion video (found, and as named).
    pictures: Vec<PathBuf>,
    motion: Option<PathBuf>,
    motion_named: Option<String>,
    /// Start the page from the render's prompt once it is read (opened on an empty page).
    start_page: bool,
    pub(super) tab: Tab,
    // The player.
    pos_s: f32,
    playing: Option<(f64, f32)>,
    speed: f32,
    looping: bool,
    /// A piece's player on What Bonsai saw.
    play: Option<Play>,
    shown: VecDeque<String>,
}

impl RenderCheck {
    pub(super) fn is_open(&self) -> bool {
        self.render.is_some()
    }

    fn render_frames(&self) -> Option<&PlayFrames> {
        self.render.as_ref().and_then(|m| m.frames.as_ref())
    }

    fn reference_frames(&self) -> Option<&PlayFrames> {
        self.reference.as_ref().and_then(|m| m.frames.as_ref())
    }

    fn length(&self) -> f32 {
        self.render_frames().map_or(0.0, |f| f.length_s)
    }

    /// Where the prompt's clip starts in the video it copies (its first watched shot).
    fn ref_offset(&self) -> f32 {
        self.ref_notes.as_ref().and_then(|n| n.shots.first()).map_or(0.0, |s| s.start_s)
    }

    fn name(&self) -> String {
        self.render
            .as_ref()
            .and_then(|m| m.path.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn pieces(&self) -> Vec<Piece> {
        self.pairs.iter().map(|p| p.render.clone()).collect()
    }

    pub(super) fn busy(&self) -> bool {
        self.run.is_some() || self.compare.is_some()
    }

    /// The prompt the render was made from.
    pub(super) fn prompt(&self) -> &str {
        &self.saved.prompt
    }

    /// The ticked problems and differences as a fix.
    pub(super) fn fix(&self) -> String {
        improve::fix_text(&self.saved.all(), "")
    }

    /// What the app finds wrong in the render's prompt, the clip as long as Watch's shots (else
    /// the render).
    fn check_prompt(&mut self) {
        let length = self
            .ref_notes
            .as_ref()
            .and_then(|n| bh3::video_prompt::span(&n.shots))
            .map(|(_, l)| l)
            .or_else(|| self.render_frames().map(|f| f.length_s));
        let found = bh3::prompt_check::problems(&self.saved.prompt, length);
        self.saved.set_checks(found.iter().map(improve::Diff::from_problem).collect());
    }

    fn save(&mut self) -> Result<(), String> {
        if self.key.is_empty() {
            return Ok(());
        }
        self.saved.save(&self.key).map_err(|e| format!("Could not save: {e:#}"))
    }

    /// The pieces of the render matched to the reference's, once both are read.
    fn pair_up(&mut self) {
        let (Some(r), Some(f), Some(notes)) = (self.reference_frames(), self.render_frames(), self.ref_notes.as_ref())
        else {
            return;
        };
        self.pairs = improve::render_pieces(notes, r.fps, f.count, f.fps);
    }

    /// The check of a prompt: as Watch made it when its notes are there, else an r2v prompt.
    pub(super) fn lint_ctx(&self) -> LintContext {
        let from_watch = self.ref_notes.as_ref().and_then(|n| {
            let request = bh3::video_prompt::request(&n.shots, &n.prompt)?;
            Some(bh3::request::context_from_text(Mode::R2v, &request))
        });
        from_watch.unwrap_or(LintContext { mode: Mode::R2v, ..LintContext::default() })
    }

    /// The video it copies, with Watch's notes when Watch watched it.
    fn set_reference(
        &mut self,
        path: PathBuf,
        notes: Option<watch::Saved>,
        found: &str,
        ffmpeg: Option<&Path>,
        ctx: &egui::Context,
    ) {
        self.ref_notes = notes.filter(|n| !n.pieces.is_empty());
        self.found = found.to_string();
        self.saved.reference = Some(path.clone());
        self.reference = Some(decode(&path, ffmpeg, ctx));
        self.pairs.clear();
        self.check_prompt();
    }

    /// The reference from the render's prompt when it has none (or one Watch did not watch).
    fn reference_from_prompt(&mut self, ffmpeg: Option<&Path>, ctx: &egui::Context) -> bool {
        if self.ref_notes.is_some() || self.saved.prompt.trim().is_empty() {
            return false;
        }
        let Some(notes) = improve::watch_for_prompt(&self.saved.prompt) else { return false };
        let video = notes.video.clone();
        if !video.is_file() {
            return false;
        }
        let found = "the video Watch made this prompt from";
        self.set_reference(video, Some(notes), found, ffmpeg, ctx);
        true
    }
}

/// Decode `path`'s frames once on a thread.
fn decode(path: &Path, ffmpeg: Option<&Path>, ctx: &egui::Context) -> Media {
    let mut m = Media { path: path.to_path_buf(), frames: None, decoding: None, error: None };
    let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
        m.error = Some(video::NO_FFMPEG.to_string());
        return m;
    };
    let slot: Slot<Result<PlayFrames, String>> = Arc::new(Mutex::new(None));
    let (out, repaint, src) = (slot.clone(), ctx.clone(), path.to_path_buf());
    let work = move || {
        let result =
            bh3::frames::decode(&ffmpeg, &src, bh3::frames::DEFAULT_SIDE).map(|(_, f)| f).map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(result);
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-render-decode".into()).spawn(work) {
        Ok(_) => m.decoding = Some(slot),
        Err(e) => m.error = Some(format!("Could not start ffmpeg: {e}")),
    }
    m
}

/// Take a finished decode (true when it just arrived).
fn poll_media(m: &mut Media) -> bool {
    let Some(slot) = &m.decoding else { return false };
    let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return false };
    m.decoding = None;
    match result {
        Ok(f) => m.frames = Some(f),
        Err(e) => m.error = Some(e),
    }
    true
}

/// Open a render: what was kept for it, its frames and its ComfyUI metadata. `start_page`: the
/// page starts from its prompt (it is empty).
pub(super) fn open(app: &mut AppState, path: PathBuf, start_page: bool, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    if let Some(ask) = app.fix.render.run.take().and_then(|r| r.ask) {
        app.cancel(ask.id);
    }
    let key = improve::key_of(&path);
    let mut saved = improve::Saved::load(&key).unwrap_or_default();
    saved.render = path.clone();
    let rc = &mut app.fix.render;
    *rc = RenderCheck { speed: 1.0, looping: true, key, start_page, ..RenderCheck::default() };
    rc.render = Some(decode(&path, ffmpeg.as_deref(), ctx));
    let kept = saved.reference.clone().filter(|p| p.is_file());
    rc.saved = saved;
    if let Some(reference) = kept {
        let notes = watch::Saved::load(&watch::key_of(&reference));
        rc.set_reference(reference, Some(notes), "chosen before", ffmpeg.as_deref(), ctx);
    }
    if let Some(ffmpeg) = ffmpeg {
        let slot: Slot<Result<RenderInfo, String>> = Arc::new(Mutex::new(None));
        let (out, repaint) = (slot.clone(), ctx.clone());
        let work = move || {
            let result = video::render_info(&ffmpeg, &path).map_err(|e| format!("{e:#}"));
            if let Ok(mut g) = out.lock() {
                *g = Some(result);
            }
            repaint.request_repaint();
        };
        if std::thread::Builder::new().name("bh3-render-info".into()).spawn(work).is_ok() {
            rc.info = Some(slot);
        }
    }
}

/// Every frame the Fix page is shown: the decodes and metadata, the player's clock, the next
/// request of watching the render. The page starts from the render's prompt when asked.
pub(super) fn frame(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    let rc = &mut app.fix.render;
    if let Some(result) = rc.info.as_ref().and_then(|slot| slot.lock().ok().and_then(|mut g| g.take())) {
        rc.info = None;
        if let Ok(info) = result {
            if let Some(prompt) = info.prompt.filter(|p| !p.trim().is_empty()) {
                rc.saved.prompt = prompt;
            }
            // What the render was made with, shown in its card: the pictures and the motion video.
            let render = rc.render.as_ref().map(|m| m.path.clone());
            let input = |name: &str| render.as_ref().and_then(|r| video::comfy_input_file(r, name));
            rc.pictures = info.pictures.iter().filter_map(|p| input(p)).collect();
            rc.motion = info.video.as_deref().and_then(input);
            rc.motion_named = info.video.clone();
            if rc.reference.is_none() || rc.ref_notes.is_none() {
                let motion = rc.motion.clone();
                let notes = motion.as_ref().map(|p| watch::Saved::load(&watch::key_of(p)));
                let watched = notes.as_ref().is_some_and(|n| !n.pieces.is_empty());
                if watched || !rc.reference_from_prompt(ffmpeg.as_deref(), ctx) {
                    if let Some(path) = motion.filter(|_| rc.reference.is_none() || watched) {
                        let found =
                            if watched { "its motion video" } else { "its motion video (Watch has not watched it)" };
                        rc.set_reference(path, notes, found, ffmpeg.as_deref(), ctx);
                    }
                }
            }
        }
        rc.check_prompt();
        let _ = rc.save();
        offer_pictures(&mut app.fix);
    }
    let rc = &mut app.fix.render;
    let mut arrived = false;
    for m in [rc.render.as_mut(), rc.reference.as_mut()].into_iter().flatten() {
        arrived |= poll_media(m);
    }
    if arrived {
        rc.pair_up();
        rc.check_prompt();
        let _ = rc.save();
    }
    // An empty page starts from the render's prompt.
    if rc.start_page && !rc.saved.prompt.trim().is_empty() {
        rc.start_page = false;
        let (prompt, lint_ctx) = (rc.saved.prompt.clone(), rc.lint_ctx());
        app.fix.start(&prompt, lint_ctx, None, None);
        app.fix.render_view = true;
        offer_pictures(&mut app.fix);
    }
    let now = app.time;
    play_clock(&mut app.fix.render, now, ctx);
    if app.fix.render.play.is_some() || app.fix.render.busy() || app.fix.render.playing.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
    drive(app, ffmpeg.as_deref());
    let shown = &mut app.fix.render.shown;
    while shown.len() > 160 {
        if let Some(uri) = shown.pop_front() {
            ctx.forget_image(&uri);
        }
    }
}

/// What the render was made with, from its metadata: its prompt, its pictures (as thumbnails) and
/// its motion video (or none: the prompt alone).
fn made_with(ui: &mut Ui, rc: &mut RenderCheck, current: &str) {
    if rc.info.is_some() {
        ui.label(RichText::new("Reading what it was made with...").small().color(Palette::TEXT_DIM));
        return;
    }
    let prompt = match rc.prompt().trim() {
        "" => "Its prompt: not in its metadata",
        p if p == current.trim() => "Its prompt: the version shown",
        _ => "Its prompt: in its metadata",
    };
    ui.label(RichText::new(prompt).small().color(Palette::TEXT_DIM));
    if !rc.pictures.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for (i, path) in rc.pictures.iter().enumerate() {
                let uri = util::file_uri(path);
                remember(&mut rc.shown, &uri);
                let img = egui::Image::new(uri).max_height(64.0).max_width(64.0).corner_radius(CornerRadius::same(3));
                let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.add(img).on_hover_text(format!("<Picture {}>: {name}", i + 1));
            }
        });
    }
    let video = match (&rc.motion, &rc.motion_named) {
        (Some(p), _) => {
            let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            format!("{} Motion video: {name}", icons::FILM_STRIP)
        }
        (None, Some(name)) => format!("{} Motion video {name} (not in ComfyUI's input folder)", icons::FILM_STRIP),
        (None, None) => format!("{} No motion video: made from the prompt alone", icons::FILM_STRIP),
    };
    ui.add(egui::Label::new(RichText::new(video).small().color(Palette::TEXT_DIM)).truncate());
}

/// The render's pictures in Show Bonsai (not ticked: a fix sends them only when asked), after the
/// ones there; also after the page starts again from the render's prompt.
pub(super) fn offer_pictures(fs: &mut super::FixState) {
    for (i, path) in fs.render.pictures.clone().into_iter().enumerate() {
        if !fs.show.pictures.iter().any(|p| p.path == path) {
            let label = format!("<Picture {}> (the render's)", i + 1);
            fs.show.pictures.push(super::ShowPicture::new(path, label));
        }
    }
}

/// What the render's card and centre asked for.
#[derive(Default)]
pub(super) struct Acts {
    pub(super) choose_render: bool,
    choose_reference: bool,
    watch: bool,
    watch_again: bool,
    stop: bool,
    compare: bool,
    /// Put the ticked ones into Your fix.
    pub(super) use_as_fix: bool,
    /// Start the page from the render's prompt (v1).
    pub(super) start_from_prompt: bool,
    copy_prompt: bool,
    copy_inputs: bool,
    to_chat: bool,
    /// Show the render in the centre (`true`) or the prompt again.
    pub(super) view: Option<bool>,
    tab: Option<Tab>,
    seek: Option<f32>,
    toggle_play: bool,
    play_piece: Option<(usize, usize)>,
    edited: bool,
}

/// The From a render card (right column). `current`: the prompt of the version shown.
pub(super) fn card(ui: &mut Ui, rc: &mut RenderCheck, current: &str, viewing: bool, now: f64, acts: &mut Acts) {
    ui.horizontal_wrapped(|ui| {
        let label = if rc.is_open() { "Another render..." } else { "Choose a render..." };
        let b = ui.add_enabled(!rc.busy(), egui::Button::new(format!("{} {label}", icons::FOLDER)));
        if b.on_hover_text("A ComfyUI render of this prompt (or drop it on the page)").clicked() {
            acts.choose_render = true;
        }
        if rc.is_open() {
            let (label, show) = if viewing { ("Show the prompt", false) } else { ("Show the render", true) };
            if ui.button(label).clicked() {
                acts.view = Some(show);
            }
        }
    });
    if !rc.is_open() {
        let text = rc.model.fill(
            "Its prompt is checked for what renders go wrong on, and {model} watches the render as Watch \
             watched the video and lists what differs; they become a fix.",
        );
        ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        return;
    }
    ui.add(egui::Label::new(RichText::new(rc.name()).strong()).truncate());
    if let Some(e) = rc.render.as_ref().and_then(|m| m.error.as_ref()) {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    made_with(ui, rc, current);
    ui.horizontal_wrapped(|ui| {
        let tip = "The prompt the render was made from";
        if ui
            .add_enabled(
                !rc.prompt().trim().is_empty(),
                egui::Button::new(format!("{} Copy prompt", icons::COPY)).small(),
            )
            .on_hover_text(tip)
            .clicked()
        {
            acts.copy_prompt = true;
        }
        let tip = "The render, the pictures it read and its motion video, as lines of text";
        if ui
            .add_enabled(rc.info.is_none(), egui::Button::new(format!("{} Copy inputs", icons::COPY)).small())
            .on_hover_text(tip)
            .clicked()
        {
            acts.copy_inputs = true;
        }
        let tip = "A new chat with the render attached, and its prompt, pictures and motion video with it";
        if ui.small_button(format!("{} Open in Chat", icons::CHAT)).on_hover_text(tip).clicked() {
            acts.to_chat = true;
        }
    });
    let prompt = rc.prompt().trim();
    if !prompt.is_empty() && prompt != current.trim() {
        let b = ui.small_button("Start from its prompt (v1)");
        if b.on_hover_text("The prompt the render was made from becomes v1 here").clicked() {
            acts.start_from_prompt = true;
        }
    }
    // The video it copies.
    match &rc.reference {
        Some(m) => {
            let name = m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(format!("Copies {name}")).small()).truncate())
                .on_hover_text(format!("{}\nFound: {}", m.path.display(), rc.found));
        }
        None if rc.info.is_some() => {
            ui.label(RichText::new("Reading the render's metadata...").small().color(Palette::TEXT_DIM));
        }
        None => {
            let text = "No video found for it: no motion video in the render and no Watch prompt like its prompt.";
            ui.label(RichText::new(text).small().color(Palette::WARN));
        }
    }
    if rc.reference.is_some() && rc.ref_notes.is_none() {
        let text = "Watch has not watched this video: watch it on the Watch page to compare (or choose the video \
                    Watch watched).";
        ui.label(RichText::new(text).small().color(Palette::WARN));
    }
    if ui.add_enabled(!rc.busy(), egui::Button::new("Choose the video it copies...").small()).clicked() {
        acts.choose_reference = true;
    }
    ui.add_space(4.0);
    // Watching and comparing.
    let watched = !rc.pairs.is_empty() && rc.saved.steps_left(&rc.pieces()) == 0;
    match &rc.run {
        Some(run) => {
            let fraction = if run.total > 0 { run.done as f32 / run.total as f32 } else { 0.0 };
            let what = run.ask.as_ref().map_or("making the clip", |a| match a.step {
                Step::Body => "the people (clip)",
                _ => "the camera (frames)",
            });
            let secs = widgets::fmt_secs((now - run.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("{what} · {}/{} · {secs}", run.done, run.total)));
            if ui.small_button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        }
        None if rc.compare.is_some() => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                let secs = widgets::fmt_secs((now - rc.compare.map_or(now, |c| c.1)).max(0.0) as u64);
                ui.label(RichText::new(format!("comparing with the video... {secs}")).small());
            });
        }
        None => {
            let can = rc.ref_notes.is_some() && !rc.pairs.is_empty();
            let label =
                if watched { "Compare again".to_string() } else { format!("Let {} watch the render", rc.model.mid()) };
            let b = ui.add_enabled(can, egui::Button::new(format!("{} {label}", icons::WATCH)));
            let tip = "Each piece of the render: the people from the clip, the camera from frames; then compared \
                       with Watch's notes of the video";
            if b.on_hover_text(tip).clicked() {
                if watched {
                    acts.compare = true;
                } else {
                    acts.watch = true;
                }
            }
            if watched && ui.small_button("Watch the render again").clicked() {
                acts.watch_again = true;
            }
        }
    }
    for e in [&rc.run_error, &rc.compare_error].into_iter().flatten() {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    let all = rc.saved.all();
    if !all.is_empty() {
        let ticked = all.iter().filter(|d| d.ticked).count();
        let found = match rc.saved.diffs.len() {
            0 => format!("{} problem(s) in its prompt", all.len()),
            _ => format!("{} thing(s) to fix", all.len()),
        };
        ui.horizontal_wrapped(|ui| {
            let link = ui.link(format!("{found}, {ticked} ticked"));
            if link.on_hover_text("Show them (To fix)").clicked() {
                acts.view = Some(true);
                acts.tab = Some(Tab::Diffs);
            }
            let b = ui.add_enabled(ticked > 0, egui::Button::new(format!("{} Use as the fix", icons::FIX)));
            if b.on_hover_text("The ticked ones go into Your fix").clicked() {
                acts.use_as_fix = true;
            }
        });
    }
}

/// The render in the centre: Side by side, What Bonsai saw, To fix.
pub(super) fn centre(ui: &mut Ui, rc: &mut RenderCheck, now: f64, acts: &mut Acts) {
    widgets::area_header(ui, &format!("Render · {}", rc.name()), |ui| {
        if ui.small_button(icons::CLOSE).on_hover_text("Back to the prompt").clicked() {
            acts.view = Some(false);
        }
    });
    egui::Frame::new().inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.horizontal(|ui| {
            let saw = format!("What {} saw", rc.model.mid());
            for (tab, label) in [(Tab::Side, "Side by side"), (Tab::Notes, saw.as_str()), (Tab::Diffs, "To fix")] {
                if ui.selectable_label(rc.tab == tab, label).clicked() {
                    acts.tab = Some(tab);
                }
            }
        });
        widgets::thin_separator(ui);
        ui.add_space(6.0);
        match rc.tab {
            Tab::Side => side_tab(ui, rc, acts),
            Tab::Notes => notes_tab(ui, rc, now, acts),
            Tab::Diffs => diffs_tab(ui, rc, acts),
        }
    });
}

/// The video and the render side by side at the player's time, the timeline and controls.
fn side_tab(ui: &mut Ui, rc: &mut RenderCheck, acts: &mut Acts) {
    let Some(f) = rc.render_frames().cloned() else {
        ui.label(RichText::new("Reading the render's frames...").color(Palette::TEXT_DIM));
        return;
    };
    let reference = rc.reference_frames().cloned();
    let offset = rc.ref_offset();
    let h = (ui.available_height() - 90.0).clamp(160.0, 620.0);
    let w = if reference.is_some() { (ui.available_width() - 12.0) / 2.0 } else { ui.available_width() };
    ui.horizontal_top(|ui| {
        if let Some(r) = &reference {
            let i = r.index_at(offset + rc.pos_s);
            view(ui, &r.frame(i), &format!("The video it copies · {:.2} s", offset + rc.pos_s), (w, h), rc, acts);
            ui.add_space(12.0);
        }
        let i = f.index_at(rc.pos_s);
        view(ui, &f.frame(i), &format!("The render · {:.2} s", rc.pos_s), (w, h), rc, acts);
    });
    ui.add_space(4.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect.shrink2(egui::vec2(0.0, 6.0)), CornerRadius::same(4), Palette::INPUT);
    for p in &rc.pairs {
        let x = rect.left() + p.render.start_s / f.length_s.max(1e-3) * rect.width();
        let line = [egui::pos2(x, rect.top() + 4.0), egui::pos2(x, rect.bottom() - 4.0)];
        painter.line_segment(line, Stroke::new(1.0_f32, Palette::WARN));
    }
    let px = rect.left() + (rc.pos_s / f.length_s.max(1e-3)).clamp(0.0, 1.0) * rect.width();
    painter.line_segment(
        [egui::pos2(px, rect.top()), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, egui::Color32::WHITE),
    );
    if resp.clicked() || resp.dragged() {
        if let Some(p) = resp.interact_pointer_pos() {
            acts.seek = Some(((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * f.length_s);
        }
    }
    ui.horizontal_wrapped(|ui| {
        if widgets::icon_button(ui, icons::SKIP_BACK, "To the start").clicked() {
            acts.seek = Some(0.0);
        }
        let step = 1.0 / f.fps.max(1.0);
        if widgets::icon_button(ui, icons::LEFT, "A frame back (Left)").clicked() {
            acts.seek = Some((rc.pos_s - step).max(0.0));
        }
        let (icon, tip) =
            if rc.playing.is_some() { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::RIGHT, "A frame on (Right)").clicked() {
            acts.seek = Some(rc.pos_s + step);
        }
        for (speed, label) in SPEEDS {
            if ui.selectable_label((rc.speed - speed).abs() < 1e-3, label).clicked() {
                rc.speed = speed;
                acts.seek = Some(rc.pos_s);
            }
        }
        ui.checkbox(&mut rc.looping, "Loop");
        ui.label(RichText::new(format!("{:.2} / {:.2} s", rc.pos_s, f.length_s)).small().color(Palette::TEXT_DIM));
    });
}

/// One picture as big as fits, its title above; a click plays or pauses.
fn view(ui: &mut Ui, path: &Path, title: &str, (w, h): (f32, f32), rc: &mut RenderCheck, acts: &mut Acts) {
    ui.allocate_ui_with_layout(egui::vec2(w, h), egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
        let uri = util::file_uri(path);
        remember(&mut rc.shown, &uri);
        let img = egui::Image::new(uri)
            .max_height(h - 20.0)
            .max_width(w)
            .corner_radius(CornerRadius::same(4))
            .sense(Sense::click());
        if ui.add(img).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            acts.toggle_play = true;
        }
    });
}

fn remember(shown: &mut VecDeque<String>, uri: &str) {
    if let Some(at) = shown.iter().position(|u| u == uri) {
        shown.remove(at);
    }
    shown.push_back(uri.to_string());
}

/// Each piece: its render playing, Watch's notes of the video and Bonsai's of the render.
fn notes_tab(ui: &mut Ui, rc: &mut RenderCheck, now: f64, acts: &mut Acts) {
    let Some(f) = rc.render_frames().cloned() else { return };
    if rc.pairs.is_empty() {
        let text = match rc.ref_notes {
            Some(_) => "The render and Watch's notes of the video do not overlap.",
            None => "Watch's notes of the video it copies are needed to compare.",
        };
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    }
    let pairs = rc.pairs.clone();
    ScrollArea::vertical().id_salt("fix-render-notes").auto_shrink([false, false]).show(ui, |ui| {
        for pair in &pairs {
            let p = &pair.render;
            widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{:.2} - {:.2} s", p.start_s, p.end_s)).strong());
                ui.horizontal_top(|ui| {
                    if watch_ws::player(ui, &f, (p.first, p.last), rc.play, now, PIECE_PLAYER, &mut rc.shown) {
                        acts.play_piece = Some((p.first, p.last));
                    }
                    let col = ((ui.available_width() - 12.0) / 2.0).max(120.0);
                    let reference = rc
                        .ref_notes
                        .as_ref()
                        .and_then(|n| n.pieces.get(pair.reference))
                        .map(|r| improve::notes(r, p.start_s))
                        .unwrap_or_default();
                    let render = rc.saved.get(p).map(|r| improve::notes(r, p.start_s)).unwrap_or_default();
                    let render_title = format!("The render ({})", rc.model);
                    for (title, text) in [("The video (Watch)", reference), (render_title.as_str(), render)] {
                        let layout = egui::Layout::top_down(egui::Align::Min);
                        ui.allocate_ui_with_layout(egui::vec2(col, 0.0), layout, |ui| {
                            ui.set_width(col);
                            ui.label(RichText::new(title).small().strong());
                            let shown = if text.is_empty() { "not watched yet".to_string() } else { text };
                            ui.add(egui::Label::new(RichText::new(shown).small()).wrap());
                        });
                    }
                });
            });
            ui.add_space(8.0);
        }
    });
}

/// What to fix, in groups - its prompt's problems, what the render does otherwise, the video's
/// look in it - each to tick, with the prompt's words; and what already matches.
fn diffs_tab(ui: &mut Ui, rc: &mut RenderCheck, acts: &mut Acts) {
    if rc.compare.is_some() {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0));
            let text = format!("{} is comparing the render with the video...", rc.model);
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
    }
    let all = rc.saved.all();
    if all.is_empty() {
        if rc.compare.is_none() {
            let text = rc.model.fill(
                "Nothing wrong found in its prompt. Let {model} watch the render (From a render, right) to see \
                 what it does otherwise than the video.",
            );
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        }
        return;
    }
    let ticked = all.iter().filter(|d| d.ticked).count();
    let b = ui.add_enabled(ticked > 0, egui::Button::new(format!("{} Use the ticked ones as the fix", icons::FIX)));
    if b.on_hover_text("They go into Your fix (right); Fix plans and writes it").clicked() {
        acts.use_as_fix = true;
    }
    if rc.saved.diffs.is_empty() && rc.compare.is_none() {
        let text = rc.model.fill(
            "Found in its prompt by the app. Let {model} watch the render to see what the render itself does \
             otherwise than the video.",
        );
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    }
    ui.add_space(6.0);
    const GROUPS: [(Kind, &str, &str); 3] = [
        (
            Kind::Prompt,
            "In its prompt",
            "What the prompt leaves untold or says two ways, and the video's look in its shots: the render goes \
             wrong there",
        ),
        (Kind::Render, "In the render: movement, poses and camera", "What the render does otherwise than the video"),
        (Kind::Look, "In the render: the video's look", "The video person's clothes or hair, or the video's place"),
    ];
    ScrollArea::vertical().id_salt("fix-render-diffs").auto_shrink([false, false]).show(ui, |ui| {
        let mut seek = None;
        for (kind, title, tip) in GROUPS {
            let count = all.iter().filter(|d| d.kind == kind).count();
            if count == 0 {
                continue;
            }
            ui.label(RichText::new(format!("{title} ({count})")).strong()).on_hover_text(tip);
            ui.add_space(4.0);
            let saved = &mut rc.saved;
            for d in saved.checks.iter_mut().chain(saved.diffs.iter_mut()).filter(|d| d.kind == kind) {
                widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let head = RichText::new(format!("{} · {}", d.when, d.part)).strong();
                        if ui.checkbox(&mut d.ticked, head).changed() {
                            acts.edited = true;
                        }
                        if let Some(t) = start_of(&d.when) {
                            if ui.small_button("Show").on_hover_text("Both videos at that moment").clicked() {
                                seek = Some(t);
                            }
                        }
                    });
                    issue_lines(ui, d);
                });
                ui.add_space(6.0);
            }
            ui.add_space(4.0);
        }
        if let Some(t) = seek {
            acts.seek = Some(t);
            acts.tab = Some(Tab::Side);
        }
        if !rc.saved.same.trim().is_empty() {
            let text = format!("{} Copied well: {}", icons::CHECK, rc.saved.same);
            ui.label(RichText::new(text).small().color(Palette::OK));
        }
    });
}

/// A thing to fix: what the video and the render do (or what is wrong in the prompt), and the
/// prompt's words that let it happen.
fn issue_lines(ui: &mut Ui, d: &improve::Diff) {
    let line = |ui: &mut Ui, text: String, color: egui::Color32| {
        ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
    };
    match d.kind {
        Kind::Render => {
            line(ui, format!("The video: {}", d.reference), Palette::TEXT);
            line(ui, format!("The render: {}", d.render), Palette::WARN);
        }
        Kind::Look => {
            line(ui, format!("The render: {}", d.render), Palette::WARN);
            if !d.reference.trim().is_empty() {
                line(ui, format!("subject_definitions give: {}", d.reference), Palette::TEXT);
            }
        }
        Kind::Prompt => line(ui, d.render.clone(), Palette::WARN),
    }
    match d.words() {
        Some(w) => line(ui, format!("The prompt's words: {w}"), Palette::TEXT_DIM),
        None if d.kind == Kind::Render && !d.prompt.trim().is_empty() => {
            line(ui, "The prompt says nothing of it".into(), Palette::TEXT_DIM);
        }
        None => {}
    }
}

/// `0.25-0.75 s` -> 0.25.
fn start_of(when: &str) -> Option<f32> {
    when.split(['-', ' ', '–']).next().and_then(|t| t.trim().parse::<f32>().ok())
}

fn play_clock(rc: &mut RenderCheck, now: f64, ctx: &egui::Context) {
    let Some((since, from)) = rc.playing else { return };
    let length = rc.length();
    let pos = from + ((now - since) as f32) * rc.speed;
    if pos >= length - 1e-3 {
        if rc.looping && length > 0.0 {
            rc.pos_s = 0.0;
            rc.playing = Some((now, 0.0));
        } else {
            rc.pos_s = length;
            rc.playing = None;
            return;
        }
    } else {
        rc.pos_s = pos;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(15));
}

/// Space, Left and Right for the player while the render is shown (not while typing).
pub(super) fn read_keys(ctx: &egui::Context, rc: &RenderCheck, acts: &mut Acts) {
    let Some(f) = rc.render_frames() else { return };
    if ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    let step = 1.0 / f.fps.max(1.0);
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = Some((rc.pos_s - step).max(0.0));
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = Some(rc.pos_s + step);
        }
    });
}

/// The render's inputs as lines to copy (as [`video::render_inputs_text`]): the render, each
/// picture it read and its motion video.
fn inputs_text(rc: &RenderCheck, render: &Path) -> String {
    let mut lines = vec![format!("Render: {}", render.display())];
    for (i, picture) in rc.pictures.iter().enumerate() {
        lines.push(format!("Picture {}: {}", i + 1, picture.display()));
    }
    match (&rc.motion, &rc.motion_named) {
        (Some(path), _) => lines.push(format!("Motion video: {}", path.display())),
        (None, Some(name)) => lines.push(format!("Motion video: {name} (not found)")),
        (None, None) => {}
    }
    lines.join("\n")
}

/// Carry out the render's acts (the Fix page does Use as the fix, the view and Start from its
/// prompt).
pub(super) fn apply(app: &mut AppState, ctx: &egui::Context, acts: &Acts) {
    let now = app.time;
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    let render_path = app.fix.render.render.as_ref().map(|m| m.path.clone());
    if acts.copy_prompt {
        ctx.copy_text(app.fix.render.prompt().trim().to_string());
        app.toast(ToastKind::Info, "The render's prompt copied to the clipboard");
    }
    if acts.copy_inputs {
        if let Some(render) = &render_path {
            ctx.copy_text(inputs_text(&app.fix.render, render));
            app.toast(ToastKind::Info, "The render's inputs copied to the clipboard");
        }
    }
    if acts.to_chat {
        if let Some(render) = render_path.clone() {
            crate::gui::chat::open_render(app, render);
            return;
        }
    }
    if acts.choose_render {
        let start = app.fix.render.render.as_ref().map(|m| m.path.clone());
        let picked =
            util::pick_file("Choose the ComfyUI render", "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref());
        if let Some(path) = picked {
            let empty = app.fix.versions.is_empty();
            open(app, path, empty, ctx);
            app.fix.render_view = true;
        }
    }
    if acts.choose_reference {
        let start = app.fix.render.saved.reference.clone();
        if let Some(path) = video_panel::pick_video(start.as_deref()) {
            let rc = &mut app.fix.render;
            let notes = watch::Saved::load(&watch::key_of(&path));
            rc.set_reference(path, Some(notes), "chosen", ffmpeg.as_deref(), ctx);
            let _ = rc.save();
        }
    }
    if let Some(tab) = acts.tab {
        app.fix.render.tab = tab;
    }
    if acts.edited {
        if let Err(e) = app.fix.render.save() {
            app.toast(ToastKind::Error, e);
        }
    }
    let rc = &mut app.fix.render;
    if let Some(t) = acts.seek {
        rc.pos_s = t.clamp(0.0, rc.length());
        if rc.playing.is_some() {
            rc.playing = Some((now, rc.pos_s));
        }
    }
    if acts.toggle_play {
        rc.playing = match rc.playing {
            Some(_) => None,
            None => {
                if rc.pos_s >= rc.length() - 1e-3 {
                    rc.pos_s = 0.0;
                }
                Some((now, rc.pos_s))
            }
        };
    }
    if let Some(range) = acts.play_piece {
        rc.play = match rc.play {
            Some(p) if p.range == range => None,
            _ => Some(Play { range, since: now }),
        };
    }
    if acts.stop {
        if let Some(ask) = app.fix.render.run.take().and_then(|r| r.ask) {
            app.cancel(ask.id);
        }
    }
    if acts.watch_again {
        let rc = &mut app.fix.render;
        rc.saved.pieces.clear();
        rc.saved.diffs.clear();
        rc.saved.same.clear();
        start_run(app);
    }
    if acts.watch {
        start_run(app);
    }
    if acts.compare {
        start_compare(app);
    }
}

/// Bonsai is started when it is stopped and does not start by itself.
fn wake_bonsai(app: &AppState) {
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartForJob);
    }
}

fn start_run(app: &mut AppState) {
    let rc = &app.fix.render;
    if rc.run.is_some() || rc.pairs.is_empty() {
        return;
    }
    let total = rc.saved.steps_left(&rc.pieces());
    if total == 0 {
        start_compare(app);
        return;
    }
    if runtime::video_tools_dir(&app.config).is_none() {
        let text = format!("{} needs ffmpeg for video input: download it on the Watch page first.", app.model_name());
        app.fix.render.run_error = Some(text);
        return;
    }
    wake_bonsai(app);
    let rc = &mut app.fix.render;
    rc.run_error = None;
    rc.compare_error = None;
    rc.run = Some(Run { ask: None, clip: None, started: app.time, done: 0, total });
}

/// Send the next step of watching the render when none is on its way (then compare).
fn drive(app: &mut AppState, ffmpeg: Option<&Path>) {
    let rc = &mut app.fix.render;
    let name = rc.name();
    let shots = rc.pairs.iter().map(|p| p.render.shot).collect::<std::collections::BTreeSet<_>>().len();
    let pieces = rc.pieces();
    let render = rc.render.as_ref().map(|m| m.path.clone()).zip(rc.render_frames().cloned());
    let Some(run) = rc.run.as_mut() else { return };
    if run.ask.is_some() {
        return;
    }
    if let Some((k, slot)) = &run.clip {
        let k = *k;
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        run.clip = None;
        let stills = match &render {
            Some((_, f)) => watch::stills(f, &pieces[k]),
            None => Ok(Vec::new()),
        };
        let fps = render.as_ref().map_or(24.0, |(_, f)| f.fps);
        let clip = result.and_then(|path| ImageAttachment::video_from_file(&path).map_err(|e| format!("{e:#}")));
        match clip.and_then(|clip| stills.map(|s| (clip, s))) {
            Ok((clip, stills)) => {
                let moved = render.as_ref().and_then(|(_, f)| watch::picture_move(f, &pieces[k]));
                let messages = watch::body_messages(&name, shots, &pieces[k], clip, stills, fps, moved, watch::SLOW);
                send(app, k, Step::Body, messages, (0, watch::SLOW));
            }
            Err(e) => {
                rc.run = None;
                rc.run_error = Some(format!("The clip could not be made: {e}"));
            }
        }
        return;
    }
    let Some((k, step)) = rc.saved.next_step(&pieces) else {
        rc.run = None;
        start_compare(app);
        return;
    };
    let piece = pieces[k].clone();
    let Some((src, f)) = render else {
        rc.run = None;
        return;
    };
    match step {
        Step::Body => {
            let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
                rc.run = None;
                rc.run_error = Some(video::NO_FFMPEG.to_string());
                return;
            };
            let path = watch::clip_path(&src, &piece, watch::SLOW);
            let slot: Slot<Result<PathBuf, String>> = Arc::new(Mutex::new(None));
            let out = slot.clone();
            let work = move || {
                let ready = std::fs::metadata(&path).is_ok_and(|m| m.len() > 0);
                let result = match ready {
                    true => Ok(path),
                    false => video::encode_clip(&ffmpeg, &f, piece.first, piece.frames(), watch::SLOW, &path)
                        .map(|()| path)
                        .map_err(|e| format!("{e:#}")),
                };
                if let Ok(mut g) = out.lock() {
                    *g = Some(result);
                }
            };
            match std::thread::Builder::new().name("bh3-render-clip".into()).spawn(work) {
                Ok(_) => run.clip = Some((k, slot)),
                Err(e) => {
                    rc.run = None;
                    rc.run_error = Some(format!("Could not start ffmpeg: {e}"));
                }
            }
        }
        _ => {
            let picked = watch::pick_frames(piece.first, piece.last, watch::FRAMES);
            let images: Result<Vec<(usize, ImageAttachment)>, String> = picked
                .iter()
                .map(|&i| ImageAttachment::from_file(&f.frame(i)).map(|img| (i, img)).map_err(|e| format!("{e:#}")))
                .collect();
            match images {
                Ok(images) => {
                    let n = images.len();
                    let moved = watch::picture_move(&f, &piece);
                    let messages = watch::camera_messages(&name, shots, &piece, images, f.fps, moved);
                    send(app, k, Step::Camera, messages, (n, 0));
                }
                Err(e) => {
                    rc.run = None;
                    rc.run_error = Some(format!("The frames could not be read: {e}"));
                }
            }
        }
    }
}

fn send(app: &mut AppState, piece: usize, step: Step, messages: Vec<ChatMessage>, sent: (usize, u32)) {
    let id = app.submit(JobKind::Chat { messages, params: watch::params(step) });
    if let Some(run) = app.fix.render.run.as_mut() {
        run.ask = Some(Ask { id, piece, step, slow: sent.1, frames_sent: sent.0 });
    }
}

/// Bonsai compares the render's notes with Watch's notes of the video, piece by piece.
fn start_compare(app: &mut AppState) {
    let rc = &app.fix.render;
    if rc.compare.is_some() {
        return;
    }
    let Some(notes) = rc.ref_notes.as_ref() else { return };
    let pairs: Vec<improve::Compared> = rc
        .pairs
        .iter()
        .filter_map(|pair| {
            let p = &pair.render;
            let (reference, render) = (notes.pieces.get(pair.reference)?, rc.saved.get(p)?);
            Some(improve::Compared {
                label: format!("{:.2} to {:.2} s", p.start_s, p.end_s),
                reference: improve::notes(reference, p.start_s),
                render: improve::notes(render, p.start_s),
                reference_look: improve::look(reference),
                render_look: improve::look(render),
            })
        })
        .collect();
    if pairs.is_empty() {
        return;
    }
    // The prompt it was made from, else the version shown.
    let prompt = match rc.prompt().trim() {
        "" => app.fix.versions.get(app.fix.selected).map(|v| v.prompt.clone()).unwrap_or_default(),
        p => p.to_string(),
    };
    let messages = improve::compare_messages(&prompt, &pairs);
    wake_bonsai(app);
    let id = app.submit(JobKind::Chat { messages, params: improve::compare_params() });
    app.fix.render.compare = Some((id, app.time));
    app.fix.render.compare_error = None;
}

/// A result of watching or comparing the render (true when `ev` was one of them).
pub(super) fn on_event(app: &mut AppState, ev: &Event) -> bool {
    let rc = &mut app.fix.render;
    if let Some((ask_id, k, step, slow, frames_sent)) =
        rc.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.id, a.piece, a.step, a.slow, a.frames_sent))
    {
        match ev {
            Event::ChatDone { id, result } if *id == ask_id => {
                let pieces = rc.pieces();
                if let Some(run) = rc.run.as_mut() {
                    run.ask = None;
                    run.done += 1;
                }
                let text = bh3::motion_text::clean_answer(&result.content);
                let Some(piece) = pieces.get(k) else { return true };
                if text.is_empty() {
                    rc.run = None;
                    rc.run_error =
                        Some(format!("{}: {} gave an empty answer; watch again.", piece.label(), rc.model.mid()));
                    return true;
                }
                let entry = rc.saved.entry(piece);
                match step {
                    Step::Body => {
                        entry.body = watch::body_text(&text, slow);
                        entry.body_slow = slow;
                    }
                    _ => {
                        entry.camera = text;
                        entry.frames_sent = frames_sent;
                    }
                }
                if let Err(e) = rc.save() {
                    app.toast(ToastKind::Error, e);
                }
                return true;
            }
            Event::JobFailed { id, error } if *id == ask_id => {
                rc.run = None;
                rc.run_error = Some(error.clone());
                return true;
            }
            Event::JobCancelled(id) if *id == ask_id => {
                rc.run = None;
                return true;
            }
            Event::JobDelta { id, .. } | Event::JobPhase { id, .. } if *id == ask_id => return true,
            _ => {}
        }
    }
    let Some((cid, _)) = rc.compare else { return false };
    match ev {
        Event::ChatDone { id, result } if *id == cid => {
            rc.compare = None;
            let (diffs, same) = improve::parse_diffs(&result.content);
            if diffs.is_empty() && same.is_empty() {
                rc.compare_error = Some(format!("{}'s answer had no DIFF or SAME line: compare again.", rc.model));
                return true;
            }
            rc.saved.diffs = diffs;
            rc.saved.same = same;
            rc.tab = Tab::Diffs;
            app.fix.render_view = true;
            if let Err(e) = app.fix.render.save() {
                app.toast(ToastKind::Error, e);
            }
            true
        }
        Event::JobFailed { id, error } if *id == cid => {
            rc.compare = None;
            rc.compare_error = Some(error.clone());
            true
        }
        Event::JobCancelled(id) if *id == cid => {
            rc.compare = None;
            true
        }
        Event::JobDelta { id, .. } | Event::JobPhase { id, .. } if *id == cid => true,
        _ => false,
    }
}
