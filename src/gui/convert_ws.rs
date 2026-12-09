//! Convert workspace: a ComfyUI input copy of an original video ([`bh3::video_prep`]) - 24 fps, the
//! size the H3 workflows take (512x768 by default), the whole video or one part of it, with its
//! sound - saved into ComfyUI's input folder.
//!
//! - The video: Choose or drop; ffmpeg reads its length, size and frame rate, and decodes its
//!   frames once for the player (the same frames as the Frames and Watch pages).
//! - Player: the frame at the player's time (click it to play or pause; with Crop, the edges cut
//!   off are shaded), the timeline (the part between two handles to drag, the cuts with their
//!   shot's number, the position: click or drag to move it), first frame, a frame back / on, play,
//!   speed, Loop (the part over and over), and the part: the whole video or from / to, Start here /
//!   End here. Keys: Space, Left / Right, I / O, L. The player has no sound (the copy keeps it).
//! - Shots: Find shots (ffmpeg's cuts, saved per video like the Frames and Watch pages' cuts)
//!   shows each shot as a picture that plays (click); ticking shots sets the part from the first
//!   ticked shot to the last (one stretch: shots are unticked from its ends), Only this takes that
//!   shot alone.
//! - For ComfyUI: size (portrait, landscape or custom), how the picture fills it (crop, black
//!   bars, stretch), frame rate (24: what H3 reads), sound, quality.
//! - Save as: ComfyUI's input folder (found from its model folders; the last folder chosen is
//!   kept) and the name of the earlier copies; Convert runs ffmpeg on its own thread with a progress
//!   bar and Cancel.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bh3::frames::{self, Cuts};
use bh3::video::{self, FrameAt, PlayFrames, VideoInfo};
use bh3::video_prep::{self, Fit, Prep};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Margin, Modifiers, Rect, RichText, ScrollArea, Sense,
    Stroke, TextEdit, Ui,
};

use super::app::{AppState, ToastKind};
use super::theme::{self, Palette};
use super::util;
use super::video_panel;
use super::watch_ws::{self, Play};
use super::widgets::{self, icons};

/// Frames kept as textures after they were shown (older ones are let go).
const KEEP_TEXTURES: usize = 120;
/// The player's picture at most this high (points).
const VIEW_H: f32 = 380.0;
/// Width of a shot's card (points).
const SHOT_CARD_W: f32 = 150.0;
const SPEEDS: [(f32, &str); 3] = [(1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// How near (points) a press must be to a part handle to drag it.
const HANDLE_GRAB: f32 = 8.0;
/// The shortest part (seconds).
const MIN_PART_S: f32 = 0.05;

type Slot<T> = Arc<Mutex<Option<T>>>;
/// Find shots on its thread: ffmpeg's cut times.
type Found = Slot<Result<Vec<f32>, String>>;

/// The size of the copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Size {
    #[default]
    Portrait,
    Landscape,
    Custom,
}

/// What a drag on the timeline moves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Handle {
    Start,
    End,
    Position,
}

pub struct ConvertState {
    src: Option<PathBuf>,
    info: Option<VideoInfo>,
    error: Option<String>,
    /// Only a part of the video.
    part: bool,
    start_s: f32,
    end_s: f32,
    size: Size,
    width: u32,
    height: u32,
    fit: Fit,
    fps: u32,
    audio: bool,
    crf: u32,
    /// Where the copy goes (`None`: not chosen yet - ComfyUI's input folder is looked up).
    out_dir: Option<PathBuf>,
    name: String,
    /// The name follows the settings until it is typed in.
    name_auto: bool,
    job: Option<Running>,
    /// The last copy made, or why it failed.
    last: Option<Result<PathBuf, String>>,
    // The player.
    frames: Option<PlayFrames>,
    decoding: Option<Slot<Result<PlayFrames, String>>>,
    frames_error: Option<String>,
    pos_s: f32,
    /// Playing since (app time, position then).
    playing: Option<(f64, f32)>,
    speed: f32,
    /// Play only the part, over and over.
    looping: bool,
    drag: Option<Handle>,
    /// The frames shown, oldest first (let go past [`KEEP_TEXTURES`]).
    shown: VecDeque<String>,
    // The shots.
    cuts: Cuts,
    /// The cuts were found (now or before): the shots are shown.
    looked: bool,
    /// Find shots: ffmpeg on its thread, and when it started.
    finding: Option<(Found, f64)>,
    cuts_error: Option<String>,
    /// The shot card playing.
    play: Option<Play>,
    /// Frames being saved on their thread.
    saving_frames: Option<Slot<Vec<Result<PathBuf, String>>>>,
    /// The frames saved last time (or why each failed).
    last_frames: Vec<Result<PathBuf, String>>,
}

impl Default for ConvertState {
    fn default() -> Self {
        Self {
            src: None,
            info: None,
            error: None,
            part: false,
            start_s: 0.0,
            end_s: 0.0,
            size: Size::Portrait,
            width: 512,
            height: 768,
            fit: Fit::Crop,
            fps: video_prep::H3_FPS,
            audio: true,
            crf: video_prep::DEFAULT_CRF,
            out_dir: None,
            name: String::new(),
            name_auto: true,
            job: None,
            last: None,
            frames: None,
            decoding: None,
            frames_error: None,
            pos_s: 0.0,
            playing: None,
            speed: 1.0,
            looping: true,
            drag: None,
            shown: VecDeque::new(),
            cuts: Cuts::default(),
            looked: false,
            finding: None,
            cuts_error: None,
            play: None,
            saving_frames: None,
            last_frames: Vec::new(),
        }
    }
}

/// A conversion on its own thread.
struct Running {
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    started: f64,
    length: f32,
    dst: PathBuf,
}

#[derive(Default)]
struct Shared {
    done_s: f32,
    result: Option<Result<(), String>>,
}

impl ConvertState {
    fn length(&self) -> f32 {
        self.info.as_ref().map_or(0.0, |i| i.length_s)
    }

    /// The player's length (its frames'), or the video's.
    fn player_length(&self) -> f32 {
        self.frames.as_ref().map_or(self.length(), |f| f.length_s)
    }

    /// The part's start and end (the whole video when there is no part).
    fn part_secs(&self) -> (f32, f32) {
        if self.part {
            (self.start_s, self.end_s)
        } else {
            (0.0, self.length())
        }
    }

    /// Only from `start` to `end` (kept inside the video, at least [`MIN_PART_S`]).
    fn set_part(&mut self, start: f32, end: f32) {
        let length = self.length();
        self.part = true;
        self.start_s = start.clamp(0.0, (length - MIN_PART_S).max(0.0));
        self.end_s = end.max(self.start_s + MIN_PART_S).min(length);
    }

