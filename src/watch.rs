//! Watch: Bonsai watches a video shot by shot and writes the motion text from it - its video
//! input for what the people do, still frames for the camera - with no frame notes.
//!
//! - [`pieces`]: the shots of the video's cuts, a long one split into pieces of about
//!   [`PIECE_S`] (Bonsai's video input looks at only a few frames of a clip).
//! - Three requests per piece ([`Step`]): [`body_messages`] sends the piece as a clip (made from
//!   the decoded frames, [`crate::video::encode_clip`]) and asks what each person does - slowed
//!   down ([`SLOW`]) so Bonsai, which samples a clip at a fixed rate, sees more of its frames, the
//!   answer's times scaled back ([`body_text`]);
//!   [`camera_messages`] sends [`FRAMES`] frames with their times and asks for the framing and
//!   every camera move; [`merge_messages`] joins the two into Look / Motion / Camera / Environment
//!   / Beats. Times are the piece's own (from 0.00 s); [`piece_text`] moves them to the video's.
//! - [`shot_messages`] joins a shot's pieces; the shots are combined into the whole video's text
//!   with [`motion_text::video_messages_for`] (in groups when too long).
//! - [`Saved`]: every answer, per video, so the page reopens them; a merged or combined text keeps
//!   the key of what it was made from and is out of date when that changes.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Context;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::frames::frame_time;
use crate::gen::{ChatMessage, GenParams, ImageAttachment, Role};
use crate::motion_text::{self, SavedCombined};

/// A shot longer than this is split into pieces about this long (seconds).
pub const PIECE_S: f32 = 3.0;
pub const PIECE_S_RANGE: std::ops::RangeInclusive<f32> = 2.0..=5.0;
/// Frames sent for the camera of a piece, and the counts offered.
pub const FRAMES: usize = 16;
pub const FRAME_CHOICES: [usize; 4] = [8, 12, 16, 24];
/// The clip plays this many times slower (each frame held longer, none made up): llama-server
/// samples a clip at a fixed rate, so a slower clip gives Bonsai more of its frames. The choices
/// offered: normal, half and a third of the speed.
pub const SLOW: u32 = 2;
pub const SLOW_CHOICES: [u32; 3] = [1, 2, 3];
pub const TEMPERATURE: f32 = 0.3;
/// The clip's request runs cooler: its body movements varied from run to run at 0.3.
pub const BODY_TEMPERATURE: f32 = 0.1;
pub const MAX_TOKENS: u32 = 2_400;
pub const MERGE_MAX_TOKENS: u32 = 3_000;
pub const SAVED_DIR: &str = "watch";

pub const SYSTEM_PROMPT: &str = "You watch a video and describe its motion for someone who writes prompts for a \
video model: how the people look, everything they do, and what the camera does, with times. You describe only \
what the video shows.";

const MERGE_SYSTEM_PROMPT: &str = "You join two descriptions of the same piece of video - one of what the people \
do, one of the camera - into one smooth, complete description of its motion for someone who writes prompts for a \
video model. You keep every movement, camera move and time they give, unless the still frames show a body part \
somewhere else, and never add anything they do not say.";

/// A piece of a shot: asked in three requests.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    /// The shot (from 1, counted over all the video's shots).
    pub shot: usize,
    /// The piece of the shot (from 1) and the pieces in the shot.
    pub index: usize,
    pub of: usize,
    /// First and last frame (0-based, of the whole video at its own rate).
    pub first: usize,
    pub last: usize,
    pub start_s: f32,
    pub end_s: f32,
}

impl Piece {
    pub fn frames(&self) -> usize {
        self.last + 1 - self.first
    }

    pub fn length_s(&self) -> f32 {
        self.end_s - self.start_s
    }

    /// `Shot 2` / `Shot 2, piece 1 of 3`, with its times.
    pub fn label(&self) -> String {
        match self.of {
            1 => format!("Shot {} ({:.2} - {:.2} s)", self.shot, self.start_s, self.end_s),
            of => {
                format!("Shot {}, piece {} of {of} ({:.2} - {:.2} s)", self.shot, self.index, self.start_s, self.end_s)
            }
        }
    }
}

/// The pieces of the used shots: `shots` as (first, last) frame (the video's cuts), each
/// split into pieces of about `piece_s` seconds, of at least 2 frames.
pub fn pieces(shots: &[(usize, usize)], used: impl Fn(usize) -> bool, fps: f32, piece_s: f32) -> Vec<Piece> {
    let mut out = Vec::new();
    for (k, &(a, b)) in shots.iter().enumerate() {
        if !used(a) || b < a {
            continue;
        }
        let frames = b + 1 - a;
        let length = frames as f32 / fps.max(1.0);
        let n = ((length / piece_s.max(0.5)).ceil() as usize).clamp(1, (frames / 2).max(1));
        for i in 0..n {
            let (first, next) = (a + i * frames / n, a + (i + 1) * frames / n);
            out.push(Piece {
                shot: k + 1,
                index: i + 1,
                of: n,
                first,
                last: next - 1,
                start_s: frame_time(first, fps),
                end_s: frame_time(next, fps),
            });
        }
    }
    out
}

/// `n` frames of `first..=last`, evenly spread, the first and the last among them (all of them
/// when there are fewer).
pub fn pick_frames(first: usize, last: usize, n: usize) -> Vec<usize> {
    let count = last + 1 - first;
    if n >= count {
        return (first..=last).collect();
    }
    if n < 2 {
        return vec![first];
    }
    let mut out: Vec<usize> =
        (0..n).map(|k| first + ((k as f32 * (count - 1) as f32 / (n - 1) as f32).round() as usize)).collect();
    out.dedup();
    out
}

/// `normal` / `½` / `⅓` (of the speed).
pub fn slow_label(slow: u32) -> String {
    match slow {
        0 | 1 => "normal".into(),
        2 => "½".into(),
        3 => "⅓".into(),
        n => format!("1/{n}"),
    }
}

/// Where the clip of `piece` played `slow` times slower is kept: the video's frame folder.
pub fn clip_path(video: &Path, piece: &Piece, slow: u32) -> PathBuf {
    let speed = if slow > 1 { format!("-x{slow}") } else { String::new() };
    crate::video::frames_dir(video).join("watch").join(format!("clip-{:05}-{:05}{speed}.mp4", piece.first, piece.last))
}

/// The three requests of a piece.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The clip: what the people do.
    Body,
    /// The frames: the camera.
    Camera,
    /// Both answers into one text.
    Merge,
}

impl Step {
    pub fn label(&self) -> &'static str {
        match self {
            Step::Body => "people (video)",
            Step::Camera => "camera (frames)",
            Step::Merge => "merge",
        }
    }
}

/// Sampling: thinking xhigh with room for it ([`crate::gen::thinking_step`]), a little warmth
/// for smooth sentences (less for the clip).
pub fn params(step: Step) -> GenParams {
    let max_tokens = if step == Step::Merge { MERGE_MAX_TOKENS } else { MAX_TOKENS };
    let temperature = if step == Step::Body { BODY_TEMPERATURE } else { TEMPERATURE };
    crate::gen::thinking_step(GenParams { temperature, max_tokens, ..GenParams::default() })
}

/// `Video: x.mp4. Shot 2 of 5, 3.07 to 4.67 s of the video (part 1 of 2 of the shot).`
fn where_line(name: &str, shots: usize, piece: &Piece) -> String {
    let part = match piece.of {
        1 => String::new(),
        of => format!(" (piece {} of {of} of the shot)", piece.index),
    };
    format!(
        "Video: {name}. Shot {} of {shots}, {:.2} to {:.2} s of the video{part}.",
        piece.shot, piece.start_s, piece.end_s
    )
}

