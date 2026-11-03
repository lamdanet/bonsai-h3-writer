//! Frames workspace: every frame of a video explained by Bonsai ([`bh3::frames`]), and the video
//! played at another frame rate to see what that rate keeps of the motion.
//!
//! - Left: the video (Choose or drop; ffmpeg decodes its frames once); the frame rate looked at
//!   (the video's own, or 24 / 16 / 12 / 8 / 6 / custom: the frame nearest each step is kept) with
//!   a real copy at that rate for the system player; the range (whole, from-to, a shot); Bonsai's
//!   settings (frame size, frames per request, full details every N frames, pause when hot);
//!   Start / Stop / Continue with progress; Copy and Save.
//! - Middle: the player (the original beside the video at the chosen rate, each kept frame held
//!   until the next; speed 1x / 1/2x / 1/4x; the shown frame's explanation under it) and the kept
//!   frames as cards (picture, Details, Changed, Explain again), 24 a page.
//! - A run sends one request per few frames and saves after each answer: Stop (or a crash) loses at
//!   most the request on its way.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bh3::frames::{self, Batch, FrameNotes};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames, VideoInfo};
use bh3::video_prep::{self, Fit, Prep};
use eframe::egui::{
    self, Align, CornerRadius, Key, Layout, Margin, Modifiers, RichText, ScrollArea, Sense, TextEdit, Ui,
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

/// The frame rate looked at.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RateChoice {
    Original,
    Preset(u32),
    Custom,
}

