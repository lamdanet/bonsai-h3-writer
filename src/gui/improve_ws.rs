//! Improve workspace: a ComfyUI render made from a Watch prompt, beside the video it copies, and
//! the prompt fixed from what the render got wrong ([`bh3::improve`]). Steps on the left like the
//! Watch page:
//!
//! 1. **Render**: choose or drop it. Its ComfyUI metadata gives the prompt (v1) and the motion
//!    video (found in the input folder next to the output folder); Watch's notes of that video
//!    are what the render should copy.
//! 2. **Side by side**: the reference and the render play together (click or Space, a frame
//!    back / on, speed, Loop), the reference from where the prompt's clip starts.
//! 3. **What's off**: Bonsai watches the render as Watch watched the reference - each piece's
//!    people from the clip, its camera from still frames - then compares the two notes piece by
//!    piece and lists the differences (`DIFF:` lines) to tick; and the user's own words.
//! 4. **Plan the fix**: the ticked differences and the words go to Bonsai as one fix, planned
//!    first as on the Fix page (options with their changes, ideas, ask again); Fix now skips it.
//!    Any section may change.
//! 5. **Prompt**: every fix is a version (v1 the render's prompt), with its check and Copy; a
//!    render of the new version starts the next round.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::fix_plan;
use bh3::gen::{ChatMessage, ImageAttachment, Mode};
use bh3::improve::{self, Pair, Version};
use bh3::lint::{self, LintContext};
use bh3::runtime;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames, RenderInfo};
use bh3::watch::{self, Piece, Step};
use bh3::writer::WriteJob;
use eframe::egui::{self, CornerRadius, Key, Margin, Modifiers, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::fix_ws::planning::{self, PlanAct, Planning};
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::watch_ws::steps::{self, Card, Look};
use super::widgets::{self, icons};
use super::write;

type Slot<T> = Arc<Mutex<Option<T>>>;

/// Frames kept as textures after they were shown.
const KEEP_TEXTURES: usize = 160;
const SPEEDS: [(f32, &str); 3] = [(1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// A piece's player beside its notes (points).
const PIECE_PLAYER: egui::Vec2 = egui::vec2(150.0, 220.0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Side,
    Notes,
    Diffs,
    Plan,
    Prompt,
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

pub struct ImproveState {
    key: String,
    saved: improve::Saved,
    render: Option<Media>,
    reference: Option<Media>,
    /// The render's ComfyUI metadata being read.
    info: Option<Slot<Result<RenderInfo, String>>>,
    /// Watch's notes of the reference video.
    ref_notes: Option<watch::Saved>,
    pairs: Vec<Pair>,
    run: Option<Run>,
    run_error: Option<String>,
    compare: Option<(JobId, f64)>,
    compare_error: Option<String>,
    planning: Option<Planning>,
    /// The fix being written: its job, when it started, the fix and the version it fixes.
    fixing: Option<(JobId, f64, String, usize)>,
    fix_error: Option<String>,
    /// The version shown (and fixed next).
    selected: usize,
    tab: Tab,
    /// A prompt pasted when the render has none.
    paste: String,
    // The player.
    pos_s: f32,
    playing: Option<(f64, f32)>,
    speed: f32,
    looping: bool,
    /// A piece's player on What Bonsai saw.
    play: Option<super::watch_ws::Play>,
    shown: VecDeque<String>,
    /// Finished steps opened again (Change), by number.
    opened: [bool; 6],
    env_checked: bool,
}

impl Default for ImproveState {
    fn default() -> Self {
        Self {
            key: String::new(),
            saved: improve::Saved::default(),
            render: None,
            reference: None,
            info: None,
            ref_notes: None,
            pairs: Vec::new(),
            run: None,
            run_error: None,
            compare: None,
            compare_error: None,
            planning: None,
            fixing: None,
            fix_error: None,
            selected: 0,
            tab: Tab::Side,
            paste: String::new(),
            pos_s: 0.0,
            playing: None,
            speed: 1.0,
            looping: true,
            play: None,
            shown: VecDeque::new(),
            opened: [false; 6],
            env_checked: false,
        }
    }
}

impl ImproveState {
    fn render_frames(&self) -> Option<&PlayFrames> {
        self.render.as_ref().and_then(|m| m.frames.as_ref())
    }

    fn reference_frames(&self) -> Option<&PlayFrames> {
        self.reference.as_ref().and_then(|m| m.frames.as_ref())
    }

    fn length(&self) -> f32 {
        self.render_frames().map_or(0.0, |f| f.length_s)
    }

    /// Where the prompt's clip starts in the reference video (its first watched shot).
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

    fn busy(&self) -> bool {
        self.run.is_some() || self.compare.is_some() || self.fixing.is_some() || self.planning_running()
    }

    fn planning_running(&self) -> bool {
        self.planning.as_ref().is_some_and(|p| p.job_id().is_some())
    }

    /// The prompt of the version shown.
    fn prompt(&self) -> &str {
        self.saved.versions.get(self.selected).map_or("", |v| v.prompt.as_str())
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
    fn lint_ctx(&self) -> LintContext {
        let from_watch = self.ref_notes.as_ref().and_then(|n| {
            let request = bh3::video_prompt::request(&n.shots, &n.prompt)?;
            Some(bh3::request::context_from_text(Mode::R2v, &request))
        });
        from_watch.unwrap_or(LintContext { mode: Mode::R2v, ..LintContext::default() })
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
    match std::thread::Builder::new().name("bh3-improve-decode".into()).spawn(work) {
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

/// Open a render: what was kept for it, its frames, and its ComfyUI metadata (prompt and video).
fn open_render(app: &mut AppState, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    if let Some(ask) = app.improve.run.take().and_then(|r| r.ask) {
        app.cancel(ask.id);
    }
    let key = improve::key_of(&path);
    let mut saved = improve::Saved::load(&key).unwrap_or_default();
    saved.render = path.clone();
    let st = &mut app.improve;
    *st = ImproveState {
        speed: st.speed,
        looping: st.looping,
        env_checked: true,
        key,
        selected: saved.versions.len().saturating_sub(1),
        ..ImproveState::default()
    };
    st.render = Some(decode(&path, ffmpeg, ctx));
    if let Some(reference) = saved.reference.clone().filter(|p| p.is_file()) {
        open_reference(st, reference, ffmpeg, ctx);
    }
    st.saved = saved;
    if let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) {
        let slot: Slot<Result<RenderInfo, String>> = Arc::new(Mutex::new(None));
        let (out, repaint, src) = (slot.clone(), ctx.clone(), path);
        let work = move || {
            let result = video::render_info(&ffmpeg, &src).map_err(|e| format!("{e:#}"));
            if let Ok(mut g) = out.lock() {
                *g = Some(result);
            }
            repaint.request_repaint();
        };
        if std::thread::Builder::new().name("bh3-improve-info".into()).spawn(work).is_ok() {
            st.info = Some(slot);
        }
    }
    st.tab = Tab::Side;
}

/// The reference video: its frames and Watch's notes of it.
fn open_reference(st: &mut ImproveState, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    let notes = watch::Saved::load(&watch::key_of(&path));
    st.ref_notes = (!notes.pieces.is_empty()).then_some(notes);
    st.saved.reference = Some(path.clone());
    st.reference = Some(decode(&path, ffmpeg, ctx));
    st.pairs.clear();
}

/// The metadata arrived: v1 from its prompt, the reference from its motion video.
fn poll_info(app: &mut AppState, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    let st = &mut app.improve;
    let Some(slot) = &st.info else { return };
    let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
    st.info = None;
    let Ok(info) = result else { return };
    if st.saved.versions.is_empty() {
        if let Some(prompt) = info.prompt.filter(|p| !p.trim().is_empty()) {
            st.saved.versions.push(Version { prompt, ..Version::default() });
            st.selected = 0;
        }
    }
    if st.reference.is_none() {
        let render = st.render.as_ref().map(|m| m.path.clone());
        let found = info.video.zip(render).and_then(|(name, render)| video::comfy_input_file(&render, &name));
        if let Some(path) = found {
            open_reference(st, path, ffmpeg, ctx);
        }
    }
    let _ = st.save();
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    // `BH3_IMPROVE_RENDER=<file>` (screenshots and tests): open that render once.
    if !app.improve.env_checked {
        app.improve.env_checked = true;
        if let Some(path) = std::env::var_os("BH3_IMPROVE_RENDER").map(PathBuf::from) {
            open_render(app, path, ffmpeg.as_deref(), ctx);
        }
    }
    let dropped = ctx.input(|i| video_panel::dropped_video(&i.raw.dropped_files));
    if let Some(path) = dropped.filter(|_| !app.improve.busy()) {
        open_render(app, path, ffmpeg.as_deref(), ctx);
    }
    poll_info(app, ffmpeg.as_deref(), ctx);
    let st = &mut app.improve;
    let mut arrived = false;
    for m in [st.render.as_mut(), st.reference.as_mut()].into_iter().flatten() {
        arrived |= poll_media(m);
    }
    if arrived {
        st.pair_up();
    }
    let now = app.time;
    play_clock(&mut app.improve, now, ctx);
    if app.improve.play.is_some() || app.improve.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
    drive(app, ffmpeg.as_deref());

    let blocked = write::bonsai_blocked(app);
    let mut acts = Acts::default();
    read_keys(ctx, &app.improve, &mut acts);
    egui::SidePanel::left("improve-steps")
        .resizable(false)
        .exact_width(340.0)
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("improve-steps-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left_panel(ui, &mut app.improve, now, &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.improve, now, blocked.as_deref(), &mut acts));
    apply(app, ctx, ffmpeg.as_deref(), acts);
    let shown = &mut app.improve.shown;
    while shown.len() > KEEP_TEXTURES {
        if let Some(uri) = shown.pop_front() {
            ctx.forget_image(&uri);
        }
    }
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose_render: bool,
    choose_reference: bool,
    use_paste: bool,
    watch: bool,
    watch_again: bool,
    stop: bool,
    compare: bool,
    plan: bool,
    fix_now: bool,
    plan_act: Option<PlanAct>,
    cancel_fix: bool,
    copy: Option<usize>,
    select: Option<usize>,
    tab: Option<Tab>,
    open_step: Option<(usize, bool)>,
    seek: Option<f32>,
    toggle_play: bool,
    play_piece: Option<(usize, usize)>,
    edited: bool,
}

// ---------------------------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------------------------

fn left_panel(ui: &mut Ui, st: &mut ImproveState, now: f64, acts: &mut Acts) {
    let has_render = st.render_frames().is_some();
    let has_prompt = !st.saved.versions.is_empty();
    let ready = has_render && has_prompt;
    let done_or = |done: bool, open: Look| if done { Look::Done } else { open };
    // ① Render
    let note = match (&st.render, has_prompt) {
        (None, _) => "Choose the ComfyUI render of a Watch prompt, or drop it on the window.".to_string(),
        (Some(m), _) if m.decoding.is_some() => "Reading the render's frames...".to_string(),
        (Some(_), false) => "No prompt in the render's metadata: paste the prompt it was made from.".to_string(),
        (Some(_), true) => format!("{} · {:.2} s · v1 from its metadata", st.name(), st.length()),
    };
    let card = Card { n: 1, title: "Render", look: done_or(ready, Look::Open), note: &note, opened: st.opened[1] };
    if let Some(open) = steps::card(ui, card, |ui| render_body(ui, st, acts)) {
        acts.open_step = Some((1, open));
    }
    // ② Side by side
    let has_ref = st.reference_frames().is_some();
    let (look, note) = match (ready, has_ref) {
        (false, _) => (Look::Later, "After the render.".to_string()),
        (true, false) => (Look::Open, "Choose the video the render copies (its motion video).".to_string()),
        (true, true) => (Look::Done, "Play them side by side in the middle: Side by side.".to_string()),
    };
    let card = Card { n: 2, title: "Side by side", look, note: &note, opened: st.opened[2] };
    if let Some(open) = steps::card(ui, card, |ui| reference_body(ui, st, acts)) {
        acts.open_step = Some((2, open));
    }
    // ③ What's off
    let found = !st.saved.diffs.is_empty() || !st.saved.own.trim().is_empty();
    let (look, note) = match (ready, found) {
        (false, _) => (Look::Later, "After the render."),
        (true, false) => (
            Look::Open,
            "Let Bonsai watch the render as Watch watched the video and list what differs, or write what you saw.",
        ),
        (true, true) => (Look::Done, "Tick what to fix in the middle: Differences."),
    };
    let card = Card { n: 3, title: "What's off", look, note, opened: st.opened[3] || (ready && found) };
    if let Some(open) = steps::card(ui, card, |ui| off_body(ui, st, now, acts)) {
        acts.open_step = Some((3, open));
    }
    // ④ Plan the fix
    let fix = improve::fix_text(&st.saved.diffs, &st.saved.own);
    let (look, note) = match (ready, fix.is_empty()) {
        (true, false) => (Look::Open, "Bonsai plans the fix first: pick an option, then the prompt is written."),
        (true, true) => (Look::Later, "After you tick a difference or write what you saw."),
        _ => (Look::Later, "After the render."),
    };
    let card = Card { n: 4, title: "Fix", look, note, opened: false };
    steps::card(ui, card, |ui| fix_body(ui, st, &fix, now, acts));
    // ⑤ Prompt
    let fixed = st.saved.versions.len() > 1;
    let note = match fixed {
        true => format!(
            "v{} is the newest: render it, then drop the render here for the next round.",
            st.saved.versions.len()
        ),
        false => "After the fix.".to_string(),
    };
    let card =
        Card { n: 5, title: "Prompt", look: if fixed { Look::Open } else { Look::Later }, note: &note, opened: false };
    steps::card(ui, card, |ui| prompt_body(ui, st, acts));
}

fn render_body(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    ui.horizontal(|ui| {
        let choose = ui.add_enabled(!st.busy(), egui::Button::new(format!("{} Choose render...", icons::FOLDER)));
        if choose.on_hover_text("Or drop it on the window").clicked() {
            acts.choose_render = true;
        }
    });
    if let Some(e) = st.render.as_ref().and_then(|m| m.error.as_ref()) {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    if st.render.is_some() && st.saved.versions.is_empty() && st.info.is_none() {
        ui.label(RichText::new("The prompt the render was made from:").small());
        ui.add(TextEdit::multiline(&mut st.paste).desired_rows(4).desired_width(f32::INFINITY));
        if ui.add_enabled(!st.paste.trim().is_empty(), egui::Button::new("Use this prompt")).clicked() {
            acts.use_paste = true;
        }
    }
}

fn reference_body(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    match &st.reference {
        Some(m) => {
            let name = m.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(format!("Copies {name}")).small()).truncate())
                .on_hover_text(m.path.display().to_string());
            if let Some(e) = &m.error {
                ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
            }
        }
        None => {
            ui.label(RichText::new("The render's metadata names no video found in ComfyUI's input folder.").small());
        }
    }
    match &st.ref_notes {
        Some(n) => {
            let text = format!("Watch's notes of it: {} piece(s) watched.", n.pieces.len());
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        None if st.reference.is_some() => {
            let text = "Watch has not watched this video: watch it on the Watch page first to compare with it (your \
                        own words work without).";
            ui.label(RichText::new(text).small().color(Palette::WARN));
        }
        None => {}
    }
    if ui.add_enabled(!st.busy(), egui::Button::new(format!("{} Choose the video...", icons::FOLDER)).small()).clicked()
    {
        acts.choose_reference = true;
    }
}

fn off_body(ui: &mut Ui, st: &mut ImproveState, now: f64, acts: &mut Acts) {
    let watched = st.saved.steps_left(&st.pieces()) == 0 && !st.pairs.is_empty();
    match &st.run {
        Some(run) => {
            let fraction = if run.total > 0 { run.done as f32 / run.total as f32 } else { 0.0 };
            let what = run.ask.as_ref().map_or("making the clip", |a| match a.step {
                Step::Body => "watching the people (the clip)",
                Step::Camera => "watching the camera (the frames)",
                Step::Merge => "merging",
            });
            let secs = widgets::fmt_secs((now - run.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("{what} · {}/{} · {secs}", run.done, run.total)));
            if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        }
        None if st.compare.is_some() => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(13.0));
                let secs = widgets::fmt_secs((now - st.compare.map_or(now, |c| c.1)).max(0.0) as u64);
                ui.label(RichText::new(format!("comparing the render with the video... {secs}")).small());
            });
        }
        None => {
            let can = st.ref_notes.is_some() && !st.pairs.is_empty() && !st.busy();
            let label = if watched { "Compare again" } else { "Let Bonsai watch the render" };
            let tip = match st.ref_notes.is_some() {
                true => {
                    "Bonsai watches each piece of the render (people, then camera) and compares it with Watch's \
                         notes of the video"
                }
                false => "Watch's notes of the video are needed: watch it on the Watch page",
            };
            let resp = widgets::primary_button(ui, &format!("{} {label}", icons::WATCH), can).on_hover_text(tip);
            if resp.clicked() {
                if watched {
                    acts.compare = true;
                } else {
                    acts.watch = true;
                }
            }
            if watched && ui.add_enabled(!st.busy(), egui::Button::new("Watch the render again").small()).clicked() {
                acts.watch_again = true;
            }
        }
    }
    for e in [&st.run_error, &st.compare_error].into_iter().flatten() {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    ui.add_space(6.0);
    ui.label(RichText::new("What you saw (optional)").small().strong());
    let hint = "e.g. she should turn to face the camera at the start; the camera should circle her";
    let resp =
        ui.add(TextEdit::multiline(&mut st.saved.own).hint_text(hint).desired_rows(3).desired_width(f32::INFINITY));
    if resp.lost_focus() && resp.changed() || resp.changed() {
        acts.edited = true;
    }
    let ticked = st.saved.diffs.iter().filter(|d| d.ticked).count();
    if !st.saved.diffs.is_empty() {
        let text = format!("{} difference(s), {ticked} ticked", st.saved.diffs.len());
        if ui.link(text).clicked() {
            acts.tab = Some(Tab::Diffs);
        }
    }
}

fn fix_body(ui: &mut Ui, st: &mut ImproveState, fix: &str, now: f64, acts: &mut Acts) {
    let ready = !fix.is_empty() && !st.saved.versions.is_empty() && !st.busy();
    ui.label(RichText::new(format!("Fixes v{}.", st.selected + 1)).small().color(Palette::TEXT_DIM));
    ui.horizontal(|ui| {
        if widgets::primary_button(ui, &format!("{} Plan the fix", icons::THINK), ready).clicked() {
            acts.plan = true;
        }
        let now_btn = ui.add_enabled(ready, egui::Button::new("Fix now"));
        if now_btn.on_hover_text("Write the fix without a plan").clicked() {
            acts.fix_now = true;
        }
    });
    if let Some((_, since, _, from)) = &st.fixing {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(13.0));
            let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
            ui.label(
                RichText::new(format!("writing v{} from v{}... {secs}", st.saved.versions.len() + 1, from + 1)).small(),
            );
            if ui.small_button("Cancel").clicked() {
                acts.cancel_fix = true;
            }
        });
    }
    if let Some(e) = &st.fix_error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    if st.planning.is_some() && ui.link("The plan (middle)").clicked() {
        acts.tab = Some(Tab::Plan);
    }
}

fn prompt_body(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    ui.horizontal_wrapped(|ui| {
        for (i, v) in st.saved.versions.iter().enumerate() {
            let score = v.score.map(|s| format!(" · {s}")).unwrap_or_default();
            if ui.selectable_label(st.selected == i, format!("v{}{score}", i + 1)).clicked() {
                acts.select = Some(i);
            }
        }
    });
    if ui.button(format!("{} Copy v{}", icons::COPY, st.selected + 1)).clicked() {
        acts.copy = Some(st.selected);
    }
}

// ---------------------------------------------------------------------------------------------
// The middle
// ---------------------------------------------------------------------------------------------

fn middle(ui: &mut Ui, st: &mut ImproveState, now: f64, blocked: Option<&str>, acts: &mut Acts) {
    ui.horizontal(|ui| {
        let tabs = [
            (Tab::Side, "Side by side"),
            (Tab::Notes, "What Bonsai saw"),
            (Tab::Diffs, "Differences"),
            (Tab::Plan, "Plan"),
            (Tab::Prompt, "Prompt"),
        ];
        for (tab, label) in tabs {
            if tab == Tab::Plan && st.planning.is_none() {
                continue;
            }
            if ui.selectable_label(st.tab == tab, label).clicked() {
                acts.tab = Some(tab);
            }
        }
    });
    widgets::thin_separator(ui);
    ui.add_space(6.0);
    match st.tab {
        Tab::Side => side_tab(ui, st, acts),
        Tab::Notes => notes_tab(ui, st, now, acts),
        Tab::Diffs => diffs_tab(ui, st, acts),
        Tab::Plan => match st.planning.as_mut() {
            Some(p) => {
                if let Some(act) = planning::view(ui, p, now, blocked) {
                    acts.plan_act = Some(act);
                }
            }
            None => {
                ui.label("No plan.");
            }
        },
        Tab::Prompt => prompt_tab(ui, st, acts),
    }
}

/// The reference and the render side by side at the player's time, the timeline and controls.
fn side_tab(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    let Some(f) = st.render_frames().cloned() else {
        ui.centered_and_justified(|ui| {
            ui.label(RichText::new("Choose a render (left), or drop it here").color(Palette::TEXT_DIM));
        });
        return;
    };
    let reference = st.reference_frames().cloned();
    let offset = st.ref_offset();
    let h = (ui.available_height() - 90.0).clamp(160.0, 620.0);
    let w = (ui.available_width() - 12.0) / 2.0;
    ui.horizontal_top(|ui| {
        if let Some(r) = &reference {
            let i = r.index_at(offset + st.pos_s);
            view(ui, &r.frame(i), &format!("The video it copies · {:.2} s", offset + st.pos_s), w, h, st, acts);
            ui.add_space(12.0);
        }
        let i = f.index_at(st.pos_s);
        view(ui, &f.frame(i), &format!("The render · {:.2} s", st.pos_s), w, h, st, acts);
    });
    ui.add_space(4.0);
    // The timeline: click or drag to move the player.
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 22.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect.shrink2(egui::vec2(0.0, 6.0)), CornerRadius::same(4), Palette::INPUT);
    for p in &st.pairs {
        let x = rect.left() + p.render.start_s / f.length_s.max(1e-3) * rect.width();
        painter.line_segment(
            [egui::pos2(x, rect.top() + 4.0), egui::pos2(x, rect.bottom() - 4.0)],
            Stroke::new(1.0_f32, Palette::WARN),
        );
    }
    let px = rect.left() + (st.pos_s / f.length_s.max(1e-3)).clamp(0.0, 1.0) * rect.width();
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
            acts.seek = Some((st.pos_s - step).max(0.0));
        }
        let (icon, tip) =
            if st.playing.is_some() { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::RIGHT, "A frame on (Right)").clicked() {
            acts.seek = Some(st.pos_s + step);
        }
        for (speed, label) in SPEEDS {
            if ui.selectable_label((st.speed - speed).abs() < 1e-3, label).clicked() {
                st.speed = speed;
                acts.seek = Some(st.pos_s);
            }
        }
        ui.checkbox(&mut st.looping, "Loop");
        ui.label(RichText::new(format!("{:.2} / {:.2} s", st.pos_s, f.length_s)).small().color(Palette::TEXT_DIM));
    });
    if reference.is_none() {
        ui.label(RichText::new("The video the render copies is not open (step 2).").small().color(Palette::WARN));
    }
}

