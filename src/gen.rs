//! Generation settings, chat messages and the llama-server request body.

use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{bail, Context};
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Which kind of H3 prompt is written. Only r2v is left: the first-frame mode (f2v) was removed on
/// 2026-11-16. Old saved files (history, config, write state) that say "f2v" still load, as r2v.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Reference-to-video: up to 9 reference images (`<Picture 1>`..`<Picture 9>`).
    #[default]
    #[serde(alias = "f2v")]
    R2v,
}

/// The message for a removed first-frame mode asked for by name (CLI, spec files, MCP).
pub const F2V_REMOVED: &str = "the f2v (first-frame) mode was removed; only r2v (reference-to-video) exists";

impl Mode {
    /// Short id: `r2v`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::R2v => "r2v",
        }
    }
    /// Human label for buttons.
    pub fn label(&self) -> &'static str {
        match self {
            Mode::R2v => "r2v - reference images",
        }
    }
    /// Whether a mode name names the removed first-frame mode (`f2v`, `i2va`, `fl2va`, ...).
    pub fn is_removed_name(s: &str) -> bool {
        matches!(s.trim().to_ascii_lowercase().as_str(), "f2v" | "i2v" | "i2va" | "fl2va" | "first" | "first-frame")
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Mode {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> anyhow::Result<Self> {
        if Mode::is_removed_name(s) {
            bail!("{F2V_REMOVED}");
        }
        match s.trim().to_ascii_lowercase().as_str() {
            "r2v" | "ref" | "reference" | "r2va" => Ok(Mode::R2v),
            other => bail!("unknown mode '{other}' (only r2v exists)"),
        }
    }
}

/// The model's thinking (reasoning) level, set through the chat template (Qwen4's template takes
/// `reasoning_effort` xhigh, high, low or off).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThinkingMode {
    /// `enable_thinking: false` - no reasoning tokens.
    #[default]
    Off,
    /// `reasoning_effort: "low"`.
    Low,
    /// `reasoning_effort: "high"`.
    Medium,
    /// `reasoning_effort: "xhigh"` (the model's default when thinking is on).
    High,
}

impl ThinkingMode {
    pub fn all() -> [ThinkingMode; 4] {
        [ThinkingMode::Off, ThinkingMode::Low, ThinkingMode::Medium, ThinkingMode::High]
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            ThinkingMode::Off => "off",
            ThinkingMode::Low => "low",
            ThinkingMode::Medium => "medium",
            ThinkingMode::High => "high",
        }
    }
    /// The name shown in the app: the `reasoning_effort` it sends (Medium sends high, High xhigh).
    pub fn label(&self) -> &'static str {
        match self {
            ThinkingMode::Off => "Off",
            ThinkingMode::Low => "Low",
            ThinkingMode::Medium => "High",
            ThinkingMode::High => "xhigh",
        }
    }
    /// Value for the template's `reasoning_effort`, `None` when thinking is off.
    pub fn reasoning_effort(&self) -> Option<&'static str> {
        match self {
            ThinkingMode::Off => None,
            ThinkingMode::Low => Some("low"),
            ThinkingMode::Medium => Some("high"),
            ThinkingMode::High => Some("xhigh"),
        }
    }
    /// One-line hint shown next to the setting.
    pub fn hint(&self) -> &'static str {
        match self {
            ThinkingMode::Off => "No reasoning. Fastest.",
            ThinkingMode::Low => "Some reasoning. Can still use thousands of tokens.",
            ThinkingMode::Medium => "More reasoning (reasoning_effort high), slower.",
            ThinkingMode::High => {
                "Full reasoning (reasoning_effort xhigh), the default. Best prompts in the test; 5-18 min each."
            }
        }
    }
}

impl fmt::Display for ThinkingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ThinkingMode {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> anyhow::Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" | "false" | "no" => Ok(ThinkingMode::Off),
            "low" => Ok(ThinkingMode::Low),
            "medium" | "med" => Ok(ThinkingMode::Medium),
            "high" | "xhigh" | "max" | "on" | "true" => Ok(ThinkingMode::High),
            other => bail!("unknown thinking mode '{other}' (use off, low, medium or high)"),
        }
    }
}

