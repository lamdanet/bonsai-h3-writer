//! Motion text: the frame explanations the Frames page saves as JSON turned by Bonsai into a
//! smooth, detailed text of the video - the person's look, everything they do, the camera - per
//! shot, with timed beats.
//!
//! - [`parse_doc`]: the Frames page's `.json` (`video`, `fps`, `rate`, `frames` with `frame`,
//!   `shot`, `time_s`, `details`, `changed`; an older one without `shot` is one shot).
//! - [`parts`]: the shots, a long one split into parts (all the notes of a video are far more than
//!   Bonsai reads at once).
//! - [`part_messages`]: one request per part - the first frame's full description, a full one
//!   every few frames, and every frame's change, in order - asked for `Look:` (first part of a
//!   shot), `Character:`, `Camera:` and `Beats:`.
//! - [`assemble`]: the parts' texts as one text, shot by shot, a cut marked between shots.
//! - [`Saved`]: the texts written, per input (by its content), so the page reopens them.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::gen::{ChatMessage, GenParams, Role};

/// Frames in one part at most, and the notes' characters at most (~7,000 tokens: with the
/// answer it stays well inside Bonsai's 16k context).
pub const PART_FRAMES: usize = 60;
pub const PART_CHARS: usize = 26_000;
pub const PART_FRAME_RANGE: std::ops::RangeInclusive<usize> = 10..=120;
/// A full description every this many frames (besides the first).
pub const ANCHOR_EVERY: usize = 10;
pub const TEMPERATURE: f32 = 0.3;
pub const MAX_TOKENS: u32 = 2_400;
pub const SAVED_DIR: &str = "motion_text";

pub const SYSTEM_PROMPT: &str = "You turn frame-by-frame notes of a video into a smooth, detailed description \
of it for someone who writes prompts for a video model: how the person looks, everything they do, and what the \
camera does. You join the many tiny changes between frames into continuous movements with their timing, and you \
never add anything the notes do not say.";

/// One frame of the Frames page's JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DocFrame {
    /// Frame number (from 1).
    pub frame: usize,
    /// Shot number (from 1).
    #[serde(default = "first_shot")]
    pub shot: usize,
    #[serde(default)]
    pub time_s: f32,
    /// The three tracks the Frames page writes.
    #[serde(default)]
    pub character: String,
    #[serde(default)]
    pub camera: String,
    #[serde(default)]
    pub environment: String,
    /// Written in the short form (only what changed).
    #[serde(default)]
    pub short: bool,
    /// Older notes: the description and the change.
    #[serde(default)]
    pub details: String,
    #[serde(default)]
    pub changed: String,
}

impl DocFrame {
    /// Written with the three tracks.
    pub fn tracked(&self) -> bool {
        !(self.character.trim().is_empty() && self.camera.trim().is_empty() && self.environment.trim().is_empty())
    }

    fn empty(&self) -> bool {
        !self.tracked() && self.details.trim().is_empty() && self.changed.trim().is_empty()
    }

    /// The first frame of a shot after a cut (the Frames page writes "New shot (cut)").
    fn new_shot(&self) -> bool {
        [&self.camera, &self.character, &self.changed].iter().any(|t| t.to_lowercase().contains("new shot"))
    }
}

fn first_shot() -> usize {
    1
}

/// The Frames page's JSON.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FramesDoc {
    #[serde(default)]
    pub video: PathBuf,
    #[serde(default)]
    pub fps: f32,
    /// The rate the frames were looked at (`None`: every frame).
    #[serde(default)]
    pub rate: Option<u32>,
    pub frames: Vec<DocFrame>,
}

impl FramesDoc {
    /// The video's file name (or "the video").
    pub fn name(&self) -> String {
        self.video.file_name().map_or_else(|| "the video".to_string(), |n| n.to_string_lossy().into_owned())
    }

    /// Seconds between the frames looked at.
    pub fn step_s(&self) -> f32 {
        match self.rate {
            Some(r) if r > 0 => 1.0 / r as f32,
            _ if self.fps > 0.0 => 1.0 / self.fps,
            _ => 0.0,
        }
    }

    /// The shot numbers, in order.
    pub fn shots(&self) -> Vec<usize> {
        let mut out: Vec<usize> = Vec::new();
        for f in &self.frames {
            if out.last() != Some(&f.shot) {
                out.push(f.shot);
            }
        }
        out
    }
}

/// Read the Frames page's JSON: its frames in order (an empty or other JSON is an error).
pub fn parse_doc(text: &str) -> anyhow::Result<FramesDoc> {
    let mut doc: FramesDoc = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .context("this is not the JSON the Frames page saves (it needs a \"frames\" list)")?;
    doc.frames.retain(|f| !f.empty());
    if doc.frames.is_empty() {
        bail!("the JSON has no explained frames");
    }
    doc.frames.sort_by_key(|f| f.frame);
    Ok(doc)
}

/// A part of a shot asked in one request.
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub shot: usize,
    /// The part's number in its shot (from 1), and how many the shot has.
    pub index: usize,
    pub of: usize,
    pub frames: Vec<DocFrame>,
    pub start_s: f32,
    pub end_s: f32,
}

impl Part {
    pub fn first_frame(&self) -> usize {
        self.frames.first().map_or(0, |f| f.frame)
    }
    pub fn last_frame(&self) -> usize {
        self.frames.last().map_or(0, |f| f.frame)
    }
    /// "Shot 2" or "Shot 2 · part 1 of 3".
    pub fn label(&self) -> String {
        match self.of {
            1 => format!("Shot {}", self.shot),
            _ => format!("Shot {} · part {} of {}", self.shot, self.index, self.of),
        }
    }
}

