//! Frames: every frame of a video explained by Bonsai - what is visible in it and what changed
//! since the frame before - so the whole motion is written down, not guessed from a few stills.
//!
//! - [`decode`]: every frame of the video as a small JPEG ([`crate::video::playback_frames`], the
//!   longest side [`DEFAULT_SIDE`] px: ~180 vision tokens a frame instead of ~1,000).
//! - [`kept_frames`]: the frames looked at, at the video's own rate or a lower one (the frame
//!   nearest each step, as ffmpeg's `fps` filter keeps them); [`held_frame`] is what a player at
//!   that rate shows at a time.
//! - [`batch_messages`]: one request shows Bonsai a run of kept frames (and the kept frame before
//!   them, to compare with); [`parse_answer`] reads its `Frame N` / `Details:` / `Changed:` blocks.
//!   With "full details every N frames" the frames between only get `Changed:`.
//! - [`FrameNotes`]: the explanations, saved in the video's frame folder per rate after every
//!   request ([`notes_path`]), so a stopped run goes on where it was.
//! - [`Cuts`]: the video's cuts (found by ffmpeg or set by hand) and the shots left out, saved per
//!   video. A request never compares frames across a cut: the first frame of a shot is asked as
//!   a new shot.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Context;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ImageAttachment, Role};
use crate::video::{self, PlayFrames, VideoInfo};

/// Longest side (px) of the frames shown to Bonsai.
pub const DEFAULT_SIDE: u32 = 512;
/// The sizes offered.
pub const SIDES: [u32; 3] = [384, 512, 768];
/// Frames explained in one request.
pub const DEFAULT_BATCH: usize = 6;
pub const BATCHES: std::ops::RangeInclusive<usize> = 1..=12;
/// The lower rates offered (and any whole number in [`RATES`]).
pub const RATE_PRESETS: [u32; 5] = [24, 16, 12, 8, 6];
pub const RATES: std::ops::RangeInclusive<u32> = 1..=60;
/// Answer tokens allowed per frame in full (three tracks are ~250-400 tokens), and per frame in
/// the short form.
pub const TOKENS_PER_FRAME: u32 = 480;
pub const TOKENS_PER_CHANGE: u32 = 200;
pub const TEMPERATURE: f32 = 0.2;

/// How far back (seconds) the camera's reference frame is: one frame to the next, a slow zoom is a
/// few pixels; over a second it shows (a move that turns back sooner shows in the framing every
/// frame's Camera track writes down).
pub const CAMERA_REF_S: f32 = 1.0;
/// A reference closer than this to the first frame asked adds nothing.
const CAMERA_REF_MIN_S: f32 = 0.2;

pub const SYSTEM_PROMPT: &str = "You explain a video frame by frame for someone who writes prompts for a video \
model and needs the exact motion. You see frames of the video in time order. For every frame you are asked \
about, you write three tracks: the people (how they look, their pose and what moved), the camera (the framing \
and how the camera moved relative to the people) and the environment (the place, background and light, and \
what changed in them). You describe only what the pictures show, in plain words, and never guess what happens \
outside them.";

/// What a frame's three tracks cover (in the request): in full, and short (a frame between full ones).
const CHARACTER_ASK: &str = "each person (Subject 1, Subject 2, ... in the order they first appear): how they \
look - hair, face and expression, body, the clothing and how it sits - and their whole pose: the head, each arm, \
hand and fingers, the shoulders, chest and torso, the hips, each leg and foot; then what moved since the frame \
before (which body parts, which way, how much) and what that movement did to the clothing, the body and the hair";
const CHARACTER_SHORT: &str = "only what each person moved since the frame before (which body parts, which way, \
how much) and what it did to the clothing, the body and the hair; \"Nothing visible\" when nothing moved";
const CAMERA_ASK: &str = "the framing of this frame - the shot size, which part of each person is in the \
picture from top to bottom (for example head to mid-thigh, or head to feet), about how much of the picture's \
height the person fills (a percentage), where they are in the picture (left, centre, right; high or low), the \
camera's angle and height - then how the camera \
moved relative to the people: zooming in or out on Subject 1, pushing in or pulling back, following Subject 1, \
panning, tilting, rising, lowering, or holding still";
const CAMERA_SHORT: &str = "the framing in a few words (shot size, which part of the person is in the picture, \
how much of the height they fill as a percentage, where they are in the picture) and how the camera moved \
relative to the people, or that it holds still";
const ENVIRONMENT_ASK: &str = "the place, the background and what is in it, the light and the colours; then \
what changed in them (things coming into or leaving the picture as the camera moves, the horizon or the \
background shifting, the light changing)";
const ENVIRONMENT_SHORT: &str =
    "only what changed in the place, background or light; \"Nothing visible\" when nothing changed";

/// One frame's explanation: the three tracks (`character`, `camera`, `environment`), or, in notes
/// written before them, `details` and `changed`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameNote {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub character: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub camera: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub environment: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub changed: String,
    /// Written in the short form (a frame between full ones).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub short: bool,
    /// Typed in by hand (Explain again replaces it).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

impl FrameNote {
    /// Written with the three tracks (not `details` / `changed`).
    pub fn tracked(&self) -> bool {
        !(self.character.trim().is_empty() && self.camera.trim().is_empty() && self.environment.trim().is_empty())
    }

    /// The note as labelled lines (`Character: ...`), the empty ones left out.
    pub fn lines(&self) -> String {
        let fields = [
            ("Character", &self.character),
            ("Camera", &self.camera),
            ("Environment", &self.environment),
            ("Details", &self.details),
            ("Changed", &self.changed),
        ];
        let lines: Vec<String> =
            fields.iter().filter(|(_, v)| !v.trim().is_empty()).map(|(k, v)| format!("{k}: {}", v.trim())).collect();
        lines.join("\n")
    }

    /// A full description (not only a change).
    pub fn full(&self) -> bool {
        if self.tracked() {
            !self.short
        } else {
            !self.details.trim().is_empty()
        }
    }
}

/// A video's frame explanations at one rate, keyed by frame index (0-based, of the whole video).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FrameNotes {
    pub video: PathBuf,
    /// The video's own frame rate.
    pub fps: f32,
    pub count: usize,
    pub side: u32,
    /// The rate looked at (`None`: every frame).
    #[serde(default)]
    pub rate: Option<u32>,
    pub notes: BTreeMap<usize, FrameNote>,
}

impl FrameNotes {
    pub fn new(video: &Path, frames: &PlayFrames, side: u32, rate: Option<u32>) -> Self {
        Self { video: video.to_path_buf(), fps: frames.fps, count: frames.count, side, rate, notes: BTreeMap::new() }
    }

