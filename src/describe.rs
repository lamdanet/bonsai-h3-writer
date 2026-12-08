//! Describe a reference picture once with Bonsai's vision input, so prompts are written from text.
//!
//! Sending a picture with every prompt costs ~1,100 prompt tokens and ~18 s each on the laptop,
//! and the picture tokens are never reused from llama-server's cache across different requests.
//! Instead Bonsai looks at each picture **once** for its role ([`RefRole`]) and writes one compact
//! paragraph of visual facts; that text goes into the reference's description and the prompt
//! request stays text-only (fast and cache-friendly).
//!
//! - [`messages`] builds the request: a fixed system prompt (byte-identical every time, so
//!   llama-server keeps it cached), the role's instruction and the picture as an `image_url` data
//!   URI at full detail ([`ImageAttachment::for_description`]: 1 to 3.5 megapixels).
//! - [`params`]: thinking off, temperature 0.2, at most [`MAX_TOKENS`] new tokens. A picture (or a
//!   reference video) may have its own [`Look`]: thinking and temperature, with room for the
//!   thinking ([`Look::params`]); a look other than the default is cached apart ([`Look::tag`]).
//! - A person's picture ([`asks_pose`]) is two requests ([`describe_picture`]): the looks, then
//!   the pose question ([`POSE_QUESTION`]: body position, turn, head, each hand, legs,
//!   expression), whose answer becomes the closing "Pose: ..." sentence ([`pose_sentence`]).
//! - [`clean_description`] removes quotes, markdown and lead-ins such as "This image shows".
//! - [`DescriptionCache`]: `config_dir()\descriptions\<sha256 of the file>-<role>-<asked>.json`
//!   (`asked`: [`asked_tag`] of the texts Bonsai gets), so the same picture and role is never
//!   described twice with the same instruction (a re-describe skips the cache).
//! - A server without a vision projector cannot do it: [`check_vision`] gives [`NO_VISION`].
//! - A reference video's shot ([`describe_shot`]) is up to three requests: the framing of its
//!   middle frame and the sizes of its start, middle and end frames (letters, [`parse_framing`]
//!   -> [`framing_text`]: shot size, facing, camera height and a move), then the action from the
//!   shot's strip.
//!
//! The GUI runs it as `service::JobKind::Describe`; the CLI as `bh3 describe`; MCP as
//! `describe_image`.

use std::path::{Path, PathBuf};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::client::{ChatResult, ServerProps, Timings};
use crate::gen::{ChatMessage, GenParams, ImageAttachment, ThinkingMode};
use crate::request::RefRole;

/// Most new tokens of a description (a 40-90 word paragraph is ~60-130 tokens, a person in up to
/// 120 words ~170, a person and place in up to 150 words ~210).
pub const MAX_TOKENS: u32 = 340;

/// What to say about a person, in order. Claude's subject lines (from the photo) had what
/// Bonsai's lacked: how the hair is worn (a render gave her the video woman's pigtails), eyes and
/// lips, the shapes of the jewellery, the nail colours, the shoes (left out, she came out barefoot
/// like the video woman) and dress or top and skirt.
///
/// Worded for any person (2026-11-17, a varied test set: a man in a suit in a café, character
/// sheets, two people on a beach): asked about earrings, necklace and pendant one by one, Bonsai
/// listed what a man did not have ("no earrings, no visible necklace") and gave a suit "a slim
/// waist and hips". Naming more items (a watch, a beard, painted nails) made it worse: it invented
/// them or listed them as absent. So the original list stays, in words for anyone, jewellery is
/// not itemised, and only what is there is said (feet and hidden nails excepted: the writer needs
/// "feet not visible", and "nails not visible" stops a guessed nail colour).
macro_rules! person_facts {
    () => {
        "the apparent age as one number (\"a 25-year-old woman\", \"a 50-year-old man\"); the hair - colour, \
         length, texture, how it is worn (loose down the back, over the shoulders, ponytail, pigtails, bun) and \
         the bangs; the skin tone, eyes and lips; the figure as it looks, overall and then how slim or full the \
         chest or bust, waist, hips and thighs are; each garment - say whether it is one piece (a dress, a suit) \
         or separate pieces - with its colour, material or knit, fit, sleeves, neckline, buttons and length; the \
         shoes, or \"feet not visible\"; any jewellery with its shapes; the nails with their colours and nail \
         art, or \"nails not visible\" when the hands are hidden. Say only what is there: no \"no earrings\""
    };
}

/// A picture of several people: each is described ("the person" alone gave one of two people on
/// a beach in full and the other only as "the man" in the pose).
macro_rules! each_person {
    () => {
        " With more than one person, describe each in turn and say where each one is."
    };
}

/// The pose is not part of the description: it is asked next, on its own ([`POSE_QUESTION`]),
/// and goes last as one "Pose: ..." sentence. In one long description every model (Bonsai, Qwen
/// 27B and three smaller vision models, blind reviews 2026-11-17) guessed it: a woman standing
/// bent forward with her hands on her knees became "kneeling" or "crouching", a hand at the back
/// of the thigh "on her hip". A picture that only gives the look leaves the pose out of the
/// request ([`without_pose`]), else the writer starts the video in the photo's pose.
macro_rules! pose_asked_next {
    () => {
        " Leave out the pose and the expression: they are asked next."
    };
}

/// The marker of the pose sentence ([`pose_sentence`]).
pub const POSE_MARK: &str = "Pose:";

/// `description` without its closing "Pose: ..." sentence (whole when it has none or is only
/// the pose).
pub fn without_pose(description: &str) -> &str {
    match description.find(POSE_MARK) {
        Some(at) if at > 0 => description[..at].trim_end(),
        _ => description,
    }
}
/// Sampling temperature: low, the description should say what is there, not invent.
pub const TEMPERATURE: f32 = 0.2;
/// Folder of the cache under the config folder.
pub const CACHE_DIR: &str = "descriptions";
/// The error when the server has no vision projector (mmproj).
pub const NO_VISION: &str =
    "this model has no vision projector (mmproj), so it cannot see pictures - describe the picture in words";

/// The system prompt of every describe request (kept byte-identical for llama-server's cache).
pub const SYSTEM_PROMPT: &str = "You describe one reference picture for a video prompt writer. Answer with ONE \
compact paragraph of plain text, 40 to 90 words unless the instruction gives another length: no markdown, no \
lists, no headings, no quotes, and no lead-in such as \"This image shows\". Start straight with the subject as a noun phrase, for example \"a woman in her late \
twenties with ...\" or \"a narrow cobblestone street ...\". Say only what is visible, as concrete visual facts: \
colours, materials, shapes, light, positions. Never guess names, identities, brands or a story, never judge \
attractiveness or beauty, and give no advice.";

/// What Bonsai looks at for a role (the user message next to the picture).
pub fn instruction(role: RefRole) -> &'static str {
    match role {
        RefRole::Person | RefRole::SamePerson => {
            concat!(
                "In 70 to 120 words, describe the person, in this order: ",
                person_facts!(),
                ". Leave out the background.",
                each_person!(),
                pose_asked_next!()
            )
        }
        RefRole::Face => {
            "Describe only the face: apparent age range, face shape, eyes and brows, nose, lips, skin tone, makeup, \
             expression, and earrings or glasses. Leave out the hair below the hairline, the body, the clothing and \
             the background."
        }
        RefRole::Hair => {
            "Describe only the hair: colour, length, texture, style and parting, and any hair accessories. Leave out \
             the face, the clothing and the background."
        }
        RefRole::Body => {
            "Describe only the build: overall body type, proportions, height impression and skin tone. Leave out the \
             face, the clothing details, the pose (how the body is bent, turned or placed) and the background."
        }
        // The answer's lines become the "Pose: ..." text (describe_picture).
        RefRole::Pose => POSE_QUESTION,
        RefRole::Place => {
            "Describe the place only: the kind of setting, the light and time of day, the key objects and \
             surfaces, the colours and the mood. Leave out any people and anything on or about them: skin, \
             sheen, clothes and their colours."
        }
        RefRole::PersonAndPlace => concat!(
            "In up to 150 words, describe the person first, in this order: ",
            person_facts!(),
            ". Then the place around them in about 30 words: the setting, the ground, the light and time of day, the \
             key objects and colours.",
            each_person!(),
            pose_asked_next!()
        ),
        RefRole::Outfit => {
            "Describe only the outfit: each garment with its cut, colours, materials and details, plus shoes and \
             accessories. Do not describe the person wearing it or the background."
        }
        RefRole::Prop => {
            "Describe only the object: what it is, its shape and size, colours, materials and details. Leave out \
             the background and any people."
        }
        RefRole::Style => {
            "Describe only the look, not the content: the colour grade and palette, the light (quality, \
             direction, contrast), the lens and depth of field, grain or texture, and the overall style (for \
             example 35mm film, glossy commercial, 2D anime). Do not describe the people or objects."
        }
        RefRole::FirstFrame | RefRole::Keyframe => concat!(
            "Describe exactly what this frame shows: who is in it (apparent age range, hair, clothing), their \
             position in the frame, the framing (close-up, medium or wide shot), the camera angle and height, and \
             the setting with its light.",
            pose_asked_next!()
        ),
        RefRole::Who => {
            "In two to six words, say only what the main subject is: its kind, with the apparent age and sex \
             where it is a person (for example: a young woman, a middle-aged man, a ginger cat, a small silver \
             robot). Nothing else: no face, hair, body, clothes, pose or place, and no full sentence."
        }
        RefRole::Storyboard => {
            "Describe the storyboard: how many panels, and for each panel in order its framing, subject and \
             action, in one paragraph."
        }
        RefRole::VideoMotion => {
            "The picture holds three frames of ONE shot of a video, in time order (left to right, or top to \
             bottom). Write at most 45 words about what the person does across the shot, as one continuous moment \
             in the present tense, and never mention frames, panels or the picture. Say in order: where the arms \
             and hands are and how they move, head turns and where it looks, turns of the body, hip sways, steps \
             (only when the feet clearly move to a new spot, else it stands in place), and its expression. Call \
             it \"the subject\". Never describe the shot size or the camera (they are found separately), its \
             face, hair, body shape or clothes, and never name the ground, grass, water, sky or anything else \
             around it."
        }
        RefRole::VideoShot => {
            "The picture holds three frames of ONE shot of a video, in time order (left to right, or top to \
             bottom). Write at most 55 words about the shot as one continuous moment, in the present tense, and \
             never mention frames, panels or the picture. First what the person does, in order: arm and hand \
             movements, head turns and where it looks, turns of the body, hip sways, steps (only when the feet \
             clearly move to a new spot). Then the place and its light in a few words. Call it \"the subject\"; \
             leave out the shot size and the camera (they are found separately), and its face and clothes (they \
             are described elsewhere)."
        }
        RefRole::VideoCamera => {
            "The picture holds three frames of ONE shot of a video, in time order (left to right, or top to \
             bottom). Write at most 35 words about the camera only, in the present tense, and never mention frames \
             or the picture: the shot size from how much of the person is in view (head and shoulders = close-up; \
             down to the waist = medium shot; head to feet = wide full-body shot), the camera height (looking up \
             with mostly open sky behind = low angle), and the camera move - when the subject grows, shrinks or the \
             background slides between the frames it pushes in, pulls back, pans or tracks, else static. Do not \
             describe the people, what they do or the place."
        }
    }
}

