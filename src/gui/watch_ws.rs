//! Watch workspace: a video to its prompt. Bonsai watches the video shot by shot and writes its
//! motion ([`bh3::watch`]) - what the subject does from its video input, the camera from still
//! frames, the two merged - and the watched shots become an H3 prompt ([`prompt`]).
//!
//! - Left, five numbered steps ([`steps`]): ① Video (Choose or drop),
//!   ② Shots (tick them in the middle; Find shots), ③ Watch (Watch / Stop with progress; a shot
//!   watched in parts is joined right after), ④ Change (optional: the subject or the place from a
//!   picture), ⑤ Prompt (with the video or without it). The step at hand is open, a finished one
//!   folds to what was chosen, a later one waits greyed. More options (folded): the cut score,
//!   how Bonsai watches.
//! - Middle, Shots: the shots' pictures to tick. What Bonsai saw: a card per shot (or part) with
//!   its text and the two answers it was made from, Watch again; one text of the whole video
//!   when asked for. Prompt: the prompt ([`prompt::tab`]).
//! - Every answer is saved per video as it comes (Stop or a crash loses at most the request on its
//!   way); a merged or combined text is out of date when what it was made from changes.

mod copy;
mod prompt;
pub(super) mod steps;
mod transfer;
mod viewer;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use bh3::frames::{self, Cuts};
use bh3::gen::{ChatMessage, ImageAttachment};
use bh3::motion_text;
use bh3::runtime::{self, ModelName, RuntimeTask};
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, PlayFrames};
use bh3::watch::{self, Piece, Saved, Step};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, ScrollArea, TextEdit, Ui,
};

use super::app::{AppState, ToastKind};
use super::models_ws::{self, TaskState, Then};
use super::theme::{self, Palette};
use super::util;
use super::video_panel;
use super::widgets::{self, icons};
use steps::{Card, Look};

/// With "Pause when hot": wait from this temperature until the GPU is down to [`COOL_C`].
const HOT_C: u32 = 87;
const COOL_C: u32 = 75;
/// Width of a shot's card on the Shots tab, and the height of its picture (points).
const SHOT_CARD_W: f32 = 170.0;
const SHOT_IMG_H: f32 = 200.0;
/// A shot's player beside its text on What Bonsai saw (points).
const PIECE_PLAYER: egui::Vec2 = egui::vec2(190.0, 250.0);
/// Frames kept as textures after they were shown (older ones are let go).
const KEEP_TEXTURES: usize = 120;

type Slot<T> = Arc<Mutex<Option<T>>>;
/// Find cuts on its thread: ffmpeg's cut times.
type Found = Slot<Result<Vec<f32>, String>>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Shots,
    Text,
    /// Copy motion: each shot's movements without times.
    Moves,
    Prompt,
}

/// A shot (or part) playing over and over: its first and last frame, and since when.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Play {
    pub(super) range: (usize, usize),
    pub(super) since: f64,
}

/// Where the page stands: which steps are at hand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Stage {
    /// No video yet (step 1).
    Video,
    /// Shots to tick and watch (steps 2 and 3).
    Watch,
    /// Every ticked shot has its text (steps 4 and 5).
    Prompt,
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
    /// The stage last shown (a new one opens its steps and its tab).
    stage: Stage,
    /// Finished steps opened again (Change), by number.
    opened: [bool; 7],
    /// `BH3_WATCH_TAB`: the tab to show once the video is open.
    env_tab: Option<Tab>,
    /// The shot playing.
    play: Option<Play>,
    /// The Shots tab's player.
    viewer: viewer::Viewer,
    /// The frames shown while playing, oldest first (let go past [`KEEP_TEXTURES`]).
    shown: VecDeque<String>,
    env_checked: bool,
    /// `BH3_WATCH_START=1`: start once the frames and Bonsai's status are in.
    env_start: bool,
    /// The prompt's describe and write jobs.
    prompt_jobs: prompt::PromptJobs,
    /// Watch all again was clicked: it waits for the second click.
    confirm_again: bool,
    /// The name texts use for the model ([`AppState::model_name`], set every frame).
    model: ModelName,
    /// Shown as the Copy motion page (the same video and watching, another ending: [`copy`]).
    copy: bool,
    copy_jobs: copy::CopyJobs,
    /// Shown as the Motion transfer page (the prompt with the video, and its input video made).
    transfer: bool,
    transfer_jobs: transfer::TransferJobs,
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
            tab: Tab::Shots,
            stage: Stage::Video,
            opened: [false; 7],
            env_tab: None,
            play: None,
            viewer: Default::default(),
            shown: VecDeque::new(),
            env_checked: false,
            env_start: false,
            prompt_jobs: Default::default(),
            confirm_again: false,
            model: ModelName::default(),
            copy: false,
            copy_jobs: Default::default(),
            transfer: false,
            transfer_jobs: Default::default(),
        }
    }
}

/// Bonsai starts when it is off and does not start by itself (the user's click).
fn wake_bonsai(app: &AppState) {
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartForJob);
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

/// Combining, one request at a time: shots of several pieces joined first, then (`whole`) the
/// shots combined into the whole video (in groups when they do not fit one request).
struct Combine {
    /// One text of the whole video too (asked for); else only the shots are joined.
    whole: bool,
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
            Kind::Shot { shot, .. } => format!("putting the parts of shot {shot} together"),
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
        self.run.is_none()
            && self.combine.is_none()
            && !self.prompt_jobs.busy()
            && !self.copy_jobs.busy()
            && !self.transfer_jobs.busy()
    }

    /// Open `path`: its frames are decoded once (shared with Convert and Fix). This video's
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
            env_tab: self.env_tab,
            copy: self.copy,
            transfer: self.transfer,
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
            let watched = watch::SavedShot::watched(&self.saved, &self.pieces, &pieces);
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
    /// What Bonsai saw of the ticked shots is let go (hand edits too), so a run watches them all
    /// again; the other shots' answers stay.
    fn forget_watched(&mut self) {
        let pieces = &self.pieces;
        let ticked =
            |s: &watch::SavedPiece| pieces.iter().any(|p| p.shot == s.shot && p.first == s.first && p.last == s.last);
        self.saved.pieces.retain(|s| !ticked(s));
    }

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

    /// Which steps are at hand.
    fn stage(&self) -> Stage {
        if self.frames.is_none() {
            return Stage::Video;
        }
        let joining = self.combine.as_ref().is_some_and(|c| !c.whole);
        if self.run.is_some() || joining || !matches!(self.next(), Next::Pieces(_)) {
            Stage::Watch
        } else {
            Stage::Prompt
        }
    }

    /// The ticked shots in a few words: "Shot 2 · 3.04 - 4.60 s", "Shots 2 to 4 · ...".
    fn ticked(&self) -> String {
        let shots = self.shots();
        let (Some(first), Some(last)) = (self.pieces.first(), self.pieces.last()) else {
            return "No shot ticked".to_string();
        };
        let times = format!("{:.2} - {:.2} s", first.start_s, last.end_s);
        let follow = shots.windows(2).all(|w| w[1] == w[0] + 1);
        match shots.as_slice() {
            [one] => format!("Shot {one} · {times}"),
            [a, .., b] if follow => format!("Shots {a} to {b} · {times}"),
            many => {
                format!("{} shots: {}", many.len(), many.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "))
            }
        }
    }
}

