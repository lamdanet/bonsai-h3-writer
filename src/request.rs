//! Structured request builder: turns form fields into the plain-language request sent to Bonsai
//! (same shape as `assets/library/templates.txt`). Bonsai then writes the H3 prompt.
//!
//! Example (r2v):
//! ```text
//! Ref 1: a young woman, long black hair in a high bun, cream crochet one-piece swimsuit (person).
//! Ref 2: an empty sunlit cafe with tall windows (place). Use the place from Ref 2.
//! Outfit: a white linen sundress.
//! A young man with short dark hair, blue shirt (no photo) is also in the scene.
//! 6 s (real length 6.58 s), one take: she walks to the window table and sits down. Camera: the camera pushes in slowly. Style: film look: ...
//! She says "Good morning."
//! LoRA "Wind" trigger words, write each one word for word in the description: "hair blowing in the wind".
//! ```
//! Ref numbers are the list order (= the Load Image order in ComfyUI); roles never reorder them.

use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::Context;
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::gen::{ImageAttachment, Mode};
use crate::lengths;
use crate::lint::LintContext;
use crate::lora::{self, Lora};
use crate::video::{RefVideo, VideoFacts, VideoRole};

/// Most reference images an r2v prompt can use (`<Picture 1>`..`<Picture 9>`).
pub const MAX_R2V_REFS: usize = 9;
/// f2v uses a first frame and optionally a last frame.
pub const MAX_F2V_REFS: usize = 2;

/// Approximate prompt tokens one picture costs on Bonsai's vision input at most: pictures are
/// sent with their longest side at 1024 px or less ([`ImageAttachment::from_file`] scales big ones
/// down, also on CUDA where llama-server does not cap them), about one token per 32x32 px.
pub const IMAGE_TOKENS: usize = 1_100;
/// Approximate seconds one such picture adds on the RTX 4060 laptop.
pub const IMAGE_SECONDS: usize = 18;

/// Template blanks still in a request: anything in angle brackets (`<person 1, look, clothes>`,
/// `<...>`, `<10>`) that is not an H3 label (`<Subject 1>`, `<Picture 2>`, `<Video 1>`) or tag
/// (`<d>`, `<scenetrans>`, `<cutoff>`). LoRA lines are left out (their hints say `<action>`).
/// Sent as they are, Bonsai fills them in with a scene of its own (two people on a city street
/// instead of the woman and the video of the form).
pub fn template_blanks(text: &str) -> Vec<String> {
    static RE: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    let Some(re) = RE.get_or_init(|| regex::Regex::new(r"<[^<>\n]{1,80}>").ok()).as_ref() else {
        return Vec::new();
    };
    static OK: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    let ok =
        OK.get_or_init(|| regex::Regex::new(r"(?i)^</?(?:(?:subject|picture|video) \d+|d|scenetrans|cutoff)>$").ok());
    let mut out: Vec<String> = Vec::new();
    for line in text.lines().filter(|l| !l.trim_start().to_ascii_lowercase().starts_with("lora")) {
        for m in re.find_iter(line) {
            let blank = m.as_str();
            if !ok.as_ref().is_some_and(|ok| ok.is_match(blank)) && !out.iter().any(|b| b == blank) {
                out.push(blank.to_string());
            }
        }
    }
    out
}

/// "The request still has template blanks: <a>, <b> - fill them in ..." for `template_blanks`.
pub fn blanks_message(blanks: &[String]) -> String {
    let shown: Vec<&str> = blanks.iter().take(3).map(String::as_str).collect();
    let more = if blanks.len() > 3 { format!(" and {} more", blanks.len() - 3) } else { String::new() };
    format!(
        "The request still has template blanks: {}{more} - fill them in (Bonsai would make up a scene for them)",
        shown.join(", ")
    )
}

/// Start of the request line that lists the pictures sent along (see [`RequestSpec::attached_line`]).
pub const ATTACHED_PREFIX: &str = "Attached pictures, in this order:";

/// Most pictures a mode can use ([`MAX_R2V_REFS`] / [`MAX_F2V_REFS`]).
pub fn max_refs(mode: Mode) -> usize {
    match mode {
        Mode::R2v => MAX_R2V_REFS,
        Mode::F2v => MAX_F2V_REFS,
    }
}

/// What a reference picture provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefRole {
    /// A person's look (face, hair, figure, outfit).
    #[default]
    Person,
    /// Another photo of the same person (another angle / outfit).
    SamePerson,
    /// Only the face and identity of the person in the picture.
    Face,
    /// Only the hairstyle.
    Hair,
    /// Only the body: build and proportions.
    Body,
    /// Only the pose: how the body is placed, not who it is.
    Pose,
    /// A place / environment.
    Place,
    /// A person and the place they are in.
    PersonAndPlace,
    /// An outfit or clothing item to put on someone.
    Outfit,
    /// An object / prop.
    Prop,
    /// Only the look: colours, light, grain, style.
    Style,
    /// The exact first frame (r2v: First-frame pin ON; f2v: Picture 1).
    FirstFrame,
    /// The exact last frame (f2v: Picture 2).
    LastFrame,
    /// A keyframe of a later shot (r2v).
    Keyframe,
    /// A storyboard / shot plan (r2v).
    Storyboard,
    /// A still of one shot of a motion video ([`crate::video::VideoRole::Motion`]): framing, camera
    /// and movement, not the person's looks. Not a picture role ([`RefRole::video_roles`]).
    VideoMotion,
    /// A still of one shot of a video to recreate: framing, camera, action and place.
    VideoShot,
    /// A still of one shot of a camera reference video: framing and camera move only.
    VideoCamera,
}

impl RefRole {
    /// Every role, in UI order.
    pub fn all() -> &'static [RefRole] {
        &[
            RefRole::Person,
            RefRole::SamePerson,
            RefRole::Face,
            RefRole::Hair,
            RefRole::Body,
            RefRole::Pose,
            RefRole::Place,
            RefRole::PersonAndPlace,
            RefRole::Outfit,
            RefRole::Prop,
            RefRole::Style,
            RefRole::FirstFrame,
            RefRole::LastFrame,
            RefRole::Keyframe,
            RefRole::Storyboard,
        ]
    }
    /// The roles of a reference video's shot stills (never a picture's role).
    pub fn video_roles() -> &'static [RefRole] {
        &[RefRole::VideoMotion, RefRole::VideoShot, RefRole::VideoCamera]
    }
    /// UI label, e.g. "Person", "Same person (other photo)".
    pub fn label(&self) -> &'static str {
        match self {
            RefRole::Person => "Person",
            RefRole::SamePerson => "Same person (other photo)",
            RefRole::Face => "Face / identity only",
            RefRole::Hair => "Hair only",
            RefRole::Body => "Body / figure only",
            RefRole::Pose => "Pose only",
            RefRole::Place => "Place / background",
            RefRole::PersonAndPlace => "Person + place",
            RefRole::Outfit => "Outfit",
            RefRole::Prop => "Object / prop",
            RefRole::Style => "Style / look only",
            RefRole::FirstFrame => "Exact first frame",
            RefRole::LastFrame => "Exact last frame",
            RefRole::Keyframe => "Keyframe of a shot",
            RefRole::Storyboard => "Storyboard",
            RefRole::VideoMotion => "Video shot: movement and camera",
            RefRole::VideoShot => "Video shot: action, camera and place",
            RefRole::VideoCamera => "Video shot: camera only",
        }
    }
    /// Short id for the command line and file names, e.g. `person`, `first-frame`.
    pub fn id(&self) -> &'static str {
        match self {
            RefRole::Person => "person",
            RefRole::SamePerson => "same-person",
            RefRole::Face => "face",
            RefRole::Hair => "hair",
            RefRole::Body => "body",
            RefRole::Pose => "pose",
            RefRole::Place => "place",
            RefRole::PersonAndPlace => "person-and-place",
            RefRole::Outfit => "outfit",
            RefRole::Prop => "prop",
            RefRole::Style => "style",
            RefRole::FirstFrame => "first-frame",
            RefRole::LastFrame => "last-frame",
            RefRole::Keyframe => "keyframe",
            RefRole::Storyboard => "storyboard",
            RefRole::VideoMotion => "video-motion",
            RefRole::VideoShot => "video-shot",
            RefRole::VideoCamera => "video-camera",
        }
    }
    /// Roles that make sense in a mode (f2v: FirstFrame, LastFrame only; video shot roles never).
    pub fn allowed_in(&self, mode: Mode) -> bool {
        if RefRole::video_roles().contains(self) {
            return false;
        }
        match mode {
            Mode::F2v => matches!(self, RefRole::FirstFrame | RefRole::LastFrame),
            Mode::R2v => !matches!(self, RefRole::LastFrame),
        }
    }
}

impl std::fmt::Display for RefRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

impl std::str::FromStr for RefRole {
    type Err = anyhow::Error;
    /// [`RefRole::id`] (also with `_` or spaces) and a few plain words: `background`, `object`,
    /// `look`, `first`, `last`.
    fn from_str(s: &str) -> anyhow::Result<Self> {
        let key = s.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        if let Some(role) = RefRole::all().iter().chain(RefRole::video_roles()).find(|r| r.id() == key) {
            return Ok(*role);
        }
        match key.as_str() {
            "background" | "place-background" | "environment" => Ok(RefRole::Place),
            "person-place" => Ok(RefRole::PersonAndPlace),
            "clothes" | "clothing" => Ok(RefRole::Outfit),
            "identity" => Ok(RefRole::Face),
            "figure" => Ok(RefRole::Body),
            "object" => Ok(RefRole::Prop),
            "look" | "style-only" => Ok(RefRole::Style),
            "first" | "first-frame-pin" | "frame" => Ok(RefRole::FirstFrame),
            "last" => Ok(RefRole::LastFrame),
            _ => {
                let ids: Vec<&str> = RefRole::all().iter().map(RefRole::id).collect();
                anyhow::bail!("unknown role '{}' (use {})", s.trim(), ids.join(", "))
            }
        }
    }
}

/// One reference picture.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RefImage {
    pub role: RefRole,
    /// What the picture shows, in words (sent to Bonsai).
    pub description: String,
    /// Optional file (thumbnail in the UI; sent to Bonsai only when `send_image`).
    pub image_path: Option<PathBuf>,
    /// Send the pixels to Bonsai's vision input (~1,100 tokens and ~18 s each).
    pub send_image: bool,
    /// The description Bonsai wrote for the picture ([`crate::describe`]). While `description`
    /// still is this text, it counts as Bonsai's and a new description may replace it; once the
    /// user edits it, it is the user's and is never overwritten.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_description: Option<String>,
    /// How Bonsai looks at the picture when it describes it: thinking and temperature (default:
    /// off, 0.2).
    #[serde(default, skip_serializing_if = "crate::describe::Look::is_default")]
    pub describe_look: crate::describe::Look,
}