    /// Shot `k`'s start and end (the last one ends with the video).
    fn shot_secs(&self, k: usize) -> Option<(f32, f32)> {
        let f = self.frames.as_ref()?;
        let (a, b) = *self.cuts.shots().get(k)?;
        let end = if b + 1 >= f.count { self.length() } else { frames::frame_time(b + 1, f.fps) };
        Some((frames::frame_time(a, f.fps), end))
    }

    /// The shots wholly inside the part (none without a part).
    fn ticked(&self) -> Vec<usize> {
        let Some(f) = &self.frames else { return Vec::new() };
        if !self.part {
            return Vec::new();
        }
        let tol = 0.5 / f.fps.max(1.0);
        (0..self.cuts.shots().len())
            .filter(|&k| self.shot_secs(k).is_some_and(|(a, b)| a >= self.start_s - tol && b <= self.end_s + tol))
            .collect()
    }

    /// Move the player to `t` (playing goes on from there).
    fn seek(&mut self, t: f32, now: f64) {
        self.pos_s = t.clamp(0.0, self.player_length());
        if self.playing.is_some() {
            self.playing = Some((now, self.pos_s));
        }
    }

    /// The copy to make (needs a video and a folder).
    fn prep(&self) -> Option<Prep> {
        let src = self.src.clone()?;
        let dir = self.out_dir.clone()?;
        let (start_s, end_s) = if self.part { (self.start_s, Some(self.end_s)) } else { (0.0, None) };
        Some(Prep {
            dst: dir.join(self.name.trim()),
            src,
            start_s,
            end_s,
            width: self.width,
            height: self.height,
            fps: self.fps,
            fit: self.fit,
            audio: self.audio,
            crf: self.crf,
        })
    }

