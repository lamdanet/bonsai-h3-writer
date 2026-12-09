//! Describe a video the way Claude watches one: as **contact sheets** of frames taken at a steady
//! rate, each frame with its time printed on it, read in order.
//!
//! - **Shots**: the video's cuts ([`find_cuts`], saved with the video like Watch's and Convert's);
//!   the first frame of every shot is on the sheets too (yellow border, `SHOT n`), the model is
//!   told the shots of each request, a change across a cut is not counted as motion and a closer
//!   look stays inside one shot; the description gets a Shots heading.
//! - [`make_parts`]: frames every 1/[`Setup::fps`] s (from the decoded frames,
//!   [`crate::frames::decode`]) laid out [`Setup::per_sheet`] to a sheet ([`make_sheet`], [`layout`]:
//!   6 as 3x2 for a portrait video, 2x3 for a landscape one; 4 as 2x2; 9 as 3x3; the time in each
//!   frame's top-left corner);
//!   [`SHEETS_PER_PART`] sheets make one part, one request.
//! - The parts are watched in order ([`Ask::Part`]), each with the notes so far, and each answer
//!   may name up to two short spans that moved too fast to follow (`Closer: 3.0-4.5 s`).
//! - A **closer look** ([`Ask::Closer`]) sends such a span again at [`Setup::closer_fps`] frames a
//!   second and the model corrects its notes (at most [`Setup::closer`] for the video). The app
//!   also measures how much of the picture changes between neighbouring sheet frames
//!   ([`Change`]): a part whose answer names no span gets one at its clear peak ([`fast_peak`]),
//!   and a video with no closer look at all gets one at its fastest moment before the description.
//! - [`Ask::Summary`] turns every note into the description: Summary, Timeline, Subjects,
//!   Camera, Place.
//! - [`Saved`]: everything per video, frame rate and frames per sheet
//!   (`<config folder>\video_describe\<key>-<fps>fps.json`, `-<n>a-sheet` added when not 6), so the
//!   page and `bh3 describe-video` reopen it and go on where it stopped, and another setup never
//!   overwrites it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{bail, Context};
use image::{Rgb, RgbImage};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ImageAttachment};
use crate::video::{self, PlayFrames, VideoInfo};

/// Frames a second of the first look, and the choices offered.
pub const FPS: f32 = 2.0;
pub const FPS_CHOICES: [f32; 8] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
pub const FPS_MOST: f32 = 8.0;
/// Frames on one sheet by default, and the choices offered.
pub const PER_SHEET: usize = 6;
pub const PER_SHEET_CHOICES: [usize; 3] = [4, 6, 9];
/// Sheets in one request.
pub const SHEETS_PER_PART: usize = 2;
/// Frames a second of a closer look (at least; twice the first look's rate when that is more, at
/// most [`CLOSER_FPS_MOST`]), and its longest span.
pub const CLOSER_FPS: f32 = 6.0;
pub const CLOSER_FPS_MOST: f32 = 12.0;
pub const CLOSER_MAX_S: f32 = 2.0;
/// Closer looks for a video by default, and the most offered.
pub const CLOSER: usize = 3;
pub const CLOSER_MOST: usize = 6;
/// The longest side of a sheet (about 1,100 image tokens).
pub const SHEET_SIDE: u32 = 1024;
pub const TEMPERATURE: f32 = 0.3;
pub const PART_MAX_TOKENS: u32 = 2_400;
pub const SUMMARY_MAX_TOKENS: u32 = 3_500;
pub const SAVED_DIR: &str = "video_describe";
/// A part's biggest change counts as a fast moment when it is this many times the part's median
/// change and at least [`FAST_MIN_PCT`] % of the picture (measured on handheld clips and renders:
/// most changes are 20-50 %, a quick move stands out at 1.5-2x).
pub const FAST_RATIO: f32 = 1.4;
pub const FAST_MIN_PCT: f32 = 20.0;
/// A closer look the app picks spans this long around the change.
const PICKED_S: f32 = 1.0;

pub const SYSTEM_PROMPT: &str = "You watch videos the way a careful person studies them: as sheets of frames \
taken at a steady rate, read left to right and top to bottom, each frame with its time in seconds printed in its \
top-left corner. You follow every movement from frame to frame, say only what the frames show, give times, and \
say so when you cannot tell.";

/// How a video is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// Frames a second of the first look.
    pub fps: f32,
    /// Closer looks allowed for the video.
    pub closer: usize,
    /// Frames on one sheet (4, 6 or 9).
    #[serde(default = "default_per_sheet")]
    pub per_sheet: usize,
}

fn default_per_sheet() -> usize {
    PER_SHEET
}

impl Default for Setup {
    fn default() -> Self {
        Self { fps: FPS, closer: CLOSER, per_sheet: PER_SHEET }
    }
}

impl Setup {
    /// Frames a second of a closer look: [`CLOSER_FPS`], or twice the first look's rate when that
    /// is more, at most [`CLOSER_FPS_MOST`].
    pub fn closer_fps(&self) -> f32 {
        (self.fps * 2.0).clamp(CLOSER_FPS, CLOSER_FPS_MOST)
    }

    /// The frames a sheet holds (a saved odd value falls back to the default).
    pub fn sheet_size(&self) -> usize {
        if PER_SHEET_CHOICES.contains(&self.per_sheet) {
            self.per_sheet
        } else {
            PER_SHEET
        }
    }

    /// The setup's folder and file name part: `2fps`, `2fps-9a-sheet`.
    fn tag(&self) -> String {
        match self.sheet_size() {
            PER_SHEET => format!("{}fps", secs(self.fps)),
            n => format!("{}fps-{n}a-sheet", secs(self.fps)),
        }
    }
}

/// One contact sheet: the picture and the time of each frame on it, in reading order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub path: PathBuf,
    pub times: Vec<f32>,
}

/// A part of the video: one request of [`SHEETS_PER_PART`] sheets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub start_s: f32,
    pub end_s: f32,
    pub sheets: Vec<Sheet>,
    /// The model's notes on it (without its `Closer:` lines).
    #[serde(default)]
    pub notes: Option<String>,
    /// How much the picture changes from each of its sheet frames to the next.
    #[serde(default)]
    pub changes: Vec<Change>,
}

/// How much of the picture changed from one sheet frame to the next ([`crate::frames::measure`]).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Change {
    pub from_s: f32,
    pub to_s: f32,
    /// Share of the picture that changed (%).
    pub pct: f32,
}

/// A closer look at a span a part's answer asked for, or the app picked.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Closer {
    /// The part (from 0) it belongs to.
    pub part: usize,
    pub start_s: f32,
    pub end_s: f32,
    /// Why the app picked it (`None`: the model asked for it).
    #[serde(default)]
    pub picked: Option<String>,
    /// Made when it is asked.
    #[serde(default)]
    pub sheets: Vec<Sheet>,
    #[serde(default)]
    pub notes: Option<String>,
}