/// The frames, and the tiny ones of the filmstrip (`None` when ffmpeg could not make them).
type Decoded = Result<(VideoInfo, PlayFrames, Option<PlayFrames>), String>;
/// Height of the filmstrip's frames as decoded (px), and as shown (points).
const THUMB_H: u32 = 96;
const STRIP_IMG_H: f32 = 64.0;
/// A copy's progress (seconds done) and result.
type CopyShared = Arc<Mutex<(f32, Option<Result<(), String>>)>>;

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
    /// Longest side of the frames (px).
    side: u32,
    choice: RateChoice,
    custom_rate: u32,
    notes: Option<FrameNotes>,
    /// Only a part of the video.
    part: bool,
    from_s: f32,
    to_s: f32,
    scan: Option<(JobId, f64)>,
    shots: Vec<(f32, PathBuf)>,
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
            side: frames::DEFAULT_SIDE,
            choice: RateChoice::Original,
            custom_rate: 10,
            notes: None,
            part: false,
            from_s: 0.0,
            to_s: 0.0,
            scan: None,
            shots: Vec::new(),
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

    /// Every kept frame of the video at the rate.
    fn kept_all(&self) -> Vec<usize> {
        self.frames.as_ref().map_or_else(Vec::new, |f| frames::kept_frames(f.count, f.fps, self.rate()))
    }

    /// The kept frames in the range.
    fn kept(&self, all: &[usize]) -> Vec<usize> {
        let Some(f) = &self.frames else { return Vec::new() };
        if !self.part {
            return all.to_vec();
        }
        all.iter()
            .copied()
            .filter(|&i| (self.from_s - 1e-3..=self.to_s + 1e-3).contains(&frames::frame_time(i, f.fps)))
            .collect()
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
                if !self.part {
                    self.to_s = frames.length_s;
                }
                self.pos_s = self.pos_s.min(frames.length_s);
                self.info = Some(info);
                // The same frames, or none (the filmstrip then shows the big ones).
                self.thumbs = thumbs.filter(|t| t.count == frames.count);
                self.frames = Some(frames);
                self.load_notes();
                self.page = self.page_of_player();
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

    /// The frames of the request on its way.
    fn asking(&self) -> &[usize] {
        self.run.as_ref().and_then(|r| r.ask.as_ref()).map_or(&[], |a| a.frames.as_slice())
    }
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose: bool,
    choose_ffmpeg: bool,
    find_shots: bool,
    redecode: bool,
    rate_changed: bool,
    start: bool,
    stop: bool,
    again: Option<usize>,
    clear: bool,
    seek: Option<f32>,
    /// Show this page of frame cards.
    page: Option<usize>,
    toggle_play: bool,
    copy_all: bool,
    save_txt: bool,
    save_json: bool,
    make_copy: bool,
    cancel_copy: bool,
    edited: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    // `BH3_FRAMES_VIDEO=<file>` (screenshots and tests): open that video once, at `BH3_FRAMES_RATE`
    // fps, the player at `BH3_FRAMES_AT` seconds, only `BH3_FRAMES_PART=<from>-<to>` seconds, and
    // with `BH3_FRAMES_START=1` the run started once the frames are ready.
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
            let part = env("BH3_FRAMES_PART").and_then(|v| {
                let (a, b) = v.split_once('-')?;
                Some((a.trim().parse::<f32>().ok()?, b.trim().parse::<f32>().ok()?))
            });
            if let Some((from, to)) = part {
                (app.frames.part, app.frames.from_s, app.frames.to_s) = (true, from, to);
            }
            app.frames.env_start = env("BH3_FRAMES_START").is_some_and(|v| v.trim() == "1");
        }
    }
    // Once the first server status is in (a start sent before it would not start Bonsai).
    if app.frames.env_start && app.frames.notes.is_some() && app.status.install_ok {
        app.frames.env_start = false;
        start_run(app, None);
    }
    let dropped = ctx.input(|i| video_panel::dropped_video(&i.raw.dropped_files));
    if let Some(path) = dropped {
        if app.frames.run.is_none() {
            app.frames.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    app.frames.poll_decode();
    finish_copy(app);
    drive(app);

    let now = app.time;
    let mut acts = Acts::default();
    // Playing: the position follows the clock.
    let length = app.frames.length();
    if let Some((since, from)) = app.frames.playing {
        let pos = from + ((now - since) as f32) * app.frames.speed;
        if pos >= length {
            app.frames.pos_s = length;
            app.frames.playing = None;
        } else {
            app.frames.pos_s = pos;
            ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
    }
    let busy = app.frames.decoding.is_some() || app.frames.copy.is_some() || app.frames.scan.is_some();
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

    apply(app, ctx, ffmpeg.as_deref(), acts);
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

/// Space plays / pauses, Left / Right step a kept frame (not while typing).
fn read_keys(app: &AppState, ctx: &egui::Context, acts: &mut Acts) {
    if app.frames.frames.is_none() || ctx.memory(|m| m.focused().is_some()) {
        return;
    }
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Space) {
            acts.toggle_play = true;
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
            acts.seek = step(&app.frames, -1);
        }
        if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
            acts.seek = step(&app.frames, 1);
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
                    let tip = "ffmpeg makes a copy at this rate (with its sound) and your video player opens it";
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

    let length = st.length();
    widgets::panel(ui, "frames-range", "Range", false, |ui| {
        ui.add_enabled_ui(!running, |ui| {
            ui.horizontal(|ui| {
                ui.radio_value(&mut st.part, false, "The whole video");
                ui.radio_value(&mut st.part, true, "A part");
            });
            if st.part {
                ui.horizontal(|ui| {
                    ui.label("From");
                    ui.add(
                        egui::DragValue::new(&mut st.from_s)
                            .range(0.0..=length)
                            .speed(0.02)
                            .max_decimals(3)
                            .suffix(" s"),
                    );
                    ui.label("to");
                    ui.add(
                        egui::DragValue::new(&mut st.to_s).range(0.0..=length).speed(0.02).max_decimals(3).suffix(" s"),
                    );
                });
                st.to_s = st.to_s.max(st.from_s).min(length);
            }
            ui.horizontal(|ui| {
                let find = ui.add_enabled(st.scan.is_none(), egui::Button::new("Find shots"));
                if find.on_hover_text("ffmpeg finds the cuts and makes a still of each shot").clicked() {
                    acts.find_shots = true;
                }
                if let Some((_, since)) = st.scan {
                    ui.add(egui::Spinner::new().size(12.0));
                    let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                    ui.label(RichText::new(format!("finding... {secs}")).small().color(Palette::TEXT_DIM));
                }
            });
            let starts: Vec<f32> = st.shots.iter().map(|(s, _)| *s).collect();
            let mut pick = None;
            for (i, (start, still)) in st.shots.iter().enumerate() {
                let end = starts.get(i + 1).copied().unwrap_or(length);
                ui.horizontal(|ui| {
                    if still.is_file() {
                        ui.add(egui::Image::new(util::file_uri(still)).max_height(44.0).max_width(120.0));
                    }
                    ui.vertical(|ui| {
                        let text = format!("Shot {} · {start:.2} - {end:.2} s", i + 1);
                        ui.label(RichText::new(text).small());
                        let chosen = st.part && (st.from_s - start).abs() < 0.01 && (st.to_s - end).abs() < 0.01;
                        let label = if chosen { "In use" } else { "Use" };
                        if ui.add_enabled(!chosen, egui::Button::new(label).small()).clicked() {
                            pick = Some((*start, end));
                        }
                    });
                });
            }
            if let Some((s, e)) = pick {
                st.part = true;
                st.from_s = s;
                st.to_s = e;
            }
        });
    });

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
        let text = if left.is_empty() {
            format!("All {} frames of the range are explained.", kept.len())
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

    widgets::panel(ui, "frames-export", "Copy and save", false, |ui| {
        let done = st.notes.as_ref().map_or(0, |n| n.done_of(&kept));
        ui.label(RichText::new(format!("{done} explained frames in the range.")).small().color(Palette::TEXT_DIM));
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
                    let tail: String = {
                        let chars: Vec<char> = ask.live.chars().collect();
                        chars[chars.len().saturating_sub(240)..].iter().collect()
                    };
                    ui.label(RichText::new(tail.replace('\n', " ")).small().color(Palette::TEXT_FAINT));
                }
            }
            if ui.button(format!("{} Stop", icons::STOP)).on_hover_text("The explained frames are kept").clicked() {
                acts.stop = true;
            }
        }
        None => {
            let label = if done == 0 {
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
// Middle: player and frame cards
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
    let views_h = (ui.available_height() * 0.46).clamp(200.0, 560.0);
    player(ui, st, &f, views_h, acts);
    ui.add_space(6.0);
    widgets::thin_separator(ui);
    ui.add_space(6.0);
    cards(ui, st, &f, acts);
}

/// The original beside the video at the chosen rate, the controls and the shown frame's note.
fn player(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, views_h: f32, acts: &mut Acts) {
    let rate = st.rate();
    let original = f.index_at(st.pos_s);
    let held = frames::held_frame(f.count, f.fps, rate, st.pos_s);
    let columns = if rate.is_some() { 2.0 } else { 1.0 };
    let avail = ui.available_width();
    let col_w = ((avail - 12.0 * (columns - 1.0)) / columns).max(1.0);
    ui.horizontal_top(|ui| {
        let title = format!("Original · {:.0} fps · frame {}", f.fps, original + 1);
        frame_view(ui, &f.frame(original), &title, col_w, views_h, &mut st.shown);
        if let Some(r) = rate {
            ui.add_space(12.0);
            let title = format!("At {r} fps · frame {}", held + 1);
            frame_view(ui, &f.frame(held), &title, col_w, views_h, &mut st.shown);
        }
    });
    ui.add_space(4.0);
    let mut pos = st.pos_s;
    ui.spacing_mut().slider_width = ui.available_width();
    if ui.add(egui::Slider::new(&mut pos, 0.0..=f.length_s).show_value(false)).changed() {
        acts.seek = Some(pos);
    }
    ui.horizontal(|ui| {
        if widgets::icon_button(ui, icons::SKIP_BACK, "First frame").clicked() {
            acts.seek = Some(0.0);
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
                ScrollArea::vertical().id_salt("frames-shown-note").max_height(84.0).show(ui, |ui| {
                    if !note.details.trim().is_empty() {
                        ui.label(RichText::new(note.details.trim()).small());
                    }
                    if !note.changed.trim().is_empty() {
                        ui.label(
                            RichText::new(format!("Changed: {}", note.changed.trim())).small().color(Palette::INFO),
                        );
                    }
                });
            });
    }
}

/// Every kept frame of the range as a thumbnail in a row (only the visible ones are drawn): the
/// one the player shows framed in blue, a dot (green: explained, orange: being explained) and its
/// number under each. A click shows that frame in the player and its card. The row follows the
/// player.
fn filmstrip(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, held: usize, acts: &mut Acts) {
    let kept = st.kept(&st.kept_all());
    if kept.is_empty() {
        return;
    }
    let aspect = st.info.map_or(0.67, |i| i.width as f32 / i.height.max(1) as f32);
    let img = egui::vec2((STRIP_IMG_H * aspect).clamp(24.0, 140.0), STRIP_IMG_H);
    let item_w = img.x + 4.0;
    let strip_h = img.y + 16.0;
    let mut area = ScrollArea::horizontal().id_salt("frames-strip").auto_shrink([false, true]);
    if st.strip_held != Some(held) {
        st.strip_held = Some(held);
        if let Some(p) = kept.iter().position(|&i| i == held) {
            let x = p as f32 * item_w + img.x / 2.0 - ui.available_width() / 2.0;
            area = area.horizontal_scroll_offset(x.max(0.0));
        }
    }
    let asking = st.asking().to_vec();
    let thumbs = st.thumbs.clone();
    area.show_viewport(ui, |ui, viewport| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(item_w * kept.len() as f32, strip_h), Sense::hover());
        let first = (viewport.min.x / item_w).floor().max(0.0) as usize;
        let last = ((viewport.max.x / item_w).ceil().max(0.0) as usize).min(kept.len());
        for (p, &i) in kept.iter().enumerate().take(last).skip(first) {
            let at = egui::pos2(rect.left() + p as f32 * item_w, rect.top());
            let r = egui::Rect::from_min_size(at, img);
            let path = match &thumbs {
                Some(t) => t.frame(i),
                None => f.frame(i),
            };
            let uri = util::file_uri(&path);
            if thumbs.is_none() {
                remember(&mut st.shown, &uri);
            }
            let image = egui::Image::new(uri).fit_to_exact_size(img).corner_radius(CornerRadius::same(3));
            let resp = ui.put(r, image.sense(Sense::click()));
            let explained = st.notes.as_ref().is_some_and(|n| n.notes.contains_key(&i));
            let painter = ui.painter();
            if i == held {
                let stroke = egui::Stroke::new(2.0_f32, Palette::BLUE);
                painter.rect_stroke(r.expand(1.0), CornerRadius::same(4), stroke, egui::StrokeKind::Outside);
            }
            let color = match () {
                _ if asking.contains(&i) => Palette::WARN,
                _ if explained => Palette::OK,
                _ => Palette::TEXT_FAINT,
            };
            let y = r.bottom() + 8.0;
            painter.circle_filled(egui::pos2(r.left() + 5.0, y), 2.5, color);
            let number = egui::FontId::proportional(9.5);
            let text_color = if i == held { Palette::TEXT } else { Palette::TEXT_DIM };
            painter.text(egui::pos2(r.center().x + 3.0, y), egui::Align2::CENTER_CENTER, i + 1, number, text_color);
            let state = match () {
                _ if asking.contains(&i) => "Bonsai is explaining it",
                _ if explained => "explained",
                _ => "not explained yet",
            };
            let tip = format!("Frame {} · {:.2} s · {state}", i + 1, frames::frame_time(i, f.fps));
            if resp.on_hover_text(tip).clicked() {
                acts.seek = Some(frames::frame_time(i, f.fps) + 1e-3);
                acts.page = Some(p / PER_PAGE);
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

/// The kept frames of the range as cards, a page at a time.
fn cards(ui: &mut Ui, st: &mut FramesState, f: &PlayFrames, acts: &mut Acts) {
    let all = st.kept_all();
    let kept = st.kept(&all);
    let pages = kept.len().div_ceil(PER_PAGE).max(1);
    st.page = st.page.min(pages - 1);
    let held = frames::held_frame(f.count, f.fps, st.rate(), st.pos_s);
    ui.horizontal(|ui| {
        let (a, b) = (st.page * PER_PAGE, ((st.page + 1) * PER_PAGE).min(kept.len()));
        let text = match st.rate() {
            Some(r) => format!("Frames {} to {} of {} (at {r} fps)", a + 1, b, kept.len()),
            None => format!("Frames {} to {} of {}", a + 1, b, kept.len()),
        };
        ui.label(RichText::new(text).strong());
        if ui.add_enabled(st.page > 0, egui::Button::new(icons::LEFT).small()).on_hover_text("Page before").clicked() {
            st.page -= 1;
        }
        ui.label(RichText::new(format!("{} / {pages}", st.page + 1)).small().color(Palette::TEXT_DIM));
        if ui
            .add_enabled(st.page + 1 < pages, egui::Button::new(icons::RIGHT).small())
            .on_hover_text("Page after")
            .clicked()
        {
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
    ScrollArea::vertical().id_salt(("frames-cards", st.page)).auto_shrink([false, false]).show(ui, |ui| {
        for i in page {
            let pos = all.iter().position(|&k| k == i).unwrap_or(0);
            let full = frames::gets_details(pos, st.details_every);
            let is_held = i == held;
            let frame = widgets::card_frame().inner_margin(Margin::same(8));
            let frame = if is_held { frame.stroke(egui::Stroke::new(1.5_f32, Palette::BLUE)) } else { frame };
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
                                ui.label(
                                    RichText::new(format!("Frame {} · {:.2} s", i + 1, frames::frame_time(i, fps)))
                                        .strong(),
                                );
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
                            if full || !note.details.is_empty() {
                                ui.label(RichText::new("Details").small().color(Palette::TEXT_DIM));
                                let edit =
                                    TextEdit::multiline(&mut note.details).desired_rows(3).desired_width(f32::INFINITY);
                                changed |= ui.add(edit).changed();
                            }
                            ui.label(RichText::new("Changed").small().color(Palette::TEXT_DIM));
                            let edit =
                                TextEdit::multiline(&mut note.changed).desired_rows(1).desired_width(f32::INFINITY);
                            changed |= ui.add(edit).changed();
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
    if acts.find_shots {
        if let Some(src) = app.frames.src.clone() {
            let id = app.new_job_id();
            app.send(Command::ScanVideo { id, video: src, starts: None, threshold: video::DEFAULT_THRESHOLD });
            app.frames.scan = Some((id, now));
            app.frames.shots.clear();
        }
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
    if let Some(page) = acts.page {
        st.page = page;
    }
    if let Some(pos) = acts.seek {
        st.pos_s = pos.clamp(0.0, st.length());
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
        ctx.copy_text(notes.text(&kept));
        app.toast(ToastKind::Ok, "Copied the frame explanations");
        return;
    }
    let (text, ext) = if txt {
        (notes.text(&kept), "txt")
    } else if json {
        (notes.json(&kept), "json")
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

/// Start a run of the range (or one frame again); Bonsai is started when it is stopped and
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

/// Send the next request of the run when none is on its way (or finish it).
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
    let batch: Vec<usize> = match run.single {
        Some(i) => vec![i],
        None => notes.next_batch(&kept, st.batch),
    };
    if batch.is_empty() {
        let n = kept.len();
        st.run = None;
        app.toast(ToastKind::Ok, format!("All {n} frames are explained"));
        return;
    }
    let full: Vec<bool> = batch
        .iter()
        .map(|i| frames::gets_details(all.iter().position(|k| k == i).unwrap_or(0), st.details_every))
        .collect();
    let motion = frames::batch_motion(f, &all, &batch);
    let previous = all.iter().position(|&k| k == batch[0]).and_then(|p| p.checked_sub(1)).map(|p| all[p]);
    let context = previous.and_then(|p| notes.details_before(p));
    let b = Batch { frames: &batch, full: &full, motion: &motion, previous, context, fps: f.fps, rate };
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
        run.ask = Some(Ask { id, frames: batch, since: now, live: String::new() });
    }
}

/// Bonsai's answers, and Find shots.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let now = app.time;
    let st = &mut app.frames;
    if let Some((job, _)) = st.scan {
        match ev {
            Event::VideoScanned { id, scan } if *id == job => {
                st.scan = None;
                st.shots = scan.starts.iter().copied().zip(scan.strips.iter().cloned()).collect();
            }
            Event::VideoScanFailed { id, error } if *id == job => {
                st.scan = None;
                st.error = Some(error.clone());
            }
            _ => {}
        }
    }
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
                for (i, note) in got {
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

/// Make a copy at the chosen rate (same size, with sound) on its own thread; it opens in the
/// system player when done.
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
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let part = if st.part { format!(" {:.2}-{:.2}s", st.from_s, st.to_s) } else { String::new() };
    let dst = bh3::config::config_dir().join("frames_preview").join(format!("{stem}{part} ({rate}fps).mp4"));
    if let Some(dir) = dst.parent() {
        if let Err(e) = std::fs::create_dir_all(dir) {
            st.copy_error = Some(format!("Could not create {}: {e}", dir.display()));
            return;
        }
    }
    let (start_s, end_s) = if st.part { (st.from_s, Some(st.to_s)) } else { (0.0, None) };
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