impl RefImage {
    /// `description` is Bonsai's untouched text.
    pub fn description_is_auto(&self) -> bool {
        let text = self.description.trim();
        !text.is_empty() && self.auto_description.as_deref().is_some_and(|auto| auto.trim() == text)
    }

    /// Bonsai may write the description without asking: it is empty or still Bonsai's own text.
    pub fn may_auto_describe(&self) -> bool {
        self.description.trim().is_empty() || self.description_is_auto()
    }
}

/// Look of the clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StylePreset {
    /// Film look: 35mm, soft grain, warm grade, shallow depth of field.
    #[default]
    Film35mm,
    Natural,
    Documentary,
    Commercial,
    Noir,
    Anime,
    /// Use `style_custom`.
    Custom,
}

impl StylePreset {
    /// Every preset, in UI order.
    pub fn all() -> &'static [StylePreset] {
        &[
            StylePreset::Film35mm,
            StylePreset::Natural,
            StylePreset::Documentary,
            StylePreset::Commercial,
            StylePreset::Noir,
            StylePreset::Anime,
            StylePreset::Custom,
        ]
    }
    /// UI label.
    pub fn label(&self) -> &'static str {
        match self {
            StylePreset::Film35mm => "Film (35mm)",
            StylePreset::Natural => "Natural",
            StylePreset::Documentary => "Documentary",
            StylePreset::Commercial => "Commercial",
            StylePreset::Noir => "Noir",
            StylePreset::Anime => "Anime",
            StylePreset::Custom => "Custom",
        }
    }
    /// Words used in the request ("film look: 35mm, soft grain, warm grade, shallow depth of field").
    pub fn words(&self) -> &'static str {
        match self {
            StylePreset::Film35mm => "film look: 35mm anamorphic, soft grain, warm grade, shallow depth of field",
            StylePreset::Natural => "natural live-action look, soft daylight, true colours",
            StylePreset::Documentary => "handheld documentary look, available light, natural colours",
            StylePreset::Commercial => "glossy commercial look, bright clean light, crisp detail",
            StylePreset::Noir => "black-and-white film noir look, hard light, deep shadows",
            StylePreset::Anime => "2D anime look, clean line art, cel shading",
            StylePreset::Custom => "",
        }
    }
}

/// Camera preference.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CameraPreset {
    /// Let Bonsai choose.
    #[default]
    Auto,
    Static,
    PushIn,
    PullOut,
    Tracking,
    Arc,
    Handheld,
    /// Very close side view from the bust up.
    CloseSideView,
    /// Use `camera_custom`.
    Custom,
}

impl CameraPreset {
    /// Every preset, in UI order.
    pub fn all() -> &'static [CameraPreset] {
        &[
            CameraPreset::Auto,
            CameraPreset::Static,
            CameraPreset::PushIn,
            CameraPreset::PullOut,
            CameraPreset::Tracking,
            CameraPreset::Arc,
            CameraPreset::Handheld,
            CameraPreset::CloseSideView,
            CameraPreset::Custom,
        ]
    }
    /// UI label.
    pub fn label(&self) -> &'static str {
        match self {
            CameraPreset::Auto => "Auto",
            CameraPreset::Static => "Static",
            CameraPreset::PushIn => "Push in",
            CameraPreset::PullOut => "Pull out",
            CameraPreset::Tracking => "Tracking",
            CameraPreset::Arc => "Arc around",
            CameraPreset::Handheld => "Handheld",
            CameraPreset::CloseSideView => "Close side view (bust up)",
            CameraPreset::Custom => "Custom",
        }
    }
    /// Words used in the request, empty for Auto/Custom.
    pub fn words(&self) -> &'static str {
        match self {
            CameraPreset::Auto | CameraPreset::Custom => "",
            CameraPreset::Static => "static shot",
            CameraPreset::PushIn => "the camera pushes in slowly",
            CameraPreset::PullOut => "the camera pulls out slowly",
            CameraPreset::Tracking => "tracking shot that follows them",
            CameraPreset::Arc => "the camera arcs slowly around them",
            CameraPreset::Handheld => "handheld camera with a slight natural drift",
            CameraPreset::CloseSideView => "very close side view from the bust up, shallow depth of field",
        }
    }
}

/// A line of dialogue (exact words are kept).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DialogueLine {
    /// Who speaks, e.g. "she", "the man", "Ref 1".
    pub speaker: String,
    pub words: String,
}

/// Everything the request form holds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RequestSpec {
    pub mode: Mode,
    pub refs: Vec<RefImage>,
    /// Requested seconds (see [`crate::lengths`]).
    pub duration_s: u32,
    /// 0 = one continuous take.
    pub cuts: u32,
    /// What happens (one continuous action per shot works best).
    pub action: String,
    /// Where it happens / light / time of day (when no picture gives the place).
    pub place: String,
    /// Outfit to use (empty = keep the pictures' outfit).
    pub outfit: String,
    pub style: StylePreset,
    pub style_custom: String,
    pub camera: CameraPreset,
    pub camera_custom: String,
    pub dialogue: Vec<DialogueLine>,
    /// People without a picture ("a young man with short dark hair, blue shirt").
    pub extra_people: String,
    /// Anything else for Bonsai.
    pub notes: String,
    /// r2v: Ref 1 is pinned as the first frame in ComfyUI (First-frame pin ON).
    pub first_frame_pinned: bool,
    /// LoRAs used with H3 (a copy of the saved ones, so History keeps their triggers): their
    /// trigger words are asked for word for word and checked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub loras: Vec<Lora>,
    /// r2v: the reference video (`<Video 1>`) and its shots ([`crate::video`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<RefVideo>,
}

impl Default for RequestSpec {
    fn default() -> Self {
        Self {
            mode: Mode::R2v,
            refs: vec![RefImage::default()],
            duration_s: 6,
            cuts: 0,
            action: String::new(),
            place: String::new(),
            outfit: String::new(),
            style: StylePreset::Film35mm,
            style_custom: String::new(),
            camera: CameraPreset::Auto,
            camera_custom: String::new(),
            dialogue: Vec::new(),
            extra_people: String::new(),
            notes: String::new(),
            first_frame_pinned: false,
            loras: Vec::new(),
            video: None,
        }
    }
}

