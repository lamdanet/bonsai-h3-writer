//! A reference video for r2v (`<Video 1>`): what it gives the clip ([`VideoRole`]), its shots, and
//! finding them with ffmpeg.
//!
//! The official reference guide keeps `<Video N>` for whole-video relationships - "referencing the
//! original video's camera movement, cuts, rhythm, or temporal structure" - with the retention
//! line `<Video 1> (cut and pacing structure): weak_reference - ...`, and a person or motion taken
//! from it still belongs to a `<Subject N>` ("whose walking motion comes from <Video 1>"). Such a
//! video is `[reference generation]`, never `video editing`.
//!
//! - [`VideoRole::Motion`]: another person's video gives the shots, cuts, camera, movement and
//!   body physics; the person comes from the pictures and the one in the video never appears.
//! - [`VideoRole::Recreate`]: the person in the video is the subject; the clip is remade shot for
//!   shot.
//! - [`VideoRole::Camera`]: only the cut times and camera moves; the action is the request's.
//!
//! Finding shots ([`scan`]): ffmpeg decodes every frame small and [`CutFinder`] finds the cuts
//! (ffmpeg's scene score took light flashes inside a shot for cuts, let a flash next to a cut
//! push the real cut out, and missed cuts between alike shots and cross-fades), shots under
//! [`MIN_SHOT_S`] are merged, and each shot becomes one still of three frames in time order
//! ([`shot_strip`]) that Bonsai describes like a picture ([`VideoRole::describe_role`]), cached
//! by the still's bytes, plus frames for [`crate::describe::describe_shot`]'s framing questions
//! (Bonsai called every shot of the strip "medium shot, eye level"): the middle of the shot at
//! 1024 px ([`middle_frame_of`]) for its framing, and three frames at 768 px ([`shot_frames`]:
//! start, middle, end) for a change of size between start and end - a camera move. ffmpeg comes
//! from the settings, `BH3_FFMPEG`, the PATH or a usual install folder ([`find_ffmpeg`]).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use anyhow::{bail, Context};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::lengths;
use crate::request::RefRole;

/// How hard a change must be to count as a cut (0.05-0.95, lower finds more): [`CutFinder`]'s
/// limits are for this value and grow and shrink with the one given.
pub const DEFAULT_THRESHOLD: f32 = 0.3;
/// Shots shorter than this are merged into the one before (flashes, fades).
pub const MIN_SHOT_S: f32 = 0.5;
/// How far a prompt's cut may be from the video's cut before the checker warns.
pub const CUT_TOLERANCE_S: f32 = 0.25;
/// Folder of the shot stills under the config folder.
pub const FRAMES_DIR: &str = "video_frames";
/// Environment variable naming ffmpeg.exe (before the PATH is searched).
pub const FFMPEG_ENV: &str = "BH3_FFMPEG";
/// The error when no ffmpeg is found.
pub const NO_FFMPEG: &str = "ffmpeg was not found: install it (winget install ffmpeg) or choose ffmpeg.exe in \
     Settings > Prompt writing (or set BH3_FFMPEG); ComfyUI's venv has one in Lib\\site-packages\\imageio_ffmpeg\\binaries";

/// Height of each frame in a portrait shot still (frames side by side).
const STRIP_FRAME_HEIGHT: u32 = 512;
/// Width of each frame in a landscape shot still (frames stacked).
const STRIP_FRAME_WIDTH: u32 = 640;
/// Gap between the frames of a still.
const STRIP_GAP: u32 = 8;
/// Frames in a shot's still ([`shot_strip`]): Chat's default frames per shot.
pub const STRIP_FRAMES: usize = 3;
/// Frames per shot Chat offers: [`STRIP_FRAMES`] sends the still, more a grid ([`shot_grid`]).
pub const SHOT_FRAME_CHOICES: [usize; 4] = [STRIP_FRAMES, 6, 9, 12];
/// Longest side of a frame taken for a grid (the grid makes it smaller).
const GRID_FRAME_SIDE: u32 = 512;
/// Longest side of the frame Bonsai describes the person from (Recreate).
const PERSON_FRAME_SIDE: u32 = 1024;
/// Longest side of a shot's start, middle and end frames ([`shot_frames`]).
const FRAMING_FRAME_SIDE: u32 = 768;
/// Longest side of a shot's middle frame ([`middle_frame_of`]): only at 1024 Bonsai saw the test
/// clip's low-angle shot.
const MIDDLE_FRAME_SIDE: u32 = 1024;

/// What the reference video gives the clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoRole {
    /// Another person's video: its shots, cuts, camera, movement and body physics; the person comes
    /// from the pictures.
    #[default]
    Motion,
    /// The person in the video is the subject: remake it shot for shot.
    Recreate,
    /// Only the cut times and camera moves.
    Camera,
}

impl VideoRole {
    /// Every role, in UI order.
    pub fn all() -> &'static [VideoRole] {
        &[VideoRole::Motion, VideoRole::Recreate, VideoRole::Camera]
    }

    /// UI label.
    pub fn label(&self) -> &'static str {
        match self {
            VideoRole::Motion => "Motion from another person",
            VideoRole::Recreate => "Same person (recreate)",
            VideoRole::Camera => "Camera and cuts only",
        }
    }

    /// Short id for the command line: `motion`, `recreate`, `camera`.
    pub fn id(&self) -> &'static str {
        match self {
            VideoRole::Motion => "motion",
            VideoRole::Recreate => "recreate",
            VideoRole::Camera => "camera",
        }
    }

    /// One line on what the role does.
    pub fn hint(&self) -> &'static str {
        match self {
            VideoRole::Motion => {
                "The pictures give the person; the video gives the shots, cuts, camera, movement and body physics. \
                 The person in the video never appears."
            }
            VideoRole::Recreate => {
                "The person in the video is the subject: the clip remakes the video shot for shot (pictures can add \
                 other views of her)."
            }
            VideoRole::Camera => {
                "Only the cut times and camera moves come from the video; the action, people and place are yours."
            }
        }
    }

    /// `<Video 1>`'s retention line for this role (the official guide's video-structure entry).
    pub fn retention_line(&self) -> &'static str {
        match self {
            VideoRole::Motion => {
                "<Video 1> (shots, cuts, camera moves and movement): attribute_transfer - the body movement, poses, \
                 timing and body physics of the person in <Video 1> are transferred to <Subject 1>, and the shots, \
                 cut times and camera moves are kept."
            }
            VideoRole::Recreate => {
                "<Video 1> (cut and pacing structure): weak_reference - only the cuts, camera moves and timing are \
                 kept."
            }
            VideoRole::Camera => {
                "<Video 1> (cut and camera structure): weak_reference - only the cut times and camera moves are kept."
            }
        }
    }

    /// The role a shot still is described with ([`crate::describe::instruction`]).
    pub fn describe_role(&self) -> RefRole {
        match self {
            VideoRole::Motion => RefRole::VideoMotion,
            VideoRole::Recreate => RefRole::VideoShot,
            VideoRole::Camera => RefRole::VideoCamera,
        }
    }

    /// The shots carry the action (Motion, Recreate), so the request needs no action of its own.
    pub fn gives_action(&self) -> bool {
        !matches!(self, VideoRole::Camera)
    }
}

impl std::fmt::Display for VideoRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

impl std::str::FromStr for VideoRole {
    type Err = anyhow::Error;
    /// [`VideoRole::id`] and a few plain words: `move`, `movement`, `same`, `same-person`, `cuts`.
    fn from_str(s: &str) -> anyhow::Result<Self> {
        let key = s.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        match key.as_str() {
            "motion" | "move" | "movement" | "motion-transfer" | "another-person" => Ok(VideoRole::Motion),
            "recreate" | "same" | "same-person" | "remake" => Ok(VideoRole::Recreate),
            "camera" | "cuts" | "camera-only" | "camera-and-cuts" => Ok(VideoRole::Camera),
            _ => bail!("unknown video role '{}' (use motion, recreate or camera)", s.trim()),
        }
    }
}

/// One shot of the reference video.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoShot {
    /// Where the shot starts in the video (0 for the first).
    pub start_s: f32,
    /// What the shot shows, in words (sent to Bonsai).
    pub description: String,
    /// Bonsai's text; while `description` still is it, a new description may replace it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_description: Option<String>,
}

impl VideoShot {
    /// `description` is Bonsai's untouched text.
    pub fn is_auto(&self) -> bool {
        let text = self.description.trim();
        !text.is_empty() && self.auto_description.as_deref().is_some_and(|auto| auto.trim() == text)
    }

    /// Bonsai may write it without asking: empty or still Bonsai's own text.
    pub fn may_auto_describe(&self) -> bool {
        self.description.trim().is_empty() || self.is_auto()
    }

    /// Put Bonsai's description in, like [`crate::describe::apply`]: only over an empty text,
    /// Bonsai's own text or `replaces` (the text when it was asked for).
    pub fn apply(&mut self, description: &str, replaces: &str) -> bool {
        if !(self.may_auto_describe() || self.description.trim() == replaces.trim()) {
            return false;
        }
        self.description = description.to_string();
        self.auto_description = Some(description.to_string());
        true
    }
}

/// The reference video of a request.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RefVideo {
    pub role: VideoRole,
    /// The video file (ffmpeg reads it; Bonsai only gets its shots in words).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<PathBuf>,
    /// The video's own length in seconds, when known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub length_s: Option<f32>,
    /// Recreate: the person in the video, in words.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub person: String,
    /// Bonsai's text of `person` (same rule as [`VideoShot::auto_description`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub person_auto: Option<String>,
    /// The shots in order, the first at 0.
    pub shots: Vec<VideoShot>,
    /// How Bonsai looks at the shots (and the person) when it describes them: thinking and
    /// temperature of the description (default: off, 0.2).
    #[serde(skip_serializing_if = "crate::describe::Look::is_default")]
    pub describe_look: crate::describe::Look,
}

impl RefVideo {
    /// The shot starts (seconds).
    pub fn starts(&self) -> Vec<f32> {
        self.shots.iter().map(|s| s.start_s).collect()
    }

    /// What the checker needs: the role and the shot starts.
    pub fn facts(&self) -> VideoFacts {
        VideoFacts { role: self.role, shot_starts: self.starts() }
    }

