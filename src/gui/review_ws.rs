//! Review workspace: a render beside its reference video, shot by shot.
//!
//! Open a render: ComfyUI's metadata gives the prompt it was made from and its motion video (found
//! in the input folder next to the output folder, [`video::comfy_input_file`]); either can also
//! be picked or pasted. ffmpeg decodes both into small frames once ([`video::playback_frames`])
//! for the player: the timeline shows the prompt's shots and the notes, Space plays and pauses,
//! Left / Right step a frame, and the reference follows the render's time.
//!
//! **Check shots with Bonsai**: ffmpeg makes a still of each shot of the render at the prompt's
//! cut times ([`video::scan`]), Bonsai's framing questions read its shot size, facing and camera
//! height (a describe job with the role `VideoCamera`, cached), and [`camera::compare`] lists what
//! differs from the prompt's words. Notes at a frame are kept per render (`reviews\<key>.json` in
//! the config folder) and, with the check's findings, go to the Fix workspace as one fix.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};

use bh3::camera::{self, Gap, Spec};
use bh3::lengths;
use bh3::request::RefRole;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::variants;
use bh3::video::{self, PlayFrames, RenderInfo};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Key, Layout, Margin, Modifiers, RichText, ScrollArea, Sense, Stroke, TextEdit,
    Ui,
};
use serde::{Deserialize, Serialize};

use super::app::{AppState, ToastKind};
use super::theme::{self, Palette};
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

/// Height (px) of the decoded player frames.
const PLAY_HEIGHT: u32 = 360;
/// Frames of the player kept as textures (older ones are freed).
const KEEP_TEXTURES: usize = 72;
/// Folder of the saved reviews in the config folder.
const REVIEWS_DIR: &str = "reviews";

/// A finished decode: the frames, and the metadata of a render.
type Decoded = Result<(PlayFrames, Option<RenderInfo>), String>;

/// A video in the player.
struct Media {
    path: PathBuf,
    frames: Option<PlayFrames>,
    /// The decode running on its own thread (frames, and the metadata of a render).
    decoding: Option<Receiver<Decoded>>,
    error: Option<String>,
}

/// A note at a time of the render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    time_s: f32,
    text: String,
}

/// Bonsai's check of one shot of the render.
#[derive(Debug, Clone, Default)]
struct ShotCheck {
    job: Option<JobId>,
    /// Bonsai's framing of the shot ("medium shot from the thighs up, ...").
    found: Option<String>,
    error: Option<String>,
}

/// What is kept of a review between sessions.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    render: PathBuf,
    reference: Option<PathBuf>,
    prompt: String,
    notes: Vec<Note>,
    found: Vec<Option<String>>,
}

#[derive(Default)]
pub struct ReviewState {
    render: Option<Media>,
    reference: Option<Media>,
    prompt: String,
    /// Where the prompt came from ("the render's metadata", "the Write page").
    prompt_source: String,
    /// The render's frame on screen.
    frame: usize,
    /// Playing since (app time, frame then).
    playing: Option<(f64, usize)>,
    notes: Vec<Note>,
    note_text: String,
    checks: Vec<ShotCheck>,
    /// The ffmpeg job that makes the render's shot stills for a check.
    scan: Option<JobId>,
    check_error: Option<String>,
    /// The texture URIs shown lately (the oldest are freed).
    shown: Vec<String>,
    /// Save the review when the user stops changing it.
    dirty_since: Option<f64>,
    /// `BH3_REVIEW` (a render to open at start, for screenshot checks) was looked at.
    env_checked: bool,
    /// The prompt's shots and the camera they ask for (parsed when the prompt changes).
    parsed: Option<(String, Vec<variants::Shot>, Vec<Spec>)>,
    /// The newest video in ComfyUI's output folder (offered when no render is open).
    newest: Option<PathBuf>,
    /// What ComfyUI saved in the open render (its prompt and input files), once read.
    render_info: Option<RenderInfo>,
}

impl ReviewState {
    /// The prompt the render is reviewed against.
    pub(super) fn prompt_text(&self) -> &str {
        &self.prompt
    }

    fn shots(&mut self) -> (Vec<variants::Shot>, Vec<Spec>) {
        if self.parsed.as_ref().is_none_or(|(p, ..)| *p != self.prompt) {
            let shots = variants::parts(&self.prompt).map(|p| p.shots).unwrap_or_default();
            let specs = shots.iter().map(|s| camera::spec_of(&s.text)).collect();
            self.parsed = Some((self.prompt.clone(), shots, specs));
        }
        self.parsed.as_ref().map(|(_, s, c)| (s.clone(), c.clone())).unwrap_or_default()
    }

    fn render_frames(&self) -> Option<&PlayFrames> {
        self.render.as_ref().and_then(|m| m.frames.as_ref())
    }

    /// The render's time on screen.
    fn time(&self) -> f32 {
        self.render_frames().map_or(0.0, |f| self.frame as f32 / f.fps)
    }

    fn mark_dirty(&mut self, now: f64) {
        self.dirty_since = Some(now);
    }
}

