//! The Fix page's render check: a ComfyUI render made from a Watch prompt, watched by Bonsai as
//! Watch watched the reference (the people from the clip, the camera from still frames) and
//! compared with the reference's notes; the differences become a fix there (planned and
//! versioned by Fix).
//!
//! - [`render_pieces`]: the render's pieces at the times of the reference's watched pieces (the
//!   render starts where the reference's first watched shot starts).
//! - [`notes`]: what a piece's two answers say of the pose, camera and movement (not the look,
//!   which a swap changes on purpose).
//! - [`compare_messages`] / [`parse_diffs`]: Bonsai lists what differs as `DIFF:` lines.
//! - [`fix_text`]: the ticked differences and the user's words as one fix for the plan.
//! - [`watch_for_prompt`]: the Watch notes of a render made without its motion video.
//! - [`Saved`]: per render (`improve\<key>.json` in the config folder): its prompt, its notes and
//!   the differences.

use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::frames::frame_time;
use crate::gen::{ChatMessage, GenParams, Role, ThinkingMode};
use crate::video_prompt::section;
use crate::watch::{self, Piece, SavedPiece, Step};

pub const SAVED_DIR: &str = "improve";

const COMPARE_SYSTEM: &str = "You compare a video model's render with the reference video it was made to copy, \
from two descriptions written by watching each of them. You list only differences a viewer would see in the \
movement, the poses, the timing, the framing and the camera, each with its time, plainly and exactly.";

/// One thing the render does differently from the reference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diff {
    /// `0.25-0.75 s`, or `whole clip`.
    pub when: String,
    /// movement, pose, timing, framing or camera.
    pub part: String,
    pub reference: String,
    pub render: String,
    /// Fixed with the next fix.
    #[serde(default = "yes")]
    pub ticked: bool,
}

fn yes() -> bool {
    true
}

impl Diff {
    /// `0.25-0.75 s (movement): <Video 1>: ...; the render: ...`.
    pub fn line(&self) -> String {
        format!(
            "{} ({}): in <Video 1> {}; in the render {}",
            self.when.trim(),
            self.part.trim(),
            self.reference.trim().trim_end_matches('.'),
            self.render.trim().trim_end_matches('.')
        )
    }
}

/// Everything kept for one render.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub render: PathBuf,
    /// The video the render copies (its motion video, or the video Watch made its prompt from).
    #[serde(default)]
    pub reference: Option<PathBuf>,
    /// The prompt the render was made from (its ComfyUI metadata).
    #[serde(default)]
    pub prompt: String,
    /// What Bonsai saw in the render, piece by piece (people and camera; no merge).
    #[serde(default)]
    pub pieces: Vec<SavedPiece>,
    #[serde(default)]
    pub diffs: Vec<Diff>,
    /// What the render already copies well.
    #[serde(default)]
    pub same: String,
}

/// The key of a render's saved file (its frame folder's name: path, size and time).
pub fn key_of(render: &Path) -> String {
    watch::key_of(render)
}

pub fn saved_path(key: &str) -> PathBuf {
    crate::config::config_dir().join(SAVED_DIR).join(format!("{key}.json"))
}

impl Saved {
    pub fn load(key: &str) -> Option<Self> {
        std::fs::read_to_string(saved_path(key)).ok().and_then(|t| serde_json::from_str(&t).ok())
    }

    pub fn save(&self, key: &str) -> anyhow::Result<()> {
        let path = saved_path(key);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    pub fn get(&self, piece: &Piece) -> Option<&SavedPiece> {
        self.pieces.iter().find(|s| s.shot == piece.shot && s.first == piece.first && s.last == piece.last)
    }

    /// The saved answers of `piece` (a new, empty one when there are none).
    pub fn entry(&mut self, piece: &Piece) -> &mut SavedPiece {
        let at = match self
            .pieces
            .iter()
            .position(|s| s.shot == piece.shot && s.first == piece.first && s.last == piece.last)
        {
            Some(at) => at,
            None => {
                self.pieces.push(SavedPiece {
                    shot: piece.shot,
                    first: piece.first,
                    last: piece.last,
                    ..SavedPiece::default()
                });
                self.pieces.len() - 1
            }
        };
        &mut self.pieces[at]
    }

    /// The next request of watching the render: each piece's people, then its camera.
    pub fn next_step(&self, pieces: &[Piece]) -> Option<(usize, Step)> {
        pieces.iter().enumerate().find_map(|(k, p)| match self.get(p) {
            Some(s) if !s.body.trim().is_empty() && !s.camera.trim().is_empty() => None,
            Some(s) if !s.body.trim().is_empty() => Some((k, Step::Camera)),
            _ => Some((k, Step::Body)),
        })
    }

    /// Requests left to watch the render.
    pub fn steps_left(&self, pieces: &[Piece]) -> usize {
        pieces
            .iter()
            .map(|p| match self.get(p) {
                Some(s) => usize::from(s.body.trim().is_empty()) + usize::from(s.camera.trim().is_empty()),
                None => 2,
            })
            .sum()
    }
}

/// A render piece and the reference piece it copies (an index into the reference's pieces).
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub render: Piece,
    pub reference: usize,
}