    /// Read a newly chosen video, and decode its frames for the player on a thread.
    fn open(&mut self, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
        *self = Self {
            out_dir: self.out_dir.take(),
            size: self.size,
            width: self.width,
            height: self.height,
            fit: self.fit,
            fps: self.fps,
            audio: self.audio,
            crf: self.crf,
            speed: self.speed,
            looping: self.looping,
            ..Self::default()
        };
        let info = match ffmpeg {
            Some(ff) => video::probe(ff, &path),
            None => Err(anyhow::anyhow!(video::NO_FFMPEG)),
        };
        match info {
            Ok(info) => {
                // Portrait or landscape like the video (a custom size stays).
                if self.size != Size::Custom {
                    let portrait = info.portrait();
                    self.size = if portrait { Size::Portrait } else { Size::Landscape };
                    (self.width, self.height) = if portrait { (512, 768) } else { (768, 512) };
                }
                self.end_s = info.length_s;
                self.info = Some(info);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
        if let (Some(ffmpeg), true) = (ffmpeg.map(Path::to_path_buf), self.info.is_some()) {
            let slot: Slot<Result<PlayFrames, String>> = Arc::new(Mutex::new(None));
            let (out, repaint, src) = (slot.clone(), ctx.clone(), path.clone());
            let work = move || {
                let result =
                    frames::decode(&ffmpeg, &src, frames::DEFAULT_SIDE).map(|(_, f)| f).map_err(|e| format!("{e:#}"));
                if let Ok(mut g) = out.lock() {
                    *g = Some(result);
                }
                repaint.request_repaint();
            };
            match std::thread::Builder::new().name("bh3-convert-decode".into()).spawn(work) {
                Ok(_) => self.decoding = Some(slot),
                Err(e) => self.frames_error = Some(format!("Could not start ffmpeg: {e}")),
            }
        }
        self.src = Some(path);
    }

    /// Take the decoded frames (and the video's saved cuts) when they are ready.
    fn poll_decode(&mut self) {
        let Some(slot) = &self.decoding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.decoding = None;
        match result {
            Ok(f) => {
                if let Some(src) = &self.src {
                    self.cuts = Cuts::load(src, f.count);
                    self.looked = !self.cuts.at.is_empty();
                }
                self.frames = Some(f);
            }
            Err(e) => self.frames_error = Some(e),
        }
    }

    /// Take ffmpeg's cuts when they are found (saved for the video).
    fn poll_find(&mut self) {
        let Some((slot, _)) = &self.finding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.finding = None;
        match result {
            Ok(times) => {
                let fps = self.frames.as_ref().map_or(30.0, |f| f.fps);
                self.cuts.set_found(&times, fps);
                self.looked = true;
                self.play = None;
                if let Some(src) = &self.src {
                    if let Err(e) = self.cuts.save(src) {
                        self.cuts_error = Some(format!("{e:#}"));
                    }
                }
            }
            Err(e) => self.cuts_error = Some(e),
        }
    }
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    if app.convert.out_dir.is_none() {
        let dirs = bh3::lora_scan::dirs_for(&app.config, &[]);
        app.convert.out_dir = app.config.convert_dir.clone().or_else(|| video_prep::comfy_input_dir(&dirs));
    }
    // `BH3_CONVERT_VIDEO=<file>` (screenshots): open that video once.
    if app.convert.src.is_none() && app.convert.error.is_none() {
        if let Some(path) = std::env::var_os("BH3_CONVERT_VIDEO").map(PathBuf::from) {
            app.convert.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    // A video dropped on the window.
    let dropped: Option<PathBuf> =
        ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).find(|p| video_panel::is_video(p)));
    if let Some(path) = dropped {
        if app.convert.job.is_none() {
            app.convert.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    finish_job(app);
    finish_frames(app);
    let now = app.time;
    let st = &mut app.convert;
    st.poll_decode();
    st.poll_find();
    play_clock(st, now, ctx);
    if st.job.is_some() || st.finding.is_some() || st.decoding.is_some() || st.saving_frames.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    if st.play.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(15));
    }

    let mut acts = Acts::default();
    read_keys(ctx, &app.convert, &mut acts);
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(14))).show(
        ctx,
        |ui| {
            ScrollArea::vertical().id_salt("convert-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width().min(820.0);
                ui.vertical_centered(|ui| {
                    ui.set_max_width(width);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        page(ui, &mut app.convert, ffmpeg.is_some(), now, &mut acts);
                    });
                });
            });
        },
    );
    apply_player(&mut app.convert, now, &mut acts);
    let shown = &mut app.convert.shown;
    while shown.len() > KEEP_TEXTURES {
        if let Some(uri) = shown.pop_front() {
            ctx.forget_image(&uri);
        }
    }

    if acts.choose {
        let start = app.convert.src.clone();
        if let Some(path) = video_panel_pick(start.as_deref()) {
            app.convert.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    if acts.choose_ffmpeg {
        let start = app.config.ffmpeg_path.clone();
        if let Some(path) = util::pick_file("Choose ffmpeg.exe", "ffmpeg", &["exe"], start.as_deref()) {
            app.config.ffmpeg_path = Some(path);
            app.save_config();
        }
    }
    if acts.find_shots {
        start_find(app, ctx, ffmpeg.as_deref());
    }
    if (acts.save_frame.is_some() || acts.frames_of_videos.is_some()) && app.convert.out_dir.is_none() {
        // No Save as folder yet (none set and ComfyUI's input folder not found): ask for one.
        if let Some(dir) = util::pick_folder("Save the frames in", None) {
            app.config.convert_dir = Some(dir.clone());
            app.save_config();
            app.convert.out_dir = Some(dir);
        }
    }
    if let Some(at) = acts.save_frame {
        let src = app.convert.src.clone();
        start_frames(app, ctx, ffmpeg.as_deref(), src.into_iter().collect(), at);
    }
    if let Some(at) = acts.frames_of_videos {
        let start = app.convert.src.clone();
        let title = format!("Save the {} frame of these videos", at.suffix());
        let videos = util::pick_files(&title, "Videos", &video_panel::VIDEO_EXTENSIONS, start.as_deref());
        start_frames(app, ctx, ffmpeg.as_deref(), videos, at);
    }
    if acts.choose_dir {
        let start = app.convert.out_dir.clone();
        if let Some(dir) = util::pick_folder("Save the copy in", start.as_deref()) {
            app.config.convert_dir = Some(dir.clone());
            app.save_config();
            app.convert.out_dir = Some(dir);
        }
    }
    if acts.convert {
        start_job(app, ctx, ffmpeg.as_deref());
    }
    if acts.cancel {
        if let Some(job) = &app.convert.job {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }
    if let Some(path) = acts.reveal {
        if let Err(e) = util::reveal_in_explorer(&path) {
            app.toast(ToastKind::Error, format!("{e:#}"));
        }
    }
    if let Some(name) = acts.copy_name {
        ctx.copy_text(name);
        app.toast(ToastKind::Ok, "Copied the file name: pick it in the workflow's video loader.");
    }
}

fn video_panel_pick(start: Option<&Path>) -> Option<PathBuf> {
    util::pick_file("Choose the original video", "Videos", &video_panel::VIDEO_EXTENSIONS, start)
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose: bool,
    choose_ffmpeg: bool,
    find_shots: bool,
    /// Save this frame of the loaded video.
    save_frame: Option<FrameAt>,
    /// Choose videos and save this frame (first or last) of each.
    frames_of_videos: Option<FrameAt>,
    choose_dir: bool,
    convert: bool,
    cancel: bool,
    reveal: Option<PathBuf>,
    copy_name: Option<String>,
    // The player.
    seek: Option<f32>,
    toggle_play: bool,
    /// Loop on (from the part's start) or off.
    looping: Option<bool>,
    /// The part's new start and end.
    part: Option<(f32, f32)>,
    /// The part starts / ends at the player's frame.
    start_here: bool,
    end_here: bool,
    /// Tick (true) or untick shot `k`.
    tick: Option<(usize, bool)>,
    /// Only shot `k`.
    only: Option<usize>,
    /// Play or stop this shot card (its first and last frame).
    play: Option<(usize, usize)>,
}

/// Playing: the position follows the clock; with Loop it goes back to the part's start at its end.
fn play_clock(st: &mut ConvertState, now: f64, ctx: &egui::Context) {
    let Some((since, from)) = st.playing else { return };
    let (lo, hi) = if st.looping { st.part_secs() } else { (0.0, st.player_length()) };
    let hi = hi.min(st.player_length());
    let pos = from + ((now - since) as f32) * st.speed;
    if pos >= hi - 1e-4 {
        if st.looping && hi > lo {
            st.pos_s = lo + 1e-3;
            st.playing = Some((now, st.pos_s));
        } else {
            st.pos_s = hi;
            st.playing = None;
            return;
        }
    } else {
        st.pos_s = pos;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(15));
}

/// Space plays / pauses, Left / Right step a frame, I / O set the part's start / end, L loops (not
/// while typing).
fn read_keys(ctx: &egui::Context, st: &ConvertState, acts: &mut Acts) {
    let Some(f) = &st.frames else { return };
    if ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    let here = f.index_at(st.pos_s);
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = Some(frames::frame_time(here.saturating_sub(1), f.fps) + 1e-3);
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = Some(frames::frame_time((here + 1).min(f.count.saturating_sub(1)), f.fps) + 1e-3);
        }
        if i.consume_key(Modifiers::NONE, Key::I) {
            acts.start_here = true;
        }
        if i.consume_key(Modifiers::NONE, Key::O) {
            acts.end_here = true;
        }
        if i.consume_key(Modifiers::NONE, Key::L) {
            acts.looping = Some(!st.looping);
        }
    });
}

/// The player's and the shots' acts.
fn apply_player(st: &mut ConvertState, now: f64, acts: &mut Acts) {
    if let Some((a, b)) = acts.part {
        st.set_part(a, b);
    }
    if let Some(f) = st.frames.clone() {
        let here = f.index_at(st.pos_s);
        let (p0, p1) = st.part_secs();
        if acts.start_here {
            st.set_part(frames::frame_time(here, f.fps).min(p1 - MIN_PART_S), p1);
        }
        if acts.end_here {
            st.set_part(p0, frames::frame_time(here + 1, f.fps).max(p0 + MIN_PART_S));
        }
    }
    let mut to_start = false;
    if let Some((k, on)) = acts.tick {
        if let Some((a, b)) = st.shot_secs(k) {
            if on {
                let (s, e) = if st.part { (st.start_s.min(a), st.end_s.max(b)) } else { (a, b) };
                st.set_part(s, e);
            } else {
                let ticked = st.ticked();
                let (first, last) = (ticked.first().copied(), ticked.last().copied());
                if ticked.len() <= 1 {
                    st.part = false;
                } else if Some(k) == first {
                    if let Some((s, _)) = st.shot_secs(ticked[1]) {
                        st.set_part(s, st.end_s);
                    }
                } else if Some(k) == last {
                    if let Some((_, e)) = st.shot_secs(ticked[ticked.len() - 2]) {
                        st.set_part(st.start_s, e);
                    }
                }
            }
            to_start = true;
        }
    }
    if let Some((a, b)) = acts.only.and_then(|k| st.shot_secs(k)) {
        st.set_part(a, b);
        to_start = true;
    }
    if to_start {
        let t = st.part_secs().0 + 1e-3;
        st.seek(t, now);
    }
    if let Some(t) = acts.seek {
        st.seek(t, now);
    }
    match acts.looping {
        Some(true) => {
            st.looping = true;
            st.pos_s = st.part_secs().0 + 1e-3;
            st.playing = Some((now, st.pos_s));
        }
        Some(false) => st.looping = false,
        None if acts.toggle_play => {
            st.playing = match st.playing {
                Some(_) => None,
                None => {
                    let (lo, hi) = if st.looping { st.part_secs() } else { (0.0, st.player_length()) };
                    if st.pos_s < lo || st.pos_s >= hi - 1e-3 {
                        st.pos_s = lo + 1e-3;
                    }
                    Some((now, st.pos_s))
                }
            };
        }
        None => {}
    }
    if let Some(range) = acts.play {
        st.play = match st.play {
            Some(p) if p.range == range => None,
            _ => Some(Play { range, since: now }),
        };
    }
}