/// The characters a frame adds to a request (its change, and its details when it is shown in full).
fn frame_chars(f: &DocFrame, full: bool) -> usize {
    if f.tracked() {
        let (character, environment) = match full {
            true => (f.character.len(), f.environment.len()),
            false => (f.character.len().min(MOVE_CHARS), f.environment.len().min(MOVE_CHARS / 2)),
        };
        return 60 + character + f.camera.len() + environment;
    }
    40 + f.changed.len() + if full { f.details.len() } else { 0 }
}

/// Of a frame in full that is not shown in full, only the end of its character track (where it says
/// what moved) is sent: about this many characters.
const MOVE_CHARS: usize = 360;

/// The shots of `doc` as parts of at most `max_frames` frames and about [`PART_CHARS`] characters
/// of notes, split evenly.
pub fn parts(doc: &FramesDoc, max_frames: usize) -> Vec<Part> {
    let max_frames = max_frames.max(2);
    let step = doc.step_s();
    let mut out = Vec::new();
    for shot in doc.shots() {
        let frames: Vec<&DocFrame> = doc.frames.iter().filter(|f| f.shot == shot).collect();
        let chars: usize = frames.iter().enumerate().map(|(k, f)| frame_chars(f, k.is_multiple_of(ANCHOR_EVERY))).sum();
        let of = frames.len().div_ceil(max_frames).max(chars.div_ceil(PART_CHARS)).max(1);
        let size = frames.len().div_ceil(of);
        for (k, chunk) in frames.chunks(size.max(1)).enumerate() {
            let start_s = chunk.first().map_or(0.0, |f| f.time_s);
            let end_s = chunk.last().map_or(0.0, |f| f.time_s + step);
            let frames = chunk.iter().map(|f| (*f).clone()).collect();
            out.push(Part { shot, index: k + 1, of, frames, start_s, end_s });
        }
    }
    out
}

/// Sampling: thinking xhigh with room for it ([`crate::gen::thinking_step`]), a little warmth
/// for smooth sentences.
pub fn params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: TEMPERATURE, max_tokens: MAX_TOKENS, ..GenParams::default() })
}

/// The request for `part` of `doc`; `before` is the text written for the part before it in the
/// same shot (its end is shown, so the motion goes on smoothly).
pub fn part_messages(doc: &FramesDoc, part: &Part, before: Option<&str>) -> Vec<ChatMessage> {
    vec![ChatMessage::new(Role::System, SYSTEM_PROMPT), ChatMessage::new(Role::User, part_text(doc, part, before))]
}

/// The last `n` sentences of `text`.
fn last_sentences(text: &str, n: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let ends: Vec<usize> = flat.match_indices(". ").map(|(i, _)| i + 2).collect();
    match ends.len() {
        len if len >= n => flat[ends[len - n]..].to_string(),
        _ => flat,
    }
}

/// The end of `text`: its last sentences within about `max` characters (all of it when shorter).
fn tail(text: &str, max: usize) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.len() <= max {
        return flat;
    }
    let ends: Vec<usize> = flat.match_indices(". ").map(|(i, _)| i + 2).collect();
    match ends.iter().find(|&&e| flat.len() - e <= max) {
        Some(&e) => flat[e..].to_string(),
        None => last_sentences(&flat, 1),
    }
}

