//! What a chat message carries besides its words and pictures, like Bonsai's web UI: text files
//! (and long pastes) as chips whose text goes to Bonsai, and videos sent as one still per shot.
//!
//! - A text file is read when it is attached and its text is saved in the chat, so the chat still
//!   works when the file moves. A paste of [`PASTE_AS_FILE_CHARS`] or more becomes such a file
//!   ("Pasted text 1.txt") instead of filling the message box.
//! - A video is scanned by the service (`ScanVideo`: ffmpeg finds its shots and makes a still of
//!   each, three frames in time order); the stills are cached in `video_frames` and sent as
//!   pictures, after a line with the video's length and shot times.
//! - A ComfyUI render (a video whose metadata holds the workflow it was made with) brings its
//!   inputs along once scanned ([`add_render_inputs`]): its prompt as a text file that says what
//!   it is, the pictures it read and its motion video, found in ComfyUI's input folder. Each is
//!   its own chip, so any can be taken off before sending.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _};
use bh3::service::{Command, Event, JobId};
use bh3::video::{self, RenderInfo, VideoScan};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Id, Margin, Rect, RichText, Sense, Ui};
use serde::{Deserialize, Serialize};

use super::{fmt_int, plural, AppState, ToastKind, DANGER};
use crate::gui::theme::Palette;
use crate::gui::util;
use crate::gui::video_panel;
use crate::gui::widgets::icons;

/// A paste this long (in characters) becomes a text file chip, as in Bonsai's web UI.
pub const PASTE_AS_FILE_CHARS: usize = 2_500;
/// Largest text file that can be attached.
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
/// Most shots of a video that are sent (one picture each).
pub const MAX_VIDEO_SHOTS: usize = 12;
/// Rough tokens per character of text (Bonsai's tokenizer: about 4 characters a token).
const CHARS_PER_TOKEN: usize = 4;

/// A text file sent with a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatFile {
    pub name: String,
    pub text: String,
}

impl ChatFile {
    pub fn tokens(&self) -> u64 {
        (self.text.chars().count() / CHARS_PER_TOKEN) as u64 + 1
    }

    /// "42 lines · 1,234 words".
    pub fn size_note(&self) -> String {
        let lines = self.text.lines().count();
        let words = self.text.split_whitespace().count();
        format!("{} line{} · {} words", fmt_int(lines as u64), plural(lines), fmt_int(words as u64))
    }

    /// The file as Bonsai reads it in the message.
    pub fn block(&self) -> String {
        format!("<file name=\"{}\">\n{}\n</file>", self.name, self.text.trim_end())
    }
}

/// A video sent with a message: one still per shot.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatVideo {
    pub path: PathBuf,
    pub length_s: f32,
    /// Shot starts (the first is 0), of the shots sent.
    pub starts: Vec<f32>,
    /// One still per shot, in order (its frames side by side, or stacked for a landscape video).
    pub stills: Vec<PathBuf>,
    pub portrait: bool,
    /// Shots left out after [`MAX_VIDEO_SHOTS`].
    pub dropped: usize,
}

impl ChatVideo {
    fn from_scan(scan: VideoScan) -> Self {
        let keep = scan.strips.len().min(MAX_VIDEO_SHOTS);
        Self {
            path: scan.video,
            length_s: scan.info.length_s,
            starts: scan.starts.into_iter().take(keep).collect(),
            dropped: scan.strips.len() - keep,
            stills: scan.strips.into_iter().take(keep).collect(),
            portrait: scan.info.portrait(),
        }
    }

    pub fn name(&self) -> String {
        super::file_name(&self.path)
    }

    /// "6.0 s · 3 shots".
    pub fn size_note(&self) -> String {
        let n = self.stills.len() + self.dropped;
        format!("{:.1} s · {n} shot{}", self.length_s, plural(n))
    }

