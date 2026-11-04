//! Frames workspace: every frame of a video explained by Bonsai ([`bh3::frames`]), and the video
//! played at another frame rate to see what that rate keeps of the motion.
//!
//! - Left: the video (Choose or drop; ffmpeg decodes its frames once); the frame rate looked at
//!   (the video's own, or 24 / 16 / 12 / 8 / 6 / custom: the frame nearest each step is kept) with
//!   a real copy at that rate for the system player; the cuts (found by ffmpeg with a sensitivity,
//!   or added at the player's frame) and the shots, each ticked or left out; Bonsai's settings
//!   (frame size, frames per request, full details every N frames, pause when hot); Start / Stop /
//!   Continue with progress; Copy and Save.
//! - Middle: the player (the original beside the video at the chosen rate, each kept frame held
//!   until the next; speed 1x / 1/2x / 1/4x), the timeline with the range's two handles, the cuts
//!   and the explained frames, the range's fields and Loop, the filmstrip, the shown frame's
//!   explanation, and the frames as cards (picture, Details, Changed, Explain again), 24 a page.
//! - What is explained, copied and saved: the kept frames inside the range and in a ticked shot.
//! - A run sends one request per few frames (never across a cut) and saves after each answer:
//!   Stop (or a crash) loses at most the request on its way.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bh3::frames::{self, Batch, Check, Cuts, Export, FrameNotes};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames, VideoInfo};
use bh3::video_prep::{self, Fit, Prep};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Layout, Margin, Modifiers, Rect, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui,
};

use super::app::{AppState, ToastKind};
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

/// Frame cards on one page.
const PER_PAGE: usize = 24;
/// Frame textures kept loaded (older ones are freed).
const KEEP_TEXTURES: usize = 160;
/// With "Pause when hot": wait from this temperature until the GPU is down to [`COOL_C`].
const HOT_C: u32 = 87;
const COOL_C: u32 = 75;
const SPEEDS: [(f32, &str); 3] = [(1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// Height of the filmstrip's frames as decoded (px), and as shown (points).
const THUMB_H: u32 = 96;
const STRIP_IMG_H: f32 = 64.0;
/// ffmpeg's scene score a cut must pass (lower: more cuts, soft ones too).
const SENSITIVITY: std::ops::RangeInclusive<f32> = 0.05..=0.8;
/// How near (points) a press must be to a range handle to drag it.
const HANDLE_GRAB: f32 = 8.0;

/// The frame rate looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RateChoice {
    Original,
    Preset(u32),
    Custom,
}

/// What a drag on the timeline moves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Handle {
    Start,
    End,
    Position,
}

/// The frames, and the tiny ones of the filmstrip (`None` when ffmpeg could not make them).
type Decoded = Result<(VideoInfo, PlayFrames, Option<PlayFrames>), String>;
/// A copy's progress (seconds done) and result.
type CopyShared = Arc<Mutex<(f32, Option<Result<(), String>>)>>;
/// ffmpeg's cut times when it is done.
type Found = Arc<Mutex<Option<Result<Vec<f32>, String>>>>;

/// What the page was on, saved as it changes and reopened at the next start (the explanations and
/// cuts have their own files, saved as they come).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Session {
    video: PathBuf,
    side: u32,
    /// The rate asked for (`None`: the video's own).
    rate: Option<u32>,
    range: (usize, usize),
    looping: bool,
    pos_s: f32,
    page: usize,
}

fn session_path() -> PathBuf {
    bh3::config::config_dir().join("frames_session.json")
}

/// Loading a saved JSON: its video is found (or asked for), decoded, checked, then loaded.
struct Import {
    export: Export,
    json: PathBuf,
    stage: Stage,
}

enum Stage {
    /// The JSON's video is not where it was: Find the video.
    FindVideo,
    Decoding,
    /// Checked; `existing` explanations are saved for the video at this rate.
    Review {
        check: Check,
        existing: usize,
    },
}

/// What to do with a checked JSON.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Take {
    Replace,
    Merge,
    Cancel,
}

pub struct FramesState {
    src: Option<PathBuf>,
    info: Option<VideoInfo>,
    frames: Option<PlayFrames>,
    /// Every frame tiny, for the filmstrip.
    thumbs: Option<PlayFrames>,
    decoding: Option<Arc<Mutex<Option<Decoded>>>>,
    error: Option<String>,
    env_checked: bool,
    /// `BH3_FRAMES_START=1`: start the run when the frames are ready.
    env_start: bool,
    /// `BH3_FRAMES_FIND=1`: find the cuts when the frames are ready.
    env_find: bool,
    /// `BH3_FRAMES_RANGE=<a>-<b>`: the range once the frames are ready (frame numbers from 1).
    env_range: Option<(usize, usize)>,
    /// The last session, put back once its video's frames are ready.
    restore: Option<Session>,
    /// The session as last saved, and when.
    session_saved: Option<(Session, f64)>,
    import: Option<Import>,
    /// Longest side of the frames (px).
    side: u32,
    choice: RateChoice,
    custom_rate: u32,
    notes: Option<FrameNotes>,
    /// The range: its first and last frame (inclusive, frames of the whole video).
    range: (usize, usize),
    /// Play only the range, over and over.
    looping: bool,
    cuts: Cuts,
    /// Find cuts: ffmpeg on its thread, and when it started.
    finding: Option<(Found, f64)>,
    sensitivity: f32,
    cuts_error: Option<String>,
    /// Frames per request.
    batch: usize,
    /// Full details on every Nth kept frame (1: all), the change on all.
    details_every: usize,
    pause_hot: bool,
    run: Option<Run>,
    run_error: Option<String>,
    clear_armed: bool,
    /// An explanation was typed in: saved a moment later.
    dirty_since: Option<f64>,
    // The player.
    pos_s: f32,
    /// Playing since (app time, position then).
    playing: Option<(f64, f32)>,
    speed: f32,
    /// What the timeline drag moves.
    drag: Option<Handle>,
    shown: VecDeque<String>,
    page: usize,
    /// The frame the filmstrip last scrolled to (it follows the player).
    strip_held: Option<usize>,
    copy: Option<CopyJob>,
    copy_error: Option<String>,
}

impl Default for FramesState {
    fn default() -> Self {
        Self {
            src: None,
            info: None,
            frames: None,
            thumbs: None,
            decoding: None,
            error: None,
            env_checked: false,
            env_start: false,
            env_find: false,
            env_range: None,
            restore: None,
            session_saved: None,
            import: None,
            side: frames::DEFAULT_SIDE,
            choice: RateChoice::Original,
            custom_rate: 10,
            notes: None,
            range: (0, 0),
            looping: false,
            cuts: Cuts::default(),
            finding: None,
            sensitivity: video::DEFAULT_THRESHOLD,
            cuts_error: None,
            batch: frames::DEFAULT_BATCH,
            details_every: 1,
            pause_hot: false,
            run: None,
            run_error: None,
            clear_armed: false,
            dirty_since: None,
            pos_s: 0.0,
            playing: None,
            speed: 1.0,
            drag: None,
            shown: VecDeque::new(),
            page: 0,
            strip_held: None,
            copy: None,
            copy_error: None,
        }
    }
}

/// A run of requests (or one frame explained again).
struct Run {
    ask: Option<Ask>,
    started: f64,
    /// Seconds each answered request took.
    took: Vec<f64>,
    /// Waiting for the GPU to cool.
    cooling: bool,
    /// Answers in a row without a frame in them.
    failures: u32,
    /// Explain again: only this frame, once.
    single: Option<usize>,
}

/// The request on its way.
struct Ask {
    id: JobId,
    frames: Vec<usize>,
    /// Which of them were asked in the long form.
    full: Vec<bool>,
    since: f64,
    live: String,
}

/// A real copy at the chosen rate for the system player.
struct CopyJob {
    cancel: Arc<AtomicBool>,
    shared: CopyShared,
    length: f32,
    dst: PathBuf,
}

impl FramesState {
    /// The rate asked for (before comparing it with the video's own).
    fn asked_rate(&self) -> Option<u32> {
        match self.choice {
            RateChoice::Original => None,
            RateChoice::Preset(r) => Some(r),
            RateChoice::Custom => Some(self.custom_rate),
        }
    }

    /// The rate looked at: `None` when it is every frame.
    fn rate(&self) -> Option<u32> {
        let fps = self.frames.as_ref().map_or(0.0, |f| f.fps);
        frames::effective_rate(fps, self.asked_rate())
    }

    fn length(&self) -> f32 {
        self.frames.as_ref().map_or(0.0, |f| f.length_s)
    }

    fn fps(&self) -> f32 {
        self.frames.as_ref().map_or(0.0, |f| f.fps)
    }

    /// The video open on the page (the Watch page offers it).
    pub fn video(&self) -> Option<&Path> {
        self.src.as_deref()
    }

    fn count(&self) -> usize {
        self.frames.as_ref().map_or(0, |f| f.count)
    }

    /// Every kept frame of the video at the rate.
    fn kept_all(&self) -> Vec<usize> {
        self.frames.as_ref().map_or_else(Vec::new, |f| frames::kept_frames(f.count, f.fps, self.rate()))
    }

    /// The frame is in the range and in a ticked shot.
    fn in_use(&self, i: usize) -> bool {
        (self.range.0..=self.range.1).contains(&i) && self.cuts.used(i)
    }

    /// The kept frames that are explained, copied and saved.
    fn kept(&self, all: &[usize]) -> Vec<usize> {
        all.iter().copied().filter(|&i| self.in_use(i)).collect()
    }

    /// The range is the whole video.
    fn whole(&self) -> bool {
        self.range == (0, self.count().saturating_sub(1))
    }

    /// The range in seconds: from its first frame to the end of its last.
    fn range_secs(&self) -> (f32, f32) {
        let fps = self.fps();
        (frames::frame_time(self.range.0, fps), frames::frame_time(self.range.1 + 1, fps).min(self.length()))
    }

    /// The frame of the whole video the player is on.
    fn frame_here(&self) -> usize {
        self.frames.as_ref().map_or(0, |f| f.index_at(self.pos_s))
    }

