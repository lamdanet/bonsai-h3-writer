//! What a chat message carries besides its words and pictures, like Bonsai's web UI: text files
//! (and long pastes) as chips whose text goes to Bonsai, and videos sent as one still per shot.
//!
//! - A text file is read when it is attached and its text is saved in the chat, so the chat still
//!   works when the file moves. A paste of [`PASTE_AS_FILE_CHARS`] or more becomes such a file
//!   ("Pasted text 1.txt") instead of filling the message box.
//! - A video is scanned by the service (`ScanVideo`: ffmpeg finds its shots and makes a still of
//!   each, three frames in time order); the stills are cached in `video_frames` and sent as
//!   pictures, after a line with the video's length and shot times. The chip's frames menu sends
//!   6, 9 or 12 frames a shot instead, as a grid with each frame's time ([`video::shot_grids`]);
//!   3, the default, is the strip as before (the choice is kept in the settings).
//! - A ComfyUI render (a video whose metadata holds the workflow it was made with) brings its
//!   inputs along once scanned ([`add_render_inputs`]): its prompt as a text file that says what
//!   it is, the pictures it read and its motion video, found in ComfyUI's input folder. Each is
//!   its own chip, so any can be taken off before sending.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context as _};
use bh3::service::{Command, Event, JobId};
use bh3::video::{self, FrameAt, RenderInfo, VideoScan};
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
    /// One still per shot, in order (its frames side by side, or stacked for a landscape video;
    /// a grid with each frame's time when [`ChatVideo::per_shot`] is more than three).
    pub stills: Vec<PathBuf>,
    pub portrait: bool,
    /// Shots left out after [`MAX_VIDEO_SHOTS`].
    pub dropped: usize,
    /// Frames per shot (0 in chats saved before it could be chosen: three).
    pub per_shot: usize,
}

impl ChatVideo {
    fn from_scan(scan: VideoScan, per_shot: usize) -> Self {
        let keep = scan.strips.len().min(MAX_VIDEO_SHOTS);
        let gridded = per_shot > video::STRIP_FRAMES && scan.grids.len() == scan.strips.len();
        let stills = if gridded { scan.grids } else { scan.strips };
        Self {
            path: scan.video,
            length_s: scan.info.length_s,
            starts: scan.starts.into_iter().take(keep).collect(),
            dropped: stills.len() - keep,
            stills: stills.into_iter().take(keep).collect(),
            portrait: scan.info.portrait(),
            per_shot: if gridded { per_shot } else { video::STRIP_FRAMES },
        }
    }

    /// Frames per shot of its stills.
    pub fn frames_per_shot(&self) -> usize {
        if self.per_shot == 0 {
            video::STRIP_FRAMES
        } else {
            self.per_shot
        }
    }

    pub fn name(&self) -> String {
        super::file_name(&self.path)
    }

    /// "6.0 s · 3 shots" ("· 6 frames each" for a grid).
    pub fn size_note(&self) -> String {
        let n = self.stills.len() + self.dropped;
        let mut note = format!("{:.1} s · {n} shot{}", self.length_s, plural(n));
        if self.frames_per_shot() > video::STRIP_FRAMES {
            note.push_str(&format!(" · {} frames each", self.frames_per_shot()));
        }
        note
    }