/// How Bonsai looks at a picture: its thinking, temperature and token limit (the rest of
/// [`params`] is fixed). The default is [`params`]'s: thinking off, temperature [`TEMPERATURE`],
/// [`MAX_TOKENS`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub thinking: ThinkingMode,
    pub temperature: f32,
    /// Most new tokens, thinking included; `None`: [`Look::auto_max_tokens`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

impl Default for Look {
    fn default() -> Self {
        Self { thinking: crate::gen::DEFAULT_THINKING, temperature: TEMPERATURE, max_tokens: None }
    }
}

/// The range of a look's own token limit.
pub const LOOK_TOKENS: std::ops::RangeInclusive<u32> = 64..=16_384;

impl Look {
    /// Thinking [`crate::gen::DEFAULT_THINKING`], temperature [`TEMPERATURE`] and the automatic
    /// token limit (a limit equal to it counts as automatic).
    pub fn is_default(&self) -> bool {
        self.thinking == crate::gen::DEFAULT_THINKING
            && self.temperature == TEMPERATURE
            && self.own_max_tokens().is_none()
    }

    /// Thinking off, temperature [`TEMPERATURE`] and the automatic token limit: the only look
    /// before looks existed (the default until 2026-12-08), whose cache key has no tag.
    fn is_plain(&self) -> bool {
        self.thinking == ThinkingMode::Off && self.temperature == TEMPERATURE && self.own_max_tokens().is_none()
    }

    /// The token limit when it differs from [`Look::auto_max_tokens`].
    pub fn own_max_tokens(&self) -> Option<u32> {
        self.max_tokens.map(|_| self.max_tokens()).filter(|n| *n != self.auto_max_tokens())
    }

    /// The token limit without one of its own: [`MAX_TOKENS`] and room for the thinking before
    /// the description ([`thinking_room`]).
    pub fn auto_max_tokens(&self) -> u32 {
        MAX_TOKENS + thinking_room(self.thinking)
    }

    /// The token limit of the request.
    pub fn max_tokens(&self) -> u32 {
        self.max_tokens.map_or_else(|| self.auto_max_tokens(), |n| n.clamp(*LOOK_TOKENS.start(), *LOOK_TOKENS.end()))
    }

    /// The request's settings: [`params`] with this thinking, temperature and token limit.
    pub fn params(&self) -> GenParams {
        GenParams { thinking: self.thinking, temperature: self.temperature, max_tokens: self.max_tokens(), ..params() }
    }

    /// The part of a cache key that tells this look apart: empty for thinking off at the default
    /// temperature (so descriptions cached before looks existed still count), else `-high-t0.20`
    /// (`-m800` with its own limit).
    pub fn tag(&self) -> String {
        if self.is_plain() {
            return String::new();
        }
        let limit = self.own_max_tokens().map(|n| format!("-m{n}")).unwrap_or_default();
        format!("-{}-t{:.2}{limit}", self.thinking.as_str(), self.temperature)
    }

    /// "Thinking low · 0.50 · 4000 tokens" (empty for the default).
    pub fn label(&self) -> String {
        let mut parts = Vec::new();
        if self.thinking != crate::gen::DEFAULT_THINKING {
            parts.push(format!("Thinking {}", self.thinking.as_str()));
        }
        if self.temperature != TEMPERATURE {
            let temperature = format!("{:.2}", self.temperature);
            parts.push(if parts.is_empty() { format!("Temperature {temperature}") } else { temperature });
        }
        if let Some(n) = self.own_max_tokens() {
            parts.push(format!("{n} tokens"));
        }
        parts.join(" · ")
    }
}

/// New tokens a describe may think before it writes (a thinking Fix plan used 5,000 at Low).
pub fn thinking_room(thinking: ThinkingMode) -> u32 {
    match thinking {
        ThinkingMode::Off => 0,
        ThinkingMode::Low => 3_000,
        ThinkingMode::Medium => 5_000,
        ThinkingMode::High => 8_000,
    }
}

/// The plain settings of a describe request: thinking off, temperature 0.2, [`MAX_TOKENS`] (a
/// [`Look`] sets the thinking; the default look thinks at xhigh).
pub fn params() -> GenParams {
    GenParams {
        thinking: ThinkingMode::Off,
        temperature: TEMPERATURE,
        top_p: 0.9,
        top_k: 20,
        min_p: 0.05,
        max_tokens: MAX_TOKENS,
        seed: None,
        stream: true,
    }
}

/// The request for one picture: the system prompt, then the role's instruction with the picture.
pub fn messages(image: ImageAttachment, role: RefRole) -> Vec<ChatMessage> {
    let user = format!("{}\nThe picture is used as: {}.", instruction(role), role.label().to_ascii_lowercase());
    vec![ChatMessage::system(SYSTEM_PROMPT), ChatMessage::user(user).with_images(vec![image])]
}

/// `Err(NO_VISION)` when the server has no vision projector.
pub fn check_vision(props: &ServerProps) -> anyhow::Result<()> {
    if props.vision {
        Ok(())
    } else {
        bail!("{NO_VISION}")
    }
}

// ---------------------------------------------------------------------------------------------
// The pose of a picture
// ---------------------------------------------------------------------------------------------

/// The question after a person's description: the pose in fixed lines, with the positions the
/// models mixed up told apart by where the weight rests.
pub const POSE_QUESTION: &str = "Look only at how the subject in the picture is posed. If no person or creature is \
in the picture, answer only NONE. Else answer in exactly these seven lines, a few words each, and nothing else:
BODY: standing, standing bent forward, sitting, kneeling, crouching, lying or walking (pick one, or say the position in a few words)
TURNED: which way the chest and hips face: facing the camera, three-quarter, side view or back to the camera
HEAD: how the head is turned or tilted and where the eyes look
RIGHT HAND: where the subject's own right hand is and what it touches, or not visible
LEFT HAND: where the subject's own left hand is and what it touches, or not visible
LEGS: where the legs and feet are (straight or bent, together or apart, crossed, one knee raised), or not visible
EXPRESSION: the expression of the face
Tell the positions apart by where the weight rests: kneeling - on the knees, on the ground; standing \
bent forward - on the feet, the upper body leaning forward, the hands perhaps on the knees or thighs; crouching - \
squatting low on the feet; sitting - on the buttocks, on the ground or a seat, even with one leg folded flat on the \
ground or a hand propped behind. The back faces the camera also when the head turns to look over the shoulder. When \
the subject faces the camera, its right hand is on the left side of the picture.";

/// The lines of [`POSE_QUESTION`], in the order of the pose sentence. The first two are said
/// as they are ("standing bent forward, facing the camera"), the rest after their label.
const POSE_LINES: [&str; 7] = ["body", "turned", "head", "right hand", "left hand", "legs", "expression"];

/// Most new tokens of the pose answer (seven short lines).
pub const POSE_MAX_TOKENS: u32 = 200;

/// The description is followed by the pose question ([`POSE_QUESTION`]). A pose reference is
/// the pose question alone (its [`instruction`]). The request keeps the pose of a frame and a
/// pose reference; a person's pose is only shown with the description (the request leaves it out,
/// [`without_pose`]).
pub fn asks_pose(role: RefRole) -> bool {
    matches!(
        role,
        RefRole::Person | RefRole::SamePerson | RefRole::PersonAndPlace | RefRole::FirstFrame | RefRole::Keyframe
    )
}

/// The pose request: the description's request and answer, then [`POSE_QUESTION`] (the same
/// system prompt, text and picture first, so llama-server can reuse the picture it just read).
pub fn pose_messages(mut asked: Vec<ChatMessage>, description: &str) -> Vec<ChatMessage> {
    asked.push(ChatMessage::assistant(description));
    asked.push(ChatMessage::user(POSE_QUESTION));
    asked
}

/// Generation settings of the pose question: thinking xhigh with room for it, temperature 0,
/// seven short lines.
pub fn pose_params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: 0.0, max_tokens: POSE_MAX_TOKENS, ..params() })
}

/// The pose answer as one sentence: "Pose: standing bent forward, facing the camera; head:
/// tilted slightly, looking at the camera; right hand: on the right knee; ...". An answer without
/// the lines is kept as it is ("Pose: ..."); `None` when it is empty.
pub fn pose_sentence(answer: &str) -> Option<String> {
    if answer.trim().trim_end_matches('.').eq_ignore_ascii_case("none") {
        return None;
    }
    let mut found: Vec<(usize, String)> = Vec::new();
    for line in answer.lines() {
        let line = line.replace("**", "");
        let line = line.trim().trim_start_matches(['-', '*', '\u{2022}']).trim();
        let Some((label, value)) = line.split_once(':') else { continue };
        let label = label.trim().to_ascii_lowercase();
        let Some(index) = POSE_LINES.iter().position(|l| *l == label) else { continue };
        let value = value.trim();
        let value = value.strip_prefix("other:").unwrap_or(value).trim().trim_end_matches(['.', ' ']);
        // "HEAD: head tilted" -> "head: tilted".
        let value = strip_word(value, POSE_LINES[index]);
        if !value.is_empty() && !found.iter().any(|(i, _)| *i == index) {
            found.push((index, lower_first(value)));
        }
    }
    if found.is_empty() {
        let text = clean_description(answer);
        let text = text.strip_prefix(POSE_MARK).unwrap_or(&text).trim().trim_end_matches(['.', ' ']);
        return (!text.is_empty()).then(|| format!("{POSE_MARK} {}.", lower_first(text)));
    }
    found.sort_by_key(|(i, _)| *i);
    let mut parts = Vec::new();
    let stance: Vec<&str> = found.iter().filter(|(i, _)| *i < 2).map(|(_, v)| v.as_str()).collect();
    if !stance.is_empty() {
        parts.push(stance.join(", "));
    }
    parts.extend(found.iter().filter(|(i, _)| *i >= 2).map(|(i, v)| format!("{}: {v}", POSE_LINES[*i])));
    Some(format!("{POSE_MARK} {}.", parts.join("; ")))
}