fn page(ui: &mut Ui, st: &mut ConvertState, has_ffmpeg: bool, now: f64, acts: &mut Acts) {
    let running = st.job.is_some();
    ui.label(
        RichText::new(
            "A copy of a video for the H3 workflows in ComfyUI: 24 fps (what H3 reads), a small size, the whole video \
             or one part of it, with its sound.",
        )
        .color(Palette::TEXT_DIM),
    );
    ui.add_space(8.0);
    if !has_ffmpeg {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} {}", icons::WARN, video::NO_FFMPEG)).color(Palette::WARN));
            if ui.button("Choose ffmpeg.exe...").clicked() {
                acts.choose_ffmpeg = true;
            }
        });
        ui.add_space(6.0);
    }

    // The video.
    widgets::panel(ui, "convert-video", "Original video", true, |ui| {
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!running, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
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
                    ui.label(RichText::new("No video yet - choose one or drop it here").color(Palette::TEXT_DIM));
                }
            }
        });
        if let Some(i) = &st.info {
            let text = format!("{:.2} s · {}x{} · {:.0} fps", i.length_s, i.width, i.height, i.fps);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
        frame_row(ui, st, has_ffmpeg, acts);
    });
    let Some(length) = st.info.as_ref().map(|i| i.length_s) else { return };

    // The player and the part.
    widgets::panel(ui, "convert-player", "Player and part", true, |ui| {
        match st.frames.clone() {
            Some(f) => player(ui, st, &f, acts),
            None => {
                ui.horizontal(|ui| {
                    if st.decoding.is_some() {
                        ui.add(egui::Spinner::new().size(13.0));
                        let text = "Reading the video's frames for the player (once per video)...";
                        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                    } else if let Some(e) = &st.frames_error {
                        let text = format!("{} No player: {e}", icons::WARN);
                        ui.label(RichText::new(text).small().color(Palette::ERR));
                    }
                });
            }
        }
        part_row(ui, st, length, acts);
    });

    // The shots.
    if let Some(f) = st.frames.clone() {
        widgets::panel(ui, "convert-shots", "Shots", true, |ui| shots(ui, st, &f, now, running, acts));
    }

    // The settings.
    widgets::panel(ui, "convert-settings", "For ComfyUI", true, |ui| {
        widgets::prop_row(ui, "Size", |ui| {
            let options = [(Size::Portrait, "512x768"), (Size::Landscape, "768x512"), (Size::Custom, "Custom")];
            if widgets::enum_buttons(ui, &mut st.size, &options) {
                match st.size {
                    Size::Portrait => (st.width, st.height) = (512, 768),
                    Size::Landscape => (st.width, st.height) = (768, 512),
                    Size::Custom => {}
                }
            }
        });
        if st.size == Size::Custom {
            widgets::prop_row(ui, "Width x height", |ui| {
                ui.add(egui::DragValue::new(&mut st.width).range(64..=2048).speed(16.0));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.height).range(64..=2048).speed(16.0));
            });
            if !st.width.is_multiple_of(16) || !st.height.is_multiple_of(16) {
                let text = "Use multiples of 16: video models take sizes in steps of 16.";
                ui.label(RichText::new(text).small().color(Palette::WARN));
            }
        }
        widgets::prop_row(ui, "Fill", |ui| {
            let options =
                [(Fit::Crop, Fit::Crop.label()), (Fit::Pad, Fit::Pad.label()), (Fit::Stretch, Fit::Stretch.label())];
            widgets::enum_buttons(ui, &mut st.fit, &options);
        });
        if let Some(i) = &st.info {
            let src = i.width as f32 / i.height.max(1) as f32;
            let dst = st.width as f32 / st.height.max(1) as f32;
            if (src - dst).abs() / dst > 0.02 {
                let text = match st.fit {
                    Fit::Crop => "The video's shape differs: its edges are cut off evenly (shaded in the player).",
                    Fit::Pad => "The video's shape differs: black bars fill the rest.",
                    Fit::Stretch => "The video's shape differs: it is squeezed - the person looks wider or thinner.",
                };
                let color = if st.fit == Fit::Stretch { Palette::WARN } else { Palette::TEXT_DIM };
                ui.label(RichText::new(text).small().color(color));
            }
        }
        widgets::prop_row(ui, "Frame rate", |ui| {
            ui.add(egui::DragValue::new(&mut st.fps).range(8..=60).suffix(" fps"));
            if st.fps != video_prep::H3_FPS && ui.small_button("24").on_hover_text("H3 reads video at 24 fps").clicked()
            {
                st.fps = video_prep::H3_FPS;
            }
        });
        ui.checkbox(&mut st.audio, "Keep the sound");
        widgets::prop_row(ui, "Quality", |ui| {
            ui.add(egui::Slider::new(&mut st.crf, 10..=28).text("CRF"))
                .on_hover_text("Lower is better and bigger; 14 (default) is near lossless");
        });
    });

    // Save as.
    let auto = st.prep().map(|p| video_prep::default_name(&p, length));
    if st.name_auto || st.name.trim().is_empty() {
        if let Some(name) = &auto {
            st.name.clone_from(name);
            st.name_auto = true;
        }
    }
    widgets::panel(ui, "convert-save", "Save as", true, |ui| {
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new(format!("{} Folder...", icons::FOLDER))).clicked() {
                acts.choose_dir = true;
            }
            match &st.out_dir {
                Some(d) => {
                    let text = d.display().to_string();
                    ui.add(egui::Label::new(RichText::new(text).small()).truncate());
                }
                None => {
                    ui.label(RichText::new("No folder: choose ComfyUI's input folder").small().color(Palette::WARN));
                }
            }
        });
        ui.horizontal(|ui| {
            let resp = ui.add(TextEdit::singleline(&mut st.name).desired_width(ui.available_width() - 70.0));
            if resp.changed() {
                st.name_auto = false;
            }
            if !st.name_auto && ui.small_button("Auto").on_hover_text("The name from the settings").clicked() {
                st.name_auto = true;
            }
        });
        if let Some(p) = st.prep() {
            if p.dst.is_file() {
                ui.label(
                    RichText::new("A file with this name is there: Convert replaces it.").small().color(Palette::WARN),
                );
            }
        }
    });

    ui.add_space(8.0);
    match &st.job {
        Some(job) => {
            let done = job.shared.lock().map(|s| s.done_s).unwrap_or(0.0);
            let fraction = if job.length > 0.0 { (done / job.length).clamp(0.0, 1.0) } else { 0.0 };
            let secs = widgets::fmt_secs((now - job.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("Converting... {:.0} % · {secs}", fraction * 100.0)));
            if ui.button("Cancel").clicked() {
                acts.cancel = true;
            }
        }
        None => {
            let ready = has_ffmpeg && st.prep().is_some() && !st.name.trim().is_empty();
            let resp = ui
                .allocate_ui(egui::vec2(220.0, 36.0), |ui| {
                    widgets::primary_button(ui, &format!("{} Convert", icons::PLAY), ready)
                })
                .inner
                .on_disabled_hover_text("Choose a video and a folder (and ffmpeg)");
            if resp.clicked() {
                acts.convert = true;
            }
        }
    }
    match &st.last {
        Some(Ok(path)) => {
            ui.add_space(4.0);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(format!("{} Saved {name}", icons::CHECK)).color(Palette::OK));
            ui.horizontal(|ui| {
                if ui.small_button("Show in folder").clicked() {
                    acts.reveal = Some(path.clone());
                }
                if ui.small_button("Copy the name").clicked() {
                    acts.copy_name = Some(name.clone());
                }
            });
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
        }
        None => {}
    }
}