    /// The line before its stills: what the pictures are and when each shot runs.
    pub fn note(&self, first_picture: usize) -> String {
        let n = self.stills.len();
        let frames = match self.frames_per_shot() {
            per if per > video::STRIP_FRAMES => format!(
                "{per} frames of its shot in time order, left to right and row by row, each with its time \
                 in seconds from the start of the video in its top-left corner (a short shot has fewer)"
            ),
            _ => {
                let way = if self.portrait { "left to right" } else { "top to bottom" };
                format!("three frames of its shot in time order, {way}")
            }
        };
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
             {frames}.",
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
    /// Its render inputs are not added when it is scanned: a render's motion video, or a video
    /// scanned again for other frames per shot (they were added the first time).
    pub skip_render_inputs: bool,
    /// Frames per shot asked for ([`video::SHOT_FRAME_CHOICES`]).
    pub per_shot: usize,
}

/// `per` when Chat offers it, else the default ([`video::STRIP_FRAMES`]).
pub fn frames_choice(per: usize) -> usize {
    if video::SHOT_FRAME_CHOICES.contains(&per) {
        per
    } else {
        video::STRIP_FRAMES
    }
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

fn scan_video(app: &mut AppState, path: PathBuf, skip_render_inputs: bool) {
    if app.chat.videos.iter().any(|v| v.path == path) {
        return;
    }
    let per_shot = frames_choice(app.config.chat_video_frames);
    let job = send_scan(app, path.clone(), per_shot);
    app.chat.videos.push(PendingVideo { path, job, ready: None, skip_render_inputs, per_shot });
}

fn send_scan(app: &mut AppState, video: PathBuf, per_shot: usize) -> JobId {
    let id = app.new_job_id();
    app.send(Command::ScanVideo { id, video, starts: None, threshold: video::DEFAULT_THRESHOLD, per_shot });
    id
}

/// Make the stills of message-box video `index` again with `per_shot` frames a shot (the shots
/// are found again from the cache, the grids made once), and keep it for the next videos.
pub fn set_frames(app: &mut AppState, index: usize, per_shot: usize) {
    let per_shot = frames_choice(per_shot);
    if app.config.chat_video_frames != per_shot {
        app.config.chat_video_frames = per_shot;
        app.save_config();
    }
    let Some(path) = app.chat.videos.get(index).map(|v| v.path.clone()) else {
        return;
    };
    if app.chat.videos[index].per_shot == per_shot && app.chat.videos[index].ready.is_some() {
        return;
    }
    let job = send_scan(app, path, per_shot);
    let pending = &mut app.chat.videos[index];
    pending.job = job;
    pending.per_shot = per_shot;
    pending.ready = None;
    pending.skip_render_inputs = true;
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
            let ready = ChatVideo::from_scan((**scan).clone(), pending.per_shot);
            if ready.stills.is_empty() {
                let name = ready.name();
                app.chat.videos.retain(|v| v.job != *id);
                app.toast(ToastKind::Error, format!("No stills could be taken from {name}."));
                return true;
            }
            let render = scan.render.as_ref().filter(|_| !pending.skip_render_inputs).cloned();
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

/// What is dragged from a chip to the message box: the attachment's name.
#[derive(Debug, Clone, PartialEq)]
pub struct Mention(pub String);

/// How a message names an attachment: `@[name]` (the request tells the model what it means).
pub fn mention_text(name: &str) -> String {
    format!("@[{name}]")
}

/// The line sent before a message that names attachments with [`mention_text`].
pub const MENTION_NOTE: &str = "(In my message, @[name] means the attached file, picture or video with that name.)";

/// What was done to a chip of the message box.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ChipAct {
    Remove,
    /// Videos: attach this frame as a picture.
    Frame(FrameAt),
    /// Videos: send this many frames a shot.
    Frames(usize),
    /// Clicked: put its name in the message at the cursor.
    Mention,
    /// Double-clicked (text files): rename it.
    Rename,
}

/// The tooltip of a chip's draggable part.
const CHIP_TIP: &str = "Click (or drag it into the message) to name it there as @[name], so the model knows which \
                        one you mean";

/// The chip's draggable part (`resp`): a click mentions it, a drag carries its [`Mention`] to the
/// message box (a label follows the pointer), a double-click asks to rename it when `renamable`.
fn chip_interaction(ui: &Ui, resp: &egui::Response, name: &str, renamable: bool) -> Option<ChipAct> {
    if resp.drag_started() {
        egui::DragAndDrop::set_payload(ui.ctx(), Mention(name.to_string()));
    }
    if resp.dragged() {
        if let Some(pos) = ui.ctx().pointer_interact_pos() {
            egui::Area::new(resp.id.with("drag-label"))
                .order(egui::Order::Tooltip)
                .fixed_pos(pos + egui::vec2(12.0, 8.0))
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.label(RichText::new(mention_text(name)).monospace().color(Palette::TEXT));
                    });
                });
        }
    }
    if renamable && resp.double_clicked() {
        Some(ChipAct::Rename)
    } else if resp.clicked() {
        Some(ChipAct::Mention)
    } else {
        None
    }
}

