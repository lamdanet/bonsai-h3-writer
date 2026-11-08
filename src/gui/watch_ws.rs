//! Watch workspace: Bonsai watches a video shot by shot and writes its motion ([`bh3::watch`]) -
//! what the people do from its video input, the camera from still frames, the two merged - with
//! no frame notes.
//!
//! - Left: the video (Choose, drop, or the Frames page's), its shots from the Frames page's cuts
//!   (Find cuts; tick the shots to watch), the piece length and frames per piece, Bonsai's ffmpeg
//!   for video input (Download ffmpeg, Restart Bonsai), Start / Stop with progress, Combine.
//! - Middle, Text: the complete text of the whole video (editable, Copy / Save .txt) and a card
//!   per piece with its merged text and the two answers it was made from; Redo a step.
//! - Middle, Compare: the complete text beside the Motion text page's text of the same video.
//! - Every answer is saved per video as it comes (Stop or a crash loses at most the request on its
//!   way); a merged or combined text is out of date when what it was made from changes.
//! - Left, under the watching, and the Prompt tab: the watched shots as an H3 prompt, with the
//!   person or place changed when asked ([`prompt`]).

mod prompt;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::frames::{self, Cuts};
use bh3::gen::{ChatMessage, ImageAttachment};
use bh3::motion_text;
use bh3::runtime::{self, RuntimeTask};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames};
use bh3::watch::{self, Piece, Saved, Step};
use eframe::egui::{self, Align, CornerRadius, Layout, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::models_ws::{self, TaskState, Then};
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

/// With "Pause when hot": wait from this temperature until the GPU is down to [`COOL_C`].
const HOT_C: u32 = 87;
const COOL_C: u32 = 75;
/// Height of a shot's picture in the shot list (points).
const SHOT_IMG_H: f32 = 44.0;

type Slot<T> = Arc<Mutex<Option<T>>>;
/// Find cuts on its thread: ffmpeg's cut times.
type Found = Slot<Result<Vec<f32>, String>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Text,
    Prompt,
    Compare,
}

pub struct WatchState {
    src: Option<PathBuf>,
    frames: Option<PlayFrames>,
    decoding: Option<Slot<Result<PlayFrames, String>>>,
    error: Option<String>,
    cuts: Cuts,
    /// Find cuts: ffmpeg on its thread, and when it started.
    finding: Option<(Found, f64)>,
    cuts_error: Option<String>,
    sensitivity: f32,
    piece_s: f32,
    frames_n: usize,
    /// The clip plays this many times slower (Bonsai sees more of its frames).
    slow: u32,
    pause_hot: bool,
    pieces: Vec<Piece>,
    /// The saved answers' key (the video's).
    key: String,
    saved: Saved,
    run: Option<Run>,
    run_error: Option<String>,
    /// Bonsai could not read a clip: it needs ffmpeg + ffprobe (or a restart to find them).
    video_error: bool,
    combine: Option<Combine>,
    combine_error: Option<String>,
    /// The complete text being edited (the saved one, `Saved::combined(0)`).
    complete: String,
    /// A text was typed in: saved a moment later.
    dirty_since: Option<f64>,
    tab: Tab,
    /// The Motion text page's text of the same video (where it came from, the text), once looked for.
    compare: Option<(String, String)>,
    compare_looked: bool,
    env_checked: bool,
    /// `BH3_WATCH_START=1`: start once the frames and Bonsai's status are in.
    env_start: bool,
    /// The prompt's describe and write jobs.
    prompt_jobs: prompt::PromptJobs,
}

impl Default for WatchState {
    fn default() -> Self {
        Self {
            src: None,
            frames: None,
            decoding: None,
            error: None,
            cuts: Cuts::default(),
            finding: None,
            cuts_error: None,
            sensitivity: video::DEFAULT_THRESHOLD,
            piece_s: watch::PIECE_S,
            frames_n: watch::FRAMES,
            slow: watch::SLOW,
            pause_hot: false,
            pieces: Vec::new(),
            key: String::new(),
            saved: Saved::default(),
            run: None,
            run_error: None,
            video_error: false,
            combine: None,
            combine_error: None,
            complete: String::new(),
            dirty_since: None,
            tab: Tab::Text,
            compare: None,
            compare_looked: false,
            env_checked: false,
            env_start: false,
            prompt_jobs: Default::default(),
        }
    }
}

/// Bonsai starts when it is off and does not start by itself (the user's click).
fn wake_bonsai(app: &AppState) {
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
}

/// Asking the pieces' steps one request at a time.
struct Run {
    /// Only this piece (Redo), and the steps asked for it before what is missing.
    only: Option<usize>,
    forced: Vec<Step>,
    ask: Option<Ask>,
    /// The clip of a piece being made for its people step.
    clip: Option<(usize, Slot<Result<PathBuf, String>>)>,
    started: f64,
    done: usize,
    total: usize,
    cooling: bool,
}

struct Ask {
    id: JobId,
    piece: usize,
    step: Step,
    since: f64,
    live: String,
    /// Frames sent (camera), how many times slower the clip played (people) and the key of the
    /// answers merged (merge).
    frames_sent: usize,
    slow: u32,
    from: String,
}

/// Combining, one request at a time: shots of several pieces joined first, then the shots
/// combined into the whole video (in groups when they do not fit one request).
struct Combine {
    ask: Option<CombineAsk>,
    started: f64,
    /// The key of the shots' texts the whole text is made from, the pieces of this round and the
    /// groups' texts written so far.
    from: String,
    round: Vec<motion_text::Piece>,
    next: Vec<motion_text::Piece>,
}

struct CombineAsk {
    id: JobId,
    kind: Kind,
    live: String,
}

#[derive(Clone)]
enum Kind {
    /// A shot's pieces joined (made from `from`).
    Shot {
        shot: usize,
        from: String,
    },
    Group(std::ops::Range<usize>),
    Final,
}

impl Kind {
    fn label(&self, round: &[motion_text::Piece]) -> String {
        match self {
            Kind::Shot { shot, .. } => format!("joining the pieces of shot {shot}"),
            Kind::Group(r) => format!("combining shots {} to {}", round[r.start].shots.0, round[r.end - 1].shots.1),
            Kind::Final => "writing the complete text".to_string(),
        }
    }
}

/// Where combining stands.
enum Next {
    /// A piece is not merged yet.
    NotWritten,
    /// This shot's pieces are to be joined.
    JoinShot { shot: usize, from: String, messages: Vec<ChatMessage> },
    /// Every shot has its text.
    Pieces(Vec<motion_text::Piece>),
}

