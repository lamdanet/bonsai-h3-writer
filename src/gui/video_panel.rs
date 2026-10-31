//! The reference video card (`<Video 1>`, r2v): the file, what it gives ([`VideoRole`]), and its
//! shots - found by ffmpeg (the service's `ScanVideo`), described by Bonsai from one still each,
//! and editable. The Motion page and the Nodes workspace's Video node show it: the panel edits the
//! video and returns [`VideoEvent`]s, and the jobs behind a card ([`VideoWork`]) are run by the
//! functions below for a [`VideoSlot`] (whose video, work and clip length they reach through
//! `write::video_parts` / `nodes_ws::video_parts`).

use std::path::{Path, PathBuf};

use bh3::describe;
use bh3::lengths;
use bh3::request::RefRole;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::video::{self, RefVideo, VideoRole, VideoShot};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke, TextEdit, Ui};
use egui_snarl::NodeId;

use super::app::AppState;
use super::theme::{self, Palette};
use super::util;
use super::widgets::{self, icons};

/// Video file types offered and accepted from Explorer.
pub const VIDEO_EXTENSIONS: [&str; 8] = ["mp4", "mov", "m4v", "webm", "mkv", "avi", "wmv", "mpg"];

/// `path` has a video file extension.
pub fn is_video(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| VIDEO_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// The first video among files dropped on the window.
pub fn dropped_video(files: &[egui::DroppedFile]) -> Option<PathBuf> {
    files.iter().filter_map(|f| f.path.clone()).find(|p| is_video(p))
}

/// Native "open" dialog for the reference video.
pub fn pick_video(start: Option<&Path>) -> Option<PathBuf> {
    util::pick_file("Choose the reference video", "Videos", &VIDEO_EXTENSIONS, start)
}

/// A shot (by its start in whole milliseconds) or the person of a recreation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VideoTarget {
    Shot(u64),
    Person,
}

/// A shot start in whole milliseconds (how stills and describes find their shot).
pub fn start_ms(seconds: f32) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}

/// What the card asked for (handled with the service).
#[derive(Debug, Clone, PartialEq)]
pub enum VideoEvent {
    /// A video was chosen or dropped: find its shots.
    Picked(PathBuf),
    Remove,
    /// Find the cuts again (shots that keep their start keep their text).
    FindShots,
    /// Bonsai describes the shots without text (and the person of a recreation).
    DescribeAll,
    /// The describe settings asked to describe again: the shots (and person) with Bonsai's text or
    /// none (text the user wrote is kept).
    Redescribe,
    /// Describe one shot or the person; `fresh` skips the saved description.
    Describe {
        target: VideoTarget,
        fresh: bool,
    },
    CancelDescribes,
    /// The role changed from this one.
    RoleChanged(VideoRole),
    ChooseFfmpeg,
    DismissError,
    /// Open the guide (Library > Guide - motion from a video).
    OpenGuide,
}

/// What the card shows about the work behind it ([`VideoWork::view`]).
pub struct VideoView<'a> {
    pub now: f64,
    /// A scan runs since this time.
    pub scanning: Option<f64>,
    /// The last scan or describe error.
    pub error: Option<&'a str>,
    /// ffmpeg was not found (offer to choose it).
    pub no_ffmpeg: bool,
    /// Stills by shot start (ms), from the last scan.
    pub stills: &'a [(u64, PathBuf)],
    /// Shots (and the person) being described, with the time they started.
    pub describing: Vec<(VideoTarget, f64)>,
}

impl VideoView<'_> {
    fn still(&self, start_s: f32) -> Option<&Path> {
        let ms = start_ms(start_s);
        self.stills.iter().find(|(s, _)| *s == ms).map(|(_, p)| p.as_path())
    }

    fn describing(&self, target: VideoTarget) -> Option<f64> {
        self.describing.iter().find(|(t, _)| *t == target).map(|(_, started)| *started)
    }
}

/// Whose reference video: Write's form, or a Video node of the Nodes canvas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoSlot {
    Write,
    Node(NodeId),
}

/// What the jobs of a slot reach: its work, its video, and the clip length (`None`: the clip
/// length is elsewhere, e.g. in a Shot node).
pub struct Parts<'a> {
    pub work: &'a mut VideoWork,
    pub video: &'a mut Option<RefVideo>,
    pub duration: Option<&'a mut u32>,
}