impl RequestSpec {
    /// The request text for Bonsai, e.g. (r2v):
    /// ```text
    /// Ref 1: <description> (person).
    /// Ref 2: <description> (place). Use the place from Ref 2.
    /// Outfit: <outfit>.
    /// A young man ... (no photo) ...
    /// 6 s (real length 6.58 s), one take: <action>. Camera: <...>. Style: <...>.
    /// She says "<words>".
    /// LoRA "<name>" trigger words, write each one word for word in the description: "<trigger>".
    /// <notes>
    /// ```
    /// f2v uses `Picture 1:` / `Picture 2:` wording. With cuts: "6 s (real length 6.58 s), 2 cuts: ...".
    /// First frame pinned (r2v): "Ref 1 is the first frame: ...". A reference video (r2v) adds
    /// its role line and its shots with their cut times (`video_lines`), and the cuts follow it:
    /// "11 s (real length 11.54 s), 5 cuts as in Video 1: ...".
    pub fn build_text(&self) -> String {
        let refs = self.used_refs();
        let mut lines: Vec<String> = refs.iter().enumerate().map(|(i, r)| self.ref_line(i, r)).collect();
        let attached: Vec<String> = refs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.send_image && r.image_path.is_some())
            .map(|(i, _)| self.ref_name(i))
            .collect();
        lines.extend(Self::attached_line(&attached));
        lines.extend(self.video_lines());
        let outfit = clean(&self.outfit);
        if !outfit.is_empty() {
            lines.push(outfit_sentence(outfit));
        }
        let extra = clean(&self.extra_people);
        if !extra.is_empty() {
            lines.push(extra_people_sentence(extra));
        }
        let place = clean(&self.place);
        if !place.is_empty() {
            lines.push(format!("Place: {place}."));
        }
        lines.push(self.shot_line());
        lines.extend(self.length_line());
        lines.extend(self.dialogue_lines());
        lines.extend(self.loras_in_use().iter().filter_map(lora::request_line));
        lines.extend(crate::video::lora_plan_line(&self.lora_shot_plan()));
        let notes = self.notes.trim();
        if !notes.is_empty() {
            lines.push(notes.to_string());
        }
        lines.join("\n")
    }

    /// The `Attached pictures, in this order: Ref 1, Ref 2.` line for the pictures `names`
    /// (`None` without pictures).
    pub fn attached_line(names: &[String]) -> Option<String> {
        (!names.is_empty()).then(|| format!("{ATTACHED_PREFIX} {}.", names.join(", ")))
    }

    /// Problems worth showing before sending (too many refs for the mode, f2v without a first frame,
    /// empty action, more cuts than the length allows, FirstFrame role not on Ref 1, ...).
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        let max = max_refs(self.mode);
        if self.refs.len() > max {
            out.push(match self.mode {
                Mode::R2v => format!(
                    "r2v uses at most {MAX_R2V_REFS} reference pictures (Ref 1 to Ref 9): the {} after Ref 9 are left out",
                    self.refs.len() - max
                ),
                Mode::F2v => format!(
                    "f2v uses only a first frame and an optional last frame: the {} picture(s) after Picture 2 are left out",
                    self.refs.len() - max
                ),
            });
        }
        match self.mode {
            Mode::F2v => self.f2v_role_warnings(&mut out),
            Mode::R2v => self.r2v_role_warnings(&mut out),
        }
        for (i, r) in self.used_refs().iter().enumerate() {
            let name = self.ref_name(i);
            if r.description.trim().is_empty() && !r.send_image {
                out.push(format!(
                    "{name} has no description: describe the picture in words or let Bonsai describe it once \
                     (\"Describe with Bonsai\", `bh3 describe`), or turn on \"send to Bonsai\""
                ));
            }
            if r.send_image && r.image_path.is_none() {
                out.push(format!("{name}: \"send to Bonsai\" is on but no image file is chosen"));
            }
        }
        for l in &self.loras {
            if l.clean_triggers().is_empty() && !l.needs_no_triggers {
                out.push(format!(
                    "The LoRA \"{}\" has no trigger words: add them (the prompt must hold them word for word)",
                    l.label()
                ));
            }
        }
        let video_shots = self.used_video().is_some_and(|v| !v.shots.is_empty());
        let video_gives_action = video_shots && self.used_video().is_some_and(|v| v.role.gives_action());
        if self.action.trim().is_empty() && !video_gives_action {
            out.push(
                "The action is empty: describe what happens (one continuous action per shot works best)".to_string(),
            );
        }
        if self.duration_s == 0 {
            out.push("The duration is 0 s: pick a length (3 s for tests, 6-15 s for finals)".to_string());
        }
        self.video_warnings(&mut out);
        let max_cuts = lengths::suggested_max_cuts(self.duration_s as f32);
        if self.cuts > max_cuts && !video_shots {
            out.push(format!(
                "{} cuts in {} s is a lot: about one cut per 3 s works best (up to {max_cuts} here)",
                self.cuts, self.duration_s
            ));
        }
        let sent = self.sent_image_count();
        if sent > 0 {
            out.push(format!(
                "{sent} picture(s) sent to Bonsai: each costs ~{} tokens and ~{IMAGE_SECONDS} s (~{} tokens in total); \
                 describing them in words is cheaper",
                thousands(IMAGE_TOKENS),
                thousands(sent * IMAGE_TOKENS)
            ));
        }
        out
    }

    /// Lint context matching this request.
    pub fn lint_context(&self) -> LintContext {
        LintContext {
            mode: self.mode,
            duration_s: (self.duration_s > 0).then_some(self.duration_s as f32),
            ref_count: Some(self.used_refs().len()),
            first_frame_pinned: (self.mode == Mode::R2v).then_some(self.first_frame_pinned),
            has_last_frame: (self.mode == Mode::F2v).then(|| self.has_last_frame()),
            lora_triggers: lora::triggers_of(&self.loras_in_use()),
            video: self.used_video().map(|v| VideoFacts {
                role: v.role,
                shot_starts: v.shots_within(self.real_length()).iter().map(|s| s.start_s).collect(),
            }),
        }
    }

    /// Images to send to Bonsai's vision input (refs with `send_image` and a path).
    pub fn images(&self) -> anyhow::Result<Vec<ImageAttachment>> {
        let mut out = Vec::new();
        for (i, r) in self.used_refs().iter().enumerate() {
            let (true, Some(path)) = (r.send_image, r.image_path.as_ref()) else { continue };
            let image = ImageAttachment::from_file(path)
                .with_context(|| format!("loading the picture of {} ({})", self.ref_name(i), path.display()))?;
            out.push(image);
        }
        Ok(out)
    }

    /// [`Self::images`] for a follow-up, one picture at a time: the pictures that can still be
    /// read with their names (`Ref 1`), and the names of those that cannot (moved or deleted).
    pub fn readable_images(&self) -> (Vec<(String, ImageAttachment)>, Vec<String>) {
        let (mut read, mut missing) = (Vec::new(), Vec::new());
        for (i, r) in self.used_refs().iter().enumerate() {
            let (true, Some(path)) = (r.send_image, r.image_path.as_ref()) else { continue };
            match ImageAttachment::from_file(path) {
                Ok(image) => read.push((self.ref_name(i), image)),
                Err(_) => missing.push(self.ref_name(i)),
            }
        }
        (read, missing)
    }

    /// f2v with a LastFrame ref (FL2VA).
    pub fn has_last_frame(&self) -> bool {
        self.mode == Mode::F2v && self.refs.iter().any(|r| r.role == RefRole::LastFrame)
    }

    /// Short title for history lists (first words of the action, else of Ref 1).
    pub fn title(&self) -> String {
        const TITLE_WORDS: usize = 6;
        let ref1 = self.refs.first().map_or("", |r| r.description.as_str());
        let shot1 = self.used_video().and_then(|v| v.shots.first()).map_or("", |s| s.description.as_str());
        let Some(source) = [self.action.as_str(), ref1, shot1].into_iter().find(|s| !s.trim().is_empty()) else {
            return match self.used_video().filter(|v| v.path.is_some()) {
                Some(v) => format!("Video: {}", v.file_name()),
                None => "Untitled".to_string(),
            };
        };
        let words: Vec<&str> = source.split_whitespace().take(TITLE_WORDS).collect();
        let joined = words.join(" ");
        let title = capitalize(joined.trim_end_matches([',', '.', ';', ':', '!', '?', '-']));
        if title.is_empty() {
            "Untitled".to_string()
        } else {
            title
        }
    }

    /// Pictures sent to Bonsai's vision input (`send_image` with a file).
    pub fn sent_image_count(&self) -> usize {
        self.used_refs().iter().filter(|r| r.send_image && r.image_path.is_some()).count()
    }

    /// The refs the mode can use (the first 9 in r2v, the first 2 in f2v).
    fn used_refs(&self) -> &[RefImage] {
        &self.refs[..self.refs.len().min(max_refs(self.mode))]
    }

    /// The reference video, when the mode can use it (r2v only).
    pub fn used_video(&self) -> Option<&RefVideo> {
        self.video.as_ref().filter(|_| self.mode == Mode::R2v)
    }

    /// The real H3 length of the clip (unlimited when no duration is set).
    fn real_length(&self) -> f32 {
        match self.duration_s {
            0 => f32::INFINITY,
            d => lengths::real_seconds(d as f32),
        }
    }

    /// One LoRA trigger per shot of the reference video, the one that fits the shot's movement
    /// ([`crate::lora_words::shot_plan`]); empty without a video, shots or usable triggers.
    pub fn lora_shot_plan(&self) -> Vec<String> {
        let Some(v) = self.used_video() else { return Vec::new() };
        let shots: Vec<&str> = v.shots_within(self.real_length()).iter().map(|s| s.description.as_str()).collect();
        if shots.len() < 2 {
            return Vec::new();
        }
        crate::lora_words::shot_plan(&self.loras, &shots).into_iter().flatten().collect()
    }

    /// The LoRAs as they go into this prompt, each with only the triggers that fit: those of the
    /// shot plan with a reference video ([`Self::lora_shot_plan`]), else the phrase that fits the
    /// action best and its keywords ([`crate::lora_words::chosen`]). A LoRA with many triggers so
    /// does not force all of them in; one that needs none or has no usable trigger is left out.
    pub fn loras_in_use(&self) -> Vec<Lora> {
        let plan = self.lora_shot_plan();
        self.loras
            .iter()
            .filter(|l| !l.needs_no_triggers)
            .filter_map(|l| {
                let own = l.clean_triggers();
                let mut triggers: Vec<String> = Vec::new();
                for t in plan.iter().filter(|t| own.contains(t)) {
                    if !triggers.contains(t) {
                        triggers.push(t.clone());
                    }
                }
                if triggers.is_empty() {
                    triggers = crate::lora_words::chosen(l, &self.action);
                }
                // A hint that quotes a phrase not chosen here would bring it back (Bonsai wrote
                // "bounce up and down" from Breastplay's hint and left Slop's phrase out).
                let unused = own.iter().filter(|t| !triggers.contains(t)).any(|t| l.hint.contains(t.as_str()));
                let hint = if unused { String::new() } else { l.hint.clone() };
                (!triggers.is_empty()).then(|| Lora { triggers, hint, ..l.clone() })
            })
            .collect()
    }

    /// The reference video's request lines ([`RefVideo::request_lines`]) for this clip's length.
    fn video_lines(&self) -> Vec<String> {
        self.used_video().map_or_else(Vec::new, |v| v.request_lines(self.real_length()))
    }

    /// What is missing or does not fit about the reference video.
    fn video_warnings(&self, out: &mut Vec<String>) {
        let Some(v) = self.video.as_ref() else { return };
        if self.mode == Mode::F2v {
            out.push("f2v cannot use a reference video: switch to r2v (the video is left out)".to_string());
            return;
        }
        if v.shots.is_empty() {
            out.push(match v.path {
                None => "Video 1 has no file and no shots: pick the video, then Find shots".to_string(),
                Some(_) => "Video 1 has no shots yet: Find shots (ffmpeg finds the cuts) or add them".to_string(),
            });
        }
        let real = self.real_length();
        let within = v.shots_within(real);
        for (i, shot) in within.iter().enumerate() {
            if shot.description.trim().is_empty() {
                out.push(format!("Video 1 shot {} has no description: describe it with Bonsai or in words", i + 1));
            }
        }
        let left_out = v.shots.len() - within.len();
        if left_out > 0 {
            let fits = v.length_s.map(crate::video::suggested_duration);
            out.push(format!(
                "{left_out} shot(s) of Video 1 start after the clip ends at {real:.2} s and are left out{}",
                fits.map_or(String::new(), |d| format!(": {d} s fits the whole video"))
            ));
        }
        if let (Some(length), true) = (v.length_s, real.is_finite()) {
            if real > length + 0.1 {
                out.push(format!(
                    "The clip (real {real:.2} s) is longer than Video 1 ({length:.2} s): {} s fits it",
                    crate::video::suggested_duration(length)
                ));
            }
        }
        if v.role == VideoRole::Recreate && v.person.trim().is_empty() {
            out.push("Video 1: describe the person to recreate (Describe with Bonsai, or in words)".to_string());
        }
        let person_picture = self
            .used_refs()
            .iter()
            .any(|r| matches!(r.role, RefRole::Person | RefRole::PersonAndPlace | RefRole::Face | RefRole::FirstFrame));
        if v.role == VideoRole::Motion && !person_picture {
            out.push(
                "Motion from another person: add a picture of the new person (Ref 1, role Person) - the person in \
                 the video never appears"
                    .to_string(),
            );
        }
    }

    /// `Ref N` (r2v) / `Picture N` (f2v) for the ref at `index`.
    fn ref_name(&self, index: usize) -> String {
        match self.mode {
            Mode::R2v => format!("Ref {}", index + 1),
            Mode::F2v => format!("Picture {}", index + 1),
        }
    }

    fn ref_line(&self, index: usize, r: &RefImage) -> String {
        let n = index + 1;
        let desc = match clean(&r.description) {
            "" if r.send_image => "(see the picture)",
            d => d,
        };
        match self.mode {
            Mode::F2v => {
                // Picture 1 is always the first frame; Picture 2 is the last frame when marked so.
                let role = match r.role {
                    _ if index == 0 => "first frame".to_string(),
                    RefRole::LastFrame => "last frame".to_string(),
                    RefRole::FirstFrame => "first frame".to_string(),
                    other => other.label().to_ascii_lowercase(),
                };
                join_ref(&format!("Picture {n}"), desc, &role)
            }
            Mode::R2v if index == 0 && self.first_frame_pinned => {
                if desc.is_empty() {
                    "Ref 1 is the first frame.".to_string()
                } else {
                    format!("Ref 1 is the first frame: {desc}.")
                }
            }
            Mode::R2v => {
                // A picture that is no frame gives the look, not the photo's pose.
                let desc = match r.role {
                    RefRole::FirstFrame | RefRole::LastFrame | RefRole::Keyframe | RefRole::Pose => desc,
                    _ => clean(crate::describe::without_pose(desc)),
                };
                let (role, extra) = match r.role {
                    RefRole::Person => ("person".to_string(), None),
                    RefRole::SamePerson => (self.same_person_words(index), None),
                    RefRole::Face => {
                        ("face".to_string(), Some(format!("Use only the face and identity from Ref {n}.")))
                    }
                    RefRole::Hair => ("hair".to_string(), Some(format!("Use only the hairstyle from Ref {n}."))),
                    RefRole::Body => ("body".to_string(), Some(format!("Use only the build from Ref {n}."))),
                    RefRole::Pose => {
                        ("pose".to_string(), Some(format!("Copy only the pose of Ref {n}, not the person in it.")))
                    }
                    RefRole::Place => ("place".to_string(), Some(format!("Use the place from Ref {n}."))),
                    RefRole::PersonAndPlace => {
                        ("person and place".to_string(), Some(format!("Use the place from Ref {n}.")))
                    }
                    RefRole::Outfit => ("outfit".to_string(), Some(format!("Use the outfit from Ref {n}."))),
                    RefRole::Prop => ("object".to_string(), None),
                    RefRole::Style => ("style only".to_string(), Some(format!("Only copy the look of Ref {n}."))),
                    RefRole::FirstFrame => ("first frame".to_string(), None),
                    RefRole::LastFrame => ("last frame".to_string(), None),
                    RefRole::Keyframe => ("keyframe of a later shot".to_string(), None),
                    RefRole::Storyboard => {
                        ("storyboard".to_string(), Some("Follow its shot order and framing.".to_string()))
                    }
                    RefRole::VideoMotion | RefRole::VideoShot | RefRole::VideoCamera => {
                        ("a frame of the reference video".to_string(), None)
                    }
                };
                let mut line = join_ref(&format!("Ref {n}"), desc, &role);
                if let Some(extra) = extra {
                    line.push(' ');
                    line.push_str(&extra);
                }
                line
            }
        }
    }

    /// "same person as Ref K, another photo" (K = the nearest earlier person picture).
    fn same_person_words(&self, index: usize) -> String {
        let earlier = self.refs[..index].iter().enumerate().rev().find(|(i, r)| {
            matches!(r.role, RefRole::Person | RefRole::PersonAndPlace | RefRole::FirstFrame)
                || (*i == 0 && self.first_frame_pinned)
        });
        match earlier {
            Some((i, _)) => format!("same person as Ref {}, another photo", i + 1),
            None => "the same person, another photo".to_string(),
        }
    }

    /// "6 s (real length 6.58 s), one take: <action>. Camera: <...>. Style: <...>." The real length
    /// is spelled out, so Bonsai never has to work it out (the FL2VA line and the shot times need it).
    fn shot_line(&self) -> String {
        let video_shots = self.used_video().map_or(0, |v| v.shots_within(self.real_length()).len());
        let take = match (self.cuts, self.mode, video_shots) {
            (_, _, 1) => "one take as in Video 1".to_string(),
            (_, _, 2) => "1 cut as in Video 1".to_string(),
            (_, _, n) if n > 2 => format!("{} cuts as in Video 1", n - 1),
            (0, Mode::R2v, _) => "one take".to_string(),
            (0, Mode::F2v, _) => "one shot".to_string(),
            (1, _, _) => "1 cut".to_string(),
            (n, _, _) => format!("{n} cuts"),
        };
        let length = match self.duration_s {
            0 => "0 s".to_string(),
            d => format!("{d} s (real length {} s)", lengths::format_real(d as f32)),
        };
        let action = clean(&self.action);
        let mut line = if action.is_empty() {
            format!("{length}, {take}.")
        } else {
            format!("{length}, {take}: {}", sentence(action))
        };
        let camera = match self.camera {
            CameraPreset::Custom => clean(&self.camera_custom),
            preset => preset.words(),
        };
        if !camera.is_empty() {
            line.push_str(&format!(" Camera: {}", sentence(camera)));
        }
        let style = match self.style {
            StylePreset::Custom => clean(&self.style_custom),
            preset => preset.words(),
        };
        if !style.is_empty() {
            line.push_str(&format!(" Style: {}", sentence(style)));
        }
        line
    }

    /// r2v without a reference video: "Length: detailed_description about 160 words per shot,
    /// about 480 in all." A word budget in numbers holds Bonsai to the guide's 350-500 words, which
    /// the system prompt's rule alone did not (picture prompts of 597-887 words, 2026-11-16); a
    /// reference video's lines carry their own budget.
    fn length_line(&self) -> Option<String> {
        if self.mode != Mode::R2v || self.used_video().is_some() {
            return None;
        }
        let shots = self.cuts as usize + 1;
        let words = crate::video_prompt::words_per_shot(shots);
        Some(match shots {
            1 => format!("Length: detailed_description about {words} words."),
            n => format!("Length: detailed_description about {words} words per shot, about {} in all.", words * n),
        })
    }

    /// `She says "..."`, then `He answers "..."` (exact words kept, Bonsai adds the ids and `<d>` tags).
    fn dialogue_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut previous: Option<String> = None;
        for d in &self.dialogue {
            let words = d.words.trim().replace('"', "'");
            if words.is_empty() {
                continue;
            }
            let words = if words.ends_with(['.', '!', '?', '…']) { words } else { format!("{words}.") };
            let speaker = match d.speaker.trim() {
                "" => "Someone".to_string(),
                s => capitalize(s),
            };
            let verb = match &previous {
                None => "says",
                Some(p) if p.eq_ignore_ascii_case(&speaker) => "adds",
                Some(_) => "answers",
            };
            out.push(format!("{speaker} {verb} \"{words}\""));
            previous = Some(speaker);
        }
        out
    }

    fn f2v_role_warnings(&self, out: &mut Vec<String>) {
        match self.refs.first() {
            None => out.push("f2v needs Picture 1: add the exact first frame".to_string()),
            Some(r) if r.role != RefRole::FirstFrame => out.push(
                "f2v: Picture 1 must be the exact first frame (set its role to \"Exact first frame\")".to_string(),
            ),
            Some(_) => {}
        }
        for (i, r) in self.refs.iter().enumerate() {
            if r.role == RefRole::LastFrame && i != 1 {
                out.push(format!("Picture {}: the exact last frame must be Picture 2", i + 1));
            }
        }
        if let Some(r) = self.refs.get(1) {
            if r.role != RefRole::LastFrame {
                out.push("f2v: Picture 2 is the last frame (set its role to \"Exact last frame\")".to_string());
            }
        }
    }

    fn r2v_role_warnings(&self, out: &mut Vec<String>) {
        if self.refs.is_empty() && self.video.is_none() {
            out.push("r2v needs at least one reference picture".to_string());
        }
        for (i, r) in self.refs.iter().enumerate() {
            if r.role == RefRole::FirstFrame && i != 0 {
                out.push(format!(
                    "Ref {}: only Ref 1 can be the exact first frame (First-frame pin): move it to the top",
                    i + 1
                ));
            }
            if !r.role.allowed_in(Mode::R2v) {
                out.push(format!(
                    "Ref {}: \"{}\" is an f2v role; in r2v use \"Keyframe of a shot\"",
                    i + 1,
                    r.role.label()
                ));
            }
        }
        let ref1_is_frame = self.refs.first().is_some_and(|r| r.role == RefRole::FirstFrame);
        if self.first_frame_pinned && !ref1_is_frame {
            out.push("The First-frame pin is on, but Ref 1 is not marked as the exact first frame".to_string());
        }
        if ref1_is_frame && !self.first_frame_pinned {
            out.push(
                "Ref 1 is marked as the exact first frame: turn the First-frame pin on (here and in ComfyUI)"
                    .to_string(),
            );
        }
    }
}