/// Everything about one video's description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub video: PathBuf,
    pub length_s: f32,
    pub width: u32,
    pub height: u32,
    pub setup: Setup,
    pub parts: Vec<Part>,
    #[serde(default)]
    pub closer: Vec<Closer>,
    #[serde(default)]
    pub summary: Option<String>,
    /// The cut times (each the first frame of a new shot), seconds; empty: one shot.
    #[serde(default)]
    pub cuts: Vec<f32>,
}

/// The next request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Watch part `n` (from 0).
    Part(usize),
    /// Closer look `n` (from 0).
    Closer(usize),
    Summary,
}

impl Ask {
    /// "Part 2 of 5", "Closer look at 3-4.5 s", "Description".
    pub fn label(self, saved: &Saved) -> String {
        match self {
            Ask::Part(n) => format!("Part {} of {}", n + 1, saved.parts.len()),
            Ask::Closer(n) => saved.closer.get(n).map_or_else(
                || "Closer look".to_string(),
                |c| format!("Closer look at {}-{} s", secs(c.start_s), secs(c.end_s)),
            ),
            Ask::Summary => "Description".to_string(),
        }
    }
}

/// A request ready to send: what it is for, the messages and the sampling, and the sheets made
/// for it (a closer look's).
#[derive(Debug, Clone)]
pub struct Prepared {
    pub ask: Ask,
    pub messages: Vec<ChatMessage>,
    pub params: GenParams,
    pub sheets: Vec<Sheet>,
}

impl Saved {
    /// The saved description of `video` at `setup`'s frame rate and frames per sheet (taking its
    /// closer looks allowed), or `None` (none yet, another setup, other cuts, or the sheets are gone).
    pub fn load(video: &Path, setup: Setup, cuts: &[f32]) -> Option<Self> {
        let text = std::fs::read_to_string(saved_path(video, setup)).ok()?;
        let mut saved: Saved = serde_json::from_str(&text).ok()?;
        let sheets_there = saved.parts.iter().flat_map(|p| &p.sheets).all(|s| s.path.is_file());
        let same_rate =
            (saved.setup.fps - setup.fps).abs() < 0.01 && saved.setup.sheet_size() == setup.sheet_size();
        let same_cuts = saved.cuts.len() == cuts.len() && saved.cuts.iter().zip(cuts).all(|(a, b)| (a - b).abs() < 0.01);
        saved.setup.closer = setup.closer;
        (same_rate && same_cuts && sheets_there).then_some(saved)
    }

