//! The Motion transfer page: Watch's video, shots and watching, a character (and place) from
//! pictures, and the prompt WITH the reference video (`<Video 1>`) - plus Convert's job done for
//! it: the ticked shots are made into the ComfyUI input video ([`bh3::video_prep`]: that part of
//! the video, 24 fps, 512x768 or 768x512 by the video's shape, cropped to fill, with its sound) in
//! ComfyUI's input folder, and the Prompt tab plays the ticked part beside the prompt.
//!
//! - Left, after Watch's steps 1-3: **④ Character** (Watch's Change), **⑤ For your picture** (What
//!   Bonsai saw written again for the picture's character and place) and **⑥ Prompt and input
//!   video** (Make the prompt writes what is missing for the picture first, then the prompt with
//!   the video, and converts the ticked part at the same time; Make the input video again).
//! - Middle, the Prompt tab: what ComfyUI gets (duration, pictures, the input video and its
//!   progress), a player looping the ticked part, and the prompt ([`super::prompt::tab`]).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bh3::video_prep::{self, Fit, Prep};
use bh3::video_prompt::{self, PlaceFrom};
use eframe::egui::{self, CornerRadius, Margin, RichText, Ui};

use super::{prompt, Slot, Tab, WatchState};
use crate::gui::app::{AppState, ToastKind};
use crate::gui::theme::Palette;
use crate::gui::widgets::{self, icons};

/// A conversion on its way.
struct Converting {
    dst: PathBuf,
    result: Slot<Result<PathBuf, String>>,
    /// Seconds of the part done so far.
    done: Arc<Mutex<f32>>,
    cancel: Arc<AtomicBool>,
    length: f32,
    since: f64,
}

/// What runs for the input video (not saved: a made file is found by its name).
#[derive(Default)]
pub(super) struct TransferJobs {
    converting: Option<Converting>,
    error: Option<String>,
    /// The video's size (width, height), read once per video.
    size: Option<(PathBuf, u32, u32)>,
    /// ComfyUI's input folder, looked up once.
    pub(super) dir: Option<Option<PathBuf>>,
    /// Do not make the input video (the box "Make the input video" unticked; ticked by default).
    skip: bool,
}

impl TransferJobs {
    pub(super) fn busy(&self) -> bool {
        self.converting.is_some()
    }
}

/// What the Motion transfer parts ask the page to do.
#[derive(Default)]
pub(super) struct TransferActs {
    write: bool,
    convert: bool,
    cancel: bool,
    /// Stop writing (the shots for the picture, then the prompt).
    stop: bool,
    copy: Option<String>,
    /// Play the ticked part (or stop it).
    pub(super) play: Option<(usize, usize)>,
}

/// The ticked part: its first and last frame and its times in the video.
fn part(st: &WatchState) -> Option<(usize, usize, f32, f32)> {
    let (first, last) = (st.pieces.first()?, st.pieces.last()?);
    Some((first.first, last.last, first.start_s, last.end_s))
}

/// The video already is in ComfyUI's input folder: it is used as it is (no conversion).
fn in_input(st: &WatchState, dir: Option<&Path>) -> bool {
    match (st.src.as_deref().and_then(Path::parent), dir) {
        (Some(parent), Some(dir)) => video_prep::same_file(parent, dir),
        _ => false,
    }
}

/// The input video to make for the ticked part (`None` without a video, frames or ComfyUI's input
/// folder).
fn prep(st: &WatchState, input_dir: Option<&Path>) -> Option<Prep> {
    let src = st.src.clone()?;
    let (_, _, start_s, end_s) = part(st)?;
    let portrait = st.transfer_jobs.size.as_ref().is_none_or(|(_, w, h)| h >= w);
    let (width, height) = if portrait { (512, 768) } else { (768, 512) };
    let length = st.frames.as_ref().map_or(end_s, |f| f.length_s);
    let mut p = Prep {
        src,
        dst: PathBuf::new(),
        start_s,
        end_s: (end_s < length - 0.01).then_some(end_s),
        width,
        height,
        fps: video_prep::H3_FPS,
        fit: Fit::Crop,
        audio: true,
        crf: video_prep::DEFAULT_CRF,
    };
    p.dst = match in_input(st, input_dir) {
        true => p.src.clone(),
        false => input_dir?.join(video_prep::default_name(&p, length)),
    };
    Some(p)
}