/// `Ref 1: <desc> (<role>).` / `Ref 1: (<role>).` when there is no description.
fn join_ref(name: &str, desc: &str, role: &str) -> String {
    if desc.is_empty() {
        format!("{name}: ({role}).")
    } else {
        format!("{name}: {desc} ({role}).")
    }
}

/// "Outfit: <outfit>." (no he/she guess) unless the text already is a sentence about wearing it.
fn outfit_sentence(outfit: &str) -> String {
    let lower = outfit.to_ascii_lowercase();
    if lower.contains("wear") || lower.starts_with("use ") || lower.starts_with("keep ") {
        sentence(&capitalize(outfit))
    } else {
        format!("Outfit: {}", sentence(outfit))
    }
}

/// "<Person> (no photo) is also in the scene." (kept as written when it already says "no photo").
fn extra_people_sentence(extra: &str) -> String {
    let lower = extra.to_ascii_lowercase();
    if lower.contains("no photo") {
        return sentence(&capitalize(extra));
    }
    let plural = ["two ", "three ", "four ", "several ", "some ", "a few ", "a group", "a couple", "people", "friends"]
        .iter()
        .any(|p| lower.starts_with(p))
        || [" and a ", " and an ", " and the ", " and two ", " and some "].iter().any(|p| lower.contains(p));
    let verb = if plural { "are" } else { "is" };
    format!("{} (no photo) {verb} also in the scene.", capitalize(extra))
}

/// Trim and drop trailing periods (the builder adds its own punctuation).
fn clean(text: &str) -> &str {
    text.trim().trim_end_matches(|c: char| c == '.' || c.is_whitespace())
}

/// `text` ending with `.`, `!` or `?`.
fn sentence(text: &str) -> String {
    let text = text.trim();
    if text.ends_with(['.', '!', '?']) {
        text.to_string()
    } else {
        format!("{text}.")
    }
}