/// The file of a render's saved review.
fn review_file(render: &Path) -> PathBuf {
    let key = video::frames_dir(render).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    bh3::config::config_dir().join(REVIEWS_DIR).join(format!("{key}.json"))
}

fn save_review(rs: &ReviewState) {
    let Some(render) = rs.render.as_ref() else { return };
    let saved = Saved {
        render: render.path.clone(),
        reference: rs.reference.as_ref().map(|m| m.path.clone()),
        prompt: rs.prompt.clone(),
        notes: rs.notes.clone(),
        found: rs.checks.iter().map(|c| c.found.clone()).collect(),
    };
    let path = review_file(&render.path);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(&saved) {
        let _ = std::fs::write(path, json);
    }
}

/// Decode `path` for the player on a thread of its own (and read a render's metadata).
fn decode(app: &AppState, path: &Path, with_info: bool) -> Receiver<Decoded> {
    let ffmpeg = app.config.ffmpeg_path.clone();
    let path = path.to_path_buf();
    let (tx, rx) = mpsc::channel();
    let work = move || {
        let result = video::require_ffmpeg(ffmpeg.as_deref())
            .and_then(|ff| {
                let frames = video::playback_frames(&ff, &path, PLAY_HEIGHT)?;
                let info = if with_info { video::render_info(&ff, &path).ok() } else { None };
                Ok((frames, info))
            })
            .map_err(|e| format!("{e:#}"));
        let _ = tx.send(result);
    };
    if std::thread::Builder::new().name("bh3-review-decode".into()).spawn(work).is_err() {
        let (tx, rx) = mpsc::channel();
        let _ = tx.send(Err("could not start the decode thread".to_string()));
        return rx;
    }
    rx
}

/// Open `path` as the render: its saved review comes back (notes, prompt, reference, checks).
fn open_render(app: &mut AppState, path: PathBuf) {
    let rx = decode(app, &path, true);
    let rs = &mut app.review;
    *rs = ReviewState {
        render: Some(Media { path: path.clone(), frames: None, decoding: Some(rx), error: None }),
        env_checked: true,
        ..ReviewState::default()
    };
    let saved: Option<Saved> =
        std::fs::read_to_string(review_file(&path)).ok().and_then(|text| serde_json::from_str(&text).ok());
    if let Some(saved) = saved {
        rs.prompt = saved.prompt;
        rs.prompt_source = "the saved review".to_string();
        rs.notes = saved.notes;
        rs.checks = saved.found.into_iter().map(|found| ShotCheck { found, ..ShotCheck::default() }).collect();
        if let Some(reference) = saved.reference.filter(|p| p.is_file()) {
            open_reference(app, reference);
        }
    }
}

/// The first visit: the review of last time comes back; without one, Write's prompt and the
/// video of the newest History entry made with one wait for a render (and the newest render in
/// ComfyUI's output folder is offered).
fn first_visit(app: &mut AppState) {
    let video = newest_history_video();
    let hints: Vec<PathBuf> = super::write::picture_paths(app).into_iter().chain(video.clone()).collect();
    let newest = newest_render(&hints);
    if let Some(render) = last_review() {
        open_render(app, render);
        app.review.newest = newest;
        return;
    }
    app.review.newest = newest;
    let latest = super::write::latest_prompt(app);
    if !latest.trim().is_empty() {
        app.review.prompt = latest.to_string();
        app.review.prompt_source = "the Write page".to_string();
    }
    if let Some(video) = video {
        open_reference(app, video);
    }
}

/// The reference video of the newest History entry written with one, when the file is still
/// there (read once, on the first visit).
fn newest_history_video() -> Option<PathBuf> {
    bh3::history::list().into_iter().find_map(|entry| {
        let spec = entry.spec?;
        spec.used_video().and_then(|v| v.path.clone()).filter(|p| p.is_file())
    })
}

/// The render of the review saved last, when it is still there.
fn last_review() -> Option<PathBuf> {
    let dir = bh3::config::config_dir().join(REVIEWS_DIR);
    let mut saved: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    saved.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    saved.into_iter().find_map(|(_, path)| {
        let review: Saved = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
        review.render.is_file().then_some(review.render)
    })
}