/// Sampling and thinking settings for one request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GenParams {
    pub thinking: ThinkingMode,
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub min_p: f32,
    /// Maximum new tokens (reasoning + answer).
    pub max_tokens: u32,
    /// Fixed seed, or `None` for random.
    pub seed: Option<i64>,
    /// Stream tokens as they are generated.
    pub stream: bool,
}

impl Default for GenParams {
    fn default() -> Self {
        Self::prompt_writer()
    }
}

/// Thinking of every job the user can set (prompt writing, chat, fixes, picture descriptions) by
/// default: xhigh. Qwen4 35B A3B wrote the best prompts of the tests with it (2026-12-08: four
/// scenarios, 3,000-8,800 tokens each, 5-18 minutes); the user chose it as the default.
pub const DEFAULT_THINKING: ThinkingMode = ThinkingMode::High;
/// Most new tokens (reasoning + answer) of a job with thinking on by default: xhigh used up to
/// 8,800 for one prompt; the 128K context has room for four times that.
pub const THINKING_MAX_TOKENS: u32 = 32_768;
/// New tokens a step of a job (watching a shot, a camera line, a plan...) may think before its
/// answer, on top of the answer's own limit: xhigh used up to 8,800 tokens for a whole prompt.
pub const STEP_THINKING_ROOM: u32 = 12_000;

/// `answer`'s settings with thinking [`DEFAULT_THINKING`] and room for it: every step of every
/// job thinks at xhigh (the user, 2026-12-08). `answer.max_tokens` is the answer's own limit.
pub fn thinking_step(answer: GenParams) -> GenParams {
    let room = if DEFAULT_THINKING == ThinkingMode::Off { 0 } else { STEP_THINKING_ROOM };
    GenParams { thinking: DEFAULT_THINKING, max_tokens: answer.max_tokens + room, ..answer }
}

impl GenParams {
    /// Settings for writing H3 prompts: thinking [`DEFAULT_THINKING`], temperature 0.4.
    pub fn prompt_writer() -> Self {
        Self {
            thinking: DEFAULT_THINKING,
            temperature: 0.4,
            top_p: 0.95,
            top_k: 20,
            min_p: 0.05,
            max_tokens: THINKING_MAX_TOKENS,
            seed: None,
            stream: true,
        }
    }

    /// Defaults for free chat.
    pub fn chat() -> Self {
        Self {
            thinking: DEFAULT_THINKING,
            temperature: 0.7,
            top_p: 0.95,
            top_k: 20,
            min_p: 0.05,
            max_tokens: THINKING_MAX_TOKENS,
            seed: None,
            stream: true,
        }
    }

    /// The `chat_template_kwargs` object that switches Bonsai's thinking.
    pub fn chat_template_kwargs(&self) -> Value {
        match self.thinking.reasoning_effort() {
            None => json!({ "enable_thinking": false }),
            Some(effort) => json!({ "enable_thinking": true, "reasoning_effort": effort }),
        }
    }
}