    /// The session to save (once a video's frames are open).
    fn session(&self) -> Option<Session> {
        self.frames.as_ref()?;
        Some(Session {
            video: self.src.clone()?,
            side: self.side,
            rate: self.asked_rate(),
            range: self.range,
            looping: self.looping,
            pos_s: (self.pos_s * 10.0).round() / 10.0,
            page: self.page,
        })
    }

    /// Look at `rate` frames a second (`None`: the video's own).
    fn set_rate(&mut self, rate: Option<u32>) {
        self.choice = match rate {
            None => RateChoice::Original,
            Some(r) if frames::RATE_PRESETS.contains(&r) => RateChoice::Preset(r),
            Some(r) => {
                self.custom_rate = r;
                RateChoice::Custom
            }
        };
    }

    /// Frame `i`'s picture code (from the small filmstrip frames when there are any).
    fn code_of(&self, i: usize) -> Option<u64> {
        let f = self.thumbs.as_ref().or(self.frames.as_ref())?;
        frames::frame_code(&f.frame(i))
    }

    /// Open a video: its frames are decoded on a helper thread.
    fn open(&mut self, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
        *self = Self {
            side: self.side,
            choice: self.choice,
            custom_rate: self.custom_rate,
            batch: self.batch,
            details_every: self.details_every,
            pause_hot: self.pause_hot,
            speed: self.speed,
            sensitivity: self.sensitivity,
            env_checked: true,
            ..Self::default()
        };
        self.src = Some(path);
        self.decode(ffmpeg, ctx);
    }