    /// Read the saved notes of `video` at `side` and `rate`, when there are any for the same frames.
    pub fn load(video: &Path, frames: &PlayFrames, side: u32, rate: Option<u32>) -> Self {
        let saved = std::fs::read_to_string(notes_path(video, side, rate))
            .ok()
            .and_then(|text| serde_json::from_str::<FrameNotes>(&text).ok())
            .filter(|n| n.count == frames.count);
        let mut notes = saved.unwrap_or_else(|| Self::new(video, frames, side, rate));
        notes.video = video.to_path_buf();
        notes.rate = rate;
        notes
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = notes_path(&self.video, self.side, self.rate);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self)?;
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))
    }

    /// The time of frame `index` in seconds.
    pub fn time_of(&self, index: usize) -> f32 {
        frame_time(index, self.fps)
    }

    /// The next frames to explain of `kept` (frame indexes in time order): the first unexplained
    /// one and the unexplained ones right after it, at most `batch`.
    pub fn next_batch(&self, kept: &[usize], batch: usize) -> Vec<usize> {
        let Some(first) = kept.iter().position(|i| !self.notes.contains_key(i)) else { return Vec::new() };
        kept[first..].iter().copied().take_while(|i| !self.notes.contains_key(i)).take(batch.max(1)).collect()
    }

    /// How many of `kept` are explained.
    pub fn done_of(&self, kept: &[usize]) -> usize {
        kept.iter().filter(|i| self.notes.contains_key(i)).count()
    }

    /// The kept frame before `index` and its note, when it is explained.
    pub fn previous(&self, kept: &[usize], index: usize) -> Option<(usize, &FrameNote)> {
        let pos = kept.iter().position(|&i| i == index)?;
        let before = *kept.get(pos.checked_sub(1)?)?;
        self.notes.get(&before).map(|n| (before, n))
    }

    /// The last full description written at or before frame `index` (for the text shown with the
    /// frame before a request, when that one only has its change), as labelled lines.
    pub fn details_before(&self, index: usize) -> Option<(usize, String)> {
        self.notes.range(..=index).rev().find(|(_, n)| n.full()).map(|(i, n)| (*i, n.lines()))
    }

    /// The explanations of `kept` as plain text (`Frame 12 · 0.37 s` headings, and a
    /// `Shot 2 (frames 120 to 245)` heading where a shot starts when the video has cuts).
    pub fn text(&self, kept: &[usize], cuts: &Cuts) -> String {
        let name = self.video.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let (first, last) = (kept.first().map_or(0, |i| i + 1), kept.last().map_or(0, |i| i + 1));
        let rate = match self.rate {
            Some(r) => format!("looked at {r} fps, the video is {:.0} fps", self.fps),
            None => format!("every frame, {:.0} fps", self.fps),
        };
        let mut out = format!("{name}: frames {first} to {last} ({rate})\n");
        let shots = cuts.shots();
        let mut shot_shown = None;
        for i in kept {
            let Some(note) = self.notes.get(i) else { continue };
            let shot = cuts.shot_index(*i);
            if !cuts.at.is_empty() && shot_shown != Some(shot) {
                shot_shown = Some(shot);
                let (a, b) = shots.get(shot).copied().unwrap_or((*i, *i));
                out.push_str(&format!("\n=== Shot {} (frames {} to {}) ===\n", shot + 1, a + 1, b + 1));
            }
            out.push_str(&format!("\nFrame {} · {:.2} s\n{}\n", i + 1, self.time_of(*i), note.lines()));
        }
        out
    }

    /// The explanations of `kept` as JSON: the video (path, rate, frame count, size, length) and
    /// per frame its number from 1, shot from 1, time, the picture's [`frame_code`] (`code`, from
    /// `code_of`, so a load can check the frames are the same) and the three tracks (`character`,
    /// `camera`, `environment`, with `short` for a short one) or, for older notes, `details` and
    /// `changed`.
    pub fn json(
        &self,
        kept: &[usize],
        cuts: &Cuts,
        info: Option<&VideoInfo>,
        code_of: impl Fn(usize) -> Option<u64>,
    ) -> String {
        let frames: Vec<serde_json::Value> = kept
            .iter()
            .filter_map(|i| self.notes.get(i).map(|n| (i, n)))
            .map(|(i, n)| {
                let mut v = serde_json::json!({
                    "frame": i + 1,
                    "shot": cuts.shot_index(*i) + 1,
                    "time_s": (self.time_of(*i) * 1000.0).round() / 1000.0,
                });
                if let Some(code) = code_of(*i) {
                    v["code"] = serde_json::Value::from(code_text(code));
                }
                let fields = [
                    ("character", &n.character),
                    ("camera", &n.camera),
                    ("environment", &n.environment),
                    ("details", &n.details),
                    ("changed", &n.changed),
                ];
                for (k, text) in fields {
                    if !text.trim().is_empty() {
                        v[k] = serde_json::Value::from(text.trim());
                    }
                }
                if n.tracked() && n.short {
                    v["short"] = serde_json::Value::from(true);
                }
                v
            })
            .collect();
        let mut doc = serde_json::json!({
            "format": EXPORT_FORMAT,
            "video": self.video,
            "fps": self.fps,
            "rate": self.rate,
            "frames_total": self.count,
            "side": self.side,
        });
        if let Some(i) = info {
            doc["width"] = serde_json::Value::from(i.width);
            doc["height"] = serde_json::Value::from(i.height);
            doc["length_s"] = serde_json::Value::from((i.length_s * 1000.0).round() / 1000.0);
        }
        doc["frames"] = serde_json::Value::from(frames);
        serde_json::to_string_pretty(&doc).unwrap_or_default()
    }
}

/// The JSON layout [`FrameNotes::json`] writes (2: with the video's facts and the frame codes).
pub const EXPORT_FORMAT: u32 = 2;
/// Two frame codes this close (differing bits) are the same picture (another size, another encode).
pub const CODE_TOLERANCE: u32 = 10;

/// A frame picture's fingerprint: its 8x8 grey average hash (the same picture at another size or
/// after a re-encode gives nearly the same code; another picture a far one). `None` when the file
/// cannot be read.
pub fn frame_code(path: &Path) -> Option<u64> {
    let small = image::open(path).ok()?.resize_exact(8, 8, image::imageops::FilterType::Triangle).to_luma8();
    let px: Vec<u32> = small.pixels().map(|p| u32::from(p[0])).collect();
    let mean = px.iter().sum::<u32>() / px.len().max(1) as u32;
    Some(px.iter().enumerate().fold(0u64, |code, (k, &v)| if v > mean { code | (1 << k) } else { code }))
}

pub fn code_text(code: u64) -> String {
    format!("{code:016x}")
}

pub fn codes_match(a: u64, b: u64) -> bool {
    (a ^ b).count_ones() <= CODE_TOLERANCE
}

/// One frame of a saved JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportFrame {
    /// Frame index (0-based).
    pub index: usize,
    pub shot: Option<usize>,
    pub code: Option<u64>,
    pub note: FrameNote,
}

/// A JSON the Frames page saved, read back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Export {
    pub video: PathBuf,
    pub fps: f32,
    pub rate: Option<u32>,
    pub frames_total: Option<usize>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub length_s: Option<f32>,
    pub frames: Vec<ExportFrame>,
}

impl Export {
    /// The cuts its shot numbers give (a cut where the shot number goes up), when it has them.
    pub fn cuts(&self) -> Vec<usize> {
        self.frames
            .windows(2)
            .filter(|w| matches!((w[0].shot, w[1].shot), (Some(a), Some(b)) if b > a))
            .map(|w| w[1].index)
            .collect()
    }
}

/// Read a JSON the Frames page saved (any format: the frame codes and the video's facts are
/// optional).
pub fn parse_export(text: &str) -> anyhow::Result<Export> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).context("this is not a JSON file")?;
    let list = v
        .get("frames")
        .and_then(|f| f.as_array())
        .context("this is not the JSON the Frames page saves (no \"frames\" list)")?;
    let text_of = |f: &serde_json::Value, k: &str| f.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
    let mut frames: Vec<ExportFrame> = Vec::new();
    for f in list {
        let Some(number) = f.get("frame").and_then(|n| n.as_u64()).filter(|n| *n > 0) else { continue };
        let note = FrameNote {
            character: text_of(f, "character"),
            camera: text_of(f, "camera"),
            environment: text_of(f, "environment"),
            details: text_of(f, "details"),
            changed: text_of(f, "changed"),
            short: f.get("short").and_then(|s| s.as_bool()).unwrap_or(false),
            edited: false,
        };
        if note.lines().is_empty() {
            continue;
        }
        let code = f.get("code").and_then(|c| c.as_str()).and_then(|c| u64::from_str_radix(c, 16).ok());
        let shot = f.get("shot").and_then(|s| s.as_u64()).map(|s| s as usize);
        frames.push(ExportFrame { index: number as usize - 1, shot, code, note });
    }
    if frames.is_empty() {
        anyhow::bail!("the JSON has no explained frames");
    }
    frames.sort_by_key(|f| f.index);
    frames.dedup_by_key(|f| f.index);
    let num = |k: &str| v.get(k).and_then(|x| x.as_f64());
    Ok(Export {
        video: v.get("video").and_then(|p| p.as_str()).map(PathBuf::from).unwrap_or_default(),
        fps: num("fps").unwrap_or(0.0) as f32,
        rate: v.get("rate").and_then(|r| r.as_u64()).map(|r| r as u32),
        frames_total: num("frames_total").map(|n| n as usize),
        width: num("width").map(|n| n as u32),
        height: num("height").map(|n| n as u32),
        length_s: num("length_s").map(|n| n as f32),
        frames,
    })
}

/// How well a saved JSON fits the video it is loaded for.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Check {
    /// What does not fit the video (frame count, rate, size, frames past its end).
    pub problems: Vec<String>,
    /// Frames whose picture code matches, and the ones (indexes) whose does not.
    pub matched: usize,
    pub mismatched: Vec<usize>,
    /// Frames without a code (an older JSON) or whose picture could not be read.
    pub unchecked: usize,
}

impl Check {
    /// Everything fits.
    pub fn ok(&self) -> bool {
        self.problems.is_empty() && self.mismatched.is_empty()
    }