/// The text of [`part_messages`].
pub fn part_text(doc: &FramesDoc, part: &Part, before: Option<&str>) -> String {
    let shots = doc.shots().len();
    let tracked = part.frames.iter().any(DocFrame::tracked);
    let rate = match doc.rate {
        Some(r) => format!(", looked at {r} frames a second"),
        None if doc.fps > 0.0 => format!(", {:.0} frames a second", doc.fps),
        None => String::new(),
    };
    let piece = match part.of {
        1 => String::new(),
        of => format!(", part {} of {of} of this shot", part.index),
    };
    let notes = if tracked {
        "These are notes written frame by frame about this part, in time order, in three tracks: Character (how \
         each person looks, their pose and what moved), Camera (the framing of the frame and how the camera \
         moved) and Environment (the place, background and light and what changed in them). Some frames are in \
         full; for the others only the end of the Character track - what moved - is given."
    } else {
        "These are notes written frame by frame about this part: full descriptions of some frames, and for every \
         frame what changed since the frame before, in time order."
    };
    let mut out = format!(
        "Video: {}{rate}. Shot {} of {shots}, frames {} to {} ({:.2} to {:.2} s){piece}.\n\n{notes}\n\n",
        doc.name(),
        part.shot,
        part.first_frame(),
        part.last_frame(),
        part.start_s,
        part.end_s
    );
    if let Some(text) = before.filter(|t| !t.trim().is_empty()) {
        out.push_str(&format!("The part before, in the same shot, ended like this: {}\n\n", last_sentences(text, 3)));
    }
    for (k, f) in part.frames.iter().enumerate() {
        let anchor = k == 0 || k.is_multiple_of(ANCHOR_EVERY);
        if f.tracked() {
            let (character, environment, what) = if anchor {
                (f.character.trim().to_string(), f.environment.trim().to_string(), " in full")
            } else {
                (tail(&f.character, MOVE_CHARS), tail(&f.environment, MOVE_CHARS / 2), "")
            };
            out.push_str(&format!("{:.2} s (frame {}){what}:\n", f.time_s, f.frame));
            for (label, text) in
                [("Character", character), ("Camera", f.camera.trim().to_string()), ("Environment", environment)]
            {
                if !text.is_empty() {
                    out.push_str(&format!("  {label}: {text}\n"));
                }
            }
            continue;
        }
        if anchor && !f.details.trim().is_empty() {
            out.push_str(&format!("{:.2} s (frame {}), full description: {}\n", f.time_s, f.frame, f.details.trim()));
        }
        if !f.changed.trim().is_empty() {
            out.push_str(&format!("{:.2} s (frame {}), changed: {}\n", f.time_s, f.frame, f.changed.trim()));
        }
    }
    let look = if part.index == 1 {
        "Look: each person's whole look - hair, face, body, clothing and how it sits - from the full \
         descriptions, in full sentences.\n"
    } else {
        ""
    };
    let (a, b) = (part.start_s, part.end_s);
    out.push_str(&format!(
        "\nWrite this part of the video from the notes, in exactly this form:\n\n{look}Character: one smooth \
         paragraph of everything each person (Subject 1, Subject 2) does from {a:.2} to {b:.2} s, in order with \
         times: join the small frame-to-frame changes into continuous movements (what moves, which way, how far, \
         how fast) and say what the movement does to the clothing, the body and the hair; treat frames where \
         nothing changed as holds or slow movement, and name body parts plainly.\nCamera: one paragraph of how \
         the camera frames and follows the people over time: the shot size and which part of each person is in \
         the picture at the start and at the end, and every zoom, push in, pull back, pan, tilt, rise, lowering or \
         hold, with its times and relative to whom (for example the camera slowly pulls back from Subject 1). \
         Read the framing of every frame in order: a person who gets smaller while more of them and of the place \
         shows means the camera pulls back or zooms out.\nEnvironment: one paragraph of the place, the background \
         and the light, and what changes in them over time (what comes into view as the camera moves), with \
         times.\nBeats:\n{a:.2}-<time> s: what the people and the camera do in this stretch\n(one line for each \
         stretch where the movement changes, about 0.3 to 1 s each, from {a:.2} to {b:.2} s)\n\n"
    ));
    if part.index > 1 {
        out.push_str("Do not write Look: the part before has it.\n");
    }
    if part.frames.first().is_some_and(DocFrame::new_shot) {
        out.push_str("This shot starts right after a cut from another shot.\n");
    }
    out.push_str(
        "Use only what the notes say. Say left and right as the notes do. Plain text, no markdown, nothing before \
         the first line of the form.",
    );
    out
}

/// Bonsai's answer as the part's text: markdown marks and anything before the form gone.
pub fn clean_answer(answer: &str) -> String {
    let text = answer.replace("**", "").replace("__", "");
    let text = text.trim();
    let start = ["Look:", "Pose:", "Motion:", "Character:", "Camera:", "Environment:", "Beats:"]
        .iter()
        .filter_map(|l| text.find(l))
        .min()
        .unwrap_or(0);
    let lines: Vec<&str> =
        text[start..].lines().map(|l| l.trim_end().trim_start_matches(['#', '-', '*', ' '])).collect();
    lines.join("\n").trim().to_string()
}