/// Author of a chat message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl Role {
    pub fn as_str(&self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// Longest side (px) of a picture sent to Bonsai: [`ImageAttachment::from_file`] scales bigger
/// ones down, so one costs about 1,000 vision tokens at most (~32x32 px per token).
pub const MAX_IMAGE_SIDE: u32 = 1024;
/// JPEG quality of a scaled-down picture.
const SCALED_JPEG_QUALITY: u8 = 90;

/// An image sent to Bonsai's vision input (costs ~1,100 tokens and ~18 s each on the laptop).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageAttachment {
    pub path: Option<PathBuf>,
    pub mime: String,
    /// Base64 of the bytes sent (no data-URI prefix).
    pub base64: String,
    /// A text part sent right before it (e.g. "Frame 3 at 0.20 s:").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

impl ImageAttachment {
    /// Read an image file (png, jpg, jpeg, webp, gif, bmp). A png / jpg / webp picture whose longest
    /// side is over [`MAX_IMAGE_SIDE`] is scaled down to it (EXIF rotation applied) and sent as
    /// JPEG, or PNG when it has transparency: llama-server on CUDA does not cap image tokens, and a
    /// phone photo would cost ~4,000 of them. Smaller pictures and files that do not decode are
    /// sent as they are.
    pub fn from_file(path: &Path) -> anyhow::Result<Self> {
        let mut image = Self::from_file_unscaled(path)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(&image.base64)?;
        if let Some((mime, bytes)) = scaled_down(&bytes) {
            image.mime = mime.to_string();
            image.base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        }
        Ok(image)
    }

    /// A reference picture for a description, at the most detail this PC handles: its own
    /// resolution, enlarged to at least [`DESCRIBE_MIN_PIXELS`] (Qwen-VL misreads colours below
    /// about 1,024 image tokens) and shrunk to at most [`DESCRIBE_MAX_PIXELS`] (a 3,450-token picture
    /// took Bonsai 123 s on the RTX 4060 laptop, 1,536 tokens 29 s). Unlike [`Self::from_file`]
    /// (1024 px, for pictures sent with every prompt) a description is made once and cached, so it
    /// may cost more: at full size Bonsai and Qwen stopped inventing nail art and a choker and saw
    /// the multi-strand necklace, the thong and the wrist scrunchies (2026-11-17). EXIF rotation is
    /// applied; a picture already in range and upright is sent as it is.
    pub fn for_description(path: &Path) -> anyhow::Result<Self> {
        let mut image = Self::from_file_unscaled(path)?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(&image.base64)?;
        if let Some((mime, bytes)) = fitted_for_description(&bytes) {
            image.mime = mime.to_string();
            image.base64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        }
        Ok(image)
    }

    /// A part of a picture for a closer look: the box `left, top, right, bottom` (parts of the
    /// upright picture's width and height, 0 to 1) cut from the file at its own resolution and
    /// brought into the description range like [`Self::for_description`] (a small part is
    /// enlarged to about 1,024 image tokens), as JPEG.
    pub fn crop_for_description(path: &Path, left: f32, top: f32, right: f32, bottom: f32) -> anyhow::Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let reader = image::ImageReader::new(std::io::Cursor::new(&bytes)).with_guessed_format()?;
        let mut decoder = reader.into_decoder()?;
        let orientation = image::ImageDecoder::orientation(&mut decoder).ok();
        let mut picture = image::DynamicImage::from_decoder(decoder)?;
        if let Some(orientation) = orientation {
            picture.apply_orientation(orientation);
        }
        let (width, height) = (picture.width() as f32, picture.height() as f32);
        let x = (left.clamp(0.0, 1.0) * width).floor() as u32;
        let y = (top.clamp(0.0, 1.0) * height).floor() as u32;
        let w = ((right.clamp(0.0, 1.0) * width).ceil() as u32).saturating_sub(x).max(1);
        let h = ((bottom.clamp(0.0, 1.0) * height).ceil() as u32).saturating_sub(y).max(1);
        let mut part = picture.crop_imm(x, y, w, h);
        let scale = describe_scale(part.width(), part.height());
        if scale != 1.0 {
            let (w, h) = (part.width() as f64 * scale, part.height() as f64 * scale);
            part = part.resize_exact(
                w.round().max(1.0) as u32,
                h.round().max(1.0) as u32,
                image::imageops::FilterType::Lanczos3,
            );
        }
        let mut out = Vec::new();
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, DESCRIBE_JPEG_QUALITY);
        part.to_rgb8().write_with_encoder(encoder)?;
        Ok(Self {
            path: None,
            mime: "image/jpeg".to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(out),
            caption: None,
        })
    }

    /// Width and height of the picture sent (`None` for a video or bytes that do not decode).
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(&self.base64).ok()?;
        image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
    }

    /// [`Self::from_file`] without scaling.
    fn from_file_unscaled(path: &Path) -> anyhow::Result<Self> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mime = match ext.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "webp" => "image/webp",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            _ => bail!("unsupported image type '{ext}' ({}): use png, jpg, webp, gif or bmp", path.display()),
        };
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            mime: mime.to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            caption: None,
        })
    }

    /// A video file (mp4, webm) for llama-server's video input (it decodes it with ffmpeg and
    /// looks at a few frames of it); sent as it is.
    pub fn video_from_file(path: &Path) -> anyhow::Result<Self> {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        let mime = match ext.as_str() {
            "mp4" => "video/mp4",
            "webm" => "video/webm",
            _ => bail!("unsupported video type '{ext}' ({}): use mp4 or webm", path.display()),
        };
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            mime: mime.to_string(),
            base64: base64::engine::general_purpose::STANDARD.encode(bytes),
            caption: None,
        })
    }

    /// With a text part sent right before it.
    pub fn with_caption(mut self, caption: impl Into<String>) -> Self {
        self.caption = Some(caption.into());
        self
    }

    /// A video (sent as `input_video`) rather than a picture.
    pub fn is_video(&self) -> bool {
        self.mime.starts_with("video/")
    }

    /// The part(s) of a message for it: its caption, then the picture (`image_url`) or the video
    /// (`input_video`).
    fn parts(&self) -> Vec<Value> {
        let mut out: Vec<Value> = self.caption.iter().map(|c| json!({ "type": "text", "text": c })).collect();
        out.push(match self.mime.strip_prefix("video/") {
            Some(format) => json!({ "type": "input_video", "input_video": { "data": self.base64, "format": format } }),
            None => json!({ "type": "image_url", "image_url": { "url": self.data_uri() } }),
        });
        out
    }

    /// `data:<mime>;base64,<...>` for the OpenAI-style `image_url` part.
    pub fn data_uri(&self) -> String {
        format!("data:{};base64,{}", self.mime, self.base64)
    }
}