/// The complete text against the pieces.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    NotWritten,
    NotCombined,
    Stale,
    Current,
}

impl WatchState {
    fn name(&self) -> String {
        self.src
            .as_ref()
            .and_then(|p| p.file_name())
            .map_or_else(|| "the video".into(), |n| n.to_string_lossy().into_owned())
    }

    fn fps(&self) -> f32 {
        self.frames.as_ref().map_or(30.0, |f| f.fps)
    }

    /// Another video may be opened: nothing runs for this one.
    fn may_open(&self) -> bool {
        self.run.is_none() && self.combine.is_none() && !self.prompt_jobs.busy()
    }

    /// Open `path`: its frames are decoded once (shared with the Frames page). This video's
    /// unsaved edits are saved first.
    fn open(&mut self, path: PathBuf, ffmpeg: Option<&Path>, ctx: &egui::Context) {
        if self.dirty_since.is_some() {
            let _ = self.save();
        }
        *self = Self {
            sensitivity: self.sensitivity,
            piece_s: self.piece_s,
            frames_n: self.frames_n,
            slow: self.slow,
            pause_hot: self.pause_hot,
            env_checked: true,
            env_start: self.env_start,
            ..Self::default()
        };
        let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
            self.error = Some(video::NO_FFMPEG.to_string());
            self.src = Some(path);
            return;
        };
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
        match std::thread::Builder::new().name("bh3-watch-decode".into()).spawn(work) {
            Ok(_) => self.decoding = Some(slot),
            Err(e) => self.error = Some(format!("Could not start ffmpeg: {e}")),
        }
        self.src = Some(path);
    }

    fn poll_decode(&mut self) {
        let Some(slot) = &self.decoding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.decoding = None;
        match result {
            Ok(f) => {
                let Some(src) = self.src.clone() else { return };
                self.cuts = Cuts::load(&src, f.count);
                self.key = watch::key_of(&src);
                self.saved = Saved::load(&self.key);
                self.saved.video = src;
                self.frames = Some(f);
                self.repiece();
                prompt::relint(self);
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The pieces of the ticked shots at the current length, and the complete text saved.
    fn repiece(&mut self) {
        let fps = self.fps();
        let cuts = &self.cuts;
        self.pieces = watch::pieces(&cuts.shots(), |first| cuts.used(first), fps, self.piece_s);
        self.complete = self.saved.combined(0).map(|c| c.text.clone()).unwrap_or_default();
        // Every shot written (also before shots were kept): kept with its times for the Prompt page.
        if let Next::Pieces(pieces) = self.next() {
            let watched: Vec<watch::SavedShot> = pieces.iter().map(watch::SavedShot::from_piece).collect();
            if self.saved.shots != watched {
                self.saved.shots = watched;
                let _ = self.save();
            }
        }
    }

    fn poll_find(&mut self) {
        let Some((slot, _)) = &self.finding else { return };
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        self.finding = None;
        match result {
            Ok(times) => {
                let fps = self.fps();
                self.cuts.set_found(&times, fps);
                self.save_cuts();
                self.repiece();
            }
            Err(e) => self.cuts_error = Some(e),
        }
    }

    fn save_cuts(&mut self) {
        if let Some(src) = &self.src {
            if let Err(e) = self.cuts.save(src) {
                self.cuts_error = Some(format!("{e:#}"));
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

    /// The shot numbers of the pieces, in order.
    fn shots(&self) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for p in &self.pieces {
            if out.last() != Some(&p.shot) {
                out.push(p.shot);
            }
        }
        out
    }

    /// Steps still to ask for `k` (the pieces' answers as saved).
    fn steps_left(&self, k: usize) -> usize {
        let Some(p) = self.pieces.get(k) else { return 0 };
        match self.saved.get(p) {
            None => 3,
            Some(s) => {
                usize::from(s.body.trim().is_empty())
                    + usize::from(s.camera.trim().is_empty())
                    + usize::from(!s.merged())
            }
        }
    }

    /// Each shot's text for combining, or what is missing.
    fn next(&self) -> Next {
        let name = self.name();
        let mut out = Vec::new();
        for shot in self.shots() {
            let of: Vec<&Piece> = self.pieces.iter().filter(|p| p.shot == shot).collect();
            let (a, b) = (of.first().map_or(0.0, |p| p.start_s), of.last().map_or(0.0, |p| p.end_s));
            match watch::shot_text(&self.saved, &self.pieces, shot) {
                Some((text, _)) => out.push(watch::shot_piece(shot, a, b, text)),
                None => {
                    let Some(texts) = of.iter().map(|p| self.saved.text_of(p)).collect::<Option<Vec<&str>>>() else {
                        return Next::NotWritten;
                    };
                    let from = motion_text::from_key(&texts);
                    let pairs: Vec<(&Piece, &str)> = of.iter().copied().zip(texts).collect();
                    return Next::JoinShot { shot, from, messages: watch::shot_messages(&name, &pairs) };
                }
            }
        }
        if out.is_empty() {
            return Next::NotWritten;
        }
        Next::Pieces(out)
    }

    fn status(&self) -> Status {
        let combined = self.saved.combined(0);
        match self.next() {
            Next::NotWritten => Status::NotWritten,
            _ if combined.is_none() => Status::NotCombined,
            Next::JoinShot { .. } => Status::Stale,
            Next::Pieces(p) => {
                let from = motion_text::from_key(&p.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
                if combined.is_some_and(|c| c.edited || c.from == from) {
                    Status::Current
                } else {
                    Status::Stale
                }
            }
        }
    }

    /// The complete text, else the pieces one after another.
    fn best_text(&self) -> String {
        match self.complete.trim() {
            "" => watch::assemble(&self.name(), &self.saved, &self.pieces),
            t => t.to_string(),
        }
    }
}

#[derive(Default)]
struct Acts {
    choose: bool,
    use_frames_video: Option<PathBuf>,
    find_cuts: bool,
    use_shot: Option<(usize, bool)>,
    repiece: bool,
    start: bool,
    stop: bool,
    /// Redo piece `k`: these steps first.
    redo: Option<(usize, Vec<Step>)>,
    combine: bool,
    stop_combine: bool,
    edited: bool,
    edited_complete: bool,
    copy_complete: bool,
    save_complete: bool,
    copy_pieces: bool,
    save_pieces: bool,
    download_ffmpeg: bool,
    restart: bool,
    find_compare: bool,
    open_compare: bool,
    prompt: prompt::PromptActs,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    // `BH3_WATCH_VIDEO=<file>` (screenshots and tests): open that video once; `BH3_WATCH_START=1`
    // starts once its frames and Bonsai's status are in; `BH3_WATCH_TAB=compare` shows Compare.
    if !app.watch.env_checked {
        app.watch.env_checked = true;
        if let Some(path) = std::env::var_os("BH3_WATCH_VIDEO").map(PathBuf::from) {
            app.watch.env_start = std::env::var("BH3_WATCH_START").is_ok_and(|v| v.trim() == "1");
            app.watch.open(path, ffmpeg.as_deref(), ctx);
        }
        if std::env::var("BH3_WATCH_TAB").is_ok_and(|v| v.trim().eq_ignore_ascii_case("compare")) {
            app.watch.tab = Tab::Compare;
        }
    }
    let (dropped, pictures) =
        ctx.input(|i| (video_panel::dropped_video(&i.raw.dropped_files), util::dropped_images(&i.raw.dropped_files)));
    if let Some(path) = dropped {
        if app.watch.may_open() {
            app.watch.open(path, ffmpeg.as_deref(), ctx);
        }
    }
    if let Some(path) = pictures.into_iter().next().filter(|_| app.watch.frames.is_some()) {
        prompt::dropped_picture(app, path);
    }
    app.watch.poll_decode();
    app.watch.poll_find();
    if app.watch.env_start && app.watch.frames.is_some() && app.status.install_ok {
        app.watch.env_start = false;
        start_run(app, None, Vec::new());
    }
    drive(app, ffmpeg.as_deref());
    drive_combine(app);
    let now = app.time;
    let busy = app.watch.decoding.is_some() || app.watch.finding.is_some();
    if busy || app.watch.run.is_some() || app.watch.combine.is_some() || app.watch.prompt_jobs.busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    if app.watch.tab == Tab::Compare && !app.watch.compare_looked && app.watch.src.is_some() {
        find_compare(&mut app.watch);
    }

    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    let frames_video = app.frames.video().map(Path::to_path_buf).filter(|v| Some(v) != app.watch.src.as_ref());
    let tools = runtime::video_tools_dir(&app.config);
    let ffmpeg_task = app.models.tasks.iter().rev().find(|t| t.task == RuntimeTask::DownloadFfmpeg).cloned();
    let bonsai_up = matches!(app.status.state, ServerState::Ready);
    let mut acts = Acts::default();
    egui::SidePanel::left("watch-left")
        .resizable(true)
        .default_width(340.0)
        .width_range(300.0..=460.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("watch-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let env = Env { frames_video, tools, ffmpeg_task, bonsai_up, temp, now };
                left_panel(ui, &mut app.watch, &env, &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.watch, now, &mut acts));
    apply(app, ctx, ffmpeg.as_deref(), acts);
    if app.watch.dirty_since.is_some_and(|t| now - t > 1.5) {
        if let Err(e) = app.watch.save() {
            app.toast(ToastKind::Error, e);
        }
    }
}

/// What the left panel shows besides the page's state.
struct Env {
    frames_video: Option<PathBuf>,
    tools: Option<PathBuf>,
    ffmpeg_task: Option<models_ws::TaskView>,
    bonsai_up: bool,
    temp: Option<u32>,
    now: f64,
}

fn left_panel(ui: &mut Ui, st: &mut WatchState, env: &Env, acts: &mut Acts) {
    let busy = st.run.is_some() || st.combine.is_some();
    let fixed = !st.may_open();
    widgets::panel(ui, "watch-video", "Video", true, |ui| {
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!fixed, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
            if choose.on_hover_text("Or drop a video on the window").clicked() {
                acts.choose = true;
            }
            if let Some(v) = &env.frames_video {
                let name = v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let b = ui.add_enabled(!fixed, egui::Button::new(format!("{} The Frames page's", icons::FRAMES)));
                if b.on_hover_text(format!("Open {name}, the video on the Frames page")).clicked() {
                    acts.use_frames_video = Some(v.clone());
                }
            }
        });
        if let Some(src) = &st.src {
            ui.add(egui::Label::new(RichText::new(st.name()).strong()).truncate())
                .on_hover_text(src.display().to_string());
        }
        if st.decoding.is_some() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new("Decoding the frames (once per video)...").small().color(Palette::TEXT_DIM));
            });
        }
        if let Some(f) = &st.frames {
            let text = format!("{} frames · {:.2} fps · {:.2} s", f.count, f.fps, f.length_s);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
    });
    if st.frames.is_none() {
        return;
    }

    shots_panel(ui, st, busy, env.now, acts);
    run_controls(ui, st, env, acts);
    ui.add_space(8.0);
    prompt::left(ui, st, env.now, &mut acts.prompt);
    ui.add_space(8.0);
    settings_panel(ui, st, busy, acts);
    video_input_panel(ui, st, env, acts);
}

/// How Bonsai watches (folded at first).
fn settings_panel(ui: &mut Ui, st: &mut WatchState, busy: bool, acts: &mut Acts) {
    widgets::panel(ui, "watch-settings", "How Bonsai watches", false, |ui| {
        ui.add_enabled_ui(!busy, |ui| {
            widgets::prop_row(ui, "Piece length (s)", |ui| {
                let range = watch::PIECE_S_RANGE;
                let drag = egui::DragValue::new(&mut st.piece_s).range(range).speed(0.1).fixed_decimals(1);
                if ui.add(drag).changed() {
                    acts.repiece = true;
                }
            });
            widgets::prop_row(ui, "Frames per piece", |ui| {
                let options: Vec<(usize, String)> = watch::FRAME_CHOICES.iter().map(|&n| (n, n.to_string())).collect();
                let refs: Vec<(usize, &str)> = options.iter().map(|(n, s)| (*n, s.as_str())).collect();
                widgets::enum_buttons(ui, &mut st.frames_n, &refs);
            });
            widgets::prop_row(ui, "Clip speed", |ui| {
                let options: Vec<(u32, String)> =
                    watch::SLOW_CHOICES.iter().map(|&n| (n, watch::slow_label(n))).collect();
                let refs: Vec<(u32, &str)> = options.iter().map(|(n, s)| (*n, s.as_str())).collect();
                widgets::enum_buttons(ui, &mut st.slow, &refs);
            });
            ui.checkbox(&mut st.pause_hot, format!("Pause when hot ({HOT_C} °C, go on at {COOL_C} °C)"));
        });
        let text = "Each piece: its clip as video (what the people do), its frames with their times (the camera), \
                    then both merged. A shot longer than the piece length is split. Bonsai takes only a few frames \
                    a second from a clip: at a slower clip speed it sees more of them, and the times of its answer \
                    are put back to normal speed (Redo a piece's people step to use a new speed).";
        ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        let left: usize = (0..st.pieces.len()).map(|k| st.steps_left(k)).sum();
        let text = format!(
            "{} piece{}, {left} request{} to go: about {} (thinking off).",
            st.pieces.len(),
            if st.pieces.len() == 1 { "" } else { "s" },
            if left == 1 { "" } else { "s" },
            widgets::fmt_secs((left as f64 * 40.0) as u64)
        );
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });
}

/// Watch / Stop with progress, Combine, the GPU's temperature.
fn run_controls(ui: &mut Ui, st: &mut WatchState, env: &Env, acts: &mut Acts) {
    match &st.run {
        Some(run) => {
            let fraction = if run.total > 0 { run.done as f32 / run.total as f32 } else { 0.0 };
            let used = widgets::fmt_secs((env.now - run.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("{} of {} requests · {used}", run.done, run.total)));
            let doing = match (&run.ask, &run.clip) {
                _ if run.cooling => Some(format!("{} Waiting for the GPU to cool to {COOL_C} °C...", icons::PAUSE)),
                (Some(a), _) => st.pieces.get(a.piece).map(|p| {
                    let secs = widgets::fmt_secs((env.now - a.since).max(0.0) as u64);
                    format!("Bonsai: {}: {} · {secs}", p.label(), a.step.label())
                }),
                (None, Some((k, _))) => st.pieces.get(*k).map(|p| format!("Making the clip of {}...", p.label())),
                _ => None,
            };
            if let Some(text) = doing {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0));
                    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                });
            }
            if ui.button(format!("{} Stop", icons::STOP)).on_hover_text("The answers so far are kept").clicked() {
                acts.stop = true;
            }
        }
        None => {
            let left: usize = (0..st.pieces.len()).map(|k| st.steps_left(k)).sum();
            let label = match left {
                0 => format!("{} All pieces written", icons::CHECK),
                _ if st.saved.pieces.is_empty() => format!("{} Watch the video", icons::PLAY),
                _ => format!("{} Watch the rest", icons::PLAY),
            };
            let ready = left > 0 && st.combine.is_none() && st.finding.is_none();
            if widgets::primary_button(ui, &label, ready).clicked() {
                acts.start = true;
            }
        }
    }
    ui.add_space(4.0);
    match &st.combine {
        Some(c) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let what = c.ask.as_ref().map_or_else(|| "starting".to_string(), |a| a.kind.label(&c.round));
                let secs = widgets::fmt_secs((env.now - c.started).max(0.0) as u64);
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
                Status::NotWritten => "Watch every piece first",
                Status::Current => "The complete text is up to date; combine it again anyway",
                _ => "Bonsai joins the pieces of each shot, then the shots, into one smooth text of the whole video",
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
    if let Some(t) = env.temp {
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
}

/// The shots (the Frames page's cuts): Find cuts, and which are watched.
fn shots_panel(ui: &mut Ui, st: &mut WatchState, busy: bool, now: f64, acts: &mut Acts) {
    let Some(f) = st.frames.clone() else { return };
    widgets::panel(ui, "watch-shots", "Shots", true, |ui| {
        let text = "From the Frames page's cuts (shared with it). Tick the shots to watch.";
        ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        ui.horizontal(|ui| match &st.finding {
            Some((_, since)) => {
                ui.add(egui::Spinner::new().size(12.0));
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("Finding cuts... {secs}")).small().color(Palette::TEXT_DIM));
            }
            None => {
                let find = ui.add_enabled(!busy, egui::Button::new(format!("{} Find cuts", icons::SEARCH)));
                if find.on_hover_text("ffmpeg finds the cuts (replaces the cuts there are)").clicked() {
                    acts.find_cuts = true;
                }
                ui.add_enabled(
                    !busy,
                    egui::Slider::new(&mut st.sensitivity, 0.05..=0.8).fixed_decimals(2).text("score"),
                )
                .on_hover_text("ffmpeg's scene score a cut must pass: lower finds more (soft) cuts");
            }
        });
        if let Some(e) = &st.cuts_error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
        let shots = st.cuts.shots();
        for (k, &(a, b)) in shots.iter().enumerate() {
            let mut used = st.cuts.used(a);
            let pieces = st.pieces.iter().filter(|p| p.shot == k + 1).count();
            ui.horizontal(|ui| {
                let mid = f.frame((a + b) / 2);
                ui.add(
                    egui::Image::new(util::file_uri(&mid)).max_height(SHOT_IMG_H).corner_radius(CornerRadius::same(3)),
                );
                ui.vertical(|ui| {
                    let label = format!("Shot {}", k + 1);
                    if ui.add_enabled(!busy, egui::Checkbox::new(&mut used, label)).changed() {
                        acts.use_shot = Some((a, used));
                    }
                    let (sa, sb) = (frames::frame_time(a, f.fps), frames::frame_time(b + 1, f.fps));
                    let mut text = format!("{sa:.2} - {sb:.2} s · frames {} to {}", a + 1, b + 1);
                    if pieces > 1 {
                        text.push_str(&format!(" · {pieces} pieces"));
                    }
                    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                });
            });
        }
    });
}