/// `value` without a leading `label` ("head tilted" -> "tilted"), in any case.
fn strip_word<'a>(value: &'a str, label: &str) -> &'a str {
    match value.get(..label.len()) {
        Some(start) if start.eq_ignore_ascii_case(label) && value[label.len()..].starts_with(' ') => {
            value[label.len()..].trim_start()
        }
        _ => value,
    }
}

/// `text` ending with a full stop (kept as it is when it ends with one, "!" or "?").
fn with_full_stop(text: &str) -> String {
    let text = text.trim_end();
    if text.is_empty() || text.ends_with(['.', '!', '?']) {
        text.to_string()
    } else {
        format!("{text}.")
    }
}

/// "Standing" -> "standing" (a word in capitals such as "OK" keeps its case).
fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(_), Some(second)) if second.is_uppercase() => text.to_string(),
        (Some(first), _) => first.to_lowercase().chain(text[first.len_utf8()..].chars()).collect(),
        (None, _) => String::new(),
    }
}

/// Describe one picture for `role` (not a video role), in one conversation so llama-server reads
/// the picture once: the role's description; for a person or a frame ([`asks_pose`]) the pose
/// question, whose answer replaces any pose the description gave ([`pose_sentence`]); for a
/// person ([`looks_closer`]) then the close-up: the box of the face ([`FACE_BOX_QUESTION`]), that
/// part cut from the picture and enlarged ([`close_up_region`]), asked about on its own in fixed
/// lines ([`HEAD_QUESTION`], [`head_facts`]), and the description written again with those facts
/// ([`merge_question`], kept only when it is about as long, [`accept_rewrite`]). The picture is
/// sent at full detail ([`ImageAttachment::for_description`]). `ask` sends one request (the app
/// streams it, the CLI prints it); `fail` turns an error into the caller's.
pub fn describe_picture<E>(
    path: &Path,
    role: RefRole,
    look: Look,
    model: &str,
    mut ask: impl FnMut(&[ChatMessage], &GenParams) -> Result<ChatResult, E>,
    fail: impl Fn(anyhow::Error) -> E,
) -> Result<Described, E> {
    let image = ImageAttachment::for_description(path).map_err(&fail)?;
    let size = image.dimensions();
    let mut talk = messages(image, role);
    let result = ask(&talk, &look.params())?;
    let mut described = finish(path, role, &result, model).map_err(&fail)?;
    if role == RefRole::Pose {
        // The answer is the pose question's lines (one paragraph when it gave none).
        if let Some(pose) = pose_sentence(&result.content) {
            described.description = pose;
        }
        return Ok(described);
    }
    if !asks_pose(role) {
        return Ok(described);
    }
    let mut looks = without_pose(&described.description).to_string();
    talk = pose_messages(talk, &described.description);
    let answer = ask(&talk, &pose_params())?;
    described.elapsed_ms += answer.elapsed_ms;
    talk.push(ChatMessage::assistant(answer.content.clone()));
    let pose = pose_sentence(&answer.content);
    if looks_closer(role) {
        talk.push(ChatMessage::user(FACE_BOX_QUESTION));
        let answer = ask(&talk, &box_params())?;
        described.elapsed_ms += answer.elapsed_ms;
        talk.push(ChatMessage::assistant(answer.content.clone()));
        let (width, height) = size.unwrap_or((1000, 1000));
        let region = parse_box(&answer.content, width, height).and_then(close_up_region);
        // A part that cannot be cut is no reason to fail the description.
        let close_up =
            region.and_then(|r| ImageAttachment::crop_for_description(path, r.left, r.top, r.right, r.bottom).ok());
        if let Some(close_up) = close_up {
            // A fresh look, without the description to lean on (asked in the same talk, Bonsai
            // kept its own words: "dark brown eyes" for grey ones, no headband).
            let fresh = vec![ChatMessage::user(HEAD_QUESTION).with_images(vec![close_up]).images_first()];
            let answer = ask(&fresh, &head_params())?;
            described.elapsed_ms += answer.elapsed_ms;
            if let Some(facts) = head_facts(&answer.content) {
                talk.push(ChatMessage::user(merge_question(&facts)));
                let answer = ask(&talk, &look.params())?;
                described.elapsed_ms += answer.elapsed_ms;
                let mut again = clean_description(&answer.content);
                if answer.finish_reason == "length" {
                    again = without_cut_sentence(&again).to_string();
                }
                if accept_rewrite(&looks, without_pose(&again)) {
                    looks = without_pose(&again).to_string();
                }
            }
        }
    }
    described.description = match pose {
        Some(pose) => format!("{} {pose}", with_full_stop(&looks)),
        None => looks,
    };
    Ok(described)
}

// ---------------------------------------------------------------------------------------------
// The close-up of a person's head
// ---------------------------------------------------------------------------------------------

/// The question for the box of the face, asked after the pose (the face: asked for the head and
/// hair, Bonsai's box took in a ponytail down the back, and the close-up was 38% of the picture).
/// Qwen-VL models give boxes in thousandths of the picture; a model that answers in pixels is
/// understood too ([`parse_box`]).
pub const FACE_BOX_QUESTION: &str = "Give the box around the subject's face as four whole numbers from 0 to 1000 - \
left, top, right, bottom, as parts of the picture's width and height - and nothing else, like: 410 90 560 260. If no \
face is visible, answer NONE.";

/// The question with the close-up, asked on its own (the picture first, no system prompt). In
/// the reviews of 2026-11-17 the descriptions missed or got wrong mostly small things at the
/// head: thin see-through bangs ("no bangs"), grey eyes ("dark eyes"), a pink headband
/// ("white"), lip colour. Looking at the close-up afresh, Bonsai saw the wispy bangs, the
/// grey-green eyes and the pink headband it had missed.
pub const HEAD_QUESTION: &str = "Look closely at this close-up of the subject's face. Answer in exactly these lines, \
a few words each, and nothing else. Say only what you see clearly; when a detail is too small or hidden to tell, \
write unclear.
HAIR: colour, and how it is worn
BANGS: hair that falls over the forehead - none, or how it looks (full, wispy, see-through); loose strands at the temples or cheeks are not bangs
EYES: the colour of the irises
LIPS: colour and finish
ON THE HEAD: headbands, clips, bows or ribbons with their colours, or none
EARRINGS: what they look like, or none visible
SKIN: tone and finish";

/// The labels of [`HEAD_QUESTION`]'s lines. No necklace: the close-up is the face (a part down to
/// the shoulders for it took in arms and chest, and its pendant shapes were guesses: "key",
/// "teardrop" for a small drop, 2026-11-17); the necklace comes from the whole picture.
const HEAD_LINES: [&str; 7] = ["hair", "bangs", "eyes", "lips", "on the head", "earrings", "skin"];

/// The request to write the description again with the close-up's facts (in the description's
/// talk, after the pose and the box).
pub fn merge_question(facts: &str) -> String {
    format!("A closer look at the head, in an enlarged part of the picture, found:\n{facts}\n{MERGE_ASK}")
}

/// The ask of [`merge_question`] after the facts.
const MERGE_ASK: &str = "Write your first description again (the paragraph before the pose) with these head \
details: where it says otherwise, use these; add the ones it lacks. Keep everything else as it was, in the same order \
and about as long, as one plain paragraph without the pose.";

/// Most new tokens of the box answer (four numbers, or a short JSON).
pub const BOX_MAX_TOKENS: u32 = 60;
/// Most new tokens of the head answer (eight short lines).
pub const HEAD_MAX_TOKENS: u32 = 200;

/// A person's picture gets the close-up ([`FACE_BOX_QUESTION`], [`HEAD_QUESTION`]).
pub fn looks_closer(role: RefRole) -> bool {
    matches!(role, RefRole::Person | RefRole::SamePerson | RefRole::PersonAndPlace)
}

/// Generation settings of the box question: thinking xhigh with room for it, temperature 0, a
/// few tokens.
pub fn box_params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: 0.0, max_tokens: BOX_MAX_TOKENS, ..params() })
}

/// Generation settings of the head question: thinking xhigh with room for it, temperature 0,
/// eight short lines.
pub fn head_params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: 0.0, max_tokens: HEAD_MAX_TOKENS, ..params() })
}

/// The lines of [`HEAD_QUESTION`]'s answer that it asked for, as "hair: black, ponytail" (in the
/// question's order, markdown and list marks removed; "unclear" lines left out). `None` with fewer than three: the answer
/// is not what was asked, so the description is kept.
pub fn head_facts(answer: &str) -> Option<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    for line in answer.lines() {
        let line = line.replace("**", "");
        let line = line.trim().trim_start_matches(['-', '*', '\u{2022}']).trim();
        let Some((label, value)) = line.split_once(':') else { continue };
        let label = label.trim().to_ascii_lowercase();
        let Some(index) = HEAD_LINES.iter().position(|l| *l == label) else { continue };
        let value = value.trim().trim_end_matches(['.', ' ']);
        // "unclear": the close-up could not tell, so the description keeps what it said.
        let unclear = value.eq_ignore_ascii_case("unclear");
        if !value.is_empty() && !unclear && !found.iter().any(|(i, _)| *i == index) {
            found.push((index, value.to_string()));
        }
    }
    found.sort_by_key(|(i, _)| *i);
    (found.len() >= 3)
        .then(|| found.iter().map(|(i, v)| format!("{}: {v}", HEAD_LINES[*i])).collect::<Vec<_>>().join("\n"))
}

/// A box in parts of the picture's width and height (0 to 1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Region {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Region {
    fn width(&self) -> f32 {
        self.right - self.left
    }

    fn height(&self) -> f32 {
        self.bottom - self.top
    }
}

/// The box of [`FACE_BOX_QUESTION`]'s answer: its last four numbers ("310 80 620 400",
/// `[310, 80, 620, 400]`, `{"bbox_2d": [...]}`), in thousandths, or in pixels of the `width` x
/// `height` picture sent when one is over 1000. `None` for NONE, fewer numbers or a box under 3%
/// of the picture across.
pub fn parse_box(answer: &str, width: u32, height: u32) -> Option<Region> {
    let numbers: Vec<f32> = answer
        .split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter_map(|s| s.trim_matches('.').parse::<f32>().ok())
        .collect();
    let [l, t, r, b] = numbers.get(numbers.len().checked_sub(4)?..)? else { return None };
    let (sx, sy) =
        if [l, t, r, b].iter().any(|v| **v > 1000.0) { (width as f32, height as f32) } else { (1000.0, 1000.0) };
    let unit = |v: f32, scale: f32| (v / scale.max(1.0)).clamp(0.0, 1.0);
    let region = Region {
        left: unit(l.min(*r), sx),
        top: unit(t.min(*b), sy),
        right: unit(l.max(*r), sx),
        bottom: unit(t.max(*b), sy),
    };
    (region.width() >= 0.03 && region.height() >= 0.03).then_some(region)
}