    /// The setup `video` was last described with (its newest saved file), if any.
    pub fn last_setup(video: &Path) -> Option<Setup> {
        let dir = crate::config::config_dir().join(SAVED_DIR);
        let prefix = format!("{}-", video_key(video));
        let newest = std::fs::read_dir(dir)
            .ok()?
            .filter_map(Result::ok)
            .filter(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.starts_with(&prefix) && (name.ends_with("fps.json") || name.ends_with("a-sheet.json"))
            })
            .max_by_key(|e| e.metadata().and_then(|m| m.modified()).ok())?;
        let text = std::fs::read_to_string(newest.path()).ok()?;
        serde_json::from_str::<Saved>(&text).ok().map(|s| s.setup)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = saved_path(&self.video, self.setup);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?).with_context(|| format!("writing {}", path.display()))
    }

    /// The next request, or `None` when the description is done. A part's closer looks come
    /// right after it, so the next part reads the corrected notes.
    pub fn next(&self) -> Option<Ask> {
        for (n, part) in self.parts.iter().enumerate() {
            if part.notes.is_none() {
                return Some(Ask::Part(n));
            }
            if let Some(c) = self.closer.iter().position(|c| c.part == n && c.notes.is_none()) {
                return Some(Ask::Closer(c));
            }
        }
        self.summary.is_none().then_some(Ask::Summary)
    }

    /// Requests done and in all (closer looks counted as they are asked for).
    pub fn progress(&self) -> (usize, usize) {
        let done = self.parts.iter().filter(|p| p.notes.is_some()).count()
            + self.closer.iter().filter(|c| c.notes.is_some()).count()
            + usize::from(self.summary.is_some());
        (done, self.parts.len() + self.closer.len() + 1)
    }

    /// Take the answer to `ask`. A part's `Closer:` spans become closer looks (while the video
    /// has some left); a part that names none gets one at its clear peak of change, and after the
    /// last part a video without any gets one at its fastest moment.
    pub fn take_answer(&mut self, ask: Ask, answer: &str) {
        match ask {
            Ask::Part(n) => {
                let (notes, spans) = split_closer(answer);
                let Some(part) = self.parts.get_mut(n) else { return };
                part.notes = Some(notes);
                let (start, end) = (part.start_s, part.end_s.min(self.length_s));
                let peak = fast_peak(&part.changes);
                let mut added = 0;
                for (a, b) in spans {
                    let (a, b) = clamp_span(a, b, start, end);
                    let (lo, hi) = self.shot_bounds((a + b) / 2.0);
                    let (a, b) = (a.max(lo), b.min(hi));
                    added += usize::from(self.add_closer(n, a, b, None));
                }
                if added == 0 {
                    if let Some(c) = peak {
                        let why = format!(
                            "{} % of the picture changed from {} to {} s (the part's middle change is {} %)",
                            c.pct.round(),
                            secs(c.from_s),
                            secs(c.to_s),
                            median(&self.parts[n].changes).round()
                        );
                        let (lo, hi) = self.shot_bounds(c.from_s);
                        let (a, b) = around(c, start.max(lo), end.min(hi));
                        self.add_closer(n, a, b, Some(why));
                    }
                }
                if n + 1 == self.parts.len() && self.closer.is_empty() {
                    self.look_at_fastest();
                }
            }
            Ask::Closer(n) => {
                if let Some(c) = self.closer.get_mut(n) {
                    c.notes = Some(answer.trim().to_string());
                }
            }
            Ask::Summary => self.summary = Some(answer.trim().to_string()),
        }
    }

    /// Add a closer look at `a..b` for part `n` while the video has some left (not twice at the
    /// same place); whether it was added.
    fn add_closer(&mut self, n: usize, a: f32, b: f32, picked: Option<String>) -> bool {
        let taken = self.closer.iter().any(|c| (c.start_s - a).abs() < 0.3 && (c.end_s - b).abs() < 0.3);
        if self.closer.len() >= self.setup.closer || b - a < 0.2 || taken {
            return false;
        }
        self.closer.push(Closer { part: n, start_s: a, end_s: b, picked, sheets: Vec::new(), notes: None });
        true
    }

    /// A closer look at the video's biggest change (no closer look was asked or picked).
    fn look_at_fastest(&mut self) {
        let fastest = self
            .parts
            .iter()
            .enumerate()
            .flat_map(|(n, p)| p.changes.iter().map(move |c| (n, *c)))
            .max_by(|a, b| a.1.pct.total_cmp(&b.1.pct));
        let Some((n, c)) = fastest else { return };
        if c.pct < FAST_MIN_PCT {
            return; // a still video: nothing moves fast enough to look closer at
        }
        let part = &self.parts[n];
        let (lo, hi) = self.shot_bounds(c.from_s);
        let (a, b) = around(c, part.start_s.max(lo), part.end_s.min(self.length_s).min(hi));
        let why = format!(
            "the video's fastest moment: {} % of the picture changed from {} to {} s",
            c.pct.round(),
            secs(c.from_s),
            secs(c.to_s)
        );
        self.add_closer(n, a, b, Some(why));
    }

    /// Start the description over (the sheets stay).
    pub fn clear(&mut self) {
        for part in &mut self.parts {
            part.notes = None;
        }
        self.closer.clear();
        self.summary = None;
    }

    /// The shots as (start, end) seconds.
    pub fn shots(&self) -> Vec<(f32, f32)> {
        shot_spans(&self.cuts, self.length_s)
    }

    /// The shot (from 1) shown at `t`.
    pub fn shot_at(&self, t: f32) -> usize {
        shot_at(&self.cuts, t)
    }

    /// Start and end of the shot shown at `t`.
    fn shot_bounds(&self, t: f32) -> (f32, f32) {
        self.shots().get(self.shot_at(t) - 1).copied().unwrap_or((0.0, self.length_s))
    }

    /// The shots that show between `a` and `b`, as "shot 2 (3.04 to 4.61 s), shot 3 (from 4.61 s)".
    fn shots_in(&self, a: f32, b: f32) -> String {
        let shots = self.shots();
        let (first, last) = (self.shot_at(a), self.shot_at((b - 0.001).max(a)));
        (first..=last)
            .filter_map(|k| shots.get(k - 1).map(|&(s, e)| (k, s, e)))
            .map(|(k, s, e)| format!("shot {k} ({} to {} s)", secs(s), secs(e)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// The video's facts: `Video: dance.mp4, 11.54 s long, 1152x604 (landscape).` and its shots.
    fn facts(&self) -> String {
        let shape = if self.height > self.width { "portrait" } else { "landscape" };
        let mut text = format!(
            "Video: {}, {} s long, {}x{} ({shape}).",
            file_name(&self.video),
            secs(self.length_s),
            self.width,
            self.height
        );
        if !self.cuts.is_empty() {
            let shots = self.shots();
            let list: Vec<String> = shots
                .iter()
                .enumerate()
                .map(|(k, &(s, e))| format!("shot {} {} to {} s", k + 1, secs(s), secs(e)))
                .collect();
            text.push_str(&format!(" It has {} shots (cuts between them): {}.", shots.len(), list.join("; ")));
        }
        text
    }

    /// The notes so far, before part `upto` (each part's, then its closer looks).
    fn notes_before(&self, upto: usize) -> String {
        let mut out = String::new();
        for (n, part) in self.parts.iter().enumerate().take(upto) {
            let Some(notes) = &part.notes else { continue };
            out.push_str(&format!("{} to {} s:\n{}\n\n", secs(part.start_s), secs(part.end_s), notes.trim()));
            for c in self.closer.iter().filter(|c| c.part == n) {
                if let Some(notes) = &c.notes {
                    out.push_str(&format!(
                        "Closer look at {} to {} s (more exact):\n{}\n\n",
                        secs(c.start_s),
                        secs(c.end_s),
                        notes.trim()
                    ));
                }
            }
        }
        out.trim_end().to_string()
    }
}

/// The key of a video's files (its frames folder's).
fn video_key(video: &Path) -> String {
    video::frames_dir(video).file_name().map(|k| k.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Where a video's description with `setup` (frame rate and frames per sheet) is kept.
pub fn saved_path(video: &Path, setup: Setup) -> PathBuf {
    crate::config::config_dir().join(SAVED_DIR).join(format!("{}-{}.json", video_key(video), setup.tag()))
}

/// The median change of a part (0 without any).
fn median(changes: &[Change]) -> f32 {
    let mut pcts: Vec<f32> = changes.iter().map(|c| c.pct).collect();
    if pcts.is_empty() {
        return 0.0;
    }
    pcts.sort_by(f32::total_cmp);
    let mid = pcts.len() / 2;
    if pcts.len() % 2 == 0 {
        (pcts[mid - 1] + pcts[mid]) / 2.0
    } else {
        pcts[mid]
    }
}

/// A part's clear peak of change: its biggest, when it stands out ([`FAST_RATIO`] times the
/// median, at least [`FAST_MIN_PCT`] %). Needs at least 4 changes to compare.
pub fn fast_peak(changes: &[Change]) -> Option<Change> {
    if changes.len() < 4 {
        return None;
    }
    let top = *changes.iter().max_by(|a, b| a.pct.total_cmp(&b.pct))?;
    (top.pct >= FAST_MIN_PCT && top.pct >= FAST_RATIO * median(changes)).then_some(top)
}

/// [`PICKED_S`] around a change's middle, inside `lo..hi`.
fn around(c: Change, lo: f32, hi: f32) -> (f32, f32) {
    let mid = (c.from_s + c.to_s) / 2.0;
    let half = (PICKED_S / 2.0).max((c.to_s - c.from_s) / 2.0);
    let (mut a, mut b) = (mid - half, mid + half);
    if a < lo {
        b = (b + lo - a).min(hi);
        a = lo;
    }
    if b > hi {
        a = (a - (b - hi)).max(lo);
        b = hi;
    }
    (a, b)
}

/// The folder of a video's sheets.
fn sheets_dir(video: &Path) -> PathBuf {
    video::frames_dir(video).join("describe-sheets")
}

/// The shot (from 1) shown at `t` with these cut times.
pub fn shot_at(cuts: &[f32], t: f32) -> usize {
    1 + cuts.iter().filter(|&&c| c <= t + 1e-3).count()
}

/// The shots as (start, end) seconds.
pub fn shot_spans(cuts: &[f32], length: f32) -> Vec<(f32, f32)> {
    let mut starts = vec![0.0];
    starts.extend(cuts.iter().copied().filter(|&c| c > 0.0 && c < length));
    starts.iter().enumerate().map(|(k, &a)| (a, starts.get(k + 1).copied().unwrap_or(length))).collect()
}

/// The cut times of `video`: its saved cuts (Watch's and Convert's, for these frames), else
/// ffmpeg's, found now and saved for the others.
pub fn find_cuts(ffmpeg: &Path, video: &Path, frames: &PlayFrames) -> anyhow::Result<Vec<f32>> {
    let saved = std::fs::read_to_string(crate::frames::cuts_path(video))
        .ok()
        .and_then(|text| serde_json::from_str::<crate::frames::Cuts>(&text).ok())
        .filter(|c| c.count == frames.count);
    let cuts = match saved {
        Some(_) => crate::frames::Cuts::load(video, frames.count),
        None => {
            let times = video::detect_cuts(ffmpeg, video, video::DEFAULT_THRESHOLD)?;
            let mut cuts = crate::frames::Cuts::new(frames.count);
            cuts.set_found(&times, frames.fps);
            cuts.save(video)?;
            cuts
        }
    };
    let times = cuts.at.iter().map(|&i| crate::frames::frame_time(i, frames.fps));
    Ok(times.map(|t| (t * 1000.0).round() / 1000.0).collect())
}

/// The sheet frames' times: every 1/`fps` s and the first frame of every shot (a steady time just
/// after a cut gives way to it).
pub fn sample_shots(length: f32, fps: f32, cuts: &[f32]) -> Vec<f32> {
    let close = 0.4 / fps.max(0.1);
    let mut times: Vec<f32> = sample_times(0.0, length, fps)
        .into_iter()
        .filter(|&t| !cuts.iter().any(|&c| t >= c - 1e-3 && t < c + close))
        .collect();
    times.extend(cuts.iter().copied().filter(|&c| c > 0.0 && c < length));
    times.sort_by(f32::total_cmp);
    times.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
    times
}

/// Times from `start` to before `end`, `fps` a second (the last frame's time when none fits).
pub fn sample_times(start: f32, end: f32, fps: f32) -> Vec<f32> {
    let step = 1.0 / fps.max(0.1);
    let mut out = Vec::new();
    let mut k = 0u32;
    loop {
        let t = start + k as f32 * step;
        if t >= end - 1e-4 {
            break;
        }
        out.push((t * 1000.0).round() / 1000.0);
        k += 1;
    }
    if out.is_empty() {
        out.push(start.max(0.0));
    }
    out
}

/// The sheets and parts of the whole video for `setup`, made from the decoded frames.
pub fn make_parts(
    info: &VideoInfo,
    frames: &PlayFrames,
    video: &Path,
    setup: Setup,
    cuts: &[f32],
) -> anyhow::Result<Saved> {
    let length = if frames.length_s > 0.0 { frames.length_s } else { info.length_s };
    let times = sample_shots(length, setup.fps, cuts);
    let dir = sheets_dir(video).join(setup.tag());
    let sheets = make_sheets(frames, &times, cuts, setup.sheet_size(), &dir, "sheet")?;
    // How much changes from each sheet frame to the next (a pair belongs to the part it starts in;
    // a cut between them is no motion).
    let changes: Vec<Change> = times
        .windows(2)
        .filter(|w| shot_at(cuts, w[0]) == shot_at(cuts, w[1]))
        .filter_map(|w| {
            let (a, b) = (frames.frame(frame_index(frames, w[0])), frames.frame(frame_index(frames, w[1])));
            crate::frames::measure(&a, &b).map(|m| Change { from_s: w[0], to_s: w[1], pct: m.changed_pct })
        })
        .collect();
    let parts = sheets
        .chunks(SHEETS_PER_PART)
        .enumerate()
        .map(|(n, group)| {
            let start_s = group[0].times[0];
            let next = sheets.get((n + 1) * SHEETS_PER_PART).map(|s| s.times[0]);
            let end_s = next.unwrap_or(length);
            let changes =
                changes.iter().filter(|c| c.from_s >= start_s - 1e-3 && c.from_s < end_s - 1e-3).copied().collect();
            Part { start_s, end_s, sheets: group.to_vec(), notes: None, changes }
        })
        .collect();
    Ok(Saved {
        video: video.to_path_buf(),
        length_s: length,
        width: info.width,
        height: info.height,
        setup,
        parts,
        closer: Vec::new(),
        summary: None,
        cuts: cuts.to_vec(),
    })
}

/// The decoded frame shown at `t` (a cut's time is its own first frame).
fn frame_index(frames: &PlayFrames, t: f32) -> usize {
    frames.index_at(t + 1e-3)
}

/// Sheets of the frames shown at `times`, `per` to a sheet, saved in `dir` as `<stem>_01.jpg` ...;
/// with cuts, the first frame of every shot is marked.
fn make_sheets(
    frames: &PlayFrames,
    times: &[f32],
    cuts: &[f32],
    per: usize,
    dir: &Path,
    stem: &str,
) -> anyhow::Result<Vec<Sheet>> {
    std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
    let starts_shot = |t: f32| !cuts.is_empty() && (t < 1e-3 || cuts.iter().any(|&c| (c - t).abs() < 1e-3));
    times
        .chunks(per.max(1))
        .enumerate()
        .map(|(n, group)| {
            let cells: Vec<PathBuf> = group.iter().map(|&t| frames.frame(frame_index(frames, t))).collect();
            let marks: Vec<Option<usize>> =
                group.iter().map(|&t| starts_shot(t).then(|| shot_at(cuts, t))).collect();
            let path = dir.join(format!("{stem}_{:02}.jpg", n + 1));
            make_sheet(&cells, group, &marks, per, &path)?;
            Ok(Sheet { path, times: group.to_vec() })
        })
        .collect()
}

/// Grey between frames, and its width.
const GAP: u32 = 6;
const GAP_COLOR: Rgb<u8> = Rgb([24, 24, 24]);

/// Columns and rows for `n` frames on a sheet made for `per`: 4 as 2x2, 9 as 3x3, 6 as 3 across
/// for a portrait frame and 2 for a landscape one (a last sheet with fewer frames keeps the columns).
pub fn layout(per: usize, n: usize, width: u32, height: u32) -> (u32, u32) {
    let cols: u32 = match per {
        0..=4 => 2,
        5..=6 if height < width => 2,
        _ => 3,
    };
    let cols = cols.min(n.max(1) as u32);
    let rows = (n.max(1) as u32).div_ceil(cols);
    (cols, rows)
}

/// The size of one frame on a full sheet of `per` frames of `width` x `height`.
pub fn cell_size(per: usize, width: u32, height: u32) -> (u32, u32) {
    let (cols, rows) = layout(per, per, width.max(1), height.max(1));
    cell_for(cols, rows, width.max(1), height.max(1))
}

/// The frame size on a sheet of `cols` x `rows`: the frames share what the gaps leave of the
/// sheet's longest side.
fn cell_for(cols: u32, rows: u32, fw: u32, fh: u32) -> (u32, u32) {
    let free_w = SHEET_SIDE.saturating_sub((cols + 1) * GAP) as f32;
    let free_h = SHEET_SIDE.saturating_sub((rows + 1) * GAP) as f32;
    let scale = (free_w / (cols * fw) as f32).min(free_h / (rows * fh) as f32);
    (((fw as f32 * scale) as u32).max(8), ((fh as f32 * scale) as u32).max(8))
}

/// Border and label colour of a shot's first frame.
const SHOT_COLOR: Rgb<u8> = Rgb([255, 214, 0]);

/// One sheet of `frames` (JPEG files) with `times`, the longest side [`SHEET_SIDE`], each frame's
/// time in its top-left corner; a frame with a `marks` shot number (the first of that shot) gets a
/// yellow border and `SHOT n` under its time; laid out for `per` frames ([`layout`]). Saved as a JPEG.
pub fn make_sheet(
    frames: &[PathBuf],
    times: &[f32],
    marks: &[Option<usize>],
    per: usize,
    out: &Path,
) -> anyhow::Result<()> {
    if frames.is_empty() {
        bail!("no frames for a sheet");
    }
    let pictures: Vec<RgbImage> = frames
        .iter()
        .map(|p| image::open(p).map(|i| i.to_rgb8()).with_context(|| format!("reading {}", p.display())))
        .collect::<anyhow::Result<_>>()?;
    let (fw, fh) = pictures[0].dimensions();
    let (cols, rows) = layout(per, pictures.len(), fw, fh);
    let (cw, ch) = cell_for(cols, rows, fw, fh);
    let mut sheet = RgbImage::from_pixel(cols * cw + (cols + 1) * GAP, rows * ch + (rows + 1) * GAP, GAP_COLOR);
    for (i, (picture, &t)) in pictures.iter().zip(times).enumerate() {
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let cell = image::imageops::resize(picture, cw, ch, image::imageops::FilterType::Triangle);
        let (x, y) = (GAP + c * (cw + GAP), GAP + r * (ch + GAP));
        image::imageops::replace(&mut sheet, &cell, x as i64, y as i64);
        let px = (cw / 110).clamp(2, 4);
        let white = Rgb([255, 255, 255]);
        draw_label(&mut sheet, x + 4, y + 4, &format!("{}s", secs(t)), px, Rgb([0, 0, 0]), white);
        if let Some(shot) = marks.get(i).copied().flatten() {
            let border = px * 2;
            for yy in y..y + ch {
                for xx in x..x + cw {
                    if xx < x + border || xx >= x + cw - border || yy < y + border || yy >= y + ch - border {
                        sheet.put_pixel(xx, yy, SHOT_COLOR);
                    }
                }
            }
            let below = y + 4 + 11 * px + 4;
            draw_label(&mut sheet, x + 4, below, &format!("SHOT {shot}"), px, SHOT_COLOR, Rgb([0, 0, 0]));
        }
    }
    let part = out.with_extension("part.jpg");
    sheet.save_with_format(&part, image::ImageFormat::Jpeg).with_context(|| format!("saving {}", part.display()))?;
    std::fs::rename(&part, out).with_context(|| format!("saving {}", out.display()))?;
    Ok(())
}

/// 5x7 pixel glyphs of the characters a time label uses.
fn glyph(c: char) -> Option<[u8; 7]> {
    Some(match c {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C],
        's' => [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        ' ' => [0x00; 7],
        _ => return None,
    })
}

/// `text` in `fg` on a `bg` box at `x, y`, each glyph pixel `px` pixels.
fn draw_label(img: &mut RgbImage, x: u32, y: u32, text: &str, px: u32, bg: Rgb<u8>, fg: Rgb<u8>) {
    let chars: Vec<[u8; 7]> = text.chars().filter_map(glyph).collect();
    let pad = px * 2;
    let w = chars.len() as u32 * 6 * px - px + pad * 2;
    let h = 7 * px + pad * 2;
    let (iw, ih) = img.dimensions();
    for yy in y..(y + h).min(ih) {
        for xx in x..(x + w).min(iw) {
            img.put_pixel(xx, yy, bg);
        }
    }
    for (i, rows) in chars.iter().enumerate() {
        let gx = x + pad + i as u32 * 6 * px;
        for (row, bits) in rows.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (0x10 >> col) == 0 {
                    continue;
                }
                for dy in 0..px {
                    for dx in 0..px {
                        let (px_x, px_y) = (gx + col * px + dx, y + pad + row as u32 * px + dy);
                        if px_x < iw && px_y < ih {
                            img.put_pixel(px_x, px_y, fg);
                        }
                    }
                }
            }
        }
    }
}

/// `3`, `3.5`, `3.17`: seconds without trailing zeros.
pub fn secs(s: f32) -> String {
    let text = format!("{s:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// `Closer: 3.0-4.5 s` lines.
fn closer_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)^[\s*_-]*closer\s*(?:look)?\s*[:\-]\s*(.*)$").ok()
    })
    .as_ref()
}