/// The render's pieces at the times of the reference's watched pieces: the render starts where
/// the reference's first watched shot starts (the prompt's clip), each piece keeps its length,
/// and pieces past the render's end are left out. `ref_fps` is the reference's frame rate,
/// `count` and `fps` the render's frames.
pub fn render_pieces(reference: &watch::Saved, ref_fps: f32, count: usize, fps: f32) -> Vec<Pair> {
    let watched = |p: &SavedPiece| !p.body.trim().is_empty() && !p.camera.trim().is_empty();
    let in_clip = |p: &SavedPiece| reference.shots.is_empty() || reference.shots.iter().any(|s| s.shot == p.shot);
    let mut refs: Vec<(usize, &SavedPiece)> =
        reference.pieces.iter().enumerate().filter(|(_, p)| watched(p) && in_clip(p)).collect();
    refs.sort_by_key(|(_, p)| p.first);
    let offset = reference
        .shots
        .first()
        .map(|s| s.start_s)
        .or_else(|| refs.first().map(|(_, p)| frame_time(p.first, ref_fps)))
        .unwrap_or(0.0);
    let length = frame_time(count, fps);
    let mut out: Vec<Pair> = Vec::new();
    for (i, p) in refs {
        let (t0, t1) = (frame_time(p.first, ref_fps) - offset, frame_time(p.last + 1, ref_fps) - offset);
        if t0 < -0.02 || t0 >= length - 0.05 {
            continue;
        }
        let first = (t0.max(0.0) * fps).round() as usize;
        let last = ((t1 * fps).round() as usize).saturating_sub(1).min(count.saturating_sub(1));
        if last <= first {
            continue;
        }
        out.push(Pair {
            render: Piece {
                shot: p.shot,
                index: 1,
                of: 1,
                first,
                last,
                start_s: frame_time(first, fps),
                end_s: frame_time(last + 1, fps),
            },
            reference: i,
        });
    }
    // Pieces of one shot counted.
    for k in 0..out.len() {
        let shot = out[k].render.shot;
        let of = out.iter().filter(|p| p.render.shot == shot).count();
        let index = out[..k].iter().filter(|p| p.render.shot == shot).count() + 1;
        out[k].render.index = index;
        out[k].render.of = of;
    }
    out
}

/// What a piece's answers say of the pose, the camera and the movement (not the look), with
/// times from `start` (the piece's start in the clip).
pub fn notes(piece: &SavedPiece, start: f32) -> String {
    let mut out: Vec<String> = Vec::new();
    for (name, label, text) in [
        ("pose", "Pose", &piece.camera),
        ("camera", "Camera", &piece.camera),
        ("motion", "Movement", &piece.body),
        ("beats", "Beats", &piece.body),
    ] {
        if let Some(body) = section(text, name) {
            out.push(format!("{label}: {}", watch::shift_times(body.trim(), start)));
        }
    }
    out.join("\n")
}

/// The Watch notes a render's prompt was made from, when the render did not get the motion video
/// (Watch's prompt without the video) or its motion video is a copy Watch never watched: the
/// watched video whose prompt is the render's (the same words; else the most words in common,
/// at least 60 %). Its `video` is the reference.
pub fn watch_for_prompt(prompt: &str) -> Option<watch::Saved> {
    let dir = crate::config::config_dir().join(watch::SAVED_DIR);
    let saved: Vec<watch::Saved> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| serde_json::from_str::<watch::Saved>(&t).ok())
        .filter(|s| !s.pieces.is_empty())
        .collect();
    best_watch_match(prompt, &saved).map(|i| saved[i].clone())
}

/// The candidate whose prompt matches `prompt` best (see [`watch_for_prompt`]).
pub fn best_watch_match(prompt: &str, candidates: &[watch::Saved]) -> Option<usize> {
    let words = |t: &str| -> std::collections::BTreeSet<String> {
        t.split_whitespace()
            .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase())
            .filter(|w| !w.is_empty())
            .collect()
    };
    let flat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let target = flat(prompt);
    if target.is_empty() {
        return None;
    }
    if let Some(i) = candidates.iter().position(|c| flat(&c.prompt.prompt) == target) {
        return Some(i);
    }
    let ours = words(prompt);
    candidates
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let theirs = words(&c.prompt.prompt);
            let shared = ours.intersection(&theirs).count() as f32;
            let all = ours.union(&theirs).count().max(1) as f32;
            (i, shared / all)
        })
        .filter(|(_, score)| *score >= 0.6)
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Sampling of the comparison: thinking off, little warmth (an exact list).
pub fn compare_params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.2, max_tokens: 1500, ..GenParams::default() }
}