    /// One line for the page.
    pub fn summary(&self) -> String {
        let total = self.matched + self.mismatched.len() + self.unchecked;
        match (self.mismatched.is_empty(), self.matched, self.unchecked) {
            (true, m, 0) if m == total => format!("All {total} frames match the video."),
            (true, 0, _) => {
                format!("{total} frames: this JSON has no frame codes, so only the count and rate are checked.")
            }
            (true, m, u) => format!("{m} frames match; {u} could not be checked."),
            (false, _, _) => format!(
                "{} of {total} frames do not match the video: frame {}.",
                self.mismatched.len(),
                frame_ranges(&self.mismatched)
            ),
        }
    }
}

/// `120-138, 140` (frame numbers from 1) of indexes.
pub fn frame_ranges(frames: &[usize]) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut k = 0;
    while k < frames.len() {
        let start = frames[k];
        let mut end = start;
        while k + 1 < frames.len() && frames[k + 1] == end + 1 {
            k += 1;
            end = frames[k];
        }
        out.push(if end > start { format!("{}-{}", start + 1, end + 1) } else { format!("{}", start + 1) });
        k += 1;
    }
    out.join(", ")
}

/// Check `export` against the video it is loaded for: `info` and its decoded frames' `count` and
/// `fps`, and each frame's picture code (`code_of`) against the one saved.
pub fn check_export(
    export: &Export,
    info: &VideoInfo,
    count: usize,
    fps: f32,
    code_of: impl Fn(usize) -> Option<u64>,
) -> Check {
    let mut check = Check::default();
    if let Some(total) = export.frames_total.filter(|t| *t != count) {
        check.problems.push(format!("The JSON is for a video of {total} frames; this one has {count}."));
    }
    if export.fps > 0.0 && fps > 0.0 && (export.fps - fps).abs() > 0.05 {
        check.problems.push(format!("The JSON's video is {:.2} fps; this one is {fps:.2} fps.", export.fps));
    }
    if let (Some(w), Some(h)) = (export.width, export.height) {
        if (w, h) != (info.width, info.height) {
            check.problems.push(format!("The JSON's video is {w}x{h}; this one is {}x{}.", info.width, info.height));
        }
    }
    let past: Vec<usize> = export.frames.iter().map(|f| f.index).filter(|&i| i >= count).collect();
    if !past.is_empty() {
        check.problems.push(format!("Frame {} is past the end of this video.", frame_ranges(&past)));
    }
    for f in export.frames.iter().filter(|f| f.index < count) {
        match (f.code, code_of(f.index)) {
            (Some(saved), Some(now)) if codes_match(saved, now) => check.matched += 1,
            (Some(_), Some(_)) => check.mismatched.push(f.index),
            _ => check.unchecked += 1,
        }
    }
    check
}

/// A video's cuts and the shots left out, saved per video ([`cuts_path`]). Frames are indexes of
/// the whole video at its own rate; a cut is the first frame of a new shot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Cuts {
    /// The video's frame count (saved cuts of another decode of the video are not used).
    pub count: usize,
    /// The first frame of every shot after the first (sorted, each above 0 and below `count`).
    pub at: Vec<usize>,
    /// The shots left out, by their first frame (0 for the first shot).
    #[serde(default)]
    pub off: BTreeSet<usize>,
}

impl Cuts {
    pub fn new(count: usize) -> Self {
        Self { count, ..Self::default() }
    }

    /// The saved cuts of `video`, when they are for the same frames.
    pub fn load(video: &Path, count: usize) -> Self {
        std::fs::read_to_string(cuts_path(video))
            .ok()
            .and_then(|text| serde_json::from_str::<Cuts>(&text).ok())
            .filter(|c| c.count == count)
            .map(|mut c| {
                c.tidy();
                c
            })
            .unwrap_or_else(|| Self::new(count))
    }