    /// Decode the frames at the current size (reused when they were decoded before).
    fn decode(&mut self, ffmpeg: Option<&Path>, ctx: &egui::Context) {
        let Some(src) = self.src.clone() else { return };
        let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
            self.error = Some(video::NO_FFMPEG.to_string());
            return;
        };
        let slot: Arc<Mutex<Option<Decoded>>> = Arc::new(Mutex::new(None));
        let (out, repaint, side) = (slot.clone(), ctx.clone(), self.side);
        let work = move || {
            let result = frames::decode(&ffmpeg, &src, side)
                .map(|(info, frames)| (info, frames, video::playback_frames(&ffmpeg, &src, THUMB_H).ok()))
                .map_err(|e| format!("{e:#}"));
            if let Ok(mut g) = out.lock() {
                *g = Some(result);
            }
            repaint.request_repaint();
        };
        match std::thread::Builder::new().name("bh3-frames-decode".into()).spawn(work) {
            Ok(_) => {
                self.error = None;
                self.decoding = Some(slot);
            }
            Err(e) => self.error = Some(format!("Could not start ffmpeg: {e}")),
        }
    }

    /// Take the decoded frames when they are ready.
    fn poll_decode(&mut self) {
        let Some(slot) = &self.decoding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.decoding = None;
        match result {
            Ok((info, frames, thumbs)) => {
                let count = frames.count;
                let new_video = self.frames.as_ref().is_none_or(|f| f.count != count) || self.cuts.count != count;
                if new_video {
                    self.range = (0, count.saturating_sub(1));
                    if let Some(src) = &self.src {
                        self.cuts = Cuts::load(src, count);
                    }
                }
                if let Some((a, b)) = self.env_range.take() {
                    let last = count.saturating_sub(1);
                    self.range = (a.saturating_sub(1).min(last), b.saturating_sub(1).clamp(a.saturating_sub(1), last));
                }
                self.pos_s = self.pos_s.min(frames.length_s);
                self.info = Some(info);
                // The same frames, or none (the filmstrip then shows the big ones).
                self.thumbs = thumbs.filter(|t| t.count == count);
                self.frames = Some(frames);
                self.load_notes();
                self.page = self.page_of_player();
                // The session the page was on.
                if let Some(s) = self.restore.take() {
                    let last = count.saturating_sub(1);
                    self.range = (s.range.0.min(last), s.range.1.clamp(s.range.0.min(last), last));
                    self.looping = s.looping;
                    self.page = s.page;
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The card page with the frame the player shows.
    fn page_of_player(&self) -> usize {
        let Some(f) = &self.frames else { return 0 };
        let held = frames::held_frame(f.count, f.fps, self.rate(), self.pos_s);
        self.kept(&self.kept_all()).iter().position(|&i| i == held).map_or(0, |p| p / PER_PAGE)
    }

    /// The saved explanations for the video, size and rate.
    fn load_notes(&mut self) {
        self.notes = match (&self.src, &self.frames) {
            (Some(src), Some(f)) => Some(FrameNotes::load(src, f, self.side, self.rate())),
            _ => None,
        };
        self.clear_armed = false;
        self.page = 0;
    }

    fn save_notes(&mut self) -> Result<(), String> {
        self.dirty_since = None;
        match &self.notes {
            Some(n) => n.save().map_err(|e| format!("{e:#}")),
            None => Ok(()),
        }
    }

    fn save_cuts(&mut self) {
        if let Some(src) = &self.src {
            self.cuts_error = self.cuts.save(src).err().map(|e| format!("{e:#}"));
        }
    }

    /// The frames of the request on its way.
    fn asking(&self) -> &[usize] {
        self.run.as_ref().and_then(|r| r.ask.as_ref()).map_or(&[], |a| a.frames.as_slice())
    }

    /// Take ffmpeg's cut times when it is done: they replace the cuts.
    fn poll_find(&mut self) {
        let Some((slot, _)) = &self.finding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.finding = None;
        match result {
            Ok(times) => {
                let fps = self.fps();
                self.cuts.set_found(&times, fps);
                self.save_cuts();
            }
            Err(e) => self.cuts_error = Some(e),
        }
    }
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose: bool,
    choose_ffmpeg: bool,
    redecode: bool,
    rate_changed: bool,
    start: bool,
    stop: bool,
    again: Option<usize>,
    clear: bool,
    seek: Option<f32>,
    /// Show this page of frame cards.
    page: Option<usize>,
    /// The new range (first and last frame).
    range: Option<(usize, usize)>,
    /// Play the range from its start, looping.
    loop_range: bool,
    /// Stop looping (playing goes on to the end of the video).
    loop_off: bool,
    toggle_play: bool,
    find_cuts: bool,
    add_cut: Option<usize>,
    remove_cut: Option<usize>,
    clear_cuts: bool,
    /// Use (true) or leave out the shot starting at this frame.
    use_shot: Option<(usize, bool)>,
    copy_all: bool,
    save_txt: bool,
    save_json: bool,
    make_copy: bool,
    cancel_copy: bool,
    edited: bool,
    /// Open .json...: load saved explanations.
    open_json: bool,
    /// Find the video of the JSON being loaded.
    find_video: bool,
    /// Show this file in Explorer.
    reveal: Option<PathBuf>,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    // `BH3_FRAMES_VIDEO=<file>` (screenshots and tests): open that video once, at `BH3_FRAMES_RATE`
    // fps, the player at `BH3_FRAMES_AT` seconds, the range `BH3_FRAMES_RANGE=<a>-<b>` (frame
    // numbers from 1); `BH3_FRAMES_FIND=1` finds the cuts and `BH3_FRAMES_START=1` starts the run once
    // the frames are ready.
    if !app.frames.env_checked {
        app.frames.env_checked = true;
        let env = |key: &str| std::env::var(key).ok();
        if let Some(r) = env("BH3_FRAMES_RATE").and_then(|v| v.parse::<u32>().ok()) {
            app.frames.choice = match frames::RATE_PRESETS.contains(&r) {
                true => RateChoice::Preset(r),
                false => RateChoice::Custom,
            };
            app.frames.custom_rate = r;
        }
        if let Some(path) = std::env::var_os("BH3_FRAMES_VIDEO").map(PathBuf::from) {
            app.frames.open(path, ffmpeg.as_deref(), ctx);
            app.frames.pos_s = env("BH3_FRAMES_AT").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            app.frames.env_range = env("BH3_FRAMES_RANGE").and_then(|v| {
                let (a, b) = v.split_once('-')?;
                Some((a.trim().parse::<usize>().ok()?, b.trim().parse::<usize>().ok()?))
            });
            app.frames.env_start = env("BH3_FRAMES_START").is_some_and(|v| v.trim() == "1");
            app.frames.env_find = env("BH3_FRAMES_FIND").is_some_and(|v| v.trim() == "1");
        } else if let Some(json) = std::env::var_os("BH3_FRAMES_OPEN_JSON").map(PathBuf::from) {
            // `BH3_FRAMES_OPEN_JSON=<file>` (screenshots): Open .json... with that file.
            open_json(&mut app.frames, json, ffmpeg.as_deref(), ctx);
        } else {
            restore_session(&mut app.frames, ffmpeg.as_deref(), ctx);
        }
    }
    let dropped = ctx.input(|i| video_panel::dropped_video(&i.raw.dropped_files));
    if let Some(path) = dropped {
        if app.frames.run.is_none() {
            app.frames.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    app.frames.poll_decode();
    app.frames.poll_find();
    poll_import(&mut app.frames);
    if app.frames.env_find && app.frames.frames.is_some() {
        app.frames.env_find = false;
        start_find(app, ctx, ffmpeg.as_deref());
    }
    // Once the first server status is in (a start sent before it would not start Bonsai).
    if app.frames.env_start && app.frames.notes.is_some() && app.status.install_ok && app.frames.finding.is_none() {
        app.frames.env_start = false;
        start_run(app, None);
    }
    finish_copy(app);
    drive(app);

    let now = app.time;
    let mut acts = Acts::default();
    play_clock(&mut app.frames, now, ctx);
    let busy = app.frames.decoding.is_some() || app.frames.copy.is_some() || app.frames.finding.is_some();
    if busy || app.frames.run.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    read_keys(app, ctx, &mut acts);

    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    let has_ffmpeg = ffmpeg.is_some();
    egui::SidePanel::left("frames-left")
        .resizable(true)
        .default_width(340.0)
        .width_range(300.0..=460.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("frames-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left_panel(ui, &mut app.frames, has_ffmpeg, temp, now, &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(10)))
        .show(ctx, |ui| middle(ui, &mut app.frames, &mut acts));

    let take = import_window(ctx, &app.frames);
    apply(app, ctx, ffmpeg.as_deref(), acts);
    if let Some(take) = take {
        finish_import(app, take);
    }
    save_session(&mut app.frames, now);
    if app.frames.dirty_since.is_some_and(|t| now - t > 1.5) {
        if let Err(e) = app.frames.save_notes() {
            app.toast(ToastKind::Error, e);
        }
    }
    let st = &mut app.frames;
    while st.shown.len() > KEEP_TEXTURES {
        if let Some(uri) = st.shown.pop_front() {
            ctx.forget_image(&uri);
        }
    }
}

/// Playing: the position follows the clock; with Loop it goes back to the range's start at its end.
fn play_clock(st: &mut FramesState, now: f64, ctx: &egui::Context) {
    let Some((since, from)) = st.playing else { return };
    let length = st.length();
    let (lo, hi) = if st.looping { st.range_secs() } else { (0.0, length) };
    let pos = from + ((now - since) as f32) * st.speed;
    if pos >= hi - 1e-4 {
        if st.looping && hi > lo {
            st.pos_s = lo;
            st.playing = Some((now, lo));
        } else {
            st.pos_s = hi.min(length);
            st.playing = None;
            return;
        }
    } else {
        st.pos_s = pos;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(15));
}

/// Space plays / pauses, Left / Right step a kept frame, I / O set the range's start / end, C adds
/// a cut, L loops (not while typing).
fn read_keys(app: &AppState, ctx: &egui::Context, acts: &mut Acts) {
    let st = &app.frames;
    if st.frames.is_none() || ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    let here = st.frame_here();
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = step(st, -1);
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = step(st, 1);
        }
        if i.consume_key(Modifiers::NONE, Key::I) {
            acts.range = Some((here.min(st.range.1), st.range.1));
        }
        if i.consume_key(Modifiers::NONE, Key::O) {
            acts.range = Some((st.range.0, here.max(st.range.0)));
        }
        if i.consume_key(Modifiers::NONE, Key::C) && st.run.is_none() {
            acts.add_cut = Some(here);
        }
        if i.consume_key(Modifiers::NONE, Key::L) {
            if st.looping {
                acts.loop_off = true;
            } else {
                acts.loop_range = true;
            }
        }
    });
}

/// The time of the kept frame before (`dir` -1) or after (+1) the one shown.
fn step(st: &FramesState, dir: i32) -> Option<f32> {
    let f = st.frames.as_ref()?;
    let all = st.kept_all();
    let shown = frames::held_frame(f.count, f.fps, st.rate(), st.pos_s);
    let pos = all.iter().position(|&i| i == shown)?;
    let next = if dir < 0 { pos.checked_sub(1)? } else { pos + 1 };
    all.get(next).map(|&i| frames::frame_time(i, f.fps) + 1e-3)
}

// ---------------------------------------------------------------------------------------------
// Left panel
// ---------------------------------------------------------------------------------------------

fn left_panel(ui: &mut Ui, st: &mut FramesState, has_ffmpeg: bool, temp: Option<u32>, now: f64, acts: &mut Acts) {
    let running = st.run.is_some();
    if !has_ffmpeg {
        ui.label(RichText::new(format!("{} {}", icons::WARN, video::NO_FFMPEG)).small().color(Palette::WARN));
        if ui.button("Choose ffmpeg.exe...").clicked() {
            acts.choose_ffmpeg = true;
        }
        ui.add_space(6.0);
    }

    widgets::panel(ui, "frames-video", "Video", true, |ui| {
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!running, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
            if choose.on_hover_text("Or drop a video on the window").clicked() {
                acts.choose = true;
            }
            let open = ui.add_enabled(!running, egui::Button::new(format!("{} Open .json...", icons::FILE_TEXT)));
            let tip = "Load explanations saved as .json (Copy and save > .json): its video opens, and the frames are \
                       checked against it";
            if open.on_hover_text(tip).clicked() {
                acts.open_json = true;
            }
        });
        if let Some(Import { export, stage: Stage::FindVideo, .. }) = &st.import {
            let text = format!(
                "The JSON's video is not at {} any more. Find it (the frames are checked against the JSON).",
                export.video.display()
            );
            ui.label(RichText::new(text).small().color(Palette::WARN));
            if ui.button(format!("{} Find the video...", icons::FOLDER)).clicked() {
                acts.find_video = true;
            }
        }
        if matches!(&st.import, Some(Import { stage: Stage::Decoding, .. })) {
            let text = "Opening the JSON's video: its frames are checked when they are ready.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        match &st.src {
            Some(p) => {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
                    .on_hover_text(p.display().to_string());
            }
            None => {
                ui.label(RichText::new("No video yet - choose one or drop it here").color(Palette::TEXT_DIM));
            }
        }
        if let (Some(i), Some(f)) = (&st.info, &st.frames) {
            let text =
                format!("{:.2} s · {}x{} · {:.2} fps · {} frames", f.length_s, i.width, i.height, f.fps, f.count);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if st.decoding.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new("ffmpeg is decoding every frame...").small().color(Palette::TEXT_DIM));
            });
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
    });
    let Some((count, fps)) = st.frames.as_ref().map(|f| (f.count, f.fps)) else { return };

    widgets::panel(ui, "frames-rate", "Frame rate", true, |ui| {
        let before = st.asked_rate();
        let mut options: Vec<(RateChoice, String)> = vec![(RateChoice::Original, format!("{fps:.0}"))];
        options.extend(frames::RATE_PRESETS.iter().map(|&r| (RateChoice::Preset(r), r.to_string())));
        options.push((RateChoice::Custom, "Other".to_string()));
        let options: Vec<(RateChoice, &str)> = options.iter().map(|(c, s)| (*c, s.as_str())).collect();
        ui.add_enabled_ui(!running, |ui| {
            segmented(ui, &mut st.choice, &options);
            if st.choice == RateChoice::Custom {
                ui.horizontal(|ui| {
                    ui.label("Frames a second");
                    ui.add(egui::DragValue::new(&mut st.custom_rate).range(frames::RATES).suffix(" fps"));
                });
            }
        });
        if st.asked_rate() != before {
            acts.rate_changed = true;
        }
        let kept = st.kept_all().len();
        let text = match st.rate() {
            None => format!("Every frame: {count}, 1/{fps:.0} s apart (the video's own rate)."),
            Some(r) => format!("{kept} of {count} frames, 1/{r} s apart: the frame nearest each step is kept."),
        };
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        if st.asked_rate().is_some() && st.rate().is_none() {
            let text = "Not lower than the video's own rate: every frame.";
            ui.label(RichText::new(text).small().color(Palette::WARN));
        }
        if let Some(r) = st.rate() {
            match &st.copy {
                Some(job) => {
                    let done = job.shared.lock().map(|g| g.0).unwrap_or(0.0);
                    let fraction = if job.length > 0.0 { (done / job.length).clamp(0.0, 1.0) } else { 0.0 };
                    ui.add(
                        egui::ProgressBar::new(fraction).text(format!("Making the copy... {:.0} %", fraction * 100.0)),
                    );
                    if ui.small_button("Cancel").clicked() {
                        acts.cancel_copy = true;
                    }
                }
                None => {
                    let what = if st.whole() { "the video" } else { "the range" };
                    let tip = format!(
                        "ffmpeg makes a copy of {what} at this rate (with its sound) and your video player opens it"
                    );
                    if ui.button(format!("{} Play a real copy at {r} fps", icons::PLAY)).on_hover_text(tip).clicked() {
                        acts.make_copy = true;
                    }
                }
            }
            if let Some(e) = &st.copy_error {
                ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
            }
        }
    });

    cuts_panel(ui, st, now, acts);

    let all = st.kept_all();
    let kept = st.kept(&all);
    widgets::panel(ui, "frames-bonsai", "Bonsai", true, |ui| {
        ui.add_enabled_ui(!running, |ui| {
            widgets::prop_row(ui, "Frame size", |ui| {
                let options: Vec<(u32, String)> = frames::SIDES.iter().map(|&s| (s, format!("{s}"))).collect();
                let options: Vec<(u32, &str)> = options.iter().map(|(s, l)| (*s, l.as_str())).collect();
                if segmented(ui, &mut st.side, &options) {
                    acts.redecode = true;
                }
            });
            let text = "The longest side in px: bigger shows small moves better, but each frame costs Bonsai more.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
            widgets::prop_row(ui, "Per request", |ui| {
                ui.add(egui::DragValue::new(&mut st.batch).range(frames::BATCHES).suffix(" frames"))
                    .on_hover_text("Frames Bonsai explains in one request (it also sees the frame before them)");
            });
            widgets::prop_row(ui, "Full details", |ui| {
                let mut every = st.details_every > 1;
                ui.radio_value(&mut every, false, "Every frame");
                ui.radio_value(&mut every, true, "Every");
                if every {
                    if st.details_every < 2 {
                        st.details_every = 6;
                    }
                    ui.add(egui::DragValue::new(&mut st.details_every).range(2..=60));
                } else {
                    st.details_every = 1;
                }
            });
            if st.details_every > 1 {
                let text = format!(
                    "Details on every {}th kept frame; the frames between only get what changed (faster).",
                    st.details_every
                );
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
            ui.checkbox(&mut st.pause_hot, format!("Pause when hot ({HOT_C} °C, go on at {COOL_C} °C)"))
                .on_hover_text("Waits between requests until the GPU has cooled; nothing is lost");
        });
        let Some(notes) = &st.notes else { return };
        let left: Vec<usize> = kept.iter().copied().filter(|i| !notes.notes.contains_key(i)).collect();
        let full = left
            .iter()
            .filter(|i| all.iter().position(|k| k == *i).is_some_and(|p| frames::gets_details(p, st.details_every)))
            .count();
        let requests = left.len().div_ceil(st.batch.max(1));
        let secs = estimate_secs(st.run.as_ref(), requests, full, left.len() - full);
        let text = if kept.is_empty() {
            "No frame to explain: the range has none in a ticked shot.".to_string()
        } else if left.is_empty() {
            format!("All {} frames are explained.", kept.len())
        } else {
            format!(
                "{} of {} frames left: {requests} requests, about {}.",
                left.len(),
                kept.len(),
                widgets::fmt_secs(secs as u64)
            )
        };
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });

    run_panel(ui, st, &kept, temp, now, acts);

    widgets::panel(ui, "frames-export", "Copy and save", true, |ui| {
        if let Some(n) = &st.notes {
            let saved = frames::notes_path(&n.video, n.side, n.rate);
            ui.horizontal_wrapped(|ui| {
                let text = format!("{} Saved by itself after every answer and edit", icons::CHECK);
                ui.label(RichText::new(text).small().color(Palette::OK)).on_hover_text(saved.display().to_string());
                if ui.small_button("Show in folder").clicked() {
                    acts.reveal = Some(saved);
                }
            });
            let text = "Closing the app loses nothing: the video, the range and where you were open again next time.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        }
        let done = st.notes.as_ref().map_or(0, |n| n.done_of(&kept));
        let text = format!("{done} explained frames in the range and the ticked shots.");
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        ui.add_enabled_ui(done > 0, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("{} Copy all", icons::COPY)).clicked() {
                    acts.copy_all = true;
                }
                if ui.button(format!("{} .txt", icons::SAVE)).clicked() {
                    acts.save_txt = true;
                }
                if ui.button(format!("{} .json", icons::SAVE)).clicked() {
                    acts.save_json = true;
                }
            });
        });
        let has_notes = st.notes.as_ref().is_some_and(|n| !n.notes.is_empty());
        if has_notes && !running {
            let label = if st.clear_armed { "Click again: clear them all" } else { "Clear the explanations" };
            let tip = "Every explanation at this frame rate and size (the frames stay)";
            if ui.add(egui::Button::new(format!("{} {label}", icons::TRASH)).small()).on_hover_text(tip).clicked() {
                if st.clear_armed {
                    acts.clear = true;
                } else {
                    st.clear_armed = true;
                }
            }
        }
    });
}