/// The parts' texts (`None`: not written) as one text: a heading per shot with its times, a cut
/// line between shots.
pub fn assemble(doc: &FramesDoc, parts: &[Part], texts: &[Option<String>]) -> String {
    let shots = doc.shots();
    let length = doc.frames.last().map_or(0.0, |f| f.time_s + doc.step_s());
    let mut out = format!(
        "{}: the video in motion, from its frame notes ({:.2} s, {} shot{})\n",
        doc.name(),
        length,
        shots.len(),
        if shots.len() == 1 { "" } else { "s" }
    );
    let mut last_shot = None;
    for (part, text) in parts.iter().zip(texts) {
        if last_shot != Some(part.shot) {
            if last_shot.is_some() {
                out.push_str("\n--- cut ---\n");
            }
            let (a, b) = parts
                .iter()
                .filter(|p| p.shot == part.shot)
                .fold((f32::MAX, 0.0f32), |(a, b), p| (a.min(p.start_s), b.max(p.end_s)));
            out.push_str(&format!("\nShot {} ({a:.2} - {b:.2} s)\n", part.shot));
            last_shot = Some(part.shot);
        }
        match text {
            Some(t) if part.index > 1 => {
                out.push_str(&format!("\n(continued, {:.2} - {:.2} s)\n{}\n", part.start_s, part.end_s, t.trim()))
            }
            Some(t) => out.push_str(&format!("{}\n", t.trim())),
            None => out.push_str(&format!("(not written yet: {:.2} - {:.2} s)\n", part.start_s, part.end_s)),
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Combine: the parts into one smooth text
// ---------------------------------------------------------------------------------------------

/// The texts given to one combine request at most (~9,000 tokens: with the answer it stays inside
/// Bonsai's 16k context). A longer video is combined in groups first.
pub const COMBINE_CHARS: usize = 34_000;
pub const COMBINE_MAX_TOKENS: u32 = 4_000;

pub const COMBINE_SYSTEM_PROMPT: &str = "You join texts that describe a video piece by piece into one smooth, \
complete description of its motion for someone who writes prompts for a video model. You keep every movement, \
every camera move and every time the texts give, tell each one once where pieces meet, and never add anything \
the texts do not say.";

/// One piece to combine: a shot's text (its parts merged, or its only part) or a group's, with
/// its times.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The shots it covers (from 1).
    pub shots: (usize, usize),
    pub start_s: f32,
    pub end_s: f32,
    pub text: String,
}

impl Piece {
    fn label(&self) -> String {
        match self.shots {
            (a, b) if a == b => format!("Shot {a} ({:.2} to {:.2} s)", self.start_s, self.end_s),
            (a, b) => format!("Shots {a} to {b} ({:.2} to {:.2} s)", self.start_s, self.end_s),
        }
    }
}

/// The key of what a combined text is made from (its pieces' texts).
pub fn from_key(texts: &[&str]) -> String {
    key_of(&texts.join("\n\u{1f}\n"))
}

/// The parts of `shot` with their texts, in order (`None` when one is not written).
pub fn shot_parts<'a>(parts: &'a [Part], texts: &'a [Option<String>], shot: usize) -> Option<Vec<(&'a Part, &'a str)>> {
    parts.iter().zip(texts).filter(|(p, _)| p.shot == shot).map(|(p, t)| t.as_deref().map(|t| (p, t))).collect()
}

/// Sampling for a combine request: as [`params`], room for a whole video's text.
pub fn combine_params() -> GenParams {
    crate::gen::thinking_step(GenParams {
        temperature: TEMPERATURE,
        max_tokens: COMBINE_MAX_TOKENS,
        ..GenParams::default()
    })
}

/// The request that merges a shot's parts (in order) into one smooth text of the shot.
pub fn shot_messages(doc: &FramesDoc, shot: usize, parts: &[(&Part, &str)]) -> Vec<ChatMessage> {
    let (a, b) = (parts.first().map_or(0.0, |(p, _)| p.start_s), parts.last().map_or(0.0, |(p, _)| p.end_s));
    let mut text = format!(
        "Video: {}. Shot {shot} ({a:.2} to {b:.2} s) was written in {} parts, one after the other. Here they \
         are in order:\n\n",
        doc.name(),
        parts.len()
    );
    for (p, t) in parts {
        text.push_str(&format!("--- Part {} ({:.2} to {:.2} s) ---\n{}\n\n", p.index, p.start_s, p.end_s, t.trim()));
    }
    text.push_str(&format!(
        "Join them into one smooth text of the whole shot, in exactly this form:\n\nLook: each person's whole \
         look, once.\nCharacter: one continuous paragraph of everything each person does from {a:.2} to {b:.2} s, \
         in order with times, each movement told once where the parts meet.\nCamera: one paragraph of the \
         camera from {a:.2} to {b:.2} s: the framing at the start and at the end and every zoom, push in, pull \
         back, pan, tilt or hold with its times, joined into continuous moves.\nEnvironment: one paragraph of the \
         place, background and light and what changes in them, with times.\nBeats:\n{a:.2}-<time> s: what the \
         people and the camera do\n(one line per stretch, in order, from {a:.2} to {b:.2} s, no two lines for \
         the same stretch)\n\nKeep every movement, camera move and time the parts give. Plain text, no markdown, \
         nothing before the first line of the form."
    ));
    vec![ChatMessage::new(Role::System, COMBINE_SYSTEM_PROMPT), ChatMessage::new(Role::User, text)]
}

/// The request that combines `pieces` (shots or groups of shots, in order) into one text: the whole
/// video when `whole`, else a group that is combined again later.
pub fn video_messages(doc: &FramesDoc, pieces: &[Piece], whole: bool) -> Vec<ChatMessage> {
    video_messages_for(&doc.name(), doc.shots().len(), pieces, whole)
}

/// [`video_messages`] for the video `name` of `shots` shots (the Watch page has no Frames JSON).
pub fn video_messages_for(name: &str, shots: usize, pieces: &[Piece], whole: bool) -> Vec<ChatMessage> {
    let (a, b) = (pieces.first().map_or(0.0, |p| p.start_s), pieces.last().map_or(0.0, |p| p.end_s));
    let what = if whole {
        format!("the whole video ({a:.2} to {b:.2} s, {shots} shot{})", if shots == 1 { "" } else { "s" })
    } else {
        format!("this stretch of the video ({a:.2} to {b:.2} s)")
    };
    let mut text = format!(
        "Video: {name}. Below are texts of {what}, one per piece in time order; a new shot begins after a cut.\n\n"
    );
    for p in pieces {
        text.push_str(&format!("--- {} ---\n{}\n\n", p.label(), p.text.trim()));
    }
    text.push_str(&format!(
        "Write one complete, smooth text of {what} in exactly this form:\n\nLook: each person's whole look \
         (Subject 1, Subject 2), once, and how it changes between shots if it does.\nMotion: one continuous text \
         of everything that happens from {a:.2} to {b:.2} s, in order with times - what each person does and \
         what the camera does at the same moment - with each cut told as a transition (for example: at 3.04 s \
         the video cuts to a waist-up shot in which she ...).\nCamera: one paragraph of the camera through \
         {what}: each shot's framing and every zoom, push in, pull back, pan, tilt or hold with its times, and \
         each cut.\nEnvironment: one paragraph of the places, background and light and what changes in them, \
         with times.\nBeats:\n{a:.2}-<time> s: what the people and the camera do\n<time> s: cut to shot N\n(one \
         line per stretch and one per cut, in order, from {a:.2} to {b:.2} s)\n\nKeep every movement, camera \
         move and time the texts give, each told once. Plain text, no markdown, nothing before the first line of \
         the form."
    ));
    vec![ChatMessage::new(Role::System, COMBINE_SYSTEM_PROMPT), ChatMessage::new(Role::User, text)]
}

/// `pieces` in consecutive groups of at most [`COMBINE_CHARS`] of text (a piece longer than that
/// alone), each as the range of piece indexes.
pub fn groups(pieces: &[Piece]) -> Vec<std::ops::Range<usize>> {
    let mut out = Vec::new();
    let (mut start, mut chars) = (0, 0);
    for (k, p) in pieces.iter().enumerate() {
        let len = p.text.len() + 60;
        if k > start && chars + len > COMBINE_CHARS {
            out.push(start..k);
            start = k;
            chars = 0;
        }
        chars += len;
    }
    if start < pieces.len() {
        out.push(start..pieces.len());
    }
    out
}

/// The pieces fit one request.
pub fn fits(pieces: &[Piece]) -> bool {
    pieces.iter().map(|p| p.text.len() + 60).sum::<usize>() <= COMBINE_CHARS
}

/// Groups' combined texts as pieces of the next round.
pub fn group_piece(pieces: &[Piece], range: std::ops::Range<usize>, text: String) -> Piece {
    let group = &pieces[range];
    Piece {
        shots: (group.first().map_or(0, |p| p.shots.0), group.last().map_or(0, |p| p.shots.1)),
        start_s: group.first().map_or(0.0, |p| p.start_s),
        end_s: group.last().map_or(0.0, |p| p.end_s),
        text,
    }
}

/// A written part, matched to the parts by shot and frames.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPart {
    pub shot: usize,
    pub first_frame: usize,
    pub last_frame: usize,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

/// A combined text (a shot's parts merged, or the whole video), with the key of what it was made
/// from: when that changes (a part written again or edited) it is out of date.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedCombined {
    /// The shot (0 for the whole video).
    pub shot: usize,
    pub from: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

/// The texts written for one input, saved under its content's key.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub input: Option<PathBuf>,
    pub parts: Vec<SavedPart>,
    /// Shots merged from their parts, and the whole video (shot 0).
    #[serde(default)]
    pub combined: Vec<SavedCombined>,
}

