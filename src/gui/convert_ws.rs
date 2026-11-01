//! Convert workspace: a ComfyUI input copy of an original video ([`bh3::video_prep`]) - 24 fps, the
//! size the H3 workflows take (512x768 by default), the whole video or one part of it (a shot
//! picked from ffmpeg's cuts, with its still), with its sound - saved into ComfyUI's input folder.
//!
//! - The video: Choose or drop; ffmpeg reads its length, size and frame rate.
//! - Part: the whole video, or a start and end; Find shots (the service's `ScanVideo`) lists the
//!   video's shots with a still each, Use sets the part to one.
//! - For ComfyUI: size (portrait, landscape or custom), how the picture fills it (crop, black
//!   bars, stretch), frame rate (24: what H3 reads), sound, quality.
//! - Save as: ComfyUI's input folder (found from its model folders; the last folder chosen is
//!   kept) and the name of the earlier copies; Convert runs ffmpeg on its own thread with a progress
//!   bar and Cancel.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use bh3::service::{Command, Event, JobId};
use bh3::video::{self, VideoInfo};
use bh3::video_prep::{self, Fit, Prep};
use eframe::egui::{self, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::theme::Palette;
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

/// The size of the copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Size {
    #[default]
    Portrait,
    Landscape,
    Custom,
}

pub struct ConvertState {
    src: Option<PathBuf>,
    info: Option<VideoInfo>,
    error: Option<String>,
    /// Only a part of the video.
    part: bool,
    start_s: f32,
    end_s: f32,
    size: Size,
    width: u32,
    height: u32,
    fit: Fit,
    fps: u32,
    audio: bool,
    crf: u32,
    /// Where the copy goes (`None`: not chosen yet - ComfyUI's input folder is looked up).
    out_dir: Option<PathBuf>,
    name: String,
    /// The name follows the settings until it is typed in.
    name_auto: bool,
    /// Find shots: the scan job and when it started.
    scan: Option<(JobId, f64)>,
    /// The video's shots: start and still.
    shots: Vec<(f32, PathBuf)>,
    job: Option<Running>,
    /// The last copy made, or why it failed.
    last: Option<Result<PathBuf, String>>,
}

impl Default for ConvertState {
    fn default() -> Self {
        Self {
            src: None,
            info: None,
            error: None,
            part: false,
            start_s: 0.0,
            end_s: 0.0,
            size: Size::Portrait,
            width: 512,
            height: 768,
            fit: Fit::Crop,
            fps: video_prep::H3_FPS,
            audio: true,
            crf: video_prep::DEFAULT_CRF,
            out_dir: None,
            name: String::new(),
            name_auto: true,
            scan: None,
            shots: Vec::new(),
            job: None,
            last: None,
        }
    }
}

/// A conversion on its own thread.
struct Running {
    cancel: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    started: f64,
    length: f32,
    dst: PathBuf,
}

#[derive(Default)]
struct Shared {
    done_s: f32,
    result: Option<Result<(), String>>,
}

impl ConvertState {
    fn length(&self) -> f32 {
        self.info.as_ref().map_or(0.0, |i| i.length_s)
    }

    /// The copy to make (needs a video and a folder).
    fn prep(&self) -> Option<Prep> {
        let src = self.src.clone()?;
        let dir = self.out_dir.clone()?;
        let (start_s, end_s) = if self.part { (self.start_s, Some(self.end_s)) } else { (0.0, None) };
        Some(Prep {
            dst: dir.join(self.name.trim()),
            src,
            start_s,
            end_s,
            width: self.width,
            height: self.height,
            fps: self.fps,
            fit: self.fit,
            audio: self.audio,
            crf: self.crf,
        })
    }