/// Save this frame (the player's, at full size), Save last frame and Frames of videos (the first or
/// last frame of each), with what the last one saved.
fn frame_row(ui: &mut Ui, st: &ConvertState, has_ffmpeg: bool, acts: &mut Acts) {
    let saving = st.saving_frames.is_some();
    let where_to = match &st.out_dir {
        Some(d) => format!("in {}", d.display()),
        None => "in a folder you choose".to_string(),
    };
    let src = st.src.as_deref().unwrap_or(Path::new("VIDEO"));
    // The player's frame and its time.
    let here = st.frames.as_ref().map(|f| {
        let i = f.index_at(st.pos_s);
        (i, frames::frame_time(i, f.fps))
    });
    ui.horizontal_wrapped(|ui| {
        let ready = has_ffmpeg && !saving && st.info.is_some();
        let this = here.map(|(_, t)| FrameAt::Time(t));
        let tip = match (here, this) {
            (Some((i, t)), Some(at)) => format!(
                "The player's frame (frame {}, {}) at the video's full size, as {}, {where_to}",
                i + 1,
                bh3::lengths::shot_timestamp(t),
                video::frame_name(src, at)
            ),
            _ => "The player's frame at the video's full size".to_string(),
        };
        let resp = ui
            .add_enabled(ready && this.is_some(), egui::Button::new(format!("{} Save this frame", icons::IMAGE)))
            .on_hover_text(tip)
            .on_disabled_hover_text("Choose a video and wait for the player (and ffmpeg)");
        if resp.clicked() {
            acts.save_frame = this;
        }
        let last = format!("The video's final frame as {}, {where_to}", video::frame_name(src, FrameAt::Last));
        let resp = ui
            .add_enabled(ready, egui::Button::new("Save last frame"))
            .on_hover_text(last)
            .on_disabled_hover_text("Choose a video (and ffmpeg)");
        if resp.clicked() {
            acts.save_frame = Some(FrameAt::Last);
        }
        ui.add_enabled_ui(has_ffmpeg && !saving, |ui| {
            ui.menu_button(format!("{} Frames of videos", icons::FILM_STRIP), |ui| {
                for (at, label) in [(FrameAt::First, "First frames..."), (FrameAt::Last, "Last frames...")] {
                    let tip = format!(
                        "Choose one or more videos: the {} frame of each as VIDEO_{}.png, {where_to}",
                        at.suffix(),
                        at.suffix()
                    );
                    if ui.button(label).on_hover_text(tip).clicked() {
                        acts.frames_of_videos = Some(at);
                        ui.close_menu();
                    }
                }
            })
            .response
            .on_hover_text("The first or the last frame of several videos at once");
        });
        if saving {
            ui.add(egui::Spinner::new().size(13.0));
            ui.label(RichText::new("Saving...").small().color(Palette::TEXT_DIM));
        }
    });
    let saved: Vec<&PathBuf> = st.last_frames.iter().filter_map(|r| r.as_ref().ok()).collect();
    if let Some(first) = saved.first() {
        let text = match saved.as_slice() {
            [one] => format!("{} Saved {}", icons::CHECK, file_name(one)),
            many => format!("{} Saved {} frames", icons::CHECK, many.len()),
        };
        ui.horizontal_wrapped(|ui| {
            let names: Vec<String> = saved.iter().map(|p| p.display().to_string()).collect();
            ui.label(RichText::new(text).small().color(Palette::OK)).on_hover_text(names.join("\n"));
            if ui.small_button("Show in folder").clicked() {
                acts.reveal = Some((*first).clone());
            }
            if let [one] = saved.as_slice() {
                if ui.small_button("Copy the name").clicked() {
                    acts.copy_name = Some(file_name(one));
                }
            }
        });
    }
    for e in st.last_frames.iter().filter_map(|r| r.as_ref().err()) {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The frame at the player's time, the timeline and the controls.
fn player(ui: &mut Ui, st: &mut ConvertState, f: &PlayFrames, acts: &mut Acts) {
    let here = f.index_at(st.pos_s);
    let uri = util::file_uri(&f.frame(here));
    remember(&mut st.shown, &uri);
    let max_w = ui.available_width();
    let resp = ui
        .vertical_centered(|ui| {
            let img = egui::Image::new(uri)
                .max_height(VIEW_H)
                .max_width(max_w)
                .corner_radius(CornerRadius::same(4))
                .sense(Sense::click());
            ui.add(img)
        })
        .inner;
    let shaded = st.fit == Fit::Crop && shade_crop(ui, resp.rect, st.width, st.height);
    let tip = if st.playing.is_some() { "Pause (Space)" } else { "Play (Space)" };
    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        acts.toggle_play = true;
    }
    ui.add_space(4.0);
    timeline(ui, st, f, acts);
    ui.horizontal_wrapped(|ui| {
        let tip = if st.looping { "To the part's start" } else { "To the first frame" };
        if widgets::icon_button(ui, icons::SKIP_BACK, tip).clicked() {
            acts.seek = Some(if st.looping { st.part_secs().0 + 1e-3 } else { 0.0 });
        }
        if widgets::icon_button(ui, icons::LEFT, "A frame back (Left)").clicked() {
            acts.seek = Some(frames::frame_time(here.saturating_sub(1), f.fps) + 1e-3);
        }
        let (icon, tip) =
            if st.playing.is_some() { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::RIGHT, "A frame on (Right)").clicked() {
            acts.seek = Some(frames::frame_time((here + 1).min(f.count.saturating_sub(1)), f.fps) + 1e-3);
        }
        ui.add_space(6.0);
        for (speed, label) in SPEEDS {
            if ui.selectable_label((st.speed - speed).abs() < 1e-3, label).on_hover_text("Playing speed").clicked() {
                st.speed = speed;
                acts.seek = Some(st.pos_s);
            }
        }
        ui.add_space(6.0);
        let mut looping = st.looping;
        let label = if st.part { "Loop the part (L)" } else { "Loop (L)" };
        if ui.checkbox(&mut looping, label).on_hover_text("Play it over and over").changed() {
            acts.looping = Some(looping);
        }
        ui.add_space(6.0);
        let shot = match st.cuts.at.is_empty() {
            true => String::new(),
            false => format!(" · shot {}", st.cuts.shot_index(here) + 1),
        };
        let text = format!("{:.2} / {:.2} s · frame {}{shot}", st.pos_s, f.length_s, here + 1);
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });
    let mut note = "The player has no sound (the copy keeps it).".to_string();
    if shaded {
        note = format!("Shaded: the edges Crop cuts off for {}x{}. {note}", st.width, st.height);
    }
    ui.label(RichText::new(note).small().color(Palette::TEXT_FAINT));
}

/// Shade the edges of `rect` (the picture) that Crop cuts off for a `w` x `h` copy; `true` when
/// some are.
fn shade_crop(ui: &Ui, rect: Rect, w: u32, h: u32) -> bool {
    if rect.width() < 20.0 || rect.height() < 20.0 {
        return false;
    }
    let src = rect.width() / rect.height();
    let dst = w as f32 / h.max(1) as f32;
    if (src - dst).abs() / dst <= 0.02 {
        return false;
    }
    let kept = if src > dst {
        Rect::from_center_size(rect.center(), egui::vec2(rect.height() * dst, rect.height()))
    } else {
        Rect::from_center_size(rect.center(), egui::vec2(rect.width(), rect.width() / dst))
    };
    let painter = ui.painter_at(rect);
    let shade = Color32::from_black_alpha(170);
    let edges = if src > dst {
        [
            Rect::from_min_max(rect.min, egui::pos2(kept.left(), rect.bottom())),
            Rect::from_min_max(egui::pos2(kept.right(), rect.top()), rect.max),
        ]
    } else {
        [
            Rect::from_min_max(rect.min, egui::pos2(rect.right(), kept.top())),
            Rect::from_min_max(egui::pos2(rect.left(), kept.bottom()), rect.max),
        ]
    };
    for r in edges {
        painter.rect_filled(r, CornerRadius::ZERO, shade);
    }
    painter.rect_stroke(kept, CornerRadius::ZERO, Stroke::new(1.0_f32, Color32::WHITE), egui::StrokeKind::Inside);
    true
}

/// The timeline: the video from left to right, the part between its two handles, the cuts as orange
/// lines with the shot's number and the player's position. Drag a handle to move it (the player
/// shows its frame); click or drag elsewhere to move the player.
fn timeline(ui: &mut Ui, st: &mut ConvertState, f: &PlayFrames, acts: &mut Acts) {
    let count = f.count.max(1);
    let len = f.length_s.max(1e-3);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click_and_drag());
    let w = rect.width().max(1.0);
    let x_of = |t: f32| rect.left() + (t / len).clamp(0.0, 1.0) * w;
    let frame_at = |x: f32| ((((x - rect.left()) / w) * count as f32).floor().max(0.0) as usize).min(count - 1);
    let (p0, p1) = st.part_secs();
    let (xs, xe) = (x_of(p0), x_of(p1));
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
            let t = frames::frame_time(fr, f.fps);
            match st.drag.unwrap_or(Handle::Position) {
                Handle::Start => acts.part = Some((t.min(p1 - MIN_PART_S), p1)),
                Handle::End => acts.part = Some((p0, frames::frame_time(fr + 1, f.fps).max(p0 + MIN_PART_S))),
                Handle::Position => {}
            }
            acts.seek = Some(t + 1e-3);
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
    if st.part {
        let band = Rect::from_min_max(egui::pos2(xs, track.top()), egui::pos2(xe, track.bottom()));
        painter.rect_filled(band, CornerRadius::ZERO, Palette::BLUE.gamma_multiply(0.35));
    }
    // The cuts.
    for (k, &c) in st.cuts.at.iter().enumerate() {
        let x = x_of(frames::frame_time(c, f.fps));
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
    // The part's handles.
    for x in [xs, xe] {
        let r = Rect::from_center_size(egui::pos2(x, track.center().y), egui::vec2(5.0, track.height() + 6.0));
        painter.rect_filled(r, CornerRadius::same(2), Palette::BLUE);
    }
    // The player's position.
    let px = x_of(st.pos_s);
    painter.line_segment(
        [egui::pos2(px, rect.top() + 2.0), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    let tip = tip_frame.map(|fr| {
        let shot =
            if st.cuts.at.is_empty() { String::new() } else { format!(" · shot {}", st.cuts.shot_index(fr) + 1) };
        format!(
            "Frame {} · {:.2} s{shot}\nDrag the blue handles to set the part",
            fr + 1,
            frames::frame_time(fr, f.fps)
        )
    });
    if let Some(text) = tip {
        resp.on_hover_text_at_pointer(text);
    }
}

/// The part: the whole video or from / to (seconds), its length, Start here / End here.
fn part_row(ui: &mut Ui, st: &mut ConvertState, length: f32, acts: &mut Acts) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Part").strong());
        ui.radio_value(&mut st.part, false, "The whole video");
        ui.radio_value(&mut st.part, true, "From");
        let speed = 0.02;
        let from = egui::DragValue::new(&mut st.start_s).range(0.0..=length).speed(speed).max_decimals(3).suffix(" s");
        if ui.add_enabled(st.part, from).changed() {
            st.end_s = st.end_s.max(st.start_s + MIN_PART_S);
        }
        ui.label("to");
        let to = egui::DragValue::new(&mut st.end_s).range(0.0..=length).speed(speed).max_decimals(3).suffix(" s");
        ui.add_enabled(st.part, to);
        st.start_s = st.start_s.clamp(0.0, (length - MIN_PART_S).max(0.0));
        st.end_s = st.end_s.max(st.start_s + MIN_PART_S).min(length);
        let (a, b) = st.part_secs();
        ui.label(RichText::new(format!("{:.2} s", (b - a).max(0.0))).color(Palette::TEXT_DIM));
        if st.frames.is_some() {
            if ui.small_button("Start here (I)").on_hover_text("The part starts at the player's frame").clicked() {
                acts.start_here = true;
            }
            if ui.small_button("End here (O)").on_hover_text("The part ends after the player's frame").clicked() {
                acts.end_here = true;
            }
        }
    });
}