#[derive(Default)]
struct Acts {
    /// Show this tab.
    tab: Option<Tab>,
    /// Play these frames over and over (or stop when they play).
    play: Option<(usize, usize)>,
    /// A finished step opened again (`true`) or folded (`false`).
    open_step: Option<(usize, bool)>,
    choose: bool,
    find_cuts: bool,
    use_shot: Option<(usize, bool)>,
    /// Tick every shot (`true`) or none.
    tick_all: Option<bool>,
    /// Tick only the shot that starts at this frame.
    only_shot: Option<usize>,
    repiece: bool,
    start: bool,
    /// Watch every ticked shot again (confirmed).
    again: bool,
    stop: bool,
    /// Redo piece `k`: these steps first.
    redo: Option<(usize, Vec<Step>)>,
    /// One text of the whole video.
    combine: bool,
    /// Put the parts of the shots watched in parts together.
    join: bool,
    stop_combine: bool,
    edited: bool,
    edited_complete: bool,
    copy_complete: bool,
    save_complete: bool,
    copy_pieces: bool,
    save_pieces: bool,
    download_ffmpeg: bool,
    restart: bool,
    prompt: prompt::PromptActs,
    copy: copy::CopyActs,
    transfer: transfer::TransferActs,
}

/// The Watch page.
pub fn show(app: &mut AppState, ctx: &egui::Context) {
    show_page(app, ctx, false, false);
}

/// The Motion transfer page: Watch's video and watching, the prompt with the video, and the ticked
/// part made into ComfyUI's input video.
pub fn show_transfer(app: &mut AppState, ctx: &egui::Context) {
    show_page(app, ctx, false, true);
}

/// The Copy motion page: Watch's video and watching, then another subject and a prompt without
/// the video or times.
pub fn show_copy(app: &mut AppState, ctx: &egui::Context) {
    show_page(app, ctx, true, false);
}

fn show_page(app: &mut AppState, ctx: &egui::Context, copy: bool, transfer: bool) {
    if app.watch.copy != copy || app.watch.transfer != transfer {
        // What runs for the other page (its rewrites, plans, prompt) stops: the pages read the
        // shots differently, and its answers would be kept as this page's.
        let running = app.watch.copy_jobs.busy() || app.watch.prompt_jobs.writing.is_some();
        copy::stop_all(app);
        prompt::stop_writing(app);
        if running {
            app.toast(ToastKind::Info, "Stopped what ran on the other page: start it again there.");
        }
        app.watch.copy = copy;
        app.watch.transfer = transfer;
        // The other page's tab may not be there (Movements).
        app.watch.stage = Stage::Video;
    }
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    // `BH3_WATCH_VIDEO=<file>` (screenshots and tests): open that video once; `BH3_WATCH_START=1`
    // starts once its frames and Bonsai's status are in; `BH3_WATCH_TAB=compare` shows Compare.
    if !app.watch.env_checked {
        app.watch.env_checked = true;
        if let Some(path) = std::env::var_os("BH3_WATCH_VIDEO").map(PathBuf::from) {
            app.watch.env_start = std::env::var("BH3_WATCH_START").is_ok_and(|v| v.trim() == "1");
            app.watch.open(path, ffmpeg.as_deref(), ctx);
        }
        app.watch.env_tab = match std::env::var("BH3_WATCH_TAB").unwrap_or_default().trim() {
            "prompt" => Some(Tab::Prompt),
            "text" => Some(Tab::Text),
            "moves" => Some(Tab::Moves),
            "shots" => Some(Tab::Shots),
            _ => None,
        };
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
    app.watch.model = app.model_name();
    drive(app, ffmpeg.as_deref());
    drive_combine(app);
    prompt::drive(app);
    copy::drive(app);
    transfer::poll(app);
    let input_dir = if app.watch.transfer { transfer::dir(app) } else { None };
    let st = &mut app.watch;
    let stage = st.stage();
    if stage != st.stage {
        // A new stage: its steps open and its tab shows.
        st.stage = stage;
        st.opened = [false; 7];
        let moves_missing = prompt::shots_of(st).is_none_or(|s| !st.saved.copy.missing(&s).is_empty());
        st.tab = match stage {
            Stage::Prompt if st.transfer => transfer::tab_after_watching(st),
            Stage::Prompt if st.copy && (moves_missing || st.saved.prompt.prompt.trim().is_empty()) => Tab::Moves,
            Stage::Prompt if !st.saved.prompt.prompt.trim().is_empty() => Tab::Prompt,
            Stage::Prompt => Tab::Text,
            _ if st.run.is_some() || st.combine.is_some() => Tab::Text,
            _ => Tab::Shots,
        };
    }
    if st.frames.is_some() {
        if let Some(tab) = st.env_tab.take() {
            st.tab = tab;
        }
    }
    let now = app.time;
    let busy = app.watch.decoding.is_some() || app.watch.finding.is_some();
    let jobs = app.watch.prompt_jobs.busy() || app.watch.copy_jobs.busy() || app.watch.transfer_jobs.busy();
    if busy || app.watch.run.is_some() || app.watch.combine.is_some() || jobs {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    if app.watch.play.is_some() || (app.watch.viewer.playing && app.watch.tab == Tab::Shots) {
        ctx.request_repaint_after(std::time::Duration::from_millis(15));
    }
    let temp = app.status.gpu.as_ref().map(|g| g.temp_c);
    let tools = runtime::video_tools_dir(&app.config);
    let ffmpeg_task = app.models.tasks.iter().rev().find(|t| t.task == RuntimeTask::DownloadFfmpeg).cloned();
    let bonsai_up = matches!(app.status.state, ServerState::Ready);
    let mut acts = Acts::default();
    egui::SidePanel::left("watch-left")
        .resizable(true)
        .default_width(350.0)
        .width_range(300.0..=460.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("watch-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let env = Env { tools, ffmpeg_task, bonsai_up, temp, now, input_dir: input_dir.clone() };
                left_panel(ui, &mut app.watch, &env, &mut acts);
            });
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12)))
        .show(ctx, |ui| middle(ui, &mut app.watch, now, input_dir.as_deref(), &mut acts));
    apply(app, ctx, ffmpeg.as_deref(), acts);
    let shown = &mut app.watch.shown;
    while shown.len() > KEEP_TEXTURES {
        if let Some(uri) = shown.pop_front() {
            ctx.forget_image(&uri);
        }
    }
    if app.watch.dirty_since.is_some_and(|t| now - t > 1.5) {
        if let Err(e) = app.watch.save() {
            app.toast(ToastKind::Error, e);
        }
    }
}

/// What the left panel shows besides the page's state.
struct Env {
    /// ComfyUI's input folder (Motion transfer's input video goes there).
    input_dir: Option<PathBuf>,
    tools: Option<PathBuf>,
    ffmpeg_task: Option<models_ws::TaskView>,
    bonsai_up: bool,
    temp: Option<u32>,
    now: f64,
}