    pub fn save(&self, video: &Path) -> anyhow::Result<()> {
        let path = cuts_path(video);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Sorted and unique, inside the video; left-out shots that no longer start a shot dropped.
    fn tidy(&mut self) {
        let count = self.count;
        self.at.retain(|&f| f > 0 && f < count);
        self.at.sort_unstable();
        self.at.dedup();
        let at = self.at.clone();
        self.off.retain(|s| *s == 0 || at.binary_search(s).is_ok());
    }

    /// A cut before `frame` (it starts a shot). False when there is one already.
    pub fn add(&mut self, frame: usize) -> bool {
        if frame == 0 || frame >= self.count || self.at.binary_search(&frame).is_ok() {
            return false;
        }
        self.at.push(frame);
        self.tidy();
        true
    }

    /// Remove the cut before `frame` (its shot joins the one before).
    pub fn remove(&mut self, frame: usize) -> bool {
        let Ok(pos) = self.at.binary_search(&frame) else { return false };
        self.at.remove(pos);
        self.off.remove(&frame);
        true
    }

    /// The cuts of ffmpeg's cut times (seconds; cuts closer than [`video::MIN_SHOT_S`] dropped), in
    /// place of all cuts. Every shot is used again.
    pub fn set_found(&mut self, times: &[f32], fps: f32) {
        let length = frame_time(self.count, fps);
        let starts = video::shot_starts(times, length);
        self.at = starts.iter().skip(1).map(|t| (t * fps).round() as usize).collect();
        self.off.clear();
        self.tidy();
    }

    /// The shots as (first frame, last frame).
    pub fn shots(&self) -> Vec<(usize, usize)> {
        let mut firsts = vec![0];
        firsts.extend(self.at.iter().copied());
        firsts
            .iter()
            .enumerate()
            .map(|(k, &a)| (a, firsts.get(k + 1).map_or(self.count.saturating_sub(1), |n| n - 1)))
            .collect()
    }

    /// The shot `frame` is in (0-based).
    pub fn shot_index(&self, frame: usize) -> usize {
        self.at.partition_point(|&c| c <= frame)
    }

    /// The first frame of the shot `frame` is in.
    pub fn shot_first(&self, frame: usize) -> usize {
        match self.shot_index(frame) {
            0 => 0,
            k => self.at[k - 1],
        }
    }

    /// `frame` is the first frame of a shot after a cut.
    pub fn starts_shot(&self, frame: usize) -> bool {
        frame > 0 && self.at.binary_search(&frame).is_ok()
    }

    /// The shot of `frame` is used (not left out).
    pub fn used(&self, frame: usize) -> bool {
        !self.off.contains(&self.shot_first(frame))
    }

    /// Use or leave out the shot that starts at `first`.
    pub fn set_used(&mut self, first: usize, used: bool) {
        if used {
            self.off.remove(&first);
        } else {
            self.off.insert(first);
        }
    }
}

/// Where a video's cuts are saved: its frame folder ([`video::frames_dir`]).
pub fn cuts_path(video: &Path) -> PathBuf {
    video::frames_dir(video).join("cuts.json")
}

/// Seconds of frame `index` at `fps`.
pub fn frame_time(index: usize, fps: f32) -> f32 {
    if fps > 0.0 {
        index as f32 / fps
    } else {
        0.0
    }
}

/// The rate a run looks at: `rate`, unless it is not lower than the video's own.
pub fn effective_rate(fps: f32, rate: Option<u32>) -> Option<u32> {
    rate.filter(|&r| r > 0 && (r as f32) < fps - 0.01)
}

/// The frames of a video of `count` frames at `fps` that are looked at `rate` frames a second:
/// the frame nearest each step of 1/rate s (every frame without a lower rate).
pub fn kept_frames(count: usize, fps: f32, rate: Option<u32>) -> Vec<usize> {
    let Some(rate) = effective_rate(fps, rate) else { return (0..count).collect() };
    let length = count as f32 / fps;
    let mut out: Vec<usize> = Vec::new();
    let mut k = 0u32;
    loop {
        let t = k as f32 / rate as f32;
        if t >= length - 1e-4 {
            break;
        }
        let i = ((t * fps).round() as usize).min(count.saturating_sub(1));
        if out.last() != Some(&i) {
            out.push(i);
        }
        k += 1;
    }
    out
}

/// The frame a player at `rate` shows at `time_s`: the kept frame of the step `time_s` is in.
pub fn held_frame(count: usize, fps: f32, rate: Option<u32>, time_s: f32) -> usize {
    let last = count.saturating_sub(1);
    match effective_rate(fps, rate) {
        None => ((time_s.max(0.0) * fps + 1e-3).floor() as usize).min(last),
        Some(rate) => {
            let step = (time_s.max(0.0) * rate as f32 + 1e-3).floor();
            (((step / rate as f32) * fps).round() as usize).min(last)
        }
    }
}

/// Whether the frame at position `pos` of the kept frames gets details (`every` 1: all of them).
pub fn gets_details(pos: usize, every: usize) -> bool {
    every <= 1 || pos.is_multiple_of(every)
}

/// Where a video's notes at `side` and `rate` are saved: its frame folder ([`video::frames_dir`]).
pub fn notes_path(video: &Path, side: u32, rate: Option<u32>) -> PathBuf {
    let rate = rate.map_or_else(|| "all".to_string(), |r| format!("{r}fps"));
    video::frames_dir(video).join(format!("frame-notes-{side}-{rate}.json"))
}

/// The frame height that makes the longest side `side` px (even, as ffmpeg's scale needs).
pub fn frame_height(info: &VideoInfo, side: u32) -> u32 {
    if info.portrait() || info.width == 0 {
        return side;
    }
    let h = (side as f32 * info.height as f32 / info.width as f32).round() as u32;
    (h.max(2) / 2) * 2
}

/// Every frame of `video` as a JPEG whose longest side is `side` (decoded once and reused).
pub fn decode(ffmpeg: &Path, video: &Path, side: u32) -> anyhow::Result<(VideoInfo, PlayFrames)> {
    let info = video::probe(ffmpeg, video)?;
    let frames = video::playback_frames(ffmpeg, video, frame_height(&info, side))?;
    Ok((info, frames))
}

/// The sampling for a request of `full` frames with details and `changes` with only their
/// change: thinking xhigh with room for it ([`crate::gen::thinking_step`]).
pub fn params(full: usize, changes: usize) -> GenParams {
    crate::gen::thinking_step(GenParams {
        temperature: TEMPERATURE,
        max_tokens: TOKENS_PER_FRAME * full as u32 + TOKENS_PER_CHANGE * changes as u32 + 120,
        ..GenParams::default()
    })
}

/// A pixel step bigger than this (of 255, grey) counts as changed.
const CHANGED_STEP: u8 = 25;
/// Less than this share of the picture changed: the same picture (a repeated frame or noise).
const SAME_PCT: f32 = 0.3;
/// The 3x3 parts of a picture, as seen in it.
const PARTS: [&str; 9] =
    ["top left", "top", "top right", "left side", "middle", "right side", "bottom left", "bottom", "bottom right"];

/// How much changed between two frames, measured from their pixels (Bonsai alone missed small
/// moves between frames 1/30 s apart, and repeated frames).
#[derive(Debug, Clone, PartialEq)]
pub struct Motion {
    /// Share of the picture that changed (%).
    pub changed_pct: f32,
    /// Where most of it is ([`PARTS`] names, most first).
    pub parts: Vec<&'static str>,
}

impl Motion {
    /// The line for the request.
    pub fn line(&self, from: usize, to: usize) -> String {
        if self.changed_pct < SAME_PCT {
            return format!("frame {} looks the same as frame {} (a repeated frame)", to + 1, from + 1);
        }
        let parts = match self.parts.as_slice() {
            [] => String::new(),
            [one] => format!(", most in the {one}"),
            [rest @ .., last] => format!(", most in the {} and the {last}", rest.join(", the ")),
        };
        format!("from frame {} to {}, {:.1} % of the picture changed{parts}", from + 1, to + 1, self.changed_pct)
    }
}

/// [`Motion`] from frame picture `a` to `b` (`None` when one cannot be read or their sizes differ).
pub fn measure(a: &Path, b: &Path) -> Option<Motion> {
    let a = image::open(a).ok()?.to_luma8();
    let b = image::open(b).ok()?.to_luma8();
    if a.dimensions() != b.dimensions() || a.width() < 3 || a.height() < 3 {
        return None;
    }
    let (w, h) = a.dimensions();
    let mut cells = [0u32; 9];
    let mut changed = 0u32;
    for (x, y, pa) in a.enumerate_pixels() {
        if pa[0].abs_diff(b.get_pixel(x, y)[0]) > CHANGED_STEP {
            changed += 1;
            let cell = (y * 3 / h).min(2) * 3 + (x * 3 / w).min(2);
            cells[cell as usize] += 1;
        }
    }
    let changed_pct = changed as f32 * 100.0 / (w * h) as f32;
    let top = cells.iter().copied().max().unwrap_or(0);
    let mut order: Vec<usize> = (0..9).filter(|&c| top > 0 && cells[c] * 2 >= top).collect();
    order.sort_by_key(|&c| std::cmp::Reverse(cells[c]));
    let parts = if changed_pct < SAME_PCT { Vec::new() } else { order.into_iter().take(3).map(|c| PARTS[c]).collect() };
    Some(Motion { changed_pct, parts })
}

/// [`measure`] for each of `batch` against the kept frame before it (none for the video's first
/// frame and across a cut).
pub fn batch_motion(frames: &PlayFrames, kept: &[usize], batch: &[usize], cuts: &Cuts) -> Vec<Option<(usize, Motion)>> {
    batch
        .iter()
        .map(|&i| {
            let pos = kept.iter().position(|&k| k == i)?;
            let before = *kept.get(pos.checked_sub(1)?)?;
            if cuts.shot_index(before) != cuts.shot_index(i) {
                return None;
            }
            measure(&frames.frame(before), &frames.frame(i)).map(|m| (before, m))
        })
        .collect()
}

/// One request within one shot: `batch` up to its first frame in another shot, the kept frame
/// before them when it is in the same shot, and the shot number (from 1) when the first frame
/// begins a shot after a cut.
pub fn request_frames(kept: &[usize], batch: &[usize], cuts: &Cuts) -> (Vec<usize>, Option<usize>, Option<usize>) {
    let Some(&first) = batch.first() else { return (Vec::new(), None, None) };
    let shot = cuts.shot_index(first);
    let frames: Vec<usize> = batch.iter().copied().take_while(|&i| cuts.shot_index(i) == shot).collect();
    let before = kept.iter().position(|&k| k == first).and_then(|p| p.checked_sub(1)).map(|p| kept[p]);
    match before {
        Some(b) if cuts.shot_index(b) == shot => (frames, Some(b), None),
        _ if shot > 0 => (frames, None, Some(shot + 1)),
        _ => (frames, None, None),
    }
}

/// The camera's reference for a request starting at `first`: the kept frame about
/// [`CAMERA_REF_S`] before it in the same shot (the shot's first frame when the shot began
/// later), before `previous`; `None` when there is none at least [`CAMERA_REF_MIN_S`] back.
pub fn camera_ref(kept: &[usize], first: usize, previous: Option<usize>, cuts: &Cuts, fps: f32) -> Option<usize> {
    let shot_first = cuts.shot_first(first);
    let (t0, limit) = (frame_time(first, fps), previous.unwrap_or(first));
    let target = t0 - CAMERA_REF_S;
    kept.iter()
        .copied()
        .filter(|&k| k >= shot_first && k < limit && t0 - frame_time(k, fps) >= CAMERA_REF_MIN_S - 1e-4)
        .min_by(|a, b| (frame_time(*a, fps) - target).abs().total_cmp(&(frame_time(*b, fps) - target).abs()))
}

/// One request: what it asks about.
#[derive(Debug, Clone, PartialEq)]
pub struct Batch<'a> {
    /// The frames (indexes, in time order).
    pub frames: &'a [usize],
    /// Which of them get the full form (the rest the short one).
    pub full: &'a [bool],
    /// Per frame: what changed since the kept frame before it, measured ([`measure`]).
    pub motion: &'a [Option<(usize, Motion)>],
    /// A frame about a second earlier in the shot, shown first for the camera only.
    pub camera_ref: Option<usize>,
    /// The kept frame before them, shown first to compare with (explained or not).
    pub previous: Option<usize>,
    /// The last full description written at or before `previous` (frame index, text).
    pub context: Option<(usize, &'a str)>,
    /// The video's frame rate, and the rate looked at (`None`: every frame).
    pub fps: f32,
    pub rate: Option<u32>,
    /// The first frame starts this shot (from 1) right after a cut: nothing before it is shown.
    pub new_shot: Option<usize>,
}

/// The request for `batch`, with the pictures of `frames`.
pub fn batch_messages(frames: &PlayFrames, batch: &Batch) -> anyhow::Result<Vec<ChatMessage>> {
    if batch.frames.is_empty() {
        anyhow::bail!("no frames to explain");
    }
    let mut images = Vec::new();
    for p in [batch.camera_ref, batch.previous].into_iter().flatten() {
        images.push(ImageAttachment::from_file(&frames.frame(p))?);
    }
    for &i in batch.frames {
        images.push(ImageAttachment::from_file(&frames.frame(i))?);
    }
    Ok(vec![
        ChatMessage::new(Role::System, SYSTEM_PROMPT),
        ChatMessage { images_first: true, images, ..ChatMessage::new(Role::User, batch_text(batch)) },
    ])
}

/// `13, 15, 18` or `13 to 18` (frame numbers from 1).
fn frame_list(frames: &[usize]) -> String {
    let consecutive = frames.windows(2).all(|w| w[1] == w[0] + 1);
    match frames {
        [one] => format!("{}", one + 1),
        [first, .., last] if consecutive => format!("{} to {}", first + 1, last + 1),
        _ => frames.iter().map(|i| (i + 1).to_string()).collect::<Vec<_>>().join(", "),
    }
}

/// The text of [`batch_messages`].
pub fn batch_text(b: &Batch) -> String {
    let (first, last) = (b.frames[0], b.frames[b.frames.len() - 1]);
    let t = |i: usize| frame_time(i, b.fps);
    let gap = match effective_rate(b.fps, b.rate) {
        Some(r) => format!(", 1/{r} s apart"),
        None if b.fps > 0.0 => format!(", 1/{:.0} s apart", b.fps),
        None => String::new(),
    };
    let mut out = String::new();
    let mut picture = 1;
    if let Some(r) = b.camera_ref {
        out.push_str(&format!(
            "Picture {picture} is frame {} ({:.2} s), about a second earlier in the same shot, only for the \
             camera: compare it with the frames below to see whether the camera zoomed, pushed in, pulled back, \
             panned, tilted, rose or lowered.\n\n",
            r + 1,
            t(r)
        ));
        picture += 1;
    }
    if let Some(p) = b.previous {
        out.push_str(&format!(
            "Picture {picture} is frame {} ({:.2} s), the frame before, only to compare with.",
            p + 1,
            t(p)
        ));
        match b.context {
            Some((c, text)) if c == p => out.push_str(&format!(" It was explained as:\n{text}\n\n")),
            Some((c, text)) => out.push_str(&format!(" Frame {} was explained as:\n{text}\n\n", c + 1)),
            None => out.push_str("\n\n"),
        }
        picture += 1;
    }
    if b.frames.len() == 1 {
        out.push_str(&format!("Picture {picture} is frame {} ({:.2} s).\n\n", first + 1, t(first)));
    } else {
        out.push_str(&format!(
            "Pictures {picture} to {} are frames {} ({:.2} s to {:.2} s{gap}), in time order.\n\n",
            picture + b.frames.len() - 1,
            frame_list(b.frames),
            t(first),
            t(last)
        ));
    }
    let what = if b.frames.len() == 1 {
        format!("frame {}", first + 1)
    } else {
        format!("each of frames {}, in order", frame_list(b.frames))
    };
    let full: Vec<usize> = b.frames.iter().zip(b.full).filter(|(_, f)| **f).map(|(i, _)| *i).collect();
    let short: Vec<usize> = b.frames.iter().zip(b.full).filter(|(_, f)| !**f).map(|(i, _)| *i).collect();
    out.push_str(&format!("For {what}, answer in exactly this form:\n\n"));
    if let Some(&f) = full.first() {
        out.push_str(&format!(
            "Frame {} ({:.2} s)\nCharacter: {CHARACTER_ASK}.\nCamera: {CAMERA_ASK}.\nEnvironment: \
             {ENVIRONMENT_ASK}.\n\n",
            f + 1,
            t(f)
        ));
    }
    if let Some(&s) = short.first() {
        out.push_str(&format!(
            "Frame {} ({:.2} s)\nCharacter: {CHARACTER_SHORT}.\nCamera: {CAMERA_SHORT}.\nEnvironment: \
             {ENVIRONMENT_SHORT}.\n\n",
            s + 1,
            t(s)
        ));
    }
    if !full.is_empty() && !short.is_empty() {
        out.push_str(&format!(
            "Use the long form for frame {}; the short form for frame {}.\n",
            frame_list(&full),
            frame_list(&short)
        ));
    }
    let measured: Vec<String> =
        b.frames.iter().zip(b.motion).filter_map(|(&i, m)| m.as_ref().map(|(from, m)| m.line(*from, i))).collect();
    if !measured.is_empty() {
        out.push_str(&format!(
            "Measured from the pixels: {}. Where the picture changed, find what moved there, even a small move of a \
             hand, the head, the hips, the chest or the hair, and say which way and how much; where it looks the \
             same, write \"Nothing visible\". When the whole picture moves or changes size together (the person, \
             the background and the edges), that is the camera, not the person.\n",
            measured.join("; ")
        ));
    }
    if b.previous.is_none() && first == 0 {
        out.push_str("Frame 1 is the start of the video: nothing came before it, so write no movement for it.\n");
    } else if let (None, Some(shot)) = (b.previous, b.new_shot) {
        out.push_str(&format!(
            "Frame {} is the first frame of shot {shot}, right after a cut to another shot: begin its Camera with \
             \"New shot (cut).\" and write no movement for it.\n",
            first + 1
        ));
    } else if b.previous.is_none() {
        out.push_str(&format!("The frame before frame {} is not shown: write no movement for it.\n", first + 1));
    }
    let reference = if b.camera_ref.is_some() { " and with picture 1" } else { "" };
    out.push_str(&format!(
        "Track the camera on its own: compare each frame's framing with the frames before it{reference}. A person \
         who gets smaller in the picture while more of their body and of the place comes into view means the \
         camera pulls back or zooms out, not that the person moved; bigger and less of the body means it pushes \
         in or zooms in; the person and the background sliding together means the camera pans or tilts. Keep each \
         person's name (Subject 1, Subject 2) the same in every frame. Say left and right as seen in the picture. \
         Name body parts plainly. Write full sentences, no lists, no markdown, nothing before the first Frame \
         line.",
    ));
    out
}

/// The `Frame N` blocks of an answer as (frame index, note): `Character:`, `Camera:` and
/// `Environment:` (and the older `Details:` / `Changed:`). Markdown (`**Frame 3**`, `Camera:**`) is
/// tolerated; a block without a label is all character.
pub fn parse_answer(answer: &str) -> Vec<(usize, FrameNote)> {
    static RES: OnceLock<Option<(Regex, Regex)>> = OnceLock::new();
    let Some((head, label)) = RES
        .get_or_init(|| {
            Some((
                Regex::new(r"(?im)^[\s#*_>-]*frame\s+(\d+)\b[^\n]*$").ok()?,
                Regex::new(r"(?i)[*_]*\b(character|characters|camera|environment|details|changed|change|changes)\b[*_]*\s*:[*_]*")
                    .ok()?,
            ))
        })
        .as_ref()
    else {
        return Vec::new();
    };
    let heads: Vec<(usize, usize, usize)> = head
        .captures_iter(answer)
        .filter_map(|c| {
            let m = c.get(0)?;
            let n: usize = c.get(1)?.as_str().parse().ok()?;
            Some((n, m.start(), m.end()))
        })
        .collect();
    let mut out: Vec<(usize, FrameNote)> = Vec::new();
    for (k, &(n, _, body_start)) in heads.iter().enumerate() {
        if n == 0 {
            continue;
        }
        let body_end = heads.get(k + 1).map_or(answer.len(), |h| h.1);
        let body = &answer[body_start..body_end];
        let mut note = FrameNote::default();
        let labels: Vec<_> = label.captures_iter(body).filter_map(|c| Some((c.get(1)?.as_str(), c.get(0)?))).collect();
        if labels.is_empty() {
            note.character = clean(body);
        }
        for (j, (name, m)) in labels.iter().enumerate() {
            let end = labels.get(j + 1).map_or(body.len(), |l| l.1.start());
            let text = clean(&body[m.end()..end]);
            match name.to_ascii_lowercase().as_str() {
                "character" | "characters" => note.character = text,
                "camera" => note.camera = text,
                "environment" => note.environment = text,
                "details" => note.details = text,
                _ => note.changed = text,
            }
        }
        if note.lines().is_empty() {
            continue;
        }
        match out.iter_mut().find(|(i, _)| *i == n - 1) {
            Some(slot) => slot.1 = note,
            None => out.push((n - 1, note)),
        }
    }
    out
}

/// One paragraph: markdown marks and line breaks gone.
fn clean(text: &str) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    words.join(" ").replace("**", "").trim_matches(|c: char| c == '*' || c == '_' || c.is_whitespace()).to_string()
}