/// One picture as big as fits, its title above; a click plays or pauses.
fn view(ui: &mut Ui, path: &Path, title: &str, w: f32, h: f32, st: &mut ImproveState, acts: &mut Acts) {
    ui.allocate_ui_with_layout(egui::vec2(w, h), egui::Layout::top_down(egui::Align::Center), |ui| {
        ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
        let uri = util::file_uri(path);
        remember(&mut st.shown, &uri);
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
fn notes_tab(ui: &mut Ui, st: &mut ImproveState, now: f64, acts: &mut Acts) {
    let Some(f) = st.render_frames().cloned() else { return };
    if st.pairs.is_empty() {
        let text = match st.ref_notes {
            Some(_) => "The render and Watch's notes do not overlap.",
            None => "Watch's notes of the video are needed to compare (step 2).",
        };
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    }
    let pairs = st.pairs.clone();
    ScrollArea::vertical().id_salt("improve-notes").auto_shrink([false, false]).show(ui, |ui| {
        for pair in &pairs {
            let p = &pair.render;
            widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("{:.2} - {:.2} s", p.start_s, p.end_s)).strong());
                ui.horizontal_top(|ui| {
                    if super::watch_ws::player(ui, &f, (p.first, p.last), st.play, now, PIECE_PLAYER, &mut st.shown) {
                        acts.play_piece = Some((p.first, p.last));
                    }
                    let col = ((ui.available_width() - 12.0) / 2.0).max(120.0);
                    let reference = st
                        .ref_notes
                        .as_ref()
                        .and_then(|n| n.pieces.get(pair.reference))
                        .map(|r| improve::notes(r, p.start_s))
                        .unwrap_or_default();
                    let render = st.saved.get(p).map(|r| improve::notes(r, p.start_s)).unwrap_or_default();
                    for (title, text) in [("The video (Watch)", reference), ("The render (Bonsai)", render)] {
                        ui.allocate_ui_with_layout(
                            egui::vec2(col, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(col);
                                ui.label(RichText::new(title).small().strong());
                                let shown = if text.is_empty() { "not watched yet".to_string() } else { text };
                                ui.add(egui::Label::new(RichText::new(shown).small()).wrap());
                            },
                        );
                    }
                });
            });
            ui.add_space(8.0);
        }
    });
}