/// The newest video in ComfyUI's output folder: the `output` next to the `input` folder that
/// holds one of `hints` (her picture, the motion video), searched two folders deep.
fn newest_render(hints: &[PathBuf]) -> Option<PathBuf> {
    let output = hints.iter().find_map(|h| {
        h.ancestors()
            .find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("input")))?
            .parent()
            .map(|p| p.join("output"))
    })?;
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let mut dirs = vec![(output, 0)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir() {
                if depth < 2 {
                    dirs.push((path, depth + 1));
                }
                continue;
            }
            let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if !matches!(ext.as_str(), "mp4" | "webm" | "mov" | "mkv") {
                continue;
            }
            let Some(time) = e.metadata().ok().and_then(|m| m.modified().ok()) else { continue };
            if best.as_ref().is_none_or(|(t, _)| time > *t) {
                best = Some((time, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

fn open_reference(app: &mut AppState, path: PathBuf) {
    let rx = decode(app, &path, false);
    app.review.reference = Some(Media { path, frames: None, decoding: Some(rx), error: None });
}

/// Take a finished decode of `m`: `Some` once it is done, with the metadata of a render.
fn take_decode(m: &mut Media) -> Option<Option<RenderInfo>> {
    let rx = m.decoding.as_ref()?;
    let result = match rx.try_recv() {
        Ok(Ok((frames, info))) => {
            m.frames = Some(frames);
            Some(info)
        }
        Ok(Err(e)) => {
            m.error = Some(e);
            Some(None)
        }
        Err(mpsc::TryRecvError::Empty) => return None,
        Err(mpsc::TryRecvError::Disconnected) => {
            m.error = Some("the decode stopped".to_string());
            Some(None)
        }
    };
    m.decoding = None;
    result
}

/// Take the finished decodes; a render's metadata fills in the prompt and the reference video.
fn poll_decodes(app: &mut AppState) {
    let rs = &mut app.review;
    if let Some(m) = rs.reference.as_mut() {
        take_decode(m);
    }
    let Some(info) = rs.render.as_mut().and_then(take_decode).flatten() else { return };
    rs.render_info = Some(info.clone());
    if rs.prompt.trim().is_empty() {
        if let Some(prompt) = info.prompt {
            rs.prompt = prompt;
            rs.prompt_source = "the render's metadata".to_string();
        }
    }
    let render = rs.render.as_ref().map(|m| m.path.clone());
    if rs.reference.is_none() {
        let found = info.video.zip(render).and_then(|(name, render)| video::comfy_input_file(&render, &name));
        if let Some(path) = found {
            open_reference(app, path);
        }
    }
}

/// Bonsai checks every shot of the render: first ffmpeg makes its stills at the prompt's cuts.
fn start_check(app: &mut AppState) {
    let (shots, _) = app.review.shots();
    let Some(render) = app.review.render.as_ref().map(|m| m.path.clone()) else { return };
    if shots.is_empty() {
        app.toast(ToastKind::Warn, "The prompt has no [Shot N] lines to check against");
        return;
    }
    cancel_check(app);
    let id = app.new_job_id();
    let rs = &mut app.review;
    rs.scan = Some(id);
    rs.check_error = None;
    rs.checks = vec![ShotCheck::default(); shots.len()];
    let starts = shots.iter().map(|s| s.start_s).collect();
    app.send(Command::ScanVideo { id, video: render, starts: Some(starts), threshold: video::DEFAULT_THRESHOLD });
}

fn cancel_check(app: &mut AppState) {
    let ids: Vec<JobId> = app.review.checks.iter_mut().filter_map(|c| c.job.take()).collect();
    for id in ids {
        app.cancel(id);
    }
    app.review.scan = None;
}

pub fn on_event(app: &mut AppState, ev: &Event) {
    match ev {
        Event::VideoScanned { id, scan } if app.review.scan == Some(*id) => {
            app.review.scan = None;
            for (i, strip) in scan.strips.iter().enumerate() {
                let job = app.submit(JobKind::Describe {
                    image: strip.clone(),
                    role: RefRole::VideoCamera,
                    use_cache: true,
                    look: Default::default(),
                });
                if let Some(check) = app.review.checks.get_mut(i) {
                    *check = ShotCheck { job: Some(job), ..ShotCheck::default() };
                }
            }
        }
        Event::VideoScanFailed { id, error } if app.review.scan == Some(*id) => {
            app.review.scan = None;
            app.review.check_error = Some(error.clone());
        }
        Event::DescribeDone { id, outcome } => {
            let now = app.time;
            let rs = &mut app.review;
            if let Some(check) = rs.checks.iter_mut().find(|c| c.job == Some(*id)) {
                check.job = None;
                check.found = Some(outcome.description.clone());
                rs.mark_dirty(now);
            }
        }
        Event::JobFailed { id, error } => {
            if let Some(check) = app.review.checks.iter_mut().find(|c| c.job == Some(*id)) {
                check.job = None;
                check.error = Some(error.clone());
            }
        }
        Event::JobCancelled(id) => {
            if let Some(check) = app.review.checks.iter_mut().find(|c| c.job == Some(*id)) {
                check.job = None;
            }
        }
        _ => {}
    }
}

/// The fix the notes and the check's findings make, for the Fix workspace.
fn fix_text(rs: &mut ReviewState) -> String {
    let (shots, specs) = rs.shots();
    let shot_at = |t: f32| shots.iter().rposition(|s| s.start_s <= t + 0.001).map_or(1, |i| i + 1);
    let mut lines: Vec<String> = Vec::new();
    for note in &rs.notes {
        lines.push(format!(
            "- [Shot {}] ({}): {}",
            shot_at(note.time_s),
            lengths::shot_timestamp(note.time_s),
            note.text.trim()
        ));
    }
    for (i, check) in rs.checks.iter().enumerate() {
        let (Some(found), Some(asked)) = (&check.found, specs.get(i)) else { continue };
        for (gap, what) in camera::compare(asked, &camera::spec_of(found)) {
            if gap == Gap::Off {
                lines.push(format!("- [Shot {}] the camera: {what}; make it as the shot says.", i + 1));
            }
        }
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "Fix these shots - this is what the render showed:\n{}\nMake each shot's framing and movement clearer where it went wrong, and keep everything else as it is.",
        lines.join("\n")
    )
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct Actions {
    open_render: Option<PathBuf>,
    copy_prompt: bool,
    copy_inputs: bool,
    to_chat: bool,
    open_reference: Option<PathBuf>,
    remove_reference: bool,
    prompt_from_write: bool,
    check: bool,
    cancel_check: bool,
    to_fix: bool,
    seek: Option<usize>,
    toggle_play: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    if !app.review.env_checked {
        app.review.env_checked = true;
        match std::env::var_os("BH3_REVIEW") {
            Some(path) => open_render(app, PathBuf::from(path)),
            None => first_visit(app),
        }
    }
    poll_decodes(app);
    let now = app.time;
    let model = app.model_name();
    let mut acts = Actions::default();
    // Playing: the frame follows the clock.
    let clock = app.review.render_frames().map(|f| (f.fps, f.count));
    if let (Some((since, from)), Some((fps, count))) = (app.review.playing, clock) {
        let frame = from + ((now - since) * fps as f64) as usize;
        if frame + 1 >= count {
            app.review.frame = count.saturating_sub(1);
            app.review.playing = None;
        } else {
            app.review.frame = frame;
            ctx.request_repaint_after(std::time::Duration::from_secs_f32(1.0 / fps));
        }
    }
    if app.review.render.as_ref().is_some_and(|m| m.decoding.is_some())
        || app.review.reference.as_ref().is_some_and(|m| m.decoding.is_some())
    {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    read_keys(app, ctx, &mut acts);

    egui::SidePanel::left("review-left")
        .resizable(true)
        .default_width(300.0)
        .width_range(240.0..=440.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| left_panel(ui, &mut app.review, now, &mut acts));
    egui::SidePanel::right("review-right")
        .resizable(true)
        .default_width(330.0)
        .width_range(260.0..=480.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| shots_panel(ui, &mut app.review, &mut acts, &model));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(10)))
        .show(ctx, |ui| player(ui, &mut app.review, &mut acts));

    apply(app, ctx, acts);
    if app.review.dirty_since.is_some_and(|t| now - t > 1.5) {
        app.review.dirty_since = None;
        save_review(&app.review);
    }
}

/// Space plays / pauses, Left / Right step a frame (not while typing).
fn read_keys(app: &AppState, ctx: &egui::Context, acts: &mut Actions) {
    if ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    let Some(frames) = app.review.render_frames() else { return };
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = Some(app.review.frame.saturating_sub(1));
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = Some((app.review.frame + 1).min(frames.count.saturating_sub(1)));
        }
    });
}

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Actions) {
    if let Some(path) = acts.open_render {
        open_render(app, path);
    }
    if acts.copy_prompt {
        let prompt = app.review.prompt_text().trim().to_string();
        if prompt.is_empty() {
            app.toast(ToastKind::Warn, "No prompt to copy");
        } else {
            ctx.copy_text(prompt);
            app.toast(ToastKind::Info, "Prompt copied to the clipboard");
        }
    }
    if acts.copy_inputs {
        if let Some(render) = app.review.render.as_ref().map(|m| m.path.clone()) {
            let info = app.review.render_info.clone().unwrap_or_default();
            ctx.copy_text(video::render_inputs_text(&render, &info));
            app.toast(ToastKind::Info, "The render's inputs copied to the clipboard");
        }
    }
    if acts.to_chat {
        if let Some(render) = app.review.render.as_ref().map(|m| m.path.clone()) {
            super::chat::open_render(app, render);
        }
    }
    if let Some(path) = acts.open_reference {
        open_reference(app, path);
        app.review.mark_dirty(app.time);
    }
    if acts.remove_reference {
        app.review.reference = None;
        app.review.mark_dirty(app.time);
    }
    if acts.prompt_from_write {
        let latest = super::write::latest_prompt(app);
        if latest.trim().is_empty() {
            app.toast(ToastKind::Warn, "Write has no prompt yet");
        } else {
            app.review.prompt = latest.to_string();
            app.review.prompt_source = "the Write page".to_string();
            app.review.checks.clear();
            app.review.mark_dirty(app.time);
        }
    }
    if acts.cancel_check {
        cancel_check(app);
    }
    if acts.check {
        start_check(app);
    }
    if let Some(frame) = acts.seek {
        app.review.frame = frame;
        if app.review.playing.is_some() {
            app.review.playing = Some((app.time, frame));
        }
    }
    if acts.toggle_play {
        let rs = &mut app.review;
        rs.playing = match rs.playing {
            Some(_) => None,
            None => {
                let last = rs.render_frames().map_or(0, |f| f.count.saturating_sub(1));
                let from = if rs.frame >= last { 0 } else { rs.frame };
                Some((app.time, from))
            }
        };
    }
    if acts.to_fix {
        let fix = fix_text(&mut app.review);
        if fix.is_empty() {
            app.toast(ToastKind::Info, "No notes and no camera findings to send");
        } else {
            let prompt = app.review.prompt.clone();
            super::fix_ws::open_prompt(app, &prompt, fix);
        }
    }
    // Free the textures of frames shown long ago.
    let rs = &mut app.review;
    while rs.shown.len() > KEEP_TEXTURES {
        let uri = rs.shown.remove(0);
        ctx.forget_image(&uri);
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn pick_video(title: &str, start: Option<&Path>) -> Option<PathBuf> {
    util::pick_file(title, "Videos", &video_panel::VIDEO_EXTENSIONS, start)
}

fn media_line(ui: &mut Ui, media: &Media) {
    let text = match (&media.frames, &media.decoding, &media.error) {
        (_, _, Some(e)) => (format!("{} {e}", icons::WARN), Palette::ERR),
        (Some(f), _, _) => (format!("{:.2} s · {} frames · {:.0} fps", f.length_s, f.count, f.fps), Palette::TEXT_DIM),
        (None, Some(_), _) => ("ffmpeg is decoding the frames...".to_string(), Palette::TEXT_DIM),
        _ => (String::new(), Palette::TEXT_DIM),
    };
    ui.add(
        egui::Label::new(RichText::new(media.path.display().to_string()).small().color(Palette::TEXT_FAINT)).truncate(),
    );
    if !text.0.is_empty() {
        ui.label(RichText::new(text.0).small().color(text.1));
    }
}

/// Copy the open render's prompt or inputs, or take it all to a new chat.
fn render_buttons(ui: &mut Ui, info: Option<&RenderInfo>, acts: &mut Actions) {
    ui.horizontal_wrapped(|ui| {
        let reading = info.is_none();
        if ui.small_button(format!("{} Copy prompt", icons::COPY)).on_hover_text("The prompt below").clicked() {
            acts.copy_prompt = true;
        }
        let tip = "The render, its seed, the pictures it read and its motion video, as lines of text";
        if ui
            .add_enabled(!reading, egui::Button::new(format!("{} Copy inputs", icons::COPY)).small())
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
}

fn left_panel(ui: &mut Ui, rs: &mut ReviewState, now: f64, acts: &mut Actions) {
    ScrollArea::vertical().id_salt("review-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
        widgets::panel(ui, "review-render", "Render", true, |ui| {
            ui.horizontal(|ui| {
                let name = rs.render.as_ref().map_or("No render yet".to_string(), |m| file_name(&m.path));
                ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let tip = "A video ComfyUI made: its prompt and motion video are read from it";
                    if ui.small_button("Open...").on_hover_text(tip).clicked() {
                        acts.open_render = pick_video("Open a render", rs.render.as_ref().map(|m| m.path.as_path()));
                    }
                });
            });
            match &rs.render {
                Some(m) => {
                    media_line(ui, m);
                    render_buttons(ui, rs.render_info.as_ref(), acts);
                }
                None => {
                    ui.label(
                        RichText::new(
                            "Open a video ComfyUI made (or drop it here): the prompt and the motion video are read \
                             from it when ComfyUI saved its workflow in the file.",
                        )
                        .small()
                        .color(Palette::TEXT_DIM),
                    );
                    if let Some(newest) = &rs.newest {
                        let text = format!("{} Open the newest render: {}", icons::PLAY, file_name(newest));
                        if ui.button(text).on_hover_text(newest.display().to_string()).clicked() {
                            acts.open_render = Some(newest.clone());
                        }
                    }
                }
            }
        });
        widgets::panel(ui, "review-reference", "Reference video", true, |ui| {
            ui.horizontal(|ui| {
                let name = rs.reference.as_ref().map_or("None".to_string(), |m| file_name(&m.path));
                ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if rs.reference.is_some()
                        && widgets::icon_button(ui, icons::CLOSE, "Remove the reference video").clicked()
                    {
                        acts.remove_reference = true;
                    }
                    if ui.small_button("Open...").on_hover_text("The video the render should move like").clicked() {
                        let start = rs.reference.as_ref().or(rs.render.as_ref()).map(|m| m.path.as_path());
                        acts.open_reference = pick_video("Open the reference video", start);
                    }
                });
            });
            if let Some(m) = &rs.reference {
                media_line(ui, m);
            }
        });
        let (shots, _) = rs.shots();
        let title = match shots.len() {
            0 => "Prompt".to_string(),
            n => format!("Prompt  ·  {n} shots"),
        };
        widgets::panel(ui, "review-prompt", &title, false, |ui| {
            if !rs.prompt_source.is_empty() {
                ui.label(RichText::new(format!("From {}.", rs.prompt_source)).small().color(Palette::TEXT_DIM));
            }
            if ui.small_button("Take the Write page's prompt").clicked() {
                acts.prompt_from_write = true;
            }
            let edit = ui.add(
                TextEdit::multiline(&mut rs.prompt)
                    .id_salt("review-prompt-text")
                    .font(egui::TextStyle::Monospace)
                    .desired_rows(10)
                    .desired_width(f32::INFINITY)
                    .hint_text("Paste the prompt the render was made from"),
            );
            if edit.changed() {
                rs.prompt_source = "your text".to_string();
                rs.mark_dirty(now);
            }
        });
        notes_panel(ui, rs, now, acts);
    });
}