/// ffmpeg + ffprobe for Bonsai's video input: there, downloading, or a restart needed.
fn video_input_panel(ui: &mut Ui, st: &WatchState, env: &Env, acts: &mut Acts) {
    let running = env.ffmpeg_task.as_ref().is_some_and(|t| t.running());
    let show = env.tools.is_none() || st.video_error || running;
    if !show {
        return;
    }
    widgets::panel(ui, "watch-video-input", "Bonsai's video input", true, |ui| {
        if let Some(t) = env.ffmpeg_task.as_ref().filter(|t| t.running()) {
            let (done, total) = t.progress.as_ref().map_or((0, 0), |p| (p.done, p.total));
            let fraction = if total > 0 { done as f32 / total as f32 } else { 0.0 };
            let what = t.progress.as_ref().map_or("Starting".to_string(), |p| p.phase.clone());
            ui.add(egui::ProgressBar::new(fraction).text(format!("{what} ffmpeg...")));
            return;
        }
        if let Some(TaskState::Failed(e)) = env.ffmpeg_task.as_ref().map(|t| &t.state) {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
        match &env.tools {
            None => {
                let text = "Bonsai reads a clip with ffmpeg and ffprobe, which it finds on its PATH. Download them \
                            (110 MB, gyan.dev's build, checksum checked); the app gives them to Bonsai when it starts.";
                ui.label(RichText::new(text).small().color(Palette::WARN));
                if ui.button(format!("{} Download ffmpeg", icons::DOWNLOAD)).clicked() {
                    acts.download_ffmpeg = true;
                }
            }
            Some(dir) => {
                let text = format!(
                    "Bonsai could not read the clip. ffmpeg is in {}: Bonsai started before it was there, or was \
                     started outside the app. Restart it.",
                    dir.display()
                );
                ui.label(RichText::new(text).small().color(Palette::WARN));
                let b = ui.add_enabled(env.bonsai_up, egui::Button::new(format!("{} Restart Bonsai", icons::RESTART)));
                if b.clicked() {
                    acts.restart = true;
                }
            }
        }
    });
}

/// The complete text of the whole video: being combined, editable, or what is missing.
fn complete_card(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    let status = st.status();
    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Complete motion").strong());
            let (text, color) = match status {
                Status::NotWritten => ("watch every piece first", Palette::TEXT_FAINT),
                Status::NotCombined => ("not combined yet", Palette::TEXT_FAINT),
                Status::Stale => ("a piece changed since: Combine again", Palette::WARN),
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
            let text = "When every piece is written, the shots are joined into one smooth text of the whole video: \
                        Look, Motion with each cut as a transition, Camera, Environment and timed Beats.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
            return;
        }
        let edit = TextEdit::multiline(&mut st.complete).desired_rows(14).desired_width(f32::INFINITY);
        if ui.add(edit).changed() {
            acts.edited_complete = true;
        }
    });
}