fn span_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)\s*s?\s*(?:-|–|—|to)\s*(\d+(?:\.\d+)?)").ok()).as_ref()
}

/// A part's answer without its `Closer:` lines, and the spans they name (at most two).
pub fn split_closer(answer: &str) -> (String, Vec<(f32, f32)>) {
    let (Some(line_re), Some(span)) = (closer_re(), span_re()) else {
        return (answer.trim().to_string(), Vec::new());
    };
    let mut spans = Vec::new();
    for cap in line_re.captures_iter(answer) {
        for m in span.captures_iter(&cap[1]) {
            if let (Ok(a), Ok(b)) = (m[1].parse::<f32>(), m[2].parse::<f32>()) {
                if b > a && spans.len() < 2 {
                    spans.push((a, b));
                }
            }
        }
    }
    let notes = line_re.replace_all(answer, "").trim().to_string();
    (notes, spans)
}

/// `a..b` inside `lo..hi`, at most [`CLOSER_MAX_S`] long (around its middle).
fn clamp_span(a: f32, b: f32, lo: f32, hi: f32) -> (f32, f32) {
    let (mut a, mut b) = (a.max(lo).max(0.0), b.min(hi));
    if b - a > CLOSER_MAX_S {
        let mid = (a + b) / 2.0;
        a = mid - CLOSER_MAX_S / 2.0;
        b = mid + CLOSER_MAX_S / 2.0;
    }
    (a, b)
}