fn notes_panel(ui: &mut Ui, rs: &mut ReviewState, now: f64, acts: &mut Actions) {
    let (shots, _) = rs.shots();
    let shot_at = |t: f32| shots.iter().rposition(|s| s.start_s <= t + 0.001).map_or(1, |i| i + 1);
    let title = match rs.notes.len() {
        0 => "Notes".to_string(),
        n => format!("Notes  ·  {n}"),
    };
    let time = rs.time();
    widgets::panel(ui, "review-notes", &title, true, |ui| {
        let mut remove = None;
        let mut seek = None;
        for (i, note) in rs.notes.iter().enumerate() {
            ui.horizontal_top(|ui| {
                let stamp = format!("{} · {}", lengths::shot_timestamp(note.time_s), shot_at(note.time_s));
                if ui.small_button(stamp).on_hover_text("Go to this frame (shot number after the time)").clicked() {
                    seek = Some(note.time_s);
                }
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if widgets::icon_button(ui, icons::TRASH, "Delete the note").clicked() {
                        remove = Some(i);
                    }
                    ui.add(egui::Label::new(&note.text).wrap());
                });
            });
        }
        if let Some(i) = remove {
            rs.notes.remove(i);
            rs.mark_dirty(now);
        }
        if let (Some(t), Some(frames)) = (seek, rs.render_frames()) {
            acts.seek = Some(frames.index_at(t));
        }
        let field = ui.add(
            TextEdit::multiline(&mut rs.note_text)
                .id_salt("review-note")
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text("What is wrong in this frame, e.g. she turns around"),
        );
        let enter = field.has_focus() && ui.input(|i| i.key_pressed(Key::Enter) && !i.modifiers.shift);
        let add = ui
            .add_enabled(
                rs.render_frames().is_some(),
                egui::Button::new(format!("{} Add at {}", icons::NOTE, lengths::shot_timestamp(time))),
            )
            .on_hover_text("Add the note at the frame on screen (Enter in the field)");
        if (add.clicked() || enter) && !rs.note_text.trim().is_empty() && rs.render_frames().is_some() {
            let text = rs.note_text.trim().to_string();
            rs.notes.push(Note { time_s: time, text });
            rs.notes.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
            rs.note_text.clear();
            rs.mark_dirty(now);
        }
        ui.add_space(4.0);
        let can_fix = !rs.prompt.trim().is_empty();
        let send = ui
            .add_enabled(can_fix, egui::Button::new(format!("{} Send to Fix", icons::FIX)))
            .on_hover_text("The notes and the camera findings become one fix of the prompt in the Fix workspace")
            .on_disabled_hover_text("The prompt is needed to fix it");
        if send.clicked() {
            acts.to_fix = true;
        }
    });
}