/// About how many vision tokens a picture file costs as [`ImageAttachment::from_file`] sends it
/// (scaled to [`MAX_IMAGE_SIDE`], one token per 32x32 px); `None` when its size cannot be read.
pub fn image_tokens(path: &Path) -> Option<u32> {
    let (width, height) = image::image_dimensions(path).ok()?;
    let scale = (MAX_IMAGE_SIDE as f32 / width.max(height).max(1) as f32).min(1.0);
    let tiles = |side: u32| ((side as f32 * scale) / 32.0).ceil().max(1.0) as u32;
    Some(tiles(width) * tiles(height))
}

/// Fewest pixels of a picture described ([`ImageAttachment::for_description`]): about 1,024
/// image tokens (one per 32x32 px).
pub const DESCRIBE_MIN_PIXELS: u64 = 1024 * 32 * 32;
/// Most pixels of a picture described: about 3,400 image tokens (a 2.3 x 1.5 kpx picture).
pub const DESCRIBE_MAX_PIXELS: u64 = 3_500_000;
/// Image tokens a described picture can reach (llama-server's `--image-max-tokens` must allow it).
pub const DESCRIBE_MAX_TOKENS: u32 = (DESCRIBE_MAX_PIXELS / (32 * 32)) as u32 + 64;

/// The factor that brings `pixels` into the description range (1.0 when it is in range).
pub fn describe_scale(width: u32, height: u32) -> f64 {
    let pixels = (width as u64 * height as u64).max(1);
    if pixels < DESCRIBE_MIN_PIXELS {
        (DESCRIBE_MIN_PIXELS as f64 / pixels as f64).sqrt()
    } else if pixels > DESCRIBE_MAX_PIXELS {
        (DESCRIBE_MAX_PIXELS as f64 / pixels as f64).sqrt()
    } else {
        1.0
    }
}