/// The request that compares the render's notes with the reference's, piece by piece
/// (`pairs`: a label with its times, the reference's notes, the render's), with the prompt the
/// render was made from.
pub fn compare_messages(prompt: &str, pairs: &[(String, String, String)]) -> Vec<ChatMessage> {
    let mut text = String::from(
        "A video model made the render from the prompt below to copy the reference video <Video 1>: the same \
         movement, poses, timing, framing and camera. The person, the clothes and the place come from a picture and \
         are meant to differ from the reference: never list them.\n\nThe prompt:\n",
    );
    text.push_str(prompt.trim());
    for (label, reference, render) in pairs {
        text.push_str(&format!(
            "\n\n=== {label} ===\n--- The reference (what the render should copy) ---\n{}\n--- The render ---\n{}",
            reference.trim(),
            render.trim()
        ));
    }
    text.push_str(
        "\n\nCompare the render with the reference, moment by moment. Write each difference a viewer would see in \
         the movement, the poses, the timing, the framing or the camera as one line:\n\
         DIFF: 0.25-0.75 s | movement | reference: what the reference does there | render: what the render does \
         there\n\
         (the times of the moment, or \"whole clip\"; the second field is movement, pose, timing, framing or \
         camera). Name the body part, the arm or leg by the person's own right or left and every direction by the \
         picture's sides and the camera. Then one line:\n\
         SAME: what the render already copies well.\n\
         When the descriptions say the same, write no DIFF line for it. Plain text, no markdown, nothing else.",
    );
    vec![ChatMessage::new(Role::System, COMPARE_SYSTEM), ChatMessage::new(Role::User, text)]
}

/// The `DIFF:` lines of a comparison and its `SAME:` line (lenient: list marks, bold, case,
/// `Reference:` / `Render:` labels or none).
pub fn parse_diffs(answer: &str) -> (Vec<Diff>, String) {
    let mut diffs = Vec::new();
    let mut same = String::new();
    for line in answer.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•', ' ']).replace("**", "");
        let Some((head, rest)) = line.split_once(':') else { continue };
        match head.trim().to_ascii_uppercase().as_str() {
            "DIFF" => {
                let fields: Vec<&str> = rest.split('|').map(str::trim).collect();
                if fields.len() < 4 {
                    continue;
                }
                let strip = |s: &str, label: &str| {
                    let low = s.to_ascii_lowercase();
                    match low.strip_prefix(label) {
                        Some(_) => s[label.len()..].trim_start_matches([':', ' ']).trim().to_string(),
                        None => s.trim().to_string(),
                    }
                };
                diffs.push(Diff {
                    when: fields[0].to_string(),
                    part: fields[1].to_ascii_lowercase(),
                    reference: strip(fields[2], "reference"),
                    render: strip(&fields[3..].join(" | "), "render"),
                    ticked: true,
                });
            }
            "SAME" => same = rest.trim().to_string(),
            _ => {}
        }
    }
    (diffs, same)
}