fn middle(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    if st.frames.is_none() {
        ui.centered_and_justified(|ui| {
            let text = "Choose (or drop) a video: Bonsai watches it shot by shot - the people from the video, the \
                        camera from its frames - and writes its motion";
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Text, format!("{} What Bonsai saw", icons::FILE_TEXT));
        ui.selectable_value(&mut st.tab, Tab::Prompt, format!("{} Prompt", icons::WRITE));
        ui.selectable_value(&mut st.tab, Tab::Compare, format!("{} Compare with Motion text", icons::MOTION_TEXT));
    });
    ui.add_space(6.0);
    match st.tab {
        Tab::Text => text_tab(ui, st, now, acts),
        Tab::Prompt => {
            ScrollArea::vertical()
                .id_salt("watch-prompt-tab")
                .auto_shrink([false, false])
                .show(ui, |ui| prompt::tab(ui, st, now, &mut acts.prompt))
                .inner
        }
        Tab::Compare => compare_tab(ui, st, acts),
    }
}

fn text_tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    if st.pieces.is_empty() {
        ui.label(RichText::new("No shot is ticked (left).").color(Palette::TEXT_DIM));
        return;
    }
    let running = st.run.is_some() || st.combine.is_some();
    let asking = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.piece, a.step, a.live.clone(), a.since));
    let merged = st.pieces.iter().filter(|p| st.saved.text_of(p).is_some()).count();
    ScrollArea::vertical().id_salt("watch-pieces").auto_shrink([false, false]).show(ui, |ui| {
        complete_card(ui, st, now, acts);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Pieces").strong());
            let text = format!("{merged} of {} written", st.pieces.len());
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save = ui.add_enabled(merged > 0, egui::Button::new(format!("{} Save pieces .txt", icons::SAVE)));
                if save.on_hover_text("The pieces one after another, shot by shot").clicked() {
                    acts.save_pieces = true;
                }
                if ui.add_enabled(merged > 0, egui::Button::new(format!("{} Copy pieces", icons::COPY))).clicked() {
                    acts.copy_pieces = true;
                }
            });
        });
        ui.add_space(6.0);
        let mut last_shot = None;
        for k in 0..st.pieces.len() {
            let piece = st.pieces[k].clone();
            if last_shot.is_some() && last_shot != Some(piece.shot) {
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("--- cut ---").small().color(Palette::WARN));
                });
            }
            last_shot = Some(piece.shot);
            ui.push_id(("watch-piece", k), |ui| {
                piece_card(ui, st, k, &piece, running, asking.as_ref(), now, acts);
            });
            ui.add_space(6.0);
            // A shot of several pieces: their join, once the last is shown.
            let last_of_shot = st.pieces.get(k + 1).is_none_or(|n| n.shot != piece.shot);
            if last_of_shot && piece.of > 1 {
                if let Some(c) = st.saved.combined(piece.shot) {
                    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(format!("Shot {} joined", piece.shot)).strong());
                        ui.label(RichText::new(c.text.trim()).small());
                    });
                    ui.add_space(6.0);
                }
            }
        }
    });
}