/// Find cuts (ffmpeg, with a sensitivity), a cut at the player's frame, and the shots: each with
/// its first frame, a tick to use it, Loop and the cut's remove button.
fn cuts_panel(ui: &mut Ui, st: &mut FramesState, now: f64, acts: &mut Acts) {
    let running = st.run.is_some();
    let fps = st.fps();
    let here = st.frame_here();
    widgets::panel(ui, "frames-cuts", "Cuts and shots", true, |ui| {
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                let find = ui.add_enabled(st.finding.is_none(), egui::Button::new(format!("{} Find cuts", icons::SEARCH)));
                if find.on_hover_text("ffmpeg finds the cuts (they replace the ones there are)").clicked() {
                    acts.find_cuts = true;
                }
                if let Some((_, since)) = &st.finding {
                    ui.add(egui::Spinner::new().size(12.0));
                    let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                    ui.label(RichText::new(format!("finding... {secs}")).small().color(Palette::TEXT_DIM));
                }
            });
            widgets::prop_row(ui, "Sensitivity", |ui| {
                ui.add(egui::Slider::new(&mut st.sensitivity, SENSITIVITY).max_decimals(2)).on_hover_text(
                    "ffmpeg's scene score a cut must pass: lower finds more cuts (soft ones too), higher only hard ones",
                );
            });
            ui.horizontal_wrapped(|ui| {
                let can_add = here > 0 && !st.cuts.starts_shot(here);
                let label = format!("{} Cut before frame {} (C)", icons::ADD, here + 1);
                let add = ui.add_enabled(can_add, egui::Button::new(label).small());
                if add.on_hover_text("A new shot starts at the player's frame").clicked() {
                    acts.add_cut = Some(here);
                }
                if !st.cuts.at.is_empty() && ui.small_button("Clear cuts").clicked() {
                    acts.clear_cuts = true;
                }
            });
        });
        if let Some(e) = &st.cuts_error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
        let shots = st.cuts.shots();
        if shots.len() > 1 {
            ui.label(RichText::new("Ticked shots are explained, copied and saved.").small().color(Palette::TEXT_FAINT));
        }
        for (k, &(a, b)) in shots.iter().enumerate() {
            ui.push_id(("frames-shot", a), |ui| {
                ui.horizontal(|ui| {
                    let mut used = st.cuts.used(a);
                    let tick = ui.add_enabled(!running, egui::Checkbox::without_text(&mut used));
                    if tick.on_hover_text("Use this shot").changed() {
                        acts.use_shot = Some((a, used));
                    }
                    if let Some(t) = st.thumbs.as_ref().or(st.frames.as_ref()) {
                        let aspect = st.info.map_or(0.67, |i| i.width as f32 / i.height.max(1) as f32).max(0.1);
                        let size = egui::vec2((30.0 * aspect).min(54.0), (30.0 * aspect).min(54.0) / aspect);
                        let img = egui::Image::new(util::file_uri(&t.frame(a))).fit_to_exact_size(size);
                        let img = if used { img } else { img.tint(Color32::from_gray(90)) };
                        if ui.add(img.sense(Sense::click())).on_hover_text("Show it in the player").clicked() {
                            acts.seek = Some(frames::frame_time(a, fps) + 1e-3);
                        }
                    }
                    let color = if used { Palette::TEXT } else { Palette::TEXT_FAINT };
                    let (ta, tb) = (frames::frame_time(a, fps), frames::frame_time(b + 1, fps));
                    let text = format!("Shot {} · {}-{} · {:.2} s", k + 1, a + 1, b + 1, tb - ta);
                    let tip = format!("Frames {} to {}, {ta:.2} - {tb:.2} s", a + 1, b + 1);
                    ui.label(RichText::new(text).small().color(color)).on_hover_text(tip);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if k > 0 {
                            let tip = format!("Remove this cut: shot {} joins shot {k}", k + 1);
                            let remove = ui.add_enabled(!running, egui::Button::new(icons::CLOSE).small());
                            if remove.on_hover_text(tip).clicked() {
                                acts.remove_cut = Some(a);
                            }
                        }
                        let tip = "Set the range to this shot and play it over and over";
                        if ui.small_button(icons::RESTART).on_hover_text(tip).clicked() {
                            acts.range = Some((a, b));
                            acts.loop_range = true;
                        }
                    });
                });
            });
        }
    });
}

/// [`widgets::enum_buttons`] a little narrower than the room left: its frame adds a margin and a
/// border around the full width, which would widen the side panel a little every frame.
fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let w = (ui.available_width() - 8.0).max(60.0);
    ui.allocate_ui(egui::vec2(w, 28.0), |ui| widgets::enum_buttons(ui, value, options)).inner
}

/// About how long `requests` requests take: the average so far, else ~4 s each plus ~7 s per frame
/// with details and ~2.5 s per frame with only its change (the laptop, 512 px frames).
fn estimate_secs(run: Option<&Run>, requests: usize, full: usize, changes: usize) -> f64 {
    match run.filter(|r| !r.took.is_empty()) {
        Some(r) => r.took.iter().sum::<f64>() / r.took.len() as f64 * requests as f64,
        None => requests as f64 * 4.0 + full as f64 * 7.0 + changes as f64 * 2.5,
    }
}