fn parts(app: &mut AppState, slot: VideoSlot) -> Option<Parts<'_>> {
    match slot {
        VideoSlot::Write => Some(super::write::video_parts(app)),
        VideoSlot::Node(node) => super::nodes_ws::video_parts(app, node),
    }
}

/// The reference video's ffmpeg scan.
#[derive(Clone, Debug)]
pub struct ScanJob {
    pub id: JobId,
    /// Describe the shots without text when it is done.
    pub describe_after: bool,
    /// A new video: the clip length follows it.
    pub new_video: bool,
    /// Part of a Nodes run (the run waits for it).
    pub for_run: bool,
    /// Only the stills of known shots (a video from a draft): the prompt does not wait for it.
    pub stills_only: bool,
    /// Made the stills for "Describe again with these" ([`redescribe`] runs when it is done).
    pub redescribe: bool,
    pub started: f64,
}

/// Bonsai describing a shot (or the person) of the reference video.
#[derive(Clone, Debug)]
pub struct DescribeJob {
    pub id: JobId,
    pub target: VideoTarget,
    /// The text when it was asked for (replaced unless the user changes it meanwhile).
    pub replaces: String,
    pub started: f64,
    pub cancel_requested: bool,
    /// Part of a Nodes run (the run waits for it).
    pub for_run: bool,
}

/// The jobs behind one reference video card.
#[derive(Clone, Debug, Default)]
pub struct VideoWork {
    pub scan: Option<ScanJob>,
    /// Stills of the shots by start (ms), and the person frame (last scan).
    pub stills: Vec<(u64, PathBuf)>,
    pub person_frame: Option<PathBuf>,
    /// The stills of a video from a draft were asked for once.
    pub stills_asked: bool,
    pub describes: Vec<DescribeJob>,
    /// The last scan or describe error, and whether it was a missing ffmpeg.
    pub error: Option<String>,
    pub no_ffmpeg: bool,
}

impl VideoWork {
    /// What the card shows.
    pub fn view(&self, now: f64) -> VideoView<'_> {
        VideoView {
            now,
            // Stills of known shots are made quietly: the card keeps its shots meanwhile.
            scanning: self.scan.as_ref().filter(|s| !s.stills_only).map(|s| s.started),
            error: self.error.as_deref(),
            no_ffmpeg: self.no_ffmpeg,
            stills: &self.stills,
            describing: self.live().map(|d| (d.target, d.started)).collect(),
        }
    }

    /// Describes that were not cancelled.
    pub fn live(&self) -> impl Iterator<Item = &DescribeJob> {
        self.describes.iter().filter(|d| !d.cancel_requested)
    }

    /// A scan or a describe runs that the prompt waits for (not one that only makes stills of
    /// known shots: every start of the app made Write wait for that).
    pub fn busy(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| !s.stills_only) || self.live().next().is_some()
    }

    /// A scan or describe of a Nodes run is not done yet.
    pub fn run_busy(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| s.for_run) || self.live().any(|d| d.for_run)
    }

    /// The job is one of this card's.
    pub fn owns(&self, id: JobId) -> bool {
        self.scan.as_ref().is_some_and(|s| s.id == id) || self.describes.iter().any(|d| d.id == id)
    }

    fn still(&self, ms: u64) -> Option<PathBuf> {
        self.stills.iter().find(|(s, _)| *s == ms).map(|(_, p)| p.clone())
    }

    /// The still of the shot that starts nearest `start_s` (within 0.1 s): a prompt's `At` times are
    /// the shots' starts rounded to the millisecond.
    pub fn still_near(&self, start_s: f32) -> Option<&Path> {
        let ms = start_ms(start_s);
        self.stills
            .iter()
            .filter(|(s, _)| s.abs_diff(ms) <= 100)
            .min_by_key(|(s, _)| s.abs_diff(ms))
            .map(|(_, p)| p.as_path())
    }
}