/// How a body's facing is told: where its chest and face point. Watch wrote `side profile facing
/// the picture's right side` of a person kneeling with the chest toward the picture's left.
const FACING: &str = "A body faces where its chest and face point: kneeling side-on with the chest toward the \
picture's left and the back toward its right is facing the picture's left.";

/// A camera that follows someone: Watch read a crawl the camera panned along with as hips moving in
/// place, and the camera as fixed.
const FOLLOWING: &str = "A person who stays in the same place in the picture while the room slides past behind \
them is travelling - walking, crawling - and the camera is following them, toward the side the room slides away \
from.";

/// How the picture moves over a piece, measured from its frames: each frame (every
/// [`MOVE_STEP`]th) lined up with the next by the slide and zoom that fit best. Bonsai called the
/// camera fixed for a crawl it panned along with - the person stayed in place in the 16 frames
/// while the room slid by about a third of the picture's width; told the measure, it can tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureMove {
    /// How far the picture's content slides across, as a share of its width (+ toward the
    /// picture's right).
    pub slide_x: f32,
    /// Up and down, as a share of its height (+ down).
    pub slide_y: f32,
    /// How much it grows (1.10: a tenth bigger at the end).
    pub zoom: f32,
}

/// Frames apart that are lined up (a sixth of a second at 24 fps).
pub const MOVE_STEP: usize = 4;
/// The long side of the small grey frames measured.
const MOVE_SIDE: usize = 72;
/// A slide of this share of the picture, or a zoom of this much, is told.
const MOVE_TOLD: f32 = 0.12;
const ZOOM_TOLD: f32 = 0.07;

impl PictureMove {
    /// Measured from small grey frames (`w` x `h`, row by row), in order.
    pub fn measure(frames: &[Vec<f32>], w: usize, h: usize) -> Self {
        let (mut x, mut y, mut zoom) = (0i32, 0i32, 1.0f32);
        for pair in frames.windows(2) {
            let (scale, dx, dy) = line_up(&pair[0], &pair[1], w, h);
            x += dx;
            y += dy;
            zoom *= scale;
        }
        PictureMove { slide_x: x as f32 / w.max(1) as f32, slide_y: y as f32 / h.max(1) as f32, zoom }
    }

    /// What the camera step is told: the measure and how to read it (`None` when the picture
    /// hardly moves).
    pub fn told(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        let pct = |v: f32| (v.abs() * 100.0).round() as i32;
        if self.slide_x.abs() >= MOVE_TOLD {
            let (to, camera) = if self.slide_x > 0.0 { ("right", "left") } else { ("left", "right") };
            parts.push(format!(
                "the picture's content slides toward the picture's {to} by about {}% of its width (if the \
                 background slides while the person stays in place, the camera pans or trucks toward the picture's \
                 {camera}, following them)",
                pct(self.slide_x)
            ));
        }
        if self.slide_y.abs() >= MOVE_TOLD {
            let (to, camera) = if self.slide_y > 0.0 { ("down", "up") } else { ("up", "down") };
            parts.push(format!(
                "it slides {to} by about {}% of its height (the camera tilts or rises {camera} when the background \
                 slides)",
                pct(self.slide_y)
            ));
        }
        if (self.zoom - 1.0).abs() >= ZOOM_TOLD {
            let (how, camera) = if self.zoom > 1.0 {
                ("grows", "pushes in or zooms in")
            } else {
                ("shrinks", "pulls back or zooms out")
            };
            parts.push(format!(
                "it {how} by about {}% (the camera {camera} when the background does too)",
                pct(self.zoom - 1.0)
            ));
        }
        (!parts.is_empty()).then(|| {
            format!(
                "Measured from the frames, lining each one up with the next: over the piece {}. Check it against \
                 the background of the first and the last frame.",
                parts.join("; ")
            )
        })
    }

    /// What the people step is told: a sideways slide, as a person who may be travelling with
    /// the camera following (`None` without one). Told only of the camera's measure, the people
    /// step still wrote a crawl the camera panned along with as `holds still with minimal
    /// movement`.
    pub fn told_people(&self) -> Option<String> {
        if self.slide_x.abs() < MOVE_TOLD {
            return None;
        }
        let (to, goes) = if self.slide_x > 0.0 { ("right", "left") } else { ("left", "right") };
        Some(format!(
            "Measured from the frames: over the piece the picture's content slides toward the picture's {to} by about \
             {}% of its width. Where a person stays in the same place in the picture meanwhile, the room is sliding \
             past behind them and the camera is following them: they travel toward the picture's {goes} - walking, \
             crawling, shuffling - so describe each step of the hands, knees or feet that carries them.",
            (self.slide_x.abs() * 100.0).round() as i32
        ))
    }
}

/// The slide (whole pixels) and zoom that best take `a` to `b`, the edges left out.
fn line_up(a: &[f32], b: &[f32], w: usize, h: usize) -> (f32, i32, i32) {
    const SCALES: [f32; 5] = [0.94, 0.97, 1.0, 1.03, 1.06];
    let margin = (w.min(h) / 8).max(1);
    let (cx, cy) = ((w as f32 - 1.0) / 2.0, (h as f32 - 1.0) / 2.0);
    let error = |scale: f32, dx: i32, dy: i32| {
        let mut err = 0.0;
        let mut n = 0usize;
        for y in margin..h.saturating_sub(margin) {
            let sy = ((y as f32 - cy) / scale + cy - dy as f32).round().clamp(0.0, h as f32 - 1.0) as usize;
            for x in margin..w.saturating_sub(margin) {
                let sx = ((x as f32 - cx) / scale + cx - dx as f32).round().clamp(0.0, w as f32 - 1.0) as usize;
                err += (a[sy * w + sx] - b[y * w + x]).abs();
                n += 1;
            }
        }
        err / n.max(1) as f32
    };
    // No move first: another must fit better (a still picture measures none).
    let mut best = (error(1.0, 0, 0), 1.0, 0, 0);
    for scale in SCALES {
        for dx in -5i32..=5 {
            for dy in -4i32..=4 {
                let err = error(scale, dx, dy);
                if err < best.0 - 1e-3 {
                    best = (err, scale, dx, dy);
                }
            }
        }
    }
    (best.1, best.2, best.3)
}

/// How the picture moves over `piece`, measured from its decoded frames (`None` when they cannot
/// be read).
pub fn picture_move(frames: &crate::video::PlayFrames, piece: &Piece) -> Option<PictureMove> {
    let mut size = None;
    let mut grey: Vec<Vec<f32>> = Vec::new();
    for i in (piece.first..=piece.last).step_by(MOVE_STEP) {
        let img = image::open(frames.frame(i)).ok()?.to_luma8();
        let (w, h) = *size.get_or_insert_with(|| {
            let (iw, ih) = (img.width().max(1) as usize, img.height().max(1) as usize);
            match iw >= ih {
                true => (MOVE_SIDE, (MOVE_SIDE * ih / iw).max(8)),
                false => ((MOVE_SIDE * iw / ih).max(8), MOVE_SIDE),
            }
        });
        let small = image::imageops::resize(&img, w as u32, h as u32, image::imageops::FilterType::Triangle);
        grey.push(small.into_raw().into_iter().map(f32::from).collect());
    }
    let (w, h) = size?;
    (grey.len() >= 2).then(|| PictureMove::measure(&grey, w, h))
}