fn run_panel(ui: &mut Ui, st: &mut FramesState, kept: &[usize], temp: Option<u32>, now: f64, acts: &mut Acts) {
    let Some(notes) = &st.notes else { return };
    let done = notes.done_of(kept);
    let total = kept.len();
    ui.add_space(2.0);
    match &st.run {
        Some(run) => {
            let fraction = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            let used = widgets::fmt_secs((now - run.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("{done} of {total} frames · {used}")));
            let left = total - done;
            if run.single.is_none() && left > 0 && !run.took.is_empty() {
                let avg = run.took.iter().sum::<f64>() / run.took.len() as f64;
                let secs = avg * left.div_ceil(st.batch.max(1)) as f64;
                let text = format!("About {} left ({:.0} s a request)", widgets::fmt_secs(secs as u64), avg);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
            if run.cooling {
                let text = format!("{} Waiting for the GPU to cool to {COOL_C} °C...", icons::PAUSE);
                ui.label(RichText::new(text).small().color(Palette::WARN));
            }
            if let Some(ask) = &run.ask {
                let names: Vec<String> = ask.frames.iter().map(|i| (i + 1).to_string()).collect();
                let secs = widgets::fmt_secs((now - ask.since).max(0.0) as u64);
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    let text = format!("Bonsai: frame {} · {secs}", names.join(", "));
                    ui.add(egui::Label::new(RichText::new(text).small().color(Palette::TEXT_DIM)).truncate());
                });
                if !ask.live.is_empty() {
                    let chars: Vec<char> = ask.live.chars().collect();
                    let tail: String = chars[chars.len().saturating_sub(240)..].iter().collect();
                    ui.label(RichText::new(tail.replace('\n', " ")).small().color(Palette::TEXT_FAINT));
                }
            }
            if ui.button(format!("{} Stop", icons::STOP)).on_hover_text("The explained frames are kept").clicked() {
                acts.stop = true;
            }
        }
        None => {
            let label = if total == 0 {
                format!("{} No frames to explain", icons::PLAY)
            } else if done == 0 {
                format!("{} Explain {total} frames", icons::PLAY)
            } else if done < total {
                format!("{} Continue ({} left)", icons::PLAY, total - done)
            } else {
                format!("{} All explained", icons::CHECK)
            };
            if widgets::primary_button(ui, &label, done < total).clicked() {
                acts.start = true;
            }
        }
    }
    if let Some(t) = temp {
        let color = if t >= HOT_C {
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
    ui.add_space(8.0);
}

// ---------------------------------------------------------------------------------------------
// Middle: player, timeline, filmstrip and frame cards
// ---------------------------------------------------------------------------------------------

fn middle(ui: &mut Ui, st: &mut FramesState, acts: &mut Acts) {
    let Some(f) = st.frames.clone() else {
        ui.centered_and_justified(|ui| {
            let text = if st.decoding.is_some() {
                "ffmpeg is decoding every frame..."
            } else {
                "Choose a video (or drop it here) to see it frame by frame"
            };
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    };
    let views_h = (ui.available_height() * 0.42).clamp(180.0, 540.0);
    player(ui, st, &f, views_h, acts);
    ui.add_space(6.0);
    widgets::thin_separator(ui);
    ui.add_space(6.0);
    cards(ui, st, &f, acts);
}

/// The original beside the video at the chosen rate, the timeline, the range, the controls, the
/// filmstrip and the shown frame's note.
fn player(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, views_h: f32, acts: &mut Acts) {
    let rate = st.rate();
    let original = f.index_at(st.pos_s);
    let held = frames::held_frame(f.count, f.fps, rate, st.pos_s);
    let columns = if rate.is_some() { 2.0 } else { 1.0 };
    let avail = ui.available_width();
    let col_w = ((avail - 12.0 * (columns - 1.0)) / columns).max(1.0);
    let shot = |i: usize| match st.cuts.at.is_empty() {
        true => String::new(),
        false => format!(" · shot {}", st.cuts.shot_index(i) + 1),
    };
    let (title_a, title_b) = (
        format!("Original · {:.0} fps · frame {}{}", f.fps, original + 1, shot(original)),
        rate.map(|r| format!("At {r} fps · frame {}{}", held + 1, shot(held))),
    );
    ui.horizontal_top(|ui| {
        frame_view(ui, &f.frame(original), &title_a, col_w, views_h, &mut st.shown);
        if let Some(title) = &title_b {
            ui.add_space(12.0);
            frame_view(ui, &f.frame(held), title, col_w, views_h, &mut st.shown);
        }
    });
    ui.add_space(4.0);
    timeline(ui, st, f, acts);
    range_row(ui, st, f, acts);
    ui.horizontal(|ui| {
        if widgets::icon_button(ui, icons::SKIP_BACK, "First frame (of the range when looping)").clicked() {
            acts.seek = Some(if st.looping { st.range_secs().0 } else { 0.0 });
        }
        if widgets::icon_button(ui, icons::LEFT, "One kept frame back (Left)").clicked() {
            acts.seek = step(st, -1);
        }
        let (icon, tip) =
            if st.playing.is_some() { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::RIGHT, "One kept frame on (Right)").clicked() {
            acts.seek = step(st, 1);
        }
        if widgets::icon_button(ui, icons::SKIP_FORWARD, "Last frame").clicked() {
            acts.seek = Some(f.length_s);
        }
        ui.add_space(8.0);
        for (speed, label) in SPEEDS {
            if ui.selectable_label((st.speed - speed).abs() < 1e-3, label).on_hover_text("Playing speed").clicked() {
                st.speed = speed;
                if st.playing.is_some() {
                    acts.seek = Some(st.pos_s);
                }
            }
        }
        ui.add_space(8.0);
        let text = format!("{:.2} s / {:.2} s", st.pos_s, f.length_s);
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
    });
    ui.add_space(4.0);
    filmstrip(ui, st, f, held, acts);
    // The explanation of the frame shown at the rate.
    if let Some(note) = st.notes.as_ref().and_then(|n| n.notes.get(&held)) {
        egui::Frame::new()
            .fill(Palette::PANEL_BODY)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ScrollArea::vertical().id_salt("frames-shown-note").max_height(96.0).show(ui, |ui| {
                    let tracks = [
                        ("Character", &note.character, Palette::TEXT),
                        ("Camera", &note.camera, Palette::INFO),
                        ("Environment", &note.environment, Palette::TEXT_DIM),
                        ("Details", &note.details, Palette::TEXT),
                        ("Changed", &note.changed, Palette::INFO),
                    ];
                    for (label, text, color) in tracks {
                        if !text.trim().is_empty() {
                            ui.label(RichText::new(format!("{label}: {}", text.trim())).small().color(color));
                        }
                    }
                });
            });
    }
}

/// The timeline: every frame of the video from left to right, the range between its two handles
/// (the rest dimmed), the shots left out in red, the cuts as orange lines with the shot's number,
/// the explained frames as a green line at the bottom and the player's position. Drag a handle to
/// move it; click or drag elsewhere to move the player.
fn timeline(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, acts: &mut Acts) {
    let count = f.count.max(1);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click_and_drag());
    let w = rect.width().max(1.0);
    let x_of = |frame: usize| rect.left() + frame as f32 / count as f32 * w;
    let frame_at = |x: f32| ((((x - rect.left()) / w) * count as f32).floor().max(0.0) as usize).min(count - 1);
    let (r0, r1) = st.range;
    let (xs, xe) = (x_of(r0), x_of(r1 + 1));
    let near = |x: f32| {
        let (ds, de) = ((x - xs).abs(), (x - xe).abs());
        if ds <= HANDLE_GRAB && ds <= de {
            Some(Handle::Start)
        } else if de <= HANDLE_GRAB {
            Some(Handle::End)
        } else {
            None
        }
    };
    if let Some(p) = resp.hover_pos() {
        if near(p.x).is_some() || st.drag.is_some_and(|d| d != Handle::Position) {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }
    if resp.drag_started() {
        st.drag = resp.interact_pointer_pos().map(|p| near(p.x).unwrap_or(Handle::Position));
    }
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            let fr = frame_at(p.x);
            match st.drag.unwrap_or(Handle::Position) {
                Handle::Start => acts.range = Some((fr.min(r1), r1)),
                Handle::End => acts.range = Some((r0, fr.max(r0))),
                Handle::Position => acts.seek = Some(frames::frame_time(fr, f.fps) + 1e-3),
            }
        }
    }
    if resp.drag_stopped() {
        st.drag = None;
    }
    let tip_frame = resp.hover_pos().map(|p| frame_at(p.x));
    let painter = ui.painter_at(rect.expand(2.0));
    let track =
        Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 8.0), egui::pos2(rect.right(), rect.bottom() - 6.0));
    painter.rect_filled(track, CornerRadius::same(4), Palette::INPUT);
    let band = |a: f32, b: f32| Rect::from_min_max(egui::pos2(a, track.top()), egui::pos2(b, track.bottom()));
    painter.rect_filled(band(xs, xe), CornerRadius::ZERO, Palette::BLUE.gamma_multiply(0.35));
    for (a, b) in st.cuts.shots() {
        if !st.cuts.used(a) {
            painter.rect_filled(band(x_of(a), x_of(b + 1)), CornerRadius::ZERO, Palette::ERR.gamma_multiply(0.30));
        }
    }
    // The explained frames.
    if let Some(notes) = &st.notes {
        let wf = (w / count as f32).max(1.0);
        for &i in notes.notes.keys() {
            let x = x_of(i);
            let r = Rect::from_min_max(egui::pos2(x, track.bottom() - 3.0), egui::pos2(x + wf, track.bottom()));
            painter.rect_filled(r, CornerRadius::ZERO, Palette::OK);
        }
    }
    // The cuts.
    for (k, &c) in st.cuts.at.iter().enumerate() {
        let x = x_of(c);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, track.bottom())],
            Stroke::new(2.0_f32, Palette::WARN),
        );
        painter.text(
            egui::pos2(x + 3.0, rect.top()),
            Align2::LEFT_TOP,
            format!("{}", k + 2),
            FontId::proportional(9.5),
            Palette::WARN,
        );
    }
    // The range's handles.
    for x in [xs, xe] {
        let r = Rect::from_center_size(egui::pos2(x, track.center().y), egui::vec2(5.0, track.height() + 6.0));
        painter.rect_filled(r, CornerRadius::same(2), Palette::BLUE);
    }
    // The player's position.
    let px = rect.left() + (st.pos_s / f.length_s.max(1e-3)).clamp(0.0, 1.0) * w;
    painter.line_segment(
        [egui::pos2(px, rect.top() + 2.0), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    if let Some(fr) = tip_frame {
        let shot =
            if st.cuts.at.is_empty() { String::new() } else { format!(" · shot {}", st.cuts.shot_index(fr) + 1) };
        let text = format!("Frame {} · {:.2} s{shot}", fr + 1, frames::frame_time(fr, f.fps));
        resp.on_hover_text_at_pointer(text);
    }
}

/// The range's fields: from and to (frame numbers), its length, Start / End at the player's frame,
/// the whole video, and Loop.
fn range_row(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, acts: &mut Acts) {
    let (r0, r1) = st.range;
    let count = f.count.max(1);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Range").strong());
        let (mut a, mut b) = (r0 + 1, r1 + 1);
        ui.label("frames");
        let from = ui.add(egui::DragValue::new(&mut a).range(1..=b).speed(0.3));
        ui.label("to");
        let to = ui.add(egui::DragValue::new(&mut b).range(a..=count).speed(0.3));
        if from.changed() || to.changed() {
            acts.range = Some((a - 1, b - 1));
        }
        let (ta, tb) = st.range_secs();
        let text = format!("{} frames · {ta:.2} - {tb:.2} s", r1 + 1 - r0);
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        let here = st.frame_here();
        if ui.small_button("Start here (I)").on_hover_text("The range starts at the player's frame").clicked() {
            acts.range = Some((here.min(r1), r1));
        }
        if ui.small_button("End here (O)").on_hover_text("The range ends at the player's frame").clicked() {
            acts.range = Some((r0, here.max(r0)));
        }
        if !st.whole() && ui.small_button("Whole video").clicked() {
            acts.range = Some((0, count - 1));
        }
        let mut looping = st.looping;
        if ui.checkbox(&mut looping, "Loop (L)").on_hover_text("Play only the range, over and over").changed() {
            if looping {
                acts.loop_range = true;
            } else {
                acts.loop_off = true;
            }
        }
    });
}

