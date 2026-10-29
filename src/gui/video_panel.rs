//! The reference video card (`<Video 1>`, r2v): the file, what it gives ([`VideoRole`]), and its
//! shots - found by ffmpeg (the service's `ScanVideo`), described by Bonsai from one still each,
//! and editable. Write's Builder shows it; the panel only edits the video and returns
//! [`VideoEvent`]s for what needs the service.

use std::path::{Path, PathBuf};

use bh3::lengths;
use bh3::video::{self, RefVideo, VideoRole, VideoShot};
use eframe::egui::{self, CornerRadius, Margin, RichText, Stroke, TextEdit, Ui};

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
}

/// What the card shows about the work behind it.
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
    pub describing: &'a [(VideoTarget, f64)],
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

const ROLES: [(VideoRole, &str); 3] =
    [(VideoRole::Motion, "Motion"), (VideoRole::Recreate, "Same person"), (VideoRole::Camera, "Camera only")];

/// The Reference video panel; returns what needs the service.
pub fn video_panel(
    ui: &mut Ui,
    video: &mut Option<RefVideo>,
    duration_s: &mut u32,
    view: &VideoView<'_>,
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
            Some(v) => video_card(ui, v, duration_s, view, &mut events),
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
    });
}

fn video_card(ui: &mut Ui, v: &mut RefVideo, duration_s: &mut u32, view: &VideoView<'_>, events: &mut Vec<VideoEvent>) {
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
            if ui.small_button("Change...").on_hover_text("Choose another video").clicked() {
                if let Some(path) = pick_video(v.path.as_deref()) {
                    events.push(VideoEvent::Picked(path));
                }
            }
        });
    });
    let before = v.role;
    widgets::enum_buttons(ui, &mut v.role, &ROLES);
    if v.role != before {
        events.push(VideoEvent::RoleChanged(before));
    }
    ui.label(RichText::new(v.role.hint()).small().color(Palette::TEXT_DIM));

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
        if shot_row(ui, i, &mut v.shots[i], prev, next, view, events) {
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
        let tip = "Bonsai looks at each shot without text once (one still of three frames, ~10-20 s each)";
        if describe.on_hover_text(tip).clicked() {
            events.push(VideoEvent::DescribeAll);
        }
        if !view.describing.is_empty() && ui.small_button("Cancel").on_hover_text("Stop describing").clicked() {
            events.push(VideoEvent::CancelDescribes);
        }
    });
}

/// One shot: its number and start, the still, the text and its describe state. Returns true
/// when its remove button was clicked.
fn shot_row(
    ui: &mut Ui,
    i: usize,
    shot: &mut VideoShot,
    prev: Option<f32>,
    next: Option<f32>,
    view: &VideoView<'_>,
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
            if let Some(still) = view.still(shot.start_s) {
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
                    .hint_text("What the shot shows: framing, camera move, movement"),
            );
            let target = VideoTarget::Shot(start_ms(shot.start_s));
            state_row(ui, target, shot.is_auto(), shot.description.trim().is_empty(), view, events);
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