    /// The file name, or "no video".
    pub fn file_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map_or_else(|| "no video".to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// A new file: the shots and the person of the old one no longer apply.
    pub fn set_path(&mut self, path: PathBuf) {
        if self.path.as_deref() != Some(path.as_path()) {
            self.path = Some(path);
            self.length_s = None;
            self.shots.clear();
            self.person.clear();
            self.person_auto = None;
        }
    }

    /// The person text is Bonsai's untouched text (or empty): a new description may replace it.
    pub fn person_may_auto_describe(&self) -> bool {
        let text = self.person.trim();
        text.is_empty() || self.person_auto.as_deref().is_some_and(|auto| auto.trim() == text)
    }

    /// Put Bonsai's description of the person in (same rule as [`VideoShot::apply`]).
    pub fn apply_person(&mut self, description: &str, replaces: &str) -> bool {
        if !(self.person_may_auto_describe() || self.person.trim() == replaces.trim()) {
            return false;
        }
        self.person = description.to_string();
        self.person_auto = Some(description.to_string());
        true
    }

    /// Shots found by [`scan`] (their old texts are kept where a shot starts at the same time).
    pub fn set_starts(&mut self, starts: &[f32]) {
        let old = std::mem::take(&mut self.shots);
        self.shots = starts
            .iter()
            .map(|&start_s| {
                old.iter()
                    .find(|s| (s.start_s - start_s).abs() < 0.02)
                    .cloned()
                    .unwrap_or(VideoShot { start_s, ..VideoShot::default() })
            })
            .collect();
    }

    /// The shots that start inside a clip of `real_s` seconds.
    pub fn shots_within(&self, real_s: f32) -> &[VideoShot] {
        let n = self.shots.iter().take_while(|s| s.start_s < real_s - 0.05).count();
        &self.shots[..n.max(self.shots.len().min(1))]
    }

    /// The lines of a request for a clip of `real_s` seconds: `Video 1: ...` (what the video
    /// gives), then `Video 1 shots (...)` with one line per shot that starts inside the clip:
    /// `Shot 1: ...`, `Shot 2 (cut at 00:03.040): ...` ([`facts_from_request`] reads them back).
    pub fn request_lines(&self, real_s: f32) -> Vec<String> {
        let recreate =
            "Recreate Video 1 shot for shot: the same person, place, cuts, camera moves, movement and timing.";
        let mut lines = vec![match self.role {
            VideoRole::Motion => format!(
                "Video 1: motion reference - another person, who never appears in the clip. Copy its shots, cuts, \
                 camera moves and timing, and its body movement and body physics beat for beat onto the person of \
                 the clip. The person's look and the place come from the \
                 pictures, never from Video 1: leave out any ground, grass, water or sky a shot line names, and the \
                 pose in the pictures is not a movement - every movement comes from the shot lines.\nWrite in the \
                 summary: \"{EXCLUDED}\""
            ),
            VideoRole::Recreate => match clean(&self.person) {
                "" => format!("Video 1: the person and place to recreate. {recreate}"),
                person => format!("Video 1: the person and place to recreate - {person}. {recreate}"),
            },
            VideoRole::Camera => "Video 1: camera reference only. Copy only its cut times and camera moves; the \
                 people, action and place come from this request."
                .to_string(),
        }];
        // Bonsai left <Video 1>'s retention line out of one prompt in two; it copies a given line.
        lines.push(format!("Write in retention_analysis: \"{}\"", self.role.retention_line()));
        let shots = self.shots_within(real_s);
        if !shots.is_empty() {
            let words = words_per_shot(shots.len());
            let place = match self.role {
                VideoRole::Recreate => "",
                _ => ", in the place of the pictures",
            };
            lines.push(format!(
                "Video 1 shots (one [Shot N] for each, opening at its cut time; about {words} words per shot{place}, \
                 without describing the person's looks or clothes again):"
            ));
            for (i, shot) in shots.iter().enumerate() {
                let head = match i {
                    0 => "Shot 1".to_string(),
                    _ => format!("Shot {} (cut at {})", i + 1, lengths::shot_timestamp(shot.start_s)),
                };
                lines.push(match clean(&shot.description) {
                    "" => format!("{head}."),
                    desc if desc.ends_with(['!', '?']) => format!("{head}: {desc}"),
                    desc => format!("{head}: {desc}."),
                });
            }
        }
        lines
    }
}

/// The sentence a motion reference's request asks for in the summary, so H3 does not take the
/// look of the person in the video (the check looks for it: `video-person-not-excluded`).
pub const EXCLUDED: &str = "<Subject 1> moves exactly as the person in <Video 1> does, beat for beat, with the same \
     turns, arm and leg moves, poses, timing and body physics; that person is someone else, and their face, hair, \
     figure, clothes and place do not appear, and <Subject 1> keeps exactly their own body size and proportions.";

/// Start of the request line that gives every shot of a reference video its LoRA phrase
/// ([`lora_plan`]). Not `LoRA ...`: the line is never read back as a LoRA's triggers.
pub const LORA_PLAN_START: &str = "Per shot, put its LoRA phrase";

/// The request line that gives each shot of a reference video one LoRA trigger phrase, in turn,
/// so every phrase is used (`None` under 2 shots or without triggers): asked only to put "a
/// trigger in every shot and every trigger once", Bonsai wrote one LoRA's phrase four times into
/// one shot and left the other LoRA out.
pub fn lora_plan(triggers: &[String], shots: usize) -> Option<String> {
    if shots < 2 || triggers.is_empty() {
        return None;
    }
    let each: Vec<String> =
        (0..shots).map(|i| format!("Shot {} \"{}\"", i + 1, triggers[i % triggers.len()])).collect();
    Some(format!(
        "{LORA_PLAN_START} word for word into that [Shot N], once, tied to the shot's movement: {}.",
        each.join("; ")
    ))
}

/// The request line that gives each shot its LoRA phrase from a plan (one phrase per shot, see
/// [`crate::lora_words::shot_plan`]); `None` under 2 shots.
pub fn lora_plan_line(plan: &[String]) -> Option<String> {
    if plan.len() < 2 {
        return None;
    }
    let each: Vec<String> = plan.iter().enumerate().map(|(i, t)| format!("Shot {} \"{t}\"", i + 1)).collect();
    Some(format!(
        "{LORA_PLAN_START} word for word into that [Shot N], once, tied to the shot's movement: {}.",
        each.join("; ")
    ))
}

/// Words per `[Shot N]` that keep detailed_description at about 420 words (45-120).
pub fn words_per_shot(shots: usize) -> usize {
    (420 / shots.max(1)).clamp(45, 120) / 5 * 5
}

/// Trimmed, without trailing periods (the lines add their own).
fn clean(text: &str) -> &str {
    text.trim().trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

/// What the checker knows about the reference video ([`crate::lint::LintContext::video`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VideoFacts {
    pub role: VideoRole,
    /// The video's shot starts (seconds; the first is 0). Empty: unknown.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub shot_starts: Vec<f32>,
}

/// The longest requested duration whose real H3 length still fits in a video of `length_s`
/// seconds (at least 3): an 11.75 s video -> 11 s (real 11.54 s).
pub fn suggested_duration(length_s: f32) -> u32 {
    let mut best = 3;
    for d in 3..=30u32 {
        if lengths::real_seconds(d as f32) <= length_s + 0.01 {
            best = d;
        }
    }
    best
}

/// Shot starts from cut times: `[0, cuts...]` in order, without cuts closer than [`MIN_SHOT_S`] to
/// the one before or to the end.
pub fn shot_starts(cuts: &[f32], length_s: f32) -> Vec<f32> {
    let mut sorted: Vec<f32> = cuts.iter().copied().filter(|t| t.is_finite() && *t > 0.0).collect();
    sorted.sort_by(f32::total_cmp);
    let mut starts = vec![0.0];
    for t in sorted {
        let last = starts.last().copied().unwrap_or(0.0);
        let room_after = length_s <= 0.0 || t <= length_s - MIN_SHOT_S;
        if t - last >= MIN_SHOT_S && room_after {
            starts.push(t);
        }
    }
    starts
}

/// Shot starts typed by hand: `0, 3.04, 4.6` or `00:03.040 00:04.600` (seconds or `MM:SS.mmm`,
/// separated by commas, semicolons or spaces); 0 is added when missing.
pub fn parse_starts(text: &str) -> anyhow::Result<Vec<f32>> {
    let mut out = Vec::new();
    for part in text.split([',', ';', ' ', '\n', '\t']).map(str::trim).filter(|p| !p.is_empty()) {
        let value = lengths::parse_timestamp(part.trim_end_matches('s'))
            .with_context(|| format!("'{part}' is not a time (use seconds like 3.04 or 00:03.040)"))?;
        if !(0.0..=600.0).contains(&value) {
            bail!("'{part}' is outside 0-600 s");
        }
        out.push(value);
    }
    out.sort_by(f32::total_cmp);
    out.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    if out.first().is_none_or(|&f| f > 0.0) {
        out.insert(0, 0.0);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------------
// The request text
// ---------------------------------------------------------------------------------------------

/// `Shot 2 (cut at 00:03.040):` lines of a request (1 = shot, 2 = time).
fn shot_line_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?im)^\s*Shot\s+(\d+)\s*\(cut\s+at\s+(\d{1,2}:\d{2}(?:\.\d{1,3})?)\)").ok()).as_ref()
}

/// The video facts of a typed request (the lines [`crate::request::RequestSpec::build_text`]
/// writes): `None` without a `Video 1:` line.
pub fn facts_from_request(text: &str) -> Option<VideoFacts> {
    let line = text.lines().map(str::trim).find(|l| l.to_ascii_lowercase().starts_with("video 1:"))?;
    let lower = line.to_ascii_lowercase();
    let role = if lower.contains("recreate") {
        VideoRole::Recreate
    } else if lower.contains("camera reference") || lower.contains("camera and cuts") {
        VideoRole::Camera
    } else {
        VideoRole::Motion
    };
    let mut starts = vec![0.0];
    if let Some(re) = shot_line_re() {
        for c in re.captures_iter(text) {
            if let Some(t) = c.get(2).and_then(|m| lengths::parse_timestamp(m.as_str())) {
                starts.push(t);
            }
        }
    }
    let shot_one = text.lines().any(|l| l.trim_start().to_ascii_lowercase().starts_with("shot 1:"));
    let shot_starts = if starts.len() > 1 || shot_one { starts } else { Vec::new() };
    Some(VideoFacts { role, shot_starts })
}

// ---------------------------------------------------------------------------------------------
// ffmpeg
// ---------------------------------------------------------------------------------------------

/// Size, length and frame rate of a video.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub length_s: f32,
    pub fps: f32,
    /// Display size (a rotated phone video already turned).
    pub width: u32,
    pub height: u32,
}

impl VideoInfo {
    /// Taller than wide.
    pub fn portrait(&self) -> bool {
        self.height >= self.width
    }
}