/// Every kept frame as a thumbnail in a row (only the visible ones are drawn): the one the player
/// shows framed in blue, a dot (green: explained, orange: being explained) and its number under
/// each, the frames outside the range or in a shot left out dimmed, an orange line at each cut. A
/// click shows that frame in the player and its card. The row follows the player.
fn filmstrip(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, held: usize, acts: &mut Acts) {
    let all = st.kept_all();
    if all.is_empty() {
        return;
    }
    let kept = st.kept(&all);
    let aspect = st.info.map_or(0.67, |i| i.width as f32 / i.height.max(1) as f32);
    let img = egui::vec2((STRIP_IMG_H * aspect).clamp(24.0, 140.0), STRIP_IMG_H);
    let item_w = img.x + 4.0;
    let strip_h = img.y + 16.0;
    let mut area = ScrollArea::horizontal().id_salt("frames-strip").auto_shrink([false, true]);
    if st.strip_held != Some(held) {
        st.strip_held = Some(held);
        if let Some(p) = all.iter().position(|&i| i == held) {
            let x = p as f32 * item_w + img.x / 2.0 - ui.available_width() / 2.0;
            area = area.horizontal_scroll_offset(x.max(0.0));
        }
    }
    let asking = st.asking().to_vec();
    let thumbs = st.thumbs.clone();
    area.show_viewport(ui, |ui, viewport| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(item_w * all.len() as f32, strip_h), Sense::hover());
        let first = (viewport.min.x / item_w).floor().max(0.0) as usize;
        let last = ((viewport.max.x / item_w).ceil().max(0.0) as usize).min(all.len());
        for (p, &i) in all.iter().enumerate().take(last).skip(first) {
            let at = egui::pos2(rect.left() + p as f32 * item_w, rect.top());
            let r = Rect::from_min_size(at, img);
            let path = match &thumbs {
                Some(t) => t.frame(i),
                None => f.frame(i),
            };
            let uri = util::file_uri(&path);
            if thumbs.is_none() {
                remember(&mut st.shown, &uri);
            }
            let in_use = st.in_use(i);
            let image = egui::Image::new(uri).fit_to_exact_size(img).corner_radius(CornerRadius::same(3));
            let image = if in_use { image } else { image.tint(Color32::from_gray(80)) };
            let resp = ui.put(r, image.sense(Sense::click()));
            let explained = st.notes.as_ref().is_some_and(|n| n.notes.contains_key(&i));
            let painter = ui.painter();
            if i == held {
                let stroke = Stroke::new(2.0_f32, Palette::BLUE);
                painter.rect_stroke(r.expand(1.0), CornerRadius::same(4), stroke, StrokeKind::Outside);
            }
            // A cut between the kept frame before and this one.
            let before = p.checked_sub(1).map(|q| all[q]);
            if before.is_some_and(|b| st.cuts.shot_index(b) != st.cuts.shot_index(i)) {
                let x = r.left() - 2.0;
                painter.line_segment(
                    [egui::pos2(x, r.top()), egui::pos2(x, r.bottom() + 14.0)],
                    Stroke::new(2.0_f32, Palette::WARN),
                );
                let label = format!("Shot {}", st.cuts.shot_index(i) + 1);
                let dark = Color32::from_gray(20);
                let galley = painter.layout_no_wrap(label, FontId::proportional(9.5), dark);
                let bg = Rect::from_min_size(egui::pos2(r.left(), r.top()), galley.size() + egui::vec2(4.0, 0.0));
                painter.rect_filled(bg, CornerRadius::same(2), Palette::WARN);
                painter.galley(bg.min + egui::vec2(2.0, 0.0), galley, dark);
            }
            let color = match () {
                _ if asking.contains(&i) => Palette::WARN,
                _ if explained => Palette::OK,
                _ => Palette::TEXT_FAINT,
            };
            let y = r.bottom() + 8.0;
            painter.circle_filled(egui::pos2(r.left() + 5.0, y), 2.5, color);
            let text_color = match () {
                _ if i == held => Palette::TEXT,
                _ if in_use => Palette::TEXT_DIM,
                _ => Palette::TEXT_FAINT,
            };
            painter.text(
                egui::pos2(r.center().x + 3.0, y),
                Align2::CENTER_CENTER,
                i + 1,
                FontId::proportional(9.5),
                text_color,
            );
            let state = match () {
                _ if asking.contains(&i) => "Bonsai is explaining it",
                _ if explained => "explained",
                _ if in_use => "not explained yet",
                _ => "outside the range or in a shot left out",
            };
            let tip = format!("Frame {} · {:.2} s · {state}", i + 1, frames::frame_time(i, f.fps));
            if resp.on_hover_text(tip).clicked() {
                acts.seek = Some(frames::frame_time(i, f.fps) + 1e-3);
                if let Some(k) = kept.iter().position(|&x| x == i) {
                    acts.page = Some(k / PER_PAGE);
                }
            }
        }
    });
}

/// One frame, as big as fits, with its title above.
fn frame_view(ui: &mut Ui, path: &Path, title: &str, w: f32, h: f32, shown: &mut VecDeque<String>) {
    ui.allocate_ui_with_layout(egui::vec2(w, h), Layout::top_down(Align::Center), |ui| {
        ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
        let uri = util::file_uri(path);
        remember(shown, &uri);
        ui.add(egui::Image::new(uri).max_height(h - 20.0).max_width(w).corner_radius(CornerRadius::same(4)));
    });
}

fn remember(shown: &mut VecDeque<String>, uri: &str) {
    if let Some(at) = shown.iter().position(|u| u == uri) {
        shown.remove(at);
    }
    shown.push_back(uri.to_string());
}

/// The kept frames in use as cards, a page at a time.
fn cards(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, acts: &mut Acts) {
    let all = st.kept_all();
    let kept = st.kept(&all);
    let pages = kept.len().div_ceil(PER_PAGE).max(1);
    st.page = st.page.min(pages - 1);
    let held = frames::held_frame(f.count, f.fps, st.rate(), st.pos_s);
    ui.horizontal(|ui| {
        let (a, b) = (st.page * PER_PAGE, ((st.page + 1) * PER_PAGE).min(kept.len()));
        let text = match (kept.is_empty(), st.rate()) {
            (true, _) => "No frames: the range has none in a ticked shot".to_string(),
            (false, Some(r)) => format!("Frames {} to {} of {} (at {r} fps)", a + 1, b, kept.len()),
            (false, None) => format!("Frames {} to {} of {}", a + 1, b, kept.len()),
        };
        ui.label(RichText::new(text).strong());
        if ui.add_enabled(st.page > 0, egui::Button::new(icons::LEFT).small()).on_hover_text("Page before").clicked() {
            st.page -= 1;
        }
        ui.label(RichText::new(format!("{} / {pages}", st.page + 1)).small().color(Palette::TEXT_DIM));
        let next = ui.add_enabled(st.page + 1 < pages, egui::Button::new(icons::RIGHT).small());
        if next.on_hover_text("Page after").clicked() {
            st.page += 1;
        }
        if let Some(p) = kept.iter().position(|&i| i == held) {
            if p / PER_PAGE != st.page && ui.small_button("The player's frame").clicked() {
                st.page = p / PER_PAGE;
            }
        }
    });
    ui.add_space(4.0);
    let running = st.run.is_some();
    let asking: Vec<usize> = st.asking().to_vec();
    let page: Vec<usize> = kept.iter().copied().skip(st.page * PER_PAGE).take(PER_PAGE).collect();
    let fps = f.fps;
    // A fixed size from the video's shape: sized to the room left, the cards low in the list got
    // tiny pictures.
    let aspect = st.info.map_or(0.67, |i| i.width as f32 / i.height.max(1) as f32).max(0.1);
    let thumb_w = (150.0 * aspect).min(200.0);
    let thumb = egui::vec2(thumb_w, thumb_w / aspect);
    let has_cuts = !st.cuts.at.is_empty();
    ScrollArea::vertical().id_salt(("frames-cards", st.page)).auto_shrink([false, false]).show(ui, |ui| {
        for i in page {
            let pos = all.iter().position(|&k| k == i).unwrap_or(0);
            let full = frames::gets_details(pos, st.details_every);
            let shot = st.cuts.shot_index(i);
            let new_shot = pos > 0 && st.cuts.shot_index(all[pos - 1]) != shot;
            let frame = widgets::card_frame().inner_margin(Margin::same(8));
            let frame = if i == held { frame.stroke(Stroke::new(1.5_f32, Palette::BLUE)) } else { frame };
            ui.push_id(("frame-card", i), |ui| {
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_top(|ui| {
                        let uri = util::file_uri(&f.frame(i));
                        remember(&mut st.shown, &uri);
                        let img = ui.add(
                            egui::Image::new(uri)
                                .fit_to_exact_size(thumb)
                                .corner_radius(CornerRadius::same(4))
                                .sense(Sense::click()),
                        );
                        if img.on_hover_text("Show it in the player").clicked() {
                            acts.seek = Some(frames::frame_time(i, fps) + 1e-3);
                        }
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let title = format!("Frame {} · {:.2} s", i + 1, frames::frame_time(i, fps));
                                ui.label(RichText::new(title).strong());
                                if has_cuts {
                                    let text = if new_shot {
                                        format!("Shot {} · first after the cut", shot + 1)
                                    } else {
                                        format!("Shot {}", shot + 1)
                                    };
                                    let color = if new_shot { Palette::WARN } else { Palette::TEXT_DIM };
                                    ui.label(RichText::new(text).small().color(color));
                                }
                                if asking.contains(&i) {
                                    ui.add(egui::Spinner::new().size(12.0));
                                    ui.label(RichText::new("Bonsai is explaining it").small().color(Palette::TEXT_DIM));
                                }
                                let edited = st.notes.as_ref().and_then(|n| n.notes.get(&i)).is_some_and(|n| n.edited);
                                if edited {
                                    ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let tip = "Ask Bonsai about this frame again (replaces what is written)";
                                    let again = ui.add_enabled(
                                        !running,
                                        egui::Button::new(format!("{} Explain again", icons::RESTART)).small(),
                                    );
                                    if again.on_hover_text(tip).clicked() {
                                        acts.again = Some(i);
                                    }
                                });
                            });
                            let Some(note) = st.notes.as_mut().and_then(|n| n.notes.get_mut(&i)) else {
                                let text =
                                    if full { "Not explained yet" } else { "Not explained yet (only what changes)" };
                                ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
                                return;
                            };
                            let mut changed = false;
                            let mut field = |ui: &mut Ui, label: &str, text: &mut String, rows: usize| {
                                ui.label(RichText::new(label).small().color(Palette::TEXT_DIM));
                                let edit = TextEdit::multiline(text).desired_rows(rows).desired_width(f32::INFINITY);
                                changed |= ui.add(edit).changed();
                            };
                            if note.tracked() {
                                let (rows, what) = if note.short { (1, " (what changed)") } else { (3, "") };
                                field(ui, &format!("Character{what}"), &mut note.character, rows);
                                field(ui, "Camera", &mut note.camera, rows.min(2));
                                field(ui, &format!("Environment{what}"), &mut note.environment, 1);
                            } else {
                                // Written before the three tracks.
                                if !note.details.is_empty() {
                                    field(ui, "Details", &mut note.details, 3);
                                }
                                field(ui, "Changed", &mut note.changed, 1);
                                let text = "Written before the camera and environment tracks: Explain again for them.";
                                ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
                            }
                            if changed {
                                note.edited = true;
                                acts.edited = true;
                            }
                        });
                    });
                });
            });
            ui.add_space(6.0);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Actions, the run, events