/// ComfyUI's input folder: the one Convert saves to, else the one found from the model folders.
fn input_dir(app: &AppState) -> Option<PathBuf> {
    app.config.convert_dir.clone().or_else(|| {
        let dirs = bh3::lora_scan::dirs_for(&app.config, &[]);
        video_prep::comfy_input_dir(&dirs)
    })
}

/// The made input video for the ticked part, when it is there - or the video itself, when it already
/// is that input video (a copy made before, the whole of it ticked).
fn made(st: &WatchState, dir: Option<&Path>) -> Option<PathBuf> {
    let p = prep(st, dir)?;
    if in_input(st, dir) || video_prep::same_file(&p.src, &p.dst) {
        return Some(p.src);
    }
    Some(p.dst).filter(|d| std::fs::metadata(d).is_ok_and(|m| m.len() > 0))
}

/// Step 5: Make the prompt (with the video) and the input video.
pub(super) fn make(ui: &mut Ui, st: &mut WatchState, now: f64, dir: Option<&Path>, acts: &mut TransferActs) {
    let shots = prompt::shots_of(st);
    let why = prompt::why_not(st, shots.as_deref());
    let first = st.copy_jobs.busy();
    match st.prompt_jobs.writing {
        Some((_, since)) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new(format!("Writing the prompt... {:.0} s", now - since)).color(Palette::TEXT_DIM));
                if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                    acts.stop = true;
                }
            });
        }
        None if first => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let text = "Writing the shots for your picture first (step 5)...";
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
                if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                    acts.stop = true;
                }
            });
        }
        None => {
            let label =
                if st.saved.prompt.prompt.trim().is_empty() { "Make the prompt" } else { "Make the prompt again" };
            if widgets::primary_button(ui, &format!("{} {label}", icons::WRITE), why.is_none()).clicked() {
                acts.write = true;
            }
        }
    }
    if let Some(w) = &why {
        ui.label(RichText::new(w).small().color(Palette::TEXT_DIM));
    }
    ui.add_space(4.0);
    input_status(ui, st, now, dir, acts);
}