/// The sampling of a step: thinking xhigh with room for it.
pub fn params(ask: Ask) -> GenParams {
    let max_tokens = if ask == Ask::Summary { SUMMARY_MAX_TOKENS } else { PART_MAX_TOKENS };
    crate::gen::thinking_step(GenParams { temperature: TEMPERATURE, max_tokens, ..GenParams::default() })
}

/// The sheets as images, each after a line saying what it holds.
fn sheet_images(saved: &Saved, sheets: &[Sheet], first: usize) -> anyhow::Result<Vec<ImageAttachment>> {
    sheets
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut image = ImageAttachment::from_file(&s.path)?;
            let (a, b) = (s.times[0], *s.times.last().unwrap_or(&s.times[0]));
            let shots = match (saved.cuts.is_empty(), saved.shot_at(a), saved.shot_at(b)) {
                (true, _, _) => String::new(),
                (false, x, y) if x == y => format!(" (shot {x})"),
                (false, x, y) => format!(" (shots {x} to {y})"),
            };
            image.caption =
                Some(format!("Sheet {}: {} frames, {} to {} s{shots}.", first + i + 1, s.times.len(), secs(a), secs(b)));
            Ok(image)
        })
        .collect()
}

/// What a request with cuts says about them.
const SHOTS_NOTE: &str = "A frame with a yellow border and a SHOT label under its time is the first frame of that shot, right after a cut. A cut jumps to another camera position or place: it is no movement. Begin each shot with a line of its own, \"Shot 2 (from 3.04 s):\", and describe each shot on its own.";