    /// Read a newly chosen video.
    fn open(&mut self, path: PathBuf, ffmpeg: Option<&Path>) {
        *self = Self {
            out_dir: self.out_dir.take(),
            size: self.size,
            width: self.width,
            height: self.height,
            fit: self.fit,
            fps: self.fps,
            audio: self.audio,
            crf: self.crf,
            ..Self::default()
        };
        let info = match ffmpeg {
            Some(ff) => video::probe(ff, &path),
            None => Err(anyhow::anyhow!(video::NO_FFMPEG)),
        };
        match info {
            Ok(info) => {
                // Portrait or landscape like the video (a custom size stays).
                if self.size != Size::Custom {
                    let portrait = info.portrait();
                    self.size = if portrait { Size::Portrait } else { Size::Landscape };
                    (self.width, self.height) = if portrait { (512, 768) } else { (768, 512) };
                }
                self.end_s = info.length_s;
                self.info = Some(info);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
        self.src = Some(path);
    }
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let ffmpeg = video::find_ffmpeg(app.config.ffmpeg_path.as_deref());
    if app.convert.out_dir.is_none() {
        let dirs = bh3::lora_scan::dirs_for(&app.config, &[]);
        app.convert.out_dir = app.config.convert_dir.clone().or_else(|| video_prep::comfy_input_dir(&dirs));
    }
    // `BH3_CONVERT_VIDEO=<file>` (screenshots): open that video once.
    if app.convert.src.is_none() && app.convert.error.is_none() {
        if let Some(path) = std::env::var_os("BH3_CONVERT_VIDEO").map(PathBuf::from) {
            app.convert.open(path, ffmpeg.as_deref());
        }
    }
    // A video dropped on the window.
    let dropped: Option<PathBuf> =
        ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| f.path.clone()).find(|p| video_panel::is_video(p)));
    if let Some(path) = dropped {
        if app.convert.job.is_none() {
            app.convert.open(path, ffmpeg.as_deref());
        }
    }
    finish_job(app);
    if app.convert.job.is_some() || app.convert.scan.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }

    let mut acts = Acts::default();
    let now = app.time;
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(14))).show(
        ctx,
        |ui| {
            ScrollArea::vertical().id_salt("convert-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let width = ui.available_width().min(820.0);
                ui.vertical_centered(|ui| {
                    ui.set_max_width(width);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        page(ui, &mut app.convert, ffmpeg.is_some(), now, &mut acts);
                    });
                });
            });
        },
    );

    if acts.choose {
        let start = app.convert.src.clone();
        if let Some(path) = video_panel_pick(start.as_deref()) {
            app.convert.open(path, ffmpeg.as_deref());
        }
    }
    if acts.choose_ffmpeg {
        let start = app.config.ffmpeg_path.clone();
        if let Some(path) = util::pick_file("Choose ffmpeg.exe", "ffmpeg", &["exe"], start.as_deref()) {
            app.config.ffmpeg_path = Some(path);
            app.save_config();
        }
    }
    if acts.find_shots {
        if let Some(src) = app.convert.src.clone() {
            let id = app.new_job_id();
            app.send(Command::ScanVideo { id, video: src, starts: None, threshold: video::DEFAULT_THRESHOLD });
            app.convert.scan = Some((id, now));
            app.convert.shots.clear();
        }
    }
    if acts.choose_dir {
        let start = app.convert.out_dir.clone();
        if let Some(dir) = util::pick_folder("Save the copy in", start.as_deref()) {
            app.config.convert_dir = Some(dir.clone());
            app.save_config();
            app.convert.out_dir = Some(dir);
        }
    }
    if acts.convert {
        start_job(app, ctx, ffmpeg.as_deref());
    }
    if acts.cancel {
        if let Some(job) = &app.convert.job {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }
    if let Some(path) = acts.reveal {
        if let Err(e) = util::reveal_in_explorer(&path) {
            app.toast(ToastKind::Error, format!("{e:#}"));
        }
    }
    if let Some(name) = acts.copy_name {
        ctx.copy_text(name);
        app.toast(ToastKind::Ok, "Copied the file name: pick it in the workflow's video loader.");
    }
}

fn video_panel_pick(start: Option<&Path>) -> Option<PathBuf> {
    util::pick_file("Choose the original video", "Videos", &video_panel::VIDEO_EXTENSIONS, start)
}

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    choose: bool,
    choose_ffmpeg: bool,
    find_shots: bool,
    choose_dir: bool,
    convert: bool,
    cancel: bool,
    reveal: Option<PathBuf>,
    copy_name: Option<String>,
}