/// Handle what a card asked for.
pub fn apply_events(app: &mut AppState, slot: VideoSlot, events: Vec<VideoEvent>) {
    let auto = app.config.auto_describe;
    for event in events {
        match event {
            VideoEvent::Picked(path) => {
                cancel_describes(app, slot);
                let Some(p) = parts(app, slot) else { continue };
                p.video.get_or_insert_with(RefVideo::default).set_path(path);
                *p.work = VideoWork { stills_asked: true, ..VideoWork::default() };
                start_scan(app, slot, None, (auto, true, false));
            }
            VideoEvent::Remove => {
                cancel_describes(app, slot);
                if let Some(p) = parts(app, slot) {
                    *p.video = None;
                    *p.work = VideoWork::default();
                }
            }
            VideoEvent::FindShots => start_scan(app, slot, None, (auto, false, false)),
            VideoEvent::DescribeAll => describe_all(app, slot, false, false),
            VideoEvent::Redescribe => redescribe(app, slot, false),
            VideoEvent::Describe { target, fresh } => describe_target(app, slot, target, fresh, false),
            VideoEvent::CancelDescribes => cancel_describes(app, slot),
            VideoEvent::RoleChanged(_) => {
                // Bonsai's own shot texts were written for the old role: describe them again.
                let Some(p) = parts(app, slot) else { continue };
                let Some(v) = p.video.as_ref() else { continue };
                let redo: Vec<VideoTarget> =
                    v.shots.iter().filter(|s| s.is_auto()).map(|s| VideoTarget::Shot(start_ms(s.start_s))).collect();
                if auto {
                    for target in redo {
                        describe_target(app, slot, target, false, false);
                    }
                }
            }
            VideoEvent::ChooseFfmpeg => {
                let start = app.config.ffmpeg_path.clone();
                if let Some(path) = util::pick_file("Choose ffmpeg.exe", "ffmpeg", &["exe"], start.as_deref()) {
                    app.config.ffmpeg_path = Some(path);
                    app.save_config();
                    let Some(p) = parts(app, slot) else { continue };
                    p.work.error = None;
                    p.work.no_ffmpeg = false;
                    let scanned = p.video.as_ref().is_some_and(|v| !v.shots.is_empty());
                    start_scan(app, slot, None, (auto && !scanned, !scanned, false));
                }
            }
            VideoEvent::DismissError => {
                if let Some(p) = parts(app, slot) {
                    p.work.error = None;
                    p.work.no_ffmpeg = false;
                }
            }
            VideoEvent::OpenGuide => {
                app.library_ws.selected = bh3::library::LibraryItem::GuideVideo;
                app.workspace = super::app::Workspace::Library;
            }
        }
    }
}

/// Ask the service to find the video's shots (`starts`: only make the stills of these);
/// `then` = (describe the shots without text after it, a new video, part of a Nodes run).
/// Find the shots of a video that has none (a Nodes run waits for it), then describe them.
pub fn scan_for_run(app: &mut AppState, slot: VideoSlot) {
    start_scan(app, slot, None, (true, true, true));
}

fn start_scan(app: &mut AppState, slot: VideoSlot, starts: Option<Vec<f32>>, then: (bool, bool, bool)) {
    if widgets::demo_mode() {
        return;
    }
    let id = app.new_job_id();
    let now = app.time;
    let Some(p) = parts(app, slot) else { return };
    let Some(video) = p.video.as_ref().and_then(|v| v.path.clone()) else { return };
    let (describe_after, new_video, for_run) = then;
    let stills_only = starts.is_some() && !describe_after && !new_video && !for_run;
    p.work.scan =
        Some(ScanJob { id, describe_after, new_video, for_run, stills_only, redescribe: false, started: now });
    p.work.error = None;
    app.send(Command::ScanVideo { id, video, starts, threshold: video::DEFAULT_THRESHOLD });
}

/// A video from a draft or a saved canvas has shots but no stills yet: make them once (no
/// Bonsai).
pub fn ask_stills(app: &mut AppState, slot: VideoSlot) {
    let Some(p) = parts(app, slot) else { return };
    let w = &p.work;
    let ready = p.video.as_ref().is_some_and(|v| v.path.as_ref().is_some_and(|f| f.is_file()) && !v.shots.is_empty());
    if !w.stills_asked && w.scan.is_none() && w.stills.is_empty() && ready {
        p.work.stills_asked = true;
        let starts = p.video.as_ref().map(RefVideo::starts);
        start_scan(app, slot, starts, (false, false, false));
    }
}