/// The notes of an answer that belong to the frames asked for. When the answer was cut off
/// (`finish_reason` `length`), its last frame is dropped (it may be half written).
pub fn notes_for(answer: &str, finish_reason: &str, frames: &[usize]) -> Vec<(usize, FrameNote)> {
    let mut notes: Vec<(usize, FrameNote)> =
        parse_answer(answer).into_iter().filter(|(i, _)| frames.contains(i)).collect();
    if finish_reason == "length" {
        notes.pop();
    }
    notes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(details: &str) -> FrameNote {
        FrameNote { details: details.into(), ..Default::default() }
    }

    #[test]
    fn heights_keep_the_longest_side() {
        let portrait = VideoInfo { length_s: 1.0, fps: 30.0, width: 896, height: 1344 };
        let landscape = VideoInfo { length_s: 1.0, fps: 30.0, width: 1920, height: 1080 };
        assert_eq!(frame_height(&portrait, 512), 512);
        assert_eq!(frame_height(&landscape, 512), 288);
    }

    #[test]
    fn kept_frames_at_lower_rates() {
        assert_eq!(kept_frames(10, 30.0, None).len(), 10);
        // Not lower than the video's own rate: every frame.
        assert_eq!(kept_frames(10, 30.0, Some(30)).len(), 10);
        assert_eq!(kept_frames(10, 24.0, Some(30)).len(), 10);
        // 30 -> 12: every 2.5 frames.
        assert_eq!(kept_frames(10, 30.0, Some(12)), vec![0, 3, 5, 8]);
        // The example clip: 352 frames at 30 fps.
        assert_eq!(kept_frames(352, 30.0, Some(24)).len(), 282);
        assert_eq!(kept_frames(352, 30.0, Some(12)).len(), 141);
        assert_eq!(kept_frames(352, 30.0, Some(6)).len(), 71);
    }

    #[test]
    fn the_player_holds_the_kept_frame() {
        // Every frame: the frame of the time.
        assert_eq!(held_frame(30, 30.0, None, 0.5), 15);
        // At 12 fps a step lasts 1/12 s: 0.05 s is still step 0, 0.09 s is step 1 (frame 3).
        assert_eq!(held_frame(30, 30.0, Some(12), 0.05), 0);
        assert_eq!(held_frame(30, 30.0, Some(12), 0.09), 3);
        assert_eq!(held_frame(30, 30.0, Some(12), 0.17), 5);
        // Every frame shown is a kept one.
        let kept = kept_frames(90, 30.0, Some(8));
        for k in 0..300 {
            assert!(kept.contains(&held_frame(90, 30.0, Some(8), k as f32 / 100.0)));
        }
        assert_eq!(held_frame(30, 30.0, Some(12), 9.0), 29);
    }

    #[test]
    fn details_every_n_frames() {
        assert!((0..5).all(|p| gets_details(p, 1)));
        assert_eq!((0..7).filter(|&p| gets_details(p, 3)).collect::<Vec<_>>(), vec![0, 3, 6]);
    }

    #[test]
    fn next_batch_takes_the_first_unexplained_run() {
        let mut n = FrameNotes { count: 20, fps: 30.0, side: 512, ..Default::default() };
        let all: Vec<usize> = (0..20).collect();
        assert_eq!(n.next_batch(&all, 6), vec![0, 1, 2, 3, 4, 5]);
        for i in [0, 1, 4] {
            n.notes.insert(i, note("x"));
        }
        assert_eq!(n.next_batch(&all, 6), vec![2, 3]);
        assert_eq!(n.next_batch(&all[18..], 6), vec![18, 19]);
        assert_eq!(n.done_of(&all[..5]), 3);
        // Kept frames at a lower rate.
        assert_eq!(n.next_batch(&[0, 3, 5, 8, 10], 2), vec![3, 5]);
        assert_eq!(n.previous(&[0, 3, 5], 3).map(|(i, _)| i), Some(0));
        assert_eq!(n.previous(&[0, 3, 5], 5), None);
        for i in 0..20 {
            n.notes.insert(i, FrameNote::default());
        }
        assert!(n.next_batch(&all, 6).is_empty());
    }

    #[test]
    fn details_before_skips_change_only_frames() {
        let mut n = FrameNotes { count: 10, fps: 30.0, ..Default::default() };
        n.notes.insert(2, note("She stands."));
        n.notes.insert(3, FrameNote { changed: "Hand up.".into(), ..Default::default() });
        assert_eq!(n.details_before(3), Some((2, "Details: She stands.".to_string())));
        assert_eq!(n.details_before(1), None);
    }

    #[test]
    fn parses_the_three_tracks_with_and_without_markdown() {
        let answer = "**Frame 13 (0.43 s)**\n**Character:** Subject 1 stands,\nleft arm raised.\n\
                      **Camera:** Medium shot, head to hips, she fills 90 %; it pulls back.\n\
                      **Environment:** A lake behind her.\n\nFrame 14 (0.47 s)\nCharacter: Nothing visible.\n\
                      Camera: Holds.\nEnvironment: Nothing visible.\n### Frame 15\nShe turns her head.\n\
                      Frame 16\nDetails: Old style.\nChanged: Hand up.";
        let notes = parse_answer(answer);
        assert_eq!(notes.len(), 4);
        assert_eq!(notes[0].0, 12);
        assert_eq!(notes[0].1.character, "Subject 1 stands, left arm raised.");
        assert_eq!(notes[0].1.camera, "Medium shot, head to hips, she fills 90 %; it pulls back.");
        assert_eq!(notes[0].1.environment, "A lake behind her.");
        assert!(notes[0].1.tracked());
        assert_eq!((notes[1].1.character.as_str(), notes[1].1.camera.as_str()), ("Nothing visible.", "Holds."));
        assert_eq!((notes[2].0, notes[2].1.character.as_str()), (14, "She turns her head."));
        assert_eq!((notes[3].1.details.as_str(), notes[3].1.changed.as_str()), ("Old style.", "Hand up."));
        assert!(!notes[3].1.tracked());
        assert_eq!(notes[1].1.lines(), "Character: Nothing visible.\nCamera: Holds.\nEnvironment: Nothing visible.");
    }

    #[test]
    fn a_full_note_is_the_context_and_a_short_one_is_not() {
        let mut n = FrameNotes { count: 10, fps: 30.0, ..Default::default() };
        n.notes.insert(2, FrameNote { character: "Stands.".into(), camera: "Wide.".into(), ..Default::default() });
        n.notes.insert(3, FrameNote { character: "Hand up.".into(), short: true, ..Default::default() });
        assert_eq!(n.details_before(3), Some((2, "Character: Stands.\nCamera: Wide.".to_string())));
    }

    #[test]
    fn the_camera_reference_is_a_second_back_in_the_same_shot() {
        let mut c = Cuts::new(200);
        c.add(100);
        let all: Vec<usize> = (0..200).collect();
        // 30 fps: frame 60 (2.00 s) asks frame 30 (1.00 s), before the frame shown before (59).
        assert_eq!(camera_ref(&all, 60, Some(59), &c, 30.0), Some(30));
        // Shot 2 began at frame 100: frame 110 gets the shot's first frame.
        assert_eq!(camera_ref(&all, 110, Some(109), &c, 30.0), Some(100));
        // Too close to the shot's start, or the first frame of a shot: none.
        assert_eq!(camera_ref(&all, 103, Some(102), &c, 30.0), None);
        assert_eq!(camera_ref(&all, 100, None, &c, 30.0), None);
        // At a lower rate the nearest kept frame.
        let kept = kept_frames(200, 30.0, Some(6));
        assert_eq!(camera_ref(&kept, 60, Some(55), &c, 30.0), Some(30));
    }

    #[test]
    fn a_cut_off_answer_drops_its_last_frame_and_strangers() {
        let answer = "Frame 3\nDetails: a.\nChanged: b.\nFrame 4\nDetails: c.\nChanged: d.\nFrame 9\nDetails: e.";
        let notes = notes_for(answer, "stop", &[2, 3]);
        assert_eq!(notes.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![2, 3]);
        let cut = notes_for(answer, "length", &[2, 3]);
        assert_eq!(cut.iter().map(|(i, _)| *i).collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn the_request_names_the_frames_and_the_one_before() {
        let b = Batch {
            frames: &[12, 13, 14],
            full: &[true, true, true],
            motion: &[None, None, None],
            camera_ref: None,
            previous: Some(11),
            context: Some((11, "She stands.")),
            fps: 30.0,
            rate: None,
            new_shot: None,
        };
        let text = batch_text(&b);
        assert!(text.starts_with("Picture 1 is frame 12 (0.37 s), the frame before, only to compare with. It was"));
        assert!(text.contains("Pictures 2 to 4 are frames 13 to 15 (0.40 s to 0.47 s, 1/30 s apart)"));
        assert!(text.contains("For each of frames 13 to 15, in order"));
        assert!(text.contains("Frame 13 (0.40 s)\nCharacter: each person (Subject 1, Subject 2"));
        assert!(text.contains("\nCamera: the framing of this frame - the shot size, which part of each person"));
        assert!(text.contains("\nEnvironment: the place, the background"));
        assert!(text.contains("Track the camera on its own: compare each frame's framing with the frames before it. A"));
        assert!(!text.contains("short form"));
        assert!(!text.contains("Measured"));
        // With the camera's reference first.
        let b = Batch { camera_ref: Some(0), ..b };
        let text = batch_text(&b);
        assert!(text.starts_with(
            "Picture 1 is frame 1 (0.00 s), about a second earlier in the same shot, only for the camera"
        ));
        assert!(text.contains("Picture 2 is frame 12 (0.37 s), the frame before"));
        assert!(text.contains("Pictures 3 to 5 are frames 13 to 15"));
        assert!(text.contains("with the frames before it and with picture 1."));
        let first = batch_text(&Batch {
            frames: &[0],
            full: &[true],
            motion: &[None],
            camera_ref: None,
            previous: None,
            context: None,
            fps: 30.0,
            rate: None,
            new_shot: None,
        });
        assert!(first.starts_with("Picture 1 is frame 1 (0.00 s)."));
        assert!(first.contains("Frame 1 is the start of the video: nothing came before it"));
    }

    #[test]
    fn a_lower_rate_with_change_only_frames() {
        let moved = Motion { changed_pct: 3.8, parts: vec!["top", "middle"] };
        let same = Motion { changed_pct: 0.1, parts: Vec::new() };
        let b = Batch {
            frames: &[3, 5, 8],
            full: &[true, false, false],
            motion: &[Some((0, moved)), Some((3, same)), None],
            camera_ref: None,
            previous: Some(0),
            context: Some((0, "She stands.")),
            fps: 30.0,
            rate: Some(12),
            new_shot: None,
        };
        let text = batch_text(&b);
        assert!(text.contains(
            "Measured from the pixels: from frame 1 to 4, 3.8 % of the picture changed, most in the top and the \
             middle; frame 6 looks the same as frame 4 (a repeated frame). Where the picture changed"
        ));
        assert!(text.contains("that is the camera, not the person."));
        assert!(text.contains("Pictures 2 to 4 are frames 4, 6, 9 (0.10 s to 0.27 s, 1/12 s apart)"));
        assert!(text.contains("Frame 4 (0.10 s)\nCharacter: each person"));
        assert!(text.contains("Frame 6 (0.17 s)\nCharacter: only what each person moved"));
        assert!(text.contains("Use the long form for frame 4; the short form for frame 6, 9."));
        assert_eq!(
            params(1, 2).max_tokens,
            TOKENS_PER_FRAME + 2 * TOKENS_PER_CHANGE + 120 + crate::gen::STEP_THINKING_ROOM
        );
    }

    #[test]
    fn measures_where_the_picture_changed() {
        let dir = std::env::temp_dir().join(format!("bh3-frames-measure-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let plain = image::GrayImage::from_pixel(90, 90, image::Luma([100]));
        let mut moved = plain.clone();
        // A bright block in the top right ninth.
        for y in 0..30 {
            for x in 60..90 {
                moved.put_pixel(x, y, image::Luma([250]));
            }
        }
        let (a, b, c) = (dir.join("a.png"), dir.join("b.png"), dir.join("c.png"));
        plain.save(&a).unwrap();
        plain.save(&b).unwrap();
        moved.save(&c).unwrap();
        let same = measure(&a, &b).unwrap();
        assert!(same.changed_pct < SAME_PCT && same.parts.is_empty());
        assert_eq!(same.line(0, 1), "frame 2 looks the same as frame 1 (a repeated frame)");
        let m = measure(&b, &c).unwrap();
        assert!((m.changed_pct - 11.1).abs() < 0.2, "{}", m.changed_pct);
        assert_eq!(m.parts, vec!["top right"]);
        assert_eq!(m.line(1, 2), "from frame 2 to 3, 11.1 % of the picture changed, most in the top right");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn text_and_json_export() {
        let mut n =
            FrameNotes { video: PathBuf::from("clip.mp4"), count: 3, fps: 30.0, side: 512, ..Default::default() };
        n.notes.insert(1, FrameNote { details: "She waves.".into(), changed: "Hand up.".into(), ..Default::default() });
        n.notes.insert(2, FrameNote { changed: "Hand down.".into(), ..Default::default() });
        let text = n.text(&[0, 1, 2], &Cuts::new(3));
        assert!(text.starts_with("clip.mp4: frames 1 to 3 (every frame, 30 fps)"));
        assert!(text.contains("Frame 2 · 0.03 s\nDetails: She waves.\nChanged: Hand up."));
        assert!(text.contains("Frame 3 · 0.07 s\nChanged: Hand down."));
        let json: serde_json::Value = serde_json::from_str(&n.json(&[0, 1, 2], &Cuts::new(3), None, |_| None)).unwrap();
        assert_eq!(json["frames"][0]["frame"], 2);
        assert_eq!(json["frames"][0]["changed"], "Hand up.");
        assert_eq!(json["frames"].as_array().map(Vec::len), Some(2));
    }

    #[test]
    fn notes_paths_per_rate() {
        let a = notes_path(Path::new("clip.mp4"), 512, None);
        let b = notes_path(Path::new("clip.mp4"), 512, Some(12));
        assert!(a.ends_with("frame-notes-512-all.json"));
        assert!(b.ends_with("frame-notes-512-12fps.json"));
    }

    #[test]
    fn frame_codes_match_the_same_picture_at_another_size() {
        let dir = std::env::temp_dir().join(format!("bh3-frames-code-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let picture = image::GrayImage::from_fn(120, 180, |x, y| image::Luma([((x * 2 + y) % 256) as u8]));
        let other = image::GrayImage::from_fn(120, 180, |x, y| image::Luma([(255 - (x * 2 + y) % 256) as u8]));
        let (a, b, c) = (dir.join("a.png"), dir.join("b.jpg"), dir.join("c.png"));
        picture.save(&a).unwrap();
        image::DynamicImage::ImageLuma8(picture)
            .resize(40, 60, image::imageops::FilterType::Triangle)
            .save(&b)
            .unwrap();
        other.save(&c).unwrap();
        let (ca, cb, cc) = (frame_code(&a).unwrap(), frame_code(&b).unwrap(), frame_code(&c).unwrap());
        assert!(codes_match(ca, cb), "{}", (ca ^ cb).count_ones());
        assert!(!codes_match(ca, cc));
        assert_eq!(code_text(0xab), "00000000000000ab");
        assert!(frame_code(&dir.join("missing.png")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_json_reads_back_and_is_checked_against_the_video() {
        let mut n =
            FrameNotes { video: PathBuf::from("clip.mp4"), count: 6, fps: 30.0, side: 512, ..Default::default() };
        for i in [1, 2, 4] {
            n.notes.insert(i, FrameNote { character: format!("c{i}"), camera: "Wide.".into(), ..Default::default() });
        }
        n.notes.get_mut(&2).unwrap().short = true;
        let mut cuts = Cuts::new(6);
        cuts.add(3);
        let info = VideoInfo { length_s: 0.2, fps: 30.0, width: 480, height: 720 };
        let text = n.json(&[0, 1, 2, 3, 4, 5], &cuts, Some(&info), |i| Some(i as u64 * 0xffff));
        let e = parse_export(&text).unwrap();
        assert_eq!((e.frames_total, e.width, e.height, e.fps), (Some(6), Some(480), Some(720), 30.0));
        assert_eq!(e.frames.iter().map(|f| f.index).collect::<Vec<_>>(), vec![1, 2, 4]);
        assert_eq!((e.frames[1].note.short, e.frames[0].note.character.as_str()), (true, "c1"));
        assert_eq!(e.cuts(), vec![4]);
        // The same video: all match.
        let same = check_export(&e, &info, 6, 30.0, |i| Some(i as u64 * 0xffff));
        assert!(same.ok());
        assert_eq!(same.summary(), "All 3 frames match the video.");
        // Another picture at frame 5, and another frame count.
        let other = check_export(&e, &info, 8, 30.0, |i| Some(if i == 4 { u64::MAX } else { i as u64 * 0xffff }));
        assert!(!other.ok());
        assert_eq!(other.mismatched, vec![4]);
        assert_eq!(other.problems, vec!["The JSON is for a video of 6 frames; this one has 8.".to_string()]);
        assert_eq!(other.summary(), "1 of 3 frames do not match the video: frame 5.");
        // An older JSON (no codes, no facts) is checked by its frames only.
        let old = r#"{"video":"clip.mp4","fps":30.0,"rate":null,"frames":[
            {"frame":2,"details":"She stands.","changed":"First frame"},{"frame":9,"changed":"x"}]}"#;
        let e = parse_export(old).unwrap();
        let c = check_export(&e, &info, 6, 30.0, |_| Some(1));
        assert_eq!(c.problems, vec!["Frame 9 is past the end of this video.".to_string()]);
        assert_eq!((c.matched, c.unchecked), (0, 1));
        assert!(parse_export("{\"frames\": []}").is_err() && parse_export("nope").is_err());
        assert_eq!(frame_ranges(&[0, 1, 2, 5, 7, 8]), "1-3, 6, 8-9");
    }

    #[test]
    fn cuts_make_shots() {
        let mut c = Cuts::new(100);
        assert_eq!(c.shots(), vec![(0, 99)]);
        assert!(c.add(40) && c.add(70) && !c.add(40) && !c.add(0) && !c.add(100));
        assert_eq!(c.shots(), vec![(0, 39), (40, 69), (70, 99)]);
        assert_eq!((c.shot_index(39), c.shot_index(40), c.shot_index(99)), (0, 1, 2));
        assert_eq!((c.shot_first(55), c.shot_first(10)), (40, 0));
        assert!(c.starts_shot(70) && !c.starts_shot(71) && !c.starts_shot(0));
        // Leaving a shot out, and its cut removed: the shot joins the one before and is used.
        c.set_used(40, false);
        assert!(!c.used(45) && c.used(39) && c.used(70));
        assert!(c.remove(40) && !c.remove(41));
        assert!(c.used(45));
        assert_eq!(c.shots(), vec![(0, 69), (70, 99)]);
        // Found cuts (seconds at 30 fps) replace all cuts; a cut closer than half a second is dropped.
        c.set_used(70, false);
        c.set_found(&[1.0, 1.2, 2.5], 30.0);
        assert_eq!(c.at, vec![30, 75]);
        assert!(c.off.is_empty());
    }

    #[test]
    fn a_request_stays_in_one_shot() {
        let mut c = Cuts::new(20);
        c.add(10);
        let all: Vec<usize> = (0..20).collect();
        // Frames 7 to 12: only 7, 8, 9 (the shot of 7), frame 6 before them.
        assert_eq!(request_frames(&all, &[7, 8, 9, 10, 11, 12], &c), (vec![7, 8, 9], Some(6), None));
        // Frame 10 begins shot 2: nothing before it is shown.
        assert_eq!(request_frames(&all, &[10, 11], &c), (vec![10, 11], None, Some(2)));
        // The video's first frame.
        assert_eq!(request_frames(&all, &[0, 1], &c), (vec![0, 1], None, None));
        // At a lower rate the cut falls between kept frames 8 and 11.
        let kept = [0, 3, 5, 8, 11, 13];
        assert_eq!(request_frames(&kept, &[11, 13], &c), (vec![11, 13], None, Some(2)));
        assert_eq!(request_frames(&kept, &[5, 8, 11], &c), (vec![5, 8], Some(3), None));
    }

    #[test]
    fn the_first_frame_of_a_shot_is_asked_as_a_new_shot() {
        let b = Batch {
            frames: &[10, 11],
            full: &[true, true],
            motion: &[None, None],
            camera_ref: None,
            previous: None,
            context: None,
            fps: 30.0,
            rate: None,
            new_shot: Some(2),
        };
        let text = batch_text(&b);
        assert!(text.starts_with("Pictures 1 to 2 are frames 11 to 12"));
        assert!(text.contains(
            "Frame 11 is the first frame of shot 2, right after a cut to another shot: begin its Camera with \"New \
             shot (cut).\" and write no movement for it."
        ));
        assert!(!text.contains("Not shown"));
    }

    #[test]
    fn text_has_shot_headings_with_cuts() {
        let mut n =
            FrameNotes { video: PathBuf::from("clip.mp4"), count: 6, fps: 30.0, side: 512, ..Default::default() };
        for i in [1, 4] {
            n.notes.insert(i, FrameNote { details: "x".into(), ..Default::default() });
        }
        let mut c = Cuts::new(6);
        c.add(3);
        let text = n.text(&[0, 1, 2, 3, 4, 5], &c);
        assert!(text.contains("=== Shot 1 (frames 1 to 3) ===\n\nFrame 2"));
        assert!(text.contains("=== Shot 2 (frames 4 to 6) ===\n\nFrame 5"));
        assert!(!n.text(&[0, 1], &Cuts::new(6)).contains("==="));
        let json: serde_json::Value = serde_json::from_str(&n.json(&[1, 4], &c, None, |_| None)).unwrap();
        assert_eq!((json["frames"][0]["shot"].as_u64(), json["frames"][1]["shot"].as_u64()), (Some(1), Some(2)));
    }

    /// Live: the saved notes of a video exported as JSON with real frame codes, as Copy and save >
    /// .json writes it. `BH3_FRAMES_VIDEO=<file> BH3_FRAMES_OUT=<json> cargo test --lib frames:: --
    /// --ignored` (`BH3_FRAMES_RATE`, `BH3_CONFIG_DIR` optional).
    #[test]
    #[ignore]
    fn live_export() {
        let video = PathBuf::from(std::env::var("BH3_FRAMES_VIDEO").expect("BH3_FRAMES_VIDEO"));
        let out = PathBuf::from(std::env::var("BH3_FRAMES_OUT").expect("BH3_FRAMES_OUT"));
        let rate = std::env::var("BH3_FRAMES_RATE").ok().and_then(|v| v.parse::<u32>().ok());
        let ffmpeg = video::require_ffmpeg(crate::config::AppConfig::load().ffmpeg_path.as_deref()).unwrap();
        let (info, frames) = decode(&ffmpeg, &video, DEFAULT_SIDE).unwrap();
        let rate = effective_rate(frames.fps, rate);
        let notes = FrameNotes::load(&video, &frames, DEFAULT_SIDE, rate);
        let cuts = Cuts::load(&video, frames.count);
        let kept = kept_frames(frames.count, frames.fps, rate);
        let text = notes.json(&kept, &cuts, Some(&info), |i| frame_code(&frames.frame(i)));
        std::fs::write(&out, text).unwrap();
        println!("{} notes exported to {}", notes.notes.len(), out.display());
    }

    /// Live: one request of real frames. `BH3_FRAMES_VIDEO=<file> cargo test --lib frames:: -- --ignored
    /// --nocapture` (Bonsai on 127.0.0.1:8080; `BH3_FRAMES_FROM`, `BH3_FRAMES_BATCH`, `BH3_FRAMES_RATE`
    /// optional).
    #[test]
    #[ignore]
    fn live_batch() {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
        let video = PathBuf::from(std::env::var("BH3_FRAMES_VIDEO").expect("BH3_FRAMES_VIDEO"));
        let ffmpeg = video::require_ffmpeg(crate::config::AppConfig::load().ffmpeg_path.as_deref()).unwrap();
        let (_, frames) = decode(&ffmpeg, &video, DEFAULT_SIDE).unwrap();
        let rate = env("BH3_FRAMES_RATE").map(|r| r as u32);
        let kept = kept_frames(frames.count, frames.fps, rate);
        println!("{} frames at {} fps, {} kept, in {}", frames.count, frames.fps, kept.len(), frames.dir.display());
        let from = env("BH3_FRAMES_FROM").unwrap_or(0);
        let size = env("BH3_FRAMES_BATCH").unwrap_or(DEFAULT_BATCH);
        let batch: Vec<usize> = kept.iter().copied().skip(from).take(size).collect();
        let full = vec![true; batch.len()];
        let motion = batch_motion(&frames, &kept, &batch, &Cuts::new(frames.count));
        let b = Batch {
            frames: &batch,
            full: &full,
            motion: &motion,
            camera_ref: None,
            previous: None,
            context: None,
            fps: frames.fps,
            rate,
            new_shot: None,
        };
        let messages = batch_messages(&frames, &b).unwrap();
        println!("{}\n----", messages[1].content);
        let client = crate::client::BonsaiClient::new("http://127.0.0.1:8080");
        let mut p = params(batch.len(), 0);
        p.stream = false;
        let result = client.chat(&messages, &p).unwrap();
        println!(
            "{}\n----\nfinish {} · {} ms · {:?}",
            result.content, result.finish_reason, result.elapsed_ms, result.timings
        );
        let notes = notes_for(&result.content, &result.finish_reason, &batch);
        println!("parsed {} of {} frames", notes.len(), batch.len());
    }
}