fn left_panel(ui: &mut Ui, st: &mut WatchState, env: &Env, acts: &mut Acts) {
    let stage = st.stage();
    let done_or = |done: bool, open: Look| if done { Look::Done } else { open };
    // ① Video
    let note = match &st.frames {
        Some(f) => format!("{} · {:.1} s", st.name(), f.length_s),
        None if st.decoding.is_some() => "Reading the video's frames (once per video)...".to_string(),
        None => "Choose a video, or drop one on the window.".to_string(),
    };
    let card = Card {
        n: 1,
        title: "Video",
        look: done_or(st.frames.is_some(), Look::Open),
        note: &note,
        opened: st.opened[1],
    };
    if let Some(open) = steps::card(ui, card, |ui| video_body(ui, st, acts)) {
        acts.open_step = Some((1, open));
    }
    // ② Shots
    let (look, note) = match stage {
        Stage::Video => (Look::Later, "After the video.".to_string()),
        Stage::Watch => (Look::Open, format!("Tick the shots {} should watch, in the middle.", st.model.mid())),
        Stage::Prompt => (Look::Done, st.ticked()),
    };
    let card = Card { n: 2, title: "Shots", look, note: &note, opened: st.opened[2] };
    if let Some(open) = steps::card(ui, card, |ui| shots_body(ui, st, env.now, acts)) {
        acts.open_step = Some((2, open));
    }
    // ③ Watch
    let (look, note) = match stage {
        Stage::Video => (Look::Later, "After the shots.".to_string()),
        Stage::Watch => (
            Look::Open,
            st.model.fill(
                "{model} watches each ticked shot and writes down what happens in it: the look, every movement \
                 with its time, the camera and the place. The prompt is made from that.",
            ),
        ),
        Stage::Prompt => {
            (Look::Done, st.model.fill("{model} wrote down what happens in each shot: What {model} saw (middle)."))
        }
    };
    let card = Card { n: 3, title: "Watch", look, note: &note, opened: st.opened[3] };
    if let Some(open) = steps::card(ui, card, |ui| watch_body(ui, st, env, acts)) {
        acts.open_step = Some((3, open));
    }
    // ④ Change and ⑤ Prompt
    let ready = stage == Stage::Prompt;
    let look = if ready { Look::Open } else { Look::Later };
    if st.transfer {
        // Motion transfer: ④ Character, ⑤ For your picture, ⑥ Prompt and input video.
        let note = match ready {
            true => "Who moves like the video (a picture) and where: the place in that picture, another picture's, or the video's.",
            false => "After watching.",
        };
        // ④ done once a picture is chosen and looked at; ⑤ once every shot is written for it.
        let chosen = st.saved.prompt.swaps() || st.saved.prompt.place != bh3::video_prompt::PlaceFrom::Video;
        let char_done = ready && chosen && !prompt::looks_pending(st) && !prompt::looking(st);
        let summary;
        let (look4, note4) = match char_done {
            true => {
                summary = prompt::who_where(st);
                (Look::Done, summary.as_str())
            }
            false => (look, note),
        };
        let card = Card { n: 4, title: "Character", look: look4, note: note4, opened: st.opened[4] };
        if let Some(open) = steps::card(ui, card, |ui| prompt::change(ui, st, env.now, &mut acts.prompt)) {
            acts.open_step = Some((4, open));
        }
        let written = ready && copy::all_written(st);
        let note = match (ready, written) {
            (true, true) => "Every shot is written for your picture: the For your picture tab (middle).".to_string(),
            (true, false) => st.model.fill("{model} writes What {model} saw again for your character and place."),
            (false, _) => "After watching.".to_string(),
        };
        let look5 = if written { Look::Done } else { look };
        let card = Card { n: 5, title: "For your picture", look: look5, note: &note, opened: st.opened[5] };
        if let Some(open) = steps::card(ui, card, |ui| copy::adapt_step(ui, st, env.now, &mut acts.copy)) {
            acts.open_step = Some((5, open));
        }
        let note = match ready {
            true => {
                "Bonsai writes the prompt from the text for your picture. The ticked part goes to ComfyUI's input \
                 folder as the video to follow."
            }
            false => "After watching.",
        };
        let card = Card { n: 6, title: "Prompt and input video", look, note, opened: false };
        steps::card(ui, card, |ui| transfer::make(ui, st, env.now, env.input_dir.as_deref(), &mut acts.transfer));
        if st.frames.is_some() {
            more_options(ui, st, acts);
        }
        return;
    }
    if st.copy {
        // Copy motion: ④ Character, ⑤ Movements, ⑥ Length and prompt.
        let note = match ready {
            true => {
                "Who does the movements (a picture) and where: the place in that picture, another picture's, or the \
                 video's. The clip's first moment takes the picture's pose: a picture posed like the video's start \
                 makes it open right."
            }
            false => "After watching.",
        };
        let card = Card { n: 4, title: "Character", look, note, opened: false };
        steps::card(ui, card, |ui| prompt::change(ui, st, env.now, &mut acts.prompt));
        let note = match ready {
            true => st.model.fill(
                "{model} turns the timed beats into whole movements, in order, with no times, so each one gets time \
                 to play out.",
            ),
            false => "After watching.".to_string(),
        };
        let card = Card { n: 5, title: "Movements", look, note: &note, opened: false };
        steps::card(ui, card, |ui| copy::moves_step(ui, st, env.now, &mut acts.copy));
        let note = match ready {
            true => "As long as the movements need (or pick a length); ComfyUI gets only the pictures, no video.",
            false => "After the movements.",
        };
        let card = Card { n: 6, title: "Length and prompt", look, note, opened: false };
        steps::card(ui, card, |ui| copy::make(ui, st, env.now, &mut acts.copy));
        if st.frames.is_some() {
            more_options(ui, st, acts);
        }
        return;
    }
    let note = if ready { "Optional: put another subject or place in the video." } else { "After watching." };
    let card = Card { n: 4, title: "Change (optional)", look, note, opened: false };
    steps::card(ui, card, |ui| prompt::change(ui, st, env.now, &mut acts.prompt));
    let note = match ready {
        true => {
            "With the video, ComfyUI also gets the video and follows its movement closely; without it, \
                 the prompt alone."
        }
        false => "After watching.",
    };
    let card = Card { n: 5, title: "Prompt", look, note, opened: false };
    steps::card(ui, card, |ui| prompt::make(ui, st, env.now, &mut acts.prompt));
    if st.frames.is_some() {
        more_options(ui, st, acts);
    }
}

/// Step 1: Choose, the video's facts.
fn video_body(ui: &mut Ui, st: &mut WatchState, acts: &mut Acts) {
    let fixed = !st.may_open();
    ui.horizontal(|ui| {
        let label = if st.src.is_some() { "Another video..." } else { "Choose a video..." };
        let choose = ui.add_enabled(!fixed, egui::Button::new(format!("{} {label}", icons::FOLDER)));
        let tip =
            if fixed { st.model.fill("Wait until {model} is done") } else { "Or drop a video on the window".into() };
        if choose.on_hover_text(&tip).on_disabled_hover_text(&tip).clicked() {
            acts.choose = true;
        }
    });
    if st.decoding.is_some() {
        ui.add(egui::Spinner::new().size(14.0));
    }
    if let Some(f) = &st.frames {
        let text = format!("{} frames · {:.2} fps · {:.2} s", f.count, f.fps, f.length_s);
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM))
            .on_hover_text(st.src.as_ref().map(|s| s.display().to_string()).unwrap_or_default());
    }
    if let Some(e) = &st.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// Step 2: what is ticked, Find shots.