/// "Describe again with these" (the video's describe settings): the shots whose text is Bonsai's or
/// empty, and the person of a recreation likewise - text the user wrote is kept. A setting
/// described before comes from the cache. Missing stills (a shot time changed) are made first, in
/// one scan, and then it runs again (`after_scan`: skip what still has none, no second scan).
fn redescribe(app: &mut AppState, slot: VideoSlot, after_scan: bool) {
    let Some(p) = parts(app, slot) else { return };
    let Some(v) = p.video.as_ref() else { return };
    let recreate = v.role == VideoRole::Recreate;
    let mut redo: Vec<VideoTarget> = v
        .shots
        .iter()
        .filter(|s| s.is_auto() || s.description.trim().is_empty())
        .map(|s| VideoTarget::Shot(start_ms(s.start_s)))
        .collect();
    if recreate && v.person_may_auto_describe() {
        redo.push(VideoTarget::Person);
    }
    let has_still = |t: &VideoTarget| match t {
        VideoTarget::Shot(ms) => p.work.still(*ms).is_some(),
        VideoTarget::Person => p.work.person_frame.is_some(),
    };
    let missing = !redo.iter().all(has_still);
    if missing && !after_scan {
        let starts = v.starts();
        start_scan(app, slot, Some(starts), (false, false, false));
        if let Some(job) = parts(app, slot).and_then(|p| p.work.scan.as_mut()) {
            job.redescribe = true;
            // The card shows the scan and waits for it (not a quiet stills-only scan).
            job.stills_only = false;
        }
        return;
    }
    redo.retain(has_still);
    for target in redo {
        describe_target(app, slot, target, false, false);
    }
}

/// Describe the shots without text (and the person of a recreation), or all with `fresh`;
/// stills that are missing (a shot time changed, a video from a draft) are made first.
pub fn describe_all(app: &mut AppState, slot: VideoSlot, fresh: bool, for_run: bool) {
    let Some(p) = parts(app, slot) else { return };
    let Some(v) = p.video.as_ref() else { return };
    let recreate = v.role == VideoRole::Recreate;
    let missing = v.shots.iter().any(|s| p.work.still(start_ms(s.start_s)).is_none())
        || (recreate && p.work.person_frame.is_none());
    if missing {
        let starts = v.starts();
        start_scan(app, slot, Some(starts), (true, false, for_run));
        return;
    }
    let mut targets: Vec<VideoTarget> = v
        .shots
        .iter()
        .filter(|s| fresh || s.description.trim().is_empty())
        .map(|s| VideoTarget::Shot(start_ms(s.start_s)))
        .collect();
    if recreate && (fresh || v.person.trim().is_empty()) {
        targets.push(VideoTarget::Person);
    }
    for target in targets {
        describe_target(app, slot, target, fresh, for_run);
    }
}

/// Ask Bonsai to describe one shot's still (for the video's role) or the person frame.
fn describe_target(app: &mut AppState, slot: VideoSlot, target: VideoTarget, fresh: bool, for_run: bool) {
    if widgets::demo_mode() {
        return;
    }
    let no_vision = app.status.props.as_ref().is_some_and(|p| !p.vision);
    let now = app.time;
    let Some(p) = parts(app, slot) else { return };
    let Some(v) = p.video.as_ref() else { return };
    if p.work.live().any(|d| d.target == target) {
        return;
    }
    let (still, role, replaces) = match target {
        VideoTarget::Shot(ms) => {
            let Some(shot) = v.shots.iter().find(|s| start_ms(s.start_s) == ms) else { return };
            (p.work.still(ms), v.role.describe_role(), shot.description.clone())
        }
        VideoTarget::Person => (p.work.person_frame.clone(), RefRole::Person, v.person.clone()),
    };
    let Some(still) = still else {
        // The shot's time changed since the stills were made: make them, then describe.
        let starts = v.starts();
        start_scan(app, slot, Some(starts), (true, false, for_run));
        return;
    };
    if no_vision {
        p.work.error = Some(capitalize(describe::NO_VISION));
        return;
    }
    let look = v.describe_look;
    let id = app.submit(JobKind::Describe { image: still, role, use_cache: !fresh, look });
    if let Some(p) = parts(app, slot) {
        p.work.describes.push(DescribeJob { id, target, replaces, started: now, cancel_requested: false, for_run });
    }
}