fn page(ui: &mut Ui, st: &mut ConvertState, has_ffmpeg: bool, now: f64, acts: &mut Acts) {
    let running = st.job.is_some();
    ui.label(
        RichText::new(
            "A copy of a video for the H3 workflows in ComfyUI: 24 fps (what H3 reads), a small size, the whole video \
             or one shot, with its sound.",
        )
        .color(Palette::TEXT_DIM),
    );
    ui.add_space(8.0);
    if !has_ffmpeg {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} {}", icons::WARN, video::NO_FFMPEG)).color(Palette::WARN));
            if ui.button("Choose ffmpeg.exe...").clicked() {
                acts.choose_ffmpeg = true;
            }
        });
        ui.add_space(6.0);
    }

    // The video.
    widgets::panel(ui, "convert-video", "Original video", true, |ui| {
        ui.horizontal(|ui| {
            let choose = ui.add_enabled(!running, egui::Button::new(format!("{} Choose...", icons::FOLDER)));
            if choose.on_hover_text("Or drop a video on the window").clicked() {
                acts.choose = true;
            }
            match &st.src {
                Some(p) => {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(name).strong()).truncate())
                        .on_hover_text(p.display().to_string());
                }
                None => {
                    ui.label(RichText::new("No video yet - choose one or drop it here").color(Palette::TEXT_DIM));
                }
            }
        });
        if let Some(i) = &st.info {
            let text = format!("{:.2} s · {}x{} · {:.0} fps", i.length_s, i.width, i.height, i.fps);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
        if let Some(e) = &st.error {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
        }
    });
    let Some(length) = st.info.as_ref().map(|i| i.length_s) else { return };

    // The part.
    widgets::panel(ui, "convert-part", "Part", true, |ui| {
        ui.horizontal(|ui| {
            ui.radio_value(&mut st.part, false, "The whole video");
            ui.radio_value(&mut st.part, true, "A part");
        });
        if st.part {
            ui.horizontal(|ui| {
                ui.label("From");
                ui.add(
                    egui::DragValue::new(&mut st.start_s).range(0.0..=length).speed(0.02).max_decimals(3).suffix(" s"),
                );
                ui.label("to");
                ui.add(
                    egui::DragValue::new(&mut st.end_s).range(0.0..=length).speed(0.02).max_decimals(3).suffix(" s"),
                );
                st.end_s = st.end_s.max(st.start_s + 0.05).min(length);
                let len = (st.end_s - st.start_s).max(0.0);
                ui.label(RichText::new(format!("{len:.2} s")).color(Palette::TEXT_DIM));
            });
        }
        ui.horizontal(|ui| {
            let find = ui.add_enabled(st.scan.is_none() && !running, egui::Button::new("Find shots"));
            if find.on_hover_text("ffmpeg finds the cuts and makes a still of each shot").clicked() {
                acts.find_shots = true;
            }
            if let Some((_, since)) = st.scan {
                ui.add(egui::Spinner::new().size(13.0));
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("finding the shots... {secs}")).small().color(Palette::TEXT_DIM));
            }
        });
        let starts: Vec<f32> = st.shots.iter().map(|(s, _)| *s).collect();
        let mut pick = None;
        for (i, (start, still)) in st.shots.iter().enumerate() {
            let end = starts.get(i + 1).copied().unwrap_or(length);
            ui.horizontal(|ui| {
                if still.is_file() {
                    ui.add(egui::Image::new(util::file_uri(still)).max_height(64.0).max_width(200.0));
                }
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!("Shot {}", i + 1)).strong());
                    let text = format!("{start:.2} - {end:.2} s ({:.2} s)", end - start);
                    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                    let chosen = st.part && (st.start_s - start).abs() < 0.01 && (st.end_s - end).abs() < 0.01;
                    let label = if chosen { "In use" } else { "Use this shot" };
                    if ui.add_enabled(!chosen && !running, egui::Button::new(label).small()).clicked() {
                        pick = Some((*start, end));
                    }
                });
            });
        }
        if let Some((s, e)) = pick {
            st.part = true;
            st.start_s = s;
            st.end_s = e;
        }
    });

    // The settings.
    widgets::panel(ui, "convert-settings", "For ComfyUI", true, |ui| {
        widgets::prop_row(ui, "Size", |ui| {
            let options = [(Size::Portrait, "512x768"), (Size::Landscape, "768x512"), (Size::Custom, "Custom")];
            if widgets::enum_buttons(ui, &mut st.size, &options) {
                match st.size {
                    Size::Portrait => (st.width, st.height) = (512, 768),
                    Size::Landscape => (st.width, st.height) = (768, 512),
                    Size::Custom => {}
                }
            }
        });
        if st.size == Size::Custom {
            widgets::prop_row(ui, "Width x height", |ui| {
                ui.add(egui::DragValue::new(&mut st.width).range(64..=2048).speed(16.0));
                ui.label("x");
                ui.add(egui::DragValue::new(&mut st.height).range(64..=2048).speed(16.0));
            });
            if !st.width.is_multiple_of(16) || !st.height.is_multiple_of(16) {
                let text = "Use multiples of 16: video models take sizes in steps of 16.";
                ui.label(RichText::new(text).small().color(Palette::WARN));
            }
        }
        widgets::prop_row(ui, "Fill", |ui| {
            let options =
                [(Fit::Crop, Fit::Crop.label()), (Fit::Pad, Fit::Pad.label()), (Fit::Stretch, Fit::Stretch.label())];
            widgets::enum_buttons(ui, &mut st.fit, &options);
        });
        if let Some(i) = &st.info {
            let src = i.width as f32 / i.height.max(1) as f32;
            let dst = st.width as f32 / st.height.max(1) as f32;
            if (src - dst).abs() / dst > 0.02 {
                let text = match st.fit {
                    Fit::Crop => "The video's shape differs: its edges are cut off evenly.",
                    Fit::Pad => "The video's shape differs: black bars fill the rest.",
                    Fit::Stretch => "The video's shape differs: it is squeezed - the person looks wider or thinner.",
                };
                let color = if st.fit == Fit::Stretch { Palette::WARN } else { Palette::TEXT_DIM };
                ui.label(RichText::new(text).small().color(color));
            }
        }
        widgets::prop_row(ui, "Frame rate", |ui| {
            ui.add(egui::DragValue::new(&mut st.fps).range(8..=60).suffix(" fps"));
            if st.fps != video_prep::H3_FPS && ui.small_button("24").on_hover_text("H3 reads video at 24 fps").clicked()
            {
                st.fps = video_prep::H3_FPS;
            }
        });
        ui.checkbox(&mut st.audio, "Keep the sound");
        widgets::prop_row(ui, "Quality", |ui| {
            ui.add(egui::Slider::new(&mut st.crf, 10..=28).text("CRF"))
                .on_hover_text("Lower is better and bigger; 14 (default) is near lossless");
        });
    });

    // Save as.
    let auto = st.prep().map(|p| video_prep::default_name(&p, length));
    if st.name_auto || st.name.trim().is_empty() {
        if let Some(name) = &auto {
            st.name.clone_from(name);
            st.name_auto = true;
        }
    }
    widgets::panel(ui, "convert-save", "Save as", true, |ui| {
        ui.horizontal(|ui| {
            if ui.add_enabled(!running, egui::Button::new(format!("{} Folder...", icons::FOLDER))).clicked() {
                acts.choose_dir = true;
            }
            match &st.out_dir {
                Some(d) => {
                    let text = d.display().to_string();
                    ui.add(egui::Label::new(RichText::new(text).small()).truncate());
                }
                None => {
                    ui.label(RichText::new("No folder: choose ComfyUI's input folder").small().color(Palette::WARN));
                }
            }
        });
        ui.horizontal(|ui| {
            let resp = ui.add(TextEdit::singleline(&mut st.name).desired_width(ui.available_width() - 70.0));
            if resp.changed() {
                st.name_auto = false;
            }
            if !st.name_auto && ui.small_button("Auto").on_hover_text("The name from the settings").clicked() {
                st.name_auto = true;
            }
        });
        if let Some(p) = st.prep() {
            if p.dst.is_file() {
                ui.label(
                    RichText::new("A file with this name is there: Convert replaces it.").small().color(Palette::WARN),
                );
            }
        }
    });

    ui.add_space(8.0);
    match &st.job {
        Some(job) => {
            let done = job.shared.lock().map(|s| s.done_s).unwrap_or(0.0);
            let fraction = if job.length > 0.0 { (done / job.length).clamp(0.0, 1.0) } else { 0.0 };
            let secs = widgets::fmt_secs((now - job.started).max(0.0) as u64);
            ui.add(egui::ProgressBar::new(fraction).text(format!("Converting... {:.0} % · {secs}", fraction * 100.0)));
            if ui.button("Cancel").clicked() {
                acts.cancel = true;
            }
        }
        None => {
            let ready = has_ffmpeg && st.prep().is_some() && !st.name.trim().is_empty();
            let resp = ui
                .allocate_ui(egui::vec2(220.0, 36.0), |ui| {
                    widgets::primary_button(ui, &format!("{} Convert", icons::PLAY), ready)
                })
                .inner
                .on_disabled_hover_text("Choose a video and a folder (and ffmpeg)");
            if resp.clicked() {
                acts.convert = true;
            }
        }
    }
    match &st.last {
        Some(Ok(path)) => {
            ui.add_space(4.0);
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.label(RichText::new(format!("{} Saved {name}", icons::CHECK)).color(Palette::OK));
            ui.horizontal(|ui| {
                if ui.small_button("Show in folder").clicked() {
                    acts.reveal = Some(path.clone());
                }
                if ui.small_button("Copy the name").clicked() {
                    acts.copy_name = Some(name.clone());
                }
            });
        }
        Some(Err(e)) => {
            ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
        }
        None => {}
    }
}