/// One piece: its merged text (editable) and the two answers it was made from.
#[allow(clippy::too_many_arguments)]
fn piece_card(
    ui: &mut Ui,
    st: &mut WatchState,
    k: usize,
    piece: &Piece,
    running: bool,
    asking: Option<&(usize, Step, String, f64)>,
    now: f64,
    acts: &mut Acts,
) {
    let at =
        st.saved.pieces.iter().position(|s| s.shot == piece.shot && s.first == piece.first && s.last == piece.last);
    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(piece.label()).strong());
            let text = format!("frames {} to {} ({})", piece.first + 1, piece.last + 1, piece.frames());
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            let saved = at.map(|i| &st.saved.pieces[i]);
            for (done, label) in [
                (saved.is_some_and(|s| !s.body.trim().is_empty()), "people"),
                (saved.is_some_and(|s| !s.camera.trim().is_empty()), "camera"),
                (saved.is_some_and(|s| s.merged()), "merged"),
            ] {
                let (mark, color) =
                    if done { (icons::CHECK, Palette::OK) } else { (icons::CIRCLE, Palette::TEXT_FAINT) };
                ui.label(RichText::new(format!("{mark} {label}")).small().color(color));
            }
            if saved.is_some_and(|s| s.edited) {
                ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    ui.menu_button(format!("{} Redo", icons::RESTART), |ui| {
                        let items = [
                            ("The whole piece", vec![Step::Body, Step::Camera]),
                            ("People (video)", vec![Step::Body]),
                            ("Camera (frames)", vec![Step::Camera]),
                            ("Merge only", vec![Step::Merge]),
                        ];
                        for (label, steps) in items {
                            if ui.button(label).clicked() {
                                acts.redo = Some((k, steps));
                                ui.close_menu();
                            }
                        }
                    });
                });
            });
        });
        if let Some((_, step, live, since)) = asking.filter(|a| a.0 == k) {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("Bonsai: {}... {secs}", step.label())).small());
            });
            if !live.is_empty() {
                ui.label(RichText::new(live.trim()).small().color(Palette::TEXT_DIM));
            }
        }
        let Some(i) = at else {
            ui.label(RichText::new("Not watched yet").small().color(Palette::TEXT_FAINT));
            return;
        };
        let s = &mut st.saved.pieces[i];
        if s.text.trim().is_empty() {
            ui.label(RichText::new("Not merged yet").small().color(Palette::TEXT_FAINT));
        } else {
            if !s.merged() {
                let text = "An answer changed since: Redo > Merge only (or Watch the rest)";
                ui.label(RichText::new(text).small().color(Palette::WARN));
            }
            if ui.add(TextEdit::multiline(&mut s.text).desired_rows(6).desired_width(f32::INFINITY)).changed() {
                s.edited = true;
                acts.edited = true;
            }
        }
        for (title, which) in [("People (from the video)", Step::Body), ("Camera (from the frames)", Step::Camera)] {
            let text = if which == Step::Body { &mut s.body } else { &mut s.camera };
            if text.trim().is_empty() {
                continue;
            }
            let title = match which {
                Step::Camera if s.frames_sent > 0 => format!("{title}, {} frames", s.frames_sent),
                Step::Body if s.body_slow > 1 => format!("{title}, clip at {} speed", watch::slow_label(s.body_slow)),
                _ => title.to_string(),
            };
            egui::CollapsingHeader::new(RichText::new(title).small())
                .id_salt(("watch-answer", k, which == Step::Body))
                .show(ui, |ui| {
                    let edit = TextEdit::multiline(text).desired_rows(4).desired_width(f32::INFINITY);
                    if ui.add(edit).changed() {
                        acts.edited = true;
                    }
                });
        }
    });
}

