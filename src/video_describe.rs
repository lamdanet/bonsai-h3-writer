//! Describe a video the way Claude watches one: as **contact sheets** of frames taken at a steady
//! rate, each frame with its time printed on it, read in order.
//!
//! - [`make_saved`]: frames every 1/[`Setup::fps`] s (from the decoded frames,
//!   [`crate::frames::decode`]) laid out [`Setup::per_sheet`] to a sheet ([`make_sheet`], [`layout`]:
//!   6 as 3x2 for a portrait video, 2x3 for a landscape one; 4 as 2x2; 9 as 3x3; the time in each
//!   frame's top-left corner).
//! - **Shots first**: the video is split at its cuts ([`find_cuts`], saved with the video like
//!   Watch's and Convert's) before the sheets are made, so every sheet shows one shot, starting
//!   with the shot's first frame; each request names its shot (and a cut just before it), and the
//!   description gets a Shots heading.
//! - **Full sheets** ([`shot_times`]): a shot gets the sheets its frames at [`Setup::fps`] need,
//!   and then as many frames, evenly spaced from its first frame to its last, as fill them; so a
//!   shot's rate is at least the chosen one, the moment before a cut is always seen and no request
//!   carries a half-empty sheet.
//! - The sheets are watched one a request, in order ([`Ask::Sheet`]), each with the notes on the
//!   sheet just before it only (a movement going on, who is who across a cut): every request stays
//!   the same size, and old notes do not pull the model into thinking in circles. A request whose
//!   thinking uses the whole limit without an answer is asked once more ([`ran_out`]).
//! - [`Ask::Summary`] turns every note into the description: Summary, Shots, Timeline, Subjects,
//!   Camera, Place.
//! - [`Saved`]: everything per video, frame rate and frames per sheet
//!   (`<config folder>\video_describe\<key>-<fps>fps.json`, `-<n>a-sheet` added when not 6), so the
//!   page and `bh3 describe-video` reopen it and go on where it stopped, and another setup never
//!   overwrites it.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use image::{Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ImageAttachment, ThinkingMode};
use crate::video::{self, PlayFrames, VideoInfo};

/// Frames a second by default, and the choices offered.
pub const FPS: f32 = 2.0;
pub const FPS_CHOICES: [f32; 8] = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0];
pub const FPS_MOST: f32 = 8.0;
/// Frames on one sheet by default, and the choices offered.
pub const PER_SHEET: usize = 6;
pub const PER_SHEET_CHOICES: [usize; 3] = [4, 6, 9];
/// The longest side of a sheet (about 1,100 image tokens).
pub const SHEET_SIDE: u32 = 1024;
pub const TEMPERATURE: f32 = 0.3;
pub const SHEET_MAX_TOKENS: u32 = 2_400;
pub const SUMMARY_MAX_TOKENS: u32 = 3_500;
pub const SAVED_DIR: &str = "video_describe";
/// The kind of saved file: 5 = sheets made shot by shot, every sheet full, to each shot's last frame (older ones are made again).
const SAVED_VERSION: u32 = 5;

pub const SYSTEM_PROMPT: &str = "You watch videos the way a careful person studies them: as sheets of frames \
taken at a steady rate, read left to right and top to bottom, each frame with its time in seconds printed in its \
top-left corner. You follow every movement from frame to frame, say only what the frames show, give times, and \
say so when you cannot tell.";

/// How a video is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// Frames a second on the sheets.
    pub fps: f32,
    /// Frames on one sheet (4, 6 or 9).
    #[serde(default = "default_per_sheet")]
    pub per_sheet: usize,
    /// How much the model thinks over each sheet's notes (the description always thinks at the
    /// app's default, xhigh). Not part of the saved file's name: changing it keeps the notes.
    #[serde(default = "default_thinking")]
    pub thinking: ThinkingMode,
}

fn default_per_sheet() -> usize {
    PER_SHEET
}

fn default_thinking() -> ThinkingMode {
    crate::gen::DEFAULT_THINKING
}

impl Default for Setup {
    fn default() -> Self {
        Self { fps: FPS, per_sheet: PER_SHEET, thinking: default_thinking() }
    }
}

impl Setup {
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

/// One contact sheet, one request: the picture, the time of each frame on it in reading order,
/// and the model's notes on it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sheet {
    pub path: PathBuf,
    pub times: Vec<f32>,
    /// The shot it shows (from 1).
    #[serde(default = "first_shot")]
    pub shot: usize,
    #[serde(default)]
    pub notes: Option<String>,
    /// The thinking its notes were written with, and how long that request took (seconds).
    #[serde(default)]
    pub thinking: Option<ThinkingMode>,
    #[serde(default)]
    pub took_s: Option<f32>,
}