/// The two players, the timeline and the controls.
fn player(ui: &mut Ui, rs: &mut ReviewState, acts: &mut Actions) {
    if let Some(path) = ui.input(|i| video_panel::dropped_video(&i.raw.dropped_files)) {
        if rs.render.is_none() {
            acts.open_render = Some(path);
        } else {
            acts.open_reference = Some(path);
        }
    }
    let Some(frames) = rs.render_frames().cloned() else {
        ui.centered_and_justified(|ui| {
            let text = match rs.render.as_ref() {
                Some(m) if m.decoding.is_some() => "ffmpeg is decoding the render...".to_string(),
                Some(m) => m.error.clone().unwrap_or_default(),
                None => "Open a render (or drop it here) to play it beside its reference video".to_string(),
            };
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    };
    let time = rs.frame as f32 / frames.fps;
    let controls_h = 92.0;
    let avail = ui.available_size();
    let video_h = (avail.y - controls_h).max(120.0);
    let reference = rs.reference.as_ref().and_then(|m| m.frames.clone());
    let columns = if rs.reference.is_some() { 2 } else { 1 };
    let col_w = ((avail.x - 12.0 * (columns - 1) as f32) / columns as f32).max(1.0);
    ui.horizontal_top(|ui| {
        let render_path = frames.frame(rs.frame);
        frame_view(ui, &render_path, "Render", col_w, video_h, &mut rs.shown);
        if let Some(m) = &rs.reference {
            ui.add_space(12.0);
            match &reference {
                Some(rf) => {
                    let path = rf.frame(rf.index_at(time));
                    frame_view(ui, &path, "Reference", col_w, video_h, &mut rs.shown);
                }
                None => {
                    let text = m.error.clone().unwrap_or_else(|| "ffmpeg is decoding the reference...".to_string());
                    ui.allocate_ui(egui::vec2(col_w, video_h), |ui| {
                        ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(Palette::TEXT_DIM)));
                    });
                }
            }
        }
    });
    ui.add_space(6.0);
    let (shots, _) = rs.shots();
    if let Some(frame) = timeline(ui, &frames, rs.frame, &shots, &rs.notes) {
        acts.seek = Some(frame);
    }
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let last = frames.count.saturating_sub(1);
        if widgets::icon_button(ui, icons::SKIP_BACK, "First frame").clicked() {
            acts.seek = Some(0);
        }
        if widgets::icon_button(ui, icons::LEFT, "One frame back (Left)").clicked() {
            acts.seek = Some(rs.frame.saturating_sub(1));
        }
        let (icon, tip) =
            if rs.playing.is_some() { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::RIGHT, "One frame on (Right)").clicked() {
            acts.seek = Some((rs.frame + 1).min(last));
        }
        if widgets::icon_button(ui, icons::SKIP_FORWARD, "Last frame").clicked() {
            acts.seek = Some(last);
        }
        let shot = shots.iter().rposition(|s| s.start_s <= time + 0.001).map(|i| i + 1);
        let mut text = format!(
            "{} / {}  ·  frame {} / {}",
            lengths::shot_timestamp(time),
            lengths::shot_timestamp(frames.length_s),
            rs.frame + 1,
            frames.count
        );
        if let Some(n) = shot {
            text.push_str(&format!("  ·  shot {n}"));
        }
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
    });
}