fn compare_tab(ui: &mut Ui, st: &mut WatchState, acts: &mut Acts) {
    let ours = st.best_text();
    ui.horizontal(|ui| {
        if ui
            .button(format!("{} Find again", icons::SEARCH))
            .on_hover_text("The newest Motion text of this video")
            .clicked()
        {
            acts.find_compare = true;
        }
        if ui.button(format!("{} Open .txt...", icons::FOLDER)).on_hover_text("Compare with any text file").clicked() {
            acts.open_compare = true;
        }
    });
    ui.add_space(4.0);
    let h = ui.available_height();
    ui.columns(2, |cols| {
        cols[0].label(RichText::new("Watch (this page)").strong());
        let tip = "Bonsai watched the video: people from the clip, camera from the frames";
        cols[0].label(RichText::new(tip).small().color(Palette::TEXT_DIM));
        ScrollArea::vertical().id_salt("watch-compare-ours").max_height(h - 40.0).show(&mut cols[0], |ui| {
            ui.label(RichText::new(ours.trim()).small());
        });
        match &st.compare {
            Some((from, text)) => {
                cols[1].label(RichText::new("Motion text").strong());
                cols[1].label(RichText::new(from).small().color(Palette::TEXT_DIM));
                ScrollArea::vertical().id_salt("watch-compare-theirs").max_height(h - 40.0).show(&mut cols[1], |ui| {
                    ui.label(RichText::new(text.trim()).small());
                });
            }
            None => {
                cols[1].label(RichText::new("Motion text").strong());
                let text = "No Motion text of this video was found: write one on the Motion text page from the \
                            Frames page's JSON, or Open .txt... to compare with any text.";
                cols[1].label(RichText::new(text).small().color(Palette::TEXT_FAINT));
            }
        }
    });
}

fn find_compare(st: &mut WatchState) {
    st.compare_looked = true;
    let Some(src) = &st.src else { return };
    st.compare = motion_text::find_for_video(src).map(|(input, text)| {
        let name = input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        (format!("From the frame notes ({name})"), text)
    });
}

fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, mut acts: Acts) {
    let now = app.time;
    prompt::apply(app, ctx, std::mem::take(&mut acts.prompt));
    if acts.choose {
        let start = app.watch.src.clone();
        if let Some(path) = video_panel::pick_video(start.as_deref()) {
            app.watch.open(path, ffmpeg, ctx);
        }
    }
    if let Some(path) = acts.use_frames_video {
        app.watch.open(path, ffmpeg, ctx);
    }
    if acts.find_cuts {
        start_find(app, ctx, ffmpeg);
    }
    let st = &mut app.watch;
    if let Some((first, used)) = acts.use_shot {
        st.cuts.set_used(first, used);
        st.save_cuts();
        st.repiece();
    }
    if acts.repiece {
        st.repiece();
    }
    if acts.edited {
        st.dirty_since = Some(now);
    }
    if acts.edited_complete {
        let from = st.saved.combined(0).map(|c| c.from.clone()).unwrap_or_default();
        st.saved.put_combined(0, from, st.complete.clone(), true);
        st.dirty_since = Some(now);
    }
    if acts.find_compare {
        find_compare(st);
        if st.compare.is_none() {
            app.toast(ToastKind::Info, "No Motion text of this video was found");
        }
    }
    if acts.open_compare {
        if let Some(path) = util::pick_file("Choose a text to compare with", "Text", &["txt", "md"], None) {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    app.watch.compare = Some((name, text));
                }
                Err(e) => app.toast(ToastKind::Error, format!("Could not read {}: {e}", path.display())),
            }
        }
    }
    if acts.stop {
        stop_run(app);
    }
    if acts.start {
        start_run(app, None, Vec::new());
    }
    if let Some((k, steps)) = acts.redo {
        start_run(app, Some(k), steps);
    }
    if acts.stop_combine {
        if let Some(ask) = app.watch.combine.take().and_then(|c| c.ask) {
            app.cancel(ask.id);
        }
    }
    if acts.combine {
        start_combine(app);
    }
    if acts.download_ffmpeg {
        models_ws::start(app, RuntimeTask::DownloadFfmpeg, Then::Keep);
        app.watch.video_error = false;
    }
    if acts.restart {
        app.send(Command::RestartServer);
        app.watch.video_error = false;
        app.watch.run_error = None;
    }
    let st = &app.watch;
    let name = st.src.as_deref().map(watch::default_name).unwrap_or_else(|| "watch.txt".into());
    let out = if acts.copy_complete || acts.save_complete {
        Some((
            st.complete.trim().to_string(),
            acts.copy_complete,
            name.replace(" - watch.txt", " - complete motion (watch).txt"),
        ))
    } else if acts.copy_pieces || acts.save_pieces {
        Some((watch::assemble(&st.name(), &st.saved, &st.pieces), acts.copy_pieces, name))
    } else {
        None
    };
    if let Some((text, copy, file)) = out {
        if copy {
            ctx.copy_text(text);
            app.toast(ToastKind::Ok, "Copied");
        } else if let Some(path) = util::pick_save_txt("Save the text", &file) {
            match util::write_text_for_windows(&path, &text) {
                Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", path.display())),
                Err(e) => app.toast(ToastKind::Error, format!("{e:#}")),
            }
        }
    }
}