/// The fix the plan starts from: the ticked differences (what `<Video 1>` does, what the render
/// did) and the user's own words.
pub fn fix_text(diffs: &[Diff], own: &str) -> String {
    let ticked: Vec<&Diff> = diffs.iter().filter(|d| d.ticked).collect();
    let own = own.trim();
    let mut out = String::new();
    if !ticked.is_empty() {
        out.push_str(
            "The render made from this prompt does not copy <Video 1> here. Make the prompt say clearly and fully \
             what <Video 1> does at these moments, replacing the words that let the render go wrong:",
        );
        for d in ticked {
            out.push_str(&format!("\n- {}", d.line()));
        }
    }
    if !own.is_empty() {
        if !out.is_empty() {
            out.push_str("\nAlso, as I saw it in the render: ");
        }
        out.push_str(own);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference() -> watch::Saved {
        let piece = |shot: usize, first: usize, last: usize| SavedPiece {
            shot,
            first,
            last,
            body: "Look: a woman.\n\nMotion: She turns.\n\nBeats:\n0.00-0.50 s: turns to the camera".into(),
            camera: "Look: a woman.\nPose: At 0.00 s side-on. At 0.95 s facing the camera.\n\nCamera: arcs right."
                .into(),
            ..SavedPiece::default()
        };
        watch::Saved {
            // Shot 4 of the video (2.00 to 4.00 s at 24 fps) in two pieces; shot 5 not in the prompt.
            pieces: vec![piece(4, 48, 71), piece(4, 72, 95), piece(5, 96, 140)],
            shots: vec![watch::SavedShot { shot: 4, start_s: 2.0, end_s: 4.0, ..watch::SavedShot::default() }],
            ..watch::Saved::default()
        }
    }

    #[test]
    fn the_render_is_cut_where_the_reference_was_watched() {
        // A 1.63 s render (39 frames at 24 fps): the first piece whole, the second cut at its end.
        let pairs = render_pieces(&reference(), 24.0, 39, 24.0);
        assert_eq!(pairs.len(), 2);
        assert_eq!((pairs[0].render.first, pairs[0].render.last, pairs[0].reference), (0, 23, 0));
        assert_eq!((pairs[1].render.first, pairs[1].render.last, pairs[1].reference), (24, 38, 1));
        assert_eq!((pairs[1].render.index, pairs[1].render.of), (2, 2));
        assert!((pairs[1].render.start_s - 1.0).abs() < 1e-4);
    }

    #[test]
    fn notes_leave_the_look_out() {
        let r = reference();
        let text = notes(&r.pieces[1], 1.0);
        assert_eq!(
            text,
            "Pose: At 1.00 s side-on. At 1.95 s facing the camera.\nCamera: arcs right.\nMovement: She turns.\n\
             Beats: 1.00-1.50 s: turns to the camera"
        );
        assert!(!text.contains("a woman"));
    }

    #[test]
    fn differences_are_read_and_become_one_fix() {
        let answer = "**DIFF:** 0.25-0.75 s | Movement | Reference: turns from side-on to face the camera | Render: \
                      keeps facing the camera\n- DIFF: whole clip | camera | the camera arcs right | the camera stays \
                      still\nDIFF: broken line\nSAME: the right arm sweep at 0.75 s.";
        let (diffs, same) = parse_diffs(answer);
        assert_eq!(diffs.len(), 2);
        assert_eq!(diffs[0].part, "movement");
        assert_eq!(diffs[0].reference, "turns from side-on to face the camera");
        assert_eq!(diffs[1].render, "the camera stays still");
        assert_eq!(same, "the right arm sweep at 0.75 s.");
        let mut diffs = diffs;
        diffs[1].ticked = false;
        let fix = fix_text(&diffs, "she should cross her feet at the end");
        assert!(fix.contains(
            "\n- 0.25-0.75 s (movement): in <Video 1> turns from side-on to face the camera; in the render keeps \
             facing the camera"
        ));
        assert!(!fix.contains("arcs right"));
        assert!(fix.ends_with("\nAlso, as I saw it in the render: she should cross her feet at the end"));
        assert_eq!(fix_text(&[], " only mine "), "only mine");
        assert!(compare_messages("PROMPT", &[("Shot 1".into(), "a".into(), "b".into())])[1]
            .content
            .contains("=== Shot 1 ===\n--- The reference (what the render should copy) ---\na\n--- The render ---\nb"));
    }

    #[test]
    fn a_render_without_its_video_finds_the_watch_notes_by_its_prompt() {
        let with = |prompt: &str| {
            let mut s = reference();
            s.prompt.prompt = prompt.into();
            s
        };
        let candidates = [
            with("subject_definitions: a man in a red coat walks along a beach at dusk"),
            with("subject_definitions:\n<Subject 1> is the woman from <Picture 1>, turning side-on by a pool."),
        ];
        // The same words, whatever the spaces.
        let render = "subject_definitions: <Subject 1> is the woman from <Picture 1>,  turning side-on by a pool.";
        assert_eq!(best_watch_match(render, &candidates), Some(1));
        // A fixed version: most words still in common.
        let fixed = "subject_definitions: <Subject 1> is the woman from <Picture 1>, turning side-on by a blue pool.";
        assert_eq!(best_watch_match(fixed, &candidates), Some(1));
        assert_eq!(best_watch_match("a cat sleeps on a sofa", &candidates), None);
        assert_eq!(best_watch_match("", &candidates), None);
    }

    #[test]
    fn the_render_is_watched_people_first_then_camera() {
        let pieces: Vec<Piece> = render_pieces(&reference(), 24.0, 39, 24.0).into_iter().map(|p| p.render).collect();
        let mut saved = Saved::default();
        assert_eq!(saved.next_step(&pieces), Some((0, Step::Body)));
        assert_eq!(saved.steps_left(&pieces), 4);
        saved.entry(&pieces[0]).body = "people".into();
        assert_eq!(saved.next_step(&pieces), Some((0, Step::Camera)));
        saved.entry(&pieces[0]).camera = "camera".into();
        assert_eq!(saved.next_step(&pieces), Some((1, Step::Body)));
        assert_eq!(saved.steps_left(&pieces), 2);
    }
}