const WHAT_TO_WRITE: &str = "Write lines in time order, each starting with a time or a span (\"3.5 s:\" or \
\"3.5-5 s:\"), about:
- every subject there (a person, an animal or a thing): what it is and how it looks the first time it shows, then \
everything it does - which body parts move, which way, how far and how fast - and where it goes in the picture;
- the camera: the framing (how much of the subject shows, from which side and height) and every move (pan, tilt, \
push in, pull back, following, shaking), and every cut to another shot;
- the place, the light and any text on the screen, when they first show or change.
Follow each movement across the frames instead of describing the frames one by one; a movement between two frames \
happened between their times.";

/// The request for `ask`, its sheets made first when it needs new ones (a closer look's, from
/// the decoded `frames`).
pub fn prepare(saved: &Saved, ask: Ask, frames: Option<&PlayFrames>) -> anyhow::Result<Prepared> {
    let facts = saved.facts();
    let fps = secs(saved.setup.fps);
    let per = saved.setup.sheet_size();
    let mut made = Vec::new();
    let user = match ask {
        Ask::Part(n) => {
            let part = saved.parts.get(n).context("no such part")?;
            let first = n * SHEETS_PER_PART;
            let frames_n: usize = part.sheets.iter().map(|s| s.times.len()).sum();
            let before = saved.notes_before(n);
            let before = match before.is_empty() {
                true => String::new(),
                false => format!("Your notes on what came before:\n{before}\n\n"),
            };
            let shots = match saved.cuts.is_empty() {
                true => String::new(),
                false => format!(" It shows {}.\n{SHOTS_NOTE}", saved.shots_in(part.start_s, part.end_s)),
            };
            let text = format!(
                "{facts}\nYou see it as frames taken {fps} times a second, {per} to a sheet, read left to right \
                 and top to bottom; each frame shows its time in its top-left corner.\nThis is part {} of {}: {} to {} \
                 s ({frames_n} frames on {} sheets).{shots}\n\n{before}{WHAT_TO_WRITE}\nWrite about {} to {} s only. When \
                 something changes too fast between two frames to follow, or you cannot tell what happens, say so.\n\
                 Last, on lines of their own, name at most 2 short spans (each at most {} s) you need to see frame by \
                 frame to be sure, as \"Closer: 3-4.5 s\", or write \"Closer: none\".",
                n + 1,
                saved.parts.len(),
                secs(part.start_s),
                secs(part.end_s),
                part.sheets.len(),
                secs(part.start_s),
                secs(part.end_s),
                secs(CLOSER_MAX_S),
            );
            ChatMessage::user(text).with_images(sheet_images(saved, &part.sheets, first)?).images_first()
        }
        Ask::Closer(n) => {
            let c = saved.closer.get(n).context("no such closer look")?;
            let sheets = match c.sheets.iter().all(|s| s.path.is_file()) && !c.sheets.is_empty() {
                true => c.sheets.clone(),
                false => {
                    let frames = frames.context("the video's frames are not read yet")?;
                    let times = sample_times(c.start_s, c.end_s, saved.setup.closer_fps());
                    let dir = sheets_dir(&saved.video).join(saved.setup.tag()).join("closer");
                    let stem = format!("{}-{}s", secs(c.start_s), secs(c.end_s));
                    made = make_sheets(frames, &times, &saved.cuts, per, &dir, &stem)?;
                    made.clone()
                }
            };
            let part = saved.parts.get(c.part).context("no such part")?;
            let shot = match saved.cuts.is_empty() {
                true => String::new(),
                false => format!(" (inside shot {})", saved.shot_at(c.start_s)),
            };
            let text = format!(
                "{facts}\nA closer look at {} to {} s{shot}: these sheets show it {} frames a second, {per} to a \
                 sheet (left to right, top to bottom, each frame with its time in its top-left corner).\n\nYour \
                 notes on {} to {} s said:\n{}\n\n{WHAT_TO_WRITE}\nWrite about {} to {} s only, frame by frame where \
                 it matters, and correct anything the notes got wrong.",
                secs(c.start_s),
                secs(c.end_s),
                secs(saved.setup.closer_fps()),
                secs(part.start_s),
                secs(part.end_s),
                part.notes.as_deref().unwrap_or("(none)").trim(),
                secs(c.start_s),
                secs(c.end_s),
            );
            ChatMessage::user(text).with_images(sheet_images(saved, &sheets, 0)?).images_first()
        }
        Ask::Summary => {
            let notes = saved.notes_before(saved.parts.len());
            let shots = match saved.cuts.is_empty() {
                true => String::new(),
                false => format!(
                    "Shots: one line per shot, all {} of them (\"Shot 2, 3.04-4.61 s: ...\"): its framing and what \
                     happens in it.\n",
                    saved.shots().len()
                ),
            };
            let text = format!(
                "{facts}\nYour notes on the whole video, part by part (a closer look is more exact than the part's \
                 notes where they differ):\n\n{notes}\n\nWrite the description of the video from these notes only, \
                 with these headings:\nSummary: what the video shows, in 2 to 4 sentences.\n{shots}Timeline: one line per \
                 moment or span in time order (\"0-2.5 s: ...\"), every action and camera move.\nSubjects: each \
                 subject and how it looks.\nCamera: the framing, every move and every cut.\nPlace: where it is, the \
                 light and any text on the screen.\nSay nothing the notes do not say."
            );
            ChatMessage::user(text)
        }
    };
    Ok(Prepared { ask, messages: vec![ChatMessage::system(SYSTEM_PROMPT), user], params: params(ask), sheets: made })
}