/// First letter upper-case.
fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `1100` -> `1,100`.
fn thousands(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Check facts from a typed request
// ---------------------------------------------------------------------------------------------

/// `ctx` with its unknown facts taken from `from`.
pub fn fill_missing(mut ctx: LintContext, from: &LintContext) -> LintContext {
    ctx.duration_s = ctx.duration_s.or(from.duration_s);
    ctx.ref_count = ctx.ref_count.or(from.ref_count);
    ctx.first_frame_pinned = ctx.first_frame_pinned.or(from.first_frame_pinned);
    ctx.has_last_frame = ctx.has_last_frame.or(from.has_last_frame);
    if ctx.lora_triggers.is_empty() {
        ctx.lora_triggers = from.lora_triggers.clone();
    }
    if ctx.video.is_none() {
        ctx.video = from.video.clone();
    }
    ctx
}

fn cached_regex(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

/// `text` with its `Attached pictures, in this order: ...` line listing only `names` (the line goes
/// when `names` is empty), for a follow-up that cannot send every picture of the first turn again.
pub fn with_attached_line(text: &str, names: &[String]) -> String {
    let attached = RequestSpec::attached_line(names);
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        match (line.starts_with(ATTACHED_PREFIX), attached.as_deref()) {
            (false, _) => lines.push(line),
            (true, Some(new)) => lines.push(new),
            (true, None) => {}
        }
    }
    lines.join("\n")
}

/// Lengths a request can name: 1-30 s (H3 clips are 3-20 s); a "stray" bigger number is never one.
pub(crate) const PLAUSIBLE_SECONDS: std::ops::RangeInclusive<f32> = 1.0..=30.0;

/// `6 s`, `<6> s`, `10-second`, `15s`, `8 seconds` (1 = number, 2 = gap, 3 = unit).
fn duration_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)(?:^|[^\w.])<?(\d{1,3}(?:\.\d{1,3})?)>?(\s*-?\s*)(s|secs?|seconds?)\b")
}

/// What follows a length that names the clip: `, one take`, ` with 2 cuts`, `-second shot`,
/// ` clip`, ` long`, also behind a `(real length 6.58 s)` note. Group `shot` = a bare `shot`.
fn length_after_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(
        &RE,
        r"(?i)^\s*(?:\([^)\n]*\)\s*)?[,:;]?\s*<?\s*(?:(?:with\s+)?(?:\d+|one|two|three|four|five|six|a|no)\s+cuts?\b|(?:(?:one|single|a|1|continuous|unbroken)\s+)+(?:take|shot)\b|take\b|(?P<shot>shot)\b|(?:clip|video|long)\b)",
    )
}

/// `Length: 8 s`, `duration of 10 s` (the text before the number).
fn length_before_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)\b(?:length|duration)\s*(?:of\s+|is\s+|=\s*|:\s*)?(?:about\s+|around\s+)?<?\s*$")
}

/// `real length 6.58 s`, `really 6.58 s long`: the rendered length, not the requested one.
fn real_length_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)\breal(?:ly)?(?:\s+length)?\s*(?:of\s+|is\s+|=\s*|:\s*)?(?:about\s+)?<?\s*$")
}

/// `Ref 3`, `Picture 2`, `<Picture 1>` (1 = ref / picture, 2 = the number).
fn picture_number_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)\b(ref|picture)\s*([1-9])\b")
}

/// `Ref 1 is the first frame`, `Ref 1 (exact first frame)` (group 1 = `first frame`).
fn pinned_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)\bref\s*1\b[^.\n]{0,40}?\b(first[\s-]+frame)\b")
}

/// `Picture 2`, `last frame`.
fn last_frame_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r"(?i)\bpicture\s*2\b|\blast[\s-]+frame\b")
}

/// The last `max` bytes of `text` (at a char boundary).
fn tail(text: &str, max: usize) -> &str {
    let mut start = text.len().saturating_sub(max);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// The clause before byte `at` negates what follows: `not the first frame`, `no last frame`,
/// `without a last frame`, `isn't Picture 2`. Clauses end at `. , ; : ( )` and line breaks.
fn negated(text: &str, at: usize) -> bool {
    let before = &text[..at];
    let start = before.rfind(['.', ',', ';', ':', '(', ')', '!', '?', '\n']).map_or(0, |i| i + 1);
    before[start..].split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '\u{2019}')).any(|word| {
        let word = word.to_lowercase().replace('\u{2019}', "'");
        matches!(word.as_str(), "no" | "not" | "without" | "never" | "nor") || word.ends_with("n't")
    })
}

/// Length mentions of a request: (seconds, next to the take / cut phrase). Left out: numbers
/// outside [`PLAUSIBLE_SECONDS`], real-length notes, and ages and decades (`in her 20s`,
/// `90s look`; `1990s` never matches) - `20s` / `30s` written without a space count only right
/// before `take`, `cuts`, `clip`, `video` or `long`.
fn length_mentions(text: &str) -> Vec<(f32, bool)> {
    let (Some(re), Some(after_re), Some(before_re), Some(real_re)) =
        (duration_re(), length_after_re(), length_before_re(), real_length_re())
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for caps in re.captures_iter(text) {
        let (Some(all), Some(number), Some(gap), Some(unit)) = (caps.get(0), caps.get(1), caps.get(2), caps.get(3))
        else {
            continue;
        };
        let Ok(value) = number.as_str().parse::<f32>() else { continue };
        let before = tail(&text[..number.start()], 40);
        if !PLAUSIBLE_SECONDS.contains(&value) || real_re.is_match(before) {
            continue;
        }
        let after = after_re.captures(&text[all.end()..]);
        let decade = gap.as_str().is_empty()
            && unit.as_str().eq_ignore_ascii_case("s")
            && value.fract() == 0.0
            && value >= 20.0
            && (value as u32).is_multiple_of(10);
        // A decade form needs a take / cut / clip word right after it (a bare "shot" is not enough).
        if decade && after.as_ref().is_none_or(|c| c.name("shot").is_some()) {
            continue;
        }
        out.push((value, after.is_some() || before_re.is_match(before)));
    }
    out
}

/// The clip length a request names: the length next to the take / cut phrase, else the only
/// length it mentions; unknown when those disagree (`6 s: she waits 2 seconds`).
fn request_length(text: &str) -> Option<f32> {
    let mentions = length_mentions(text);
    let anchored: Vec<f32> = mentions.iter().filter(|(_, next_to_take)| *next_to_take).map(|(s, _)| *s).collect();
    let pool = if anchored.is_empty() { mentions.iter().map(|(s, _)| *s).collect() } else { anchored };
    let first = *pool.first()?;
    pool.iter().all(|s| (s - first).abs() < 1e-3).then_some(first)
}