/// `bytes` brought into the description range and upright, as (mime, encoded bytes); `None` when
/// it already is (or cannot be decoded or encoded: then it is sent as it is).
fn fitted_for_description(bytes: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = image::ImageDecoder::dimensions(&decoder);
    let orientation = image::ImageDecoder::orientation(&mut decoder).ok();
    let upright = matches!(orientation, None | Some(image::metadata::Orientation::NoTransforms));
    let scale = describe_scale(width, height);
    if scale == 1.0 && upright {
        return None;
    }
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    if scale != 1.0 {
        let (w, h) = (picture.width() as f64 * scale, picture.height() as f64 * scale);
        picture = picture.resize_exact(
            w.round().max(1.0) as u32,
            h.round().max(1.0) as u32,
            image::imageops::FilterType::Lanczos3,
        );
    }
    let mut out = Vec::new();
    if picture.color().has_alpha() {
        picture.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        Some(("image/png", out))
    } else {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, DESCRIBE_JPEG_QUALITY);
        picture.to_rgb8().write_with_encoder(encoder).ok()?;
        Some(("image/jpeg", out))
    }
}

/// JPEG quality of a picture re-encoded for a description (fine detail matters more than size).
const DESCRIBE_JPEG_QUALITY: u8 = 95;

/// `bytes` scaled down to [`MAX_IMAGE_SIDE`] as (mime, encoded bytes); `None` when the picture is
/// small enough (only its header is read) or cannot be decoded or encoded.
fn scaled_down(bytes: &[u8]) -> Option<(&'static str, Vec<u8>)> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = image::ImageDecoder::dimensions(&decoder);
    if width.max(height) <= MAX_IMAGE_SIDE {
        return None;
    }
    let orientation = image::ImageDecoder::orientation(&mut decoder).ok();
    let mut picture = image::DynamicImage::from_decoder(decoder).ok()?;
    if let Some(orientation) = orientation {
        picture.apply_orientation(orientation);
    }
    let small = picture.resize(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE, image::imageops::FilterType::Triangle);
    let mut out = Vec::new();
    if small.color().has_alpha() {
        small.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
        Some(("image/png", out))
    } else {
        let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, SCALED_JPEG_QUALITY);
        small.to_rgb8().write_with_encoder(encoder).ok()?;
        Some(("image/jpeg", out))
    }
}

/// One message of a conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: Role,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<ImageAttachment>,
    /// Send the images before the text (Bonsai answered the framing question better so).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub images_first: bool,
}

impl ChatMessage {
    pub fn new(role: Role, content: impl Into<String>) -> Self {
        Self { role, content: content.into(), images: Vec::new(), images_first: false }
    }
    pub fn system(content: impl Into<String>) -> Self {
        Self::new(Role::System, content)
    }
    pub fn user(content: impl Into<String>) -> Self {
        Self::new(Role::User, content)
    }
    pub fn assistant(content: impl Into<String>) -> Self {
        Self::new(Role::Assistant, content)
    }
    pub fn with_images(mut self, images: Vec<ImageAttachment>) -> Self {
        self.images = images;
        self
    }
    /// The images go before the text.
    pub fn images_first(mut self) -> Self {
        self.images_first = true;
        self
    }

    /// The message as llama-server JSON (text, or text + image parts).
    pub fn to_json(&self) -> Value {
        if self.images.is_empty() {
            json!({ "role": self.role.as_str(), "content": self.content })
        } else {
            let text = json!({ "type": "text", "text": self.content });
            let images = self.images.iter().flat_map(ImageAttachment::parts);
            let parts: Vec<Value> = match self.images_first {
                true => images.chain(std::iter::once(text)).collect(),
                false => std::iter::once(text).chain(images).collect(),
            };
            json!({ "role": self.role.as_str(), "content": parts })
        }
    }
}