/// The differences to tick, and what already matches.
fn diffs_tab(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    if st.saved.diffs.is_empty() {
        let text = match st.compare.is_some() {
            true => "Bonsai is comparing the render with the video...",
            false => "No differences yet: let Bonsai watch the render (step 3), or write what you saw.",
        };
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
    }
    ScrollArea::vertical().id_salt("improve-diffs").auto_shrink([false, false]).show(ui, |ui| {
        let mut seek = None;
        for d in st.saved.diffs.iter_mut() {
            widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut d.ticked, RichText::new(format!("{} · {}", d.when, d.part)).strong()).changed()
                    {
                        acts.edited = true;
                    }
                    if let Some(t) = start_of(&d.when) {
                        if ui.small_button("Show").on_hover_text("Both videos at that moment").clicked() {
                            seek = Some(t);
                        }
                    }
                });
                ui.label(RichText::new(format!("The video: {}", d.reference)).small());
                ui.label(RichText::new(format!("The render: {}", d.render)).small().color(Palette::WARN));
            });
            ui.add_space(6.0);
        }
        if let Some(t) = seek {
            acts.seek = Some(t);
            acts.tab = Some(Tab::Side);
        }
        if !st.saved.same.trim().is_empty() {
            ui.label(
                RichText::new(format!("{} Copied well: {}", icons::CHECK, st.saved.same)).small().color(Palette::OK),
            );
        }
    });
}