/// ffmpeg.exe: `configured` (the settings), [`FFMPEG_ENV`], the PATH, the app's own
/// (`<runtime>\ffmpeg\bin`), then the usual install folders (WinGet links, `C:\ffmpeg\bin`,
/// Program Files, next to this program).
pub fn find_ffmpeg(configured: Option<&Path>) -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let mut candidates: Vec<PathBuf> = Vec::new();
    candidates.extend(configured.map(Path::to_path_buf));
    candidates.extend(std::env::var_os(FFMPEG_ENV).filter(|v| !v.is_empty()).map(PathBuf::from));
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|dir| dir.join(name)));
    }
    // The app's own (Watch > Download ffmpeg, `bh3 runtime ffmpeg`).
    candidates.push(crate::runtime::default_runtime_dir().join("ffmpeg").join("bin").join(name));
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("Microsoft").join("WinGet").join("Links").join(name));
    }
    candidates.push(PathBuf::from(r"C:\ffmpeg\bin").join(name));
    if let Some(pf) = std::env::var_os("ProgramFiles") {
        candidates.push(PathBuf::from(pf).join("ffmpeg").join("bin").join(name));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        candidates.push(dir.join(name));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// ffmpeg, or [`NO_FFMPEG`].
pub fn require_ffmpeg(configured: Option<&Path>) -> anyhow::Result<PathBuf> {
    find_ffmpeg(configured).with_context(|| NO_FFMPEG.to_string())
}

fn hidden(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::server::CREATE_NO_WINDOW);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// Run ffmpeg with `args`; its log (stderr) when it ran, an error when it could not start.
fn run_ffmpeg(ffmpeg: &Path, args: &[&std::ffi::OsStr]) -> anyhow::Result<(bool, String)> {
    let out = hidden(ffmpeg).args(args).output().with_context(|| format!("starting ffmpeg ({})", ffmpeg.display()))?;
    Ok((out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned()))
}

/// Length, frame rate and size of `video` (from ffmpeg's log of `ffmpeg -i video`).
pub fn probe(ffmpeg: &Path, video: &Path) -> anyhow::Result<VideoInfo> {
    if !video.is_file() {
        bail!("the video {} does not exist", video.display());
    }
    let (_, log) = run_ffmpeg(ffmpeg, &["-hide_banner".as_ref(), "-i".as_ref(), video.as_os_str()])?;
    parse_probe(&log).with_context(|| format!("ffmpeg could not read {} as a video", video.display()))
}

/// Which frame of a video to save ([`save_frame`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FrameAt {
    First,
    Last,
    /// The frame shown at this time (seconds from the start).
    Time(f32),
    /// Frame N, counted from 1.
    Number(u32),
}

impl FrameAt {
    /// `last`, `first`, a time (`3.04`, `3.04s`, `00:03.040`) or a frame number (`f120`, `#120`,
    /// `frame 120`; counted from 1).
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let t = text.trim().to_ascii_lowercase();
        match t.as_str() {
            "last" | "end" => return Ok(Self::Last),
            "first" | "start" => return Ok(Self::First),
            _ => {}
        }
        let number = t.strip_prefix("frame").or_else(|| t.strip_prefix('f')).or_else(|| t.strip_prefix('#'));
        if let Some(n) = number {
            let n: u32 = n.trim().parse().with_context(|| format!("'{text}' is not a frame number (like f120)"))?;
            if n == 0 {
                bail!("frames are counted from 1: use f1 for the first");
            }
            return Ok(Self::Number(n));
        }
        let secs = crate::lengths::parse_timestamp(t.trim_end_matches('s'))
            .filter(|s| s.is_finite() && *s >= 0.0)
            .with_context(|| {
                format!("'{text}' is not a frame: use last, first, a time (3.04 or 00:03.040) or a number (f120)")
            })?;
        Ok(Self::Time(secs))
    }

    /// The end of the picture's name: `last`, `first`, `3.040s`, `frame120`.
    pub fn suffix(self) -> String {
        match self {
            Self::First => "first".to_string(),
            Self::Last => "last".to_string(),
            Self::Time(s) => format!("{s:.3}s"),
            Self::Number(n) => format!("frame{n}"),
        }
    }
}

/// The file name of a video's frame: `<stem>_last.png`, `<stem>_3.040s.png`, `<stem>_frame120.png`.
pub fn frame_name(video: &Path, at: FrameAt) -> String {
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".to_string());
    format!("{stem}_{}.png", at.suffix())
}

/// Seconds before the end that ffmpeg starts decoding to find the last frame (a shorter video is
/// decoded whole).
const LAST_FRAME_TAIL_S: f32 = 2.0;

/// Where ffmpeg starts for frame `index` (from 0) at `fps`: half a frame before it, so the first
/// frame it keeps is that one.
fn seek_for(index: u32, fps: f32) -> f32 {
    if fps > 0.0 {
        ((index as f32 - 0.5) / fps).max(0.0)
    } else {
        0.0
    }
}

/// Save one frame of `video` at full size (turned upright like a player shows it) as the PNG
/// `out`, made or replaced. A time gives the frame shown then; the last frame comes from decoding
/// the end of the video (every frame written to one file, so the last one stays). Written to a
/// `.part.png` first, so a failed run leaves no broken file.
pub fn save_frame(ffmpeg: &Path, video: &Path, at: FrameAt, out: &Path) -> anyhow::Result<()> {
    let info = probe(ffmpeg, video)?;
    let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
    let seek = match at {
        FrameAt::First | FrameAt::Last => None,
        FrameAt::Time(t) => {
            if t > info.length_s + 0.001 {
                bail!("{} s is after the end of {} ({:.3} s)", fmt_secs(t), file_label(video), info.length_s);
            }
            Some(seek_for((t * fps + 1e-3).floor() as u32, fps))
        }
        FrameAt::Number(n) => {
            let count = (info.length_s * fps).round().max(1.0) as u32;
            if n > count {
                bail!("{} has about {count} frames: there is no frame {n}", file_label(video));
            }
            Some(seek_for(n - 1, fps))
        }
    };
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    }
    let part = out.with_extension("part.png");
    let _ = std::fs::remove_file(&part);
    let mut cmd = hidden(ffmpeg);
    cmd.args(["-hide_banner", "-nostats", "-loglevel", "error", "-y"]);
    match (at, seek) {
        (FrameAt::Last, _) if info.length_s > LAST_FRAME_TAIL_S + 0.5 => {
            cmd.args(["-sseof", &format!("-{LAST_FRAME_TAIL_S}")]);
        }
        (_, Some(s)) if s > 0.0 => {
            cmd.args(["-ss", &format!("{s:.6}")]);
        }
        _ => {}
    }
    cmd.arg("-i").arg(video).args(["-an", "-sn", "-dn"]);
    match at {
        FrameAt::Last => cmd.args(["-update", "1"]),
        _ => cmd.args(["-frames:v", "1"]),
    };
    cmd.args(["-f", "image2", "-c:v", "png"]).arg(&part);
    let run = cmd.output().with_context(|| format!("starting ffmpeg ({})", ffmpeg.display()))?;
    let made = std::fs::metadata(&part).map(|m| m.len() > 0).unwrap_or(false);
    if !run.status.success() || !made {
        let _ = std::fs::remove_file(&part);
        let log = String::from_utf8_lossy(&run.stderr);
        let why = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no frame came out").trim();
        bail!("ffmpeg could not take the {} frame of {}: {why}", at.suffix(), video.display());
    }
    std::fs::rename(&part, out).with_context(|| format!("saving {}", out.display()))?;
    Ok(())
}