/// Body for `POST /v1/chat/completions`.
pub fn build_chat_body(messages: &[ChatMessage], params: &GenParams, stream: bool) -> Value {
    let mut body = json!({
        "messages": messages.iter().map(ChatMessage::to_json).collect::<Vec<_>>(),
        "stream": stream,
        "temperature": params.temperature,
        "top_p": params.top_p,
        "top_k": params.top_k,
        "min_p": params.min_p,
        "max_tokens": params.max_tokens,
        "chat_template_kwargs": params.chat_template_kwargs(),
    });
    if let Some(seed) = params.seed {
        body["seed"] = json!(seed);
    }
    if stream {
        body["stream_options"] = json!({ "include_usage": true });
    }
    body
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_off_disables_template_thinking() {
        let p = GenParams { thinking: ThinkingMode::Off, ..GenParams::prompt_writer() };
        assert_eq!(p.chat_template_kwargs(), json!({ "enable_thinking": false }));
    }

    #[test]
    fn thinking_high_maps_to_xhigh() {
        let p = GenParams { thinking: ThinkingMode::High, ..GenParams::chat() };
        assert_eq!(p.chat_template_kwargs()["reasoning_effort"], "xhigh");
    }

    #[test]
    fn body_has_images_as_parts() {
        let img = ImageAttachment { path: None, mime: "image/png".into(), base64: "AAAA".into(), caption: None };
        let msgs = vec![ChatMessage::system("s"), ChatMessage::user("u").with_images(vec![img])];
        let body = build_chat_body(&msgs, &GenParams::prompt_writer(), true);
        assert_eq!(body["messages"][1]["content"][1]["image_url"]["url"], "data:image/png;base64,AAAA");
        assert_eq!(body["stream_options"]["include_usage"], true);
        assert!(body.get("seed").is_none());
    }

    #[test]
    fn captions_go_before_their_picture_and_videos_are_input_video() {
        let img = ImageAttachment { path: None, mime: "image/jpeg".into(), base64: "AAAA".into(), caption: None };
        let video = ImageAttachment { mime: "video/mp4".into(), base64: "VVVV".into(), ..img.clone() };
        let msg =
            ChatMessage::user("ask").with_images(vec![video, img.with_caption("Frame 1 at 0.00 s:")]).images_first();
        let content = msg.to_json()["content"].clone();
        assert_eq!(content[0]["type"], "input_video");
        assert_eq!(content[0]["input_video"]["format"], "mp4");
        assert_eq!(content[0]["input_video"]["data"], "VVVV");
        assert_eq!(content[1]["text"], "Frame 1 at 0.00 s:");
        assert_eq!(content[2]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
        assert_eq!(content[3]["text"], "ask");
        assert_eq!(content.as_array().unwrap().len(), 4);
    }

    #[test]
    fn pictures_are_described_at_full_detail_within_the_range() {
        let dir = std::env::temp_dir().join(format!("bh3-gen-describe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let size = |img: &ImageAttachment| {
            let bytes = base64::engine::general_purpose::STANDARD.decode(&img.base64).expect("base64");
            image::GenericImageView::dimensions(&image::load_from_memory(&bytes).expect("decodes"))
        };
        // A 1024x1536 reference (1,536 tokens) goes at its own resolution, byte for byte.
        let usual = dir.join("usual.jpg");
        image::RgbImage::from_pixel(1024, 1536, image::Rgb([200, 120, 40])).save(&usual).expect("save");
        let img = ImageAttachment::for_description(&usual).expect("usual");
        assert_eq!(
            base64::engine::general_purpose::STANDARD.decode(&img.base64).unwrap(),
            std::fs::read(&usual).unwrap()
        );
        // The prompt-sending copy is still 1024 px.
        assert_eq!(size(&ImageAttachment::from_file(&usual).unwrap()), (683, MAX_IMAGE_SIDE));
        // A big photo is shrunk to the pixel budget, keeping its shape.
        let big = dir.join("big.jpg");
        image::RgbImage::from_pixel(4000, 3000, image::Rgb([10, 20, 30])).save(&big).expect("save");
        let (w, h) = size(&ImageAttachment::for_description(&big).expect("big"));
        assert!((w * h) as u64 <= DESCRIBE_MAX_PIXELS + 4000 && (w * h) as u64 > DESCRIBE_MAX_PIXELS - 8000, "{w}x{h}");
        assert!((w as f64 / h as f64 - 4.0 / 3.0).abs() < 0.01);
        // A small picture is enlarged to about 1,024 image tokens.
        let small = dir.join("small.png");
        image::RgbImage::from_pixel(400, 600, image::Rgb([1, 2, 3])).save(&small).expect("save");
        let (w, h) = size(&ImageAttachment::for_description(&small).expect("small"));
        assert!((w * h) as u64 >= DESCRIBE_MIN_PIXELS - 2000, "{w}x{h}");
        assert_eq!(describe_scale(1024, 1536), 1.0);
        const { assert!(DESCRIBE_MAX_TOKENS >= 3400) };
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn big_pictures_are_scaled_down_before_sending() {
        let dir = std::env::temp_dir().join(format!("bh3-gen-images-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let decoded = |img: &ImageAttachment| {
            let bytes = base64::engine::general_purpose::STANDARD.decode(&img.base64).expect("base64");
            image::load_from_memory(&bytes).expect("decodes")
        };
        // A big photo without transparency becomes a JPEG with its longest side at the limit.
        let wide = dir.join("wide.png");
        image::RgbImage::from_pixel(2000, 1000, image::Rgb([200, 120, 40])).save(&wide).expect("save");
        let img = ImageAttachment::from_file(&wide).expect("wide");
        assert_eq!(img.mime, "image/jpeg");
        assert_eq!(image::GenericImageView::dimensions(&decoded(&img)), (MAX_IMAGE_SIDE, 512));
        assert_eq!(img.path.as_deref(), Some(wide.as_path()));
        // Transparency is kept (PNG); a tall picture is limited by its height.
        let tall = dir.join("tall.png");
        image::RgbaImage::from_pixel(600, 3000, image::Rgba([0, 0, 0, 0])).save(&tall).expect("save");
        let img = ImageAttachment::from_file(&tall).expect("tall");
        assert_eq!(img.mime, "image/png");
        assert_eq!(image::GenericImageView::dimensions(&decoded(&img)), (205, MAX_IMAGE_SIDE));
        // Small pictures and files that do not decode go as they are.
        let small = dir.join("small.jpg");
        image::RgbImage::from_pixel(800, 600, image::Rgb([10, 20, 30])).save(&small).expect("save");
        let original = std::fs::read(&small).expect("read");
        let img = ImageAttachment::from_file(&small).expect("small");
        assert_eq!(
            (img.mime.as_str(), img.base64.clone()),
            ("image/jpeg", base64::engine::general_purpose::STANDARD.encode(original))
        );
        let broken = dir.join("broken.webp");
        std::fs::write(&broken, b"not a picture").expect("write");
        let img = ImageAttachment::from_file(&broken).expect("broken");
        assert_eq!((img.mime.as_str(), img.base64.as_str()), ("image/webp", "bm90IGEgcGljdHVyZQ=="));
        // Their cost in vision tokens, as sent: 1024x512 -> 32x16, 800x600 -> 25x19.
        assert_eq!(image_tokens(&wide), Some(512));
        assert_eq!(image_tokens(&small), Some(475));
        assert_eq!(image_tokens(&broken), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_modes() {
        assert_eq!("R2V".parse::<Mode>().unwrap(), Mode::R2v);
        let removed = "F2V".parse::<Mode>().unwrap_err().to_string();
        assert!(removed.contains("removed") && removed.contains("only r2v"), "{removed}");
        assert!("fl2va".parse::<Mode>().is_err());
        // Old saved files that say f2v still load, as r2v.
        assert_eq!(serde_json::from_str::<Mode>("\"f2v\"").unwrap(), Mode::R2v);
        assert_eq!(serde_json::to_string(&Mode::R2v).unwrap(), "\"r2v\"");
        assert_eq!("xhigh".parse::<ThinkingMode>().unwrap(), ThinkingMode::High);
        assert!("bogus".parse::<Mode>().is_err());
    }
}