/// The input video: converting (progress, Cancel), made (its name), or to make - or the video itself
/// when it is in ComfyUI's input folder already; a box to leave the conversion out.
fn input_status(ui: &mut Ui, st: &mut WatchState, now: f64, dir: Option<&Path>, acts: &mut TransferActs) {
    if st.src.is_some() && in_input(st, dir) {
        let name = st.src.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
        let _ = name;
        let text = format!("{} Already in ComfyUI's input folder: used as it is, nothing to convert.", icons::CHECK);
        ui.add(egui::Label::new(RichText::new(text).small().color(Palette::OK)).wrap());
        return;
    }
    if st.transfer_jobs.converting.is_none() {
        let mut make = !st.transfer_jobs.skip;
        let b = ui.checkbox(&mut make, "Make the input video for ComfyUI");
        if b.on_hover_text("Untick to leave the conversion out: Make the prompt then writes the prompt only").changed()
        {
            st.transfer_jobs.skip = !make;
        }
        if st.transfer_jobs.skip {
            return;
        }
    }
    let jobs = &st.transfer_jobs;
    if let Some(c) = &jobs.converting {
        let done = c.done.lock().map_or(0.0, |d| *d);
        let fraction = if c.length > 0.0 { (done / c.length).clamp(0.0, 1.0) } else { 0.0 };
        let secs = widgets::fmt_secs((now - c.since).max(0.0) as u64);
        ui.add(egui::ProgressBar::new(fraction).text(format!("Making the input video... {secs}")));
        if ui.button(format!("{} Cancel", icons::STOP)).clicked() {
            acts.cancel = true;
        }
        return;
    }
    let Some(p) = prep(st, dir) else {
        let text = match dir {
            None => "ComfyUI's input folder was not found: set it on the Convert page (Save as).",
            Some(_) => "Tick the shots first.",
        };
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        return;
    };
    let name = p.dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match made(st, dir) {
        Some(_) => {
            ui.label(RichText::new(format!("{} Input video: {name}", icons::CHECK)).small().color(Palette::OK));
            let b = ui.button(format!("{} Make the input video again", icons::RESTART));
            if b.on_hover_text("Converts the ticked part again (replaces the file)").clicked() {
                acts.convert = true;
            }
        }
        None => {
            let text = format!("The ticked part becomes {name} in ComfyUI's input folder when you make the prompt.");
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            if ui.button(format!("{} Make the input video now", icons::FILM_STRIP)).clicked() {
                acts.convert = true;
            }
        }
    }
    if let Some(e) = &jobs.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// The top of the Prompt tab: what ComfyUI gets, and the ticked part playing.
pub(super) fn tab_head(ui: &mut Ui, st: &mut WatchState, now: f64, dir: Option<&Path>, acts: &mut TransferActs) {
    let shots = prompt::shots_of(st);
    let setup = &st.saved.prompt;
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let mut parts = Vec::new();
    if let Some((_, length)) = shots.as_deref().and_then(video_prompt::span) {
        let d = video_prompt::duration(length);
        parts.push(format!("Length {} s (real {} s)", video_prompt::duration_text(d), bh3::lengths::format_real(d)));
    }
    let mut n = 1;
    if setup.swaps() || setup.place_from_picture() {
        if let Some(p) = name(setup.picture.as_deref()) {
            parts.push(format!("Picture {n}: {p}"));
            n += 1;
        }
    }
    if setup.place == PlaceFrom::OtherPicture {
        if let Some(p) = name(setup.place_picture.as_deref()) {
            parts.push(format!("Picture {n}: {p}"));
        }
    }
    let input = prep(st, dir).map(|p| p.dst);
    let input_name = name(input.as_deref()).unwrap_or_else(|| "the ticked part".into());
    // The video as it is: ComfyUI cuts the ticked part from it (its start and length).
    match (in_input(st, dir), part(st)) {
        (true, Some((_, _, a, b))) if a > 0.01 || st.frames.as_ref().is_some_and(|f| b < f.length_s - 0.05) => {
            parts.push(format!("Video 1: {input_name} (from {a:.2} s, {:.2} s long)", b - a))
        }
        _ => parts.push(format!("Video 1: {input_name}")),
    }
    egui::Frame::new()
        .fill(Palette::INPUT)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("In ComfyUI: {}", parts.join(" · "))).color(Palette::TEXT_DIM));
            ui.horizontal(|ui| {
                if !st.saved.prompt.prompt.trim().is_empty()
                    && ui.button(format!("{} Copy the prompt", icons::COPY)).clicked()
                {
                    acts.copy = Some(st.saved.prompt.prompt.clone());
                }
                if made(st, dir).is_some() && ui.button(format!("{} Copy the video's name", icons::COPY)).clicked() {
                    acts.copy = Some(input_name.clone());
                }
            });
            input_status(ui, st, now, dir, acts);
        });
    ui.add_space(6.0);
    // The ticked part, playing (click to play or stop).
    if let (Some(f), Some((first, last, a, b))) = (st.frames.clone(), part(st)) {
        ui.horizontal_top(|ui| {
            if super::player(ui, &f, (first, last), st.play, now, egui::vec2(240.0, 360.0), &mut st.shown) {
                acts.play = Some((first, last));
            }
            ui.vertical(|ui| {
                ui.label(RichText::new("The motion (the ticked part)").strong());
                let text = format!(
                    "{a:.2} - {b:.2} s of the video, {:.2} s. Click it to play or stop. This is what the input video holds.",
                    b - a
                );
                ui.add(egui::Label::new(RichText::new(text).small().color(Palette::TEXT_DIM)).wrap());
            });
        });
        ui.add_space(6.0);
    }
}

/// Do what the Motion transfer parts asked.
pub(super) fn apply(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, acts: TransferActs) {
    if acts.stop {
        super::copy::stop_all(app);
        prompt::stop_writing(app);
    }
    if acts.cancel {
        if let Some(c) = &app.watch.transfer_jobs.converting {
            c.cancel.store(true, Ordering::Relaxed);
        }
    }
    if acts.write {
        // With the video, always: this page's prompt is for the motion transfer workflow.
        app.watch.saved.prompt.with_video = true;
        app.watch.dirty_since = Some(app.time);
        // Each shot written for the picture first (what is missing), then the prompt from it.
        super::copy::write_for_transfer(app);
        start(app, ctx, ffmpeg, false);
    }
    if acts.convert {
        start(app, ctx, ffmpeg, true);
    }
    if let Some(text) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, "Copied");
    }
}