    /// The line before its stills: what the pictures are and when each shot runs.
    pub fn note(&self, first_picture: usize) -> String {
        let n = self.stills.len();
        let frames = if self.portrait { "left to right" } else { "top to bottom" };
        let mut shots = Vec::new();
        for (i, start) in self.starts.iter().enumerate() {
            let end = self.starts.get(i + 1).copied().unwrap_or(self.length_s);
            shots.push(format!("shot {} {start:.1}-{end:.1} s", i + 1));
        }
        let pictures = if n == 1 {
            format!("Picture {first_picture} is")
        } else {
            format!("Pictures {first_picture}-{} are", first_picture + n - 1)
        };
        let mut text = format!(
            "<video name=\"{}\" length=\"{:.1} s\">\n{pictures} its {n} shot{} in order ({}); each picture shows \
             three frames of its shot in time order, {frames}.",
            self.name(),
            self.length_s,
            plural(n),
            shots.join(", "),
        );
        if self.dropped > 0 {
            text.push_str(&format!(" The last {} shot{} are not shown.", self.dropped, plural(self.dropped)));
        }
        text.push_str("\n</video>");
        text
    }
}

/// A video attached to the message box: scanning, or ready.
pub struct PendingVideo {
    pub path: PathBuf,
    pub job: JobId,
    pub ready: Option<ChatVideo>,
    /// Attached as a render's motion video: its own render inputs are not added.
    pub from_render: bool,
}

/// Read a text file for a chat (UTF-8, no NUL bytes, at most 1 MiB).
pub fn read_text_file(path: &Path) -> anyhow::Result<ChatFile> {
    let len = std::fs::metadata(path).with_context(|| format!("reading {}", path.display()))?.len();
    if len > MAX_TEXT_BYTES {
        bail!("{} is larger than 1 MB", super::file_name(path));
    }
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    let text = text_of(&bytes).with_context(|| format!("{} is not a text file", super::file_name(path)))?;
    Ok(ChatFile { name: super::file_name(path), text })
}

/// UTF-8 text without a BOM, or `None` for binary bytes.
fn text_of(bytes: &[u8]) -> Option<String> {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    if bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(|t| t.replace("\r\n", "\n"))
}

/// The next free "Pasted text N.txt" among `files`.
fn paste_name(files: &[ChatFile]) -> String {
    (1..).map(|n| format!("Pasted text {n}.txt")).find(|name| files.iter().all(|f| &f.name != name)).unwrap_or_default()
}

/// Long pastes into the focused message box become files instead of text.
pub fn take_long_pastes(ui: &Ui, input_id: Id, files: &mut Vec<ChatFile>) {
    if !ui.memory(|m| m.has_focus(input_id)) {
        return;
    }
    let pasted: Vec<String> = ui.input_mut(|i| {
        let mut long = Vec::new();
        i.events.retain(|e| match e {
            egui::Event::Paste(text) if text.chars().count() >= PASTE_AS_FILE_CHARS => {
                long.push(text.clone());
                false
            }
            _ => true,
        });
        long
    });
    for text in pasted {
        let name = paste_name(files);
        files.push(ChatFile { name, text: text.replace("\r\n", "\n") });
    }
}

/// What kind of file a path is for the chat.
pub enum Kind {
    Picture,
    Video,
    Text,
}

pub fn kind_of(path: &Path) -> Kind {
    if util::is_image(path) {
        Kind::Picture
    } else if video_panel::is_video(path) {
        Kind::Video
    } else {
        Kind::Text
    }
}

/// Attach any file: a picture, a video (scanned now) or a text file.
pub fn add_path(app: &mut AppState, path: PathBuf) {
    match kind_of(&path) {
        Kind::Picture => super::add_attachment(app, path),
        Kind::Video => add_video(app, path),
        Kind::Text => match read_text_file(&path) {
            Ok(file) => {
                if !app.chat.files.contains(&file) {
                    app.chat.files.push(file);
                }
            }
            Err(e) => app.toast(ToastKind::Warn, format!("{e:#}: attach pictures, videos or text files.")),
        },
    }
}

fn add_video(app: &mut AppState, path: PathBuf) {
    scan_video(app, path, false);
}

fn scan_video(app: &mut AppState, path: PathBuf, from_render: bool) {
    if app.chat.videos.iter().any(|v| v.path == path) {
        return;
    }
    let job = app.new_job_id();
    app.send(Command::ScanVideo { id: job, video: path.clone(), starts: None, threshold: video::DEFAULT_THRESHOLD });
    app.chat.videos.push(PendingVideo { path, job, ready: None, from_render });
}