/// Find shots, and the shots as pictures that play, to tick.
fn shots(ui: &mut Ui, st: &mut ConvertState, f: &PlayFrames, now: f64, running: bool, acts: &mut Acts) {
    ui.horizontal(|ui| {
        let label = if st.looked { "Find the shots again" } else { "Find shots" };
        let find = ui.add_enabled(st.finding.is_none(), egui::Button::new(format!("{} {label}", icons::SEARCH)));
        let tip = "ffmpeg finds the cuts between shots (kept for this video, as on the Frames and Watch pages)";
        if find.on_hover_text(tip).clicked() {
            acts.find_shots = true;
        }
        if let Some((_, since)) = &st.finding {
            ui.add(egui::Spinner::new().size(13.0));
            let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
            ui.label(RichText::new(format!("finding the shots... {secs}")).small().color(Palette::TEXT_DIM));
        }
    });
    if let Some(e) = &st.cuts_error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
    let shots = st.cuts.shots();
    let hint = if !st.looked {
        "Find shots shows each shot here: click its picture to play it, tick the shots to convert."
    } else if shots.len() <= 1 {
        "No cuts: the video is one shot."
    } else {
        "Click a picture to play its shot. Tick shots to convert them: the part runs from the first ticked shot to \
         the last."
    };
    ui.label(RichText::new(hint).small().color(Palette::TEXT_DIM));
    if !st.looked || shots.len() <= 1 {
        return;
    }
    ui.add_space(4.0);
    let ticked = st.ticked();
    let aspect = st.info.as_ref().map_or(0.67, |i| i.width as f32 / i.height.max(1) as f32);
    let size = egui::vec2(SHOT_CARD_W, (SHOT_CARD_W / aspect.max(0.1)).clamp(84.0, 220.0));
    let gap = 10.0;
    // The card's width with its margin and stroke.
    let outer = SHOT_CARD_W + 20.0;
    let per_row = (((ui.available_width() + gap) / (outer + gap)).floor() as usize).max(1);
    let all: Vec<(usize, (usize, usize))> = shots.into_iter().enumerate().collect();
    for row in all.chunks(per_row) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &(k, range) in row {
                shot_card(ui, st, f, (k, range), &ticked, (size, now, running), acts);
            }
        });
        ui.add_space(gap);
    }
}