/// `3.04` for a time in messages.
fn fmt_secs(s: f32) -> String {
    let text = format!("{s:.3}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn file_label(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}


/// The facts of `ffmpeg -i` output: `Duration: 00:00:11.75`, the first `Video:` stream's `WxH` and
/// `N fps`, and a 90-degree `displaymatrix` rotation (portrait phone videos).
pub fn parse_probe(log: &str) -> Option<VideoInfo> {
    static RES: OnceLock<Option<(Regex, Regex, Regex)>> = OnceLock::new();
    let (duration, size, fps) = RES
        .get_or_init(|| {
            Some((
                Regex::new(r"Duration:\s*(\d+):(\d{2}):(\d{2}(?:\.\d+)?)").ok()?,
                Regex::new(r"Stream #[^\n]*?Video:[^\n]*?[ ,](\d{2,5})x(\d{2,5})\b").ok()?,
                Regex::new(r"Stream #[^\n]*?Video:[^\n]*?,\s*(\d+(?:\.\d+)?)\s*fps").ok()?,
            ))
        })
        .as_ref()?;
    let d = duration.captures(log)?;
    let h: f32 = d.get(1)?.as_str().parse().ok()?;
    let m: f32 = d.get(2)?.as_str().parse().ok()?;
    let s: f32 = d.get(3)?.as_str().parse().ok()?;
    let length_s = h * 3600.0 + m * 60.0 + s;
    let c = size.captures(log)?;
    let (mut width, mut height): (u32, u32) = (c.get(1)?.as_str().parse().ok()?, c.get(2)?.as_str().parse().ok()?);
    let fps = fps.captures(log).and_then(|c| c.get(1)?.as_str().parse().ok()).unwrap_or(0.0);
    let lower = log.to_ascii_lowercase();
    if lower.contains("rotation of -90") || lower.contains("rotation of 90") || lower.contains("rotation of 270") {
        std::mem::swap(&mut width, &mut height);
    }
    (length_s > 0.0).then_some(VideoInfo { length_s, fps, width, height })
}

/// Cut times of `video` (the first frame of each new shot, in seconds): every frame decoded small
/// by ffmpeg goes through a [`CutFinder`] of `threshold` (0.05-0.95, [`DEFAULT_THRESHOLD`]).
pub fn detect_cuts(ffmpeg: &Path, video: &Path, threshold: f32) -> anyhow::Result<Vec<f32>> {
    use std::io::Read;
    let info = probe(ffmpeg, video)?;
    let (w, h) = match (info.width, info.height) {
        (w, h) if w == h || w == 0 || h == 0 => (40, 40),
        _ if info.portrait() => (32, 48),
        _ => (48, 32),
    };
    let filter = format!("scale={w}:{h}:flags=area,format=rgb24");
    let mut child = hidden(ffmpeg)
        .args(["-hide_banner", "-nostats", "-loglevel", "error", "-i"])
        .arg(video)
        .args(["-an", "-sn", "-vf", &filter, "-f", "rawvideo", "-"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .with_context(|| format!("starting ffmpeg ({})", ffmpeg.display()))?;
    // Its log is read on the side: a full stderr pipe would stop ffmpeg.
    let log = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    let mut finder = CutFinder::new(threshold / DEFAULT_THRESHOLD);
    if let Some(mut out) = child.stdout.take() {
        let mut frame = vec![0u8; (w * h * 3) as usize];
        loop {
            match out.read_exact(&mut frame) {
                Ok(()) => finder.push(&frame),
                Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(e) => {
                    let _ = child.kill();
                    return Err(e).context("reading ffmpeg's frames");
                }
            }
        }
    }
    let status = child.wait().context("waiting for ffmpeg")?;
    let log = log.and_then(|t| t.join().ok()).unwrap_or_default();
    if !status.success() {
        bail!("ffmpeg could not find the cuts of {}: {}", video.display(), last_line(&log));
    }
    let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
    Ok(finder.finish(fps).into_iter().map(|i| i as f32 / fps).collect())
}

/// Frames looked at on each side of a cut: a flash or a one-frame glitch is over within them.
const CUT_SIDE: usize = 4;
/// Frames on each side whose frame-to-frame change is the shot's own motion.
const CUT_AROUND: usize = 15;
/// At [`DEFAULT_THRESHOLD`]: the least change (mean step of a colour level, 0-255, with each
/// frame's brightness mostly taken out) from every frame before a cut to every frame after it ...
const CUT_CHANGE: f32 = 20.0;
/// ... and how many times the motion around it (plus one level) that change must be.
const CUT_OVER_MOTION: f32 = 4.0;
/// The share of each frame's brightness kept (none: a cut from black to white was lost; all:
/// light flashes became cuts again). The same cuts as none on the video it was measured on.
const CUT_BRIGHTNESS: f32 = 0.25;

/// Finds the cuts of a video from its frames, decoded small (RGB), one by one.
///
/// A frame starts a new shot when no frame of the few before it looks like any frame of the few
/// after it, by far more than the shot's own motion changes it, with most of each frame's
/// brightness taken out ([`CUT_BRIGHTNESS`] kept). Measured on a 3.5-minute music-video edit
/// (6,443 frames, checked by eye), ffmpeg's scene score at 0.3 put cuts on light flashes inside
/// shots, took the flash a few frames before a cut for the cut (that shot began with frames of
/// the one before) and missed cuts between alike shots and cross-fades: with the brightness
/// mostly out a light flash hardly changes the picture, and the picture before a white flash
/// comes back after it. Of two cuts closer than [`MIN_SHOT_S`] the stronger one stays.
pub struct CutFinder {
    change: f32,
    over_motion: f32,
    /// The last frames (up to `2 * CUT_SIDE + 1`), brightness mostly taken out; the last is
    /// frame `count - 1`.
    recent: std::collections::VecDeque<Vec<f32>>,
    /// The change from each frame's frame before to it (0 for the first).
    steps: Vec<f32>,
    /// Frames that changed enough from the one before, with the least change across them.
    across: Vec<(usize, f32)>,
    count: usize,
}

impl CutFinder {
    /// `sensitivity`: 1 for [`DEFAULT_THRESHOLD`]; lower finds more cuts.
    pub fn new(sensitivity: f32) -> Self {
        let s = if sensitivity.is_finite() { sensitivity.clamp(0.1, 4.0) } else { 1.0 };
        CutFinder {
            change: CUT_CHANGE * s,
            over_motion: CUT_OVER_MOTION * s,
            recent: Default::default(),
            steps: Vec::new(),
            across: Vec::new(),
            count: 0,
        }
    }

    /// The next frame (all frames the same size).
    pub fn push(&mut self, pixels: &[u8]) {
        let mean = pixels.iter().map(|&p| p as f32).sum::<f32>() / pixels.len().max(1) as f32;
        // A quarter of the brightness stays: a cut from black to white still counts.
        let frame: Vec<f32> = pixels.iter().map(|&p| p as f32 - (1.0 - CUT_BRIGHTNESS) * mean).collect();
        let step = self.recent.back().map_or(0.0, |last| level_change(last, &frame));
        self.steps.push(step);
        self.recent.push_back(frame);
        if self.recent.len() > 2 * CUT_SIDE + 1 {
            self.recent.pop_front();
        }
        self.count += 1;
        // The frame CUT_SIDE back has its frames after it now.
        if let Some(i) = self.count.checked_sub(CUT_SIDE + 1) {
            self.look_across(i);
        }
    }

    /// The least change from the frames before `i` to `i` and the frames after it, when `i`
    /// changed enough from the frame before.
    fn look_across(&mut self, i: usize) {
        if i == 0 || self.steps[i] < self.change {
            return;
        }
        let first = self.count - self.recent.len();
        let before = i.saturating_sub(CUT_SIDE).max(first)..i;
        let after = i..(i + CUT_SIDE + 1).min(self.count);
        let mut least = f32::INFINITY;
        for a in before {
            for b in after.clone() {
                least = least.min(level_change(&self.recent[a - first], &self.recent[b - first]));
            }
        }
        self.across.push((i, least));
    }

    /// The cuts: the first frame of each new shot, in order (`fps`: for [`MIN_SHOT_S`]).
    pub fn finish(mut self, fps: f32) -> Vec<usize> {
        for i in self.count.saturating_sub(CUT_SIDE)..self.count {
            self.look_across(i);
        }
        let gap = ((MIN_SHOT_S * fps).round() as usize).max(1);
        let mut cuts: Vec<(usize, f32)> = Vec::new();
        for &(i, least) in &self.across {
            let mut motion: Vec<f32> = (i.saturating_sub(CUT_AROUND).max(1)..(i + CUT_AROUND + 1).min(self.count))
                .filter(|j| j.abs_diff(i) > 2)
                .map(|j| self.steps[j])
                .collect();
            motion.sort_by(f32::total_cmp);
            let half = motion.len() / 2;
            let motion = match motion.len() {
                0 => 0.0,
                n if n % 2 == 0 => (motion[half - 1] + motion[half]) / 2.0,
                _ => motion[half],
            };
            if least < self.change || least < self.over_motion * (motion + 1.0) {
                continue;
            }
            match cuts.last_mut() {
                Some(last) if i - last.0 < gap => {
                    if least > last.1 {
                        *last = (i, least);
                    }
                }
                _ => cuts.push((i, least)),
            }
        }
        cuts.into_iter().map(|(i, _)| i).collect()
    }
}

/// The mean step of a colour level between two frames (most of the brightness taken out).
fn level_change(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / a.len().max(1) as f32
}

fn last_line(log: &str) -> &str {
    log.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("no message")
}

/// Run ffmpeg on `video` from `seek` seconds with the video filter `filter`, writing the first
/// output picture as JPEG to `out`.
fn picture(ffmpeg: &Path, video: &Path, seek: f32, filter: &str, out: &Path) -> anyhow::Result<()> {
    pictures(ffmpeg, video, seek, filter, 1, out.as_os_str(), out)
}

/// Like [`picture`] for `count` pictures written to `pattern` (`...-%d.jpg`); `first` is the
/// first of them (checked after the run).
fn pictures(
    ffmpeg: &Path,
    video: &Path,
    seek: f32,
    filter: &str,
    count: usize,
    pattern: &std::ffi::OsStr,
    out: &Path,
) -> anyhow::Result<()> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let seek = format!("{:.3}", seek.max(0.0));
    let count = count.to_string();
    let args: [&std::ffi::OsStr; 18] = [
        "-hide_banner".as_ref(),
        "-loglevel".as_ref(),
        "error".as_ref(),
        "-ss".as_ref(),
        seek.as_ref(),
        "-i".as_ref(),
        video.as_os_str(),
        "-an".as_ref(),
        "-vf".as_ref(),
        filter.as_ref(),
        "-fps_mode".as_ref(),
        "vfr".as_ref(),
        "-frames:v".as_ref(),
        count.as_ref(),
        "-q:v".as_ref(),
        "3".as_ref(),
        "-y".as_ref(),
        pattern,
    ];
    let (ok, log) = run_ffmpeg(ffmpeg, &args)?;
    if !ok || !out.is_file() {
        bail!("ffmpeg could not take the frames at {seek} s of {}: {}", video.display(), last_line(&log));
    }
    Ok(())
}

/// The times of a shot's frames in a still: three for a shot of 0.6 s or more, else its middle.
pub fn strip_times(start: f32, end: f32) -> Vec<f32> {
    let len = (end - start).max(0.0);
    if len < 0.6 {
        vec![start + len / 2.0]
    } else {
        [0.15, 0.5, 0.85].iter().map(|f| start + len * f).collect()
    }
}

/// The times of a shot's framing frames: its start, middle and end (10%, 50%, 90%: the strip's
/// 15% and 85% missed the start of a fast pull-back), or its middle for a shot under 0.6 s.
pub fn framing_times(start: f32, end: f32) -> Vec<f32> {
    let len = (end - start).max(0.0);
    if len < 0.6 {
        vec![start + len / 2.0]
    } else {
        [0.1, 0.5, 0.9].iter().map(|f| start + len * f).collect()
    }
}

/// The frame numbers of `times` from a shot's `start` (ffmpeg's `n` after seeking there), each
/// before the video's last frame, without repeats.
fn frame_numbers(info: &VideoInfo, start: f32, times: &[f32]) -> Vec<u64> {
    let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
    let last = ((info.length_s - start) * fps).floor().max(0.0) as u64;
    let mut numbers: Vec<u64> =
        times.iter().map(|t| (((t - start) * fps).round() as u64).min(last.saturating_sub(1))).collect();
    numbers.dedup();
    numbers
}

/// `select='eq(n,a)+eq(n,b)'` of frame numbers.
fn select_filter(numbers: &[u64]) -> String {
    let select: Vec<String> = numbers.iter().map(|n| format!("eq(n,{n})")).collect();
    format!("select='{}'", select.join("+"))
}

/// The framing frames that belong to a shot still (`shot-01-0-3036.jpg` ->
/// `shot-01-0-3036-1.jpg`, `-2`, `-3`), the ones that exist, in time order.
pub fn frames_of(strip: &Path) -> Vec<PathBuf> {
    let Some(stem) = strip.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
        return Vec::new();
    };
    (1..=3).map(|i| strip.with_file_name(format!("{stem}-{i}.jpg"))).take_while(|p| p.is_file()).collect()
}

/// The 1024 px middle frame of a shot still (`shot-01-0-3036.jpg` -> `shot-01-0-3036-m.jpg`),
/// when it exists.
pub fn middle_frame_of(strip: &Path) -> Option<PathBuf> {
    let stem = strip.file_stem()?.to_string_lossy().into_owned();
    Some(strip.with_file_name(format!("{stem}-m.jpg"))).filter(|p| p.is_file())
}

/// A shot's framing frames for Bonsai (see [`framing_times`]), each on its own, the longest side
/// [`FRAMING_FRAME_SIDE`], next to the shot's still `strip` (named as [`frames_of`] finds them) -
/// one ffmpeg run.
pub fn shot_frames(
    ffmpeg: &Path,
    video: &Path,
    info: &VideoInfo,
    start: f32,
    end: f32,
    strip: &Path,
) -> anyhow::Result<()> {
    let numbers = frame_numbers(info, start, &framing_times(start, end));
    let scale = match info.portrait() {
        true => format!("-2:{FRAMING_FRAME_SIDE}"),
        false => format!("{FRAMING_FRAME_SIDE}:-2"),
    };
    let stem = strip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let pattern = strip.with_file_name(format!("{stem}-%d.jpg"));
    let first = strip.with_file_name(format!("{stem}-1.jpg"));
    let filter = format!("{},scale={scale}", select_filter(&numbers));
    pictures(ffmpeg, video, start, &filter, numbers.len(), pattern.as_os_str(), &first)
}

/// One still of a shot for Bonsai: its frames in time order, side by side (portrait) or stacked
/// (landscape) on white, written as JPEG to `out` - one ffmpeg run (`select` the frames by number
/// from the shot's start, `tile` them).
pub fn shot_strip(
    ffmpeg: &Path,
    video: &Path,
    info: &VideoInfo,
    start: f32,
    end: f32,
    out: &Path,
) -> anyhow::Result<()> {
    let numbers = frame_numbers(info, start, &strip_times(start, end));
    let (scale, tile) = match info.portrait() {
        true => (format!("-2:{STRIP_FRAME_HEIGHT}"), format!("{}x1", numbers.len())),
        false => (format!("{STRIP_FRAME_WIDTH}:-2"), format!("1x{}", numbers.len())),
    };
    let filter = format!("{},scale={scale},tile={tile}:padding={STRIP_GAP}:color=white", select_filter(&numbers));
    picture(ffmpeg, video, start, &filter, out)
}

/// The times of a shot's frames on a grid of `per`: spread evenly, each in the middle of its
/// part of the shot (6 frames of a 6 s shot: 0.5, 1.5 ... 5.5 s), or its middle for a shot
/// under 0.6 s.
pub fn grid_times(start: f32, end: f32, per: usize) -> Vec<f32> {
    let len = (end - start).max(0.0);
    if len < 0.6 || per <= 1 {
        vec![start + len / 2.0]
    } else {
        (0..per).map(|i| start + len * (i as f32 + 0.5) / per as f32).collect()
    }
}

/// A shot's grid of `per` frames ([`grid_times`]), each with its time from the video's start in
/// its top-left corner, laid out as the Describe page's sheets
/// ([`crate::video_describe::make_sheet`]: 6 as 3 across for a portrait video, 2 for a landscape
/// one, 9 and 12 three across), the longest side 1024 px, written as JPEG to `out`. The frames are
/// taken by one ffmpeg run next to `out` and deleted once the grid is made.
pub fn shot_grid(
    ffmpeg: &Path,
    video: &Path,
    info: &VideoInfo,
    start: f32,
    end: f32,
    per: usize,
    out: &Path,
) -> anyhow::Result<()> {
    let numbers = frame_numbers(info, start, &grid_times(start, end, per));
    let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
    let scale = match info.portrait() {
        true => format!("-2:{GRID_FRAME_SIDE}"),
        false => format!("{GRID_FRAME_SIDE}:-2"),
    };
    let stem = out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let frame = |i: usize| out.with_file_name(format!("{stem}-{i}.jpg"));
    let pattern = out.with_file_name(format!("{stem}-%d.jpg"));
    let filter = format!("{},scale={scale}", select_filter(&numbers));
    pictures(ffmpeg, video, start, &filter, numbers.len(), pattern.as_os_str(), &frame(1))?;
    let (frames, times): (Vec<PathBuf>, Vec<f32>) = numbers
        .iter()
        .enumerate()
        .map(|(i, &n)| (frame(i + 1), start + n as f32 / fps))
        .filter(|(p, _)| p.is_file())
        .unzip();
    let made = crate::video_describe::make_sheet(&frames, &times, per, out);
    for frame in &frames {
        let _ = std::fs::remove_file(frame);
    }
    made
}

/// A grid of `per` frames for every shot of `scan` ([`shot_grid`]), beside its stills
/// (`shot-01-0-3036.jpg` -> `shot-01-0-3036-g6.jpg`); grids that exist are reused. [`STRIP_FRAMES`]
/// or fewer: the stills themselves.
pub fn shot_grids(ffmpeg: &Path, scan: &VideoScan, per: usize) -> anyhow::Result<Vec<PathBuf>> {
    if per <= STRIP_FRAMES {
        return Ok(scan.strips.clone());
    }
    let mut grids = Vec::with_capacity(scan.strips.len());
    for (i, strip) in scan.strips.iter().enumerate() {
        let start = scan.starts.get(i).copied().unwrap_or(0.0);
        let end = scan.starts.get(i + 1).copied().unwrap_or(scan.info.length_s);
        let stem = strip.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let out = strip.with_file_name(format!("{stem}-g{per}.jpg"));
        if !out.is_file() {
            shot_grid(ffmpeg, &scan.video, &scan.info, start, end, per, &out)?;
        }
        grids.push(out);
    }
    Ok(grids)
}

/// The shot stills and frames of a video live in `config_dir()\video_frames\<key>`, the key from
/// the file's path, size and time (a changed file gets new stills).
pub fn frames_dir(video: &Path) -> PathBuf {
    let meta = std::fs::metadata(video).ok();
    let len = meta.as_ref().map_or(0, |m| m.len());
    let modified = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    let full = std::fs::canonicalize(video).unwrap_or_else(|_| video.to_path_buf());
    let digest = Sha256::digest(format!("{}|{len}|{modified}", full.display()).as_bytes());
    let key: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    crate::config::config_dir().join(FRAMES_DIR).join(key)
}

/// A scanned video: its facts, shot starts and one still per shot for Bonsai.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct VideoScan {
    pub video: PathBuf,
    pub info: VideoInfo,
    /// Shot starts (the first is 0).
    pub starts: Vec<f32>,
    /// One still per shot ([`shot_strip`]), in shot order (its framing frames are next to it:
    /// [`frames_of`]).
    pub strips: Vec<PathBuf>,
    /// A grid of more frames per shot ([`shot_grids`]), when asked for (Chat): one per strip.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grids: Vec<PathBuf>,
    /// A frame of the person (the middle of the longest shot), for Recreate.
    pub person_frame: Option<PathBuf>,
    /// What ComfyUI saved in the video when it is a render ([`render_info`]): its prompt and the
    /// files it read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub render: Option<RenderInfo>,
}

/// Find the shots of `video` (ffmpeg's cut times, or `starts` when given) and make their stills
/// in `dir` ([`frames_dir`] by default). Stills that already exist are reused.
pub fn scan(
    ffmpeg: &Path,
    video: &Path,
    starts: Option<&[f32]>,
    threshold: f32,
    dir: Option<&Path>,
) -> anyhow::Result<VideoScan> {
    let info = probe(ffmpeg, video)?;
    let starts = match starts {
        Some(given) => shot_starts(given, info.length_s),
        None => shot_starts(&detect_cuts(ffmpeg, video, threshold)?, info.length_s),
    };
    let dir = dir.map_or_else(|| frames_dir(video), Path::to_path_buf);
    let mut strips = Vec::new();
    let mut longest = (0.0f32, 0.0f32);
    for (i, &start) in starts.iter().enumerate() {
        let end = starts.get(i + 1).copied().unwrap_or(info.length_s);
        if end - start > longest.1 - longest.0 {
            longest = (start, end);
        }
        let out = dir.join(format!("shot-{:02}-{}-{}.jpg", i + 1, ms(start), ms(end)));
        if !out.is_file() {
            shot_strip(ffmpeg, video, &info, start, end, &out)?;
        }
        if frames_of(&out).is_empty() {
            shot_frames(ffmpeg, video, &info, start, end, &out)?;
        }
        if middle_frame_of(&out).is_none() {
            let stem = out.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let middle = out.with_file_name(format!("{stem}-m.jpg"));
            let scale = match info.portrait() {
                true => format!("-2:{MIDDLE_FRAME_SIDE}"),
                false => format!("{MIDDLE_FRAME_SIDE}:-2"),
            };
            picture(ffmpeg, video, (start + end) / 2.0, &format!("scale={scale}"), &middle)?;
        }
        strips.push(out);
    }
    let middle = (longest.0 + longest.1) / 2.0;
    let person = dir.join(format!("person-{}.jpg", ms(middle)));
    if !person.is_file() {
        let scale = if info.portrait() { format!("-2:{PERSON_FRAME_SIDE}") } else { format!("{PERSON_FRAME_SIDE}:-2") };
        picture(ffmpeg, video, middle, &format!("scale={scale}"), &person)?;
    }
    let render = render_info(ffmpeg, video).ok().filter(RenderInfo::is_render);
    Ok(VideoScan {
        video: video.to_path_buf(),
        info,
        starts,
        strips,
        grids: Vec::new(),
        person_frame: Some(person),
        render,
    })
}

/// What ComfyUI saved in a render's metadata: the prompt text it was made from and the files it
/// read (Load Image's picture, Load Video's motion video), when the workflow had them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RenderInfo {
    pub prompt: Option<String>,
    /// The first picture (Load Image), and every picture the render read, in the workflow's order.
    pub picture: Option<String>,
    pub pictures: Vec<String>,
    pub video: Option<String>,
    pub seed: Option<u64>,
}