/// The text of a render's prompt chip: what the prompt is, then the prompt.
pub fn render_prompt_text(render_name: &str, info: &RenderInfo, prompt: &str) -> String {
    let mut inputs = Vec::new();
    let pictures = info.all_pictures();
    if !pictures.is_empty() {
        inputs.push(format!("picture{} {}", plural(pictures.len()), pictures.join(", ")));
    }
    if let Some(motion) = &info.video {
        inputs.push(format!("motion video {motion}"));
    }
    let mut head = format!("ComfyUI made the video {render_name} from this prompt");
    if let Some(seed) = info.seed {
        head.push_str(&format!(" (seed {seed})"));
    }
    if !inputs.is_empty() {
        head.push_str(&format!(", with the {}", inputs.join(" and the ")));
    }
    format!("{head}.\n\n{}", prompt.trim())
}

/// Attach what `render` was made from: its prompt (a text chip), the pictures it read and its
/// motion video, the files taken from ComfyUI's input folder next to its output folder.
pub fn add_render_inputs(app: &mut AppState, render: &Path, info: &RenderInfo) {
    let name = super::file_name(render);
    let (mut added, mut missing) = (Vec::new(), Vec::new());
    if let Some(prompt) = info.prompt.as_deref().filter(|p| !p.trim().is_empty()) {
        let file = ChatFile { name: format!("Prompt of {name}.txt"), text: render_prompt_text(&name, info, prompt) };
        if !app.chat.files.iter().any(|f| f.name == file.name) {
            app.chat.files.push(file);
        }
        added.push("its prompt".to_string());
    }
    let mut pictures = 0;
    for picture in info.all_pictures() {
        match video::render_input(render, picture) {
            Some(path) => {
                super::add_attachment(app, path);
                pictures += 1;
            }
            None => missing.push(picture.to_string()),
        }
    }
    if pictures > 0 {
        added.push(format!("{pictures} picture{}", plural(pictures)));
    }
    if let Some(motion) = &info.video {
        match video::render_input(render, motion) {
            Some(path) => {
                scan_video(app, path, true);
                added.push("its motion video".to_string());
            }
            None => missing.push(motion.clone()),
        }
    }
    if !added.is_empty() {
        app.toast(ToastKind::Info, format!("{name} is a render: {} attached too.", added.join(", ")));
    }
    if !missing.is_empty() {
        app.toast(
            ToastKind::Warn,
            format!("Not in ComfyUI's input folder any more: {} (attach it by hand).", missing.join(", ")),
        );
    }
}

/// Every file type the Attach dialog offers.
pub fn pick_files() -> Vec<PathBuf> {
    let mut all: Vec<&str> = util::IMAGE_EXTENSIONS.to_vec();
    all.extend(video_panel::VIDEO_EXTENSIONS);
    all.extend(TEXT_EXTENSIONS);
    rfd::FileDialog::new()
        .set_title("Attach files")
        .add_filter("Pictures, videos and text", &all)
        .add_filter("Pictures", &util::IMAGE_EXTENSIONS)
        .add_filter("Videos", &video_panel::VIDEO_EXTENSIONS)
        .add_filter("Text", &TEXT_EXTENSIONS)
        .add_filter("All files", &["*"])
        .pick_files()
        .unwrap_or_default()
}

/// Text files the Attach dialog lists (any other text file can be chosen under All files or dropped).
const TEXT_EXTENSIONS: [&str; 14] =
    ["txt", "md", "json", "csv", "srt", "log", "yaml", "yml", "toml", "xml", "html", "py", "rs", "js"];

/// A system prompt from a text file.
pub fn pick_system_file() -> Option<anyhow::Result<String>> {
    let path = util::pick_file("Load a system prompt", "Text", &TEXT_EXTENSIONS, None)?;
    Some(read_text_file(&path).map(|f| f.text))
}