/// Stop describing the slot's shots.
pub fn cancel_describes(app: &mut AppState, slot: VideoSlot) {
    let Some(p) = parts(app, slot) else { return };
    let mut ids = Vec::new();
    for job in p.work.describes.iter_mut().filter(|d| !d.cancel_requested) {
        job.cancel_requested = true;
        ids.push(job.id);
    }
    for id in ids {
        app.cancel(id);
    }
}

/// An event of one of the slot's jobs (true when `ev` was one).
pub fn on_event(app: &mut AppState, slot: VideoSlot, ev: &Event) -> bool {
    let id = match ev {
        Event::VideoScanned { id, .. }
        | Event::VideoScanFailed { id, .. }
        | Event::JobPhase { id, .. }
        | Event::JobFailed { id, .. }
        | Event::DescribeDone { id, .. } => *id,
        Event::JobCancelled(id) => *id,
        _ => return false,
    };
    let Some(p) = parts(app, slot) else { return false };
    if !p.work.owns(id) {
        return false;
    }
    match ev {
        Event::VideoScanned { scan, .. } => {
            let Some(job) = p.work.scan.take() else { return true };
            let Some(v) = p.video.as_mut().filter(|v| v.path.as_deref() == Some(scan.video.as_path())) else {
                return true;
            };
            v.length_s = Some(scan.info.length_s);
            v.set_starts(&scan.starts);
            p.work.stills = scan.starts.iter().map(|s| start_ms(*s)).zip(scan.strips.iter().cloned()).collect();
            p.work.person_frame = scan.person_frame.clone();
            if let (true, Some(duration)) = (job.new_video, p.duration) {
                *duration = video::suggested_duration(scan.info.length_s);
            }
            if job.describe_after {
                describe_all(app, slot, false, job.for_run);
            }
            if job.redescribe {
                redescribe(app, slot, true);
            }
        }
        Event::VideoScanFailed { error, .. } => {
            p.work.scan = None;
            p.work.no_ffmpeg = error.contains("ffmpeg was not found");
            p.work.error = Some(error.clone());
        }
        Event::JobPhase { .. } => {}
        Event::DescribeDone { outcome, .. } => {
            let Some(pos) = p.work.describes.iter().position(|d| d.id == id) else { return true };
            let job = p.work.describes.remove(pos);
            if let (false, Some(v)) = (job.cancel_requested, p.video.as_mut()) {
                match job.target {
                    VideoTarget::Shot(ms) => {
                        if let Some(shot) = v.shots.iter_mut().find(|s| start_ms(s.start_s) == ms) {
                            shot.apply(&outcome.description, &job.replaces);
                        }
                    }
                    VideoTarget::Person => {
                        v.apply_person(&outcome.description, &job.replaces);
                    }
                }
            }
            if outcome.timings.is_some() {
                app.last_timings = outcome.timings.clone();
            }
        }
        Event::JobFailed { error, .. } => {
            let Some(pos) = p.work.describes.iter().position(|d| d.id == id) else { return true };
            let job = p.work.describes.remove(pos);
            let name = match job.target {
                VideoTarget::Person => "the person".to_string(),
                VideoTarget::Shot(ms) => p
                    .video
                    .as_ref()
                    .and_then(|v| v.shots.iter().position(|s| start_ms(s.start_s) == ms))
                    .map_or_else(|| "a shot".to_string(), |i| format!("shot {}", i + 1)),
            };
            p.work.error = Some(format!("Describing {name} failed: {error}"));
        }
        _ => p.work.describes.retain(|d| d.id != id),
    }
    true
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

const ROLES: [(VideoRole, &str); 3] =
    [(VideoRole::Motion, "Motion"), (VideoRole::Recreate, "Same person"), (VideoRole::Camera, "Camera only")];

/// The Reference video panel; returns what needs the service. `wide`: the Motion view - each shot
/// with its still beside a bigger text box, and no role switch while the role is Motion.
pub fn video_panel(
    ui: &mut Ui,
    video: &mut Option<RefVideo>,
    duration_s: &mut u32,
    view: &VideoView<'_>,
    wide: bool,
) -> Vec<VideoEvent> {
    let mut events = Vec::new();
    let title = match video.as_ref() {
        None => "Reference video  ·  none".to_string(),
        Some(v) if v.shots.is_empty() => "Reference video  ·  <Video 1>".to_string(),
        Some(v) => format!("Reference video  ·  {} shot{}", v.shots.len(), if v.shots.len() == 1 { "" } else { "s" }),
    };
    widgets::panel(ui, "write-video", &title, true, |ui| {
        if let Some(path) = ui.input(|i| dropped_video(&i.raw.dropped_files)) {
            events.push(VideoEvent::Picked(path));
        }
        match video.as_mut() {
            None => empty_card(ui, &mut events),
            Some(v) => video_card(ui, v, duration_s, view, wide, &mut events),
        }
    });
    events
}

fn empty_card(ui: &mut Ui, events: &mut Vec<VideoEvent>) {
    ui.horizontal_wrapped(|ui| {
        let tip = "A video whose shots, cuts, camera and movement the clip follows (<Video 1>)";
        if ui.button(format!("{} Add a video", icons::ADD)).on_hover_text(tip).clicked() {
            if let Some(path) = pick_video(None) {
                events.push(VideoEvent::Picked(path));
            }
        }
        ui.label(
            RichText::new("ffmpeg finds its cuts, Bonsai describes each shot · drop a video here")
                .small()
                .color(Palette::TEXT_DIM),
        );
        guide_button(ui, events);
    });
}

fn video_card(
    ui: &mut Ui,
    v: &mut RefVideo,
    duration_s: &mut u32,
    view: &VideoView<'_>,
    wide: bool,
    events: &mut Vec<VideoEvent>,
) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(egui_phosphor::regular::FILM_SLATE).size(16.0).color(theme::accent(ui.ctx())));
        let name = v.file_name();
        let label = ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
        if let Some(path) = &v.path {
            label.on_hover_text(path.display().to_string());
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if widgets::icon_button(ui, icons::TRASH, "Remove the reference video").clicked() {
                events.push(VideoEvent::Remove);
            }
            guide_button(ui, events);
            if ui.small_button("Change...").on_hover_text("Choose another video").clicked() {
                if let Some(path) = pick_video(v.path.as_deref()) {
                    events.push(VideoEvent::Picked(path));
                }
            }
        });
    });
    if !(wide && v.role == VideoRole::Motion) {
        let before = v.role;
        widgets::enum_buttons(ui, &mut v.role, &ROLES);
        if v.role != before {
            events.push(VideoEvent::RoleChanged(before));
        }
        ui.label(RichText::new(v.role.hint()).small().color(Palette::TEXT_DIM));
    }

    // Length and the clip that fits.
    if let Some(length) = v.length_s {
        let fits = video::suggested_duration(length);
        ui.horizontal_wrapped(|ui| {
            let real = lengths::format_real(*duration_s as f32);
            let text =
                format!("{length:.2} s · clips up to {fits} s (real {}) fit it", lengths::format_real(fits as f32));
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            if *duration_s != fits {
                let tip =
                    format!("The clip is {duration_s} s (real {real} s): use {fits} s so the video's shots fill it");
                if ui.small_button(format!("Use {fits} s")).on_hover_text(tip).clicked() {
                    *duration_s = fits;
                }
            }
        });
    }
    if let Some(started) = view.scanning {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(12.0).color(theme::accent(ui.ctx())));
            let secs = widgets::fmt_secs((view.now - started).max(0.0) as u64);
            ui.label(RichText::new(format!("ffmpeg is finding the shots... {secs}")).small());
        });
    }
    if let Some(error) = view.error {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} {error}", icons::WARN)).small().color(Palette::ERR));
            if view.no_ffmpeg && ui.small_button("Choose ffmpeg.exe...").clicked() {
                events.push(VideoEvent::ChooseFfmpeg);
            }
            if ui.small_button(icons::CLOSE).on_hover_text("Hide the error").clicked() {
                events.push(VideoEvent::DismissError);
            }
        });
    }

    if v.role == VideoRole::Recreate {
        ui.add_space(2.0);
        widgets::section_label(ui, "The person to recreate");
        ui.add(
            TextEdit::multiline(&mut v.person)
                .id_salt("video-person")
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text("Who is in the video: age, hair, face, figure, clothes"),
        );
        let auto = !v.person.trim().is_empty() && v.person_may_auto_describe();
        state_row(ui, VideoTarget::Person, auto, v.person.trim().is_empty(), view, events);
    }

    ui.add_space(2.0);
    let count = v.shots.len();
    let length = v.length_s;
    let mut remove = None;
    for i in 0..count {
        let (prev, next) = (
            if i == 0 { None } else { Some(v.shots[i - 1].start_s) },
            v.shots.get(i + 1).map(|s| s.start_s).or(length),
        );
        if shot_row(ui, i, &mut v.shots[i], prev, next, view, wide, events) {
            remove = Some(i);
        }
    }
    if let Some(i) = remove {
        v.shots.remove(i);
    }

    ui.horizontal_wrapped(|ui| {
        let last = v.shots.last().map_or(0.0, |s| s.start_s);
        let end = length.unwrap_or(last + 2.0);
        let room = end - last >= 2.0 * video::MIN_SHOT_S;
        let add =
            ui.add_enabled(room && v.path.is_some(), egui::Button::new(format!("{} Add shot", icons::ADD)).small());
        if add.on_hover_text("A cut ffmpeg missed: a new shot halfway through the last one (set its time)").clicked() {
            let start = ((last + end) / 2.0 * 100.0).round() / 100.0;
            v.shots.push(VideoShot { start_s: start, ..VideoShot::default() });
        }
        let scanning = view.scanning.is_some();
        let find = ui.add_enabled(!scanning && v.path.is_some(), egui::Button::new("Find shots").small());
        if find.on_hover_text("ffmpeg finds the cuts again (shots that keep their time keep their text)").clicked() {
            events.push(VideoEvent::FindShots);
        }
        let undescribed = v.shots.iter().any(|s| s.description.trim().is_empty())
            || (v.role == VideoRole::Recreate && v.person.trim().is_empty());
        let describe = ui.add_enabled(
            !scanning && undescribed && !v.shots.is_empty(),
            egui::Button::new(format!("{} Describe shots", icons::IMAGE)).small(),
        );
        let tip =
            "Bonsai looks at each shot without text once: its framing on big frames, then the movement (~35 s each)";
        if describe.on_hover_text(tip).clicked() {
            events.push(VideoEvent::DescribeAll);
        }
        if !view.describing.is_empty() && ui.small_button("Cancel").on_hover_text("Stop describing").clicked() {
            events.push(VideoEvent::CancelDescribes);
        }
        let can_redo = !scanning && view.describing.is_empty() && !v.shots.is_empty();
        let tip = "Bonsai describes the shots with these settings (those made with them before come from the cache); \
                   shot texts you wrote yourself are kept";
        if widgets::describe_look_menu(ui, "video-look", &mut v.describe_look, "the video's shots", can_redo, tip)
            .redescribe
        {
            events.push(VideoEvent::Redescribe);
        }
    });
}