/// Check facts read from a text request, the way the request templates write them: the length
/// ([`request_length`]: `6 s, one take: ...`), the highest `Ref N` / `Picture N` (f2v: `Picture N`
/// only, so an r2v request read after a mode switch gives no last frame), `Ref 1 is the first
/// frame` (r2v) and `Picture 2` / `last frame` (f2v); negated mentions (`no last frame`) do not
/// count. A missing length or picture count stays unknown; the pin (r2v) and the last frame (f2v)
/// count as off when not mentioned, because the request is the only place Bonsai learns about them.
/// LoRA trigger words come from the `LoRA ... trigger ...: "..."` lines ([`lora::triggers_in_request`]).
pub fn context_from_text(mode: Mode, request: &str) -> LintContext {
    let duration_s = request_length(request);
    let highest = picture_number_re().and_then(|re| {
        re.captures_iter(request)
            .filter_map(|caps| {
                let (kind, number) = (caps.get(1)?, caps.get(2)?);
                let counts = mode == Mode::R2v || kind.as_str().eq_ignore_ascii_case("picture");
                (counts && !negated(request, kind.start())).then(|| number.as_str().parse::<usize>().ok())?
            })
            .max()
    });
    let affirmed = |re: Option<&Regex>, group: usize| {
        re.is_some_and(|re| {
            re.captures_iter(request).any(|caps| caps.get(group).is_some_and(|m| !negated(request, m.start())))
        })
    };
    match mode {
        Mode::R2v => LintContext {
            mode,
            duration_s,
            ref_count: highest,
            first_frame_pinned: Some(affirmed(pinned_re(), 1)),
            has_last_frame: None,
            lora_triggers: lora::triggers_in_request(request),
            video: crate::video::facts_from_request(request),
        },
        Mode::F2v => {
            let last = affirmed(last_frame_re(), 0) || highest.is_some_and(|n| n >= 2);
            LintContext {
                mode,
                duration_s,
                ref_count: Some(if last { 2 } else { 1 }),
                first_frame_pinned: None,
                has_last_frame: Some(last),
                lora_triggers: lora::triggers_in_request(request),
                video: None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lint;

    #[test]
    fn request_facts_are_read_like_the_templates_write_them() {
        let r2v = "Ref 1: a young woman with short black hair. Ref 2: a rainy neon street at night (place).\n\
                   6 s, one take: she turns to the camera and smiles. Style: 35mm film look.";
        let c = context_from_text(Mode::R2v, r2v);
        assert_eq!(c.duration_s, Some(6.0));
        assert_eq!(c.ref_count, Some(2));
        assert_eq!(c.first_frame_pinned, Some(false));
        assert_eq!(c.has_last_frame, None);

        let pinned = "Ref 1 is the first frame: a woman at a cafe table. <10> s, 2 cuts: she stands up.";
        let c = context_from_text(Mode::R2v, pinned);
        assert_eq!((c.duration_s, c.ref_count, c.first_frame_pinned), (Some(10.0), Some(1), Some(true)));

        let f2v = "Picture 1: a man at an oak table. Picture 2: the man at the door. A 4-second shot: he walks out.";
        let c = context_from_text(Mode::F2v, f2v);
        assert_eq!((c.duration_s, c.ref_count, c.has_last_frame), (Some(4.0), Some(2), Some(true)));
        let c = context_from_text(Mode::F2v, "Picture 1: a woman. 3s: she waves.");
        assert_eq!((c.duration_s, c.ref_count, c.has_last_frame), (Some(3.0), Some(1), Some(false)));

        let none = context_from_text(Mode::R2v, "A 25-year-old woman with 3 sisters walks in.");
        assert_eq!((none.duration_s, none.ref_count), (None, None));
        let none = context_from_text(Mode::R2v, "Ref 10 and v2.5 s");
        assert_eq!((none.duration_s, none.ref_count), (None, None));
    }

    #[test]
    fn request_lengths_skip_ages_decades_and_stray_numbers() {
        let length = |text: &str| context_from_text(Mode::R2v, text).duration_s;
        // Ages and decades before the real length.
        assert_eq!(length("Ref 1: a woman in her late 20s with long hair. 6 s, one take: she sits."), Some(6.0));
        let f2v =
            "Picture 1: a man in his 50s at a desk. Picture 2: he stands at the door. 6 s, one take: he walks out.";
        assert_eq!(context_from_text(Mode::F2v, f2v).duration_s, Some(6.0));
        assert_eq!(
            length("Ref 1: a woman, mid-30s. Style: 90s VHS look, 1990s colours. 8 seconds: she dances."),
            Some(8.0)
        );
        assert_eq!(length("Ref 1: a man in his 30s, shot from the side. Style: 1990s film."), None);
        assert_eq!(length("Ref 1: a woman in her 20s."), None);
        // A decade form right before the take phrase is a length.
        assert_eq!(length("Ref 1: a woman. 20s, one take: she walks."), Some(20.0));
        // Several lengths: the one next to the take / cut phrase wins, else none.
        assert_eq!(length("Ref 1: a woman. She waits 2 seconds, then speaks. 6 s, one take."), Some(6.0));
        assert_eq!(length("Ref 1: a woman. 10 s with 2 cuts: she runs for 3 s, then stops."), Some(10.0));
        assert_eq!(length("Ref 1: a woman. A 10-second clip: she waves."), Some(10.0));
        assert_eq!(length("Ref 1: a woman. Length: 8 s. She waits 2 s."), Some(8.0));
        assert_eq!(length("Ref 1: a woman. 6 s: she waits 2 seconds, then speaks."), None);
        assert_eq!(length("Ref 1: a woman. 6 s: she smiles. In 6 s she turns."), Some(6.0));
        // Stray numbers over 30 s and real-length notes are never the length.
        assert_eq!(length("Ref 1: a 45 s timer on the wall. 4 s: she looks at it."), Some(4.0));
        assert_eq!(length("Ref 1: a woman. 12 s (real length 12.25 s), one take: she sits."), Some(12.0));
        assert_eq!(length("It is really 6.58 s long."), None);
    }

    #[test]
    fn negated_frames_set_no_pin_and_no_last_frame() {
        let r2v = |text: &str| context_from_text(Mode::R2v, text).first_frame_pinned;
        assert_eq!(r2v("Ref 1 is not the first frame: it only gives her look. 6 s."), Some(false));
        assert_eq!(r2v("Ref 1 isn't the first frame. 6 s."), Some(false));
        assert_eq!(r2v("Ref 1: a portrait, not a first frame. 6 s."), Some(false));
        assert_eq!(r2v("Ref 1 (no filter) is the first frame. 6 s."), Some(true));
        let f2v = |text: &str| {
            let c = context_from_text(Mode::F2v, text);
            (c.ref_count, c.has_last_frame)
        };
        assert_eq!(f2v("Picture 1: a man at a desk (first frame only, no last frame). 6 s."), (Some(1), Some(false)));
        assert_eq!(f2v("Picture 1: a man at a desk, without a last frame. 6 s."), (Some(1), Some(false)));
        assert_eq!(f2v("Picture 1: a man. There is no Picture 2. 6 s."), (Some(1), Some(false)));
        assert_eq!(f2v("Picture 1: a man. Picture 2 is the last frame. 6 s."), (Some(2), Some(true)));
        // An r2v request read as f2v (a fix switched the mode): Ref N are not f2v pictures.
        let switched = "Ref 1: a woman. Ref 2: a cafe (place). Use the place from Ref 2. 6 s, one take: she sits.";
        assert_eq!(f2v(switched), (Some(1), Some(false)));
        assert_eq!(context_from_text(Mode::R2v, switched).ref_count, Some(2));
    }

    #[test]
    fn built_requests_give_back_their_facts() {
        for &d in &lengths::DURATIONS {
            for spec in
                [RequestSpec { duration_s: d, ..example() }, RequestSpec { duration_s: d, cuts: 1, ..example() }]
            {
                let text = spec.build_text();
                let real = lengths::format_real(d as f32);
                assert!(text.contains(&format!("\n{d} s (real length {real} s), ")), "{text}");
                let ctx = context_from_text(spec.mode, &text);
                assert_eq!(ctx, spec.lint_context(), "{text}");
            }
            let spec = RequestSpec {
                duration_s: d,
                ..f2v(vec![r(RefRole::FirstFrame, "a man at a desk"), r(RefRole::LastFrame, "he stands")])
            };
            assert_eq!(context_from_text(Mode::F2v, &spec.build_text()), spec.lint_context());
        }
        let twelve = RequestSpec { duration_s: 12, ..example() }.build_text();
        assert!(twelve.contains("\n12 s (real length 12.25 s), one take: "), "{twelve}");
        let twenty = RequestSpec { duration_s: 20, ..example() }.build_text();
        assert!(twenty.contains("\n20 s (real length 20.04 s), one take: "), "{twenty}");
    }

    #[test]
    fn loras_ask_for_their_triggers_and_are_checked() {
        let wind = Lora::new("Wind", vec!["hair blowing in the wind".into(), "dress fluttering".into()], "");
        let empty = Lora::new("Empty", vec!["  ".into()], "");
        let action = "She walks along the cliff, her hair in the wind.".to_string();
        let spec = RequestSpec { loras: vec![wind, empty], notes: "Keep it calm.".into(), action, ..example() };
        let text = spec.build_text();
        // Only the trigger that fits the action goes in.
        let line = "LoRA \"Wind\" trigger words, write each one word for word in the description: \
                    \"hair blowing in the wind\".";
        assert!(text.contains(&format!("\n{line}\nKeep it calm.")), "LoRA lines come before the notes: {text}");
        assert!(!text.contains("Empty"), "{text}");
        assert!(has_warning(&spec, "The LoRA \"Empty\" has no trigger words"));
        assert_eq!(spec.lint_context().lora_triggers, vec!["hair blowing in the wind"]);
        // A hint that quotes the phrase not chosen is left out of the request.
        let hinted = Lora::new(
            "Wind",
            vec!["hair blowing in the wind".into(), "dress fluttering".into()],
            "Use 'dress fluttering' when she turns",
        );
        let spec2 = RequestSpec { loras: vec![hinted], ..spec.clone() };
        assert!(spec2.loras_in_use()[0].hint.is_empty());
        assert!(!spec2.build_text().contains("dress fluttering"), "{}", spec2.build_text());
        assert_eq!(context_from_text(spec.mode, &text), spec.lint_context());

        let typed = context_from_text(Mode::R2v, "6 s, one take: she walks.");
        assert!(typed.lora_triggers.is_empty());
        assert_eq!(fill_missing(typed, &spec.lint_context()).lora_triggers, spec.lint_context().lora_triggers);
        let json = serde_json::to_string(&example()).unwrap();
        assert!(!json.contains("loras"), "no LoRAs: the field is left out of saved forms");
    }

    fn r(role: RefRole, desc: &str) -> RefImage {
        RefImage { role, description: desc.to_string(), ..RefImage::default() }
    }

    fn example() -> RequestSpec {
        RequestSpec {
            refs: vec![
                r(RefRole::Person, "a young woman, long black hair in a high bun, cream crochet one-piece swimsuit"),
                r(RefRole::Place, "an empty sunlit cafe with tall windows."),
            ],
            outfit: "a white linen sundress".into(),
            extra_people: "a young man with short dark hair, blue shirt".into(),
            action: "she walks to the window table and sits down".into(),
            camera: CameraPreset::PushIn,
            dialogue: vec![DialogueLine { speaker: "she".into(), words: "Good morning.".into() }],
            notes: "Keep it gentle.".into(),
            ..RequestSpec::default()
        }
    }

    fn f2v(refs: Vec<RefImage>) -> RequestSpec {
        RequestSpec {
            mode: Mode::F2v,
            refs,
            action: "she walks to the window table and sits".into(),
            ..RequestSpec::default()
        }
    }

    fn has_warning(spec: &RequestSpec, needle: &str) -> bool {
        spec.warnings().iter().any(|w| w.contains(needle))
    }

    /// A unique scratch folder under the system temp dir.
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("bh3-request-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    #[test]
    fn r2v_text_matches_the_tested_request_shape() {
        let want = "Ref 1: a young woman, long black hair in a high bun, cream crochet one-piece swimsuit (person).\n\
Ref 2: an empty sunlit cafe with tall windows (place). Use the place from Ref 2.\n\
Outfit: a white linen sundress.\n\
A young man with short dark hair, blue shirt (no photo) is also in the scene.\n\
6 s (real length 6.58 s), one take: she walks to the window table and sits down. Camera: the camera pushes in slowly. Style: film look: 35mm anamorphic, soft grain, warm grade, shallow depth of field.\n\
Length: detailed_description about 450 words.\n\
She says \"Good morning.\"\n\
Keep it gentle.";
        assert_eq!(example().build_text(), want);
        assert!(example().warnings().is_empty(), "{:?}", example().warnings());
    }

    #[test]
    fn a_look_picture_leaves_its_pose_out() {
        let desc = "a woman with a low black ponytail in an orange bikini. Pose: standing in a three-quarter back \
                    view, one hand raised to the chin.";
        let spec = RequestSpec {
            refs: vec![r(RefRole::Person, desc)],
            cuts: 2,
            duration_s: 10,
            action: "she walks along the shore".into(),
            ..RequestSpec::default()
        };
        let text = spec.build_text();
        assert!(text.starts_with("Ref 1: a woman with a low black ponytail in an orange bikini (person).\n"), "{text}");
        assert!(!text.contains("Pose:"), "{text}");
        assert!(text.contains("Length: detailed_description about 160 words per shot, about 480 in all."), "{text}");
        // The exact first frame keeps the pose: the video starts in it.
        let pinned = RequestSpec { first_frame_pinned: true, ..spec };
        assert!(pinned.build_text().contains("Pose: standing in a three-quarter back view"));
    }

    #[test]
    fn empty_fields_are_skipped() {
        let spec = RequestSpec {
            refs: vec![r(RefRole::Person, "a man in a grey suit")],
            action: "he sits down".into(),
            style: StylePreset::Custom,
            ..RequestSpec::default()
        };
        assert_eq!(
            spec.build_text(),
            "Ref 1: a man in a grey suit (person).\n6 s (real length 6.58 s), one take: he sits down.\n\
             Length: detailed_description about 450 words."
        );
        let custom = RequestSpec {
            style_custom: "pastel colours, soft haze.".into(),
            camera: CameraPreset::Custom,
            camera_custom: "slow crane up".into(),
            place: "a rooftop at dusk".into(),
            ..spec
        };
        assert_eq!(
            custom.build_text(),
            "Ref 1: a man in a grey suit (person).\nPlace: a rooftop at dusk.\n6 s (real length 6.58 s), one take: he sits down. Camera: slow crane up. Style: pastel colours, soft haze.\n\
             Length: detailed_description about 450 words."
        );
    }

    #[test]
    fn f2v_uses_picture_wording() {
        let spec = RequestSpec {
            style: StylePreset::Custom,
            ..f2v(vec![
                r(RefRole::FirstFrame, "a woman in a white blouse at a cafe counter"),
                r(RefRole::LastFrame, "the same woman seated at a window table"),
            ])
        };
        assert_eq!(
            spec.build_text(),
            "Picture 1: a woman in a white blouse at a cafe counter (first frame).\n\
Picture 2: the same woman seated at a window table (last frame).\n\
6 s (real length 6.58 s), one shot: she walks to the window table and sits."
        );
        assert!(spec.has_last_frame());
        assert!(spec.warnings().is_empty(), "{:?}", spec.warnings());
        let ctx = spec.lint_context();
        assert_eq!(ctx.mode, Mode::F2v);
        assert_eq!(ctx.has_last_frame, Some(true));
        assert_eq!(ctx.first_frame_pinned, None);
        assert_eq!(ctx.ref_count, Some(2));
        assert_eq!(ctx.duration_s, Some(6.0));
        // Picture 1 is the first frame whatever its role says (and the role is flagged).
        let unmarked = f2v(vec![r(RefRole::Person, "a woman at a counter")]);
        assert!(unmarked.build_text().starts_with("Picture 1: a woman at a counter (first frame)."));
        assert_eq!(unmarked.lint_context().has_last_frame, Some(false));
    }

    #[test]
    fn cuts_and_pinned_first_frame() {
        let mut spec = example();
        spec.duration_s = 10;
        spec.cuts = 2;
        assert!(spec.build_text().contains("\n10 s (real length 10.13 s), 2 cuts: she walks"));
        spec.cuts = 1;
        assert!(spec.build_text().contains("\n10 s (real length 10.13 s), 1 cut: she walks"));

        let pinned = RequestSpec {
            refs: vec![r(RefRole::FirstFrame, "he sits at an oak table in the cafe, wide shot.")],
            first_frame_pinned: true,
            action: "he picks up a coffee cup and takes a sip".into(),
            ..RequestSpec::default()
        };
        assert!(pinned
            .build_text()
            .starts_with("Ref 1 is the first frame: he sits at an oak table in the cafe, wide shot.\n6 s (real length 6.58 s), one take: "));
        assert!(pinned.warnings().is_empty(), "{:?}", pinned.warnings());
        assert_eq!(pinned.lint_context().first_frame_pinned, Some(true));
    }

    #[test]
    fn roles_never_reorder_refs() {
        let spec = RequestSpec {
            refs: vec![
                r(RefRole::Place, "a sunlit bedroom"),
                r(RefRole::Person, "a young woman with a high bun"),
                r(RefRole::SamePerson, "full body, side view"),
                r(RefRole::Outfit, "a man in a denim jacket"),
                r(RefRole::Style, "a grainy film still"),
                r(RefRole::Prop, "a red umbrella"),
            ],
            action: "she opens the umbrella".into(),
            ..RequestSpec::default()
        };
        let text = spec.build_text();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Ref 1: a sunlit bedroom (place). Use the place from Ref 1.");
        assert_eq!(lines[1], "Ref 2: a young woman with a high bun (person).");
        assert_eq!(lines[2], "Ref 3: full body, side view (same person as Ref 2, another photo).");
        assert_eq!(lines[3], "Ref 4: a man in a denim jacket (outfit). Use the outfit from Ref 4.");
        assert_eq!(lines[4], "Ref 5: a grainy film still (style only). Only copy the look of Ref 5.");
        assert_eq!(lines[5], "Ref 6: a red umbrella (object).");
        assert_eq!(spec.lint_context().ref_count, Some(6));
    }

    #[test]
    fn empty_descriptions() {
        let sent = RequestSpec {
            refs: vec![RefImage { send_image: true, image_path: Some("ref1.png".into()), ..RefImage::default() }],
            action: "she waves".into(),
            ..RequestSpec::default()
        };
        let text = sent.build_text();
        assert!(
            text.starts_with("Ref 1: (see the picture) (person).\nAttached pictures, in this order: Ref 1.\n"),
            "{text}"
        );
        assert!(!has_warning(&sent, "no description"));
        assert!(has_warning(&sent, "~1,100 tokens"));

        let unsent =
            RequestSpec { refs: vec![RefImage::default()], action: "she waves".into(), ..RequestSpec::default() };
        assert!(unsent.build_text().starts_with("Ref 1: (person).\n"));
        assert!(has_warning(&unsent, "Ref 1 has no description"));
    }

    #[test]
    fn dialogue_and_extra_people() {
        let mut spec = example();
        spec.dialogue = vec![
            DialogueLine { speaker: "the man".into(), words: "You're up early".into() },
            DialogueLine { speaker: "she".into(), words: "I wanted to see you first!".into() },
            DialogueLine { speaker: "She".into(), words: "Stay a \"little\" longer.".into() },
            DialogueLine { speaker: "".into(), words: "   ".into() },
        ];
        spec.extra_people = "two girls in yellow raincoats".into();
        let text = spec.build_text();
        assert!(text.contains("\nThe man says \"You're up early.\"\nShe answers \"I wanted to see you first!\"\nShe adds \"Stay a 'little' longer.\""), "{text}");
        assert!(text.contains("\nTwo girls in yellow raincoats (no photo) are also in the scene.\n"), "{text}");
        spec.extra_people = "a waiter (no photo) brings the coffee".into();
        assert!(spec.build_text().contains("\nA waiter (no photo) brings the coffee.\n"));
        spec.outfit = "she wears his denim jacket".into();
        assert!(spec.build_text().contains("\nShe wears his denim jacket.\n"));
    }

    #[test]
    fn warnings_cover_refs_and_roles() {
        let ten = RequestSpec {
            refs: (0..10).map(|i| r(RefRole::Person, &format!("person {i}"))).collect(),
            action: "they dance".into(),
            ..RequestSpec::default()
        };
        assert!(has_warning(&ten, "at most 9"));
        assert!(!ten.build_text().contains("Ref 10"));
        assert_eq!(ten.lint_context().ref_count, Some(9));

        let three = f2v(vec![r(RefRole::FirstFrame, "a"), r(RefRole::LastFrame, "b"), r(RefRole::LastFrame, "c")]);
        assert!(has_warning(&three, "only a first frame and an optional last frame"));
        assert!(has_warning(&three, "Picture 3: the exact last frame must be Picture 2"));

        let no_first = f2v(vec![r(RefRole::Person, "a woman")]);
        assert!(has_warning(&no_first, "Picture 1 must be the exact first frame"));
        assert!(has_warning(&f2v(Vec::new()), "f2v needs Picture 1"));
        let last_first = f2v(vec![r(RefRole::LastFrame, "a woman"), r(RefRole::FirstFrame, "b")]);
        assert!(has_warning(&last_first, "Picture 1: the exact last frame must be Picture 2"));
        assert!(has_warning(&last_first, "Picture 2 is the last frame"));

        let mut misplaced = example();
        misplaced.refs[1].role = RefRole::FirstFrame;
        assert!(has_warning(&misplaced, "Ref 2: only Ref 1 can be the exact first frame"));
        let mut last_in_r2v = example();
        last_in_r2v.refs[1].role = RefRole::LastFrame;
        assert!(has_warning(&last_in_r2v, "is an f2v role"));

        let mut pin_only = example();
        pin_only.first_frame_pinned = true;
        assert!(has_warning(&pin_only, "First-frame pin is on, but Ref 1 is not marked"));
        let mut role_only = example();
        role_only.refs[0].role = RefRole::FirstFrame;
        assert!(has_warning(&role_only, "turn the First-frame pin on"));
        assert!(has_warning(&RequestSpec { refs: Vec::new(), ..example() }, "at least one reference picture"));
    }

    #[test]
    fn warnings_cover_action_cuts_and_images() {
        assert!(has_warning(&RequestSpec { action: "  ".into(), ..example() }, "action is empty"));
        let busy = RequestSpec { cuts: 3, ..example() };
        assert!(has_warning(&busy, "3 cuts in 6 s"));
        assert!(!has_warning(&RequestSpec { cuts: 2, ..example() }, "cuts in"));
        assert!(!has_warning(&RequestSpec { cuts: 4, duration_s: 15, ..example() }, "cuts in"));
        assert!(has_warning(&RequestSpec { cuts: 5, duration_s: 15, ..example() }, "5 cuts in 15 s"));
        assert!(has_warning(&RequestSpec { duration_s: 0, ..example() }, "duration is 0 s"));

        let mut no_file = example();
        no_file.refs[0].send_image = true;
        assert!(has_warning(&no_file, "Ref 1: \"send to Bonsai\" is on but no image file is chosen"));
        assert!(!has_warning(&no_file, "tokens"));
        let mut two = example();
        for (i, rf) in two.refs.iter_mut().enumerate() {
            rf.send_image = true;
            rf.image_path = Some(format!("ref{i}.png").into());
        }
        assert_eq!(two.sent_image_count(), 2);
        assert!(has_warning(
            &two,
            "2 picture(s) sent to Bonsai: each costs ~1,100 tokens and ~18 s (~2,200 tokens in total)"
        ));
        assert!(two.build_text().contains("\nAttached pictures, in this order: Ref 1, Ref 2.\n"));
    }

    #[test]
    fn lint_context_matches_the_request() {
        let ctx = example().lint_context();
        assert_eq!(ctx.mode, Mode::R2v);
        assert_eq!(ctx.duration_s, Some(6.0));
        assert_eq!(ctx.ref_count, Some(2));
        assert_eq!(ctx.first_frame_pinned, Some(false));
        assert_eq!(ctx.has_last_frame, None);
        assert_eq!(RequestSpec { duration_s: 0, ..example() }.lint_context().duration_s, None);

        // The context fits a prompt Bonsai wrote for this kind of request.
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/good_r2v_romance_1.txt");
        let prompt = std::fs::read_to_string(fixture).expect("fixture");
        let report = lint::lint(&prompt, &example().lint_context());
        assert!(report.ok, "{:#?}", report.issues);
    }

    #[test]
    fn images_are_read_for_sent_refs_only() {
        let dir = temp_dir("images");
        let png = dir.join("ref.png");
        std::fs::write(&png, [0x89, b'P', b'N', b'G']).expect("write png");
        let mut spec = example();
        spec.refs[0].image_path = Some(png.clone());
        assert!(spec.images().expect("no images").is_empty(), "send_image is off");
        spec.refs[0].send_image = true;
        spec.refs[1].send_image = true; // no path: skipped (and warned)
        let images = spec.images().expect("one image");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime, "image/png");
        assert_eq!(images[0].path.as_deref(), Some(png.as_path()));

        spec.refs[1].image_path = Some(dir.join("missing.jpg"));
        let err = spec.images().expect_err("missing file");
        assert!(format!("{err:#}").contains("Ref 2"), "{err:#}");

        // A follow-up keeps the pictures it can still read and lists only those.
        let (read, missing) = spec.readable_images();
        assert_eq!(read.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), vec!["Ref 1"]);
        assert_eq!(missing, vec!["Ref 2"]);
        let text = spec.build_text();
        assert!(text.contains("\nAttached pictures, in this order: Ref 1, Ref 2.\n"), "{text}");
        let fixed = with_attached_line(&text, &["Ref 1".to_string()]);
        assert!(fixed.contains("\nAttached pictures, in this order: Ref 1.\n"), "{fixed}");
        assert_eq!(fixed.lines().count(), text.lines().count());
        let none = with_attached_line(&text, &[]);
        assert!(!none.contains("Attached pictures"), "{none}");
        assert_eq!(none.lines().count() + 1, text.lines().count());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn titles() {
        assert_eq!(example().title(), "She walks to the window table");
        let from_ref = RequestSpec { action: String::new(), ..example() };
        assert_eq!(from_ref.title(), "A young woman, long black hair");
        assert_eq!(RequestSpec { action: "she smiles.".into(), ..example() }.title(), "She smiles");
        assert_eq!(RequestSpec::default().title(), "Untitled");
        assert_eq!(RequestSpec { refs: Vec::new(), ..RequestSpec::default() }.title(), "Untitled");
    }

    #[test]
    fn helpers() {
        assert_eq!(thousands(5), "5");
        assert_eq!(thousands(1_100), "1,100");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(capitalize("élan vital"), "Élan vital");
        assert_eq!(sentence("done!"), "done!");
        assert_eq!(clean("  text.. "), "text");
        assert_eq!(max_refs(Mode::R2v), MAX_R2V_REFS);
        assert_eq!(max_refs(Mode::F2v), MAX_F2V_REFS);
        for role in RefRole::all() {
            assert!(!role.label().is_empty());
        }
        // The builder does not guess he / she.
        for camera in CameraPreset::all() {
            let words = format!(" {} ", camera.words());
            assert!(!words.contains(" her ") && !words.contains(" his "), "{camera:?}");
        }
        assert_eq!(outfit_sentence("a black tuxedo."), "Outfit: a black tuxedo.");
    }

    fn motion_spec() -> RequestSpec {
        let mut video = RefVideo {
            role: VideoRole::Motion,
            path: Some(PathBuf::from("clip.mp4")),
            length_s: Some(11.75),
            ..RefVideo::default()
        };
        video.set_starts(&[0.0, 3.04, 4.6]);
        video.shots[0].description = "a close medium shot; the woman sways and lifts both arms".into();
        video.shots[1].description = "a close frontal shot, hands behind her head; the camera pulls back.".into();
        RequestSpec {
            refs: vec![RefImage { description: "a young woman in a white dress".into(), ..RefImage::default() }],
            duration_s: 11,
            video: Some(video),
            ..RequestSpec::default()
        }
    }

    #[test]
    fn template_blanks_are_found_but_labels_tags_and_lora_hints_are_not() {
        // The template that was sent by mistake.
        let template = "Ref 1: <person 1, look, clothes>. Ref 2: <person 2, look, clothes>.\nPlace: <...>. <10> s, \
                        <2 cuts>: <who does what, who says what (exact words in quotes)>. Style: <...>.";
        let blanks = template_blanks(template);
        assert_eq!(blanks.len(), 6, "{blanks:?}");
        assert_eq!(blanks[0], "<person 1, look, clothes>");
        assert!(blanks_message(&blanks).starts_with(
            "The request still has template blanks: <person 1, look, clothes>, <person 2, look, clothes>, <...> and 3 more"
        ));
        let filled = "Ref 1: a woman (person and place). Use the place from Ref 1 as its own subject, \"the ... \
                      environment in <Picture 1>\".\nWrite in the summary: \"The person in <Video 1> is someone else\"\n\
                      She says <d>[English] Hi.</d>\nLoRA \"Jiggle\" trigger words, write each one word for word in \
                      the description: \"a\". Write 'The woman <action>, a'.";
        assert!(template_blanks(filled).is_empty(), "{:?}", template_blanks(filled));
        assert!(template_blanks(&motion_spec().build_text()).is_empty());
    }

    #[test]
    fn a_reference_video_adds_its_lines_and_facts() {
        let spec = motion_spec();
        let text = spec.build_text();
        assert!(text.contains("Video 1: motion reference - another person, who never appears"), "{text}");
        assert!(text.contains(&format!("\nWrite in the summary: \"{}\"\n", crate::video::EXCLUDED)), "{text}");
        assert!(text.contains(
            "Video 1 shots (one [Shot N] for each, opening at its cut time; about 120 words per shot, in the place \
             of the pictures, without describing the person's looks or clothes again):\nShot 1: a close"
        ));
        assert!(text.contains("\nShot 2 (cut at 00:03.040): a close frontal shot"), "{text}");
        assert!(text.contains("\nShot 3 (cut at 00:04.600).\n"), "{text}");
        assert!(text.contains("11 s (real length 11.54 s), 2 cuts as in Video 1."), "{text}");
        let ctx = spec.lint_context();
        let facts = ctx.video.clone().expect("video facts");
        assert_eq!((facts.role, facts.shot_starts), (VideoRole::Motion, vec![0.0, 3.04, 4.6]));
        // A typed request (the Text tab, History) gives the same facts back.
        let typed = context_from_text(Mode::R2v, &text);
        assert_eq!((typed.duration_s, typed.ref_count, typed.video.clone()), (Some(11.0), Some(1), ctx.video));
        assert_eq!(fill_missing(LintContext::default(), &typed).video, typed.video);

        let warnings = spec.warnings();
        assert!(!warnings.iter().any(|w| w.starts_with("The action is empty")), "the shots carry it: {warnings:?}");
        assert!(warnings.iter().any(|w| w.starts_with("Video 1 shot 3 has no description")), "{warnings:?}");
        assert_eq!(spec.title(), "A young woman in a white");
        let no_refs = RequestSpec { refs: Vec::new(), ..motion_spec() };
        assert_eq!(no_refs.title(), "A close medium shot; the woman");

        // LoRAs with a reference video: each shot gets a phrase, in turn.
        assert!(!text.contains(crate::video::LORA_PLAN_START));
        let wind = Lora::new("Wind", vec!["hair blowing in the wind".into()], "");
        let rain = Lora::new("Rain", vec!["rain streaks the air".into()], "");
        let with_lora = RequestSpec { loras: vec![wind, rain], ..motion_spec() };
        let plan = "Per shot, put its LoRA phrase word for word into that [Shot N], once, tied to the shot's \
                    movement: Shot 1 \"hair blowing in the wind\"; Shot 2 \"rain streaks the air\"; Shot 3 \"hair \
                    blowing in the wind\".";
        assert!(with_lora.build_text().ends_with(plan), "{}", with_lora.build_text());
        assert_eq!(lora::triggers_in_request(&with_lora.build_text()).len(), 2, "the plan is no LoRA line");
        assert!(text.contains("leave out any ground, grass, water or sky a shot line names"), "{text}");
        assert!(text.contains("keeps exactly their own body size and proportions"), "{text}");
        let retention = format!("\nWrite in retention_analysis: \"{}\"\n", VideoRole::Motion.retention_line());
        assert!(text.contains(&retention), "{text}");
        for role in crate::video::VideoRole::all() {
            let line = role.retention_line();
            let ctx = LintContext { video: None, ..LintContext::default() };
            let prompt = format!("retention_analysis:\n{line}");
            assert!(!lint::lint(&prompt, &ctx).issues.iter().any(|i| i.code == "retention-format"), "{line}");
        }

        // A shorter clip leaves the later shots out.
        let short = RequestSpec { duration_s: 4, ..motion_spec() };
        let text = short.build_text();
        assert!(text.contains("4 s (real length 4.46 s), 1 cut as in Video 1.") && !text.contains("Shot 3"), "{text}");
        assert_eq!(short.lint_context().video.map(|v| v.shot_starts), Some(vec![0.0, 3.04]));
        assert!(short
            .warnings()
            .iter()
            .any(|w| w.contains("1 shot(s) of Video 1 start after the clip ends at 4.46 s")
                && w.contains("11 s fits the whole video")));
        let long = RequestSpec { duration_s: 15, ..motion_spec() };
        assert!(long.warnings().iter().any(|w| w.contains("is longer than Video 1 (11.75 s): 11 s fits it")));

        // Motion needs a picture of the new person; f2v cannot use a video.
        let no_person = RequestSpec { refs: Vec::new(), ..motion_spec() };
        assert!(no_person.warnings().iter().any(|w| w.starts_with("Motion from another person: add a picture")));
        assert!(!no_person.warnings().iter().any(|w| w.contains("at least one reference picture")));
        let f2v = RequestSpec { mode: Mode::F2v, ..motion_spec() };
        assert!(!f2v.build_text().contains("Video 1") && f2v.lint_context().video.is_none());
        assert!(f2v.warnings().iter().any(|w| w.starts_with("f2v cannot use a reference video")));
    }

    #[test]
    fn recreate_and_camera_videos() {
        let mut spec = motion_spec();
        spec.refs.clear();
        let video = spec.video.as_mut().expect("video");
        video.role = VideoRole::Recreate;
        assert!(spec.warnings().iter().any(|w| w.starts_with("Video 1: describe the person to recreate")));
        spec.video.as_mut().expect("video").person = "a woman with long black hair in two pigtails.".into();
        let text = spec.build_text();
        assert!(text.starts_with(
            "Video 1: the person and place to recreate - a woman with long black hair in two pigtails. Recreate Video 1 \
             shot for shot"
        ), "{text}");
        assert!(!spec.warnings().iter().any(|w| w.contains("person to recreate") || w.contains("reference picture")));
        assert_eq!(crate::video::facts_from_request(&text).map(|f| f.role), Some(VideoRole::Recreate));

        spec.video.as_mut().expect("video").role = VideoRole::Camera;
        let text = spec.build_text();
        assert!(text.starts_with("Video 1: camera reference only."), "{text}");
        assert!(spec.warnings().iter().any(|w| w.starts_with("The action is empty")), "camera: the action is yours");
        assert_eq!(crate::video::facts_from_request(&text).map(|f| f.role), Some(VideoRole::Camera));
        // Old drafts and History entries have no video.
        let old: RequestSpec = serde_json::from_str(r#"{"mode":"r2v","duration_s":6}"#).expect("old json");
        assert!(old.video.is_none());
        assert!(!serde_json::to_string(&old).expect("json").contains("video"));
    }
}