fn first_shot() -> usize {
    1
}

/// Everything about one video's description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub video: PathBuf,
    pub length_s: f32,
    pub width: u32,
    pub height: u32,
    pub setup: Setup,
    pub sheets: Vec<Sheet>,
    #[serde(default)]
    pub summary: Option<String>,
    /// The cut times (each the first frame of a new shot), seconds; empty: one shot.
    #[serde(default)]
    pub cuts: Vec<f32>,
    #[serde(default)]
    pub version: u32,
}

/// The next request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Watch sheet `n` (from 0).
    Sheet(usize),
    Summary,
}

impl Ask {
    /// "Sheet 2 of 5", "Description".
    pub fn label(self, saved: &Saved) -> String {
        match self {
            Ask::Sheet(n) => format!("Sheet {} of {}", n + 1, saved.sheets.len()),
            Ask::Summary => "Description".to_string(),
        }
    }
}

/// A request ready to send: what it is for, the messages and the sampling.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub ask: Ask,
    pub messages: Vec<ChatMessage>,
    pub params: GenParams,
}

/// The setup alone of a saved file (any version).
#[derive(Deserialize)]
struct SetupOnly {
    setup: Setup,
}

impl Saved {
    /// The saved description of `video` with `setup`, or `None` (none yet, another setup, other
    /// cuts, the sheets are gone, or an older kind of file).
    pub fn load(video: &Path, setup: Setup, cuts: &[f32]) -> Option<Self> {
        let text = std::fs::read_to_string(saved_path(video, setup)).ok()?;
        let mut saved: Saved = serde_json::from_str(&text).ok()?;
        saved.setup.thinking = setup.thinking;
        let sheets_there =
            saved.version == SAVED_VERSION && !saved.sheets.is_empty() && saved.sheets.iter().all(|s| s.path.is_file());
        let same_setup = (saved.setup.fps - setup.fps).abs() < 0.01 && saved.setup.sheet_size() == setup.sheet_size();
        let same_cuts =
            saved.cuts.len() == cuts.len() && saved.cuts.iter().zip(cuts).all(|(a, b)| (a - b).abs() < 0.01);
        (same_setup && same_cuts && sheets_there).then_some(saved)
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
        serde_json::from_str::<SetupOnly>(&text).ok().map(|s| s.setup)
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = saved_path(&self.video, self.setup);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).with_context(|| format!("making {}", dir.display()))?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))
    }

    /// The next request, or `None` when the description is done.
    pub fn next(&self) -> Option<Ask> {
        match self.sheets.iter().position(|s| s.notes.is_none()) {
            Some(n) => Some(Ask::Sheet(n)),
            None => self.summary.is_none().then_some(Ask::Summary),
        }
    }

    /// Requests done and in all.
    pub fn progress(&self) -> (usize, usize) {
        let done = self.sheets.iter().filter(|s| s.notes.is_some()).count() + usize::from(self.summary.is_some());
        (done, self.sheets.len() + 1)
    }

    /// Take the answer to `ask` (a sheet's with the thinking it was asked with).
    pub fn take_answer(&mut self, ask: Ask, answer: &str) {
        let thinking = self.setup.thinking;
        match ask {
            Ask::Sheet(n) => {
                if let Some(sheet) = self.sheets.get_mut(n) {
                    sheet.notes = Some(answer.trim().to_string());
                    sheet.thinking = Some(thinking);
                }
            }
            Ask::Summary => self.summary = Some(answer.trim().to_string()),
        }
    }

    /// Take the answer to `ask` that took `took_s` seconds.
    pub fn take_answer_after(&mut self, ask: Ask, answer: &str, took_s: f32) {
        self.take_answer(ask, answer);
        if let Ask::Sheet(n) = ask {
            if let Some(sheet) = self.sheets.get_mut(n) {
                sheet.took_s = Some((took_s * 10.0).round() / 10.0);
            }
        }
    }

    /// Start the description over (the sheets stay).
    pub fn clear(&mut self) {
        for sheet in &mut self.sheets {
            sheet.notes = None;
            sheet.thinking = None;
            sheet.took_s = None;
        }
        self.summary = None;
    }

    /// The time sheet `n` covers: its first frame to the next sheet's (the video's end for the last).
    pub fn span(&self, n: usize) -> (f32, f32) {
        let start = self.sheets.get(n).and_then(|s| s.times.first().copied()).unwrap_or(0.0);
        let end = self.sheets.get(n + 1).and_then(|s| s.times.first().copied()).unwrap_or(self.length_s);
        (start, end.max(start))
    }

    /// Frames a second on the sheets of shot `shot` (from 1): its frames over its length.
    pub fn shot_rate(&self, shot: usize) -> f32 {
        let frames: usize = self.sheets.iter().filter(|s| s.shot == shot).map(|s| s.times.len()).sum();
        let (a, b) = self.shots().get(shot.max(1) - 1).copied().unwrap_or((0.0, self.length_s));
        match b - a > 0.0 {
            true => (frames as f32 / (b - a) * 10.0).round() / 10.0,
            false => self.setup.fps,
        }
    }

    /// Sheet `n`'s place in its shot: (its number in the shot from 1, the shot's sheets).
    pub fn place_in_shot(&self, n: usize) -> (usize, usize) {
        let shot = self.sheets.get(n).map_or(1, |s| s.shot);
        let before = self.sheets.iter().take(n).filter(|s| s.shot == shot).count();
        (before + 1, self.sheets.iter().filter(|s| s.shot == shot).count())
    }

    /// The shots as (start, end) seconds.
    pub fn shots(&self) -> Vec<(f32, f32)> {
        shot_spans(&self.cuts, self.length_s)
    }

    /// The shot (from 1) shown at `t`.
    pub fn shot_at(&self, t: f32) -> usize {
        shot_at(&self.cuts, t)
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

    /// The notes on the sheet before sheet `n`, under its span (and shot), or nothing.
    fn previous_notes(&self, n: usize) -> String {
        match n.checked_sub(1).and_then(|p| self.sheets.get(p).map(|s| (p, s))) {
            Some((p, sheet)) if sheet.notes.is_some() => {
                let (a, b) = self.span(p);
                let shot = match self.cuts.is_empty() {
                    true => String::new(),
                    false => format!(", shot {}", sheet.shot),
                };
                format!(
                    "Your notes on the sheet before ({} to {} s{shot}):\n{}\n\n",
                    secs(a),
                    secs(b),
                    sheet.notes.as_deref().unwrap_or_default().trim()
                )
            }
            _ => String::new(),
        }
    }

    /// Every sheet's notes, each under its span (and shot): what the description is written from.
    pub fn all_notes(&self) -> String {
        self.notes_before(self.sheets.len())
    }

    /// The notes so far, before sheet `upto`, each under its span (and its shot, with cuts).
    fn notes_before(&self, upto: usize) -> String {
        let mut out = String::new();
        for (n, sheet) in self.sheets.iter().enumerate().take(upto) {
            let Some(notes) = &sheet.notes else { continue };
            let (a, b) = self.span(n);
            let shot = match self.cuts.is_empty() {
                true => String::new(),
                false => format!("Shot {}, ", sheet.shot),
            };
            out.push_str(&format!("{shot}{} to {} s:\n{}\n\n", secs(a), secs(b), notes.trim()));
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

/// Times from `start` to before `end`, `fps` a second (the start when none fits).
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

/// The sheets of the whole video for `setup`, made from the decoded frames shot by shot: each
/// shot's frames from its first, every 1/fps s, on sheets of its own.
pub fn make_saved(
    info: &VideoInfo,
    frames: &PlayFrames,
    video: &Path,
    setup: Setup,
    cuts: &[f32],
) -> anyhow::Result<Saved> {
    let length = if frames.length_s > 0.0 { frames.length_s } else { info.length_s };
    let dir = sheets_dir(video).join(setup.tag());
    std::fs::create_dir_all(&dir).with_context(|| format!("making {}", dir.display()))?;
    let per = setup.sheet_size();
    let mut sheets = Vec::new();
    for (k, (start, end)) in shot_spans(cuts, length).into_iter().enumerate() {
        let (first, last) = (frame_index(frames, start), frames.index_at((end - 1e-3).max(start)));
        let last_t = crate::frames::frame_time(last, frames.fps);
        let mut times = shot_times(start, end, last_t, setup.fps, per, last.saturating_sub(first) + 1);
        times.dedup_by_key(|t| frame_index(frames, *t));
        for group in times.chunks(per) {
            let cells: Vec<PathBuf> = group.iter().map(|&t| frames.frame(frame_index(frames, t))).collect();
            let path = dir.join(format!("sheet_{:02}.jpg", sheets.len() + 1));
            make_sheet(&cells, group, per, &path)?;
            sheets.push(Sheet { path, times: group.to_vec(), shot: k + 1, notes: None, thinking: None, took_s: None });
        }
    }
    Ok(Saved {
        video: video.to_path_buf(),
        length_s: length,
        width: info.width,
        height: info.height,
        setup,
        sheets,
        summary: None,
        cuts: cuts.to_vec(),
        version: SAVED_VERSION,
    })
}

/// The frame times of a shot from `start` to `end` whose last frame shows at `last`: the sheets of
/// `per` its frames at `fps` need (7 frames at 6 a sheet: 2), filled with as many evenly spaced
/// frames (12) from its first frame to its last (the moment before a cut is always seen); at most
/// the shot's `available` decoded frames.
pub fn shot_times(start: f32, end: f32, last: f32, fps: f32, per: usize, available: usize) -> Vec<f32> {
    let steady = sample_times(start, end, fps).len();
    let per = per.max(1);
    let n = (steady.div_ceil(per).max(1) * per).min(available.max(1));
    let step = match n {
        1 => 0.0,
        _ => (last - start).max(0.0) / (n - 1) as f32,
    };
    (0..n).map(|i| ((start + step * i as f32) * 1000.0).round() / 1000.0).collect()
}

/// The decoded frame shown at `t` (a cut's time is its own first frame).
fn frame_index(frames: &PlayFrames, t: f32) -> usize {
    frames.index_at(t + 1e-3)
}

/// Grey between frames, and its width.
const GAP: u32 = 6;
const GAP_COLOR: Rgb<u8> = Rgb([24, 24, 24]);

/// Columns and rows for `n` frames on a sheet made for `per`: 4 as 2x2, 9 as 3x3, 6 as 3 across
/// for a portrait frame and 2 for a landscape one. A sheet with fewer frames keeps the columns (and
/// so the frame size), with fewer rows.
pub fn layout(per: usize, n: usize, width: u32, height: u32) -> (u32, u32) {
    let cols: u32 = match per {
        0..=4 => 2,
        5..=6 if height < width => 2,
        _ => 3,
    };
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

/// One sheet of `frames` (JPEG files) with `times`, the longest side [`SHEET_SIDE`], each frame's
/// time in its top-left corner, laid out for `per` frames ([`layout`]). Saved as a JPEG.
pub fn make_sheet(frames: &[PathBuf], times: &[f32], per: usize, out: &Path) -> anyhow::Result<()> {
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
        draw_label(&mut sheet, x + 4, y + 4, &format!("{}s", secs(t)), (cw / 110).clamp(2, 4));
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
        _ => return None,
    })
}

/// White `text` on a black box at `x, y`, each glyph pixel `px` pixels.
fn draw_label(img: &mut RgbImage, x: u32, y: u32, text: &str, px: u32) {
    let chars: Vec<[u8; 7]> = text.chars().filter_map(glyph).collect();
    let pad = px * 2;
    let w = chars.len() as u32 * 6 * px - px + pad * 2;
    let h = 7 * px + pad * 2;
    let (iw, ih) = img.dimensions();
    for yy in y..(y + h).min(ih) {
        for xx in x..(x + w).min(iw) {
            img.put_pixel(xx, yy, Rgb([0, 0, 0]));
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
                            img.put_pixel(px_x, px_y, Rgb([255, 255, 255]));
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

/// The headings of a description, in order.
pub const HEADINGS: [&str; 6] = ["Summary", "Shots", "Timeline", "Subjects", "Camera", "Place"];

/// A description's sections: (heading, its text), in order; text before the first heading comes
/// under an empty heading. A heading line may be `**Summary:**`, `## Summary` or `Summary: text`.
pub fn sections(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for line in text.lines() {
        let bare = line.trim().trim_start_matches('#').replace("**", "");
        let (name, rest) = bare.split_once(':').unwrap_or((bare.as_str(), ""));
        match HEADINGS.iter().find(|h| h.eq_ignore_ascii_case(name.trim())) {
            Some(heading) => {
                let first = rest.trim();
                out.push((heading.to_string(), if first.is_empty() { Vec::new() } else { vec![first.to_string()] }));
            }
            None => match out.last_mut() {
                Some((_, lines)) => lines.push(line.to_string()),
                None => out.push((String::new(), vec![line.to_string()])),
            },
        }
    }
    out.into_iter()
        .map(|(h, lines)| (h, plain(&lines.join("\n"))))
        .filter(|(h, text)| !h.is_empty() || !text.is_empty())
        .collect()
}

/// Text without markdown bold marks, trimmed: what Copy puts on the clipboard.
pub fn plain(text: &str) -> String {
    text.replace("**", "").trim().to_string()
}

/// A line's lead: its time or span (`2.57–2.71 s:`, `Shot 2, 3.04-4.61 s:`) or a short label
/// (`Camera:`), and the rest; `None` when it has none.
pub fn lead(line: &str) -> (Option<&str>, &str) {
    let Some(colon) = line.find(':') else { return (None, line) };
    let head = &line[..=colon];
    let words = head.trim_end_matches(':').trim();
    let timed = head.len() <= 34
        && words.trim_end_matches(')').ends_with('s')
        && words.chars().any(|c| c.is_ascii_digit())
        && (words.starts_with(|c: char| c.is_ascii_digit()) || words.starts_with("Shot"));
    // One word ("Camera"), or two each with a capital ("Text Overlay"): not "She smiles".
    let parts: Vec<&str> = words.split_whitespace().collect();
    let label = (1..=2).contains(&parts.len())
        && words.len() <= 24
        && parts.iter().all(|w| w.starts_with(|c: char| c.is_uppercase()))
        && words.chars().all(|c| c.is_alphabetic() || c == ' ' || c == '/');
    match timed || label {
        true => (Some(head), &line[colon + 1..]),
        false => (None, line),
    }
}

/// Whether an answer came back empty because thinking used the whole limit: worth asking once
/// more (the same request most often finishes the second time).
pub fn ran_out(content: &str, finish_reason: &str) -> bool {
    content.trim().is_empty() && finish_reason == "length"
}

/// The sampling of a request: a sheet's notes think at `notes` (with room for it unless off), the
/// description at the app's default with room for it.
pub fn params(ask: Ask, notes: ThinkingMode) -> GenParams {
    match ask {
        Ask::Summary => crate::gen::thinking_step(GenParams {
            temperature: TEMPERATURE,
            max_tokens: SUMMARY_MAX_TOKENS,
            ..GenParams::default()
        }),
        Ask::Sheet(_) => {
            let room = if notes == ThinkingMode::Off { 0 } else { crate::gen::STEP_THINKING_ROOM };
            GenParams {
                thinking: notes,
                temperature: TEMPERATURE,
                max_tokens: SHEET_MAX_TOKENS + room,
                ..GenParams::default()
            }
        }
    }
}

/// What the first sheet after a cut says.
const AFTER_CUT: &str = "A cut comes right before this sheet: the camera jumps to another position or place. That \
jump from your notes is no movement; say what the new shot shows and how it is framed.";

const WHAT_TO_WRITE: &str = "Write lines in time order, each starting with a time or a span (\"3.5 s:\" or \
\"3.5-5 s:\"), about:
- every subject there (a person, an animal or a thing): what it is and how it looks the first time it shows, then \
everything it does - which body parts move, which way, how far and how fast - and where it goes in the picture;
- the camera: the framing (how much of the subject shows, from which side and height) and every move (pan, tilt, \
push in, pull back, following, shaking), and every cut to another shot;
- the place, the light and any text on the screen, when they first show or change.
Follow each movement across the frames instead of describing the frames one by one; a movement between two frames \
happened between their times.";

/// The request for `ask`.
pub fn prepare(saved: &Saved, ask: Ask) -> anyhow::Result<Prepared> {
    let facts = saved.facts();
    let user = match ask {
        Ask::Sheet(n) => {
            let sheet = saved.sheets.get(n).context("no such sheet")?;
            let (start, end) = saved.span(n);
            let last = *sheet.times.last().unwrap_or(&start);
            let before = saved.previous_notes(n);
            // What comes after the last frame is the next sheet's: not a gap to report.
            let next = match saved.sheets.get(n + 1) {
                Some(next) if next.shot == sheet.shot => format!("; the next sheet goes on from {} s", secs(end)),
                _ => String::new(),
            };
            let shots = match saved.cuts.is_empty() {
                true => String::new(),
                false => {
                    let (s, e) = saved.shots().get(sheet.shot - 1).copied().unwrap_or((start, end));
                    let (k, of) = saved.place_in_shot(n);
                    let cut = match (k, sheet.shot) {
                        (1, 2..) => format!("\n{AFTER_CUT}"),
                        _ => String::new(),
                    };
                    format!(
                        "\nAll its frames are from shot {} of {} ({} to {} s; sheet {k} of {of} of this shot).{cut}",
                        sheet.shot,
                        saved.shots().len(),
                        secs(s),
                        secs(e)
                    )
                }
            };
            let text = format!(
                "{facts}\nYou see it as frames taken about {} times a second here, {} to a sheet, one sheet at a time, read left \
                 to right and top to bottom; each frame shows its time in its top-left corner.\nThis is sheet {} of \
                 {}: {} frames from {} to {} s.{shots}\n\n{before}{WHAT_TO_WRITE}\nWrite about {} to {} s only (the \
                 frames on this sheet){next}, going on from your notes. When something changes too fast between two \
                 frames to follow, or you cannot tell what happens, say so.",
                secs(saved.shot_rate(sheet.shot)),
                saved.setup.sheet_size(),
                n + 1,
                saved.sheets.len(),
                sheet.times.len(),
                secs(start),
                secs(last),
                secs(start),
                secs(last),
            );
            let mut image = ImageAttachment::from_file(&sheet.path)?;
            let shot = match saved.cuts.is_empty() {
                true => String::new(),
                false => format!(" (shot {})", sheet.shot),
            };
            image.caption =
                Some(format!("Sheet {} of {}: {} to {} s{shot}.", n + 1, saved.sheets.len(), secs(start), secs(last)));
            ChatMessage::user(text).with_images(vec![image]).images_first()
        }
        Ask::Summary => {
            let notes = saved.notes_before(saved.sheets.len());
            let shots = match saved.cuts.is_empty() {
                true => String::new(),
                false => format!(
                    "Shots: one line per shot, all {} of them (\"Shot 2, 3.04-4.61 s: ...\"): its framing and what \
                     happens in it.\n",
                    saved.shots().len()
                ),
            };
            let text = format!(
                "{facts}\nYour notes on the whole video, sheet by sheet:\n\n{notes}\n\nWrite the description of the \
                 video from these notes only, with these headings:\nSummary: what the video shows, in 2 to 4 \
                 sentences.\n{shots}Timeline: one line per moment or span in time order (\"0-2.5 s: ...\"), every \
                 action and camera move.\nSubjects: each subject and how it looks.\nCamera: the framing, every move \
                 and every cut.\nPlace: where it is, the light and any text on the screen.\nSay nothing the notes do \
                 not say."
            );
            ChatMessage::user(text)
        }
    };
    Ok(Prepared {
        ask,
        messages: vec![ChatMessage::system(SYSTEM_PROMPT), user],
        params: params(ask, saved.setup.thinking),
    })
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

    /// `n` sheets of 6 frames at 2 a second (3 s each), files that do not exist.
    fn saved_with(n: usize) -> Saved {
        let sheet = |k: usize| Sheet {
            path: PathBuf::from(format!("sheet_{k}.jpg")),
            times: (0..6).map(|i| k as f32 * 3.0 + i as f32 * 0.5).collect(),
            shot: 1,
            notes: None,
            thinking: None,
            took_s: None,
        };
        Saved {
            video: PathBuf::from("v.mp4"),
            length_s: n as f32 * 3.0,
            width: 512,
            height: 768,
            setup: Setup::default(),
            sheets: (0..n).map(sheet).collect(),
            summary: None,
            cuts: Vec::new(),
            version: SAVED_VERSION,
        }
    }

    #[test]
    fn sheets_in_order_then_the_summary() {
        let mut s = saved_with(2);
        assert_eq!((s.span(0), s.span(1)), ((0.0, 3.0), (3.0, 6.0)));
        assert_eq!(s.next(), Some(Ask::Sheet(0)));
        assert_eq!(Ask::Sheet(0).label(&s), "Sheet 1 of 2");
        s.take_answer(Ask::Sheet(0), " 1 s: waves. ");
        assert_eq!(s.next(), Some(Ask::Sheet(1)));
        s.take_answer(Ask::Sheet(1), "4 s: sits.");
        assert_eq!(s.next(), Some(Ask::Summary));
        assert_eq!(s.progress(), (2, 3));
        assert_eq!(s.notes_before(2), "0 to 3 s:\n1 s: waves.\n\n3 to 6 s:\n4 s: sits.");
        let Prepared { messages, .. } = prepare(&s, Ask::Summary).expect("summary");
        assert!(messages[1].content.contains("sheet by sheet:\n\n0 to 3 s:\n1 s: waves."));
        s.take_answer(Ask::Summary, "Summary: a wave.");
        assert_eq!(s.next(), None);
        s.clear();
        assert_eq!((s.next(), s.summary.is_none()), (Some(Ask::Sheet(0)), true));
    }

    #[test]
    fn a_sheet_gets_only_the_notes_before_it() {
        let dir = std::env::temp_dir().join(format!("bh3-prev-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut s = saved_with(3);
        for (k, sheet) in s.sheets.iter_mut().enumerate() {
            sheet.path = dir.join(format!("s{k}.jpg"));
            RgbImage::from_pixel(8, 8, Rgb([9, 9, 9])).save(&sheet.path).expect("sheet");
        }
        let text = |s: &Saved, n| prepare(s, Ask::Sheet(n)).expect("prepare").messages[1].content.clone();
        assert!(!text(&s, 0).contains("Your notes"));
        s.take_answer(Ask::Sheet(0), "1 s: waves.");
        s.take_answer(Ask::Sheet(1), "4 s: sits.");
        let third = text(&s, 2);
        assert!(third.contains("Your notes on the sheet before (3 to 6 s):\n4 s: sits."), "{third}");
        assert!(!third.contains("waves"), "{third}");
        assert!(ran_out("  ", "length") && !ran_out("a", "length") && !ran_out("", "stop"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn descriptions_split_into_sections_and_lines_into_leads() {
        let text = "**Summary:**\nA dog runs.\n\n**Shots:**\n- Shot 1, 0-2 s: wide.\n## Timeline\n- 0-1 s: **runs**.\nCamera: fixed.";
        let parts = sections(text);
        let names: Vec<&str> = parts.iter().map(|(h, _)| h.as_str()).collect();
        assert_eq!(names, ["Summary", "Shots", "Timeline", "Camera"]);
        assert_eq!(parts[0].1, "A dog runs.");
        assert_eq!(parts[2].1, "- 0-1 s: runs.");
        assert_eq!(parts[3].1, "fixed.");
        assert_eq!(sections("Just text.")[0], (String::new(), "Just text.".to_string()));
        assert_eq!(lead("2.57\u{2013}2.71 s: She shifts."), (Some("2.57\u{2013}2.71 s:"), " She shifts."));
        assert_eq!(lead("Shot 2, 3.04-4.61 s: close."), (Some("Shot 2, 3.04-4.61 s:"), " close."));
        assert_eq!(lead("Shot 2 (from 3.04 s): close."), (Some("Shot 2 (from 3.04 s):"), " close."));
        assert_eq!(lead("Camera: fixed."), (Some("Camera:"), " fixed."));
        assert_eq!(lead("She smiles: wide."), (None, "She smiles: wide."));
        assert_eq!(lead("no colon"), (None, "no colon"));
    }

    #[test]
    fn notes_think_as_set_and_the_description_at_the_default() {
        let low = params(Ask::Sheet(0), ThinkingMode::Low);
        assert_eq!(
            (low.thinking, low.max_tokens),
            (ThinkingMode::Low, SHEET_MAX_TOKENS + crate::gen::STEP_THINKING_ROOM)
        );
        let off = params(Ask::Sheet(0), ThinkingMode::Off);
        assert_eq!((off.thinking, off.max_tokens), (ThinkingMode::Off, SHEET_MAX_TOKENS));
        assert_eq!(params(Ask::Summary, ThinkingMode::Off).thinking, crate::gen::DEFAULT_THINKING);
        // A sheet remembers the thinking it was written with and how long it took.
        let mut s = saved_with(1);
        s.setup.thinking = ThinkingMode::Low;
        s.take_answer_after(Ask::Sheet(0), "1 s: waves.", 72.34);
        assert_eq!((s.sheets[0].thinking, s.sheets[0].took_s), (Some(ThinkingMode::Low), Some(72.3)));
        s.clear();
        assert_eq!((s.sheets[0].thinking, s.sheets[0].took_s), (None, None));
        // A setup saved before thinking was a setting thinks at the default.
        let old: Setup = serde_json::from_str(r#"{"fps": 2.0, "per_sheet": 6}"#).expect("old");
        assert_eq!(old.thinking, crate::gen::DEFAULT_THINKING);
    }

    #[test]
    fn a_sheet_writes_about_its_own_frames() {
        let dir = std::env::temp_dir().join(format!("bh3-own-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut s = saved_with(2);
        for (k, sheet) in s.sheets.iter_mut().enumerate() {
            sheet.path = dir.join(format!("s{k}.jpg"));
            RgbImage::from_pixel(8, 8, Rgb([9, 9, 9])).save(&sheet.path).expect("sheet");
        }
        let first = prepare(&s, Ask::Sheet(0)).expect("prepare").messages[1].content.clone();
        assert!(
            first.contains("Write about 0 to 2.5 s only (the frames on this sheet); the next sheet goes on from 3 s"),
            "{first}"
        );
        let last = prepare(&s, Ask::Sheet(1)).expect("prepare").messages[1].content.clone();
        assert!(last.contains("Write about 3 to 5.5 s only (the frames on this sheet), going on"), "{last}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shots_are_split_before_the_sheets() {
        assert_eq!(shot_at(&[1.2, 3.04], 1.19), 1);
        assert_eq!(shot_at(&[1.2, 3.04], 1.2), 2);
        assert_eq!(shot_spans(&[1.2], 4.0), vec![(0.0, 1.2), (1.2, 4.0)]);
        // Each shot is sampled from its own first frame; a shot shorter than the frame gap keeps it.
        assert_eq!(sample_times(1.2, 1.5, 2.0), vec![1.2]);
        assert_eq!(sample_times(3.04, 4.62, 2.0), vec![3.04, 3.54, 4.04, 4.54]);
        // Every sheet full: 7 frames at 2 a second need 2 sheets of 6, so the shot gets 12.
        // From the shot's first frame to its last (3 s at 24 a second, right before the cut).
        let first = shot_times(0.0, 3.04, 3.0, 2.0, 6, 73);
        assert_eq!((first.len(), first[0], first[1], first[11]), (12, 0.0, 0.273, 3.0));
        // 0-2.42 s at 4 a second: 10 frames, 2 sheets of 6 ending on the last frame, 2.375 s.
        let quick = shot_times(0.0, 2.42, 2.375, 4.0, 6, 58);
        assert_eq!((quick.len(), quick[11]), (12, 2.375));
        // 4 frames need 1 sheet: 6; with 4 a sheet, exactly 1 sheet of 4.
        assert_eq!(shot_times(3.04, 4.62, 4.583, 2.0, 6, 38).len(), 6);
        assert_eq!(shot_times(3.04, 4.62, 4.58, 2.0, 4, 38), vec![3.04, 3.553, 4.067, 4.58]);
        // A very short shot keeps the distinct frames it has; one frame is its first.
        assert_eq!(shot_times(1.2, 1.4, 1.375, 2.0, 6, 5).len(), 5);
        assert_eq!(shot_times(1.2, 1.4, 1.375, 2.0, 6, 0), vec![1.2]);
    }

    #[test]
    fn shots_reach_the_requests() {
        // Shot 1: 0-3 s (sheet 1); shot 2: 3-6 s (sheets 2 and 3).
        let mut s = saved_with(3);
        s.length_s = 6.0;
        s.cuts = vec![3.0];
        s.sheets[1].times = vec![3.0, 3.5, 4.0];
        s.sheets[2].times = vec![4.5, 5.0, 5.5];
        s.sheets[1].shot = 2;
        s.sheets[2].shot = 2;
        assert!(
            s.facts().contains("It has 2 shots (cuts between them): shot 1 0 to 3 s; shot 2 3 to 6 s."),
            "{}",
            s.facts()
        );
        assert_eq!((s.place_in_shot(0), s.place_in_shot(1), s.place_in_shot(2)), ((1, 1), (1, 2), (2, 2)));
        s.take_answer(Ask::Sheet(0), "1 s: waves.");
        s.take_answer(Ask::Sheet(1), "3 s: close-up.");
        assert_eq!(s.notes_before(2), "Shot 1, 0 to 3 s:\n1 s: waves.\n\nShot 2, 3 to 4.5 s:\n3 s: close-up.");
        let Prepared { messages, .. } = prepare(&s, Ask::Summary).expect("summary");
        assert!(messages[1].content.contains("Shots: one line per shot, all 2 of them"));
    }

    #[test]
    fn layouts_follow_the_frame_shape() {
        assert_eq!(layout(6, 6, 512, 768), (3, 2));
        assert_eq!(layout(6, 6, 768, 432), (2, 3));
        assert_eq!(layout(6, 4, 512, 768), (3, 2));
        assert_eq!(layout(6, 1, 768, 432), (2, 1));
        assert_eq!(layout(6, 1, 512, 768), (3, 1));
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
    fn setups_keep_their_own_files() {
        let two = Setup::default();
        let nine = Setup { per_sheet: 9, ..two };
        assert_eq!(two.tag(), "2fps");
        assert_eq!(nine.tag(), "2fps-9a-sheet");
        assert_ne!(saved_path(Path::new("v.mp4"), two), saved_path(Path::new("v.mp4"), nine));
        assert_eq!(Setup { per_sheet: 7, ..two }.sheet_size(), PER_SHEET);
        // An older setup (with closer looks, without frames per sheet) still reads.
        let old: Setup = serde_json::from_str(r#"{"fps": 3.0, "closer": 2}"#).expect("old setup");
        assert_eq!((old.fps, old.per_sheet), (3.0, PER_SHEET));
        // An older saved file (parts of two sheets) is not taken as a description; its setup is.
        let older = r#"{"video": "v.mp4", "length_s": 6, "width": 512, "height": 768,
            "setup": {"fps": 3.0, "closer": 2}, "parts": []}"#;
        assert!(serde_json::from_str::<Saved>(older).is_err());
        assert_eq!(serde_json::from_str::<SetupOnly>(older).expect("setup").setup.fps, 3.0);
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
        make_sheet(&frames, &[0.0, 0.5, 1.0, 1.5, 2.0, 2.5], 6, &out).expect("sheet");
        let sheet = image::open(&out).expect("open").to_rgb8();
        let (w, h) = sheet.dimensions();
        assert!(w <= SHEET_SIDE && h <= SHEET_SIDE && w > 900, "{w}x{h}");
        // The middle of the fifth frame (row 2, column 2) is its colour; a label's corner is black.
        let (cw, ch) = ((w - 4 * GAP) / 3, (h - 3 * GAP) / 2);
        let px = sheet.get_pixel(GAP * 2 + cw + cw / 2, GAP * 2 + ch + ch / 2);
        assert!(px[1] > 150 && px[2] > 150 && px[0] < 80, "{px:?}");
        let label = sheet.get_pixel(GAP + 6, GAP + 6);
        assert!(label[0] < 40 && label[1] < 40, "{label:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