/// One frame, as big as fits, with its name above.
fn frame_view(ui: &mut Ui, path: &Path, title: &str, w: f32, h: f32, shown: &mut Vec<String>) {
    ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Center), |ui| {
        ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
        let uri = util::file_uri(path);
        if !shown.contains(&uri) {
            shown.push(uri.clone());
        }
        ui.add(egui::Image::new(uri).max_height(h - 20.0).max_width(w).corner_radius(CornerRadius::same(4)));
    });
}

/// The timeline: the shots as segments with their numbers, the notes as marks, the frame on
/// screen as a line. Returns the frame clicked or dragged to.
fn timeline(ui: &mut Ui, frames: &PlayFrames, frame: usize, shots: &[variants::Shot], notes: &[Note]) -> Option<usize> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let length = frames.length_s.max(0.001);
    let x_of = |t: f32| rect.left() + (t / length).clamp(0.0, 1.0) * rect.width();
    painter.rect_filled(rect, CornerRadius::same(4), Palette::WIDGET);
    let accent = theme::accent(ui.ctx());
    for (i, shot) in shots.iter().enumerate() {
        let end = shots.get(i + 1).map_or(length, |s| s.start_s);
        let seg =
            egui::Rect::from_min_max(egui::pos2(x_of(shot.start_s), rect.top()), egui::pos2(x_of(end), rect.bottom()));
        let fill = if i % 2 == 0 { accent.gamma_multiply(0.18) } else { accent.gamma_multiply(0.08) };
        painter.rect_filled(seg.shrink2(egui::vec2(0.5, 0.0)), CornerRadius::same(3), fill);
        painter.text(
            seg.left_top() + egui::vec2(5.0, 3.0),
            egui::Align2::LEFT_TOP,
            format!("{}", i + 1),
            egui::FontId::proportional(11.0),
            Palette::TEXT_DIM,
        );
    }
    for note in notes {
        let x = x_of(note.time_s);
        let tri = vec![
            egui::pos2(x - 4.0, rect.bottom()),
            egui::pos2(x + 4.0, rect.bottom()),
            egui::pos2(x, rect.bottom() - 8.0),
        ];
        painter.add(egui::Shape::convex_polygon(tri, Palette::WARN, Stroke::NONE));
    }
    let x = x_of(frame as f32 / frames.fps);
    painter
        .line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], Stroke::new(2.0_f32, Color32::WHITE));
    let pointer = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged())?;
    let t = ((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * length;
    Some(frames.index_at(t))
}

/// The prompt's shots: the camera each asks for, Bonsai's check of the render, what differs.
fn shots_panel(ui: &mut Ui, rs: &mut ReviewState, acts: &mut Actions, model: &bh3::runtime::ModelName) {
    let (shots, specs) = rs.shots();
    let checking = rs.scan.is_some() || rs.checks.iter().any(|c| c.job.is_some());
    ScrollArea::vertical().id_salt("review-right-scroll").auto_shrink([false, false]).show(ui, |ui| {
        widgets::panel(ui, "review-shots", &format!("Shots  ·  {}", shots.len()), true, |ui| {
            if shots.is_empty() {
                ui.label(RichText::new("The prompt's [Shot N] lines show here.").small().color(Palette::TEXT_DIM));
                return;
            }
            ui.horizontal(|ui| {
                let can = rs.render_frames().is_some() && !checking;
                let tip = model.fill(
                    "{model} reads each shot's framing in the render (shot size, facing, camera height; about 15 s a \
                     shot, cached) and says what differs from the prompt. It needs the GPU: close ComfyUI first.",
                );
                let check = egui::Button::new(format!("{} Check shots with {}", icons::SEARCH, model.mid()));
                if ui.add_enabled(can, check).on_hover_text(tip).clicked() {
                    acts.check = true;
                }
                if checking && ui.small_button("Cancel").clicked() {
                    acts.cancel_check = true;
                }
            });
            if rs.scan.is_some() {
                ui.label(RichText::new("ffmpeg is making the shots' stills...").small().color(Palette::TEXT_DIM));
            }
            if let Some(e) = &rs.check_error {
                ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
            }
            ui.add_space(4.0);
            let time = rs.time();
            for (i, shot) in shots.iter().enumerate() {
                let end = shots.get(i + 1).map(|s| s.start_s);
                let on_screen = time + 0.001 >= shot.start_s && end.is_none_or(|e| time < e);
                let frame = egui::Frame::new()
                    .fill(if on_screen { Palette::WIDGET } else { Palette::WIDGET.gamma_multiply(0.5) })
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 6));
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(format!("Shot {}", i + 1)).strong());
                        ui.label(
                            RichText::new(lengths::shot_timestamp(shot.start_s)).small().color(Palette::TEXT_FAINT),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.small_button("Go").on_hover_text("Show the middle of the shot").clicked() {
                                if let Some(frames) = rs.render_frames() {
                                    let mid = (shot.start_s + end.unwrap_or(frames.length_s)) / 2.0;
                                    acts.seek = Some(frames.index_at(mid));
                                }
                            }
                        });
                    });
                    let asked = specs.get(i).copied().unwrap_or_default();
                    ui.label(RichText::new(format!("Asked: {}", asked.summary())).small().color(Palette::TEXT_DIM))
                        .on_hover_text(shot.text.as_str());
                    match rs.checks.get(i) {
                        Some(c) if c.job.is_some() => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(11.0));
                                ui.label(RichText::new(model.fill("{model} is looking...")).small());
                            });
                        }
                        Some(ShotCheck { error: Some(e), .. }) => {
                            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
                        }
                        Some(ShotCheck { found: Some(found), .. }) => {
                            let found_spec = camera::spec_of(found);
                            ui.label(RichText::new(format!("Found: {}", found_spec.summary())).small())
                                .on_hover_text(found.as_str());
                            let gaps = camera::compare(&asked, &found_spec);
                            if gaps.is_empty() {
                                widgets_line(ui, icons::CHECK, Palette::OK, "matches");
                            }
                            for (gap, what) in gaps {
                                let color = if gap == Gap::Off { Palette::WARN } else { Palette::TEXT_DIM };
                                widgets_line(ui, if gap == Gap::Off { icons::WARN } else { icons::INFO }, color, &what);
                            }
                        }
                        _ => {}
                    }
                });
                ui.add_space(4.0);
            }
        });
    });
}