impl RenderInfo {
    /// ComfyUI saved a prompt or an input file in it: the video is a render.
    pub fn is_render(&self) -> bool {
        self.prompt.is_some() || self.picture.is_some() || !self.pictures.is_empty() || self.video.is_some()
    }

    /// Its pictures (the first one first, each once), as named in the workflow.
    pub fn all_pictures(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for name in self.picture.iter().chain(&self.pictures) {
            if !out.contains(&name.as_str()) {
                out.push(name);
            }
        }
        out
    }
}

/// A render's inputs as lines to copy: the render, its seed, each picture and the motion video
/// (full paths when found in ComfyUI's input folder, else the names it saved).
pub fn render_inputs_text(render: &Path, info: &RenderInfo) -> String {
    let at = |name: &str| {
        render_input(render, name).map_or_else(|| format!("{name} (not found)"), |p| p.display().to_string())
    };
    let mut lines = vec![format!("Render: {}", render.display())];
    if let Some(seed) = info.seed {
        lines.push(format!("Seed: {seed}"));
    }
    for (i, picture) in info.all_pictures().into_iter().enumerate() {
        lines.push(format!("Picture {}: {}", i + 1, at(picture)));
    }
    if let Some(motion) = &info.video {
        lines.push(format!("Motion video: {}", at(motion)));
    }
    lines.join("\n")
}

/// A file a render read (a name in ComfyUI's input folder, or a full path): where it is now.
pub fn render_input(render: &Path, name: &str) -> Option<PathBuf> {
    let direct = PathBuf::from(name);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct);
    }
    comfy_input_file(render, name)
}