/// The still frames sent with a piece's clip: the first, the last and two between.
pub const STILLS: usize = 4;

/// The still frames of `piece` sent with its clip ([`STILLS`] of them, read from the decoded
/// frames).
pub fn stills(frames: &crate::video::PlayFrames, piece: &Piece) -> Result<Vec<(usize, ImageAttachment)>, String> {
    pick_frames(piece.first, piece.last, STILLS)
        .into_iter()
        .map(|i| ImageAttachment::from_file(&frames.frame(i)).map(|img| (i, img)).map_err(|e| format!("{e:#}")))
        .collect()
}

/// The clip of `piece` (played `slow` times slower) and still frames of it (frame index and
/// picture; `fps` the video's rate) with the question of what the people do (the camera is asked
/// separately). The stills are sharper than the clip and every movement must agree with them:
/// from the clip alone Watch made up a knee lift, a foot off the floor and a forward tilt for a
/// person kneeling still. The answer's times are the clip's: [`body_text`] scales them back.
#[allow(clippy::too_many_arguments)]
pub fn body_messages(
    name: &str,
    shots: usize,
    piece: &Piece,
    clip: ImageAttachment,
    stills: Vec<(usize, ImageAttachment)>,
    fps: f32,
    moved: Option<PictureMove>,
    slow: u32,
) -> Vec<ChatMessage> {
    let slow = slow.max(1);
    let len = piece.length_s() * slow as f32;
    let speed = match slow {
        1 => String::new(),
        2 => " played at half speed, so every movement can be seen".into(),
        n => format!(" played at 1/{n} of its speed, so every movement can be seen"),
    };
    let speeds = match slow {
        1 => "",
        _ => " Describe how fast each movement is as it would be at normal speed.",
    };
    let n = stills.len();
    let stills_text = match n {
        0 => String::new(),
        n => format!(
            " The {n} pictures after the clip are still frames of it, each with its time in the clip; they are \
             sharper than the clip and show where each person's body, head, arms, hands, legs and feet are at \
             those moments. Every movement you write must agree with them: a body part in the same place in two \
             stills stayed there between them unless the clip clearly shows it move and come back."
        ),
    };
    let travel = moved.and_then(|m| m.told_people()).map(|t| format!(" {t}")).unwrap_or_default();
    let images: Vec<ImageAttachment> = std::iter::once(clip)
        .chain(stills.into_iter().map(|(f, img)| {
            img.with_caption(format!("Still at {:.2} s:", frame_time(f - piece.first, fps) * slow as f32))
        }))
        .collect();
    let text = format!(
        "{}\n\nThis clip is that piece{speed}; its times run from 0.00 s to {len:.2} s. The camera is \
         described separately from still frames, so here watch the people.{speeds}{stills_text} Describe the clip \
         in exactly this form:\n\n\
         Look: each person's whole look (Subject 1, Subject 2) - hair, face, body, clothing and how it sits.\n\
         Motion: one continuous paragraph of everything each person does from 0.00 to {len:.2} s, in order with \
         times: each body part (head, arms, hands, hips, legs, feet), which way, how far, how fast, and what the \
         movement does to the clothing, the body and the hair. Notice the weight shifts, steps, leg crossings, \
         turns, bends and sways the clip shows. When a person holds a pose, say that they hold still (\"holds \
         still, kneeling upright\"): never make up a movement to fill the time. {FOLLOWING}{travel} Say which arm, hand, \
         leg or foot by the person's own right and left, but every direction as the picture shows it: toward the \
         camera, away from it, or toward the picture's left or right side - for a turn, which way the body faces \
         before and after it (\"from facing the picture's right side to facing the camera\"), never only \"turns \
         left\". {FACING}\n\
         Beats:\n0.00-<time> s: what each person does\n(one line for each stretch where the movement changes - a \
         stretch of holding still is one line - the last one ending at {len:.2} s)\n\n\
         Give times in seconds with two decimals, never past {len:.2} s. Name body parts plainly. Plain text, no \
         markdown, nothing before the first line of the form.",
        where_line(name, shots, piece)
    );
    vec![
        ChatMessage::new(Role::System, SYSTEM_PROMPT),
        ChatMessage::new(Role::User, text).with_images(images).images_first(),
    ]
}

/// `frames` of `piece` (frame index and picture, in order) with the question of what the camera
/// does; each picture goes with its time in the piece.
pub fn camera_messages(
    name: &str,
    shots: usize,
    piece: &Piece,
    frames: Vec<(usize, ImageAttachment)>,
    fps: f32,
    moved: Option<PictureMove>,
) -> Vec<ChatMessage> {
    let len = piece.length_s();
    let n = frames.len();
    let measured = moved.and_then(|m| m.told()).map(|t| format!(" {t}")).unwrap_or_default();
    let last = frames.last().map(|&(f, _)| frame_time(f - piece.first, fps)).unwrap_or(len);
    let images: Vec<ImageAttachment> = frames
        .into_iter()
        .enumerate()
        .map(|(k, (f, img))| img.with_caption(format!("Frame {} at {:.2} s:", k + 1, frame_time(f - piece.first, fps))))
        .collect();
    let text = format!(
        "{}\n\nThese {n} pictures are frames of that piece, in order, each with its time in the piece (from 0.00 \
         s to {len:.2} s). Compare them with each other to see how the camera moves: a person who grows in the \
         picture while less of them and of the place shows means the camera pushes in or zooms in; one who \
         shrinks while more shows means it pulls back or zooms out. A person who stays in the middle while the \
         background swings behind them - the lines of the ground and the place turning, a new side of the place \
         coming into view - means the camera arcs (orbits) around them, to the left or to the right; a pan turns \
         the camera from one spot, so the person slides across the picture; a truck moves it sideways, the near \
         things passing faster than the far ones. {FOLLOWING} Then the camera pans or trucks with them: it is \
         not fixed, even though they stay in place in the picture - compare the background of the first and the \
         last frame.{measured} Look at where the horizon sits and how much ground shows to \
         tell the camera's height and angle: a high horizon and much ground means above, looking down; a low \
         horizon and much sky means below, looking up. Describe the piece in exactly this form:\n\n\
         Look: each person's whole look (Subject 1, Subject 2) - hair, face, body, clothing and how it sits.\n\
         Pose: for each person, in the first frame (0.00 s) and in the last frame ({last:.2} s), which way the \
         body and the face are turned (to the camera, three-quarter or side-on toward the picture's left or right \
         side, or the back to the camera; {FACING}), then where the head, arms, hands, legs and feet are, only \
         as those two pictures show them.\n\
         Camera: one paragraph of the camera: the framing at the start and at the end (the shot size, which part \
         of each person is in the picture - look at the bottom edge: \"from head to feet\" when the feet are in \
         it, \"from the knees up\" only when the legs are cut at the knees - how much of the picture's height \
         they fill), the camera's height and angle (eye level, above looking down, below looking up), and every \
         zoom, push in, pull back, arc (orbit) to the left or right, pan, truck, tilt, rise, lowering or hold, \
         with its times and relative to whom.\n\
         Environment: one paragraph of the place, the background and the light, and what comes into view or \
         changes, with times.\n\
         Beats:\n0.00-<time> s: what the camera does\n(one line for each stretch where the camera changes, the \
         last one ending at {len:.2} s)\n\n\
         Give times in seconds with two decimals, never past {len:.2} s. Plain text, no markdown, nothing before \
         the first line of the form.",
        where_line(name, shots, piece)
    );
    vec![
        ChatMessage::new(Role::System, SYSTEM_PROMPT),
        ChatMessage::new(Role::User, text).with_images(images).images_first(),
    ]
}