fn widgets_line(ui: &mut Ui, icon: &str, color: Color32, text: &str) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(icon).small().color(color));
        ui.label(RichText::new(text).small().color(color));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = include_str!("../../tests/fixtures/good_r2v_motion_app_5shots.txt");

    #[test]
    fn notes_and_camera_findings_make_one_fix() {
        let mut rs = ReviewState { prompt: PROMPT.to_string(), ..ReviewState::default() };
        assert!(fix_text(&mut rs).is_empty(), "nothing to send");
        rs.notes.push(Note { time_s: 5.2, text: "she turns away from the camera".into() });
        rs.checks = vec![ShotCheck::default(); 5];
        // Shot 5 asks for a low angle; the render's shot is at eye level.
        rs.checks[4].found =
            Some("medium shot from the thighs up, at a three-quarter angle, eye level, steady framing".into());
        let fix = fix_text(&mut rs);
        assert!(fix.starts_with("Fix these shots - this is what the render showed:"), "{fix}");
        assert!(fix.contains("- [Shot 3] (00:05.200): she turns away from the camera"), "{fix}");
        assert!(
            fix.contains("- [Shot 5] the camera: eye level instead of low angle; make it as the shot says."),
            "{fix}"
        );
    }

    #[test]
    fn a_review_is_saved_and_read_back() {
        let saved = Saved {
            render: PathBuf::from("r.mp4"),
            reference: Some(PathBuf::from("ref.mp4")),
            prompt: "p".into(),
            notes: vec![Note { time_s: 1.5, text: "n".into() }],
            found: vec![None, Some("wide".into())],
        };
        let json = serde_json::to_string(&saved).unwrap();
        let back: Saved = serde_json::from_str(&json).unwrap();
        assert_eq!((back.notes, back.found.len(), back.reference), (saved.notes, 2, saved.reference));
        let old: Saved = serde_json::from_str(r#"{"render": "r.mp4"}"#).unwrap();
        assert!(old.notes.is_empty(), "missing fields default");
    }
}