/// `0.25-0.75 s` -> 0.25.
fn start_of(when: &str) -> Option<f32> {
    when.split(['-', ' ', '–']).next().and_then(|t| t.trim().parse::<f32>().ok())
}

/// The version shown: the fix that made it, the prompt and its check.
fn prompt_tab(ui: &mut Ui, st: &mut ImproveState, acts: &mut Acts) {
    let Some(v) = st.saved.versions.get(st.selected).cloned() else {
        ui.label(RichText::new("No prompt yet: the render's metadata gives v1.").color(Palette::TEXT_DIM));
        return;
    };
    let report = lint::lint(&v.prompt, &st.lint_ctx());
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("v{}", st.selected + 1)).strong());
        ui.label(
            RichText::new(format!("check {} · {} words", report.score, report.word_count)).color(Palette::TEXT_DIM),
        );
        if ui.button(format!("{} Copy", icons::COPY)).clicked() {
            acts.copy = Some(st.selected);
        }
    });
    if !v.fix.trim().is_empty() {
        ui.label(RichText::new(format!("Fix: {}", v.fix.trim())).small().color(Palette::TEXT_DIM));
    }
    for issue in report.issues.iter().take(6) {
        ui.label(RichText::new(format!("{} {}", icons::WARN, issue.message)).small().color(Palette::WARN));
    }
    ui.add_space(4.0);
    ScrollArea::vertical().id_salt("improve-prompt").auto_shrink([false, false]).show(ui, |ui| {
        let mut text = v.prompt.clone();
        ui.add(TextEdit::multiline(&mut text).desired_width(f32::INFINITY).interactive(true).code_editor());
    });
}