/// The request that joins the people's text (from the clip) and the camera's (from the frames).
pub fn merge_messages(name: &str, shots: usize, piece: &Piece, body: &str, camera: &str) -> Vec<ChatMessage> {
    let len = piece.length_s();
    let text = format!(
        "{}\n\nTwo descriptions of this piece were written: one from the clip, of what the people do, and one \
         from still frames, of the camera. Both count time from the start of the piece (0.00 to {len:.2} s).\n\n\
         --- The people (from the clip) ---\n{}\n\n--- The camera (from the frames) ---\n{}\n\n\
         Join them into one text of the piece in exactly this form:\n\n\
         Look: each person's whole look, once, as the second text has it (the still frames are sharper: hair, \
         face and clothing as they show them), adding from the first text only details the second does not \
         mention.\n\
         Motion: one continuous paragraph of everything that happens from 0.00 to {len:.2} s, in order with \
         times: what each person does (from the first text) and what the camera does at the same moment (from \
         the second).\n\
         Camera: one paragraph of the camera, as the second text has it: the framing at the start and at the end \
         and every move with its times.\n\
         Environment: one paragraph of the place, background and light and what changes, with times.\n\
         Beats:\n0.00-<time> s: what changes\n(one short line per stretch, in order, the last one ending at \
         {len:.2} s: about 15 words of what changes in that stretch, not the Motion sentences again)\n\n\
         The people's movement comes from the first text, the camera, the framing and the place from the second; \
         where they disagree about the camera, follow the second. The second text's Pose says where each \
         person's head, arms, hands, legs and feet are in the first and the last frame: where the first text puts \
         a body part somewhere else at the start or the end, follow the Pose and leave out the movement that \
         would put it there. Keep every other movement, camera move and time. \
         Give times in seconds with two decimals, counted from the start of the piece. Plain text, no markdown, \
         nothing before the first line of the form.",
        where_line(name, shots, piece),
        body.trim(),
        camera.trim()
    );
    vec![ChatMessage::new(Role::System, MERGE_SYSTEM_PROMPT), ChatMessage::new(Role::User, text)]
}

fn time_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(\d+\.\d+)(?:(\s*(?:-|–|—|to|and)\s*)(\d+\.\d+))?(\s*(?:seconds|second|secs|sec|s)\b)")
            .expect("valid regex")
    })
}

/// `text` with every time (a decimal number of seconds: `1.20 s`, `0.30-0.60 s`, `0.30 to 0.60
/// s`) moved by `offset` seconds, two decimals.
pub fn shift_times(text: &str, offset: f32) -> String {
    if offset.abs() < 0.005 {
        return text.to_string();
    }
    map_times(text, |v| v + offset)
}

/// `text` with every time (as [`shift_times`]) multiplied by `factor`, two decimals.
pub fn scale_times(text: &str, factor: f32) -> String {
    if (factor - 1.0).abs() < 1e-6 {
        return text.to_string();
    }
    map_times(text, |v| v * factor)
}

/// The people's answer of a clip played `slow` times slower, cleaned, its times the piece's.
pub fn body_text(answer: &str, slow: u32) -> String {
    scale_times(&motion_text::clean_answer(answer), 1.0 / slow.max(1) as f32)
}

fn map_times(text: &str, f: impl Fn(f32) -> f32) -> String {
    let shift = |t: &str| t.parse::<f32>().map_or_else(|_| t.to_string(), |v| format!("{:.2}", f(v)));
    time_re()
        .replace_all(text, |c: &regex::Captures<'_>| {
            let mut out = shift(&c[1]);
            if let (Some(sep), Some(b)) = (c.get(2), c.get(3)) {
                out.push_str(sep.as_str());
                out.push_str(&shift(b.as_str()));
            }
            out.push_str(&c[4]);
            out
        })
        .into_owned()
}

/// A merged answer as the piece's text: cleaned, its times moved to the video's.
pub fn piece_text(answer: &str, piece: &Piece) -> String {
    shift_times(&motion_text::clean_answer(answer), piece.start_s)
}

/// The request that joins a shot's pieces (in order, their times the video's) into one text.
pub fn shot_messages(name: &str, pieces: &[(&Piece, &str)]) -> Vec<ChatMessage> {
    let shot = pieces.first().map_or(0, |(p, _)| p.shot);
    let (a, b) = (pieces.first().map_or(0.0, |(p, _)| p.start_s), pieces.last().map_or(0.0, |(p, _)| p.end_s));
    let mut text = format!(
        "Video: {name}. Shot {shot} ({a:.2} to {b:.2} s) was described in {} pieces, one after the other. Here \
         they are in order:\n\n",
        pieces.len()
    );
    for (p, t) in pieces {
        text.push_str(&format!("--- Piece {} ({:.2} to {:.2} s) ---\n{}\n\n", p.index, p.start_s, p.end_s, t.trim()));
    }
    text.push_str(&format!(
        "Join them into one smooth text of the whole shot in exactly this form:\n\nLook: each person's whole \
         look, once.\nMotion: one continuous paragraph of everything that happens from {a:.2} to {b:.2} s, in \
         order with times - what each person does and what the camera does at the same moment - each movement \
         told once where the pieces meet.\nCamera: one paragraph of the camera from {a:.2} to {b:.2} s: the \
         framing at the start and at the end and every move with its times, joined into continuous moves.\n\
         Environment: one paragraph of the place, background and light and what changes, with times.\nBeats:\n\
         {a:.2}-<time> s: what the people and the camera do\n(one line per stretch, in order, from {a:.2} to \
         {b:.2} s)\n\nKeep every movement, camera move and time the pieces give. Plain text, no markdown, \
         nothing before the first line of the form."
    ));
    vec![ChatMessage::new(Role::System, motion_text::COMBINE_SYSTEM_PROMPT), ChatMessage::new(Role::User, text)]
}

/// A shot's text as a piece to combine into the whole video.
pub fn shot_piece(shot: usize, start_s: f32, end_s: f32, text: &str) -> motion_text::Piece {
    motion_text::Piece { shots: (shot, shot), start_s, end_s, text: text.to_string() }
}

/// The answers of a piece, matched to the pieces by shot and frames.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedPiece {
    pub shot: usize,
    pub first: usize,
    pub last: usize,
    /// What the people do (from the clip; its times the piece's), and how many times slower the
    /// clip played (0: before clips were slowed, normal speed).
    #[serde(default)]
    pub body: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub body_slow: u32,
    /// The camera (from the frames), and how many frames were sent.
    #[serde(default)]
    pub camera: String,
    #[serde(default)]
    pub frames_sent: usize,
    /// The merged text (times of the video) and the key of the two answers it was made from.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub from: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl SavedPiece {
    /// The key of the two answers (the merged text is out of date when it changes).
    pub fn answers_key(&self) -> String {
        motion_text::from_key(&[&self.body, &self.camera])
    }

    /// The merged text is there and made from the answers there now (or edited by hand).
    pub fn merged(&self) -> bool {
        !self.text.trim().is_empty() && (self.edited || self.from == self.answers_key())
    }

    /// What is still to do for it.
    pub fn next(&self) -> Option<Step> {
        if self.body.trim().is_empty() {
            Some(Step::Body)
        } else if self.camera.trim().is_empty() {
            Some(Step::Camera)
        } else if !self.merged() {
            Some(Step::Merge)
        } else {
            None
        }
    }
}