/// Read a render's [`RenderInfo`] with ffmpeg (`-f ffmetadata`).
pub fn render_info(ffmpeg: &Path, video: &Path) -> anyhow::Result<RenderInfo> {
    let out = hidden(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(video)
        .args(["-f", "ffmetadata", "-"])
        .output()
        .with_context(|| format!("starting ffmpeg ({})", ffmpeg.display()))?;
    if !out.status.success() {
        bail!("ffmpeg could not read {}: {}", video.display(), last_line(&String::from_utf8_lossy(&out.stderr)));
    }
    Ok(parse_render_info(&String::from_utf8_lossy(&out.stdout)))
}

/// The `key=value` fields of an ffmetadata dump ('=', ';', '#', '\' and newlines escaped with '\').
fn ffmetadata_fields(text: &str) -> Vec<(String, String)> {
    let body = text.strip_prefix(";FFMETADATA1").unwrap_or(text);
    let (mut fields, mut key, mut value, mut in_value) = (Vec::new(), String::new(), String::new(), false);
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                if let Some(next) = chars.next() {
                    if in_value {
                        value.push(next)
                    } else {
                        key.push(next)
                    }
                }
            }
            '=' if !in_value => in_value = true,
            '\n' => {
                if !key.trim().is_empty() {
                    fields.push((std::mem::take(&mut key).trim().to_string(), std::mem::take(&mut value)));
                }
                key.clear();
                value.clear();
                in_value = false;
            }
            c if in_value => value.push(c),
            c => key.push(c),
        }
    }
    if !key.trim().is_empty() {
        fields.push((key.trim().to_string(), value));
    }
    fields
}

/// [`RenderInfo`] from an ffmetadata dump: ComfyUI's `prompt` field is the API workflow as JSON;
/// the prompt text is the longest string input that starts with `subject_definitions`, the picture
/// and video are the inputs of Load Image / Load Video nodes.
pub fn parse_render_info(text: &str) -> RenderInfo {
    let mut info = RenderInfo::default();
    static NAN: OnceLock<Option<Regex>> = OnceLock::new();
    let Some((_, json)) = ffmetadata_fields(text).into_iter().find(|(k, _)| k == "prompt") else { return info };
    // Python writes NaN and Infinity, which JSON has not ("is_changed": [NaN]).
    let json = match NAN.get_or_init(|| Regex::new(r"([\[,:]\s*)-?(?:NaN|Infinity)\b").ok()).as_ref() {
        Some(re) => re.replace_all(&json, "${1}null").into_owned(),
        None => json,
    };
    let Ok(serde_json::Value::Object(nodes)) = serde_json::from_str::<serde_json::Value>(&json) else { return info };
    // In the workflow's order (node ids, `1083:1025` inside a subgraph), so Picture 1 comes first.
    let id_key = |id: &str| id.split(':').map(|p| p.parse::<u64>().unwrap_or(u64::MAX)).collect::<Vec<_>>();
    let mut ordered: Vec<(&String, &serde_json::Value)> = nodes.iter().collect();
    ordered.sort_by_key(|(id, _)| id_key(id));
    for (_, node) in ordered {
        let class = node.get("class_type").and_then(|c| c.as_str()).unwrap_or("");
        let Some(inputs) = node.get("inputs").and_then(|i| i.as_object()) else { continue };
        for value in inputs.values().filter_map(|v| v.as_str()) {
            let t = value.trim_start();
            let is_prompt = t.starts_with("subject_definitions");
            if is_prompt && info.prompt.as_ref().is_none_or(|p| p.len() < value.len()) {
                info.prompt = Some(value.trim().to_string());
            }
        }
        let text_of = |key: &str| inputs.get(key).and_then(|v| v.as_str()).map(str::to_string);
        match class {
            "LoadImage" => {
                if let Some(image) = text_of("image").filter(|i| !info.pictures.contains(i)) {
                    info.picture.get_or_insert_with(|| image.clone());
                    info.pictures.push(image);
                }
            }
            "LoadVideo" | "VHS_LoadVideo" => {
                info.video = info.video.take().or_else(|| text_of("file").or_else(|| text_of("video")))
            }
            c if c.starts_with("KSampler") => {
                info.seed =
                    info.seed.or_else(|| inputs.get("seed").or(inputs.get("noise_seed")).and_then(|v| v.as_u64()))
            }
            _ => {}
        }
    }
    info
}

/// A file ComfyUI read from its input folder, found from a render in its output folder: the
/// `input` folder next to the `output` folder above `render`.
pub fn comfy_input_file(render: &Path, name: &str) -> Option<PathBuf> {
    let output = render.ancestors().find(|a| a.file_name().is_some_and(|n| n.eq_ignore_ascii_case("output")))?;
    Some(output.parent()?.join("input").join(name)).filter(|p| p.is_file())
}

/// A video decoded into small frames for a player: `count` JPEGs `f00001.jpg`... in `dir`.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayFrames {
    pub dir: PathBuf,
    pub count: usize,
    pub fps: f32,
    pub length_s: f32,
}

impl PlayFrames {
    /// Frame `i` (0-based).
    pub fn frame(&self, i: usize) -> PathBuf {
        self.dir.join(format!("f{:05}.jpg", i.min(self.count.saturating_sub(1)) + 1))
    }

    /// The frame shown at `seconds`.
    pub fn index_at(&self, seconds: f32) -> usize {
        ((seconds.max(0.0) * self.fps).floor() as usize).min(self.count.saturating_sub(1))
    }
}

/// Decode `video` into JPEG frames `height` px high, once ([`frames_dir`]`\play-<height>`; a
/// finished folder has `done.txt` and is reused).
pub fn playback_frames(ffmpeg: &Path, video: &Path, height: u32) -> anyhow::Result<PlayFrames> {
    let dir = frames_dir(video).join(format!("play-{height}"));
    let done = dir.join("done.txt");
    let info = probe(ffmpeg, video)?;
    let count_in = |dir: &Path| {
        std::fs::read_dir(dir).map_or(0, |d| {
            d.filter_map(Result::ok).filter(|e| e.file_name().to_string_lossy().ends_with(".jpg")).count()
        })
    };
    if !done.is_file() {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let pattern = dir.join("f%05d.jpg");
        let filter = format!("scale=-2:{height}");
        let args: [&std::ffi::OsStr; 11] = [
            "-hide_banner".as_ref(),
            "-loglevel".as_ref(),
            "error".as_ref(),
            "-i".as_ref(),
            video.as_os_str(),
            "-vf".as_ref(),
            filter.as_ref(),
            "-q:v".as_ref(),
            "5".as_ref(),
            "-y".as_ref(),
            pattern.as_os_str(),
        ];
        let (ok, log) = run_ffmpeg(ffmpeg, &args)?;
        if !ok {
            bail!("ffmpeg could not decode {}: {}", video.display(), last_line(&log));
        }
        std::fs::write(&done, format!("{}\n", count_in(&dir)))
            .with_context(|| format!("writing {}", done.display()))?;
    }
    let count = count_in(&dir);
    if count == 0 {
        bail!("ffmpeg made no frames of {}", video.display());
    }
    let fps = if info.fps > 0.0 { info.fps } else { 24.0 };
    Ok(PlayFrames { dir, count, fps, length_s: info.length_s.max(count as f32 / fps) })
}

/// An mp4 of `count` decoded frames from frame `first` (0-based) at the video's rate `slow` times
/// slower (every frame held longer, none made up), for llama-server's video input: H.264
/// (yuv420p), else MPEG-4 when this ffmpeg has no libx264.
pub fn encode_clip(
    ffmpeg: &Path,
    frames: &PlayFrames,
    first: usize,
    count: usize,
    slow: u32,
    out: &Path,
) -> anyhow::Result<()> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let rate = format!("{}", frames.fps / slow.max(1) as f32);
    let start = format!("{}", first + 1);
    let n = format!("{}", count.max(1));
    let pattern = frames.dir.join("f%05d.jpg");
    let mut last = String::new();
    for codec in [&["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"][..], &["-c:v", "mpeg4", "-q:v", "3"][..]] {
        let head = ["-hide_banner", "-loglevel", "error", "-framerate", &rate, "-start_number", &start, "-i"];
        let tail = ["-frames:v", n.as_str(), "-an", "-pix_fmt", "yuv420p"];
        let mut args: Vec<&std::ffi::OsStr> = head.iter().map(std::ffi::OsStr::new).collect();
        args.push(pattern.as_os_str());
        args.extend(tail.iter().chain(codec).map(std::ffi::OsStr::new));
        args.extend(["-y".as_ref(), out.as_os_str()]);
        let (ok, log) = run_ffmpeg(ffmpeg, &args)?;
        if ok && out.is_file() {
            return Ok(());
        }
        last = last_line(&log).to_string();
    }
    let _ = std::fs::remove_file(out);
    bail!("ffmpeg could not make the clip {}: {last}", out.display())
}

/// The shots of a scan that start inside a clip of `real_s` seconds (as
/// [`RefVideo::shots_within`]), each as (start, end, still).
pub fn stills_within(scan: &VideoScan, real_s: f32) -> Vec<(f32, f32, PathBuf)> {
    let n = scan.starts.iter().take_while(|s| **s < real_s - 0.05).count().max(scan.starts.len().min(1));
    (0..n.min(scan.strips.len()))
        .map(|i| {
            let end = scan.starts.get(i + 1).copied().unwrap_or(scan.info.length_s);
            (scan.starts[i], end, scan.strips[i].clone())
        })
        .collect()
}

/// What a shot still shown to Bonsai is (a fix that looks at the video): `<Video 1>` shot `n` with
/// its times and frames and, unless the video is a recreation, that the person in it is someone
/// else - only the framing and movement count.
pub fn still_label(role: VideoRole, n: usize, start: f32, end: f32) -> String {
    let who = match role {
        VideoRole::Recreate => "",
        VideoRole::Motion | VideoRole::Camera => {
            " The person in it is someone else: only the framing, camera, pose and movement count, never their \
             looks, clothes or place."
        }
    };
    format!(
        "<Video 1> shot {n} ({} to {}): frames of the shot from its start, middle and end, in time order.{who}",
        crate::lengths::shot_timestamp(start),
        crate::lengths::shot_timestamp(end)
    )
}