/// Start ffmpeg on its own thread.
fn start_job(app: &mut AppState, ctx: &egui::Context, ffmpeg: Option<&Path>) {
    let st = &mut app.convert;
    let (Some(ffmpeg), Some(prep)) = (ffmpeg.map(Path::to_path_buf), st.prep()) else { return };
    if st.job.is_some() {
        return;
    }
    let length = prep.length(st.length());
    let cancel = Arc::new(AtomicBool::new(false));
    let shared = Arc::new(Mutex::new(Shared::default()));
    let (c, s, repaint) = (cancel.clone(), shared.clone(), ctx.clone());
    let dst = prep.dst.clone();
    let work = move || {
        let result = video_prep::run(&ffmpeg, &prep, &c, |done| {
            if let Ok(mut g) = s.lock() {
                g.done_s = done;
            }
            repaint.request_repaint();
        });
        if let Ok(mut g) = s.lock() {
            g.result = Some(result.map_err(|e| format!("{e:#}")));
        }
        repaint.request_repaint();
    };
    match std::thread::Builder::new().name("bh3-convert".into()).spawn(work) {
        Ok(_) => {
            st.last = None;
            st.job = Some(Running { cancel, shared, started: app.time, length, dst });
        }
        Err(e) => st.last = Some(Err(format!("Could not start the conversion: {e}"))),
    }
}

/// Take the finished conversion's result.
fn finish_job(app: &mut AppState) {
    let Some(job) = &app.convert.job else { return };
    let result = job.shared.lock().ok().and_then(|mut g| g.result.take());
    let Some(result) = result else { return };
    let dst = job.dst.clone();
    app.convert.job = None;
    match result {
        Ok(()) => {
            let name = dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            app.toast(ToastKind::Ok, format!("Saved {name}"));
            app.convert.last = Some(Ok(dst));
        }
        Err(e) if e == "cancelled" => app.convert.last = None,
        Err(e) => app.convert.last = Some(Err(e)),
    }
}

/// The shots of Find shots.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let Some((job, _)) = app.convert.scan else { return };
    match ev {
        Event::VideoScanned { id, scan } if *id == job => {
            app.convert.scan = None;
            app.convert.shots = scan.starts.iter().copied().zip(scan.strips.iter().cloned()).collect();
        }
        Event::VideoScanFailed { id, error } if *id == job => {
            app.convert.scan = None;
            app.convert.error = Some(error.clone());
        }
        _ => {}
    }
}