fn shots_body(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    let busy = st.run.is_some() || st.combine.is_some();
    let all = st.cuts.shots().len();
    let text = format!("{} · {all} shot{} in the video", st.ticked(), if all == 1 { "" } else { "s" });
    ui.label(RichText::new(text).strong());
    match &st.finding {
        Some((_, since)) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("Finding the shots... {secs}")).small().color(Palette::TEXT_DIM));
            });
        }
        None => {
            let find = ui.add_enabled(!busy, egui::Button::new(format!("{} Find the shots again", icons::SEARCH)));
            let tip = "ffmpeg looks for the cuts in the video (the shots are kept for this video, also for Convert)";
            if find.on_hover_text(tip).clicked() {
                acts.find_cuts = true;
            }
            if all == 1 {
                let text = "No cut found: the whole video is one shot.";
                ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
            }
        }
    }
    if let Some(e) = &st.cuts_error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// Select all / Deselect all (off while watching).
fn select_row(ui: &mut Ui, st: &WatchState, busy: bool, acts: &mut Acts) {
    let shots = st.cuts.shots();
    let ticked = shots.iter().filter(|(a, _)| st.cuts.used(*a)).count();
    ui.horizontal_wrapped(|ui| {
        let all =
            ui.add_enabled(!busy && ticked < shots.len(), egui::Button::new(format!("{} Select all", icons::CHECK)));
        if all.on_hover_text("Tick every shot").clicked() {
            acts.tick_all = Some(true);
        }
        let none = ui.add_enabled(!busy && ticked > 0, egui::Button::new(format!("{} Deselect all", icons::CLOSE)));
        if none.on_hover_text("Untick every shot").clicked() {
            acts.tick_all = Some(false);
        }
        let text = format!("{ticked} of {} ticked · \"Only this\" on a shot ticks just that one", shots.len());
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });
}

/// Step 3: Watch / Stop with what Bonsai is doing, the shots' parts put together, the GPU.
fn watch_body(ui: &mut Ui, st: &mut WatchState, env: &Env, acts: &mut Acts) {
    let left: usize = (0..st.pieces.len()).map(|k| st.steps_left(k)).sum();
    if let Some(run) = &st.run {
        let fraction = if run.total > 0 { run.done as f32 / run.total as f32 } else { 0.0 };
        let used = widgets::fmt_secs((env.now - run.started).max(0.0) as u64);
        ui.add(egui::ProgressBar::new(fraction).text(format!("{} of {} done · {used}", run.done, run.total)));
        let doing = match (&run.ask, &run.clip) {
            _ if run.cooling => Some(format!("{} Waiting for the GPU to cool to {COOL_C} °C...", icons::PAUSE)),
            (Some(a), _) => st.pieces.get(a.piece).map(|p| {
                let secs = widgets::fmt_secs((env.now - a.since).max(0.0) as u64);
                format!("{}: {} · {secs}", piece_name(p), step_words(a.step))
            }),
            (None, Some((k, _))) => st.pieces.get(*k).map(|p| format!("{}: making its clip...", piece_name(p))),
            _ => None,
        };
        if let Some(text) = doing {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            });
        }
        if ui.button(format!("{} Stop", icons::STOP)).on_hover_text("What is watched so far is kept").clicked() {
            acts.stop = true;
        }
    } else if let Some(c) = &st.combine {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(12.0));
            let what = c.ask.as_ref().map_or_else(|| "starting".to_string(), |a| a.kind.label(&c.round));
            let secs = widgets::fmt_secs((env.now - c.started).max(0.0) as u64);
            ui.label(RichText::new(format!("{} is {what}... {secs}", st.model)).small().color(Palette::TEXT_DIM));
        });
        if ui.button(format!("{} Stop", icons::STOP)).clicked() {
            acts.stop_combine = true;
        }
    } else {
        let join = matches!(st.next(), Next::JoinShot { .. });
        let n = st.shots().len();
        let label = match left {
            0 if join => format!("{} Finish watching", icons::PLAY),
            0 if n > 0 => format!("{} Watched", icons::CHECK),
            _ if st.pieces.iter().all(|p| st.saved.get(p).is_none()) => {
                format!("{} Watch {n} shot{}", icons::PLAY, if n == 1 { "" } else { "s" })
            }
            _ => format!("{} Watch the rest", icons::PLAY),
        };
        let ready = n > 0 && (left > 0 || join) && st.finding.is_none();
        if widgets::primary_button(ui, &label, ready).clicked() {
            if left > 0 {
                acts.start = true;
            } else {
                acts.join = true;
            }
        }
        let text = match (n, left) {
            (0, _) => "Tick at least one shot (middle).".to_string(),
            (_, 0) => String::new(),
            _ => format!(
                "About {} with {}; it starts by itself. What is watched is kept, so Stop any time.",
                widgets::fmt_secs((left as f64 * 40.0) as u64),
                st.model.mid()
            ),
        };
        if !text.is_empty() {
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        // All watched: every ticked shot again (Watch has learned since, or the shots changed).
        if left == 0 && n > 0 && !join {
            let shots = if n == 1 { "shot".to_string() } else { format!("{n} shots") };
            if st.confirm_again {
                let time = widgets::fmt_secs((st.pieces.len() as f64 * 3.0 * 40.0) as u64);
                let text = format!(
                    "{} watches the {shots} anew, about {time}; what it saw of them before is replaced, your edits \
                     too.",
                    st.model
                );
                ui.label(RichText::new(text).small().color(Palette::WARN));
                ui.horizontal(|ui| {
                    if ui.button(format!("{} Watch them again", icons::RESTART)).clicked() {
                        acts.again = true;
                        st.confirm_again = false;
                    }
                    if ui.button("Cancel").clicked() {
                        st.confirm_again = false;
                    }
                });
            } else {
                let label = format!("{} Watch {} again", icons::RESTART, if n == 1 { "it" } else { "all" });
                let tip = format!(
                    "{} watches the {shots} anew (the movement, the camera and the text), replacing what it saw",
                    st.model
                );
                if ui.add_enabled(st.finding.is_none(), egui::Button::new(label)).on_hover_text(tip).clicked() {
                    st.confirm_again = true;
                }
            }
        }
    }
    for e in [&st.run_error, &st.combine_error].into_iter().flatten() {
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
    video_input(ui, st, env, acts);
}

/// A piece in plain words: "Shot 2", "Shot 2, part 1 of 2".
fn piece_name(p: &Piece) -> String {
    match p.of {
        1 => format!("Shot {}", p.shot),
        of => format!("Shot {}, part {} of {of}", p.shot, p.index),
    }
}

/// What a step looks at, in plain words.
fn step_words(step: Step) -> &'static str {
    match step {
        Step::Body => "watching the movement (the clip)",
        Step::Camera => "watching the camera (the frames)",
        Step::Merge => "writing the shot's text",
    }
}