/// One shot: its picture (click to play), its tick, Only this and its times.
fn shot_card(
    ui: &mut Ui,
    st: &mut ConvertState,
    f: &PlayFrames,
    (k, (a, b)): (usize, (usize, usize)),
    ticked: &[usize],
    (size, now, running): (egui::Vec2, f64, bool),
    acts: &mut Acts,
) {
    let on = ticked.contains(&k);
    // A shot inside the part: unticking it would split the part in two.
    let middle = on && ticked.first() != Some(&k) && ticked.last() != Some(&k);
    let stroke = if on { theme::accent(ui.ctx()) } else { Palette::OUTLINE };
    let frame =
        widgets::card_frame().inner_margin(Margin::same(8)).stroke(Stroke::new(if on { 2.0_f32 } else { 1.0 }, stroke));
    frame.show(ui, |ui| {
        ui.set_width(SHOT_CARD_W);
        ui.vertical(|ui| {
            if watch_ws::player(ui, f, (a, b), st.play, now, size, &mut st.shown) {
                acts.play = Some((a, b));
            }
            ui.horizontal(|ui| {
                let mut tick = on;
                let resp =
                    ui.add_enabled(!running && !middle, egui::Checkbox::new(&mut tick, format!("Shot {}", k + 1)));
                let tip = "The part is one stretch: untick the shots at its ends, or use Only this";
                if resp.on_disabled_hover_text(tip).changed() {
                    acts.tick = Some((k, tick));
                }
                if ticked != [k] {
                    let only = ui.add_enabled(!running, egui::Button::new("Only this").small());
                    if only.on_hover_text("Convert only this shot").clicked() {
                        acts.only = Some(k);
                    }
                }
            });
            if let Some((sa, sb)) = st.shot_secs(k) {
                let text = format!("{sa:.2} - {sb:.2} s · {:.1} s", sb - sa);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
        });
    });
}

/// `uri` was just shown (moved to the newest).
fn remember(shown: &mut VecDeque<String>, uri: &str) {
    if let Some(at) = shown.iter().position(|u| u == uri) {
        shown.remove(at);
    }
    shown.push_back(uri.to_string());
}

/// Find the cuts with ffmpeg on its own thread.
fn start_find(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.convert;
    let (Some(ffmpeg), Some(src)) = (ffmpeg.map(Path::to_path_buf), st.src.clone()) else { return };
    if st.finding.is_some() {
        return;
    }
    let slot: Found = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let work = move || {
        let result = video::detect_cuts(&ffmpeg, &src, video::DEFAULT_THRESHOLD).map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(result);
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-convert-cuts".into()).spawn(work) {
        Ok(_) => {
            st.cuts_error = None;
            st.finding = Some((slot, app.time));
        }
        Err(e) => st.cuts_error = Some(format!("Could not start ffmpeg: {e}")),
    }
}

/// Start ffmpeg on its own thread.
fn start_job(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.convert;
    let (Some(ffmpeg), Some(prep)) = (ffmpeg.map(Path::to_path_buf), st.prep()) else { return };
    if st.job.is_some() {
        return;
    }
    let length = prep.length(st.length());
    let cancel = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Mutex::new(Shared::default()));
    let (c, s, repaint) = (cancel.clone(), shared.clone(), ctx.clone());
    let dst = prep.dst.clone();
    let work = move || {
        let result = video_prep::run(&ffmpeg, &prep, &c, |done| {
            if let Ok(mut g) = s.lock() {
                g.done_s = done;
            }
            repaint.request_repaint();
        });
        if let Ok(mut g) = s.lock() {
            g.result = Some(result.map_err(|e| format!("{e:#}")));
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-convert".into()).spawn(work) {
        Ok(_) => {
            st.last = None;
            st.job = Some(Running { cancel, shared, started: app.time, length, dst });
        }
        Err(e) => st.last = Some(Err(format!("Could not start the conversion: {e}"))),
    }
}

/// Save frame `at` of each video into the Save as folder, on its own thread.
fn start_frames(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, videos: Vec<PathBuf>, at: FrameAt) {
    let st = &mut app.convert;
    let (Some(ffmpeg), Some(dir)) = (ffmpeg.map(Path::to_path_buf), st.out_dir.clone()) else { return };
    if videos.is_empty() || st.saving_frames.is_some() {
        return;
    }
    let slot: Slot<Vec<Result<PathBuf, String>>> = Arc::new(Mutex::new(None));
    let (out, repaint) = (slot.clone(), ctx.clone());
    let spawned = std::thread::Builder::new().name("bh3-frames".into()).spawn(move || {
        let made = videos
            .iter()
            .map(|v| {
                let dst = dir.join(video::frame_name(v, at));
                video::save_frame(&ffmpeg, v, at, &dst).map(|()| dst).map_err(|e| format!("{e:#}"))
            })
            .collect();
        if let Ok(mut g) = out.lock() {
            *g = Some(made);
        }
        repaint.request_repaint();
    });
    match spawned {
        Ok(_) => st.saving_frames = Some(slot),
        Err(e) => st.last_frames = vec![Err(format!("Could not start ffmpeg: {e}"))],
    }
}

/// Take the saved frames.
fn finish_frames(app: &mut AppState) {
    let Some(slot) = &app.convert.saving_frames else { return };
    let Some(made) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
    app.convert.saving_frames = None;
    let saved: Vec<&PathBuf> = made.iter().filter_map(|r| r.as_ref().ok()).collect();
    match saved.as_slice() {
        [] => {}
        [one] => app.toast(ToastKind::Ok, format!("Saved {}", file_name(one))),
        many => app.toast(ToastKind::Ok, format!("Saved {} frames", many.len())),
    }
    app.convert.last_frames = made;
}

/// Take the finished conversion's result.
fn finish_job(app: &mut AppState) {
    let Some(job) = &app.convert.job else { return };
    let result = job.shared.lock().ok().and_then(|mut g| g.result.take());
    let Some(result) = result else { return };
    let dst = job.dst.clone();
    app.convert.job = None;
    match result {
        Ok(()) => {
            let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            app.toast(ToastKind::Ok, format!("Saved {name}"));
            app.convert.last = Some(Ok(dst));
        }
        Err(e) if e == "cancelled" => app.convert.last = None,
        Err(e) => app.convert.last = Some(Err(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 10 s video at 10 fps with cuts at 3 s and 6 s (shots 0-3, 3-6, 6-10 s).
    fn with_shots() -> ConvertState {
        ConvertState {
            info: Some(VideoInfo { length_s: 10.0, width: 512, height: 768, fps: 10.0 }),
            end_s: 10.0,
            frames: Some(PlayFrames { dir: PathBuf::new(), count: 100, fps: 10.0, length_s: 10.0 }),
            cuts: Cuts { count: 100, at: vec![30, 60], off: Default::default() },
            ..ConvertState::default()
        }
    }

    fn tick(st: &mut ConvertState, k: usize, on: bool) {
        apply_player(st, 0.0, &mut Acts { tick: Some((k, on)), ..Acts::default() });
    }

    #[test]
    fn ticking_shots_sets_one_stretch() {
        let mut st = with_shots();
        tick(&mut st, 1, true);
        assert!(st.part);
        assert_eq!(st.ticked(), vec![1]);
        assert!((st.start_s - 3.0).abs() < 1e-4 && (st.end_s - 6.0).abs() < 1e-4);
        // The last shot: the part runs on to the video's end.
        tick(&mut st, 2, true);
        assert_eq!(st.ticked(), vec![1, 2]);
        assert!((st.end_s - 10.0).abs() < 1e-4);
        // The first shot too, then unticked from the start: shots 2 and 3 are left.
        tick(&mut st, 0, true);
        assert_eq!(st.ticked(), vec![0, 1, 2]);
        tick(&mut st, 0, false);
        assert_eq!(st.ticked(), vec![1, 2]);
        tick(&mut st, 2, false);
        assert_eq!(st.ticked(), vec![1]);
        // The last ticked shot unticked: the whole video.
        tick(&mut st, 1, false);
        assert!(!st.part);
        assert!(st.ticked().is_empty());
    }

    #[test]
    fn only_this_and_the_player_goes_to_the_part() {
        let mut st = with_shots();
        st.pos_s = 9.0;
        apply_player(&mut st, 0.0, &mut Acts { only: Some(2), ..Acts::default() });
        assert_eq!(st.ticked(), vec![2]);
        assert!((st.pos_s - 6.0).abs() < 0.01);
    }

    #[test]
    fn loop_plays_the_part_over() {
        let mut st = with_shots();
        st.set_part(3.0, 6.0);
        apply_player(&mut st, 0.0, &mut Acts { looping: Some(true), ..Acts::default() });
        assert!(st.playing.is_some());
        let ctx = egui::Context::default();
        play_clock(&mut st, 3.5, &ctx);
        assert!(st.pos_s < 3.1, "back at the part's start: {}", st.pos_s);
        assert!(st.playing.is_some());
    }

    #[test]
    fn start_and_end_here_follow_the_player() {
        let mut st = with_shots();
        st.pos_s = 2.05;
        apply_player(&mut st, 0.0, &mut Acts { start_here: true, ..Acts::default() });
        assert!(st.part && (st.start_s - 2.0).abs() < 1e-4 && (st.end_s - 10.0).abs() < 1e-4);
        st.pos_s = 4.05;
        apply_player(&mut st, 0.0, &mut Acts { end_here: true, ..Acts::default() });
        assert!((st.end_s - 4.1).abs() < 1e-4);
    }
}