// ---------------------------------------------------------------------------------------------
// Player
// ---------------------------------------------------------------------------------------------

fn play_clock(st: &mut ImproveState, now: f64, ctx: &egui::Context) {
    let Some((since, from)) = st.playing else { return };
    let length = st.length();
    let pos = from + ((now - since) as f32) * st.speed;
    if pos >= length - 1e-3 {
        if st.looping && length > 0.0 {
            st.pos_s = 0.0;
            st.playing = Some((now, 0.0));
        } else {
            st.pos_s = length;
            st.playing = None;
            return;
        }
    } else {
        st.pos_s = pos;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(15));
}

fn read_keys(ctx: &egui::Context, st: &ImproveState, acts: &mut Acts) {
    let Some(f) = st.render_frames() else { return };
    if ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    let step = 1.0 / f.fps.max(1.0);
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = Some((st.pos_s - step).max(0.0));
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = Some(st.pos_s + step);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Acts and jobs
// ---------------------------------------------------------------------------------------------

fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, acts: Acts) {
    let now = app.time;
    if acts.choose_render {
        let start = app.improve.render.as_ref().map(|m| m.path.clone());
        if let Some(path) =
            util::pick_file("Choose the ComfyUI render", "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref())
        {
            open_render(app, path, ffmpeg, ctx);
        }
    }
    if acts.choose_reference {
        let start = app.improve.saved.reference.clone();
        if let Some(path) = video_panel::pick_video(start.as_deref()) {
            let st = &mut app.improve;
            open_reference(st, path, ffmpeg, ctx);
            let _ = st.save();
        }
    }
    if acts.use_paste {
        let st = &mut app.improve;
        let prompt = st.paste.trim().to_string();
        st.saved.versions.push(Version { prompt, ..Version::default() });
        st.selected = st.saved.versions.len() - 1;
        st.paste.clear();
        let _ = st.save();
    }
    if let Some(tab) = acts.tab {
        app.improve.tab = tab;
    }
    if let Some((n, open)) = acts.open_step {
        app.improve.opened[n] = open;
    }
    if let Some(i) = acts.select.filter(|i| *i < app.improve.saved.versions.len()) {
        app.improve.selected = i;
        app.improve.tab = Tab::Prompt;
    }
    if let Some(v) = acts.copy.and_then(|i| app.improve.saved.versions.get(i)) {
        ctx.copy_text(v.prompt.clone());
        app.toast(ToastKind::Ok, format!("v{} copied: paste it into ComfyUI's prompt", acts.copy.unwrap_or(0) + 1));
    }
    if acts.edited {
        if let Err(e) = app.improve.save() {
            app.toast(ToastKind::Error, e);
        }
    }
    // The player.
    let st = &mut app.improve;
    if let Some(t) = acts.seek {
        st.pos_s = t.clamp(0.0, st.length());
        if st.playing.is_some() {
            st.playing = Some((now, st.pos_s));
        }
    }
    if acts.toggle_play {
        st.playing = match st.playing {
            Some(_) => None,
            None => {
                if st.pos_s >= st.length() - 1e-3 {
                    st.pos_s = 0.0;
                }
                Some((now, st.pos_s))
            }
        };
    }
    if let Some(range) = acts.play_piece {
        st.play = match st.play {
            Some(p) if p.range == range => None,
            _ => Some(super::watch_ws::Play { range, since: now }),
        };
    }
    // Bonsai.
    if acts.stop {
        if let Some(ask) = app.improve.run.take().and_then(|r| r.ask) {
            app.cancel(ask.id);
        }
    }
    if acts.watch_again {
        app.improve.saved.pieces.clear();
        app.improve.saved.diffs.clear();
        app.improve.saved.same.clear();
        start_run(app);
    }
    if acts.watch {
        start_run(app);
    }
    if acts.compare {
        start_compare(app);
    }
    if acts.plan {
        start_plan(app);
    }
    if acts.fix_now {
        let fix = improve::fix_text(&app.improve.saved.diffs, &app.improve.saved.own);
        let from = app.improve.selected;
        start_fix(app, from, fix, None);
    }
    match acts.plan_act {
        Some(PlanAct::Apply | PlanAct::AsWritten) => {
            let raw = matches!(acts.plan_act, Some(PlanAct::AsWritten));
            if let Some(p) = app.improve.planning.take() {
                let (fix, edits) = if raw { (p.fix.clone(), None) } else { (p.agreed(), Some(p.edits())) };
                start_fix(app, p.from, fix, edits);
                if app.improve.fixing.is_none() {
                    app.improve.planning = Some(p);
                }
            }
        }
        Some(PlanAct::Again) => {
            if let Some(why) = write::bonsai_blocked(app) {
                app.toast(ToastKind::Warn, why);
            } else {
                let st = &mut app.improve;
                let prompt =
                    st.saved.versions.get(st.planning.as_ref().map_or(0, |p| p.from)).map(|v| v.prompt.clone());
                if let (Some(p), Some(prompt)) = (st.planning.as_mut(), prompt) {
                    let messages = p.next_messages(&prompt);
                    let id = app.submit(JobKind::Chat { messages, params: fix_plan::params() });
                    if let Some(p) = app.improve.planning.as_mut() {
                        p.set_job(id, now);
                    }
                }
            }
        }
        Some(PlanAct::Cancel) => {
            if let Some(id) = app.improve.planning.take().and_then(|p| p.job_id()) {
                app.cancel(id);
            }
            app.improve.tab = Tab::Diffs;
        }
        None => {}
    }
    if acts.cancel_fix {
        if let Some((id, ..)) = app.improve.fixing.take() {
            app.cancel(id);
        }
    }
}

/// Bonsai is started when it is stopped and does not start by itself.
fn wake_bonsai(app: &AppState) {
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
}

fn start_run(app: &mut AppState) {
    let st = &app.improve;
    if st.run.is_some() || st.pairs.is_empty() {
        return;
    }
    let pieces = st.pieces();
    let total = st.saved.steps_left(&pieces);
    if total == 0 {
        start_compare(app);
        return;
    }
    if runtime::video_tools_dir(&app.config).is_none() {
        app.improve.run_error =
            Some("Bonsai needs ffmpeg for video input: download it on the Watch page first.".into());
        return;
    }
    wake_bonsai(app);
    let st = &mut app.improve;
    st.run_error = None;
    st.compare_error = None;
    st.run = Some(Run { ask: None, clip: None, started: app.time, done: 0, total });
}

/// Send the next step of watching the render when none is on its way (then compare).
fn drive(app: &mut AppState, ffmpeg: Option<&Path>) {
    let name = app.improve.name();
    let shots = app.improve.pairs.iter().map(|p| p.render.shot).collect::<std::collections::BTreeSet<_>>().len();
    let st = &mut app.improve;
    let pieces = st.pieces();
    let render = st.render.as_ref().map(|m| m.path.clone()).zip(st.render_frames().cloned());
    let Some(run) = st.run.as_mut() else { return };
    if run.ask.is_some() {
        return;
    }
    if let Some((k, slot)) = &run.clip {
        let k = *k;
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        run.clip = None;
        match result.and_then(|path| ImageAttachment::video_from_file(&path).map_err(|e| format!("{e:#}"))) {
            Ok(clip) => {
                let messages = watch::body_messages(&name, shots, &pieces[k], clip, watch::SLOW);
                send(app, k, Step::Body, messages, (0, watch::SLOW));
            }
            Err(e) => {
                st.run = None;
                st.run_error = Some(format!("The clip could not be made: {e}"));
            }
        }
        return;
    }
    let Some((k, step)) = st.saved.next_step(&pieces) else {
        st.run = None;
        start_compare(app);
        return;
    };
    let piece = pieces[k].clone();
    let Some((src, f)) = render else {
        st.run = None;
        return;
    };
    match step {
        Step::Body => {
            let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
                st.run = None;
                st.run_error = Some(video::NO_FFMPEG.to_string());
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
            match std::thread::Builder::new().name("bh3-improve-clip".into()).spawn(work) {
                Ok(_) => run.clip = Some((k, slot)),
                Err(e) => {
                    st.run = None;
                    st.run_error = Some(format!("Could not start ffmpeg: {e}"));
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
                    let messages = watch::camera_messages(&name, shots, &piece, images, f.fps);
                    send(app, k, Step::Camera, messages, (n, 0));
                }
                Err(e) => {
                    st.run = None;
                    st.run_error = Some(format!("The frames could not be read: {e}"));
                }
            }
        }
    }
}

fn send(app: &mut AppState, piece: usize, step: Step, messages: Vec<ChatMessage>, sent: (usize, u32)) {
    let id = app.submit(JobKind::Chat { messages, params: watch::params(step) });
    if let Some(run) = app.improve.run.as_mut() {
        run.ask = Some(Ask { id, piece, step, slow: sent.1, frames_sent: sent.0 });
    }
}

/// Bonsai compares the render's notes with Watch's notes of the video, piece by piece.
fn start_compare(app: &mut AppState) {
    let st = &app.improve;
    if st.compare.is_some() {
        return;
    }
    let Some(notes) = st.ref_notes.as_ref() else { return };
    let pairs: Vec<(String, String, String)> = st
        .pairs
        .iter()
        .filter_map(|pair| {
            let p = &pair.render;
            let reference = notes.pieces.get(pair.reference).map(|r| improve::notes(r, p.start_s))?;
            let render = st.saved.get(p).map(|r| improve::notes(r, p.start_s))?;
            Some((format!("{:.2} to {:.2} s", p.start_s, p.end_s), reference, render))
        })
        .collect();
    if pairs.is_empty() {
        return;
    }
    let messages = improve::compare_messages(st.prompt(), &pairs);
    wake_bonsai(app);
    let id = app.submit(JobKind::Chat { messages, params: improve::compare_params() });
    app.improve.compare = Some((id, app.time));
    app.improve.compare_error = None;
}

/// Plan the fix of the version shown (as the Fix page plans).
fn start_plan(app: &mut AppState) {
    let st = &app.improve;
    let fix = improve::fix_text(&st.saved.diffs, &st.saved.own);
    if fix.is_empty() || st.busy() || st.saved.versions.is_empty() {
        return;
    }
    if let Some(why) = write::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let from = st.selected;
    let messages = fix_plan::first_messages(st.prompt(), &fix);
    let id = app.submit(JobKind::Chat { messages: messages.clone(), params: fix_plan::params() });
    let st = &mut app.improve;
    st.planning = Some(Planning::new(from, fix, Some((id, app.time)), messages));
    st.tab = Tab::Plan;
}

/// Write version `from` again with `fix` (`edits`: the plan's agreed changes, written in alone).
fn start_fix(app: &mut AppState, from: usize, fix: String, edits: Option<String>) {
    let fix = fix.trim().to_string();
    let st = &app.improve;
    if fix.is_empty() || st.fixing.is_some() || from >= st.saved.versions.len() {
        return;
    }
    if let Some(why) = write::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let params = app.config.fix_params();
    let mut job = WriteJob::fix_of_prompt(&st.saved.versions[from].prompt, fix.clone(), st.lint_ctx(), params.clone());
    if let Some(edits) = edits.filter(|e| !e.trim().is_empty()) {
        job = job.focused(params);
        if let Some(focused) = job.focused.as_mut() {
            focused.edits = Some(edits);
        }
    }
    job.save_history = app.config.save_history;
    let id = app.submit(JobKind::Write(job));
    let st = &mut app.improve;
    st.fixing = Some((id, app.time, fix, from));
    st.fix_error = None;
}

pub fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.improve;
    if st.planning.as_mut().is_some_and(|p| planning::plan_event(p, ev)) {
        return;
    }
    // Watching the render.
    if let Some((ask_id, k, step, slow, frames_sent)) =
        st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.id, a.piece, a.step, a.slow, a.frames_sent))
    {
        match ev {
            Event::ChatDone { id, result } if *id == ask_id => {
                let pieces = st.pieces();
                if let Some(run) = st.run.as_mut() {
                    run.ask = None;
                    run.done += 1;
                }
                let text = bh3::motion_text::clean_answer(&result.content);
                let Some(piece) = pieces.get(k) else { return };
                if text.is_empty() {
                    st.run = None;
                    st.run_error = Some(format!("{}: Bonsai gave an empty answer; watch again.", piece.label()));
                    return;
                }
                let entry = st.saved.entry(piece);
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
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                }
                return;
            }
            Event::JobFailed { id, error } if *id == ask_id => {
                st.run = None;
                st.run_error = Some(error.clone());
                return;
            }
            Event::JobCancelled(id) if *id == ask_id => {
                st.run = None;
                return;
            }
            _ => {}
        }
    }
    // The comparison.
    if let Some((cid, _)) = st.compare {
        match ev {
            Event::ChatDone { id, result } if *id == cid => {
                st.compare = None;
                let (diffs, same) = improve::parse_diffs(&result.content);
                if diffs.is_empty() && same.is_empty() {
                    st.compare_error = Some("Bonsai's answer had no DIFF or SAME line: compare again.".into());
                    return;
                }
                st.saved.diffs = diffs;
                st.saved.same = same;
                st.tab = Tab::Diffs;
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                }
                return;
            }
            Event::JobFailed { id, error } if *id == cid => {
                st.compare = None;
                st.compare_error = Some(error.clone());
                return;
            }
            Event::JobCancelled(id) if *id == cid => {
                st.compare = None;
                return;
            }
            _ => {}
        }
    }
    // The fix.
    if let Some((fid, _, fix, _)) = st.fixing.clone() {
        match ev {
            Event::WriteDone { id, outcome } if *id == fid => {
                st.fixing = None;
                st.saved.versions.push(Version {
                    prompt: outcome.prompt.clone(),
                    fix,
                    score: Some(outcome.lint.score),
                });
                st.selected = st.saved.versions.len() - 1;
                st.tab = Tab::Prompt;
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                }
                app.toast(ToastKind::Ok, "The fixed prompt is the newest version: copy it into ComfyUI and render it");
            }
            Event::JobFailed { id, error } if *id == fid => {
                st.fixing = None;
                st.fix_error = Some(error.clone());
            }
            Event::JobCancelled(id) if *id == fid => st.fixing = None,
            _ => {}
        }
    }
}