/// A file chip of the message box: icon, name, size, a remove button. Its icon and name mention
/// it (click or drag); a double-click renames it.
pub fn file_chip(ui: &mut Ui, file: &ChatFile) -> Option<ChipAct> {
    let mut act = None;
    let preview: String = file.text.lines().take(14).collect::<Vec<_>>().join("\n");
    chip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            let resp = ui
                .scope(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icons::FILE_TEXT).size(18.0).color(Palette::INFO));
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.label(RichText::new(super::ellipsize(&file.name, 28)).color(Palette::TEXT));
                            ui.label(RichText::new(file.size_note()).small().color(Palette::TEXT_DIM));
                        });
                    })
                })
                .response;
            let resp = ui.interact(resp.rect, ui.id().with(("chat-file-chip", &file.name)), Sense::click_and_drag());
            act = chip_interaction(ui, &resp, &file.name, true);
            resp.on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(format!("{}\n\n{preview}\n\n{CHIP_TIP}; double-click to rename it.", file.name));
            if remove_button(ui, "Remove this file") {
                act = Some(ChipAct::Remove);
            }
        });
    });
    act
}

/// A video tile of the message box: its first still, the name and length (or "Reading..."), a frame
/// menu and a remove button. Its still mentions it (click or drag). `at_text` is the frame menu's
/// typed time or frame number.
pub fn video_chip(ui: &mut Ui, video: &PendingVideo, at_text: &mut String) -> Option<ChipAct> {
    let mut act = None;
    let name = super::file_name(&video.path);
    chip_frame().show(ui, |ui| {
        ui.horizontal(|ui| {
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(54.0, 40.0), Sense::click_and_drag());
            act = chip_interaction(ui, &resp, &name, false);
            resp.on_hover_cursor(egui::CursorIcon::Grab)
                .on_hover_text(format!("{}\n\n{CHIP_TIP}.", video.path.display()));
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
            if let Some(per) = frames_menu(ui, video.per_shot) {
                act = Some(ChipAct::Frames(per));
            }
            if let Some(at) = frame_menu(ui, at_text) {
                act = Some(ChipAct::Frame(at));
            }
            if remove_button(ui, "Remove this video") {
                act = Some(ChipAct::Remove);
            }
        });
    });
    act
}

/// A video chip's frames-per-shot menu (`per`: now): 3 sends each shot's still, more a grid.
fn frames_menu(ui: &mut Ui, per: usize) -> Option<usize> {
    let mut picked = None;
    let button = RichText::new(format!("{} {per}", icons::FRAMES)).color(Palette::TEXT_DIM);
    ui.menu_button(button, |ui| {
        ui.label(RichText::new("Frames of each shot the model sees").small().color(Palette::TEXT_DIM));
        for choice in video::SHOT_FRAME_CHOICES {
            let label = match choice {
                video::STRIP_FRAMES => format!("{choice} frames (default)"),
                _ => format!("{choice} frames, with their times"),
            };
            let tip = match choice {
                video::STRIP_FRAMES => "One strip of three frames per shot, as before (15%, 50% and 85% of the shot)",
                _ => "A grid per shot, each frame's time in its corner: the grid stays 1024 px, so each frame is smaller",
            };
            if ui.radio(per == choice, label).on_hover_text(tip).clicked() {
                picked = Some(choice);
                ui.close_menu();
            }
        }
    })
    .response
    .on_hover_text(format!(
        "{per} frames of each shot are sent: click for more (a grid with times) or back to {} (the default)",
        video::STRIP_FRAMES
    ));
    picked
}