fn start_find(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.watch;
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
    match std::thread::Builder::new().name("bh3-watch-cuts".into()).spawn(work) {
        Ok(_) => {
            st.cuts_error = None;
            st.finding = Some((slot, app.time));
        }
        Err(e) => st.cuts_error = Some(format!("Could not start ffmpeg: {e}")),
    }
}

/// Ask what is missing (or piece `only` with `forced` steps first); Bonsai is started when it is
/// stopped and auto-start is off.
fn start_run(app: &mut AppState, only: Option<usize>, forced: Vec<Step>) {
    let st = &app.watch;
    if st.run.is_some() || st.combine.is_some() || st.frames.is_none() {
        return;
    }
    let needs_video = forced.contains(&Step::Body)
        || (0..st.pieces.len()).any(|k| st.saved.next_of(&st.pieces[k]) == Some(Step::Body));
    if needs_video && runtime::video_tools_dir(&app.config).is_none() {
        app.watch.run_error = Some("Bonsai needs ffmpeg for video input: Download ffmpeg (left) first.".into());
        return;
    }
    let total = match only {
        Some(_) => forced.len() + usize::from(!forced.contains(&Step::Merge)),
        None => (0..st.pieces.len()).map(|k| st.steps_left(k)).sum(),
    };
    if total == 0 {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let st = &mut app.watch;
    st.run_error = None;
    st.run = Some(Run { only, forced, ask: None, clip: None, started: app.time, done: 0, total, cooling: false });
}

fn stop_run(app: &mut AppState) {
    if let Some(ask) = app.watch.run.take().and_then(|r| r.ask) {
        app.cancel(ask.id);
    }
}

/// Send the next step when none is on its way (or finish the run).
fn drive(app: &mut AppState, ffmpeg: Option<&Path>) {
    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    let (name, shots, fps) = (app.watch.name(), app.watch.cuts.shots().len(), app.watch.fps());
    let st = &mut app.watch;
    let pause_hot = st.pause_hot;
    let Some(run) = st.run.as_mut() else { return };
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
    // A clip being made: send the people step once it is there.
    if let Some((k, slot)) = &run.clip {
        let k = *k;
        let Some(result) = slot.lock().ok().and_then(|mut g| g.take()) else { return };
        run.clip = None;
        match result.and_then(|path| ImageAttachment::video_from_file(&path).map_err(|e| format!("{e:#}"))) {
            Ok(clip) => {
                let slow = st.slow;
                let messages = watch::body_messages(&name, shots, &st.pieces[k], clip, slow);
                send(app, k, Step::Body, messages, (0, slow), String::new());
            }
            Err(e) => {
                st.run = None;
                st.run_error = Some(format!("The clip could not be made: {e}"));
            }
        }
        return;
    }
    let next = match run.only {
        Some(k) if !run.forced.is_empty() => Some((k, run.forced.remove(0))),
        Some(k) => st.pieces.get(k).and_then(|p| st.saved.next_of(p)).map(|s| (k, s)),
        None => watch::next_step(&st.saved, &st.pieces),
    };
    let Some((k, step)) = next else {
        let n = run.done;
        st.run = None;
        app.toast(ToastKind::Ok, format!("Watched: {n} request{}", if n == 1 { "" } else { "s" }));
        if app.watch.status() != Status::Current && app.watch.status() != Status::NotWritten {
            start_combine(app);
        }
        return;
    };
    let Some(piece) = st.pieces.get(k).cloned() else {
        st.run = None;
        return;
    };
    match step {
        Step::Body => {
            let (Some(src), Some(f), Some(ffmpeg)) = (st.src.clone(), st.frames.clone(), ffmpeg.map(Path::to_path_buf))
            else {
                st.run = None;
                st.run_error = Some(video::NO_FFMPEG.to_string());
                return;
            };
            let slow = st.slow;
            let path = watch::clip_path(&src, &piece, slow);
            let slot: Slot<Result<PathBuf, String>> = Arc::new(Mutex::new(None));
            let out = slot.clone();
            let work = move || {
                let ready = std::fs::metadata(&path).is_ok_and(|m| m.len() > 0);
                let result = match ready {
                    true => Ok(path),
                    false => video::encode_clip(&ffmpeg, &f, piece.first, piece.frames(), slow, &path)
                        .map(|()| path)
                        .map_err(|e| format!("{e:#}")),
                };
                if let Ok(mut g) = out.lock() {
                    *g = Some(result);
                }
            };
            match std::thread::Builder::new().name("bh3-watch-clip".into()).spawn(work) {
                Ok(_) => run.clip = Some((k, slot)),
                Err(e) => {
                    st.run = None;
                    st.run_error = Some(format!("Could not start ffmpeg: {e}"));
                }
            }
        }
        Step::Camera => {
            let Some(f) = st.frames.as_ref() else { return };
            let picked = watch::pick_frames(piece.first, piece.last, st.frames_n);
            let images: Result<Vec<(usize, ImageAttachment)>, String> = picked
                .iter()
                .map(|&i| ImageAttachment::from_file(&f.frame(i)).map(|img| (i, img)).map_err(|e| format!("{e:#}")))
                .collect();
            match images {
                Ok(images) => {
                    let n = images.len();
                    let messages = watch::camera_messages(&name, shots, &piece, images, fps);
                    send(app, k, Step::Camera, messages, (n, 0), String::new());
                }
                Err(e) => {
                    st.run = None;
                    st.run_error = Some(format!("The frames could not be read: {e}"));
                }
            }
        }
        Step::Merge => {
            let (body, camera, from) =
                st.saved.get(&piece).map(|s| (s.body.clone(), s.camera.clone(), s.answers_key())).unwrap_or_default();
            if body.trim().is_empty() || camera.trim().is_empty() {
                st.run = None;
                st.run_error = Some(format!("{}: watch the people and the camera before merging.", piece.label()));
                return;
            }
            let messages = watch::merge_messages(&name, shots, &piece, &body, &camera);
            send(app, k, Step::Merge, messages, (0, 0), from);
        }
    }
}

/// Ask `step` of `piece`; `sent` is the frames sent (camera) and the clip's slow-down (people).
fn send(app: &mut AppState, piece: usize, step: Step, messages: Vec<ChatMessage>, sent: (usize, u32), from: String) {
    let id = app.submit(JobKind::Chat { messages, params: watch::params(step) });
    let now = app.time;
    let (frames_sent, slow) = sent;
    if let Some(run) = app.watch.run.as_mut() {
        run.ask = Some(Ask { id, piece, step, since: now, live: String::new(), frames_sent, slow, from });
    }
}

/// Start combining the pieces into the complete text.
fn start_combine(app: &mut AppState) {
    let st = &app.watch;
    if st.combine.is_some() || st.run.is_some() || st.frames.is_none() {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let now = app.time;
    let st = &mut app.watch;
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
    let st = &mut app.watch;
    if st.run.is_some() || st.combine.as_ref().is_none_or(|c| c.ask.is_some()) {
        return;
    }
    let (name, shots) = (st.name(), st.cuts.shots().len());
    let (kind, messages) = match st.next() {
        Next::NotWritten => {
            st.combine = None;
            st.combine_error = Some("Watch every piece first.".into());
            return;
        }
        Next::JoinShot { shot, from, messages } => (Kind::Shot { shot, from }, messages),
        Next::Pieces(pieces) => {
            let from = motion_text::from_key(&pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>());
            // Every shot has its text: kept with its times for the Prompt page.
            let watched: Vec<watch::SavedShot> = pieces.iter().map(watch::SavedShot::from_piece).collect();
            if st.saved.shots != watched {
                st.saved.shots = watched;
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                    return;
                }
            }
            if st.saved.combined(0).is_some_and(|c| c.from == from) {
                st.combine = None;
                app.toast(ToastKind::Ok, "The complete motion text is ready");
                return;
            }
            // One shot: its text is the whole video's.
            if let [only] = pieces.as_slice() {
                st.saved.put_combined(0, from, only.text.clone(), false);
                st.complete = only.text.clone();
                st.combine = None;
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                }
                return;
            }
            let Some(c) = st.combine.as_mut() else { return };
            if c.from != from {
                c.from = from;
                c.round = pieces;
                c.next.clear();
            }
            loop {
                if c.round.len() <= 1 || motion_text::fits(&c.round) {
                    break (Kind::Final, motion_text::video_messages_for(&name, shots, &c.round, true));
                }
                let ranges = motion_text::groups(&c.round);
                if let Some(r) = ranges.get(c.next.len()).cloned() {
                    break (Kind::Group(r.clone()), motion_text::video_messages_for(&name, shots, &c.round[r], false));
                }
                c.round = std::mem::take(&mut c.next);
            }
        }
    };
    let id = app.submit(JobKind::Chat { messages, params: motion_text::combine_params() });
    if let Some(c) = app.watch.combine.as_mut() {
        c.ask = Some(CombineAsk { id, kind, live: String::new() });
    }
}