/// The part cut for the close-up around the `face` box: the face with the hair around it, the
/// ears (earrings), a little above (a headband) and a little below (the chin and neck) - no
/// shoulders, arms or chest, so the enlargement goes to the face. Bonsai's face boxes were loose
/// (on the test pictures up to 1.7 times the face each way, but always around it), so it is
/// widened only a little. `None` when the part is half the picture or more: the picture is a
/// close-up already.
pub fn close_up_region(face: Region) -> Option<Region> {
    let (w, h) = (face.width(), face.height());
    let part = Region {
        left: (face.left - 0.25 * w).max(0.0),
        top: (face.top - 0.2 * h).max(0.0),
        right: (face.right + 0.25 * w).min(1.0),
        bottom: (face.bottom + 0.35 * h).min(1.0),
    };
    (part.width() * part.height() < 0.5).then_some(part)
}

/// The description written again with the close-up is kept when it has from 70% to 150% of the
/// first one's words (a much shorter or longer answer lost or invented parts) and still has at
/// least 85% of its longer words (five letters or more): the close-up changes a few head details,
/// the rest stays. On the test pictures good rewrites kept 91% to 100%; one that dropped the
/// whole place sentence kept 77% at 85% of the length (Bonsai PQ2, 2026-11-17).
pub fn accept_rewrite(first: &str, again: &str) -> bool {
    let (a, b) = (first.split_whitespace().count(), again.split_whitespace().count());
    let long_words = |text: &str| -> std::collections::HashSet<String> {
        text.split(|c: char| !c.is_alphabetic()).filter(|w| w.chars().count() >= 5).map(str::to_lowercase).collect()
    };
    let (before, after) = (long_words(first), long_words(again));
    let kept = before.iter().filter(|w| after.contains(*w)).count();
    b > 0 && b * 10 >= a * 7 && b * 10 <= a * 15 && kept * 100 >= before.len() * 85
}

// ---------------------------------------------------------------------------------------------
// The framing of a video shot
// ---------------------------------------------------------------------------------------------

/// The system prompt of the question over a shot's start, middle and end frames.
pub const FRAMING_SYSTEM_PROMPT: &str = "You look at frames of one video shot and answer exactly in the format \
asked: one line of letters per frame, no other words.";

/// The question about a shot's middle frame. Sent after the picture and without a system prompt:
/// so Bonsai called the test clip's head-to-ankles shot whole-body (with a system prompt or the
/// text first it said thighs), and saw its low-angle shot (only at 1024 px).
pub const MIDDLE_QUESTION: &str = "Look at the person in this video frame and answer with letters only.
1. How much of the person is in the frame?
A head and shoulders
B down to the waist
C down to the thighs or knees
D head to feet, the whole body
2. Which way does the person face the camera?
E front
F three-quarter
G side
H back, seen from behind
3. Where is the camera?
I below the person, looking up
J at eye level
K above the person, looking down
Answer like: C F J";

/// The answer choices of the framing question: shot size A-D, facing E-H, camera height I-K.
const FRAMING_CHOICES: &str = "How much of the person is in the picture? A head and shoulders, B down to the \
waist, C down to the thighs or knees, D head to feet, the whole body.
Which way does the person face the camera? E front, F three-quarter, G side, H back, seen from behind.
Where is the camera? I below the person, looking up, J at eye level, K above the person, looking down.";

/// Most new tokens of a framing answer (three lines of `1: C F J`).
pub const FRAMING_MAX_TOKENS: u32 = 40;

/// How much of the person a frame shows, tightest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ShotSize {
    CloseUp,
    Waist,
    Thighs,
    Full,
}

impl ShotSize {
    fn words(self) -> &'static str {
        match self {
            ShotSize::CloseUp => "close-up of the head and shoulders",
            ShotSize::Waist => "medium close-up from the waist up",
            ShotSize::Thighs => "medium shot from the thighs up",
            ShotSize::Full => "wide full-body shot",
        }
    }
}

/// Which way the person faces the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Facing {
    Front,
    ThreeQuarter,
    Side,
    Back,
}

impl Facing {
    fn words(self) -> &'static str {
        match self {
            Facing::Front => "facing the camera",
            Facing::ThreeQuarter => "at a three-quarter angle",
            Facing::Side => "in side view",
            Facing::Back => "from behind (rear view)",
        }
    }
}

/// Where the camera is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Height {
    Low,
    Level,
    High,
}

impl Height {
    fn words(self) -> &'static str {
        match self {
            Height::Low => "low angle looking up",
            Height::Level => "eye level",
            Height::High => "high angle looking down",
        }
    }
}

/// Bonsai's letters for one frame (a missing letter is `None`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameLetters {
    pub size: Option<ShotSize>,
    pub facing: Option<Facing>,
    pub height: Option<Height>,
}

/// The framing question for `count` frames of one shot.
pub fn framing_question(count: usize) -> String {
    let ask = match count {
        0 | 1 => "The picture is a frame of a video shot. Answer with three letters, like \"1: C F J\".".to_string(),
        n => format!(
            "The {n} pictures are frames of ONE shot of a video, in time order (start, middle, end). For each \
             picture, answer with three letters on its own line, like \"1: C F J\"."
        ),
    };
    format!("{ask}\n{FRAMING_CHOICES}")
}

/// The request about a shot's middle frame: no system prompt, the picture before
/// [`MIDDLE_QUESTION`].
pub fn middle_messages(frame: ImageAttachment) -> Vec<ChatMessage> {
    vec![ChatMessage::user(MIDDLE_QUESTION).with_images(vec![frame]).images_first()]
}

/// The request about a shot's start, middle and end frames: its own system prompt, the question
/// with the frames (Bonsai kept the size letter steadier with all three in one request).
pub fn framing_messages(frames: Vec<ImageAttachment>) -> Vec<ChatMessage> {
    vec![
        ChatMessage::system(FRAMING_SYSTEM_PROMPT),
        ChatMessage::user(framing_question(frames.len())).with_images(frames),
    ]
}

/// Generation settings of the framing question: thinking xhigh with room for it, temperature 0,
/// a few tokens.
pub fn framing_params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: 0.0, max_tokens: FRAMING_MAX_TOKENS, ..params() })
}

/// The letters of each answer line that has any (`1: C F J`, `C, F, J`): the first size, facing
/// and height letter of the line.
pub fn parse_framing(answer: &str) -> Vec<FrameLetters> {
    answer
        .lines()
        .filter_map(|line| {
            // Only lone capital letters after the line's number: "1: C F J", not the C of "Camera".
            let line = line.split_once(':').map_or(line, |(_, rest)| rest);
            let mut f = FrameLetters::default();
            for word in line.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| w.len() == 1) {
                match word {
                    "A" => f.size = f.size.or(Some(ShotSize::CloseUp)),
                    "B" => f.size = f.size.or(Some(ShotSize::Waist)),
                    "C" => f.size = f.size.or(Some(ShotSize::Thighs)),
                    "D" => f.size = f.size.or(Some(ShotSize::Full)),
                    "E" => f.facing = f.facing.or(Some(Facing::Front)),
                    "F" => f.facing = f.facing.or(Some(Facing::ThreeQuarter)),
                    "G" => f.facing = f.facing.or(Some(Facing::Side)),
                    "H" => f.facing = f.facing.or(Some(Facing::Back)),
                    "I" => f.height = f.height.or(Some(Height::Low)),
                    "J" => f.height = f.height.or(Some(Height::Level)),
                    "K" => f.height = f.height.or(Some(Height::High)),
                    _ => {}
                }
            }
            (f != FrameLetters::default()).then_some(f)
        })
        .collect()
}

/// The answer most frames give (a tie: the middle frame's, else the earliest).
fn most<T: Copy + PartialEq>(values: &[Option<T>]) -> Option<T> {
    let given: Vec<T> = values.iter().flatten().copied().collect();
    let count = |v: T| given.iter().filter(|&&g| g == v).count();
    let best = given.iter().map(|&v| count(v)).max()?;
    let middle = values.get(values.len() / 2).copied().flatten().filter(|&m| count(m) == best);
    middle.or_else(|| given.iter().copied().find(|&v| count(v) == best))
}

/// The framing of a shot in words, for the front of the shot's line: "medium shot from the
/// thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot".
/// `frames` (start, middle, end) give the move: a size at the end other than at the start (in
/// tests Bonsai kept the size letter when the person only turned or swayed), and then both
/// sizes. Else the size is the `middle` frame's; facing and height are the middle frame's, or
/// what most frames show. `None` without any size.
pub fn framing_text(middle: Option<FrameLetters>, frames: &[FrameLetters]) -> Option<String> {
    let sizes: Vec<ShotSize> = frames.iter().filter_map(|f| f.size).collect();
    let moved = match (sizes.first(), sizes.last()) {
        (Some(&first), Some(&last)) if first != last => Some((first, last)),
        _ => None,
    };
    let size = match moved {
        Some((first, _)) => first,
        None => middle.and_then(|m| m.size).or_else(|| sizes.first().copied())?,
    };
    let mut parts = vec![size.words().to_string()];
    let facings: Vec<Option<Facing>> = frames.iter().map(|f| f.facing).collect();
    if let Some(facing) = middle.and_then(|m| m.facing).or_else(|| most(&facings)) {
        parts.push(facing.words().to_string());
    }
    let heights: Vec<Option<Height>> = frames.iter().map(|f| f.height).collect();
    if let Some(height) = middle.and_then(|m| m.height).or_else(|| most(&heights)) {
        parts.push(height.words().to_string());
    }
    let text = parts.join(", ");
    Some(match moved {
        Some((first, last)) if last > first => format!("{text}; the camera pulls back to a {}", last.words()),
        Some((_, last)) => format!("{text}; the camera pushes in to a {}", last.words()),
        None => format!("{text}, steady framing"),
    })
}