/// A video chip's frame menu: the first, the last, or the frame at a typed time or number.
fn frame_menu(ui: &mut Ui, at_text: &mut String) -> Option<FrameAt> {
    let mut picked = None;
    let button = RichText::new(icons::IMAGE).color(Palette::TEXT_DIM);
    ui.menu_button(button, |ui| {
        ui.label(RichText::new("Attach a frame as a picture (full size)").small().color(Palette::TEXT_DIM));
        if ui.button("First frame").clicked() {
            picked = Some(FrameAt::First);
        }
        if ui.button("Last frame").clicked() {
            picked = Some(FrameAt::Last);
        }
        ui.horizontal(|ui| {
            let edit = ui.add(egui::TextEdit::singleline(at_text).hint_text("3.04 or f120").desired_width(96.0));
            let parsed = FrameAt::parse(at_text);
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let tip = match &parsed {
                Ok(_) => "The frame shown at this time (seconds or MM:SS.mmm), or frame N counted from 1 (f120)"
                    .to_string(),
                Err(e) => format!("{e:#}"),
            };
            let attach = ui.add_enabled(parsed.is_ok(), egui::Button::new("Attach")).on_hover_text(tip.clone());
            if let Ok(at) = parsed {
                if attach.clicked() || enter {
                    picked = Some(at);
                }
            }
        });
        if picked.is_some() {
            ui.close_menu();
        }
    })
    .response
    .on_hover_text("Attach one of its frames as a picture: the first, the last or any (a time or a frame number)");
    picked
}

/// Where a chat keeps the frames taken from a video: beside its shot stills.
pub fn frame_path(video: &Path, at: FrameAt) -> PathBuf {
    video::frames_dir(video).join("picked").join(video::frame_name(video, at))
}

/// A picture tile's draggable part (`resp`, the whole tile): as a chip's.
pub fn picture_interaction(ui: &Ui, resp: &egui::Response, path: &Path) -> Option<ChipAct> {
    chip_interaction(ui, resp, &super::file_name(path), false)
}

/// The hover text of a picture tile.
pub fn picture_tip(path: &Path) -> String {
    format!("{}\n\n{CHIP_TIP}.", path.display())
}

/// `text` with `insert` put in at char index `at` (clamped), a space each side unless one is
/// there already; returns the text and the char index after the insert.
pub fn insert_mention(text: &str, at: usize, insert: &str) -> (String, usize) {
    let chars: Vec<char> = text.chars().collect();
    let at = at.min(chars.len());
    let before: String = chars[..at].iter().collect();
    let after: String = chars[at..].iter().collect();
    let lead = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
    let trail = if after.starts_with(char::is_whitespace) { "" } else { " " };
    let piece = format!("{lead}{insert}{trail}");
    let cursor = at + piece.chars().count();
    (format!("{before}{piece}{after}"), cursor)
}

/// Rename the text file `old` of `files` to `wanted` (made unique), and its @[name]s in `input`;
/// returns the new name (none for a blank or unknown name).
pub fn rename_file(files: &mut [ChatFile], input: &mut String, old: &str, wanted: &str) -> Option<String> {
    let taken: Vec<&str> = files.iter().map(|f| f.name.as_str()).filter(|name| *name != old).collect();
    let new = free_name(wanted, &taken)?;
    let file = files.iter_mut().find(|f| f.name == old)?;
    file.name = new.clone();
    *input = input.replace(&mention_text(old), &mention_text(&new));
    Some(new)
}