// ---------------------------------------------------------------------------------------------

/// Reopen the video the page was on at the last start, where it was.
fn restore_session(st: &mut FramesState, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    let Some(s) = std::fs::read_to_string(session_path()).ok().and_then(|t| serde_json::from_str::<Session>(&t).ok())
    else {
        return;
    };
    if !s.video.is_file() {
        st.error = Some(format!(
            "The video you were working on is not at {} any more: Choose it again, or Open .json... to load its \
             explanations.",
            s.video.display()
        ));
        return;
    }
    st.side = s.side;
    st.set_rate(s.rate);
    st.open(s.video.clone(), ffmpeg, ctx);
    st.pos_s = s.pos_s;
    st.session_saved = Some((s.clone(), 0.0));
    st.restore = Some(s);
}

/// Save the session when it changed (at most once a second).
fn save_session(st: &mut FramesState, now: f64) {
    let Some(s) = st.session() else { return };
    if st.session_saved.as_ref().is_some_and(|(saved, at)| *saved == s || now - at < 1.0) {
        return;
    }
    if let Ok(text) = serde_json::to_string_pretty(&s) {
        let path = session_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, text);
    }
    st.session_saved = Some((s, now));
}

/// Read a saved JSON and open its video (or ask for it when it moved).
fn open_json(st: &mut FramesState, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    let export =
        match std::fs::read_to_string(&path).map_err(anyhow::Error::from).and_then(|t| frames::parse_export(&t)) {
            Ok(e) => e,
            Err(e) => {
                st.error = Some(format!("Could not load {}: {e:#}", path.display()));
                return;
            }
        };
    if export.video.is_file() {
        let video = export.video.clone();
        begin_import(st, Import { export, json: path, stage: Stage::Decoding }, video, ffmpeg, ctx);
    } else {
        st.import = Some(Import { export, json: path, stage: Stage::FindVideo });
    }
}

/// Open `video` at the JSON's rate for the import.
fn begin_import(st: &mut FramesState, mut import: Import, video: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
    st.set_rate(import.export.rate);
    st.open(video.clone(), ffmpeg, ctx);
    import.export.video = video;
    import.stage = Stage::Decoding;
    st.import = Some(import);
}

/// Check the JSON once its video's frames are ready.
fn poll_import(st: &mut FramesState) {
    let Some(import) = &st.import else { return };
    if !matches!(import.stage, Stage::Decoding) || st.decoding.is_some() {
        return;
    }
    let (Some(info), Some(f), Some(notes)) = (st.info, st.frames.as_ref(), st.notes.as_ref()) else {
        // The video could not be decoded: its error is shown.
        if st.error.is_some() {
            st.import = None;
        }
        return;
    };
    let (count, fps, existing) = (f.count, f.fps, notes.notes.len());
    let check = frames::check_export(&import.export, &info, count, fps, |i| st.code_of(i));
    if let Some(import) = st.import.as_mut() {
        import.stage = Stage::Review { check, existing };
    }
}

/// The checked JSON: what fits, and Replace / Merge / Load (anyway) / Cancel.
fn import_window(ctx: &egui::Context, st: &FramesState) -> Option<Take> {
    let import = st.import.as_ref()?;
    let Stage::Review { check, existing } = &import.stage else { return None };
    let mut take = None;
    let name = import.json.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    egui::Window::new("Load the saved explanations")
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(RichText::new(&name).strong());
            let video = import.export.video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let rate = import.export.rate.map_or_else(|| "every frame".to_string(), |r| format!("{r} fps"));
            let text = format!("{} explained frames of {video} ({rate}).", import.export.frames.len());
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            ui.add_space(6.0);
            let (icon, color) = if check.ok() { (icons::CHECK, Palette::OK) } else { (icons::WARN, Palette::WARN) };
            ui.label(RichText::new(format!("{icon} {}", check.summary())).color(color));
            for p in &check.problems {
                ui.label(RichText::new(format!("{} {p}", icons::WARN)).small().color(Palette::WARN));
            }
            if !check.ok() {
                let text = "These explanations may belong to another video, another encode or another cut of it.";
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
            ui.add_space(6.0);
            let anyway = if check.ok() { "" } else { " anyway" };
            if *existing > 0 {
                let text = format!(
                    "{existing} explanations are already saved for this video at this rate. Replace them with the \
                     JSON, or merge (the JSON's frames replace the same frames; the others stay)?"
                );
                ui.label(RichText::new(text).small());
            }
            ui.horizontal(|ui| {
                if *existing > 0 {
                    if ui.button(format!("Replace{anyway}")).clicked() {
                        take = Some(Take::Replace);
                    }
                    if ui.button(format!("Merge{anyway}")).clicked() {
                        take = Some(Take::Merge);
                    }
                } else if ui.button(format!("Load{anyway}")).clicked() {
                    take = Some(Take::Replace);
                }
                if ui.button("Cancel").clicked() {
                    take = Some(Take::Cancel);
                }
            });
        });
    take
}

/// Put the checked JSON's explanations (and its cuts, when the video has none) into the page.
fn finish_import(app: &mut AppState, take: Take) {
    let st = &mut app.frames;
    let Some(import) = st.import.take() else { return };
    if take == Take::Cancel {
        return;
    }
    let count = st.count();
    let Some(notes) = st.notes.as_mut() else { return };
    if take == Take::Replace {
        notes.notes.clear();
    }
    let mut loaded = 0;
    for f in import.export.frames.iter().filter(|f| f.index < count) {
        notes.notes.insert(f.index, f.note.clone());
        loaded += 1;
    }
    if st.cuts.at.is_empty() {
        let mut added = false;
        for c in import.export.cuts() {
            added |= st.cuts.add(c);
        }
        if added {
            st.save_cuts();
        }
    }
    st.range = (0, count.saturating_sub(1));
    st.page = 0;
    st.clear_armed = false;
    let name = import.json.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match st.save_notes() {
        Ok(()) => app.toast(ToastKind::Ok, format!("Loaded {loaded} explanations from {name}")),
        Err(e) => app.toast(ToastKind::Error, e),
    }
}

fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, acts: Acts) {
    let now = app.time;
    if acts.choose {
        let start = app.frames.src.clone();
        let path = util::pick_file("Choose a video", "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref());
        if let Some(path) = path {
            app.frames.open(path, ffmpeg, ctx);
        }
    }
    if acts.choose_ffmpeg {
        let start = app.config.ffmpeg_path.clone();
        if let Some(path) = util::pick_file("Choose ffmpeg.exe", "ffmpeg", &["exe"], start.as_deref()) {
            app.config.ffmpeg_path = Some(path);
            app.save_config();
        }
    }
    if acts.open_json {
        let start = app.frames.src.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
        if let Some(path) = util::pick_file("Open saved frame explanations", "JSON", &["json"], start.as_deref()) {
            open_json(&mut app.frames, path, ffmpeg, ctx);
        }
    }
    if acts.find_video {
        let start = app.frames.import.as_ref().and_then(|i| i.json.parent().map(Path::to_path_buf));
        let picked =
            util::pick_file("Find the JSON's video", "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref());
        if let (Some(path), Some(import)) = (picked, app.frames.import.take()) {
            begin_import(&mut app.frames, import, path, ffmpeg, ctx);
        }
    }
    if let Some(path) = acts.reveal {
        if let Err(e) = util::reveal_in_explorer(&path) {
            app.toast(ToastKind::Error, format!("{e:#}"));
        }
    }
    if acts.find_cuts {
        start_find(app, ctx, ffmpeg);
    }
    let st = &mut app.frames;
    if acts.redecode {
        st.frames = None;
        st.notes = None;
        st.decode(ffmpeg, ctx);
    }
    if acts.rate_changed {
        st.load_notes();
    }
    if acts.edited {
        st.dirty_since = Some(now);
    }
    // The cuts (saved at once).
    let mut cuts_changed = false;
    if let Some(frame) = acts.add_cut {
        cuts_changed |= st.cuts.add(frame);
    }
    if let Some(frame) = acts.remove_cut {
        cuts_changed |= st.cuts.remove(frame);
    }
    if acts.clear_cuts {
        st.cuts.at.clear();
        st.cuts.off.clear();
        cuts_changed = true;
    }
    if let Some((first, used)) = acts.use_shot {
        st.cuts.set_used(first, used);
        cuts_changed = true;
    }
    if cuts_changed {
        st.save_cuts();
    }
    if let Some((a, b)) = acts.range {
        let last = st.count().saturating_sub(1);
        st.range = (a.min(last), b.clamp(a.min(last), last));
    }
    if let Some(page) = acts.page {
        st.page = page;
    }
    if let Some(pos) = acts.seek {
        st.pos_s = pos.clamp(0.0, st.length());
        if st.playing.is_some() {
            st.playing = Some((now, st.pos_s));
        }
    }
    if acts.loop_off {
        st.looping = false;
    }
    if acts.loop_range {
        st.looping = true;
        st.pos_s = st.range_secs().0 + 1e-3;
        st.playing = Some((now, st.pos_s));
    } else if acts.toggle_play {
        st.playing = match st.playing {
            Some(_) => None,
            None => {
                let (lo, hi) = if st.looping { st.range_secs() } else { (0.0, st.length()) };
                if st.pos_s < lo || st.pos_s >= hi - 1e-3 {
                    st.pos_s = lo + 1e-3;
                }
                Some((now, st.pos_s))
            }
        };
    }
    if acts.clear {
        if let Some(n) = st.notes.as_mut() {
            n.notes.clear();
        }
        st.clear_armed = false;
        if let Err(e) = st.save_notes() {
            app.toast(ToastKind::Error, e);
        }
    }
    if acts.start || acts.again.is_some() {
        start_run(app, acts.again);
    }
    if acts.stop {
        stop_run(app);
    }
    if acts.make_copy {
        start_copy(app, ctx, ffmpeg);
    }
    if acts.cancel_copy {
        if let Some(job) = &app.frames.copy {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }
    if acts.copy_all || acts.save_txt || acts.save_json {
        export(app, ctx, acts.copy_all, acts.save_txt, acts.save_json);
    }
}

fn export(app: &mut AppState, ctx: &egui::Context, copy: bool, txt: bool, json: bool) {
    let st = &app.frames;
    let Some(notes) = &st.notes else { return };
    let kept = st.kept(&st.kept_all());
    let stem =
        st.src.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let rate = st.rate().map_or_else(|| "every frame".to_string(), |r| format!("{r} fps"));
    if copy {
        ctx.copy_text(notes.text(&kept, &st.cuts));
        app.toast(ToastKind::Ok, "Copied the frame explanations");
        return;
    }
    let (text, ext) = if txt {
        (notes.text(&kept, &st.cuts), "txt")
    } else if json {
        (notes.json(&kept, &st.cuts, st.info.as_ref(), |i| st.code_of(i)), "json")
    } else {
        return;
    };
    let name = format!("{stem} - frames ({rate}).{ext}");
    let picked = if ext == "txt" {
        util::pick_save_txt("Save the frame explanations", &name)
    } else {
        rfd::FileDialog::new()
            .set_title("Save the frame explanations")
            .set_file_name(&name)
            .add_filter("JSON", &["json"])
            .save_file()
    };
    let Some(path) = picked else { return };
    let result = if ext == "txt" {
        util::write_text_for_windows(&path, &text)
    } else {
        std::fs::write(&path, text).map_err(Into::into)
    };
    match result {
        Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", path.display())),
        Err(e) => app.toast(ToastKind::Error, format!("{e:#}")),
    }
}

/// ffmpeg finds the cuts on its own thread ([`video::detect_cuts`] at the sensitivity).
fn start_find(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.frames;
    let (Some(ffmpeg), Some(src)) = (ffmpeg.map(Path::to_path_buf), st.src.clone()) else { return };
    if st.finding.is_some() {
        return;
    }
    let slot: Found = Arc::new(Mutex::new(None));
    let (out, repaint, threshold) = (slot.clone(), ctx.clone(), st.sensitivity);
    let work = move || {
        let result = video::detect_cuts(&ffmpeg, &src, threshold).map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(result);
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-frames-cuts".into()).spawn(work) {
        Ok(_) => {
            st.cuts_error = None;
            st.finding = Some((slot, app.time));
        }
        Err(e) => st.cuts_error = Some(format!("Could not start ffmpeg: {e}")),
    }
}

/// Start a run of the frames in use (or one frame again); Bonsai is started when it is stopped and
/// auto-start is off.
fn start_run(app: &mut AppState, single: Option<usize>) {
    if app.frames.run.is_some() || app.frames.notes.is_none() {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let st = &mut app.frames;
    st.run_error = None;
    if let Some(i) = single {
        if let Some(n) = st.notes.as_mut() {
            n.notes.remove(&i);
        }
    }
    st.run = Some(Run { ask: None, started: app.time, took: Vec::new(), cooling: false, failures: 0, single });
}

fn stop_run(app: &mut AppState) {
    if let Some(ask) = app.frames.run.take().and_then(|r| r.ask) {
        app.cancel(ask.id);
    }
}

/// Send the next request of the run when none is on its way (or finish it). A request stays in
/// one shot; the first frame of a shot is asked as a new shot, with nothing before it.
fn drive(app: &mut AppState) {
    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    let st = &mut app.frames;
    let pause_hot = st.pause_hot;
    let (all, rate) = (st.kept_all(), st.rate());
    let kept = st.kept(&all);
    let (Some(f), Some(notes), Some(run)) = (st.frames.as_ref(), st.notes.as_ref(), st.run.as_mut()) else { return };
    if run.ask.is_some() {
        return;
    }
    match (pause_hot, temp) {
        (true, Some(t)) => {
            if run.cooling && t <= COOL_C {
                run.cooling = false;
            } else if !run.cooling && t >= HOT_C {
                run.cooling = true;
            }
            if run.cooling {
                return;
            }
        }
        _ => run.cooling = false,
    }
    let wanted: Vec<usize> = match run.single {
        Some(i) => vec![i],
        None => notes.next_batch(&kept, st.batch),
    };
    if wanted.is_empty() {
        let n = kept.len();
        st.run = None;
        app.toast(ToastKind::Ok, format!("All {n} frames are explained"));
        return;
    }
    let (batch, previous, new_shot) = frames::request_frames(&all, &wanted, &st.cuts);
    let full: Vec<bool> = batch
        .iter()
        .map(|i| frames::gets_details(all.iter().position(|k| k == i).unwrap_or(0), st.details_every))
        .collect();
    let motion = frames::batch_motion(f, &all, &batch, &st.cuts);
    // Only a description written in the same shot.
    let context = previous.and_then(|p| notes.details_before(p)).filter(|(c, _)| *c >= st.cuts.shot_first(batch[0]));
    let camera_ref = frames::camera_ref(&all, batch[0], previous, &st.cuts, f.fps);
    let b = Batch {
        frames: &batch,
        full: &full,
        motion: &motion,
        camera_ref,
        previous,
        context: context.as_ref().map(|(i, text)| (*i, text.as_str())),
        fps: f.fps,
        rate,
        new_shot,
    };
    let messages = match frames::batch_messages(f, &b) {
        Ok(m) => m,
        Err(e) => {
            st.run = None;
            st.run_error = Some(format!("{e:#}"));
            return;
        }
    };
    let n_full = full.iter().filter(|x| **x).count();
    let params = frames::params(n_full, batch.len() - n_full);
    let id = app.submit(JobKind::Chat { messages, params });
    let now = app.time;
    if let Some(run) = app.frames.run.as_mut() {
        run.ask = Some(Ask { id, frames: batch, full, since: now, live: String::new() });
    }
}

/// Bonsai's answers.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let now = app.time;
    let st = &mut app.frames;
    let Some(ask_id) = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| a.id) else { return };
    match ev {
        Event::JobDelta { id, content, .. } if *id == ask_id => {
            if let Some(ask) = st.run.as_mut().and_then(|r| r.ask.as_mut()) {
                ask.live.push_str(content);
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let Some(run) = st.run.as_mut() else { return };
            let Some(ask) = run.ask.take() else { return };
            run.took.push(now - ask.since);
            let got = frames::notes_for(&result.content, &result.finish_reason, &ask.frames);
            if got.is_empty() {
                run.failures += 1;
                if run.failures >= 2 || run.single.is_some() {
                    let start: String = result.content.chars().take(200).collect();
                    st.run = None;
                    st.run_error =
                        Some(format!("Bonsai's answer had no frame in the asked form: \"{}\"", start.trim()));
                }
                return;
            }
            run.failures = 0;
            let single = run.single.is_some();
            if let Some(notes) = st.notes.as_mut() {
                for (i, mut note) in got {
                    let pos = ask.frames.iter().position(|&f| f == i);
                    note.short = note.tracked() && pos.is_some_and(|p| !ask.full.get(p).copied().unwrap_or(true));
                    notes.notes.insert(i, note);
                }
            }
            if single {
                st.run = None;
            }
            if let Err(e) = st.save_notes() {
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

/// Make a copy of the range at the chosen rate (same size, with sound) on its own thread; it opens
/// in the system player when done.
fn start_copy(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.frames;
    let (Some(ffmpeg), Some(src), Some(info), Some(rate)) =
        (ffmpeg.map(Path::to_path_buf), st.src.clone(), st.info, st.rate())
    else {
        return;
    };
    if st.copy.is_some() {
        return;
    }
    let (ta, tb) = st.range_secs();
    let whole = st.whole();
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let part = if whole { String::new() } else { format!(" {ta:.2}-{tb:.2}s") };
    let dst = bh3::config::config_dir().join("frames_preview").join(format!("{stem}{part} ({rate}fps).mp4"));
    if let Some(dir) = dst.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            st.copy_error = Some(format!("Could not create {}: {e}", dir.display()));
            return;
        }
    }
    let (start_s, end_s) = if whole { (0.0, None) } else { (ta, Some(tb)) };
    let prep = Prep {
        src,
        dst: dst.clone(),
        start_s,
        end_s,
        width: (info.width / 2).max(1) * 2,
        height: (info.height / 2).max(1) * 2,
        fps: rate,
        fit: Fit::Stretch,
        audio: true,
        crf: 18,
    };
    let length = prep.length(st.length());
    let cancel = Arc::new(AtomicBool::new(false));
    let shared: CopyShared = Arc::new(Mutex::new((0.0, None)));
    let (c, s, repaint) = (cancel.clone(), shared.clone(), ctx.clone());
    let work = move || {
        let result = video_prep::run(&ffmpeg, &prep, &c, |done| {
            if let Ok(mut g) = s.lock() {
                g.0 = done;
            }
            repaint.request_repaint();
        });
        if let Ok(mut g) = s.lock() {
            g.1 = Some(result.map_err(|e| format!("{e:#}")));
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-frames-copy".into()).spawn(work) {
        Ok(_) => {
            st.copy_error = None;
            st.copy = Some(CopyJob { cancel, shared, length, dst });
        }
        Err(e) => st.copy_error = Some(format!("Could not start ffmpeg: {e}")),
    }
}

/// Open the finished copy in the system player.
fn finish_copy(app: &mut AppState) {
    let st = &mut app.frames;
    let Some(job) = &st.copy else { return };
    let Some(result) = job.shared.lock().ok().and_then(|mut g| g.1.take()) else { return };
    let dst = job.dst.clone();
    st.copy = None;
    match result {
        Ok(()) => {
            if let Err(e) = util::open_path(&dst) {
                st.copy_error = Some(format!("{e:#}"));
            }
        }
        Err(e) if e == "cancelled" => {}
        Err(e) => st.copy_error = Some(e),
    }
}