fn on_combine_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.watch;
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

/// Save edits not saved yet (on closing the app).
pub fn flush(app: &mut AppState) {
    if app.watch.dirty_since.is_some() {
        let _ = app.watch.save();
    }
}

/// Bonsai's answers.
pub fn on_event(app: &mut AppState, ev: &Event) {
    prompt::on_event(app, ev);
    on_combine_event(app, ev);
    let st = &mut app.watch;
    let Some((ask_id, k, step)) = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.id, a.piece, a.step)) else {
        return;
    };
    match ev {
        Event::JobDelta { id, content, .. } if *id == ask_id => {
            if let Some(ask) = st.run.as_mut().and_then(|r| r.ask.as_mut()) {
                ask.live.push_str(content);
            }
        }
        Event::ChatDone { id, result } if *id == ask_id => {
            let Some(run) = st.run.as_mut() else { return };
            let Some(ask) = run.ask.take() else { return };
            run.done += 1;
            let Some(piece) = st.pieces.get(k).cloned() else { return };
            let text = motion_text::clean_answer(&result.content);
            if text.is_empty() {
                st.run = None;
                st.run_error = Some(format!("{}: Bonsai gave an empty answer; Redo it.", piece.label()));
                return;
            }
            if result.finish_reason == "length" {
                st.run_error =
                    Some(format!("{}: the answer hit the token limit and may end mid-sentence.", piece.label()));
            }
            let entry = st.saved.entry(&piece);
            match step {
                Step::Body => {
                    entry.body = watch::body_text(&text, ask.slow);
                    entry.body_slow = ask.slow;
                }
                Step::Camera => {
                    entry.camera = text;
                    entry.frames_sent = ask.frames_sent;
                }
                Step::Merge => {
                    entry.text = watch::piece_text(&result.content, &piece);
                    entry.from = ask.from;
                    entry.edited = false;
                }
            }
            if let Err(e) = st.save() {
                app.toast(ToastKind::Error, e);
            }
        }
        Event::JobFailed { id, error } if *id == ask_id => {
            st.run = None;
            // llama-server's answer when it cannot decode the clip (no ffmpeg / ffprobe on its PATH).
            if step == Step::Body && (error.contains("Failed to load image") || error.contains("ffprobe")) {
                st.video_error = true;
                st.run_error =
                    Some("Bonsai could not read the clip (no ffmpeg on its PATH): see Bonsai's video input.".into());
            } else {
                st.run_error = Some(format!("Bonsai could not answer: {error}"));
            }
        }
        Event::JobCancelled(id) if *id == ask_id => st.run = None,
        _ => {}
    }
}