/// More options (folded): the cut score, how Bonsai watches, Compare.
fn more_options(ui: &mut Ui, st: &mut WatchState, acts: &mut Acts) {
    let busy = st.run.is_some() || st.combine.is_some();
    widgets::panel(ui, "watch-more", "More options", false, |ui| {
        ui.label(RichText::new("Finding the shots").strong());
        ui.add_enabled(!busy, egui::Slider::new(&mut st.sensitivity, 0.05..=0.8).fixed_decimals(2).text("cut score"))
            .on_hover_text("How sharp a change must be to count as a cut: lower finds more (soft) cuts");
        ui.add_space(6.0);
        ui.label(RichText::new(format!("How {} watches", st.model.mid())).strong());
        ui.add_enabled_ui(!busy, |ui| {
            widgets::prop_row(ui, "Part length (s)", |ui| {
                let range = watch::PIECE_S_RANGE;
                let drag = egui::DragValue::new(&mut st.piece_s).range(range).speed(0.1).fixed_decimals(1);
                if ui.add(drag).on_hover_text("A longer shot is watched in parts of about this length").changed() {
                    acts.repiece = true;
                }
            });
            widgets::prop_row(ui, "Frames per part", |ui| {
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
        let text = st.model.fill(
            "Each part: its clip as video (the movement), its frames with their times (the camera), then \
             both written as one text. {model} takes only a few frames a second from a clip: at a slower \
             clip speed it sees more of them (Watch again > Only the movement to use a new speed).",
        );
        ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
    });
}

/// ffmpeg + ffprobe for Bonsai's video input: there, downloading, or a restart needed.
fn video_input(ui: &mut Ui, st: &WatchState, env: &Env, acts: &mut Acts) {
    let running = env.ffmpeg_task.as_ref().is_some_and(|t| t.running());
    let show = env.tools.is_none() || st.video_error || running;
    if !show {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new(format!("{}'s video input", st.model)).strong());
    {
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
                let text = st.model.fill(
                    "{model} reads a clip with ffmpeg and ffprobe, which it finds on its PATH. Download them \
                     (110 MB, gyan.dev's build, checksum checked); the app gives them to {model} when it starts.",
                );
                ui.label(RichText::new(text).small().color(Palette::WARN));
                if ui.button(format!("{} Download ffmpeg", icons::DOWNLOAD)).clicked() {
                    acts.download_ffmpeg = true;
                }
            }
            Some(dir) => {
                let text = st.model.fill(&format!(
                    "{{model}} could not read the clip. ffmpeg is in {}: {{model}} started before it was there, or \
                     was started outside the app. Restart it.",
                    dir.display()
                ));
                ui.label(RichText::new(text).small().color(Palette::WARN));
                let restart = format!("{} Restart {}", icons::RESTART, st.model.mid());
                let b = ui.add_enabled(env.bonsai_up, egui::Button::new(restart));
                if b.clicked() {
                    acts.restart = true;
                }
            }
        }
    }
}

/// The complete text of the whole video: being combined, editable, or what is missing.
fn complete_card(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    let status = st.status();
    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("The whole video in one text").strong());
            let (text, color) = match status {
                Status::NotWritten => ("watch every shot first", Palette::TEXT_FAINT),
                Status::NotCombined => ("not written yet", Palette::TEXT_FAINT),
                Status::Stale => ("a shot changed since: Write again", Palette::WARN),
                Status::Current => ("", Palette::TEXT_DIM),
            };
            ui.label(RichText::new(text).small().color(color));
            if st.saved.combined(0).is_some_and(|c| c.edited) {
                ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let has = !st.complete.trim().is_empty();
                let again = status != Status::NotWritten && st.run.is_none() && st.combine.is_none();
                if ui.add_enabled(again, egui::Button::new(format!("{} Write again", icons::RESTART))).clicked() {
                    acts.combine = true;
                }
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
                ui.label(RichText::new(format!("{} is {what}... {secs}", st.model)).small());
            });
            if let Some(a) = c.ask.as_ref().filter(|a| !a.live.is_empty()) {
                ui.label(RichText::new(a.live.trim()).small().color(Palette::TEXT_DIM));
            }
            return;
        }
        if st.complete.trim().is_empty() {
            return;
        }
        let edit = TextEdit::multiline(&mut st.complete).desired_rows(14).desired_width(f32::INFINITY);
        if ui.add(edit).changed() {
            acts.edited_complete = true;
        }
    });
}

fn middle(ui: &mut Ui, st: &mut WatchState, now: f64, input_dir: Option<&Path>, acts: &mut Acts) {
    if st.frames.is_none() {
        ui.centered_and_justified(|ui| {
            let text = match st.decoding {
                Some(_) => "Reading the video's frames...",
                None if st.copy => {
                    "Choose (or drop) a video of the movements to copy. {model} watches it shot by shot; then a \
                     picture gives who does them (and where), and the prompt needs no video in ComfyUI: every \
                     movement in order, each given time to play out."
                }
                None => {
                    "Choose (or drop) a video. {model} watches it shot by shot and writes everything that happens; \
                     from that you make the prompt, with another subject or place if you like."
                }
            };
            ui.label(RichText::new(st.model.fill(text)).color(Palette::TEXT_DIM));
        });
        return;
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut st.tab, Tab::Shots, format!("{} Shots", icons::FRAMES));
        let saw = format!("{} What {} saw", icons::FILE_TEXT, st.model.mid());
        ui.selectable_value(&mut st.tab, Tab::Text, saw);
        if st.copy {
            ui.selectable_value(&mut st.tab, Tab::Moves, format!("{} Movements", icons::NOTE));
        }
        if st.transfer {
            ui.selectable_value(&mut st.tab, Tab::Moves, format!("{} For your picture", icons::NOTE));
        }
        ui.selectable_value(&mut st.tab, Tab::Prompt, format!("{} Prompt", icons::WRITE));
    });
    ui.add_space(6.0);
    if st.tab == Tab::Moves && !st.copy && !st.transfer {
        st.tab = Tab::Text;
    }
    match st.tab {
        Tab::Shots => shots_tab(ui, st, now, acts),
        Tab::Text => text_tab(ui, st, now, acts),
        Tab::Moves => {
            ScrollArea::vertical()
                .id_salt("copy-moves-tab")
                .auto_shrink([false, false])
                .show(ui, |ui| copy::moves_tab(ui, st, now, &mut acts.copy))
                .inner
        }
        Tab::Prompt if st.copy => {
            ScrollArea::vertical()
                .id_salt("copy-prompt-tab")
                .auto_shrink([false, false])
                .show(ui, |ui| copy::tab(ui, st, now, &mut acts.copy))
                .inner
        }
        Tab::Prompt if st.transfer => {
            ScrollArea::vertical()
                .id_salt("transfer-prompt-tab")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    transfer::tab_head(ui, st, now, input_dir, &mut acts.transfer);
                    prompt::tab(ui, st, now, &mut acts.prompt)
                })
                .inner
        }
        Tab::Prompt => {
            ScrollArea::vertical()
                .id_salt("watch-prompt-tab")
                .auto_shrink([false, false])
                .show(ui, |ui| prompt::tab(ui, st, now, &mut acts.prompt))
                .inner
        }
    }
}