/// Everything written for one video, saved under its key ([`key_of`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub video: PathBuf,
    #[serde(default)]
    pub pieces: Vec<SavedPiece>,
    /// Shots joined from their pieces, and the whole video (shot 0).
    #[serde(default)]
    pub combined: Vec<SavedCombined>,
    /// Every watched shot's text with its times, as last combined or opened.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shots: Vec<SavedShot>,
    /// What the prompt changes and the prompt last written.
    #[serde(default)]
    pub prompt: crate::video_prompt::Setup,
    /// Copy motion: the shots' movements without times and the length picked.
    #[serde(default, skip_serializing_if = "is_default_copy")]
    pub copy: crate::copy_motion::CopySetup,
}

fn is_default_copy(c: &crate::copy_motion::CopySetup) -> bool {
    *c == crate::copy_motion::CopySetup::default()
}

/// A watched shot: its number (from 1, over all the video's shots), times and text (the video's
/// times).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SavedShot {
    pub shot: usize,
    pub start_s: f32,
    pub end_s: f32,
    pub text: String,
    /// What the people do, beat by beat, as the people step wrote it (the joined text shortens the
    /// beats to a few words); empty when the text was edited by hand.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub beats: String,
    /// Where each person's head, arms, hands, legs and feet are at the start and the end, as the
    /// camera step wrote it (the joined text leaves it out); empty when the text was edited.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pose: String,
    /// The camera as the camera step wrote it (the joined text adds the camera move again to every
    /// beat); empty when the text was edited.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub camera: String,
}

impl SavedShot {
    pub fn from_piece(p: &motion_text::Piece) -> Self {
        Self { shot: p.shots.0, start_s: p.start_s, end_s: p.end_s, text: p.text.clone(), ..Self::default() }
    }

    /// The shots' texts (`texts`, one per shot) with the beats, poses and camera of their pieces in
    /// `saved`.
    pub fn watched(saved: &Saved, pieces: &[Piece], texts: &[motion_text::Piece]) -> Vec<Self> {
        texts
            .iter()
            .map(|t| {
                let m = shot_motion(saved, pieces, t.shots.0);
                Self { beats: m.beats, pose: m.pose, camera: m.camera, ..Self::from_piece(t) }
            })
            .collect()
    }
}

/// A shot's movement as the people and camera steps wrote it (the video's times).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShotMotion {
    pub beats: String,
    pub pose: String,
    pub camera: String,
}

/// The beats of the people step and the poses and camera of the camera step of `shot`'s pieces,
/// in the video's times: the joined text keeps only a few words of each beat, no pose, and the
/// camera move again in every beat, and a motion reference needs every movement. Empty when a
/// piece or the joined shot was edited by hand (the edited text is used as it is).
pub fn shot_motion(saved: &Saved, pieces: &[Piece], shot: usize) -> ShotMotion {
    let of: Vec<&Piece> = pieces.iter().filter(|p| p.shot == shot).collect();
    let Some(got) = of.iter().map(|p| saved.get(p)).collect::<Option<Vec<&SavedPiece>>>() else {
        return ShotMotion::default();
    };
    let joined_edited = of.len() > 1 && saved.combined(shot).is_some_and(|c| c.edited);
    if got.is_empty() || joined_edited || got.iter().any(|s| s.edited) {
        return ShotMotion::default();
    }
    let tidy = |b: String| b.trim().trim_end_matches('.').to_string();
    let join = |name: &str, text: fn(&SavedPiece) -> &str, sep: &str| {
        of.iter()
            .zip(&got)
            .filter_map(|(p, s)| crate::video_prompt::section(text(s), name).map(|b| shift_times(&b, p.start_s)))
            .map(tidy)
            .collect::<Vec<_>>()
            .join(sep)
    };
    // The beats of every piece: a piece that told its movement as a Motion paragraph ("From 0.00
    // to 0.75 s, ...") instead of Beats lines gives those (shot 1 of a real video lost its second
    // half, the person getting up and kneeling, so).
    let beats = of
        .iter()
        .zip(&got)
        .filter_map(|(p, s)| {
            let section = |name: &str| crate::video_prompt::section(&s.body, name);
            let beats = section("beats").or_else(|| section("motion").and_then(|m| motion_beats(&m)))?;
            Some(tidy(shift_times(&beats, p.start_s)))
        })
        .collect::<Vec<_>>()
        .join("; ");
    // The camera of each piece after the first opens with its times: each one told its piece from
    // its start ("The shot starts as ... for the first second") and read as the shot's.
    let camera = of
        .iter()
        .zip(&got)
        .enumerate()
        .filter_map(|(k, (p, s))| {
            let text = tidy(shift_times(&crate::video_prompt::section(&s.camera, "camera")?, p.start_s));
            Some(match k {
                0 => text,
                _ => format!("From {:.2} to {:.2} s, {}", p.start_s, p.end_s, lower_first(&text)),
            })
        })
        .collect::<Vec<_>>()
        .join(". ");
    let end = |s: String| if s.is_empty() { s } else { format!("{s}.") };
    ShotMotion { beats, pose: end(join("pose", |s| &s.camera, ". ")), camera: end(camera) }
}

/// A Motion paragraph told in times (`From 0.00 to 0.75 s, she sits ... From 0.75 to 1.50 s,
/// ...`) as Beats lines (`0.00-0.75 s: she sits ...; 0.75-1.50 s: ...`); `None` without times.
fn motion_beats(motion: &str) -> Option<String> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(r"(?i)\bfrom\s+(\d+\.\d+)\s*(?:s\s+)?(?:to|-|–)\s*(\d+\.\d+)\s*s\b,?\s*").expect("motion times")
    });
    let found: Vec<regex::Captures<'_>> = re.captures_iter(motion).collect();
    let beats: Vec<String> = found
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let from = c.get(0).map_or(0, |m| m.end());
            let to = found.get(k + 1).and_then(|n| n.get(0)).map_or(motion.len(), |m| m.start());
            let text = motion[from..to].trim().trim_end_matches(['.', ';', ' ']);
            format!("{}-{} s: {}", &c[1], &c[2], lower_first(text))
        })
        .collect();
    (!beats.is_empty()).then(|| beats.join("; "))
}

/// `text` with its first letter small (`The camera ...` -> `the camera ...`), but a name or a
/// label (`<Subject 1>`, `Subject 1`) as it is.
pub(crate) fn lower_first(text: &str) -> String {
    let first = text.split_whitespace().next().unwrap_or("");
    let small = ["The", "She", "He", "They", "Her", "His", "Their", "It", "Its", "A", "An", "Both", "Then", "This"];
    if small.contains(&first) {
        let mut c = text.chars();
        c.next().map_or_else(String::new, |f| f.to_lowercase().chain(c).collect())
    } else {
        text.to_string()
    }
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

    /// What is still to do for `piece`.
    pub fn next_of(&self, piece: &Piece) -> Option<Step> {
        self.get(piece).map_or(Some(Step::Body), SavedPiece::next)
    }

    /// The merged text of `piece`, when it is up to date.
    pub fn text_of(&self, piece: &Piece) -> Option<&str> {
        self.get(piece).filter(|s| s.merged()).map(|s| s.text.as_str())
    }

    /// The combined text of `shot` (0: the whole video), whatever it was made from.
    pub fn combined(&self, shot: usize) -> Option<&SavedCombined> {
        self.combined.iter().find(|c| c.shot == shot)
    }

    pub fn put_combined(&mut self, shot: usize, from: String, text: String, edited: bool) {
        self.combined.retain(|c| c.shot != shot);
        self.combined.push(SavedCombined { shot, from, text, edited });
    }
}