/// The book button that opens the guide to motion prompts from a video.
fn guide_button(ui: &mut Ui, events: &mut Vec<VideoEvent>) {
    let tip = "How to build a motion prompt from a video: the roles, what to check in the shot texts, LoRAs, \
               ComfyUI (Library > Guide - motion from a video)";
    if widgets::icon_button(ui, icons::BOOK, tip).clicked() {
        events.push(VideoEvent::OpenGuide);
    }
}

/// One shot: its number and start, the still, the text and its describe state. Returns true
/// when its remove button was clicked.
#[allow(clippy::too_many_arguments)]
fn shot_row(
    ui: &mut Ui,
    i: usize,
    shot: &mut VideoShot,
    prev: Option<f32>,
    next: Option<f32>,
    view: &VideoView<'_>,
    wide: bool,
    events: &mut Vec<VideoEvent>,
) -> bool {
    let mut remove = false;
    egui::Frame::new()
        .fill(Palette::INPUT.gamma_multiply(0.5))
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("Shot {}", i + 1)).strong());
                match prev {
                    None => {
                        ui.label(RichText::new("00:00.000").small().color(Palette::TEXT_DIM));
                    }
                    Some(prev) => {
                        let max = next.map_or(600.0, |n| (n - video::MIN_SHOT_S).max(prev + video::MIN_SHOT_S));
                        let drag = egui::DragValue::new(&mut shot.start_s)
                            .speed(0.01)
                            .range(prev + video::MIN_SHOT_S..=max)
                            .fixed_decimals(2)
                            .suffix(" s");
                        ui.add(drag).on_hover_text(format!(
                            "Cut time: [Shot {}] opens At {}",
                            i + 1,
                            lengths::shot_timestamp(shot.start_s)
                        ));
                    }
                }
                if i > 0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let tip = "Remove this cut (the shot joins the one before)";
                        if widgets::icon_button(ui, icons::CLOSE, tip).clicked() {
                            remove = true;
                        }
                    });
                }
            });
            let target = VideoTarget::Shot(start_ms(shot.start_s));
            let hint = "What the shot shows: framing, camera move, movement";
            let still = view.still(shot.start_s);
            if wide && ui.available_width() >= 460.0 {
                // The still on the left, a text box tall enough to read the whole shot on the right.
                ui.horizontal_top(|ui| {
                    if let Some(still) = still {
                        ui.add(
                            egui::Image::new(util::file_uri(still))
                                .max_height(132.0)
                                .max_width(270.0)
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("The frames Bonsai looks at, in time order");
                    }
                    ui.vertical(|ui| {
                        ui.add(
                            TextEdit::multiline(&mut shot.description)
                                .id_salt(("video-shot", i))
                                .desired_rows(5)
                                .desired_width(f32::INFINITY)
                                .hint_text(hint),
                        );
                        state_row(ui, target, shot.is_auto(), shot.description.trim().is_empty(), view, events);
                    });
                });
            } else {
                if let Some(still) = still {
                    ui.add(
                        egui::Image::new(util::file_uri(still))
                            .max_height(72.0)
                            .max_width(ui.available_width())
                            .corner_radius(CornerRadius::same(4)),
                    )
                    .on_hover_text("The frames Bonsai looks at, in time order");
                }
                ui.add(
                    TextEdit::multiline(&mut shot.description)
                        .id_salt(("video-shot", i))
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .hint_text(hint),
                );
                state_row(ui, target, shot.is_auto(), shot.description.trim().is_empty(), view, events);
            }
        });
    ui.add_space(4.0);
    remove
}