/// The shots as pictures to tick, with whether Bonsai watched them.
fn shots_tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    let Some(f) = st.frames.clone() else { return };
    let busy = st.run.is_some() || st.combine.is_some();
    let shots: Vec<(usize, (usize, usize))> = st.cuts.shots().into_iter().enumerate().collect();
    let gap = 10.0;
    // The card's width with its margin and stroke.
    let outer = SHOT_CARD_W + 20.0;
    ScrollArea::vertical().id_salt("watch-shots-grid").auto_shrink([false, false]).show(ui, |ui| {
        viewer::show(ui, &mut st.viewer, &f, &st.cuts, now, &mut st.shown);
        ui.add_space(8.0);
        let text = st.model.fill(
            "Click a shot's picture to play that shot. Tick the shots {model} should watch; ticked shots next to \
             each other make one prompt.",
        );
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        if shots.len() > 1 {
            select_row(ui, st, busy, acts);
        }
        ui.add_space(6.0);
        let per_row = (((ui.available_width() + gap) / (outer + gap)).floor() as usize).max(1);
        // `BH3_WATCH_PLAY=card`: the first shot plays by itself.
        if card_checking() && st.play.is_none() {
            if let Some(&(_, range)) = shots.first() {
                acts.play = Some(range);
            }
        }
        for row in shots.chunks(per_row) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for &(k, (a, b)) in row {
                    shot_card(ui, st, &f, k, (a, b), (busy, now), acts);
                }
            });
            ui.add_space(gap);
        }
    });
}

/// One shot on the Shots tab: it plays (click), its tick, times and whether it is watched.
fn shot_card(
    ui: &mut Ui,
    st: &mut WatchState,
    f: &PlayFrames,
    k: usize,
    (a, b): (usize, usize),
    (busy, now): (bool, f64),
    acts: &mut Acts,
) {
    let used = st.cuts.used(a);
    let parts: Vec<&Piece> = st.pieces.iter().filter(|p| p.shot == k + 1).collect();
    let done = parts.iter().filter(|p| st.saved.text_of(p).is_some()).count();
    let watched = (!parts.is_empty()).then_some((done, parts.len()));
    let stroke = if used { theme::accent(ui.ctx()) } else { Palette::OUTLINE };
    let frame = widgets::card_frame()
        .inner_margin(Margin::same(8))
        .stroke(egui::Stroke::new(if used { 2.0_f32 } else { 1.0 }, stroke));
    frame.show(ui, |ui| {
        ui.set_width(SHOT_CARD_W);
        ui.vertical(|ui| {
            let size = egui::vec2(SHOT_CARD_W, SHOT_IMG_H);
            if player(ui, f, (a, b), st.play, now, size, &mut st.shown) {
                acts.play = Some((a, b));
            }
            let mut toggle = false;
            let mut tick = used;
            ui.horizontal(|ui| {
                if ui.add_enabled(!busy, egui::Checkbox::new(&mut tick, format!("Shot {}", k + 1))).changed() {
                    toggle = true;
                }
                let shots = st.cuts.shots();
                let alone = shots.iter().all(|(s, _)| (*s == a) == st.cuts.used(*s));
                if shots.len() > 1 {
                    let only = ui.add_enabled(!busy && !alone, egui::Button::new("Only this").small());
                    if only.on_hover_text("Tick this shot and untick all the others").clicked() {
                        acts.only_shot = Some(a);
                    }
                }
            });
            let (sa, sb) = (frames::frame_time(a, f.fps), frames::frame_time(b + 1, f.fps));
            let text = format!("{sa:.2} - {sb:.2} s · {:.1} s", sb - sa);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            let (mark, text, color) = match watched {
                None => (icons::CIRCLE, "not ticked".to_string(), Palette::TEXT_FAINT),
                Some((0, _)) => (icons::CIRCLE, "not watched yet".to_string(), Palette::TEXT_FAINT),
                Some((d, n)) if d == n => (icons::CHECK, "watched".to_string(), Palette::OK),
                Some((d, n)) => (icons::CIRCLE, format!("{d} of {n} parts watched"), Palette::TEXT_DIM),
            };
            ui.label(RichText::new(format!("{mark} {text}")).small().color(color));
            if toggle {
                acts.use_shot = Some((a, !used));
            }
        });
    });
}

fn text_tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut Acts) {
    if st.pieces.is_empty() {
        ui.label(RichText::new("No shot is ticked: tick them on the Shots tab.").color(Palette::TEXT_DIM));
        return;
    }
    let running = st.run.is_some() || st.combine.is_some();
    let asking = st.run.as_ref().and_then(|r| r.ask.as_ref()).map(|a| (a.piece, a.step, a.live.clone(), a.since));
    let merged = st.pieces.iter().filter(|p| st.saved.text_of(p).is_some()).count();
    // One shot's whole-video text is the shot's own: shown only for several.
    let several = st.shots().len() > 1;
    let whole = several && (!st.complete.trim().is_empty() || st.combine.as_ref().is_some_and(|c| c.whole));
    let can_whole = st.stage() == Stage::Prompt && !running && several;
    ScrollArea::vertical().id_salt("watch-pieces").auto_shrink([false, false]).show(ui, |ui| {
        let text = st.model.fill(
            "What {model} wrote down for each shot: the look, every movement with its time, the camera and \
             the place. Play the shot (click its picture) to check it, and fix anything wrong in the text: \
             the prompt is made from these texts.",
        );
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let text = format!("{merged} of {} watched", st.pieces.len());
            ui.label(RichText::new(text).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let save = ui.add_enabled(merged > 0, egui::Button::new(format!("{} Save .txt", icons::SAVE)));
                if save.on_hover_text("Every shot's text, one after another").clicked() {
                    acts.save_pieces = true;
                }
                if ui.add_enabled(merged > 0, egui::Button::new(format!("{} Copy all", icons::COPY))).clicked() {
                    acts.copy_pieces = true;
                }
                if !whole && can_whole {
                    let tip = st.model.fill(
                        "{model} writes the shots as one smooth text of the whole video (the prompt does not \
                         need it)",
                    );
                    let b = egui::Button::new(format!("{} One text for the whole video", icons::NOTE));
                    if ui.add(b).on_hover_text(tip).clicked() {
                        acts.combine = true;
                    }
                }
            });
        });
        ui.add_space(6.0);
        if whole {
            complete_card(ui, st, now, acts);
            ui.add_space(10.0);
        }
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
                        ui.label(RichText::new(format!("Shot {}: its parts together", piece.shot)).strong());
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
            ui.label(RichText::new(piece_name(piece)).strong());
            let text = format!("{:.2} - {:.2} s", piece.start_s, piece.end_s);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            let saved = at.map(|i| &st.saved.pieces[i]);
            let (mark, text, color) = match saved {
                _ if asking.is_some_and(|a| a.0 == k) => (icons::PLAY, "watching", Palette::INFO),
                Some(s) if s.merged() => (icons::CHECK, "watched", Palette::OK),
                Some(s) if !s.text.trim().is_empty() => (icons::WARN, "changed: watch again", Palette::WARN),
                Some(_) => (icons::CIRCLE, "partly watched", Palette::TEXT_FAINT),
                None => (icons::CIRCLE, "not watched yet", Palette::TEXT_FAINT),
            };
            ui.label(RichText::new(format!("{mark} {text}")).small().color(color));
            if saved.is_some_and(|s| s.edited) {
                ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(!running, |ui| {
                    if saved.is_none() {
                        if ui.button(format!("{} Watch", icons::PLAY)).on_hover_text("Watch this part").clicked() {
                            acts.redo = Some((k, vec![Step::Body, Step::Camera]));
                        }
                        return;
                    }
                    ui.menu_button(format!("{} Watch again", icons::RESTART), |ui| {
                        let items = [
                            ("Everything", vec![Step::Body, Step::Camera]),
                            ("Only the movement (the clip)", vec![Step::Body]),
                            ("Only the camera (the frames)", vec![Step::Camera]),
                            ("Only the shot's text", vec![Step::Merge]),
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
        ui.horizontal_top(|ui| {
            if let Some(f) = st.frames.clone() {
                if player(ui, &f, (piece.first, piece.last), st.play, now, PIECE_PLAYER, &mut st.shown) {
                    acts.play = Some((piece.first, piece.last));
                }
            }
            ui.vertical(|ui| piece_text(ui, st, k, at, asking, now, acts));
        });
    });
}

/// A piece's text beside its player: what Bonsai is writing, the text (editable) and the two
/// answers it was made from.
fn piece_text(
    ui: &mut Ui,
    st: &mut WatchState,
    k: usize,
    at: Option<usize>,
    asking: Option<&(usize, Step, String, f64)>,
    now: f64,
    acts: &mut Acts,
) {
    if let Some((_, step, live, since)) = asking.filter(|a| a.0 == k) {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(12.0));
            let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
            ui.label(RichText::new(format!("{} is {}... {secs}", st.model, step_words(*step))).small());
        });
        if !live.is_empty() {
            ui.label(RichText::new(live.trim()).small().color(Palette::TEXT_DIM));
        }
    }
    let Some(i) = at else { return };
    let s = &mut st.saved.pieces[i];
    if s.text.trim().is_empty() {
        ui.label(RichText::new("No text yet: Watch the rest (left).").small().color(Palette::TEXT_FAINT));
    } else {
        if !s.merged() {
            let text = st.model.fill("What {model} saw changed since: Watch again > Only the shot's text.");
            ui.label(RichText::new(text).small().color(Palette::WARN));
        }
        if ui.add(TextEdit::multiline(&mut s.text).desired_rows(6).desired_width(f32::INFINITY)).changed() {
            s.edited = true;
            acts.edited = true;
        }
    }
    let answers = !s.body.trim().is_empty() || !s.camera.trim().is_empty();
    if !answers {
        return;
    }
    let header = RichText::new(format!("How {} saw it", st.model.mid())).small().color(Palette::TEXT_DIM);
    egui::CollapsingHeader::new(header).id_salt(("watch-answers", k)).show(ui, |ui| {
        for (title, which) in
            [("The movement (from the clip)", Step::Body), ("The camera (from the frames)", Step::Camera)]
        {
            let text = if which == Step::Body { &mut s.body } else { &mut s.camera };
            if text.trim().is_empty() {
                continue;
            }
            let title = match which {
                Step::Camera if s.frames_sent > 0 => format!("{title}, {} frames", s.frames_sent),
                Step::Body if s.body_slow > 1 => {
                    format!("{title}, the clip at {} speed", watch::slow_label(s.body_slow))
                }
                _ => title.to_string(),
            };
            ui.label(RichText::new(title).small().strong());
            let edit = TextEdit::multiline(text).desired_rows(4).desired_width(f32::INFINITY);
            if ui.add(edit).changed() {
                acts.edited = true;
            }
        }
    });
}