/// Convert the ticked part on its own thread (`again`: even when the file is there).
fn start(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>, again: bool) {
    let dir = dir(app);
    let st = &mut app.watch;
    if st.transfer_jobs.converting.is_some() {
        return;
    }
    let Some(ffmpeg) = ffmpeg.map(Path::to_path_buf) else {
        st.transfer_jobs.error = Some(bh3::video::NO_FFMPEG.to_string());
        return;
    };
    // The video's shape picks portrait or landscape.
    if let Some(src) = st.src.clone() {
        if st.transfer_jobs.size.as_ref().is_none_or(|(p, _, _)| *p != src) {
            if let Ok(info) = bh3::video::probe(&ffmpeg, &src) {
                st.transfer_jobs.size = Some((src, info.width, info.height));
            }
        }
    }
    let Some(p) = prep(st, dir.as_deref()) else {
        st.transfer_jobs.error = Some("ComfyUI's input folder was not found: set it on the Convert page.".into());
        return;
    };
    // The video is in the input folder already, or already is this input video: nothing to make
    // (and never write over it); the conversion unticked: Make the prompt leaves it out.
    if in_input(st, dir.as_deref())
        || (st.transfer_jobs.skip && !again)
        || video_prep::same_file(&p.src, &p.dst)
        || (!again && std::fs::metadata(&p.dst).is_ok_and(|m| m.len() > 0))
    {
        return;
    }
    let result: Slot<Result<PathBuf, String>> = Arc::new(Mutex::new(None));
    let done = Arc::new(Mutex::new(0.0f32));
    let cancel = Arc::new(AtomicBool::new(false));
    let (out, progress, stop, job, repaint) = (result.clone(), done.clone(), cancel.clone(), p.clone(), ctx.clone());
    let work = move || {
        let r = video_prep::run(&ffmpeg, &job, &stop, |secs| {
            if let Ok(mut d) = progress.lock() {
                *d = secs;
            }
            repaint.request_repaint();
        })
        .map(|()| job.dst.clone())
        .map_err(|e| format!("{e:#}"));
        if let Ok(mut g) = out.lock() {
            *g = Some(r);
        }
        repaint.request_repaint();
    };
    let length = p.end_s.unwrap_or(p.start_s) - p.start_s;
    match std::thread::Builder::new().name("bh3-transfer-convert".into()).spawn(work) {
        Ok(_) => {
            st.transfer_jobs.error = None;
            st.transfer_jobs.converting =
                Some(Converting { dst: p.dst, result, done, cancel, length: length.max(0.1), since: app.time });
        }
        Err(e) => st.transfer_jobs.error = Some(format!("Could not start ffmpeg: {e}")),
    }
}

/// A conversion that finished: its file, or why not.
pub(super) fn poll(app: &mut AppState) {
    let st = &mut app.watch;
    let Some(c) = &st.transfer_jobs.converting else { return };
    let Some(result) = c.result.lock().ok().and_then(|mut g| g.take()) else { return };
    let dst = c.dst.clone();
    st.transfer_jobs.converting = None;
    match result {
        Ok(path) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            app.toast(ToastKind::Ok, format!("Input video ready: {name}"));
        }
        Err(e) if e.to_lowercase().contains("cancel") => {
            let _ = std::fs::remove_file(&dst);
        }
        Err(e) => app.watch.transfer_jobs.error = Some(format!("The input video could not be made: {e}")),
    }
}

/// ComfyUI's input folder, looked up once.
pub(super) fn dir(app: &mut AppState) -> Option<PathBuf> {
    if app.watch.transfer_jobs.dir.is_none() {
        let d = input_dir(app);
        app.watch.transfer_jobs.dir = Some(d);
    }
    app.watch.transfer_jobs.dir.clone().flatten()
}

/// The page's tab when the prompt is there: the Prompt tab.
pub(super) fn tab_after_watching(st: &WatchState) -> Tab {
    if st.saved.prompt.prompt.trim().is_empty() {
        Tab::Text
    } else {
        Tab::Prompt
    }
}