/// The first piece with something to do, and the step.
pub fn next_step(saved: &Saved, pieces: &[Piece]) -> Option<(usize, Step)> {
    pieces.iter().enumerate().find_map(|(k, p)| saved.next_of(p).map(|s| (k, s)))
}

/// The text of a shot: its only piece's, or its pieces joined (`None` while one is missing or the
/// join is not up to date), with the key of its pieces' texts.
pub fn shot_text<'a>(saved: &'a Saved, pieces: &[Piece], shot: usize) -> Option<(&'a str, String)> {
    let of_shot: Vec<&Piece> = pieces.iter().filter(|p| p.shot == shot).collect();
    let texts: Vec<&str> = of_shot.iter().map(|p| saved.text_of(p)).collect::<Option<_>>()?;
    let from = motion_text::from_key(&texts);
    match texts.len() {
        1 => Some((texts[0], from)),
        _ => saved.combined(shot).filter(|c| c.edited || c.from == from).map(|c| (c.text.as_str(), from)),
    }
}

/// The video's key: its frame folder's name (its path, size and time).
pub fn key_of(video: &Path) -> String {
    crate::video::frames_dir(video).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

pub fn saved_path(key: &str) -> PathBuf {
    crate::config::config_dir().join(SAVED_DIR).join(format!("{key}.json"))
}

/// A file name for the text: `<video stem> - watch.txt`.
pub fn default_name(video: &Path) -> String {
    let stem = video.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    format!("{stem} - watch.txt")
}

/// The pieces' texts as one text: a heading per shot with its times, a cut line between shots.
pub fn assemble(name: &str, saved: &Saved, pieces: &[Piece]) -> String {
    let mut out = format!("{name}: the video in motion, watched by the model\n");
    let mut last_shot = None;
    for p in pieces {
        if last_shot != Some(p.shot) {
            if last_shot.is_some() {
                out.push_str("\n--- cut ---\n");
            }
            let (a, b) = pieces
                .iter()
                .filter(|q| q.shot == p.shot)
                .fold((f32::MAX, 0.0f32), |(a, b), q| (a.min(q.start_s), b.max(q.end_s)));
            out.push_str(&format!("\nShot {} ({a:.2} - {b:.2} s)\n", p.shot));
            last_shot = Some(p.shot);
        }
        if p.of > 1 {
            out.push_str(&format!("\n(piece {} of {}, {:.2} - {:.2} s)\n", p.index, p.of, p.start_s, p.end_s));
        }
        match saved.text_of(p) {
            Some(t) => out.push_str(&format!("{}\n", t.trim())),
            None => out.push_str(&format!("(not written yet: {:.2} - {:.2} s)\n", p.start_s, p.end_s)),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img() -> ImageAttachment {
        ImageAttachment { path: None, mime: "image/jpeg".into(), base64: "AAAA".into(), caption: None }
    }

    #[test]
    fn shots_split_into_pieces_of_about_the_length() {
        // 30 fps: shot 1 = 48 frames (1.6 s), shot 2 = 200 frames (6.67 s), shot 3 left out.
        let shots = [(0, 47), (48, 247), (248, 299)];
        let p = pieces(&shots, |first| first != 248, 30.0, 3.0);
        assert_eq!(p.len(), 4);
        assert_eq!((p[0].shot, p[0].of, p[0].first, p[0].last), (1, 1, 0, 47));
        assert!((p[0].end_s - 1.6).abs() < 1e-4);
        let shot2: Vec<(usize, usize, usize)> = p[1..].iter().map(|q| (q.index, q.first, q.last)).collect();
        assert_eq!(shot2, vec![(1, 48, 113), (2, 114, 180), (3, 181, 247)]);
        assert!(p[1..].iter().all(|q| q.shot == 2 && q.of == 3));
        assert!((p[3].end_s - 248.0 / 30.0).abs() < 1e-4);
        assert_eq!(p[2].label(), "Shot 2, piece 2 of 3 (3.80 - 6.03 s)");
        // A 3-frame shot stays one piece.
        assert_eq!(pieces(&[(0, 2)], |_| true, 1.0, 2.0).len(), 1);
    }

    #[test]
    fn frames_are_spread_with_the_first_and_last() {
        assert_eq!(pick_frames(91, 138, 16).len(), 16);
        let picked = pick_frames(91, 138, 16);
        assert_eq!((picked[0], picked[15]), (91, 138));
        assert!(picked.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(pick_frames(0, 4, 16), vec![0, 1, 2, 3, 4]);
        assert_eq!(pick_frames(10, 20, 2), vec![10, 20]);
    }

    #[test]
    fn times_move_to_the_video() {
        let text = "0.00-0.30 s: she sways.\nFrom 0.30 s to 1.00 s the camera pulls back; between 1.00 and 1.60 \
                    seconds it holds. She fills 95.5 percent. 0.5-1.0 s: x";
        let moved = shift_times(text, 3.07);
        assert_eq!(
            moved,
            "3.07-3.37 s: she sways.\nFrom 3.37 s to 4.07 s the camera pulls back; between 4.07 and 4.67 \
                    seconds it holds. She fills 95.5 percent. 3.57-4.07 s: x"
        );
        assert_eq!(shift_times(text, 0.0), text);
        let piece = Piece { shot: 2, index: 1, of: 1, first: 92, last: 139, start_s: 3.07, end_s: 4.67 };
        assert_eq!(
            piece_text("Sure!\n**Look:** a\nBeats:\n0.00-1.60 s: hold", &piece),
            "Look: a\nBeats:\n3.07-4.67 s: hold"
        );
        // A clip at half speed: its times halved back to the piece's.
        assert_eq!(
            body_text("Motion: From 0.60 to 1.20 s she steps; she holds until 3.14 seconds. 2 legs.", 2),
            "Motion: From 0.30 to 0.60 s she steps; she holds until 1.57 seconds. 2 legs."
        );
        assert_eq!(body_text("0.90-1.20 s: x", 3), "0.30-0.40 s: x");
        assert_eq!(body_text("0.90-1.20 s: x", 1), "0.90-1.20 s: x");
    }

    #[test]
    fn requests_carry_the_clip_frames_and_answers() {
        let piece = Piece { shot: 2, index: 1, of: 2, first: 91, last: 138, start_s: 3.04, end_s: 4.64 };
        let video = ImageAttachment { mime: "video/mp4".into(), ..img() };
        let body = body_messages("v.mp4", 5, &piece, video.clone(), Vec::new(), 30.0, None, 1);
        let json = body[1].to_json();
        assert_eq!(json["content"][0]["type"], "input_video");
        let ask = json["content"][1]["text"].as_str().unwrap();
        assert!(ask.starts_with("Video: v.mp4. Shot 2 of 5, 3.04 to 4.64 s of the video (piece 1 of 2 of the shot)."));
        assert!(ask.contains("This clip is that piece; its times run from 0.00 s to 1.60 s"));
        assert!(ask.contains("leg crossings") && !ask.contains("normal speed"));
        assert!(ask.contains("never make up a movement to fill the time") && !ask.contains("still frames of it"));
        let stills = pick_frames(91, 138, STILLS).into_iter().map(|f| (f, img())).collect();
        let panned = PictureMove { slide_x: 0.29, slide_y: 0.0, zoom: 1.0 };
        let slow = body_messages("v.mp4", 5, &piece, video, stills, 30.0, Some(panned), 2);
        let ask = slow[1].content.as_str();
        assert!(ask.contains(
            "piece played at half speed, so every movement can be seen; its times run from 0.00 s to 3.20 s"
        ));
        assert!(ask.contains("as it would be at normal speed") && ask.contains("never past 3.20 s"));
        // The stills after the clip, at the clip's (slowed) times; the question last.
        assert!(ask.contains("The 4 pictures after the clip are still frames of it"));
        assert!(ask.contains("is travelling - walking, crawling - and the camera is following them"));
        assert!(ask.contains("A body faces where its chest and face point"));
        assert!(ask.contains("they travel toward the picture's left - walking, crawling, shuffling"));
        assert!(!body[1].content.contains("Measured from the frames"));
        let json = slow[1].to_json();
        assert_eq!(json["content"][0]["type"], "input_video");
        assert_eq!(json["content"][1]["text"], "Still at 0.00 s:");
        assert_eq!(json["content"][3]["text"], "Still at 1.07 s:");
        assert_eq!(json["content"][7]["text"], "Still at 3.13 s:");
        assert!(json["content"][9]["text"].as_str().unwrap().starts_with("Video: v.mp4."));
        let clip = clip_path(Path::new("v.mp4"), &piece, 2);
        assert!(clip.ends_with("watch/clip-00091-00138-x2.mp4"));
        assert!(clip_path(Path::new("v.mp4"), &piece, 1).ends_with("watch/clip-00091-00138.mp4"));

        let frames = pick_frames(91, 138, 3).into_iter().map(|f| (f, img())).collect();
        let camera = camera_messages("v.mp4", 5, &piece, frames, 30.0, None);
        let json = camera[1].to_json();
        assert_eq!(json["content"][0]["text"], "Frame 1 at 0.00 s:");
        assert_eq!(json["content"][2]["text"], "Frame 2 at 0.80 s:");
        assert_eq!(json["content"][4]["text"], "Frame 3 at 1.57 s:");
        let ask = json["content"][6]["text"].as_str().unwrap();
        assert!(ask.contains("These 3 pictures") && ask.contains("Pose: for each person"));
        assert!(ask.contains("in the last frame (1.57 s)"));
        assert!(ask.contains("it is not fixed, even though they stay in place in the picture"));

        let merge = merge_messages("v.mp4", 5, &piece, "Motion: she crosses her legs", "Camera: pulls back");
        assert!(merge[1].content.contains("she crosses her legs") && merge[1].content.contains("Camera: pulls back"));
        assert!(merge[1].content.contains("follow the Pose") && merge[1].content.contains("about 15 words"));
        assert!(merge[1].content.contains("as the second text has it (the still frames are sharper"));
        assert_eq!((params(Step::Body).temperature, params(Step::Camera).temperature), (0.1, 0.3));
        assert!(merge[1].images.is_empty());
    }

    #[test]
    fn the_pictures_slide_and_zoom_are_measured_and_told() {
        // A textured picture whose content slides toward the right, a pixel per measured step.
        let (w, h) = (48usize, 72usize);
        let texture = |x: i32, y: i32| (((x * 37 + y * 11) % 23) as f32 * 9.0) + ((x / 4 + y / 5) % 2) as f32 * 60.0;
        let frame = |shift: i32| -> Vec<f32> {
            (0..h as i32).flat_map(|y| (0..w as i32).map(move |x| texture(x - shift, y))).collect()
        };
        let sliding: Vec<Vec<f32>> = (0..15).map(frame).collect();
        let m = PictureMove::measure(&sliding, w, h);
        assert!((m.slide_x - 14.0 / 48.0).abs() < 0.03 && m.slide_y.abs() < 0.03, "{m:?}");
        assert!((m.zoom - 1.0).abs() < 1e-3);
        let told = m.told().unwrap();
        assert!(told.contains("slides toward the picture's right by about 29% of its width"), "{told}");
        assert!(told.contains("the camera pans or trucks toward the picture's left, following them"));
        // A still picture measures no move and tells nothing.
        let still: Vec<Vec<f32>> = (0..10).map(|_| frame(0)).collect();
        let m = PictureMove::measure(&still, w, h);
        assert_eq!((m.slide_x, m.slide_y, m.zoom), (0.0, 0.0, 1.0));
        assert_eq!(m.told(), None);
        // From decoded frames on disk, and into the camera's request.
        let dir = std::env::temp_dir().join(format!("bh3-picture-move-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..57usize {
            let shifted = frame((i / MOVE_STEP) as i32 * 2);
            let img = image::GrayImage::from_fn(w as u32 * 4, h as u32 * 4, |x, y| {
                image::Luma([shifted[(y as usize / 4) * w + x as usize / 4] as u8])
            });
            img.save(dir.join(format!("f{:05}.jpg", i + 1))).unwrap();
        }
        let frames = crate::video::PlayFrames { dir: dir.clone(), count: 57, fps: 24.0, length_s: 57.0 / 24.0 };
        let piece = Piece { shot: 2, index: 1, of: 1, first: 0, last: 56, start_s: 0.0, end_s: 57.0 / 24.0 };
        let m = picture_move(&frames, &piece).unwrap();
        assert!(m.slide_x > 0.3, "{m:?}");
        let ask = camera_messages("v.mp4", 5, &piece, vec![(0, img())], 24.0, Some(m));
        assert!(ask[1].content.contains("Measured from the frames, lining each one up with the next: over the piece"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn saved_answers_drive_the_next_step_and_go_stale() {
        let p = pieces(&[(0, 89), (90, 119)], |_| true, 30.0, 2.0);
        assert_eq!(p.len(), 3);
        let mut saved = Saved::default();
        assert_eq!(next_step(&saved, &p), Some((0, Step::Body)));
        saved.entry(&p[0]).body = "Motion: sways".into();
        assert_eq!(next_step(&saved, &p), Some((0, Step::Camera)));
        saved.entry(&p[0]).camera = "Camera: holds".into();
        assert_eq!(next_step(&saved, &p), Some((0, Step::Merge)));
        let e = saved.entry(&p[0]);
        e.from = e.answers_key();
        e.text = "Look: a".into();
        assert_eq!(next_step(&saved, &p), Some((1, Step::Body)));
        assert_eq!(saved.pieces.len(), 1, "entry reuses the piece's answers");
        // A new camera answer makes the merged text out of date.
        saved.entry(&p[0]).camera = "Camera: pulls back".into();
        assert_eq!(saved.next_of(&p[0]), Some(Step::Merge));
        assert_eq!(saved.text_of(&p[0]), None);
        saved.entry(&p[0]).edited = true;
        assert_eq!(saved.text_of(&p[0]), Some("Look: a"));

        // Shot 1 has two pieces: its text is their join, when made from their texts now.
        for (k, piece) in p.iter().enumerate().skip(1) {
            let e = saved.entry(piece);
            e.body = "b".into();
            e.camera = "c".into();
            e.from = e.answers_key();
            e.text = format!("text {k}");
        }
        assert_eq!(shot_text(&saved, &p, 2).map(|(t, _)| t), Some("text 2"));
        let (none, from) = (shot_text(&saved, &p, 1), motion_text::from_key(&["Look: a", "text 1"]));
        assert!(none.is_none());
        saved.put_combined(1, from, "joined".into(), false);
        assert_eq!(shot_text(&saved, &p, 1).map(|(t, _)| t), Some("joined"));
        let text = assemble("v.mp4", &saved, &p);
        assert!(text.contains("Shot 1 (0.00 - 3.00 s)") && text.contains("(piece 2 of 2, 1.50 - 3.00 s)"));
        assert!(text.contains("--- cut ---") && text.contains("text 2"));
    }

    #[test]
    fn a_shot_keeps_the_people_steps_beats_and_the_poses() {
        let piece = Piece { shot: 2, index: 1, of: 1, first: 90, last: 129, start_s: 3.0, end_s: 4.67 };
        let mut saved = Saved::default();
        let entry = saved.entry(&piece);
        entry.body = "Look: a woman.\n\nMotion: She turns.\n\nBeats:\n0.00-0.50 s: she sweeps her right arm out \
                      to the side\n0.50-1.67 s: she turns to face the camera"
            .into();
        entry.camera = "Look: a woman.\nPose: At 0.00 s, her body is turned to her left. At 1.62 s, she faces \
                        the camera.\n\nCamera: The camera pans left.\n\nBeats:\n0.00-1.67 s: the camera pans left"
            .into();
        entry.text = "Beats:\n3.00-4.67 s: camera pans left as she turns".into();
        let pieces = [piece];
        let m = shot_motion(&saved, &pieces, 2);
        assert_eq!(
            m.beats,
            "3.00-3.50 s: she sweeps her right arm out to the side; 3.50-4.67 s: she turns to face the camera"
        );
        assert_eq!(m.pose, "At 3.00 s, her body is turned to her left. At 4.62 s, she faces the camera.");
        assert_eq!(m.camera, "The camera pans left.");
        // Kept apart from the Look (a Pose line no longer runs into it).
        assert_eq!(crate::video_prompt::section(&saved.pieces[0].camera, "look").as_deref(), Some("a woman."));
        // A second piece told as a Motion paragraph: its beats come from it, and its camera opens
        // with its times.
        let second = Piece { shot: 2, index: 2, of: 2, first: 130, last: 170, start_s: 4.67, end_s: 6.0 };
        let entry = saved.entry(&second);
        entry.body = "Look: a woman.\n\nMotion: From 0.00 to 0.75 s, She pushes off the ledge with both hands. From \
                      0.75 to 1.33 s, she kneels on the floor."
            .into();
        entry.camera =
            "Pose: At 1.30 s, she kneels.\n\nCamera: The shot starts steady, then the camera pushes in.".into();
        let both = [pieces[0].clone(), second];
        let m = shot_motion(&saved, &both, 2);
        assert_eq!(
            m.beats,
            "3.00-3.50 s: she sweeps her right arm out to the side; 3.50-4.67 s: she turns to face the camera; \
             4.67-5.42 s: she pushes off the ledge with both hands; 5.42-6.00 s: she kneels on the floor"
        );
        assert_eq!(
            m.camera,
            "The camera pans left. From 4.67 to 6.00 s, the shot starts steady, then the camera pushes in."
        );
        assert_eq!(motion_beats("She turns."), None);
        saved.pieces.pop();
        // Edited by hand: the edited text is used as it is.
        saved.pieces[0].edited = true;
        assert_eq!(shot_motion(&saved, &pieces, 2), ShotMotion::default());
        let shots = SavedShot::watched(&saved, &pieces, &[shot_piece(2, 3.0, 4.67, "Beats: 3.00-4.67 s: turns")]);
        assert!(shots[0].beats.is_empty() && shots[0].text.contains("turns"));
    }

    /// One piece of a real video: its clip, and with `BH3_WATCH_ASK=1` the three requests to the
    /// running Bonsai. `BH3_WATCH_VIDEO`, `BH3_WATCH_FIRST` / `BH3_WATCH_LAST` (0-based frames),
    /// `BH3_WATCH_FRAMES`, `BH3_WATCH_OUT` (the answers).
    #[test]
    #[ignore = "needs a video and ffmpeg (and Bonsai with BH3_WATCH_ASK=1)"]
    fn live_piece() {
        let env = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<usize>().ok());
        let video = PathBuf::from(std::env::var("BH3_WATCH_VIDEO").expect("BH3_WATCH_VIDEO"));
        let ffmpeg = crate::video::require_ffmpeg(crate::config::AppConfig::load().ffmpeg_path.as_deref()).unwrap();
        let (_, frames) = crate::frames::decode(&ffmpeg, &video, crate::frames::DEFAULT_SIDE).unwrap();
        let (first, last) = (env("BH3_WATCH_FIRST").unwrap_or(0), env("BH3_WATCH_LAST").unwrap_or(frames.count - 1));
        let fps = frames.fps;
        let piece = Piece {
            shot: 1,
            index: 1,
            of: 1,
            first,
            last,
            start_s: frame_time(first, fps),
            end_s: frame_time(last + 1, fps),
        };
        let slow = env("BH3_WATCH_SLOW").map_or(SLOW, |s| s as u32);
        let clip = clip_path(&video, &piece, slow);
        let t = std::time::Instant::now();
        crate::video::encode_clip(&ffmpeg, &frames, first, piece.frames(), slow, &clip).unwrap();
        let info = crate::video::probe(&ffmpeg, &clip).unwrap();
        println!(
            "{} ({} frames): {:.2} s at {} fps, {} ms",
            clip.display(),
            piece.frames(),
            info.length_s,
            info.fps,
            t.elapsed().as_millis()
        );
        assert!((info.length_s - piece.length_s() * slow as f32).abs() < 0.1, "{info:?}");
        let moved = picture_move(&frames, &piece);
        println!("picture move: {moved:?} -> {:?}", moved.and_then(|m| m.told()));
        if std::env::var("BH3_WATCH_ASK").as_deref() != Ok("1") {
            return;
        }
        let client = crate::client::BonsaiClient::new("http://127.0.0.1:8080");
        let ask = |messages: &[ChatMessage], step: Step| {
            let mut p = params(step);
            p.stream = false;
            let r = client.chat(messages, &p).unwrap();
            println!("== {} ({} ms, {:?})\n{}\n", step.label(), r.elapsed_ms, r.timings, r.content);
            r.content
        };
        let name = video.file_name().unwrap().to_string_lossy().into_owned();
        let clip = ImageAttachment::video_from_file(&clip).unwrap();
        let stills = stills(&frames, &piece).unwrap();
        let asked = body_messages(&name, 1, &piece, clip, stills, fps, moved, slow);
        let body = body_text(&ask(&asked, Step::Body), slow);
        let picked = pick_frames(first, last, env("BH3_WATCH_FRAMES").unwrap_or(FRAMES));
        let images = picked.iter().map(|&f| (f, ImageAttachment::from_file(&frames.frame(f)).unwrap())).collect();
        let asked = camera_messages(&name, 1, &piece, images, fps, moved);
        let camera = motion_text::clean_answer(&ask(&asked, Step::Camera));
        let merged = ask(&merge_messages(&name, 1, &piece, &body, &camera), Step::Merge);
        let text = piece_text(&merged, &piece);
        if let Ok(out) = std::env::var("BH3_WATCH_OUT") {
            let all = format!("== People (video)\n{body}\n\n== Camera (frames)\n{camera}\n\n== Merged\n{text}\n");
            std::fs::write(out, all).unwrap();
        }
    }
}