/// A free name for a renamed text file: `wanted` trimmed, made unique among `taken` with " 2", " 3"...
pub fn free_name(wanted: &str, taken: &[&str]) -> Option<String> {
    let wanted = wanted.trim();
    if wanted.is_empty() {
        return None;
    }
    if !taken.contains(&wanted) {
        return Some(wanted.to_string());
    }
    (2..).map(|n| format!("{wanted} {n}")).find(|name| !taken.contains(&name.as_str()))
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
            ..ChatVideo::default()
        };
        // A chat saved before frames per shot could be chosen (0): the three-frame strip, as before.
        let note = v.note(2);
        assert!(note.starts_with("<video name=\"dance.mp4\" length=\"6.0 s\">"), "{note}");
        assert!(note.contains("Pictures 2-3 are its 2 shots in order (shot 1 0.0-2.5 s, shot 2 2.5-6.0 s)"), "{note}");
        assert!(note.contains("each picture shows three frames of its shot in time order, left to right."), "{note}");
        assert_eq!(v.size_note(), "6.0 s · 2 shots");
        // A grid of nine: the frames' times are on them.
        let grid = ChatVideo { per_shot: 9, ..v };
        let note = grid.note(1);
        assert!(note.contains("each picture shows 9 frames of its shot in time order, left to right and row by row"), "{note}");
        assert!(note.contains("its time in seconds from the start of the video in its top-left corner"), "{note}");
        assert_eq!(grid.size_note(), "6.0 s · 2 shots · 9 frames each");
        assert_eq!((frames_choice(9), frames_choice(7), frames_choice(0)), (9, 3, 3));
    }

    #[test]
    fn a_file_is_sent_as_a_named_block() {
        let f = ChatFile { name: "prompt.txt".into(), text: "line one\nline two\n\n".into() };
        assert_eq!(f.block(), "<file name=\"prompt.txt\">\nline one\nline two\n</file>");
        assert_eq!(f.size_note(), "3 lines · 4 words");
    }

    #[test]
    fn a_mention_goes_in_at_the_cursor_with_spaces_around() {
        let m = mention_text("prompt.txt");
        assert_eq!(m, "@[prompt.txt]");
        assert_eq!(insert_mention("", 0, &m), ("@[prompt.txt] ".to_string(), 14));
        assert_eq!(insert_mention("fix", 99, &m), ("fix @[prompt.txt] ".to_string(), 18));
        assert_eq!(insert_mention("fix  with", 4, &m), ("fix @[prompt.txt] with".to_string(), 17));
        assert_eq!(insert_mention("fixwith", 3, &m), ("fix @[prompt.txt] with".to_string(), 18));
        // Char, not byte, positions.
        assert_eq!(insert_mention("é", 1, "@[a]"), ("é @[a] ".to_string(), 7));
    }

    #[test]
    fn a_renamed_file_keeps_its_mentions_and_a_free_name() {
        let file = |name: &str| ChatFile { name: name.into(), text: "x".into() };
        let mut files = vec![file("Pasted text 1.txt"), file("Pasted text 2.txt")];
        let mut input = "fix @[Pasted text 1.txt] using @[Pasted text 2.txt]".to_string();
        assert_eq!(rename_file(&mut files, &mut input, "Pasted text 1.txt", " prompt ").as_deref(), Some("prompt"));
        assert_eq!(rename_file(&mut files, &mut input, "Pasted text 2.txt", "prompt").as_deref(), Some("prompt 2"));
        assert_eq!(input, "fix @[prompt] using @[prompt 2]");
        assert_eq!(files[0].name, "prompt");
        assert_eq!(files[1].name, "prompt 2");
        // Blank, or the same name again: nothing changes.
        assert_eq!(rename_file(&mut files, &mut input, "prompt", "  "), None);
        assert_eq!(rename_file(&mut files, &mut input, "prompt", "prompt").as_deref(), Some("prompt"));
        assert_eq!(rename_file(&mut files, &mut input, "gone", "x"), None);
        assert_eq!(input, "fix @[prompt] using @[prompt 2]");
    }
}