/// A video scan of the message box finished; returns whether it was one.
pub fn on_event(app: &mut AppState, ev: &Event) -> bool {
    match ev {
        Event::VideoScanned { id, scan } => {
            let Some(pending) = app.chat.videos.iter_mut().find(|v| v.job == *id) else {
                return false;
            };
            let ready = ChatVideo::from_scan((**scan).clone());
            if ready.stills.is_empty() {
                let name = ready.name();
                app.chat.videos.retain(|v| v.job != *id);
                app.toast(ToastKind::Error, format!("No stills could be taken from {name}."));
                return true;
            }
            let render = scan.render.as_ref().filter(|_| !pending.from_render).cloned();
            let path = pending.path.clone();
            if ready.dropped > 0 {
                let text = format!(
                    "{} has {} shots: the first {MAX_VIDEO_SHOTS} are sent.",
                    ready.name(),
                    ready.stills.len() + ready.dropped
                );
                pending.ready = Some(ready);
                app.toast(ToastKind::Warn, text);
            } else {
                pending.ready = Some(ready);
            }
            if let Some(info) = render {
                add_render_inputs(app, &path, &info);
            }
            true
        }
        Event::VideoScanFailed { id, error } => {
            let Some(pending) = app.chat.videos.iter().find(|v| v.job == *id) else {
                return false;
            };
            let name = super::file_name(&pending.path);
            app.chat.videos.retain(|v| v.job != *id);
            app.toast(ToastKind::Error, format!("Could not read the video {name}: {error}"));
            true
        }
        _ => false,
    }
}

/// Estimated tokens of the message box's files.
pub fn files_tokens(files: &[ChatFile]) -> u64 {
    files.iter().map(ChatFile::tokens).sum()
}

// ---------------------------------------------------------------------------------------------
// Chips
// ---------------------------------------------------------------------------------------------

/// A file chip of the message box: icon, name, size, a remove button; returns whether it was removed.
pub fn file_chip(ui: &mut Ui, file: &ChatFile) -> bool {
    let mut removed = false;
    let preview: String = file.text.lines().take(14).collect::<Vec<_>>().join("\n");
    chip_frame()
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(icons::FILE_TEXT).size(18.0).color(Palette::INFO));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(super::ellipsize(&file.name, 28)).color(Palette::TEXT));
                    ui.label(RichText::new(file.size_note()).small().color(Palette::TEXT_DIM));
                });
                if remove_button(ui, "Remove this file") {
                    removed = true;
                }
            });
        })
        .response
        .on_hover_text(format!("{}\n\n{preview}", file.name));
    removed
}

/// A video tile of the message box: its first still, the name and length (or "Reading..."), a remove
/// button; returns whether it was removed.
pub fn video_chip(ui: &mut Ui, video: &PendingVideo) -> bool {
    let mut removed = false;
    let name = super::file_name(&video.path);
    chip_frame()
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(54.0, 40.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(2), Palette::REGION);
                let still = video.ready.as_ref().and_then(|v| v.stills.first()).filter(|p| p.is_file());
                match still {
                    Some(path) => {
                        let image = egui::Image::new(util::file_uri(path)).corner_radius(CornerRadius::same(2));
                        if let Some(size) = image.load_and_calc_size(ui, rect.size()) {
                            image.paint_at(ui, Rect::from_center_size(rect.center(), size));
                        }
                    }
                    None => {
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            icons::FILM_STRIP,
                            FontId::proportional(18.0),
                            Palette::TEXT_FAINT,
                        );
                    }
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new(super::ellipsize(&name, 28)).color(Palette::TEXT));
                    match &video.ready {
                        Some(v) => ui.label(RichText::new(v.size_note()).small().color(Palette::TEXT_DIM)),
                        None => {
                            ui.horizontal(|ui| {
                                ui.add(egui::Spinner::new().size(10.0));
                                ui.label(RichText::new("Finding the shots...").small().color(Palette::TEXT_DIM))
                            })
                            .inner
                        }
                    };
                });
                if remove_button(ui, "Remove this video") {
                    removed = true;
                }
            });
        })
        .response
        .on_hover_text(video.path.display().to_string());
    removed
}

fn chip_frame() -> egui::Frame {
    egui::Frame::new().fill(Palette::INPUT).corner_radius(CornerRadius::same(4)).inner_margin(Margin::symmetric(8, 5))
}

fn remove_button(ui: &mut Ui, tooltip: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(16.0, 16.0), Sense::click());
    let fill = if resp.hovered() { DANGER } else { Color32::from_black_alpha(140) };
    ui.painter().circle_filled(rect.center(), 7.5, fill);
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, icons::CLOSE, FontId::proportional(9.0), Color32::WHITE);
    resp.on_hover_text(tooltip).clicked()
}