/// Keep the sheets a prepared closer look made.
pub fn keep_sheets(saved: &mut Saved, prepared: &Prepared) {
    if let (Ask::Closer(n), false) = (prepared.ask, prepared.sheets.is_empty()) {
        if let Some(c) = saved.closer.get_mut(n) {
            c.sheets = prepared.sheets.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_steady_and_never_empty() {
        assert_eq!(sample_times(0.0, 2.0, 2.0), vec![0.0, 0.5, 1.0, 1.5]);
        assert_eq!(sample_times(3.0, 3.5, 6.0), vec![3.0, 3.167, 3.333]);
        assert_eq!(sample_times(1.0, 1.0, 2.0), vec![1.0]);
    }

    #[test]
    fn closer_lines_are_taken_out() {
        let answer = "0 s: a dog sits.\n1.5-3 s: it jumps.\nCloser: 1.5-2.5 s\nCloser: 2.8 to 3.4 s\nCloser: 4-5";
        let (notes, spans) = split_closer(answer);
        assert_eq!(notes, "0 s: a dog sits.\n1.5-3 s: it jumps.");
        assert_eq!(spans, vec![(1.5, 2.5), (2.8, 3.4)]);
        let (notes, spans) = split_closer("0 s: still.\n**Closer:** none");
        assert_eq!((notes.as_str(), spans.len()), ("0 s: still.", 0));
    }

    fn saved_with(parts: usize) -> Saved {
        let part = |n: usize| Part {
            start_s: n as f32 * 6.0,
            end_s: n as f32 * 6.0 + 6.0,
            sheets: Vec::new(),
            notes: None,
            changes: Vec::new(),
        };
        Saved {
            video: PathBuf::from("v.mp4"),
            length_s: parts as f32 * 6.0,
            width: 512,
            height: 768,
            setup: Setup { fps: 2.0, closer: 2, per_sheet: PER_SHEET },
            parts: (0..parts).map(part).collect(),
            closer: Vec::new(),
            summary: None,
            cuts: Vec::new(),
        }
    }

    #[test]
    fn parts_then_their_closer_looks_then_the_summary() {
        let mut s = saved_with(2);
        assert_eq!(s.next(), Some(Ask::Part(0)));
        s.take_answer(Ask::Part(0), "1 s: waves.\nCloser: 2-5 s\nCloser: 9-10 s");
        // 2-5 s is cut to 2 s around its middle; 9-10 s is past the part and cut to it.
        assert_eq!(s.closer.len(), 1, "{:?}", s.closer);
        assert_eq!((s.closer[0].start_s, s.closer[0].end_s), (2.5, 4.5));
        assert_eq!(s.next(), Some(Ask::Closer(0)));
        s.take_answer(Ask::Closer(0), "3 s: the hand turns.");
        assert_eq!(s.next(), Some(Ask::Part(1)));
        s.take_answer(Ask::Part(1), "7 s: sits.\nCloser: 7-8 s\nCloser: 10-11 s");
        assert_eq!(s.closer.len(), 2, "the video's limit is 2");
        assert_eq!(s.next(), Some(Ask::Closer(1)));
        s.take_answer(Ask::Closer(1), "7.2 s: knees bend.");
        assert_eq!(s.next(), Some(Ask::Summary));
        assert_eq!(s.progress(), (4, 5));
        let notes = s.notes_before(2);
        assert!(notes.contains("Closer look at 2.5 to 4.5 s (more exact):\n3 s: the hand turns."), "{notes}");
        s.take_answer(Ask::Summary, "Summary: a wave.");
        assert_eq!(s.next(), None);
        s.clear();
        assert_eq!((s.next(), s.closer.len()), (Some(Ask::Part(0)), 0));
    }

    /// Changes every 0.5 s over a part from `start`, `pcts` each.
    fn changes(start: f32, pcts: &[f32]) -> Vec<Change> {
        pcts.iter()
            .enumerate()
            .map(|(i, &pct)| Change { from_s: start + i as f32 * 0.5, to_s: start + i as f32 * 0.5 + 0.5, pct })
            .collect()
    }

    #[test]
    fn a_clear_peak_is_fast_a_steady_part_is_not() {
        // The render: 3-3.5 s stands out (53 % against a middle of 28 %).
        let render = changes(0.0, &[18.0, 22.0, 26.0, 33.0, 32.0, 28.0, 53.0, 52.0, 28.0, 50.0, 28.0]);
        assert_eq!(fast_peak(&render).map(|c| c.from_s), Some(3.0));
        // A steadily moving clip: no peak.
        let steady = changes(0.0, &[33.0, 47.0, 53.0, 51.0, 65.0, 50.0, 38.0, 32.0, 59.0, 47.0, 44.0]);
        assert_eq!(fast_peak(&steady), None);
        // Small changes never count, nor too few to compare.
        assert_eq!(fast_peak(&changes(0.0, &[2.0, 3.0, 2.0, 15.0, 2.0])), None);
        assert_eq!(fast_peak(&changes(0.0, &[10.0, 60.0])), None);
    }

    #[test]
    fn the_app_picks_closer_looks_the_model_did_not_ask_for() {
        let mut s = saved_with(2);
        s.setup.closer = 3;
        s.parts[0].changes = changes(0.0, &[18.0, 22.0, 26.0, 33.0, 32.0, 28.0, 53.0, 52.0, 28.0, 50.0, 28.0]);
        s.parts[1].changes = changes(6.0, &[30.0, 32.0, 31.0, 29.0, 33.0, 30.0]);
        // No Closer line: the part's peak at 3-3.5 s gets a 1 s look around it.
        s.take_answer(Ask::Part(0), "1 s: waves.\nCloser: none");
        assert_eq!(s.closer.len(), 1);
        assert_eq!((s.closer[0].start_s, s.closer[0].end_s), (2.75, 3.75));
        assert!(s.closer[0].picked.as_deref().is_some_and(|w| w.contains("53 %")), "{:?}", s.closer[0].picked);
        // The model's own span comes first and the peak is not added then.
        let mut t = saved_with(1);
        t.parts[0].changes = s.parts[0].changes.clone();
        t.take_answer(Ask::Part(0), "1 s: waves.\nCloser: 1-2 s");
        assert_eq!((t.closer.len(), t.closer[0].picked.is_none()), (1, true));
        // A video where nothing was asked or picked: its fastest moment after the last part.
        let mut u = saved_with(2);
        u.parts[1].changes = changes(6.0, &[30.0, 32.0, 31.0, 44.0, 33.0, 30.0]);
        u.parts[1].changes[3].pct = 41.0; // under 1.4x the middle: no peak
        u.take_answer(Ask::Part(0), "a.");
        assert!(u.closer.is_empty());
        u.take_answer(Ask::Part(1), "b.");
        assert_eq!(u.closer.len(), 1, "{:?}", u.closer);
        assert_eq!((u.closer[0].part, u.closer[0].start_s, u.closer[0].end_s), (1, 7.25, 8.25));
        assert!(u.closer[0].picked.as_deref().is_some_and(|w| w.contains("fastest")));
        // None allowed: none added.
        let mut v = saved_with(1);
        v.setup.closer = 0;
        v.parts[0].changes = s.parts[0].changes.clone();
        v.take_answer(Ask::Part(0), "a.");
        assert!(v.closer.is_empty());
    }

    #[test]
    fn every_shot_starts_on_the_sheets() {
        // A 0.3 s shot (1.2-1.5 s) between two steady frames is still seen.
        let times = sample_shots(4.0, 2.0, &[1.2, 1.5, 3.04]);
        assert_eq!(times, vec![0.0, 0.5, 1.0, 1.2, 1.5, 2.0, 2.5, 3.0, 3.04, 3.5]);
        // A steady frame right after a cut gives way to it.
        assert_eq!(sample_shots(2.0, 2.0, &[0.95]), vec![0.0, 0.5, 0.95, 1.5]);
        assert_eq!(shot_at(&[1.2, 3.04], 1.19), 1);
        assert_eq!(shot_at(&[1.2, 3.04], 1.2), 2);
        assert_eq!(shot_spans(&[1.2], 4.0), vec![(0.0, 1.2), (1.2, 4.0)]);
    }

    #[test]
    fn shots_reach_the_requests_and_closer_looks_stay_in_one() {
        let mut s = saved_with(1);
        s.cuts = vec![3.0];
        assert!(s.facts().contains("It has 2 shots (cuts between them): shot 1 0 to 3 s; shot 2 3 to 6 s."), "{}", s.facts());
        assert_eq!(s.shots_in(0.0, 6.0), "shot 1 (0 to 3 s), shot 2 (3 to 6 s)");
        assert_eq!(s.shots_in(3.5, 5.0), "shot 2 (3 to 6 s)");
        // The model asks 2-4 s across the cut: the look stays in the shot of its middle.
        s.take_answer(Ask::Part(0), "a.\nCloser: 2.5-4 s");
        assert_eq!((s.closer[0].start_s, s.closer[0].end_s), (3.0, 4.0));
        let Prepared { messages, .. } = prepare(&s, Ask::Summary, None).expect("summary");
        assert!(messages[1].content.contains("Shots: one line per shot, all 2 of them"));
    }

    #[test]
    fn layouts_follow_the_frame_shape() {
        assert_eq!(layout(6, 6, 512, 768), (3, 2));
        assert_eq!(layout(6, 6, 768, 432), (2, 3));
        assert_eq!(layout(6, 4, 512, 768), (3, 2));
        assert_eq!(layout(6, 1, 768, 432), (1, 1));
        assert_eq!(layout(4, 4, 512, 768), (2, 2));
        assert_eq!(layout(4, 4, 768, 432), (2, 2));
        assert_eq!(layout(9, 9, 768, 432), (3, 3));
        assert_eq!(layout(9, 5, 512, 768), (3, 2));
        // 4 and 6 show a frame as big; 9 smaller. The sheet's longest side stays 1024.
        let ((w6p, _), (w4p, _)) = (cell_size(6, 512, 768), cell_size(4, 512, 768));
        assert!(w6p.abs_diff(w4p) <= 4, "{w6p} {w4p}");
        let (w9, _) = cell_size(9, 768, 432);
        let (w6, _) = cell_size(6, 768, 432);
        assert!(w9 < w6 && w6 <= 506, "{w9} {w6}");
    }

    #[test]
    fn setups_keep_their_own_files_and_closer_rates() {
        let two = Setup::default();
        let nine = Setup { per_sheet: 9, ..two };
        assert_eq!(two.tag(), "2fps");
        assert_eq!(nine.tag(), "2fps-9a-sheet");
        assert_ne!(saved_path(Path::new("v.mp4"), two), saved_path(Path::new("v.mp4"), nine));
        assert_eq!(Setup { per_sheet: 7, ..two }.sheet_size(), PER_SHEET);
        assert_eq!(two.closer_fps(), 6.0);
        assert_eq!(Setup { fps: 4.0, ..two }.closer_fps(), 8.0);
        assert_eq!(Setup { fps: 8.0, ..two }.closer_fps(), 12.0);
        // A setup saved before frames per sheet existed reads as 6.
        let old: Setup = serde_json::from_str(r#"{"fps": 3.0, "closer": 2}"#).expect("old setup");
        assert_eq!(old.per_sheet, PER_SHEET);
    }

    #[test]
    fn a_sheet_has_its_frames_and_labels() {
        let dir = std::env::temp_dir().join(format!("bh3-sheet-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let colors = [[200u8, 30, 30], [30, 200, 30], [30, 30, 200], [200, 200, 30], [30, 200, 200], [200, 30, 200]];
        let frames: Vec<PathBuf> = colors
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let p = dir.join(format!("f{i}.jpg"));
                RgbImage::from_pixel(512, 768, Rgb(*c)).save(&p).expect("frame");
                p
            })
            .collect();
        let out = dir.join("sheet.jpg");
        let marks = [None, None, None, None, Some(2), None];
        make_sheet(&frames, &[0.0, 0.5, 1.0, 1.5, 2.0, 2.5], &marks, 6, &out).expect("sheet");
        let sheet = image::open(&out).expect("open").to_rgb8();
        let (w, h) = sheet.dimensions();
        assert!(w <= SHEET_SIDE && h <= SHEET_SIDE && w > 900, "{w}x{h}");
        // The middle of the fifth frame (row 2, column 2) is its colour; a label's corner is black.
        let (cw, ch) = ((w - 4 * GAP) / 3, (h - 3 * GAP) / 2);
        let px = sheet.get_pixel(GAP * 2 + cw + cw / 2, GAP * 2 + ch + ch / 2);
        assert!(px[1] > 150 && px[2] > 150 && px[0] < 80, "{px:?}");
        let label = sheet.get_pixel(GAP + 6, GAP + 6);
        assert!(label[0] < 40 && label[1] < 40, "{label:?}");
        // The fifth frame starts shot 2: a yellow border; the first frame has none.
        let edge = sheet.get_pixel(GAP * 2 + cw + cw / 2, GAP * 2 + ch + 2);
        assert!(edge[0] > 200 && edge[1] > 170 && edge[2] < 90, "{edge:?}");
        let plain = sheet.get_pixel(GAP + cw / 2, GAP + 2);
        assert!(plain[0] > 150 && plain[1] < 80, "{plain:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