impl Saved {
    pub fn load(key: &str) -> Self {
        std::fs::read_to_string(saved_path(key)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self, key: &str) -> anyhow::Result<()> {
        let path = saved_path(key);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// The text written for `part`.
    pub fn get(&self, part: &Part) -> Option<&SavedPart> {
        self.parts
            .iter()
            .find(|s| s.shot == part.shot && s.first_frame == part.first_frame() && s.last_frame == part.last_frame())
    }

    /// The combined text of `shot` (0: the whole video), whatever it was made from.
    pub fn combined(&self, shot: usize) -> Option<&SavedCombined> {
        self.combined.iter().find(|c| c.shot == shot)
    }

    /// Keep the combined text of `shot` (0: the whole video), made from `from`.
    pub fn put_combined(&mut self, shot: usize, from: String, text: String, edited: bool) {
        self.combined.retain(|c| c.shot != shot);
        self.combined.push(SavedCombined { shot, from, text, edited });
    }

    /// Keep `text` for `part` (replacing the one there was).
    pub fn put(&mut self, part: &Part, text: String, edited: bool) {
        self.parts.retain(|s| {
            !(s.shot == part.shot && s.first_frame == part.first_frame() && s.last_frame == part.last_frame())
        });
        self.parts.push(SavedPart {
            shot: part.shot,
            first_frame: part.first_frame(),
            last_frame: part.last_frame(),
            text,
            edited,
        });
    }
}

/// The key of an input: its content's hash (a pasted JSON and its file share it).
pub fn key_of(text: &str) -> String {
    Sha256::digest(text.trim().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

pub fn saved_path(key: &str) -> PathBuf {
    crate::config::config_dir().join(SAVED_DIR).join(format!("{key}.json"))
}

/// A file name for the text: `<video stem> - motion text.txt`.
pub fn default_name(doc: &FramesDoc) -> String {
    let stem = Path::new(&doc.name()).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{stem} - motion text.txt")
}

/// The same video file (paths compared as written, then as resolved).
fn same_video(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| p.to_string_lossy().replace('/', "\\").to_lowercase();
    plain(a) == plain(b) || std::fs::canonicalize(a).is_ok_and(|x| std::fs::canonicalize(b).is_ok_and(|y| x == y))
}

/// The newest motion text written for `video` (in `dir`, the saved texts' folder): its complete
/// text, else its parts one after another, with the Frames JSON it was made from.
pub fn find_for_video_in(dir: &Path, video: &Path) -> Option<(PathBuf, String)> {
    let mut found: Vec<(std::time::SystemTime, PathBuf, String)> = Vec::new();
    for entry in std::fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let modified = entry.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
        let Some(saved) =
            std::fs::read_to_string(entry.path()).ok().and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        else {
            continue;
        };
        let Some(input) = saved.input.clone() else { continue };
        let Some(doc) = std::fs::read_to_string(&input).ok().and_then(|t| parse_doc(&t).ok()) else { continue };
        if !same_video(&doc.video, video) {
            continue;
        }
        let text = match saved.combined(0).filter(|c| !c.text.trim().is_empty()) {
            Some(c) => c.text.clone(),
            None => {
                let mut parts = saved.parts.clone();
                parts.sort_by_key(|p| (p.shot, p.first_frame));
                parts.iter().map(|p| p.text.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n")
            }
        };
        if !text.is_empty() {
            found.push((modified, input, text));
        }
    }
    found.into_iter().max_by_key(|(m, _, _)| *m).map(|(_, input, text)| (input, text))
}

/// [`find_for_video_in`] the app's saved motion texts.
pub fn find_for_video(video: &Path) -> Option<(PathBuf, String)> {
    find_for_video_in(&crate::config::config_dir().join(SAVED_DIR), video)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(frame: usize, shot: usize, details: &str, changed: &str) -> DocFrame {
        DocFrame {
            frame,
            shot,
            time_s: (frame - 1) as f32 / 30.0,
            details: details.into(),
            changed: changed.into(),
            ..Default::default()
        }
    }

    fn tracked(frame: usize, character: &str, camera: &str, environment: &str) -> DocFrame {
        DocFrame {
            frame,
            shot: 1,
            time_s: (frame - 1) as f32 / 30.0,
            character: character.into(),
            camera: camera.into(),
            environment: environment.into(),
            ..Default::default()
        }
    }

    fn doc(frames: Vec<DocFrame>) -> FramesDoc {
        FramesDoc { video: PathBuf::from(r"D:\clips\walk.mp4"), fps: 30.0, rate: None, frames }
    }

    #[test]
    fn the_three_tracks_go_in_with_every_camera_line() {
        let long = "She stands with her arms up. Her top is pink. Her left hand moves up a little.";
        let mut frames = vec![tracked(1, long, "Medium shot, head to hips, 90 %.", "A lake. Grey sky.")];
        frames.extend(
            (2..=12)
                .map(|i| tracked(i, long, &format!("Head to knees, {} %; it pulls back.", 90 - i), "Nothing visible")),
        );
        let d = doc(frames);
        let p = &parts(&d, 60)[0];
        let text = part_text(&d, p, None);
        assert!(text.contains("in three tracks: Character"));
        assert!(text.contains("0.00 s (frame 1) in full:\n  Character: She stands with her arms up."));
        assert!(text.contains("  Camera: Medium shot, head to hips, 90 %.\n  Environment: A lake. Grey sky.\n"));
        // A frame not in full: every camera line, the character track whole when short enough.
        assert!(text.contains("0.03 s (frame 2):\n  Character: She stands"));
        assert!(text.contains("  Camera: Head to knees, 88 %; it pulls back.\n"));
        assert!(text.contains("0.33 s (frame 11) in full:"));
        assert!(text.contains("\nEnvironment: one paragraph of the place"));
        assert!(text.contains("Read the framing of every frame in order"));
        assert!(text.contains("Character: one smooth paragraph of everything each person (Subject 1, Subject 2)"));
    }

    #[test]
    fn a_long_character_track_gives_only_its_end_between_full_frames() {
        let first = "She stands. ".repeat(40);
        let long = format!("{}Her left hand moves up.", "She has long hair and a pink top. ".repeat(20));
        let d = doc(vec![tracked(1, &first, "Wide.", "Lake."), tracked(2, &long, "Wide.", "Lake.")]);
        let text = part_text(&d, &parts(&d, 60)[0], None);
        let frame2 = text.split("0.03 s (frame 2):\n").nth(1).unwrap();
        let line = frame2.lines().next().unwrap();
        assert!(line.ends_with("Her left hand moves up."));
        assert!(line.len() <= MOVE_CHARS + 20, "{}", line.len());
        // A shot after a cut, written in the camera track.
        let d = doc(vec![tracked(5, "x", "New shot (cut). Wide.", "y")]);
        assert!(part_text(&d, &parts(&d, 60)[0], None).contains("starts right after a cut"));
        assert!(clean_answer("Sure.\nEnvironment: A lake.").starts_with("Environment: A lake."));
    }

    #[test]
    fn reads_the_frames_json() {
        let text = r#"{"video":"D:\\clips\\walk.mp4","fps":29.97,"rate":null,"frames":[
            {"frame":3,"time_s":0.067,"details":"","changed":"Hand up."},
            {"frame":2,"shot":1,"time_s":0.033,"details":"She stands.","changed":"First frame"},
            {"frame":4,"time_s":0.1,"details":"","changed":""}]}"#;
        let d = parse_doc(text).unwrap();
        assert_eq!(d.frames.iter().map(|f| f.frame).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!((d.frames[1].shot, d.name().as_str()), (1, "walk.mp4"));
        assert!(parse_doc("{\"frames\": []}").is_err());
        assert!(parse_doc("[1, 2]").is_err());
    }

    #[test]
    fn parts_follow_the_shots_and_split_long_ones_evenly() {
        let mut frames: Vec<DocFrame> = (1..=70).map(|i| frame(i, 1, "x", "y")).collect();
        frames.extend((71..=80).map(|i| frame(i, 2, "x", "y")));
        let d = doc(frames);
        let p = parts(&d, 60);
        assert_eq!(
            p.iter().map(|p| (p.shot, p.index, p.of, p.frames.len())).collect::<Vec<_>>(),
            vec![(1, 1, 2, 35), (1, 2, 2, 35), (2, 1, 1, 10)]
        );
        assert_eq!((p[1].first_frame(), p[1].last_frame()), (36, 70));
        assert!((p[2].start_s - 70.0 / 30.0).abs() < 1e-4 && (p[2].end_s - 80.0 / 30.0).abs() < 1e-4);
        assert_eq!((p[0].label(), p[2].label()), ("Shot 1 · part 1 of 2".to_string(), "Shot 2".to_string()));
        // Long notes split a shot too.
        let long = "word ".repeat(2000);
        let d = doc((1..=20).map(|i| frame(i, 1, &long, &long)).collect());
        assert!(parts(&d, 60).len() >= 2);
    }

    #[test]
    fn the_request_has_anchors_changes_and_the_form() {
        let d = doc((1..=12).map(|i| frame(i, 2, &format!("pose {i}"), &format!("move {i}"))).collect());
        let p = &parts(&d, 60)[0];
        let text = part_text(&d, p, None);
        assert!(text.starts_with("Video: walk.mp4, 30 frames a second. Shot 2 of 1, frames 1 to 12 (0.00 to 0.40 s)."));
        assert!(text.contains("0.00 s (frame 1), full description: pose 1\n0.00 s (frame 1), changed: move 1\n"));
        assert!(text.contains("0.33 s (frame 11), full description: pose 11"));
        assert!(!text.contains("full description: pose 2\n"));
        assert!(text.contains("0.03 s (frame 2), changed: move 2"));
        assert!(text.contains("\nLook: each person's whole look"));
        assert!(text.contains("of everything each person (Subject 1, Subject 2) does from 0.00 to 0.40 s"));
        assert!(text.contains("Beats:\n0.00-<time> s:"));
        assert!(!text.contains("Do not write Look"));
    }

    #[test]
    fn a_later_part_goes_on_from_the_one_before_without_look() {
        let d = doc((1..=80).map(|i| frame(i, 1, "pose", "move")).collect());
        let p = parts(&d, 40);
        let text = part_text(&d, &p[1], Some("Character: She walks. She turns. She stops. She waves."));
        assert!(text.contains(", part 2 of 2 of this shot."));
        assert!(text.contains("The part before, in the same shot, ended like this: She turns. She stops. She waves."));
        assert!(!text.contains("\nLook:"));
        assert!(text.contains("Do not write Look: the part before has it."));
    }

    #[test]
    fn a_shot_after_a_cut_says_so() {
        let d = doc(vec![frame(5, 2, "pose", "New shot (cut)"), frame(6, 2, "", "Nothing visible")]);
        assert!(part_text(&d, &parts(&d, 60)[0], None).contains("This shot starts right after a cut"));
    }

    #[test]
    fn answers_are_cleaned() {
        let answer = "Here is the text:\n**Look:** She has long hair.\n**Character:** She walks.\n- 0.00-0.40 s: steps";
        assert_eq!(clean_answer(answer), "Look: She has long hair.\nCharacter: She walks.\n0.00-0.40 s: steps");
    }

    #[test]
    fn assembles_shots_with_cuts_and_gaps() {
        let mut frames: Vec<DocFrame> = (1..=4).map(|i| frame(i, 1, "x", "y")).collect();
        frames.extend((5..=6).map(|i| frame(i, 2, "x", "y")));
        let d = doc(frames);
        let p = parts(&d, 2);
        let texts = vec![Some("Look: A.\nCharacter: B.".to_string()), Some("Character: C.".to_string()), None];
        let text = assemble(&d, &p, &texts);
        assert!(text.starts_with("walk.mp4: the video in motion, from its frame notes (0.20 s, 2 shots)\n"));
        assert!(text.contains(
            "\nShot 1 (0.00 - 0.13 s)\nLook: A.\nCharacter: B.\n\n(continued, 0.07 - 0.13 s)\nCharacter: C.\n"
        ));
        assert!(text.contains("\n--- cut ---\n\nShot 2 (0.13 - 0.20 s)\n(not written yet: 0.13 - 0.20 s)\n"));
    }

    #[test]
    fn saved_texts_match_their_parts() {
        let d = doc((1..=4).map(|i| frame(i, 1, "x", "y")).collect());
        let p = parts(&d, 2);
        let mut s = Saved::default();
        s.put(&p[0], "one".into(), false);
        s.put(&p[0], "two".into(), true);
        assert_eq!(s.parts.len(), 1);
        assert_eq!(s.get(&p[0]).map(|x| (x.text.as_str(), x.edited)), Some(("two", true)));
        assert!(s.get(&p[1]).is_none());
        assert_eq!(key_of(" {\"a\":1} "), key_of("{\"a\":1}"));
        assert_eq!(default_name(&d), "walk - motion text.txt");
        // Combined texts, with what they were made from.
        s.put_combined(0, "k1".into(), "whole".into(), false);
        s.put_combined(0, "k2".into(), "whole again".into(), true);
        s.put_combined(2, "k3".into(), "shot 2".into(), false);
        assert_eq!(s.combined.len(), 2);
        assert_eq!(s.combined(0).map(|c| (c.from.as_str(), c.edited)), Some(("k2", true)));
        assert_ne!(from_key(&["a", "b"]), from_key(&["a b"]));
    }

    fn piece(shot: usize, start_s: f32, end_s: f32, chars: usize) -> Piece {
        Piece { shots: (shot, shot), start_s, end_s, text: "x".repeat(chars) }
    }

    #[test]
    fn a_shots_parts_are_merged_in_order() {
        let d = doc((1..=80).map(|i| frame(i, 1, "pose", "move")).collect());
        let p = parts(&d, 40);
        let texts = vec![Some("Character: A.".to_string()), None];
        assert!(shot_parts(&p, &texts, 1).is_none());
        let texts = vec![Some("Character: A.".to_string()), Some("Character: B.".to_string())];
        let both = shot_parts(&p, &texts, 1).unwrap();
        let m = shot_messages(&d, 1, &both);
        let text = &m[1].content;
        assert!(text.starts_with("Video: walk.mp4. Shot 1 (0.00 to 2.67 s) was written in 2 parts"));
        assert!(text.contains(
            "--- Part 1 (0.00 to 1.33 s) ---\nCharacter: A.\n\n--- Part 2 (1.33 to 2.67 s) ---\nCharacter: B."
        ));
        assert!(text.contains("Camera: one paragraph of the camera from 0.00 to 2.67 s"));
        assert_eq!(combine_params().max_tokens, COMBINE_MAX_TOKENS + crate::gen::STEP_THINKING_ROOM);
    }

    #[test]
    fn the_whole_video_is_combined_with_cuts_as_transitions() {
        let mut frames: Vec<DocFrame> = (1..=3).map(|i| frame(i, 1, "x", "y")).collect();
        frames.extend((4..=6).map(|i| frame(i, 2, "x", "y")));
        let d = doc(frames);
        let pieces = vec![
            Piece { text: "Look: A.".into(), ..piece(1, 0.0, 0.1, 0) },
            Piece { text: "Look: B.".into(), ..piece(2, 0.1, 0.2, 0) },
        ];
        let text = &video_messages(&d, &pieces, true)[1].content;
        assert!(text.contains("texts of the whole video (0.00 to 0.20 s, 2 shots)"));
        assert!(text.contains("--- Shot 1 (0.00 to 0.10 s) ---\nLook: A.\n\n--- Shot 2 (0.10 to 0.20 s) ---\nLook: B."));
        assert!(text.contains("\nMotion: one continuous text of everything that happens from 0.00 to 0.20 s"));
        assert!(text.contains("<time> s: cut to shot N"));
        let part = &video_messages(&d, &pieces, false)[1].content;
        assert!(part.contains("texts of this stretch of the video (0.00 to 0.20 s)"));
        assert!(clean_answer("Here:\nMotion: She walks.").starts_with("Motion: She walks."));
    }

    #[test]
    fn a_long_video_is_combined_in_groups() {
        let pieces: Vec<Piece> = (0..5).map(|k| piece(k + 1, k as f32, k as f32 + 1.0, 15_000)).collect();
        assert!(!fits(&pieces));
        let g = groups(&pieces);
        assert_eq!(g, vec![0..2, 2..4, 4..5]);
        let merged = group_piece(&pieces, g[1].clone(), "Motion: C.".into());
        assert_eq!((merged.shots, merged.start_s, merged.end_s), ((3, 4), 2.0, 4.0));
        assert_eq!(merged.label(), "Shots 3 to 4 (2.00 to 4.00 s)");
        // One piece longer than a request is a group of its own.
        assert_eq!(groups(&[piece(1, 0.0, 1.0, 50_000), piece(2, 1.0, 2.0, 10)]), vec![0..1, 1..2]);
        assert!(fits(&pieces[..2]));
    }

    #[test]
    fn the_motion_text_of_a_video_is_found_by_its_frames_json() {
        let dir = std::env::temp_dir().join(format!("bh3-motion-find-{}", std::process::id()));
        let saved_dir = dir.join(SAVED_DIR);
        std::fs::create_dir_all(&saved_dir).unwrap();
        let write_json = |name: &str, video: &str| {
            let path = dir.join(name);
            let json = serde_json::json!({ "video": video, "fps": 30.0, "frames": [{ "frame": 1, "details": "x" }] });
            std::fs::write(&path, json.to_string()).unwrap();
            path
        };
        let ours = write_json("ours.json", "D:/clips/a.mp4");
        let other = write_json("other.json", "D:/clips/b.mp4");
        let mut saved = Saved { input: Some(other), ..Saved::default() };
        saved.put(&parts(&doc(vec![frame(1, 1, "x", "")]), 60)[0], "Other video".into(), false);
        std::fs::write(saved_dir.join("1.json"), serde_json::to_string(&saved).unwrap()).unwrap();
        let mut saved = Saved { input: Some(ours.clone()), ..Saved::default() };
        let d = doc(vec![frame(1, 1, "x", ""), frame(2, 2, "x", "")]);
        let p = parts(&d, 60);
        saved.put(&p[1], "Shot two".into(), false);
        saved.put(&p[0], "Shot one".into(), false);
        std::fs::write(saved_dir.join("2.json"), serde_json::to_string(&saved).unwrap()).unwrap();
        let (input, text) = find_for_video_in(&saved_dir, Path::new(r"d:\clips\A.mp4")).unwrap();
        assert_eq!((input, text.as_str()), (ours.clone(), "Shot one\n\nShot two"));
        saved.put_combined(0, "k".into(), "The whole video".into(), false);
        std::fs::write(saved_dir.join("2.json"), serde_json::to_string(&saved).unwrap()).unwrap();
        assert_eq!(find_for_video_in(&saved_dir, Path::new("D:/clips/a.mp4")).unwrap().1, "The whole video");
        assert!(find_for_video_in(&saved_dir, Path::new("D:/clips/c.mp4")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