/// The shot's text: the framing, then what happens (either may be missing).
pub fn with_framing(framing: Option<&str>, action: &str) -> String {
    let action = action.trim();
    match framing.map(str::trim).filter(|f| !f.is_empty()) {
        None => action.to_string(),
        Some(framing) if action.is_empty() => format!("{}.", capitalize(framing)),
        Some(framing) => format!("{}. {}", capitalize(framing), capitalize(action)),
    }
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

/// Describe one shot of a reference video from its still `strip` (a role of
/// [`RefRole::video_roles`]): the framing of its middle frame ([`crate::video::middle_frame_of`]),
/// the sizes of its start, middle and end frames ([`crate::video::frames_of`]), then - except for
/// a camera reference whose framing was found - the role's description of the strip, with `look`
/// (the framing questions keep [`framing_params`]: their answer is a few letters). `ask` sends one request (the app streams it, the CLI
/// prints it); `fail` turns an error into the caller's.
pub fn describe_shot<E>(
    strip: &Path,
    role: RefRole,
    look: Look,
    model: &str,
    mut ask: impl FnMut(&[ChatMessage], &GenParams) -> Result<ChatResult, E>,
    fail: impl Fn(anyhow::Error) -> E,
) -> Result<Described, E> {
    let mut elapsed_ms = 0;
    let mut last: Option<ChatResult> = None;
    let mut middle = None;
    if let Some(frame) = crate::video::middle_frame_of(strip) {
        let image = ImageAttachment::from_file(&frame).map_err(&fail)?;
        let result = ask(&middle_messages(image), &framing_params())?;
        elapsed_ms += result.elapsed_ms;
        middle = parse_framing(&result.content).first().copied();
        last = Some(result);
    }
    let mut sizes = Vec::new();
    let frames = crate::video::frames_of(strip);
    if frames.len() > 1 {
        let images = frames.iter().map(|f| ImageAttachment::from_file(f)).collect::<anyhow::Result<Vec<_>>>();
        let result = ask(&framing_messages(images.map_err(&fail)?), &framing_params())?;
        elapsed_ms += result.elapsed_ms;
        sizes = parse_framing(&result.content);
        last = Some(result);
    }
    let framing = framing_text(middle, &sizes);
    let action = if framing.is_some() && role == RefRole::VideoCamera {
        String::new()
    } else {
        let image = ImageAttachment::from_file(strip).map_err(&fail)?;
        let result = ask(&messages(image, role), &look.params())?;
        elapsed_ms += result.elapsed_ms;
        let described = finish(strip, role, &result, model).map_err(&fail)?;
        last = Some(result);
        described.description
    };
    let last = last.unwrap_or_default();
    Ok(Described {
        path: strip.to_path_buf(),
        role,
        description: with_framing(framing.as_deref(), &action),
        model: model.to_string(),
        created: now_text(),
        cached: false,
        elapsed_ms,
        timings: last.timings,
        finish_reason: last.finish_reason,
    })
}

/// Lead-ins Bonsai may still start with (compared in lower case, longest first per start).
const LEAD_INS: &[&str] = &[
    "here is a description of the picture:",
    "here is a description of the image:",
    "here is the description:",
    "description:",
    "this image shows",
    "this image depicts",
    "this picture shows",
    "this picture depicts",
    "this photo shows",
    "this photograph shows",
    "this frame shows",
    "the image shows",
    "the image depicts",
    "the picture shows",
    "the picture depicts",
    "the photo shows",
    "the photograph shows",
    "the frame shows",
    "in this image,",
    "in this picture,",
    "in this photo,",
    "in the image,",
    "in the picture,",
    "this is a picture of",
    "this is a photo of",
    "this is an image of",
    "the image is",
    "the picture is",
];

/// One plain paragraph from Bonsai's answer: no code fences, headings, list marks, bold, quotes or
/// "This image shows" lead-ins; whitespace collapsed; a leading article in lower case ("a woman ...",
/// ready for `Ref 1: a woman ... (person).`).
pub fn clean_description(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("```")).collect();
    // Heading lines ("# Person") are titles, not description - unless there is nothing else.
    let only_headings = lines.iter().all(|l| l.starts_with('#'));
    let mut parts: Vec<String> = Vec::new();
    for line in lines {
        if line.starts_with('#') && !only_headings {
            continue;
        }
        let mut line = line.trim_start_matches('#').trim_start();
        line = strip_list_mark(line);
        if !line.is_empty() {
            parts.push(line.to_string());
        }
    }
    let mut out = parts.join(" ").replace("**", "").replace("__", "").replace('`', "");
    out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    loop {
        let before = out.len();
        out = strip_quotes(&out).to_string();
        out = strip_lead_in(&out).to_string();
        if out.len() == before {
            break;
        }
    }
    lower_article(out.trim())
}

/// `- `, `* `, `• `, `1. `, `1) ` at the start of a line.
fn strip_list_mark(line: &str) -> &str {
    for mark in ["- ", "* ", "• ", "+ "] {
        if let Some(rest) = line.strip_prefix(mark) {
            return rest.trim_start();
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && digits <= 2 {
        let rest = &line[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return rest.trim_start();
        }
    }
    line
}

/// Quotes around the whole text.
fn strip_quotes(text: &str) -> &str {
    let text = text.trim();
    for (open, close) in [('"', '"'), ('\u{201c}', '\u{201d}'), ('\'', '\''), ('\u{2018}', '\u{2019}')] {
        if let Some(inner) = text.strip_prefix(open).and_then(|t| t.strip_suffix(close)) {
            return inner.trim();
        }
    }
    // A quote only at the start (the answer was cut) or only at the end.
    text.trim_start_matches(['"', '\u{201c}']).trim_end_matches(['"', '\u{201d}']).trim()
}

/// `text` without a leading "This image shows" (and a following "a picture of" / ":").
fn strip_lead_in(text: &str) -> &str {
    let lower = text.to_ascii_lowercase();
    for lead in LEAD_INS {
        if lower.starts_with(lead) {
            let rest = text[lead.len()..].trim_start_matches([' ', ':', ',']).trim_start();
            return rest;
        }
    }
    text
}

/// "A woman ..." -> "a woman ..." (only articles: names and other words keep their case).
fn lower_article(text: &str) -> String {
    for article in ["A ", "An ", "The "] {
        if let Some(rest) = text.strip_prefix(article) {
            return format!("{}{rest}", article.to_ascii_lowercase());
        }
    }
    text.to_string()
}

/// A description cut at the token limit, without its unfinished last sentence (kept whole when
/// it has no finished sentence).
fn without_cut_sentence(text: &str) -> &str {
    match text.rfind(['.', '!', '?']) {
        Some(end) if end > text.len() / 3 => &text[..=end],
        _ => text,
    }
}

// ---------------------------------------------------------------------------------------------
// Result and cache
// ---------------------------------------------------------------------------------------------

/// A picture's description (from Bonsai or the cache).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Described {
    /// The picture file.
    pub path: PathBuf,
    pub role: RefRole,
    /// The cleaned paragraph.
    pub description: String,
    /// The model that wrote it (GGUF file name), when known.
    pub model: String,
    /// When it was written (local time, `2026-10-28 14:03:12`).
    pub created: String,
    /// It came from the cache (no request was sent).
    pub cached: bool,
    /// Time of the request (0 from the cache).
    pub elapsed_ms: u64,
    /// llama-server's numbers (`None` from the cache).
    pub timings: Option<Timings>,
    /// `stop`, or `length` when it hit [`MAX_TOKENS`] (then the cut sentence is dropped).
    pub finish_reason: String,
}

/// The finished request as a [`Described`]: the answer cleaned (an empty one is an error).
pub fn finish(path: &Path, role: RefRole, result: &ChatResult, model: &str) -> anyhow::Result<Described> {
    let mut description = clean_description(&result.content);
    if result.finish_reason == "length" {
        description = without_cut_sentence(&description).to_string();
    }
    if description.is_empty() && result.finish_reason == "length" && !result.reasoning.trim().is_empty() {
        bail!(
            "The model's thinking used every token before it described {}: lower its Thinking or raise its Max tokens, then try again",
            path.display()
        );
    }
    if description.is_empty() {
        bail!(
            "The model gave no description of {} (finish reason: {}) - try again or describe it in words",
            path.display(),
            if result.finish_reason.is_empty() { "unknown" } else { result.finish_reason.as_str() }
        );
    }
    Ok(Described {
        path: path.to_path_buf(),
        role,
        description,
        model: model.to_string(),
        created: now_text(),
        cached: false,
        elapsed_ms: result.elapsed_ms,
        timings: result.timings.clone(),
        finish_reason: result.finish_reason.clone(),
    })
}

fn now_text() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 8 hex digits of the texts Bonsai gets for `role`: the system prompt and the instruction, and
/// for a video shot also the framing questions.
/// How much of a picture a description sees, part of its cache tag (a change makes old
/// descriptions be made again).
const PICTURE_DETAIL: &str = "picture at full detail, 1 to 3.5 megapixels";

pub fn asked_tag(role: RefRole) -> String {
    let mut hasher = Sha256::new();
    hasher.update(SYSTEM_PROMPT);
    hasher.update(instruction(role));
    if RefRole::video_roles().contains(&role) {
        hasher.update(MIDDLE_QUESTION);
        hasher.update(framing_question(3));
    } else {
        // A picture is described at full detail (ImageAttachment::for_description) since
        // 2026-11-17: descriptions made from the 1024 px copy are not reused.
        hasher.update(PICTURE_DETAIL);
    }
    if asks_pose(role) {
        hasher.update(POSE_QUESTION);
    }
    if looks_closer(role) {
        hasher.update(FACE_BOX_QUESTION);
        hasher.update(HEAD_QUESTION);
        hasher.update(MERGE_ASK);
    }
    hasher.finalize().iter().take(4).map(|b| format!("{b:02x}")).collect()
}

/// One cache file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CacheEntry {
    pub description: String,
    pub model: String,
    pub created: String,
}

/// Descriptions by picture content and role: `<dir>\<sha256 of the file bytes>-<role id>-<asked>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DescriptionCache {
    pub dir: PathBuf,
}

impl DescriptionCache {
    /// The cache in `config_dir()\descriptions`.
    pub fn open() -> Self {
        Self::in_dir(crate::config::config_dir().join(CACHE_DIR))
    }

    /// A cache in `dir` (tests).
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The key of a picture's bytes, role and look: `<sha256 hex>-<role id>-<asked><look>`,
    /// `asked` from the texts Bonsai gets for the role ([`asked_tag`]), so a changed instruction
    /// asks again, and [`Look::tag`] (empty for the default look).
    pub fn key(bytes: &[u8], role: RefRole, look: Look) -> String {
        let digest = Sha256::digest(bytes);
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        format!("{hex}-{}-{}{}", role.id(), asked_tag(role), look.tag())
    }