/// A shot (or part) as a picture that plays: click to play its frames over and over at the video's
/// speed, click again to stop. Its middle frame when it does not play; `true` on a click.
pub(super) fn player(
    ui: &mut Ui,
    f: &PlayFrames,
    range: (usize, usize),
    play: Option<Play>,
    now: f64,
    size: egui::Vec2,
    shown: &mut VecDeque<String>,
) -> bool {
    let (first, last) = range;
    let playing = play.filter(|p| p.range == range);
    let n = last.saturating_sub(first) + 1;
    let at = match playing {
        Some(p) => first + (((now - p.since).max(0.0) * f64::from(f.fps)) as usize) % n,
        None => (first + last) / 2,
    };
    let tip = if playing.is_some() { "Stop" } else { "Play the shot" };
    let (slot, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.on_hover_text(tip);
    // Off screen (a video of 125 shots): nothing is loaded. Every card's picture loaded at once
    // went past the pictures kept, so they were let go and loaded again every frame - never shown.
    if !ui.is_rect_visible(slot) {
        return resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked();
    }
    let uri = match playing {
        Some(_) => smooth_frame(ui.ctx(), f, (first, last), at, shown),
        None => util::file_uri(&f.frame(at)),
    };
    remember(shown, &uri);
    let img = egui::Image::new(uri).maintain_aspect_ratio(true).corner_radius(CornerRadius::same(5));
    let fit = img.load_and_calc_size(ui, size).unwrap_or(size);
    let rect = egui::Rect::from_center_size(slot.center(), fit);
    img.paint_at(ui, rect);
    let painter = ui.painter();
    if playing.is_none() || resp.hovered() {
        let icon = if playing.is_some() { icons::PAUSE } else { icons::PLAY };
        painter.circle_filled(rect.center(), 22.0, Color32::from_black_alpha(160));
        painter.text(rect.center(), Align2::CENTER_CENTER, icon, FontId::proportional(22.0), Color32::WHITE);
    }
    if playing.is_some() {
        let done = (at - first + 1) as f32 / n as f32;
        let bar =
            egui::Rect::from_min_size(rect.left_bottom() - egui::vec2(0.0, 3.0), egui::vec2(rect.width() * done, 3.0));
        painter.rect_filled(bar, 0.0, theme::accent(ui.ctx()));
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// `BH3_WATCH_PLAY=card` (checking from scripts): the first shot's card plays, and the frames drawn
/// and those not ready when due are written to `viewer_check.txt`.
fn card_checking() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("BH3_WATCH_PLAY").is_ok_and(|v| v == "card"))
}

fn card_check(ready: bool) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static DRAWN: AtomicU32 = AtomicU32::new(0);
    static LATE: AtomicU32 = AtomicU32::new(0);
    if !card_checking() {
        return;
    }
    let drawn = DRAWN.fetch_add(1, Ordering::Relaxed) + 1;
    let late = LATE.fetch_add(u32::from(!ready), Ordering::Relaxed) + u32::from(!ready);
    if drawn % 30 == 1 {
        let line = format!("card: {drawn} frames drawn while playing, {late} not ready when due\n");
        let _ = std::fs::write(bh3::config::config_dir().join("viewer_check.txt"), line);
    }
}

/// Frames loaded ahead of the one a playing shot shows.
const PLAY_AHEAD: usize = 16;

/// The frame to show for `at` while a shot plays: the next frames load meanwhile (round the shot),
/// and while `at`'s picture is still loading the last ready one before it stays up - no loading
/// flash between frames.
fn smooth_frame(
    ctx: &egui::Context,
    f: &PlayFrames,
    (first, last): (usize, usize),
    at: usize,
    shown: &mut VecDeque<String>,
) -> String {
    let n = last.saturating_sub(first) + 1;
    let ready = |frame: usize| {
        let uri = util::file_uri(&f.frame(frame));
        let poll = ctx.try_load_texture(&uri, egui::TextureOptions::default(), egui::SizeHint::default());
        (uri, matches!(poll, Ok(egui::load::TexturePoll::Ready { .. })))
    };
    for k in 1..=PLAY_AHEAD.min(n - 1) {
        let (uri, _) = ready(first + (at - first + k) % n);
        remember(shown, &uri);
    }
    let (uri, ok) = ready(at);
    card_check(ok);
    if ok {
        return uri;
    }
    // The nearest ready frame just before (it was shown a moment ago).
    (1..=PLAY_AHEAD.min(n - 1))
        .map(|k| first + (at - first + n - k) % n)
        .map(ready)
        .find(|(_, ok)| *ok)
        .map_or(uri, |(u, _)| u)
}