/// Describing (spinner), written by Bonsai (re-describe), or a Describe button.
fn state_row(
    ui: &mut Ui,
    target: VideoTarget,
    auto: bool,
    empty: bool,
    view: &VideoView<'_>,
    events: &mut Vec<VideoEvent>,
) {
    let small = |text: &str, color: egui::Color32| RichText::new(text).small().color(color);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if let Some(started) = view.describing(target) {
            ui.add(egui::Spinner::new().size(12.0).color(theme::accent(ui.ctx())));
            let secs = widgets::fmt_secs((view.now - started).max(0.0) as u64);
            ui.label(small(&format!("Describing... {secs}"), Palette::TEXT));
        } else if auto {
            let tip = "Re-describe: Bonsai looks at it again (the saved description is skipped)";
            if widgets::icon_button(ui, icons::RESTART, tip).clicked() {
                events.push(VideoEvent::Describe { target, fresh: true });
            }
            ui.label(small(&format!("{} written by Bonsai - edit freely", icons::CHECK), Palette::TEXT_DIM));
        } else {
            let label = if empty { "Describe with Bonsai" } else { "Replace with Bonsai's description" };
            if ui.add(egui::Button::new(format!("{} {label}", icons::IMAGE)).small()).clicked() {
                events.push(VideoEvent::Describe { target, fresh: false });
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_files_are_recognised() {
        assert!(is_video(Path::new("clip.MP4")) && is_video(Path::new("a b.webm")));
        assert!(!is_video(Path::new("photo.jpg")) && !is_video(Path::new("noext")));
        assert_eq!(start_ms(3.0364), 3036);
        assert_eq!(VideoTarget::Shot(start_ms(4.6)), VideoTarget::Shot(4600));
    }
}