    /// The key of a picture file (it is read).
    pub fn key_for_file(path: &Path, role: RefRole, look: Look) -> anyhow::Result<String> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        Ok(Self::key(&bytes, role, look))
    }

    fn file(&self, key: &str) -> PathBuf {
        self.dir.join(format!("{key}.json"))
    }

    /// The entry for `key` (`None` when missing, unreadable or empty).
    pub fn get(&self, key: &str) -> Option<CacheEntry> {
        let text = std::fs::read_to_string(self.file(key)).ok()?;
        let entry: CacheEntry = serde_json::from_str(&text).ok()?;
        (!entry.description.trim().is_empty()).then_some(entry)
    }

    /// Store `entry` under `key` (written through a temp file).
    pub fn put(&self, key: &str, entry: &CacheEntry) -> anyhow::Result<()> {
        std::fs::create_dir_all(&self.dir).with_context(|| format!("creating {}", self.dir.display()))?;
        let path = self.file(key);
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(entry)?;
        std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, &path).with_context(|| format!("writing {}", path.display()))
    }

    /// The cached description of a picture file, role and look, as a [`Described`].
    pub fn lookup(&self, path: &Path, role: RefRole, look: Look) -> Option<Described> {
        let key = Self::key_for_file(path, role, look).ok()?;
        let entry = self.get(&key)?;
        Some(Described {
            path: path.to_path_buf(),
            role,
            description: entry.description,
            model: entry.model,
            created: entry.created,
            cached: true,
            elapsed_ms: 0,
            timings: None,
            finish_reason: "cache".to_string(),
        })
    }

    /// Remember a new description of a picture file, written with `look` (a failure only means it
    /// is asked again).
    pub fn store(&self, described: &Described, look: Look) -> anyhow::Result<()> {
        let key = Self::key_for_file(&described.path, described.role, look)?;
        let entry = CacheEntry {
            description: described.description.clone(),
            model: described.model.clone(),
            created: described.created.clone(),
        };
        self.put(&key, &entry)
    }
}