/// `uri` was just shown (moved to the newest).
fn remember(shown: &mut VecDeque<String>, uri: &str) {
    if let Some(at) = shown.iter().position(|u| u == uri) {
        shown.remove(at);
    }
    shown.push_back(uri.to_string());
}

fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, mut acts: Acts) {
    let now = app.time;
    prompt::apply(app, ctx, std::mem::take(&mut acts.prompt));
    copy::apply(app, ctx, std::mem::take(&mut acts.copy));
    if let Some(range) = acts.transfer.play.take() {
        acts.play = Some(range);
    }
    transfer::apply(app, ctx, ffmpeg, std::mem::take(&mut acts.transfer));
    if let Some(tab) = acts.tab {
        app.watch.tab = tab;
    }
    if let Some(range) = acts.play {
        let st = &mut app.watch;
        st.play = match st.play {
            Some(p) if p.range == range => None,
            _ => Some(Play { range, since: now }),
        };
    }
    if let Some((n, open)) = acts.open_step {
        app.watch.opened[n] = open;
        if n == 2 && open {
            app.watch.tab = Tab::Shots;
        }
    }
    if acts.choose {
        let start = app.watch.src.clone();
        if let Some(path) = video_panel::pick_video(start.as_deref()) {
            app.watch.open(path, ffmpeg, ctx);
        }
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
    if acts.tick_all.is_some() || acts.only_shot.is_some() {
        for (first, _) in st.cuts.shots() {
            let on = match acts.only_shot {
                Some(only) => first == only,
                None => acts.tick_all == Some(true),
            };
            st.cuts.set_used(first, on);
        }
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
    if acts.stop {
        stop_run(app);
    }
    if acts.start {
        start_run(app, None, Vec::new());
        app.watch.tab = Tab::Text;
    }
    if acts.again && app.watch.run.is_none() && app.watch.combine.is_none() {
        app.watch.forget_watched();
        if let Err(e) = app.watch.save() {
            app.toast(ToastKind::Error, format!("Could not save: {e}"));
        }
        start_run(app, None, Vec::new());
        app.watch.tab = Tab::Text;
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
        start_combine(app, true);
    }
    if acts.join {
        start_combine(app, false);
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
        let error = format!("{} needs ffmpeg for video input: Download ffmpeg (left) first.", app.watch.model);
        app.watch.run_error = Some(error);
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
        app.send(Command::StartForJob);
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
        let stills = |piece: &watch::Piece| match st.frames.as_ref() {
            Some(f) => watch::stills(f, piece),
            None => Ok(Vec::new()),
        };
        let clip = result.and_then(|path| ImageAttachment::video_from_file(&path).map_err(|e| format!("{e:#}")));
        match clip.and_then(|clip| stills(&st.pieces[k]).map(|s| (clip, s))) {
            Ok((clip, stills)) => {
                let slow = st.slow;
                let moved = st.frames.as_ref().and_then(|f| watch::picture_move(f, &st.pieces[k]));
                let messages = watch::body_messages(&name, shots, &st.pieces[k], clip, stills, fps, moved, slow);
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
        st.run = None;
        // A shot watched in parts: the parts are put together (and the shots kept for the prompt).
        if !matches!(app.watch.next(), Next::NotWritten) {
            start_combine(app, false);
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
                    let moved = watch::picture_move(f, &piece);
                    let messages = watch::camera_messages(&name, shots, &piece, images, fps, moved);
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

/// Start joining the shots watched in parts, and (`whole`) combining the shots into one text.
fn start_combine(app: &mut AppState, whole: bool) {
    let st = &app.watch;
    if st.combine.is_some() || st.run.is_some() || st.frames.is_none() {
        return;
    }
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartForJob);
    }
    let now = app.time;
    let st = &mut app.watch;
    st.combine_error = None;
    // A forced Combine again: forget the complete text's source so it is written anew.
    if whole && st.status() == Status::Current {
        let text = st.complete.clone();
        st.saved.put_combined(0, String::new(), text, false);
    }
    let (from, round, next) = (String::new(), Vec::new(), Vec::new());
    st.combine = Some(Combine { whole, ask: None, started: now, from, round, next });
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
            let watched = watch::SavedShot::watched(&st.saved, &st.pieces, &pieces);
            if st.saved.shots != watched {
                st.saved.shots = watched;
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                    return;
                }
            }
            if st.combine.as_ref().is_some_and(|c| !c.whole) {
                st.combine = None;
                let text = match st.transfer || st.copy {
                    true => format!("Watched: read What {} saw, then choose your picture (step 4)", st.model.mid()),
                    false => format!("Watched: read What {} saw, then make the prompt (step 5)", st.model.mid()),
                };
                app.toast(ToastKind::Ok, text);
                return;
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
                st.combine_error = Some(format!("{} gave an empty answer: Combine again.", st.model));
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
            st.combine_error = Some(format!("{} could not answer: {error}", st.model));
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
    copy::on_event(app, ev);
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
                st.run_error = Some(format!("{}: {} gave an empty answer; Redo it.", piece.label(), st.model.mid()));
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
                st.run_error = Some(
                    st.model
                        .fill("{model} could not read the clip (no ffmpeg on its PATH): see {model}'s video input."),
                );
            } else {
                st.run_error = Some(format!("{} could not answer: {error}", st.model));
            }
        }
        Event::JobCancelled(id) if *id == ask_id => st.run = None,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_all_again_lets_go_of_the_ticked_shots_only() {
        let piece = |shot: usize, first: usize, last: usize| Piece {
            shot,
            index: 1,
            of: 1,
            first,
            last,
            start_s: first as f32 / 24.0,
            end_s: (last + 1) as f32 / 24.0,
        };
        let saved = |shot: usize, first: usize, last: usize| watch::SavedPiece {
            shot,
            first,
            last,
            body: "Motion: holds still".into(),
            camera: "Camera: holds".into(),
            text: "Look: a".into(),
            edited: true,
            ..watch::SavedPiece::default()
        };
        let mut st = WatchState { pieces: vec![piece(2, 134, 192), piece(4, 246, 290)], ..WatchState::default() };
        st.saved.pieces = vec![saved(1, 0, 133), saved(2, 134, 192), saved(4, 246, 290)];
        assert_eq!(st.steps_left(0) + st.steps_left(1), 0);
        st.forget_watched();
        // The ticked shots are watched anew (all three steps each); shot 1, not ticked, stays.
        assert_eq!((st.steps_left(0), st.steps_left(1)), (3, 3));
        assert_eq!(st.saved.pieces.len(), 1);
        assert_eq!(st.saved.pieces[0].shot, 1);
    }
}