/// The files of a sent message: each folds open to its text.
pub fn sent_files(ui: &mut Ui, files: &[ChatFile], salt: (&str, usize)) {
    for (i, file) in files.iter().enumerate() {
        let title = RichText::new(format!("{} {}  ·  {}", icons::FILE_TEXT, file.name, file.size_note()))
            .color(Palette::TEXT_DIM);
        egui::CollapsingHeader::new(title).id_salt(("chat-sent-file", salt.0, salt.1, i)).default_open(false).show(
            ui,
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(("chat-sent-file-text", salt.0, salt.1, i))
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(&file.text).monospace().small().color(Palette::TEXT))
                                .selectable(true)
                                .wrap(),
                        );
                    });
            },
        );
    }
}

/// The videos of a sent message: name and length, then the shot stills; returns the still clicked.
pub fn sent_videos(ui: &mut Ui, videos: &[ChatVideo]) -> Option<PathBuf> {
    let mut clicked = None;
    for v in videos {
        let missing = !v.path.is_file();
        let mut line = format!("{} {}  ·  {}", icons::FILM_STRIP, v.name(), v.size_note());
        if missing {
            line.push_str("  ·  the video file is gone");
        }
        let color = if missing { Palette::WARN } else { Palette::TEXT_DIM };
        ui.label(RichText::new(line).color(color)).on_hover_text(v.path.display().to_string());
        if let Some(path) = super::thumbnails(ui, &v.stills, 64.0) {
            clicked = Some(path);
        }
    }
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_renders_prompt_chip_says_what_it_is() {
        let info = RenderInfo {
            prompt: Some("subject_definitions:\n...".into()),
            picture: Some("her.jpg".into()),
            pictures: vec!["her.jpg".into(), "place.jpg".into()],
            video: Some("dance.mp4".into()),
            seed: Some(7),
        };
        let text = render_prompt_text("H3_00029_.mp4", &info, "  subject_definitions:\n...\n");
        assert_eq!(
            text,
            "ComfyUI made the video H3_00029_.mp4 from this prompt (seed 7), with the pictures her.jpg, place.jpg \
             and the motion video dance.mp4.\n\nsubject_definitions:\n..."
        );
        let bare = RenderInfo { prompt: Some("p".into()), ..RenderInfo::default() };
        assert_eq!(render_prompt_text("r.mp4", &bare, "p"), "ComfyUI made the video r.mp4 from this prompt.\n\np");
    }

    #[test]
    fn binary_files_are_not_text() {
        assert_eq!(text_of(b"\xEF\xBB\xBFhi\r\nthere").as_deref(), Some("hi\nthere"));
        assert!(text_of(b"PK\x03\x04\0\0").is_none());
        assert!(text_of(&[0xFF, 0xFE, 0x41]).is_none());
    }

    #[test]
    fn pastes_get_the_next_free_name() {
        let file = |name: &str| ChatFile { name: name.into(), text: String::new() };
        assert_eq!(paste_name(&[]), "Pasted text 1.txt");
        assert_eq!(paste_name(&[file("Pasted text 1.txt"), file("notes.txt")]), "Pasted text 2.txt");
    }

    #[test]
    fn a_video_says_which_pictures_are_its_shots() {
        let v = ChatVideo {
            path: PathBuf::from(r"D:\clips\dance.mp4"),
            length_s: 6.0,
            starts: vec![0.0, 2.5],
            stills: vec![PathBuf::from("a.jpg"), PathBuf::from("b.jpg")],
            portrait: true,
            dropped: 0,
        };
        let note = v.note(2);
        assert!(note.starts_with("<video name=\"dance.mp4\" length=\"6.0 s\">"), "{note}");
        assert!(note.contains("Pictures 2-3 are its 2 shots in order (shot 1 0.0-2.5 s, shot 2 2.5-6.0 s)"), "{note}");
        assert!(note.contains("left to right"), "{note}");
    }

    #[test]
    fn a_file_is_sent_as_a_named_block() {
        let f = ChatFile { name: "prompt.txt".into(), text: "line one\nline two\n\n".into() };
        assert_eq!(f.block(), "<file name=\"prompt.txt\">\nline one\nline two\n</file>");
        assert_eq!(f.size_note(), "3 lines · 4 words");
    }
}