/// Put a finished description into a reference: when its text is empty, still Bonsai's own, or
/// still `replaces` (the text it had when the user asked for the description). Text the user typed
/// since is never overwritten: returns false then (offer the description instead).
pub fn apply(r: &mut crate::request::RefImage, description: &str, replaces: &str) -> bool {
    let current = r.description.trim();
    if !(r.may_auto_describe() || current == replaces.trim()) {
        return false;
    }
    r.description = description.to_string();
    r.auto_description = Some(description.to_string());
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::RefImage;

    #[test]
    fn video_shot_stills_get_their_own_instructions() {
        for &role in RefRole::video_roles() {
            assert!(instruction(role).contains("frames of ONE shot of a video, in time order"), "{role}");
            assert!(instruction(role).contains("never mention frames"), "{role}");
            assert_eq!(role.id().parse::<RefRole>().expect("id"), role);
            assert!(!RefRole::all().contains(&role), "{role} is not a picture role");
        }
        assert!(instruction(RefRole::VideoMotion).contains("never name the ground, grass, water, sky"));
        // The framing comes from the framing questions, not from the strip.
        assert!(instruction(RefRole::VideoMotion).contains("Never describe the shot size or the camera"));
        assert!(instruction(RefRole::VideoShot).contains("leave out the shot size and the camera"));
        assert!(instruction(RefRole::Person).contains("how slim or full the chest or bust, waist, hips and thighs are"));
        // What Claude's lines had and Bonsai's lacked: how the hair is worn, eyes, shoes, nail colours.
        for role in [RefRole::Person, RefRole::SamePerson, RefRole::PersonAndPlace] {
            let asked = instruction(role);
            assert!(asked.contains("how it is worn (loose down the back") && asked.contains("eyes and lips"), "{role}");
            assert!(asked.contains("the shoes, or \"feet not visible\"") && asked.contains("nail art"), "{role}");
            assert!(asked.contains("one piece (a dress, a suit) or separate pieces"), "{role}");
            // For anyone, and only what is there (a man was given "no earrings, no visible nails").
            assert!(
                asked.contains("\"a 50-year-old man\"") && asked.contains("any jewellery with its shapes"),
                "{role}"
            );
            assert!(asked.contains("Say only what is there: no \"no earrings\""), "{role}");
            assert!(asked.contains("or \"nails not visible\" when the hands are hidden"), "{role}");
            assert!(asked.contains("With more than one person, describe each in turn"), "{role}");
        }
        assert!(instruction(RefRole::PersonAndPlace).contains("Then the place around them"));
        assert!(instruction(RefRole::Person).contains("Leave out the background."));
        for role in [RefRole::Person, RefRole::SamePerson, RefRole::PersonAndPlace] {
            assert!(
                instruction(role).ends_with("Leave out the pose and the expression: they are asked next."),
                "{role}"
            );
            assert!(asks_pose(role), "{role}");
        }
        assert!(!asks_pose(RefRole::Place) && !asks_pose(RefRole::Pose) && !asks_pose(RefRole::VideoMotion));
        // A frame's pose is asked next too; a pose reference is the pose question itself.
        for role in [RefRole::FirstFrame, RefRole::Keyframe] {
            assert!(asks_pose(role) && instruction(role).ends_with("they are asked next."), "{role}");
        }
        assert_eq!(instruction(RefRole::Pose), POSE_QUESTION);
        assert!(instruction(RefRole::VideoShot).contains("the place and its light"));
        assert!(instruction(RefRole::VideoCamera).contains("about the camera only"));
    }

    #[test]
    fn the_pose_sentence_can_be_left_out() {
        let d = "a woman with long black hair in a low ponytail, an orange bikini. Pose: standing in a three-quarter \
                 back view, one hand raised to the chin.";
        assert_eq!(without_pose(d), "a woman with long black hair in a low ponytail, an orange bikini.");
        assert_eq!(without_pose("a woman in a red dress"), "a woman in a red dress");
        assert_eq!(without_pose("Pose: kneeling on the sand."), "Pose: kneeling on the sand.", "only the pose");
    }

    #[test]
    fn the_pose_answer_becomes_one_sentence() {
        // Lines in any order, with markdown and a trailing full stop; an unknown line is ignored.
        let answer =
            "**BODY:** Standing bent forward\nTURNED: facing the camera\nHEAD: head tilted slightly, looking at \
                      the camera.\n- RIGHT HAND: resting on the right knee\nLEFT HAND: resting on the left knee\nLEGS: \
                      knees slightly bent and close together\nEXPRESSION: soft, lips parted\nNOTE: none";
        assert_eq!(
            pose_sentence(answer).as_deref(),
            Some(
                "Pose: standing bent forward, facing the camera; head: tilted slightly, looking at the camera; right \
                 hand: resting on the right knee; left hand: resting on the left knee; legs: knees slightly bent and \
                 close together; expression: soft, lips parted."
            )
        );
        assert_eq!(
            pose_sentence("BODY: other: sitting on a low wall\nRIGHT HAND: not visible").as_deref(),
            Some("Pose: sitting on a low wall; right hand: not visible.")
        );
        // An answer without the lines is kept; an empty one gives nothing.
        assert_eq!(
            pose_sentence("Pose: Kneeling on the sand, hands on the thighs.").as_deref(),
            Some("Pose: kneeling on the sand, hands on the thighs.")
        );
        assert_eq!(pose_sentence("  "), None);
        // No one in the picture (a first frame of an empty street).
        assert_eq!(pose_sentence("NONE"), None);
        assert_eq!(pose_sentence(" None. "), None);
    }

    #[test]
    fn a_person_is_described_then_asked_the_pose() {
        let dir = std::env::temp_dir().join(format!("bh3-describe-pose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let picture = dir.join("her.png");
        image::RgbImage::new(64, 96).save(&picture).expect("png");
        let mut asked: Vec<Vec<ChatMessage>> = Vec::new();
        let answers = [
            "a 25-year-old woman with long black hair and no bangs Pose: kneeling.",
            "BODY: standing\nTURNED: side view",
            "400 100 600 300",
            "HAIR: black, ponytail\nBANGS: wispy\nEYES: grey\nON THE HEAD: none",
            "a 25-year-old woman with long black hair in a ponytail and wispy bangs, grey eyes",
        ];
        let ask = |messages: &[ChatMessage], _: &GenParams| -> Result<ChatResult, String> {
            asked.push(messages.to_vec());
            let content = answers[asked.len() - 1].to_string();
            Ok(ChatResult { content, finish_reason: "stop".into(), elapsed_ms: 10, ..ChatResult::default() })
        };
        let d = describe_picture(&picture, RefRole::Person, Look::default(), "m", ask, |e| e.to_string()).expect("ok");
        // The looks are written again with the close-up's facts; the pose the description gave is
        // replaced by the pose answer, not added next to it (and the looks end with a full stop).
        assert_eq!(
            d.description,
            "a 25-year-old woman with long black hair in a ponytail and wispy bangs, grey eyes. Pose: standing, side view."
        );
        assert_eq!(d.elapsed_ms, 50);
        assert_eq!(asked.len(), 5, "looks, pose, face box, close-up, looks again");
        // The pose and the box continue the description's talk (the picture is read once).
        assert_eq!(asked[1].len(), asked[0].len() + 2, "the same request, the answer, then the question");
        assert_eq!(asked[1][..asked[0].len()], asked[0][..]);
        assert_eq!(asked[2][..asked[1].len()], asked[1][..]);
        assert_eq!(asked[2].last().map(|m| m.content.as_str()), Some(FACE_BOX_QUESTION));
        // The close-up is asked about on its own: one message, the cut part and the head question.
        assert_eq!(asked[3].len(), 1);
        assert_eq!(asked[3][0].images.len(), 1);
        assert!(asked[3][0].images[0].path.is_none(), "a cut part, not the file");
        // The facts go back into the talk.
        assert_eq!(asked[4][..asked[2].len()], asked[2][..]);
        let merge = &asked[4].last().expect("merge").content;
        assert!(merge.contains("hair: black, ponytail\nbangs: wispy\neyes: grey\non the head: none"), "{merge}");
        // No face box, or a picture that is a close-up already: the first looks stay.
        for box_answer in ["NONE", "0 0 1000 1000"] {
            let answers = ["a woman with no bangs.", "BODY: standing", box_answer];
            let mut count = 0;
            let ask = |_: &[ChatMessage], _: &GenParams| -> Result<ChatResult, String> {
                count += 1;
                Ok(ChatResult {
                    content: answers[count - 1].into(),
                    finish_reason: "stop".into(),
                    ..ChatResult::default()
                })
            };
            let d =
                describe_picture(&picture, RefRole::Person, Look::default(), "m", ask, |e| e.to_string()).expect("ok");
            assert_eq!((d.description.as_str(), count), ("a woman with no bangs. Pose: standing.", 3), "{box_answer}");
        }
        // A place is one request.
        let mut count = 0;
        let ask = |_: &[ChatMessage], _: &GenParams| -> Result<ChatResult, String> {
            count += 1;
            Ok(ChatResult { content: "a beach".into(), finish_reason: "stop".into(), ..ChatResult::default() })
        };
        let d = describe_picture(&picture, RefRole::Place, Look::default(), "m", ask, |e| e.to_string()).expect("ok");
        assert_eq!((d.description.as_str(), count), ("a beach", 1));
        // A pose reference: one request, its lines become the pose text.
        let ask = |_: &[ChatMessage], _: &GenParams| -> Result<ChatResult, String> {
            Ok(ChatResult {
                content: "BODY: sitting\nLEGS: crossed".into(),
                finish_reason: "stop".into(),
                ..ChatResult::default()
            })
        };
        let d = describe_picture(&picture, RefRole::Pose, Look::default(), "m", ask, |e| e.to_string()).expect("ok");
        assert_eq!(d.description, "Pose: sitting; legs: crossed.");
        // A first frame with no one in it keeps its description without a pose.
        let mut answers = vec!["NONE".to_string(), "an empty street at dawn".to_string()];
        let ask = |_: &[ChatMessage], _: &GenParams| -> Result<ChatResult, String> {
            let content = answers.pop().expect("two requests");
            Ok(ChatResult { content, finish_reason: "stop".into(), ..ChatResult::default() })
        };
        let d =
            describe_picture(&picture, RefRole::FirstFrame, Look::default(), "m", ask, |e| e.to_string()).expect("ok");
        assert_eq!(d.description, "an empty street at dawn");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_face_box_gives_the_close_up() {
        // Bonsai's answers for the test pictures (thousandths), other forms, pixels, nothing.
        let face = parse_box("370 30 620 320", 1024, 1536).expect("box");
        assert_eq!((face.left, face.top, face.right, face.bottom), (0.37, 0.03, 0.62, 0.32));
        assert_eq!(parse_box("[370, 30, 620, 320]", 1024, 1536), Some(face));
        assert_eq!(parse_box("{\"bbox_2d\": [370, 30, 620, 320], \"label\": \"face\"}", 1024, 1536), Some(face));
        let pixels = parse_box("512 768 1024 1536", 1024, 1536).expect("pixels");
        assert_eq!((pixels.left, pixels.top, pixels.right, pixels.bottom), (0.5, 0.5, 1.0, 1.0));
        assert_eq!(parse_box("NONE", 1024, 1536), None);
        assert_eq!(parse_box("500 500 510 900", 1024, 1536), None, "under 3% across");
        // The part: the face with a little room around it (hair, ears, chin), no shoulders.
        let part = close_up_region(face).expect("part");
        let near = |a: f32, b: f32| (a - b).abs() < 1e-4;
        assert!(
            near(part.left, 0.3075) && near(part.top, 0.0) && near(part.right, 0.6825) && near(part.bottom, 0.4215),
            "{part:?}"
        );
        assert_eq!(
            close_up_region(Region { left: 0.1, top: 0.1, right: 0.9, bottom: 0.6 }),
            None,
            "a close-up already"
        );
    }

    #[test]
    fn the_head_answer_and_the_rewrite() {
        let answer = "**HAIR:** black, ponytail\nBANGS: wispy.\n- EYES: grey\nLIPS: pink, glossy\nMOOD: calm";
        assert_eq!(
            head_facts(answer).as_deref(),
            Some("hair: black, ponytail\nbangs: wispy\neyes: grey\nlips: pink, glossy")
        );
        assert_eq!(head_facts("HAIR: black\nEYES: grey"), None, "too few lines");
        // "unclear" lines are left out: the description keeps what it said.
        assert_eq!(
            head_facts("HAIR: black\nBANGS: unclear\nEYES: Unclear.\nLIPS: pink\nSKIN: fair").as_deref(),
            Some("hair: black\nlips: pink\nskin: fair")
        );
        assert_eq!(head_facts("a woman with black hair"), None);
        let first = "one two three four five six seven eight nine ten";
        assert!(accept_rewrite(first, "one two three four five six seven eight"));
        assert!(!accept_rewrite(first, "one two three four five six"), "too short");
        assert!(!accept_rewrite(first, &[first, first].join(" ")), "too long");
        assert!(!accept_rewrite(first, ""));
        // A rewrite that changes head details is kept; one that drops the place is not, even at
        // a length that passes.
        let looks = "a woman with long black hair, straight bangs and brown eyes, wearing a yellow string bikini \
                     with thin straps, silver necklace, pearl earrings. The setting is a white sandy beach with \
                     turquoise water, palm fronds and a distant island under bright sunlight.";
        let fixed = looks.replace("straight bangs and brown eyes", "wispy bangs and grey eyes");
        assert!(accept_rewrite(looks, &fixed));
        let no_place = "a woman with long black hair, wispy bangs and grey eyes, wearing a yellow string bikini \
                        with thin straps, a silver chain necklace, small pearl drop earrings and glossy pink lips.";
        assert!(!accept_rewrite(looks, no_place), "the place is gone");
    }

    #[test]
    fn framing_letters_become_words() {
        // Bonsai's answers for the test clip's shots.
        let letters = |text: &str| parse_framing(text);
        assert_eq!(
            letters("1: C E J\n2: C E J\n3: D E J"),
            vec![
                FrameLetters { size: Some(ShotSize::Thighs), facing: Some(Facing::Front), height: Some(Height::Level) },
                FrameLetters { size: Some(ShotSize::Thighs), facing: Some(Facing::Front), height: Some(Height::Level) },
                FrameLetters { size: Some(ShotSize::Full), facing: Some(Facing::Front), height: Some(Height::Level) },
            ]
        );
        assert_eq!(letters("C F I").len(), 1, "the middle frame's answer has no number");
        assert_eq!(letters("Answer:\nCamera C, F and J").len(), 1, "only lone capitals count");
        assert!(letters("no idea").is_empty());

        let middle = |text: &str| letters(text).first().copied();
        // Shot 2: the size grows from the start to the end frame - a pull-back, both sizes named.
        assert_eq!(
            framing_text(middle("C E J"), &letters("1: C E J\n2: C E J\n3: D E J")).as_deref(),
            Some("medium shot from the thighs up, facing the camera, eye level; the camera pulls back to a wide full-body shot")
        );
        // Shot 4: the middle frame says whole body, the three frames keep one size - no move.
        assert_eq!(
            framing_text(middle("D E J"), &letters("1: C F J\n2: C F J\n3: C F J")).as_deref(),
            Some("wide full-body shot, facing the camera, eye level, steady framing")
        );
        // Shot 5's low angle and shot 6's rear view come from the middle frame.
        assert_eq!(
            framing_text(middle("C F I"), &letters("1: C E J\n2: C F J\n3: C G J")).as_deref(),
            Some("medium shot from the thighs up, at a three-quarter angle, low angle looking up, steady framing")
        );
        assert_eq!(
            framing_text(None, &letters("1: B H J\n2: B H J\n3: A H J")).as_deref(),
            Some("medium close-up from the waist up, from behind (rear view), eye level; the camera pushes in to a close-up of the head and shoulders")
        );
        assert_eq!(framing_text(None, &[]), None);
        assert_eq!(framing_text(middle("E J"), &[]), None, "no size");

        assert_eq!(
            with_framing(Some("wide full-body shot"), "the woman sways."),
            "Wide full-body shot. The woman sways."
        );
        assert_eq!(with_framing(Some("wide shot"), ""), "Wide shot.");
        assert_eq!(with_framing(None, "the woman sways."), "the woman sways.");
    }

    #[test]
    fn framing_requests_are_short_and_greedy() {
        let img = ImageAttachment { path: None, mime: "image/jpeg".into(), base64: "AAAA".into(), caption: None };
        let body = crate::gen::build_chat_body(&middle_messages(img.clone()), &framing_params(), true);
        let parts = body["messages"][0]["content"].as_array().expect("parts");
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(1), "no system prompt");
        assert_eq!(parts[0]["type"], "image_url", "the picture first");
        assert_eq!(parts[1]["text"], MIDDLE_QUESTION);
        assert_eq!(body["temperature"], 0.0);
        assert_eq!(
            body["max_tokens"],
            FRAMING_MAX_TOKENS + crate::gen::STEP_THINKING_ROOM,
            "short, after the thinking"
        );

        let body = crate::gen::build_chat_body(
            &framing_messages(vec![img.clone(), img.clone(), img]),
            &framing_params(),
            true,
        );
        assert_eq!(body["messages"][0]["content"], FRAMING_SYSTEM_PROMPT);
        let parts = body["messages"][1]["content"].as_array().expect("parts");
        assert!(parts[0]["text"].as_str().is_some_and(|t| t.starts_with("The 3 pictures are frames of ONE shot")));
        assert_eq!(parts.len(), 4);
    }

    #[test]
    fn requests_attach_the_picture_with_thinking_off() {
        let img = ImageAttachment { path: None, mime: "image/png".into(), base64: "AAAA".into(), caption: None };
        for &role in RefRole::all().iter().chain(RefRole::video_roles()) {
            let msgs = messages(img.clone(), role);
            let body = crate::gen::build_chat_body(&msgs, &params(), true);
            assert_eq!(body["messages"][0]["content"], SYSTEM_PROMPT, "{role}");
            let parts = body["messages"][1]["content"].as_array().expect("text + image parts");
            assert_eq!(parts.len(), 2);
            let text = parts[0]["text"].as_str().unwrap_or_default();
            assert!(text.starts_with(instruction(role)), "{role}: {text}");
            assert!(text.contains(&role.label().to_ascii_lowercase()), "{role}");
            assert_eq!(parts[1]["image_url"]["url"], "data:image/png;base64,AAAA");
            assert_eq!(body["chat_template_kwargs"], serde_json::json!({ "enable_thinking": false }));
            assert_eq!(body["max_tokens"], MAX_TOKENS);
            assert!((body["temperature"].as_f64().unwrap_or_default() - 0.2).abs() < 1e-6);
        }
        assert!(instruction(RefRole::Place).contains("Leave out any people"));
        assert!(instruction(RefRole::Outfit).contains("only the outfit"));
        assert!(instruction(RefRole::Style).contains("not the content"));
        assert!(instruction(RefRole::FirstFrame).contains("camera angle"));
        assert_eq!(instruction(RefRole::Keyframe), instruction(RefRole::FirstFrame));
        assert!(instruction(RefRole::Person).contains("apparent age as one number"));
    }

    #[test]
    fn descriptions_are_cleaned_to_one_paragraph() {
        let cases = [
            ("This image shows a young woman with short black hair.", "a young woman with short black hair."),
            ("\"A red bicycle leaning on a brick wall.\"", "a red bicycle leaning on a brick wall."),
            ("**Description:** The image shows an empty cafe", "an empty cafe"),
            ("In this picture, a man in a grey suit stands", "a man in a grey suit stands"),
            ("- a woman\n- long hair\n\n1. red dress", "a woman long hair red dress"),
            ("```\nA cat on a sofa.\n```", "a cat on a sofa."),
            ("# Person\nThe woman wears a   blue\tcoat.", "the woman wears a blue coat."),
            ("\u{201c}Soft warm light, 35mm grain.\u{201d}", "Soft warm light, 35mm grain."),
            ("Here is a description of the picture: \"a narrow street\"", "a narrow street"),
            ("Paris rooftops at dusk", "Paris rooftops at dusk"),
            ("   ", ""),
        ];
        for (raw, want) in cases {
            assert_eq!(clean_description(raw), want, "{raw:?}");
        }
    }

    #[test]
    fn a_cut_answer_loses_its_unfinished_sentence() {
        let result = ChatResult {
            content: "A woman in a red coat stands on a bridge. Behind her the river and the old".into(),
            finish_reason: "length".into(),
            elapsed_ms: 1234,
            ..ChatResult::default()
        };
        let d = finish(Path::new("x.png"), RefRole::Person, &result, "m.gguf").expect("described");
        assert_eq!(d.description, "a woman in a red coat stands on a bridge.");
        assert_eq!((d.elapsed_ms, d.cached, d.model.as_str()), (1234, false, "m.gguf"));
        let empty = ChatResult { content: "  \"\"  ".into(), finish_reason: "stop".into(), ..ChatResult::default() };
        assert!(finish(Path::new("x.png"), RefRole::Person, &empty, "").is_err());
    }

    #[test]
    fn roles_parse_from_their_ids_and_plain_words() {
        for &role in RefRole::all() {
            assert_eq!(role.id().parse::<RefRole>().expect("id"), role);
            assert_eq!(role.id().replace('-', "_").parse::<RefRole>().expect("snake case"), role);
        }
        assert_eq!("Background".parse::<RefRole>().expect("word"), RefRole::Place);
        assert_eq!(" first ".parse::<RefRole>().expect("word"), RefRole::FirstFrame);
        assert_eq!("look".parse::<RefRole>().expect("word"), RefRole::Style);
        let err = "hat".parse::<RefRole>().expect_err("unknown");
        assert!(err.to_string().contains("first-frame"), "{err}");
    }

    #[test]
    fn vision_is_required() {
        let err = check_vision(&ServerProps::default()).expect_err("no mmproj");
        assert!(format!("{err}").contains("no vision projector"));
        assert!(check_vision(&ServerProps { vision: true, ..ServerProps::default() }).is_ok());
    }

    #[test]
    fn cache_is_keyed_by_picture_bytes_and_role() {
        let dir = std::env::temp_dir().join(format!("bh3-describe-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = DescriptionCache::in_dir(dir.join(CACHE_DIR));
        let a = dir.join("a.png");
        let copy = dir.join("copy-of-a.png");
        let b = dir.join("b.png");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&a, b"picture A").expect("a");
        std::fs::write(&copy, b"picture A").expect("copy");
        std::fs::write(&b, b"picture B").expect("b");
        let key = DescriptionCache::key(b"picture A", RefRole::Person, Look::default());
        assert_eq!(key.len(), 64 + "-person-".len() + 8 + Look::default().tag().len());
        assert!(key.contains("-person-"));
        assert!(key.ends_with(&format!("{}{}", asked_tag(RefRole::Person), Look::default().tag())));
        assert_ne!(asked_tag(RefRole::Person), asked_tag(RefRole::PersonAndPlace), "another instruction");
        assert_eq!(DescriptionCache::key_for_file(&a, RefRole::Person, Look::default()).expect("key"), key);
        assert_ne!(DescriptionCache::key(b"picture A", RefRole::Place, Look::default()), key);

        assert!(cache.lookup(&a, RefRole::Person, Look::default()).is_none(), "miss before");
        let described = Described {
            path: a.clone(),
            role: RefRole::Person,
            description: "a woman".into(),
            model: "bonsai.gguf".into(),
            created: "2026-10-28 12:00:00".into(),
            ..Described::default()
        };
        cache.store(&described, Look::default()).expect("store");
        let thinking = Look { thinking: ThinkingMode::Low, temperature: 0.5, max_tokens: None };
        assert!(cache.lookup(&a, RefRole::Person, thinking).is_none(), "another look: miss");
        cache
            .store(&Described { description: "a woman, thought through".into(), ..described.clone() }, thinking)
            .expect("store the other look");
        let other = cache.lookup(&a, RefRole::Person, thinking).expect("its own entry");
        assert_eq!(other.description, "a woman, thought through");
        let hit = cache.lookup(&copy, RefRole::Person, Look::default()).expect("same bytes, other file: hit");
        assert_eq!((hit.description.as_str(), hit.model.as_str(), hit.cached), ("a woman", "bonsai.gguf", true));
        assert_eq!(hit.path, copy);
        assert!(cache.lookup(&a, RefRole::Place, Look::default()).is_none(), "other role: miss");
        assert!(cache.lookup(&b, RefRole::Person, Look::default()).is_none(), "other picture: miss");
        assert!(cache.lookup(&dir.join("missing.png"), RefRole::Person, Look::default()).is_none());
        let file = cache.dir.join(format!("{key}.json"));
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&file).expect("file")).expect("json");
        assert_eq!(saved["description"], "a woman");
        assert_eq!(saved["created"], "2026-10-28 12:00:00");
        std::fs::write(&file, "not json").expect("break it");
        assert!(cache.lookup(&a, RefRole::Person, Look::default()).is_none(), "a broken file is a miss");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_look_gives_thinking_room_and_its_own_cache_key() {
        let default = Look::default();
        assert!(default.is_default() && default.label().is_empty());
        assert_eq!(default.tag(), "-high-t0.20", "thinking high (the default) has its own cache entries");
        assert_eq!(default.params().max_tokens, MAX_TOKENS + 8_000);
        let plain = Look { thinking: ThinkingMode::Off, ..default };
        assert!(plain.tag().is_empty(), "descriptions cached before looks existed still count");
        assert_eq!(plain.label(), "Thinking off");
        assert_eq!(plain.params(), params(), "thinking off is the plain describe");
        let low = Look { thinking: ThinkingMode::Low, temperature: 0.5, max_tokens: None };
        assert_eq!(low.tag(), "-low-t0.50");
        assert_eq!(low.label(), "Thinking low · 0.50");
        let p = low.params();
        assert_eq!((p.thinking, p.temperature, p.max_tokens), (ThinkingMode::Low, 0.5, MAX_TOKENS + 3_000));
        assert_eq!((p.top_p, p.top_k), (params().top_p, params().top_k), "the rest stays");
        let warm = Look { temperature: 0.6, ..Look::default() };
        assert_eq!((warm.label().as_str(), warm.params().max_tokens), ("Temperature 0.60", MAX_TOKENS + 8_000));
        let short = Look { max_tokens: Some(800), ..Look::default() };
        assert_eq!((short.label().as_str(), short.params().max_tokens), ("800 tokens", 800));
        assert_eq!(short.tag(), "-high-t0.20-m800");
        let huge = Look { thinking: ThinkingMode::High, max_tokens: Some(1_000_000), ..Look::default() };
        assert_eq!(huge.params().max_tokens, *LOOK_TOKENS.end(), "clamped");
        assert_eq!(huge.label(), "16384 tokens");
        let same = Look { max_tokens: Some(MAX_TOKENS + 8_000), ..Look::default() };
        assert!(same.is_default() && same.tag() == default.tag() && same.label().is_empty(), "the auto limit by hand");
        let parsed: Look = serde_json::from_str(r#"{"thinking":"low","temperature":0.5}"#).unwrap();
        assert_eq!(parsed, low, "a look saved before the token limit");
        assert_ne!(
            DescriptionCache::key(b"x", RefRole::Person, low),
            DescriptionCache::key(b"x", RefRole::Person, default)
        );
    }

    #[test]
    fn thinking_that_used_every_token_says_so() {
        let result = ChatResult {
            content: String::new(),
            reasoning: "Let me look at the hair...".into(),
            finish_reason: "length".into(),
            ..ChatResult::default()
        };
        let error = finish(Path::new("her.png"), RefRole::Person, &result, "bonsai").unwrap_err().to_string();
        assert!(error.contains("thinking used every token"), "{error}");
    }

    #[test]
    fn user_text_is_never_overwritten() {
        // Empty: written, marked as Bonsai's.
        let mut r = RefImage::default();
        assert!(r.may_auto_describe());
        assert!(apply(&mut r, "a woman", ""));
        assert_eq!(r.description, "a woman");
        assert!(r.description_is_auto());
        // Still Bonsai's untouched text (e.g. the role changed): replaced.
        assert!(apply(&mut r, "a cafe", ""));
        assert_eq!(r.description, "a cafe");
        // The user edits it: it is the user's now.
        r.description.push_str(" with tall windows");
        assert!(!r.description_is_auto());
        assert!(!r.may_auto_describe());
        assert!(!apply(&mut r, "a bar", ""), "auto describe never overwrites typed text");
        assert_eq!(r.description, "a cafe with tall windows");
        // Asked for explicitly ("Describe with Bonsai"): replaces the text it was asked for...
        assert!(apply(&mut r, "a bar", "a cafe with tall windows"));
        assert_eq!(r.description, "a bar");
        // ...but not what the user typed while Bonsai was looking.
        let mut typed = RefImage { description: "my own words".into(), ..RefImage::default() };
        let asked_with = typed.description.clone();
        typed.description = "my own words, changed".into();
        assert!(!apply(&mut typed, "a bar", &asked_with));
        assert_eq!(typed.description, "my own words, changed");
        assert_eq!(typed.auto_description, None);
    }
}