fn ms(seconds: f32) -> u64 {
    (seconds.max(0.0) * 1000.0).round() as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_parse_and_map_to_describe_roles() {
        for &role in VideoRole::all() {
            assert_eq!(role.id().parse::<VideoRole>().expect("id"), role);
            assert!(!role.describe_role().allowed_in(crate::gen::Mode::R2v), "{role}: not a picture role");
        }
        assert_eq!("same person".parse::<VideoRole>().expect("word"), VideoRole::Recreate);
        assert_eq!("Camera_only".parse::<VideoRole>().expect("word"), VideoRole::Camera);
        assert!("dance".parse::<VideoRole>().is_err());
        assert!(VideoRole::Motion.gives_action() && !VideoRole::Camera.gives_action());
    }

    #[test]
    fn ffmpeg_logs_are_parsed() {
        let log = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'clip.mp4':\n  Duration: 00:00:11.75, start: 0.000000, \
                   bitrate: 11708 kb/s\n  Stream #0:0[0x1](und): Video: h264 (Main) (avc1 / 0x31637661), \
                   yuv420p(progressive), 896x1344 [SAR 1:1 DAR 2:3], 11416 kb/s, 29.97 fps, 29.97 tbr, 29970 tbn \
                   (default)\n  Stream #0:1[0x2](und): Audio: aac (LC), 48000 Hz, stereo";
        let info = parse_probe(log).expect("parsed");
        assert!((info.length_s - 11.75).abs() < 1e-4);
        assert!((info.fps - 29.97).abs() < 1e-4);
        assert_eq!((info.width, info.height), (896, 1344));
        assert!(info.portrait());
        let rotated =
            log.replace("(default)", "(default)\n    Side data:\n      displaymatrix: rotation of -90.00 degrees");
        let info = parse_probe(&rotated).expect("rotated");
        assert_eq!((info.width, info.height), (1344, 896));
        assert!(parse_probe("not a video").is_none());
    }

    /// Frames of 8x8 RGB: a pattern seeded by `shot`, moved `motion` levels at frame `n` (a shot's
    /// own motion).
    fn cut_frame(shot: u32, n: u32, motion: u32) -> Vec<u8> {
        (0..8 * 8 * 3u32)
            .map(|p| {
                let base = (p * 37 + shot * 101) % 160 + 40;
                let wave = ((p + n) % 7) * motion / 6;
                (base + wave).min(255) as u8
            })
            .collect()
    }

    fn cuts_of(frames: &[Vec<u8>]) -> Vec<usize> {
        let mut finder = CutFinder::new(1.0);
        for f in frames {
            finder.push(f);
        }
        finder.finish(30.0)
    }

    #[test]
    fn cuts_are_found_and_flashes_are_not() {
        let shot = |s: u32, len: u32, motion: u32| (0..len).map(move |n| cut_frame(s, n, motion));
        // Two shots, a hard cut at frame 40.
        let plain: Vec<Vec<u8>> = shot(1, 40, 6).chain(shot(2, 40, 6)).collect();
        assert_eq!(cuts_of(&plain), vec![40]);
        // A light flash inside a shot (every level up 60) is no cut, nor is a white frame the
        // picture comes back from.
        let mut flashes = plain.clone();
        flashes[15] = flashes[15].iter().map(|&p| p.saturating_add(60)).collect();
        flashes[25] = vec![255; flashes[25].len()];
        flashes[26] = vec![250; flashes[26].len()];
        assert_eq!(cuts_of(&flashes), vec![40]);
        // A flash just before the cut does not take the cut's place (the shot would begin with
        // frames of the one before), nor a white flash just after it.
        let mut near = plain.clone();
        near[34] = vec![255; near[34].len()];
        near[44] = vec![255; near[44].len()];
        assert_eq!(cuts_of(&near), vec![40]);
        // Fast motion is no cut; a cut in it still is.
        let fast: Vec<Vec<u8>> = shot(3, 40, 40).chain(shot(4, 40, 40)).collect();
        assert_eq!(cuts_of(&fast), vec![40]);
        // A cut from black to white (no picture, only brightness).
        let flat: Vec<Vec<u8>> = (0..60).map(|n| vec![if n < 30 { 16 } else { 235 }; 8 * 8 * 3]).collect();
        assert_eq!(cuts_of(&flat), vec![30]);
        // Too short to tell, and empty.
        assert!(cuts_of(&plain[..3]).is_empty());
        assert!(cuts_of(&[]).is_empty());
    }

    #[test]
    fn shot_starts_merge_short_shots() {
        let starts = shot_starts(&[3.03637, 4.604605, 6.37304, 8.041375, 9.80981], 11.75);
        assert_eq!(starts, vec![0.0, 3.03637, 4.604605, 6.37304, 8.041375, 9.80981]);
        // A flash 0.2 s after a cut, a cut at 0.1 s and one 0.3 s before the end are dropped.
        assert_eq!(shot_starts(&[0.1, 3.0, 3.2, 5.8], 6.0), vec![0.0, 3.0]);
        assert_eq!(shot_starts(&[], 5.0), vec![0.0]);
        assert_eq!(parse_starts("3.04, 00:04.600; 6.37s").expect("times"), vec![0.0, 3.04, 4.6, 6.37]);
        assert_eq!(parse_starts("0 2").expect("times"), vec![0.0, 2.0]);
        assert!(parse_starts("soon").is_err());
        let times = strip_times(0.0, 3.0);
        assert_eq!(times.len(), 3);
        for (got, want) in times.iter().zip([0.45, 1.5, 2.55]) {
            assert!((got - want).abs() < 1e-4, "{got} vs {want}");
        }
        assert_eq!(strip_times(2.0, 2.4).len(), 1);
    }

    #[test]
    fn durations_fit_inside_the_video() {
        assert_eq!(suggested_duration(11.75), 11);
        assert!(lengths::real_seconds(11.0) <= 11.75);
        assert_eq!(suggested_duration(6.6), 6);
        assert_eq!(suggested_duration(1.0), 3);
    }

    #[test]
    fn a_renders_prompt_and_inputs_are_read_from_its_metadata() {
        // ffmetadata escapes '\', '=' and newlines; ComfyUI's API workflow is the `prompt` field.
        let dump = r#";FFMETADATA1
major_brand=isom
prompt={"92": {"inputs": {"filename_prefix": "video/x"}, "class_type": "SaveVideo"}, "138": {"inputs": {"value": "subject_definitions:\\n<Subject 1> is the woman\\n\\nsummary:\\nx\=y"}, "class_type": "PrimitiveStringMultiline"}, "1083:1074": {"inputs": {"image": "place.jpg"}, "class_type": "LoadImage"}, "187": {"inputs": {"image": "her.jpg"}, "class_type": "LoadImage"}, "501": {"inputs": {"file": "dance (24fps).mp4"}, "class_type": "LoadVideo"}, "161": {"inputs": {"seed": 42, "model": ["1", 0]}, "class_type": "KSampler", "is_changed": [NaN]}}
encoder=Lavf61
"#;
        let info = parse_render_info(dump);
        assert_eq!(info.prompt.as_deref(), Some("subject_definitions:\n<Subject 1> is the woman\n\nsummary:\nx=y"));
        assert_eq!(info.picture.as_deref(), Some("her.jpg"));
        // Every picture, in the workflow's order (node 187 before the subgraph's 1083:1074).
        assert_eq!(info.pictures, ["her.jpg", "place.jpg"]);
        assert_eq!(info.video.as_deref(), Some("dance (24fps).mp4"));
        assert_eq!(info.seed, Some(42));
        assert_eq!(parse_render_info(";FFMETADATA1\nencoder=x\n"), RenderInfo::default());

        // The motion video is in the input folder next to the output folder.
        let root = std::env::temp_dir().join(format!("bh3-comfy-{}", std::process::id()));
        std::fs::create_dir_all(root.join("output").join("video")).unwrap();
        std::fs::create_dir_all(root.join("input")).unwrap();
        std::fs::write(root.join("input").join("dance.mp4"), b"x").unwrap();
        let render = root.join("output").join("video").join("r.mp4");
        assert_eq!(comfy_input_file(&render, "dance.mp4"), Some(root.join("input").join("dance.mp4")));
        assert_eq!(comfy_input_file(&render, "missing.mp4"), None);

        // Copy inputs: full paths when found, the saved name when not.
        std::fs::write(root.join("input").join("her.jpg"), b"x").unwrap();
        assert!(info.is_render() && !RenderInfo::default().is_render());
        assert_eq!(info.all_pictures(), ["her.jpg", "place.jpg"], "the first picture once");
        let text = render_inputs_text(&render, &info);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], format!("Render: {}", render.display()));
        assert_eq!(lines[1], "Seed: 42");
        assert_eq!(lines[2], format!("Picture 1: {}", root.join("input").join("her.jpg").display()));
        assert_eq!(lines[3], "Picture 2: place.jpg (not found)");
        assert_eq!(lines[4], "Motion video: dance (24fps).mp4 (not found)");
        let absolute = root.join("input").join("dance.mp4");
        assert_eq!(render_input(&render, &absolute.display().to_string()), Some(absolute), "a full path is used");
        let _ = std::fs::remove_dir_all(&root);

        let frames = PlayFrames { dir: PathBuf::from("d"), count: 277, fps: 24.0, length_s: 11.54 };
        assert_eq!((frames.index_at(0.0), frames.index_at(4.605), frames.index_at(99.0)), (0, 110, 276));
        assert_eq!(frames.frame(0), PathBuf::from("d").join("f00001.jpg"));
    }

    #[test]
    fn stills_shown_to_a_fix_are_the_clips_shots_with_their_times() {
        let scan = VideoScan {
            starts: vec![0.0, 3.036, 9.81],
            strips: ["a.jpg", "b.jpg", "c.jpg"].map(PathBuf::from).to_vec(),
            info: VideoInfo { length_s: 11.75, ..VideoInfo::default() },
            ..VideoScan::default()
        };
        // A 9 s clip (real 9.42 s) has the first two shots; the second ends at the third's start.
        let stills = stills_within(&scan, lengths::real_seconds(9.0));
        assert_eq!(stills, vec![(0.0, 3.036, PathBuf::from("a.jpg")), (3.036, 9.81, PathBuf::from("b.jpg"))]);
        assert_eq!(stills_within(&scan, f32::INFINITY).last().map(|s| s.1), Some(11.75));
        assert_eq!(stills_within(&scan, 0.0).len(), 1, "always the first shot");

        let motion = still_label(VideoRole::Motion, 2, 3.036, 4.605);
        assert!(motion.starts_with("<Video 1> shot 2 (00:03.036 to 00:04.605): frames"), "{motion}");
        assert!(motion.contains("someone else"));
        assert!(!still_label(VideoRole::Recreate, 1, 0.0, 3.0).contains("someone else"));
    }

    #[test]
    fn shots_keep_their_texts_and_descriptions_follow_the_user_rule() {
        let mut v = RefVideo::default();
        v.set_starts(&[0.0, 3.04]);
        assert!(v.shots[1].apply("she spins", ""));
        v.set_starts(&[0.0, 3.04, 4.6]);
        assert_eq!(v.shots[1].description, "she spins");
        assert!(v.shots[2].description.is_empty());
        v.shots[1].description.push_str(" twice");
        assert!(!v.shots[1].apply("she turns", ""), "typed text is kept");
        assert!(v.apply_person("a woman", ""));
        v.set_path(PathBuf::from("other.mp4"));
        assert!(v.shots.is_empty() && v.person.is_empty());
        assert_eq!(v.file_name(), "other.mp4");
        let mut long = RefVideo::default();
        long.set_starts(&[0.0, 3.0, 9.0]);
        assert_eq!(long.shots_within(6.58).len(), 2);
        assert_eq!(long.facts().shot_starts, vec![0.0, 3.0, 9.0]);
    }

    /// A real scan of a generated 3-shot clip (red 2 s, blue 1.5 s, a test pattern 2 s). Skipped
    /// without ffmpeg (set `BH3_FFMPEG` to run it).
    #[test]
    fn scan_finds_the_cuts_of_a_generated_clip() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = std::env::temp_dir().join(format!("bh3-video-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let clip = dir.join("three shots.mp4");
        let status = hidden(&ffmpeg)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(["-f", "lavfi", "-i", "color=c=red:s=240x360:d=2:r=24"])
            .args(["-f", "lavfi", "-i", "color=c=blue:s=240x360:d=1.5:r=24"])
            .args(["-f", "lavfi", "-i", "testsrc=s=240x360:d=2:r=24"])
            .args(["-filter_complex", "[0][1][2]concat=n=3:v=1:a=0", "-pix_fmt", "yuv420p", "-y"])
            .arg(&clip)
            .status()
            .expect("ffmpeg runs");
        assert!(status.success(), "made the clip");

        let found = scan(&ffmpeg, &clip, None, DEFAULT_THRESHOLD, Some(&dir.join("frames"))).expect("scan");
        assert!((found.info.length_s - 5.5).abs() < 0.1, "{:?}", found.info);
        assert_eq!((found.info.width, found.info.height), (240, 360));
        assert_eq!(found.starts.len(), 3, "{:?}", found.starts);
        assert!((found.starts[1] - 2.0).abs() < 0.05 && (found.starts[2] - 3.5).abs() < 0.05, "{:?}", found.starts);
        assert_eq!(found.strips.len(), 3);
        let strip = image::open(&found.strips[0]).expect("still").to_rgb8();
        assert!(strip.width() > strip.height(), "portrait frames side by side");
        let red = strip.get_pixel(10, 10);
        assert!(red[0] > 200 && red[2] < 60, "shot 1 is red: {red:?}");
        assert!(found.person_frame.as_ref().is_some_and(|p| p.is_file()));
        // The framing frames: three at 768 px and the middle at 1024 px, each a single frame.
        for strip in &found.strips {
            let frames = frames_of(strip);
            assert_eq!(frames.len(), 3, "{}", strip.display());
            let start = image::open(&frames[0]).expect("frame").to_rgb8();
            assert_eq!((start.width(), start.height()), (512, 768), "portrait, 768 high");
            let middle = middle_frame_of(strip).expect("middle frame");
            assert_eq!(image::open(&middle).expect("middle").to_rgb8().height(), 1024);
        }
        let first_shot = image::open(&frames_of(&found.strips[0])[2]).expect("end of shot 1").to_rgb8();
        assert!(first_shot.get_pixel(10, 10)[0] > 200, "the end frame of shot 1 is still red");
        // Chat's grids: six frames a shot, 3 across for a portrait video, the frames taken removed.
        assert_eq!(shot_grids(&ffmpeg, &found, STRIP_FRAMES).expect("three"), found.strips);
        let grids = shot_grids(&ffmpeg, &found, 6).expect("grids");
        assert_eq!(grids.len(), 3);
        assert!(grids[0].to_string_lossy().ends_with("-g6.jpg"), "{}", grids[0].display());
        let grid = image::open(&grids[1]).expect("grid").to_rgb8();
        let side = grid.width().max(grid.height());
        assert!((1000..=1024).contains(&side), "{}x{}", grid.width(), grid.height());
        let (cell_w, cell_h) = crate::video_describe::cell_size(6, 240, 360);
        let blue = grid.get_pixel(18 + cell_w * 5 / 2, 12 + cell_h * 3 / 2);
        assert!(blue[2] > 200 && blue[0] < 60, "the last frame of shot 2 is blue: {blue:?}");
        let left: Vec<_> = std::fs::read_dir(dir.join("frames")).expect("dir").flatten().map(|e| e.file_name()).collect();
        assert!(!left.iter().any(|n| n.to_string_lossy().contains("-g6-")), "{left:?}");
        assert_eq!(grid_times(0.0, 6.0, 6), vec![0.5, 1.5, 2.5, 3.5, 4.5, 5.5]);
        assert_eq!(grid_times(1.0, 1.4, 9).len(), 1, "a short shot: its middle");
        // Given starts are used as they are; existing stills are reused.
        let again = scan(&ffmpeg, &clip, Some(&[2.0]), DEFAULT_THRESHOLD, Some(&dir.join("frames"))).expect("again");
        assert_eq!(again.starts, vec![0.0, 2.0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frame_names_and_choices() {
        assert_eq!(frame_name(Path::new("D:/clips/dance take 2.mp4"), FrameAt::Last), "dance take 2_last.png");
        assert_eq!(frame_name(Path::new("clip.v2.webm"), FrameAt::First), "clip.v2_first.png");
        assert_eq!(frame_name(Path::new("a.mp4"), FrameAt::Time(3.04)), "a_3.040s.png");
        assert_eq!(frame_name(Path::new("a.mp4"), FrameAt::Number(120)), "a_frame120.png");
        assert_eq!(FrameAt::parse("Last").unwrap(), FrameAt::Last);
        assert_eq!(FrameAt::parse("start").unwrap(), FrameAt::First);
        assert_eq!(FrameAt::parse("3.04s").unwrap(), FrameAt::Time(3.04));
        assert_eq!(FrameAt::parse("01:02.5").unwrap(), FrameAt::Time(62.5));
        assert_eq!(FrameAt::parse("f120").unwrap(), FrameAt::Number(120));
        assert_eq!(FrameAt::parse("#7").unwrap(), FrameAt::Number(7));
        assert_eq!(FrameAt::parse("frame 9").unwrap(), FrameAt::Number(9));
        for bad in ["f0", "fx", "-1", "soon", ""] {
            assert!(FrameAt::parse(bad).is_err(), "{bad}");
        }
    }

    /// Frames of a generated clip: red 1 s, green 1 s, then one blue frame (49 frames at 24 fps),
    /// and the last frame of a clip shorter than the seek-back window. Skipped without ffmpeg.
    #[test]
    fn save_frame_takes_the_chosen_frame() {
        let Some(ffmpeg) = find_ffmpeg(None) else {
            eprintln!("no ffmpeg: skipped");
            return;
        };
        let dir = std::env::temp_dir().join(format!("bh3-frame-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let make = |name: &str, colors: &[(&str, &str)]| {
            let clip = dir.join(name);
            let mut cmd = hidden(&ffmpeg);
            cmd.args(["-hide_banner", "-loglevel", "error"]);
            for (color, d) in colors {
                cmd.args(["-f", "lavfi", "-i", &format!("color=c={color}:s=160x96:d={d}:r=24")]);
            }
            let last = colors.len() - 1;
            let inputs: String = (0..last).map(|i| format!("[{i}]")).collect();
            let graph = format!("[{last}]trim=end_frame=1[e];{inputs}[e]concat=n={}:v=1:a=0", colors.len());
            let status = cmd
                .args(["-filter_complex", &graph, "-pix_fmt", "yuv420p", "-y"])
                .arg(&clip)
                .status()
                .expect("ffmpeg runs");
            assert!(status.success(), "made {name}");
            clip
        };
        let color = |path: &Path| {
            let frame = image::open(path).expect("png").to_rgb8();
            assert_eq!((frame.width(), frame.height()), (160, 96));
            let px = *frame.get_pixel(80, 48);
            match (px[0] > 150, px[1] > 100, px[2] > 150) {
                (true, false, false) => "red",
                (false, true, false) => "green",
                (false, false, true) => "blue",
                _ => panic!("{}: {px:?}", path.display()),
            }
        };
        let clip = make("three colors.mp4", &[("red", "1"), ("green", "1"), ("blue", "1")]);
        let cases = [
            (FrameAt::First, "red"),
            (FrameAt::Last, "blue"),
            (FrameAt::Time(0.99), "red"),
            (FrameAt::Time(1.0), "green"),
            (FrameAt::Time(1.99), "green"),
            (FrameAt::Number(24), "red"),
            (FrameAt::Number(25), "green"),
            (FrameAt::Number(49), "blue"),
        ];
        for (at, want) in cases {
            let out = dir.join("frames").join(frame_name(&clip, at));
            save_frame(&ffmpeg, &clip, at, &out).unwrap_or_else(|e| panic!("{at:?}: {e:#}"));
            assert_eq!(color(&out), want, "{at:?}");
            assert!(!out.with_extension("part.png").exists(), "no part file left");
        }
        assert!(save_frame(&ffmpeg, &clip, FrameAt::Time(5.0), &dir.join("x.png")).is_err(), "after the end");
        assert!(save_frame(&ffmpeg, &clip, FrameAt::Number(60), &dir.join("x.png")).is_err(), "no frame 60");
        let short = make("short.mp4", &[("red", "0.5"), ("blue", "1")]);
        let out = dir.join(frame_name(&short, FrameAt::Last));
        save_frame(&ffmpeg, &short, FrameAt::Last, &out).expect("short clip");
        assert_eq!(color(&out), "blue");
        assert!(save_frame(&ffmpeg, &dir.join("none.mp4"), FrameAt::Last, &dir.join("n.png")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn request_lines_give_the_facts_back() {
        let text = "Ref 1: a woman (person).\nVideo 1: motion reference - another person.\n\
                    Video 1 shots (one [Shot N] for each, opening at its cut time):\nShot 1: she waves.\n\
                    Shot 2 (cut at 00:03.040): she turns.\n";
        let facts = facts_from_request(text).expect("video");
        assert_eq!(facts.role, VideoRole::Motion);
        assert_eq!((words_per_shot(6), words_per_shot(1), words_per_shot(12)), (70, 120, 45));
        assert_eq!(facts.shot_starts, vec![0.0, 3.04]);
        let recreate = facts_from_request("Video 1: the person and place to recreate.").expect("video");
        assert_eq!((recreate.role, recreate.shot_starts.len()), (VideoRole::Recreate, 0));
        assert!(facts_from_request("Ref 1: a woman (person).").is_none());
    }
}
