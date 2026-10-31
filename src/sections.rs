//! Writing a motion prompt from a reference video section by section.
//!
//! In one request Bonsai has to keep the whole prompt in mind, and on a 6-shot motion prompt it
//! dropped her figure from `<Subject 1>` in 3 of 4 runs, padded every shot with her outfit again
//! (530-954 words) and needed the LoRA plan spelled out. Here every part gets only what it needs:
//!
//! - **subject_definitions** - one request with the pictures' lines only ([`subjects_messages`]);
//! - **each `[Shot N]`** - one request with the labels, that shot's notes, its cut, its LoRA phrase
//!   and a word budget ([`shot_messages`]); a shot whose phrase is missing or sits in a broken
//!   sentence ("Her chest breasts bounce") is asked once more ([`phrase_is_clean`]);
//! - **overall_soundscape** - one short request;
//! - and the app writes the rest itself: the summary with the "someone else" sentence, every
//!   retention line, the style sentence, `non_diegetic_music`, the cut times at the shots'
//!   start, `<Subject 1>, the woman from <Picture 1>` at its first mention, and the labels' angle
//!   brackets (Bonsai wrote "Subject 1" in 3 of 4 runs);
//! - her clothes, hair and place are held in every shot: the app takes her main garments and her
//!   hair from `<Subject 1>` ([`outfit_of`], [`hair_of`]) and names them, with where she is
//!   ([`short_place`]), in one short sentence per shot ([`anchor_shot`]); the garments also go in
//!   the summary and her retention line - with the outfit only in `<Subject 1>`, a render with a
//!   bikini reference video and jiggle LoRAs lost her clothes, and without her place and hair a
//!   shot that looked like the video copied its lake and the other woman's pigtails;
//! - a `causing ...` LoRA phrase after her expression goes back to the movement
//!   ([`phrase_off_expression`]);
//! - each shot holds exactly its own LoRA phrase ([`one_phrase`]): Bonsai also used the other
//!   phrase its LoRA's hint quotes, and breasts were named nine times in six shots.
//!
//! The parts come from the request text ([`parse`]), so a form, a typed request, History and MCP
//! all work. It is used for a fresh r2v write with a **motion** reference video, and for a fresh
//! r2v write of **one continuous take** without a video (Write's form: her picture and an action;
//! [`WriteJob::by_sections`](crate::writer::WriteJob::by_sections)). Then the one shot gets every
//! chosen LoRA phrase, a word budget for the clip's length and the action from start to end, and
//! Bonsai writes the summary sentence, which ends "in one continuous take of N seconds" - in one
//! request Bonsai had padded the take with her hair and nails again, dropped one LoRA's phrase and
//! never said how long the clip is. Other roles, cuts without a video, dialogue and fixes go to the
//! one-request writer. The result is one [`ChatResult`] that
//! [`crate::writer::finish`] checks and saves like any prompt.

use std::sync::OnceLock;

use regex::Regex;

use crate::client::{ChatResult, Usage};
use crate::gen::{ChatMessage, GenParams, ImageAttachment, ThinkingMode};
use crate::lengths;
use crate::video::{self, VideoRole};

/// One picture line of the request: `Ref 2: <description> (<role>). <extra>`.
#[derive(Debug, Clone, PartialEq)]
pub struct RefLine {
    pub number: usize,
    /// The whole line, as Bonsai gets it.
    pub line: String,
}

/// One LoRA of the request: its trigger phrases and its hint.
#[derive(Debug, Clone, PartialEq)]
pub struct LoraLine {
    pub triggers: Vec<String>,
    pub hint: String,
}

/// What [`write`] needs from a request.
#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub refs: Vec<RefLine>,
    /// Shot starts (the first 0) and their notes.
    pub shots: Vec<(f32, String)>,
    /// The `Style:` words, e.g. "natural live-action look, soft daylight, true colours".
    pub style: String,
    pub loras: Vec<LoraLine>,
    /// The LoRA phrase of each shot (the request's plan line), else empty.
    pub plan: Vec<String>,
    /// Lines the parts above do not cover (outfit, place, notes, an action or camera): every
    /// request gets them.
    pub extra: Vec<String>,
    /// The shots come from a reference video (else: one continuous take of the request's action).
    pub video: bool,
    /// The requested length in seconds (0: unknown).
    pub seconds: u32,
}

fn regex(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

fn ref_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^Ref\s+(\d+):")
}

fn shot_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^Shot\s+(\d+)(?:\s*\(cut\s+at\s+(\d{1,2}:\d{2}(?:\.\d{1,3})?)\))?\s*[:.]\s*(.*)$")
}

fn quoted_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r#""([^"]+)""#)
}

/// The shot line of the request: `11 s (real length 11.54 s), 5 cuts as in Video 1[: action]. Camera: ... Style: ...`.
fn length_line_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^\d+\s*s\b.*\b(?:one take|cuts?)\b.*Video 1")
}

/// The take line of a request without a video: `6 s (real length 6.58 s), one take: <action>.
/// Camera: ... Style: ...` (`cuts` instead of `one take`: the one-request writer).
fn own_take_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^(\d+)\s*s\b[^:]*?,\s*(one take|\d+ cuts?)\b\s*[:.]?\s*(.*)$")
}

/// The parts of a request for [`write`]; `None` when it is neither a motion request with shots nor
/// an r2v request of one take with an action, or has dialogue (the one-request writer handles those).
pub fn parse(request: &str) -> Option<Input> {
    let video = match video::facts_from_request(request) {
        Some(facts) if facts.role != VideoRole::Motion => return None,
        Some(_) => true,
        None => false,
    };
    let mut input = Input {
        refs: Vec::new(),
        shots: Vec::new(),
        style: String::new(),
        loras: Vec::new(),
        plan: Vec::new(),
        extra: Vec::new(),
        video,
        seconds: 0,
    };
    for raw in request.lines() {
        let line = raw.trim();
        let lower = line.to_ascii_lowercase();
        if line.is_empty() {
            continue;
        }
        if line.contains(" says \"")
            || line.contains(" answers \"")
            || line.contains(" adds \"")
            || line.contains("<d>")
        {
            return None;
        }
        if let Some(c) = ref_re().and_then(|re| re.captures(line)) {
            let number = c[1].parse().ok()?;
            input.refs.push(RefLine { number, line: line.to_string() });
        } else if let Some(c) = shot_re().and_then(|re| re.captures(line)) {
            let start = c.get(2).and_then(|t| lengths::parse_timestamp(t.as_str())).unwrap_or(0.0);
            input.shots.push((start, c[3].trim().to_string()));
        } else if lower.starts_with("video 1")
            || lower.starts_with("write in the summary")
            || lower.starts_with("write in retention_analysis")
            || lower.starts_with(crate::request::ATTACHED_PREFIX.to_ascii_lowercase().as_str())
        {
            // The app writes these parts itself.
        } else if line.starts_with(video::LORA_PLAN_START) {
            let (_, list) = line.split_once(':')?;
            input.plan =
                list.split(';').filter_map(|part| quoted_re()?.captures(part).map(|c| c[1].to_string())).collect();
        } else if lower.starts_with("lora") && lower.contains("trigger") {
            let (_, rest) = line.split_once(':')?;
            let triggers: Vec<String> = quoted_re()?.captures_iter(rest).map(|c| c[1].to_string()).collect();
            let hint = rest.rsplit_once('"').map_or("", |(_, h)| h).trim_start_matches(['.', ';']).trim();
            input.loras.push(LoraLine { triggers, hint: hint.to_string() });
        } else if let Some(c) = own_take_re().filter(|_| !video).and_then(|re| re.captures(line)) {
            if &c[2] != "one take" {
                return None;
            }
            input.seconds = c[1].parse().unwrap_or(0);
            let rest = c[3].trim();
            let (head, style) = match rest.split_once("Style: ") {
                Some((head, style)) => (head.trim(), style.trim_end_matches('.').trim()),
                None => (rest, ""),
            };
            input.style = style.to_string();
            let (action, camera) = match head.split_once("Camera: ") {
                Some((action, camera)) => (action.trim(), camera.trim()),
                None => (head, ""),
            };
            let action = action.trim_end_matches('.').trim();
            if action.is_empty() {
                return None;
            }
            input.shots.push((0.0, format!("{action}.")));
            if !camera.is_empty() {
                input.extra.push(format!("Camera: {camera}"));
            }
        } else if length_line_re().is_some_and(|re| re.is_match(line)) {
            input.seconds = line.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            let (head, style) = match line.split_once(" Style: ") {
                Some((head, style)) => (head, style.trim_end_matches('.').trim()),
                None => (line, ""),
            };
            input.style = style.to_string();
            // An action or a camera the user typed into the form.
            let after_take = head.split_once("Video 1").map_or("", |(_, rest)| rest);
            let own = after_take.trim_start_matches(['.', ':']).trim();
            if !own.is_empty() {
                input.extra.push(own.to_string());
            }
        } else {
            input.extra.push(line.to_string());
        }
    }
    (!input.refs.is_empty() && !input.shots.is_empty()).then_some(input)
}

/// What a request of [`write`] is for (the app shows it as the job's phase).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Subjects,
    Shot(usize, usize),
    Summary,
    Sound,
}

impl Step {
    pub fn label(&self) -> String {
        match self {
            Step::Subjects => "Writing subject_definitions".to_string(),
            Step::Shot(1, 1) => "Writing the take".to_string(),
            Step::Shot(i, n) => format!("Writing shot {i} of {n}"),
            Step::Summary => "Writing the summary".to_string(),
            Step::Sound => "Writing the soundscape".to_string(),
        }
    }
}

/// System prompt of the subject_definitions request (byte-identical every time).
pub const SUBJECTS_SYSTEM: &str = "You write the subject_definitions section of a MiniMax H3 video prompt from \
reference pictures described in words. Output only its lines, one per subject, no heading.
- Ref k is <Picture k>.
- A person: \"<Subject N> is the woman in <Picture k>, a <age>-year-old adult woman with <the hair: colour, length, \
texture, how it is worn and the bangs>, <skin>, <eyes>, <lips>, <earrings>, <necklace> and <nails with their colours \
and nail art>. She has <her figure: overall, then how full or slim the bust, waist, hips and thighs are>, and wears \
<every garment - a dress, or a top and a skirt - with its colour, material, fit, sleeves, neckline, buttons and \
length>, and <the shoes>.\" Keep every fact of the picture text about her looks and clothes, in its words; leave out \
the pose and the expression; when the feet are not visible, write the shoes you are asked for, else none. For a man: \
\"the man\", \"He\".
  Example of the form, for another woman: \"<Subject 1> is the woman in <Picture 1>, a 28-year-old adult woman with \
shoulder-length wavy auburn hair worn loose and tucked behind one ear, light freckled skin, green eyes, glossy nude \
lips, small gold hoop earrings and short red nails. She has a slim, toned figure with a small bust, a narrow waist \
and narrow hips, and wears a cropped black leather jacket over a white cotton tank top, high-waisted blue \
straight-leg jeans and white canvas sneakers.\"
- The same person in another photo: one line, \"<Subject 1> is the woman whose appearance comes from <Picture 1> and \
<Picture 2>: ...\".
- The place around the person in a \"person and place\" picture is no subject: write it last, on a line of its \
own, \"Place: <a noun phrase under 20 words: the kind of place, the ground, key objects and the light>\".
- A picture of a place alone: \"<Subject N> is the <kind of place> environment in <Picture k>, with <ground, key \
objects, colours> under <light>.\"
- An outfit or object: \"<Subject N> is the <item> in <Picture k>, ...\".
- People first, from <Subject 1>. Only what the text says: no story, no mood words.";

/// System prompt of a shot request (byte-identical every time).
pub const SHOT_SYSTEM: &str = "You write ONE shot of the detailed_description of a MiniMax H3 video prompt. Output \
only that shot as one paragraph, no heading.
- Begin exactly as told, then the framing and camera from the notes, then what the person does, in order, as one \
continuous movement (\"then\", \"as\", \"while\").
- Use the labels you are given. Never describe the person's hair, face, figure or clothes: they are defined elsewhere.
- The notes come from another person's video: never write the ground, grass, water or sky they name.
- A LoRA phrase, when given, goes into the sentence of the movement, copied exactly, once - never after her \
expression or gaze.
- Never write times, \"frame\" or \"Video\".";

/// System prompt of the request for one continuous take without a video.
pub const TAKE_SYSTEM: &str = "You write the detailed_description of a MiniMax H3 video prompt that is ONE continuous \
take, no cuts. Output only that take as one paragraph, no heading.
- Begin exactly as told, then the framing and how the camera holds or moves, then what the person does from the start \
of the clip to its end, in order, as one continuous movement: how it starts, how it builds, how it ends (\"first\", \
\"then\", \"as\", \"while\", \"finally\").
- Then the physics: how her hair, her clothes and her body move with the motion, and the light on her.
- Use the labels you are given. The person's looks are defined elsewhere: say only \"her hair\", \"her top\", \"her \
skirt\" (her garments by their plain name) - never their colour, length or style, and never her eyes, lips, face, \
figure, jewellery or nails.
- Each LoRA phrase, when given, goes into a sentence of the movement, copied exactly, once - never after her \
expression or gaze.
- No cuts, no new shots, no times, no \"frame\", no camera words like \"slow speed\".";

/// System prompt of the summary request (one take without a video).
pub const SUMMARY_SYSTEM: &str = "You write the summary sentence of a MiniMax H3 video prompt. Output only that one \
sentence: begin exactly as told, then in under 25 words what the person does and where, and end exactly as told. \
No looks, no camera words, no LoRA phrases (\"causing her ...\"), no labels other than those given.";

/// System prompt of the soundscape request.
pub const SOUND_SYSTEM: &str = "You write the overall_soundscape of a video prompt: 1-3 sentences of ambience and \
physical sounds, no dialogue, no music, no labels. Only plain, likely sounds of the place (wind, leaves, birds, \
distant traffic or voices) and her clothes as she moves - no creaking trees or humming walls. Output only the \
sentences.";

/// New tokens of each request (with thinking on, the job's own limit is added for the reasoning).
const SUBJECTS_TOKENS: u32 = 400;
const SHOT_TOKENS: u32 = 260;
const SUMMARY_TOKENS: u32 = 90;
const SOUND_TOKENS: u32 = 120;

fn params_for(job: &GenParams, tokens: u32) -> GenParams {
    let room = if job.thinking == ThinkingMode::Off { 0 } else { job.max_tokens };
    GenParams { max_tokens: tokens + room, ..job.clone() }
}

fn with_extra(text: String, extra: &[String]) -> String {
    match extra.is_empty() {
        true => text,
        false => format!("{text}\nAlso asked: {}", extra.join(" ")),
    }
}

/// The subject_definitions request: the picture lines (and pictures sent along).
pub fn subjects_messages(input: &Input, images: &[ImageAttachment]) -> Vec<ChatMessage> {
    let refs: Vec<&str> = input.refs.iter().map(|r| r.line.as_str()).collect();
    let user = with_extra(refs.join("\n"), &input.extra);
    vec![ChatMessage::system(SUBJECTS_SYSTEM), ChatMessage::user(user).with_images(images.to_vec())]
}

/// The person and the place among the subject lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Cast {
    /// `<Subject 1>`
    pub person: String,
    /// "woman"
    pub noun: String,
    /// `<Picture 1>`
    pub picture: String,
    /// `<Subject 2>`, when a line is an environment (a picture of a place alone).
    pub place: Option<String>,
    /// The place around her in words ("an outdoor paved path beside ..."), from the `Place:` line
    /// of a person-and-place picture (no subject of its own).
    pub setting: Option<String>,
}

/// The `<Subject N>` a line starts with.
fn label_of(line: &str) -> Option<&str> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^<Subject \d+>")?.find(line.trim()).map(|m| m.as_str())
}

fn person_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&RE, r"^(<Subject \d+>) is the (?:[a-z-]+ )?(woman|man|girl|boy|person)\b.*?(<Picture \d+>)")
}

/// Who is who in the subject lines (`None` without a person).
pub fn cast(subjects: &str) -> Option<Cast> {
    let person = subjects.lines().find_map(|l| person_re()?.captures(l.trim()))?;
    let place = subjects.lines().filter(|l| l.contains(" environment ")).find_map(label_of).map(str::to_string);
    Some(Cast {
        person: person[1].to_string(),
        noun: person[2].to_string(),
        picture: person[3].to_string(),
        place,
        setting: None,
    })
}

/// The `Place: ...` line of the subjects answer, without the label and closing full stop.
pub fn place_of(answer: &str) -> Option<String> {
    answer.lines().find_map(|l| {
        let l = l.trim().trim_start_matches(['-', '*']).trim();
        let rest = l.strip_prefix("Place:").or_else(|| l.strip_prefix("place:"))?;
        let rest = rest.trim().trim_end_matches('.').trim();
        (!rest.is_empty()).then(|| lower_article(rest))
    })
}

/// "An outdoor path" -> "an outdoor path" (articles only).
fn lower_article(text: &str) -> String {
    for article in ["A ", "An ", "The "] {
        if let Some(rest) = text.strip_prefix(article) {
            return format!("{}{rest}", article.to_ascii_lowercase());
        }
    }
    text.to_string()
}

/// The person's subject line ends with what H3 keeps of her, her clothes by name (once), as in
/// the prompts written from the photo: "Preserve her exact identity, face, hairstyle, body
/// proportions, white ribbed knit top and white fitted pencil skirt." Without garments: "...,
/// hairstyle and body proportions."
pub fn with_preserve(subjects: &str, cast: &Cast, outfit: Option<&str>) -> String {
    let her = possessive(&cast.noun);
    let kept = match outfit {
        Some(o) => format!("Preserve {her} exact identity, face, hairstyle, body proportions, {o}."),
        None => format!("Preserve {her} exact identity, face, hairstyle and body proportions."),
    };
    subjects
        .lines()
        .map(|l| {
            if l.trim_start().starts_with(&cast.person) && !l.contains("Preserve ") {
                let l = l.trim_end();
                let end = if l.ends_with(['.', '!', '?']) { "" } else { "." };
                format!("{l}{end} {kept}")
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn possessive(noun: &str) -> &'static str {
    match noun {
        "woman" | "girl" => "her",
        "man" | "boy" => "his",
        _ => "their",
    }
}

/// `MM:SS.mmm` of a shot start.
fn stamp(seconds: f32) -> String {
    lengths::shot_timestamp(seconds)
}

/// The request for shot `i` (0-based) of `n`.
pub fn shot_messages(
    input: &Input,
    subjects: &str,
    cast: &Cast,
    i: usize,
    phrase: Option<(&str, &str)>,
) -> Vec<ChatMessage> {
    let n = input.shots.len();
    let (start, notes) = &input.shots[i];
    let place = match (&cast.place, &cast.setting) {
        (Some(label), _) => format!(" in {label},"),
        (None, Some(_)) => " <where she is in the place>".to_string(),
        (None, None) => String::new(),
    };
    let begin = match i {
        0 => format!(
            "[Shot 1] A <framing>. {}, the {} from {},{place} <what she does> ...",
            cast.person, cast.noun, cast.picture
        ),
        _ => format!("[Shot {}] At {}, the camera cuts to a <framing> ...", i + 1, stamp(*start)),
    };
    let mut user = format!("Labels:\n{subjects}");
    if let (None, Some(setting)) = (&cast.place, &cast.setting) {
        let mention = if i == 0 { "name it in a few words" } else { "at most a few words of it" };
        user.push_str(&format!("\nThe place, from {} ({mention}): {setting}", cast.picture));
    }
    user.push_str(&format!("\n\nShot {} of {n} notes: {notes}", i + 1));
    if let Some((phrase, hint)) = phrase {
        user.push_str(&format!("\nLoRA phrase, word for word, and no other: \"{phrase}\"."));
        if !hint.is_empty() {
            user.push_str(&format!(" {hint}"));
        }
    }
    let user = with_extra(user, &input.extra);
    let words = video::words_per_shot(n);
    vec![ChatMessage::system(SHOT_SYSTEM), ChatMessage::user(format!("{user}\nBegin: {begin}\nAbout {words} words."))]
}

/// Words of a one-take description for a clip of `seconds`: 320 for 6 s, at most 420 (the guide's
/// target for detailed_description is 350-500, the style sentence included).
pub fn take_words(seconds: u32) -> usize {
    (200 + 20 * seconds as usize).clamp(300, 420) / 10 * 10
}

/// The request for the one take of a request without a video: every chosen LoRA phrase, once.
pub fn take_messages(input: &Input, subjects: &str, cast: &Cast, phrases: &[(String, String)]) -> Vec<ChatMessage> {
    let action = input.shots.first().map_or("", |(_, a)| a.as_str());
    let place = match (&cast.place, &cast.setting) {
        (Some(label), _) => format!(" in {label},"),
        (None, Some(_)) => " <where she is in the place>".to_string(),
        (None, None) => String::new(),
    };
    let begin = format!(
        "[Shot 1] A <framing>. {}, the {} from {},{place} <what she does> ...",
        cast.person, cast.noun, cast.picture
    );
    let mut user = format!("Labels:\n{subjects}");
    if let (None, Some(setting)) = (&cast.place, &cast.setting) {
        user.push_str(&format!("\nThe place, from {} (name it in a few words): {setting}", cast.picture));
    }
    let length = match input.seconds {
        0 => String::new(),
        s => format!(" ({s} seconds)"),
    };
    user.push_str(&format!("\n\nWhat happens in the take{length}: {action}"));
    if !phrases.is_empty() {
        let quoted: Vec<String> = phrases.iter().map(|(p, _)| format!("\"{p}\"")).collect();
        user.push_str(&format!(
            "\nLoRA phrases, each word for word and once, in different sentences: {}.",
            quoted.join("; ")
        ));
        for (_, hint) in phrases.iter().filter(|(_, h)| !h.is_empty()) {
            user.push_str(&format!(" {hint}"));
        }
    }
    let user = with_extra(user, &input.extra);
    let words = take_words(input.seconds);
    vec![ChatMessage::system(TAKE_SYSTEM), ChatMessage::user(format!("{user}\nBegin: {begin}\nAbout {words} words."))]
}

/// The request for the summary sentence of one take: it begins with who (and her clothes) and ends
/// with the take's length.
pub fn summary_messages(take: &str, begin: &str, end: &str) -> Vec<ChatMessage> {
    let user = format!("The take:\n{take}\n\nBegin exactly: \"{begin}\"\nEnd exactly: \"{end}\"");
    vec![ChatMessage::system(SUMMARY_SYSTEM), ChatMessage::user(user)]
}

/// The summary sentence of one take as the prompt needs it: Bonsai's sentence (else one made of
/// `begin` and the action), starting with `begin` and ending with `end`.
pub fn take_summary(answer: &str, begin: &str, end: &str, action: &str) -> String {
    let line = fix_labels(&answer.split_whitespace().collect::<Vec<_>>().join(" "));
    let line = line.trim().trim_start_matches("summary:").trim().trim_start_matches("[reference generation]").trim();
    let mut sentence = if line.starts_with(begin.trim_end_matches(',')) && line.len() > begin.len() + 8 {
        line.to_string()
    } else {
        let action = action.trim().trim_end_matches('.');
        format!(
            "{begin} {}",
            lower_first(action.strip_prefix("she ").or_else(|| action.strip_prefix("She ")).unwrap_or(action))
        )
    };
    let tail = end.trim_end_matches('.');
    if !sentence.contains(tail) {
        sentence = format!("{}, {end}", sentence.trim_end_matches(['.', ',', ' ']));
    }
    if !sentence.ends_with(['.', '!', '?']) {
        sentence.push('.');
    }
    format!("[reference generation] {sentence}")
}

/// A hint quotes (in single quotes, as request lines write them) a phrase that holds none of
/// `triggers`: Breastplay's "Write '..., causing her breasts to bounce up and down' for steps" when
/// only its jiggle phrase is used.
fn hint_quotes_other(hint: &str, triggers: &[String]) -> bool {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(re) = regex(&RE, r"'([^']{6,})'") else { return false };
    re.captures_iter(hint).any(|c| !triggers.iter().any(|t| c[1].contains(t.as_str())))
}

/// Every trigger phrase of the request's LoRAs.
fn all_triggers(input: &Input) -> Vec<String> {
    input.loras.iter().flat_map(|l| l.triggers.iter().cloned()).collect()
}

/// The LoRA phrase and hint of each shot: the request's plan, else every trigger in turn. A hint
/// that quotes another trigger is not sent (Breastplay's names both of its phrases, and Bonsai
/// put both into one shot); a `causing ...` phrase then gets where it goes instead.
fn phrases(input: &Input) -> Vec<Option<(String, String)>> {
    let triggers = all_triggers(input);
    let all: Vec<(String, String)> =
        input.loras.iter().flat_map(|l| l.triggers.iter().map(move |t| (t.clone(), l.hint.clone()))).collect();
    let hint_of = |phrase: &str| {
        let hint = all.iter().find(|(t, _)| t == phrase).map_or(String::new(), |(_, h)| h.clone());
        let others = triggers.iter().filter(|t| t.as_str() != phrase).any(|t| hint.contains(t.as_str()));
        match (others, phrase.starts_with("causing")) {
            (false, _) => hint,
            (true, true) => format!("End the clause of the movement with \", {phrase}\"."),
            (true, false) => String::new(),
        }
    };
    (0..input.shots.len())
        .map(|i| match input.plan.get(i) {
            Some(p) => Some((p.clone(), hint_of(p))),
            None if all.is_empty() => None,
            None => {
                let phrase = all[i % all.len()].0.clone();
                Some((phrase.clone(), hint_of(&phrase)))
            }
        })
        .collect()
}

/// A shot with exactly its own phrase `own`: a `causing ...` trigger of another LoRA phrase in its
/// place becomes `own` (Bonsai wrote shot 5's phrase wrong), the other triggers' `, causing ...`
/// clauses and a repeat of `own` go.
pub fn one_phrase(text: &str, own: &str, triggers: &[String]) -> String {
    let mut text = text.to_string();
    let others: Vec<&str> = triggers.iter().map(String::as_str).filter(|t| *t != own).collect();
    if !text.contains(own) && own.starts_with("causing") {
        if let Some(other) = others.iter().find(|t| t.starts_with("causing") && text.contains(**t)) {
            text = text.replacen(other, own, 1);
        }
    }
    for other in others.iter().filter(|t| t.starts_with("causing")) {
        text = text.replace(&format!(", {other}"), "");
    }
    if own.starts_with("causing") {
        let clause = format!(", {own}");
        if let Some(first) = text.find(&clause) {
            let (head, tail) = text.split_at(first + clause.len());
            text = format!("{head}{}", tail.replace(&clause, ""));
        }
    }
    text
}

/// Garment words that make a part of `wears ...` an item of the outfit (not jewellery or nails).
const GARMENTS: [&str; 40] = [
    "top",
    "tops",
    "skirt",
    "dress",
    "shirt",
    "t-shirt",
    "blouse",
    "jeans",
    "trousers",
    "pants",
    "shorts",
    "bikini",
    "swimsuit",
    "jacket",
    "coat",
    "cardigan",
    "sweater",
    "jumper",
    "hoodie",
    "leggings",
    "heels",
    "shoes",
    "boots",
    "sneakers",
    "trainers",
    "sandals",
    "stockings",
    "tights",
    "bodysuit",
    "leotard",
    "corset",
    "bra",
    "uniform",
    "gown",
    "robe",
    "vest",
    "jumpsuit",
    "romper",
    "suit",
    "kimono",
];

/// Her main garments from the person's subject line, short: "white short-sleeve ribbed top and
/// tight white midi skirt" from "wears a white short-sleeve ribbed top with a deep V neckline
/// ..., a tight white midi skirt that ends below the knee, small pearl earrings, ...". At most
/// three, without their details; `None` when the line names none.
pub fn outfit_of(subjects: &str, cast: &Cast) -> Option<String> {
    let line = subjects.lines().find(|l| l.trim_start().starts_with(&cast.person))?;
    let lower = line.to_ascii_lowercase();
    let at = ["wears ", "wearing ", "dressed in "].iter().find_map(|k| lower.find(k).map(|i| i + k.len()))?;
    let worn = line[at..].split(". ").next().unwrap_or("").trim_end_matches('.');
    let mut items: Vec<String> = Vec::new();
    for part in worn.split(", ") {
        // "paired with a tight white midi skirt": the skirt was lost when the cut at " with " left "paired".
        let mut part = part.trim();
        while let Some(rest) = ["and ", "paired with ", "together with ", "along with ", "with ", "plus "]
            .iter()
            .find_map(|k| part.strip_prefix(k))
        {
            part = rest.trim();
        }
        let cut = [" with ", " that ", " which ", " over ", " ending ", " stretched ", " hugging ", " in "]
            .iter()
            .filter_map(|k| part.find(k))
            .min()
            .map_or(part, |i| &part[..i]);
        for item in cut.split(" and ") {
            // The words up to its garment word: "white fitted pencil skirt to mid-calf" lost the
            // skirt when only a last word counted; "separate" and "a pair of" say nothing.
            let words: Vec<&str> = item
                .split_whitespace()
                .filter(|w| {
                    !["a", "an", "the", "her", "his", "separate", "pair", "of"]
                        .contains(&w.to_ascii_lowercase().as_str())
                })
                .collect();
            let garment = words
                .iter()
                .position(|w| GARMENTS.contains(&w.trim_end_matches([',', '.', ';']).to_ascii_lowercase().as_str()));
            if let (Some(at), true) = (garment, items.len() < 3) {
                items.push(words[..=at].join(" ").trim_end_matches([',', '.', ';']).to_string());
            }
        }
    }
    match items.len() {
        0 => None,
        1 => Some(items.remove(0)),
        _ => {
            let last = items.pop().unwrap_or_default();
            Some(format!("{} and {last}", items.join(", ")))
        }
    }
}

/// Words that end the words of her hair when read backwards ("... twenties with long straight
/// black hair" -> "long straight black hair").
const HAIR_STOP: [&str; 14] =
    ["with", "and", "has", "have", "her", "his", "their", "a", "an", "the", "of", "in", "is", "wears"];

/// Words after "hair" that say how it is worn ("falling past her shoulders", "in a high bun"):
/// they go along, so a shot does not take the video woman's pigtails.
const HAIR_WORN: [&str; 10] =
    ["falling", "hanging", "flowing", "loose", "down", "worn", "tied", "pulled", "in", "swept"];

/// Hair words that may stand before "hair" with a comma ("long, straight, black hair"); any other
/// word with a comma ends the hair ("fair skin, long black hair").
const HAIR_ADJECTIVES: [&str; 24] = [
    "long",
    "short",
    "straight",
    "wavy",
    "curly",
    "black",
    "brown",
    "blonde",
    "blond",
    "red",
    "dark",
    "light",
    "glossy",
    "shiny",
    "silky",
    "sleek",
    "thick",
    "fine",
    "layered",
    "jet-black",
    "auburn",
    "grey",
    "platinum",
    "shoulder-length",
];

/// Words a cut-off "how it is worn" must not end on ("worn loose down the back over").
const DANGLING: [&str; 21] = [
    "over", "the", "a", "an", "her", "his", "to", "of", "at", "on", "past", "toward", "towards", "behind", "across",
    "around", "below", "above", "under", "into", "from",
];

/// Her hair from the person's subject line, short: "long straight black hair worn loose down her
/// back over her shoulders" (at most four words before "hair", and up to ten after it that say how
/// it is worn, up to a comma, "and" or "with"); `None` when the line names no hair or no word for it.
pub fn hair_of(subjects: &str, cast: &Cast) -> Option<String> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    let line = subjects.lines().find(|l| l.trim_start().starts_with(&cast.person))?;
    let found = regex(&RE, r"(?i)\bhair\b")?.find(line)?;
    let mut words: Vec<&str> = Vec::new();
    for w in line[..found.start()].split_whitespace().rev() {
        let bare = w.trim_end_matches(',').to_ascii_lowercase();
        let comma_ok = !w.ends_with(',') || HAIR_ADJECTIVES.contains(&bare.as_str());
        if !comma_ok || w.ends_with(['.', ';', ':', '>']) || HAIR_STOP.contains(&bare.as_str()) {
            break;
        }
        words.push(w.trim_end_matches(','));
        if words.len() == 4 {
            break;
        }
    }
    if words.is_empty() {
        return None;
    }
    words.reverse();
    let mut hair = format!("{} hair", words.join(" "));
    let after = &line[found.end()..];
    if after.starts_with(' ') && after.split_whitespace().next().is_some_and(|w| HAIR_WORN.contains(&w)) {
        let mut worn: Vec<&str> = Vec::new();
        for w in after.split_whitespace().take(10) {
            if ["with", "and"].contains(&w) {
                break;
            }
            worn.push(w.trim_end_matches([',', '.', ';']));
            if w.ends_with([',', '.', ';']) {
                break;
            }
        }
        while worn.last().is_some_and(|w| DANGLING.contains(w)) {
            worn.pop();
        }
        if !worn.is_empty() {
            hair = format!("{hair} {}", worn.join(" "));
        }
    }
    Some(hair)
}

/// What every shot names again, so H3 keeps her and her place and not the person and scene of
/// the video: in a shot that looked like the video, a render copied the video's lake, grass and
/// the other woman's pigtails, and with only her top named she lost her skirt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Anchor {
    /// Her main garments ([`outfit_of`]).
    pub outfit: Option<String>,
    /// Her hair ([`hair_of`]).
    pub hair: Option<String>,
    /// Where she is, after shot 1: `<Subject 2>` or [`short_place`].
    pub place: Option<String>,
}

/// The place of a person-and-place picture, short, for the shots after the first: "an outdoor
/// paved path beside a red-brown building ..." -> "the outdoor paved path from <Picture 1>".
pub fn short_place(setting: &str, picture: &str) -> String {
    let cut = [",", " with ", " beside ", " under ", " in front of ", " next to ", " near ", " lined ", " surrounded "]
        .iter()
        .chain([" behind ", " by ", " and ", " at ", " on "].iter())
        .filter_map(|k| setting.find(k))
        .min()
        .map_or(setting, |i| &setting[..i])
        .trim();
    let the = match ["a ", "an ", "the ", "A ", "An ", "The "].iter().find_map(|a| cut.strip_prefix(a)) {
        Some(rest) => format!("the {rest}"),
        None => cut.to_string(),
    };
    format!("{the} from {picture}")
}

/// Places one stands on, not in ("on the path", "in the cafe").
const ON_PLACES: [&str; 26] = [
    "path",
    "walkway",
    "street",
    "road",
    "sidewalk",
    "pavement",
    "beach",
    "lawn",
    "field",
    "terrace",
    "balcony",
    "bridge",
    "deck",
    "rooftop",
    "roof",
    "stairs",
    "steps",
    "pier",
    "boardwalk",
    "trail",
    "track",
    "platform",
    "stage",
    "patio",
    "porch",
    "promenade",
];

/// "on" or "in" for a place of [`Anchor::place`].
fn place_preposition(place: &str) -> &'static str {
    let head = place.split(" from ").next().unwrap_or(place);
    let last = head.split_whitespace().last().unwrap_or("").to_ascii_lowercase();
    if ON_PLACES.contains(&last.as_str()) {
        "on"
    } else {
        "in"
    }
}

fn pronoun(noun: &str) -> &'static str {
    match noun {
        "woman" | "girl" => "She",
        "man" | "boy" => "He",
        _ => "They",
    }
}

/// Her clothes, hair and place in a shot ([`Anchor`]). Where the shot introduces her
/// (`<Subject 1>, the woman from <Picture 1>,`) the clothes and hair join the introduction:
/// "..., the woman from <Picture 1>, dressed in her white ribbed top and white midi skirt, with her
/// long black hair,"; else one short sentence after the first sentence (the framing): "She is on
/// the outdoor paved path from <Picture 1>, dressed in her ..., with her ...". What the shot names
/// already is left out.
pub fn anchor_shot(shot: &str, anchor: &Anchor, cast: &Cast) -> String {
    let noun = cast.noun.as_str();
    let her = possessive(noun);
    let outfit = anchor.outfit.as_deref().filter(|o| !shot.contains(o));
    let hair = anchor.hair.as_deref().filter(|h| !shot.contains(h));
    let intro = format!("{}, the {noun} from {},", cast.person, cast.picture);
    if let Some(at) = shot.find(&intro) {
        let mut add = String::new();
        if let Some(o) = outfit {
            add.push_str(&format!(" dressed in {her} {o},"));
        }
        if let Some(h) = hair {
            add.push_str(&format!(" with {her} {h},"));
        }
        let end = at + intro.len();
        return format!("{}{add}{}", &shot[..end], &shot[end..]);
    }
    let place = anchor.place.as_deref().filter(|p| !shot.contains(p));
    let mut parts: Vec<String> = Vec::new();
    if let Some(p) = place {
        parts.push(format!("{} {p}", place_preposition(p)));
    }
    if let Some(o) = outfit {
        parts.push(format!("dressed in {her} {o}"));
    }
    let verb = if pronoun(noun) == "They" { "are" } else { "is" };
    let sentence = match (parts.is_empty(), hair) {
        (true, None) => return shot.to_string(),
        (true, Some(h)) => format!("{} {} {her} {h}.", pronoun(noun), if verb == "are" { "have" } else { "has" }),
        (false, h) => {
            parts.extend(h.map(|h| format!("with {her} {h}")));
            format!("{} {verb} {}.", pronoun(noun), parts.join(", "))
        }
    };
    let body_at = shot.find("] ").map_or(0, |i| i + 2);
    match shot[body_at..].find(". ") {
        Some(end) => {
            let split = body_at + end + 2;
            format!("{}{sentence} {}", &shot[..split], &shot[split..])
        }
        None => format!("{} {sentence}", shot.trim_end()),
    }
}

/// The labels the app owns: "Subject 1" / "<Subject 1" -> `<Subject 1>` (also Picture, Video).
pub fn fix_labels(text: &str) -> String {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    match regex(&RE, r"<?\b(Subject|Picture|Video) (\d+)\b>?") {
        Some(re) => re.replace_all(text, "<$1 $2>").into_owned(),
        None => text.to_string(),
    }
}

/// Words that may stand right before a LoRA phrase in a clean sentence.
const BEFORE_PHRASE: [&str; 11] =
    ["her", "his", "their", "its", "the", "and", "while", "as", "then", "with", "causing"];

/// The phrase is in `text` once, after a comma or one of [`BEFORE_PHRASE`] ("hips shifting
/// causing her ..." and "Her chest breasts bounce ..." are not).
pub fn phrase_is_clean(text: &str, phrase: &str) -> bool {
    let Some(at) = text.find(phrase) else { return false };
    if text.matches(phrase).count() != 1 {
        return false;
    }
    let before = text[..at].trim_end();
    before.is_empty()
        || before.ends_with([',', ';', ':'])
        || before.split_whitespace().last().is_some_and(|w| BEFORE_PHRASE.contains(&w.to_ascii_lowercase().as_str()))
}

/// One shot as the prompt needs it: one line starting `[Shot N]` (`At MM:SS.mmm, ` for a later
/// shot), the labels with brackets, the person named at the first shot.
pub fn tidy_shot(raw: &str, i: usize, start: f32, cast: &Cast) -> String {
    let text = fix_labels(&raw.split_whitespace().collect::<Vec<_>>().join(" "));
    // Without a heading of its own (or another shot's).
    static HEAD: OnceLock<Option<Regex>> = OnceLock::new();
    let body = match regex(&HEAD, r"^\s*\[Shot \d+\]\s*") {
        Some(re) => re.replace(&text, "").into_owned(),
        None => text,
    };
    let mut body = body.trim().to_string();
    if i > 0 {
        let at = format!("At {}", stamp(start));
        if let Some(rest) = body.strip_prefix(&at) {
            body = format!("{at}{rest}");
        } else {
            static AT: OnceLock<Option<Regex>> = OnceLock::new();
            let rest = match regex(&AT, r"^At \d{1,2}:\d{2}(?:\.\d{1,3})?,?\s*") {
                Some(re) => re.replace(&body, "").into_owned(),
                None => body.clone(),
            };
            body = format!("{at}, {}", lower_first(&rest));
        }
    } else if !body.contains(&cast.person) {
        static FIRST: OnceLock<Option<Regex>> = OnceLock::new();
        let named = format!("{}, the {} from {},", cast.person, cast.noun, cast.picture);
        if let Some(re) = regex(
            &FIRST,
            r"\b[Tt]he (?:woman|man|girl|boy|person)(?:, the (?:woman|man|girl|boy|person) from <Picture \d+>)?,?",
        ) {
            body = re.replace(&body, named.as_str()).into_owned();
        }
    }
    // "the woman from <Picture 1>, from <Picture 1>," once.
    static TWICE: OnceLock<Option<Regex>> = OnceLock::new();
    if let Some(re) = regex(&TWICE, r"(from <Picture \d+>),?\s+from <Picture \d+>,?") {
        body = re.replace_all(&body, "$1,").into_owned();
    }
    if !body.ends_with(['.', '!', '?', '"']) {
        body.push('.');
    }
    format!("[Shot {}] {body}", i + 1)
}

fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) if !text.starts_with("<") => c.to_lowercase().chain(chars).collect(),
        Some(c) => std::iter::once(c).chain(chars).collect(),
        None => String::new(),
    }
}

/// A phrase still in a broken sentence after the second answer: "shifting causing her ..." gets
/// its comma, "Her chest breasts bounce ..." loses the word between, "sways breasts bounce ..."
/// gets ", her".
pub fn repair_phrase(text: &str, phrase: &str, noun: &str) -> String {
    let Some(at) = text.find(phrase) else { return text.to_string() };
    if phrase_is_clean(text, phrase) || text.matches(phrase).count() != 1 {
        return text.to_string();
    }
    let before = text[..at].trim_end();
    let after = &text[at..];
    if phrase.starts_with("causing") {
        return format!("{before}, {after}");
    }
    let words: Vec<&str> = before.split_whitespace().collect();
    let owner = possessive(noun);
    match words.len().checked_sub(2).map(|i| words[i]) {
        Some(w) if w.eq_ignore_ascii_case(owner) || BEFORE_PHRASE.contains(&w.to_ascii_lowercase().as_str()) => {
            let kept = before.rsplit_once(char::is_whitespace).map_or("", |(k, _)| k);
            format!("{kept} {after}")
        }
        _ => format!("{before}, {owner} {after}"),
    }
}

/// A take that lacks its phrase gets it where the movement is: a `causing ...` phrase ends the
/// first sentence after the opening one that names a body movement and not her face, another
/// phrase follows that sentence as one of its own ("As she moves, her breasts ..."). Without such a
/// sentence it goes at the end ([`add_phrase`]). Appended after "as the clip ends", a phrase was
/// tied to nothing.
pub fn insert_phrase(text: &str, phrase: &str, noun: &str) -> String {
    let sentences = split_sentences(text);
    let at = sentences.iter().enumerate().skip(1).find(|(_, s)| {
        let lower = s.to_ascii_lowercase();
        has_any(&lower, &MOVE_WORDS) && !has_any(&lower, &FACE_WORDS) && !lower.contains("causing")
    });
    let Some((i, _)) = at else { return add_phrase(text, phrase, noun) };
    let mut out: Vec<String> = sentences.iter().map(|s| s.to_string()).collect();
    let target = out[i].trim_end().trim_end_matches('.').to_string();
    out[i] = match phrase.starts_with("causing") {
        true => format!("{target}, {phrase}."),
        false => {
            let own = if phrase.starts_with(possessive(noun)) {
                format!("As she moves, {phrase}.")
            } else {
                format!("As she moves, {} {phrase}.", possessive(noun))
            };
            format!("{target}. {own}")
        }
    };
    out.join(" ")
}

/// The sentences of a paragraph (each with its closing mark).
fn split_sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    for (i, c) in text.char_indices() {
        if matches!(c, '.' | '!' | '?') && bytes.get(i + 1).is_none_or(|b| *b == b' ') {
            out.push(text[start..=i].trim());
            start = i + 1;
        }
    }
    if !text[start..].trim().is_empty() {
        out.push(text[start..].trim());
    }
    out
}

/// A shot that still lacks its phrase gets it in a sentence of its own.
pub fn add_phrase(shot: &str, phrase: &str, noun: &str) -> String {
    let shot = shot.trim_end();
    let end = if shot.ends_with(['.', '!', '?']) { "" } else { "." };
    let sentence = match phrase.starts_with("causing") {
        true => format!("The {noun} keeps moving, {phrase}."),
        false => format!("As she moves, {} {phrase}.", possessive(noun)),
    };
    let sentence = if phrase.starts_with(possessive(noun)) { format!("As she moves, {phrase}.") } else { sentence };
    format!("{shot}{end} {sentence}")
}

/// Words of her face rather than her body: a LoRA phrase after them is tied to no movement.
const FACE_WORDS: [&str; 4] = ["expression", "gaze", "smile", "smiling"];

/// Word stems of a body movement (a sentence with one can carry a LoRA phrase).
const MOVE_WORDS: [&str; 30] = [
    "sway", "shift", "turn", "rais", "rise", "lift", "sweep", "step", "cross", "tilt", "bend", "swing", "drop", "pop",
    "roll", "arch", "twist", "lean", "move", "extend", "lower", "spread", "bounce", "shake", "walk", "spin", "stretch",
    "hold", "push", "pull",
];

fn has_any(text: &str, words: &[&str]) -> bool {
    let lower = text.to_ascii_lowercase();
    words.iter().any(|w| lower.contains(w))
}

/// A `, causing ...` phrase that Bonsai put after her expression ("..., and her expression stays
/// relaxed, causing her breasts to jiggle side to side") goes back to the movement: before the
/// expression clause when a movement comes first in the sentence ("Her hips shift, causing ...,
/// and her expression stays relaxed."), else to the end of the sentence before.
pub fn phrase_off_expression(text: &str, phrase: &str) -> String {
    let clause = format!(", {phrase}");
    let Some(at) = text.find(&clause) else { return text.to_string() };
    let body_at = text.find("] ").map_or(0, |i| i + 2);
    let start = text[..at].rfind(". ").map_or(body_at, |i| i + 2).max(body_at);
    let sentence = &text[start..at];
    let lower = sentence.to_ascii_lowercase();
    let Some(face) = FACE_WORDS.iter().filter_map(|w| lower.find(w)).min() else { return text.to_string() };
    if has_any(&sentence[face..], &MOVE_WORDS) {
        return text.to_string(); // "she smiles and sways, causing ...": tied to a movement
    }
    // The clause about her face starts at the last comma before its word.
    let rest = format!("{}{}", &text[..at], &text[at + clause.len()..]);
    if let Some(comma) = sentence[..face].rfind(", ").map(|i| start + i) {
        if has_any(&text[start..comma], &MOVE_WORDS) {
            return format!("{}{clause}{}", &rest[..comma], &rest[comma..]);
        }
    }
    // The sentence is about her face: the phrase ends the sentence before, if that one moves.
    let previous_end = start.checked_sub(2).filter(|e| *e > body_at && text[*e..].starts_with('.'));
    if let Some(end) = previous_end {
        let previous_start = text[..end].rfind(". ").map_or(body_at, |i| i + 2).max(body_at);
        let first_sentence = previous_start == body_at;
        if !first_sentence && has_any(&text[previous_start..end], &MOVE_WORDS) {
            return format!("{}{clause}{}", &rest[..end], &rest[end..]);
        }
    }
    text.to_string()
}

/// The style sentence ("The target video is ..."), from the request's `Style:` words.
pub fn style_sentence(style: &str) -> String {
    let look = match style.trim().trim_end_matches('.') {
        "" => "a photorealistic clip with natural light and true colours".to_string(),
        s => format!("a clip with a {s}"),
    };
    format!("The target video is {look}. No subtitles, captions, text, watermarks or logos.")
}

/// The retention lines: every subject fully kept, then `<Video 1>`'s line.
pub fn retention(subjects: &str, cast: Option<&Cast>, shots: usize, outfit: Option<&str>) -> String {
    retention_of(subjects, cast, shots, outfit, true)
}

/// [`retention`], with `<Video 1>`'s line only when `video`.
pub fn retention_of(subjects: &str, cast: Option<&Cast>, shots: usize, outfit: Option<&str>, video: bool) -> String {
    let span = match shots {
        0 | 1 => "[Shot 1]".to_string(),
        n => format!("[Shot 1] to [Shot {n}]"),
    };
    let mut lines: Vec<String> = subjects
        .lines()
        .filter_map(|l| label_of(l).map(|label| (label, l)))
        .map(|(label, line)| {
            let kept = match cast {
                Some(c) if c.person == label => match outfit {
                    Some(o) => {
                        let her = possessive(&c.noun);
                        format!("{her} face, hair and figure and {her} {o} are retained, unchanged in every shot")
                    }
                    None => format!("{} face, hair, figure and outfit are retained", possessive(&c.noun)),
                },
                _ if line.contains(" environment ") => "the place, its objects and its light are retained".to_string(),
                _ => "its look is retained".to_string(),
            };
            format!("{label} (appears in {span}): fully_preserved - {kept}.")
        })
        .collect();
    if video {
        lines.push(VideoRole::Motion.retention_line().to_string());
    }
    lines.join("\n")
}

/// The summary: `[reference generation]`, the "someone else" sentence, then who is where in how
/// many shots.
pub fn summary(cast: Option<&Cast>, shots: usize, outfit: Option<&str>) -> String {
    let who = match (cast, outfit) {
        (Some(c), Some(o)) => format!("{}, dressed in {} {o},", c.person, possessive(&c.noun)),
        (Some(c), None) => c.person.clone(),
        (None, _) => "the person from the pictures".to_string(),
    };
    let place = match cast.map(|c| (&c.place, &c.setting)) {
        Some((Some(label), _)) => format!(" in {label}"),
        Some((None, Some(setting))) => format!(" {} {setting},", place_preposition(&short_place(setting, ""))),
        _ => String::new(),
    };
    let shots = match shots {
        1 => "one shot that follows".to_string(),
        n => format!("{n} shots that follow"),
    };
    format!(
        "[reference generation] {} The target video shows {who} moving{place} in {shots} the cuts, camera and movement \
         of <Video 1>.",
        video::EXCLUDED
    )
}

fn add_usage(total: &mut Option<Usage>, more: &Option<Usage>) {
    if let Some(m) = more {
        let t = total.get_or_insert_with(Usage::default);
        t.prompt_tokens += m.prompt_tokens;
        t.completion_tokens += m.completion_tokens;
        t.total_tokens += m.total_tokens;
        t.cached_tokens += m.cached_tokens;
    }
}

/// Write the prompt of `input` part by part. `ask` sends one request (`Step` says which, for the
/// app's phase line); its error ends the write (a cancel too). The answer is the whole prompt as
/// one [`ChatResult`] (time and tokens of all requests; the reasoning lists the requests).
pub fn write<E>(
    input: &Input,
    images: &[ImageAttachment],
    params: &GenParams,
    mut ask: impl FnMut(Step, &[ChatMessage], &GenParams) -> Result<ChatResult, E>,
) -> Result<ChatResult, E> {
    let mut elapsed_ms = 0;
    let mut usage = None;
    let mut log = Vec::new();
    let mut run = |step: Step, messages: &[ChatMessage], tokens: u32| -> Result<String, E> {
        let result = ask(step, messages, &params_for(params, tokens))?;
        elapsed_ms += result.elapsed_ms;
        add_usage(&mut usage, &result.usage);
        log.push(format!("{} ({:.0} s)", step.label(), result.elapsed_ms as f64 / 1000.0));
        Ok(crate::writer::after_think(&result.content).trim().to_string())
    };

    // subject_definitions: asked again once when no line came back.
    let subject_lines = |text: &str| -> String {
        fix_labels(text)
            .lines()
            .filter_map(|l| l.find("<Subject").map(|at| l[at..].trim().to_string()))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let messages = subjects_messages(input, images);
    let mut answer = run(Step::Subjects, &messages, SUBJECTS_TOKENS)?;
    let mut subjects = subject_lines(&answer);
    if subjects.is_empty() {
        answer = run(Step::Subjects, &messages, SUBJECTS_TOKENS)?;
        subjects = subject_lines(&answer);
    }
    let cast = cast(&subjects).map(|c| Cast { setting: c.place.is_none().then(|| place_of(&answer)).flatten(), ..c });
    let fallback_cast = Cast {
        person: "<Subject 1>".to_string(),
        noun: "woman".to_string(),
        picture: "<Picture 1>".to_string(),
        place: None,
        setting: place_of(&answer),
    };
    let who = cast.as_ref().unwrap_or(&fallback_cast);
    let outfit = cast.as_ref().and_then(|c| outfit_of(&subjects, c));
    if let Some(c) = &cast {
        subjects = with_preserve(&subjects, c, outfit.as_deref());
    }
    let anchor = Anchor {
        outfit: outfit.clone(),
        hair: cast.as_ref().and_then(|c| hair_of(&subjects, c)),
        place: match (&who.place, &who.setting) {
            (Some(label), _) => Some(label.clone()),
            (None, Some(setting)) => Some(short_place(setting, &who.picture)),
            (None, None) => None,
        },
    };
    let triggers = all_triggers(input);
    let n = input.shots.len();
    let mut shots = Vec::new();

    // One continuous take without a video: every chosen phrase in it, then the summary sentence.
    let mut take_summary_line = None;
    if !input.video {
        let all: Vec<(String, String)> = input
            .loras
            .iter()
            .flat_map(|l| {
                // A hint that quotes another phrase is left out (Bonsai used that one instead).
                let hint = if hint_quotes_other(&l.hint, &triggers) { String::new() } else { l.hint.clone() };
                l.triggers.iter().map(move |t| (t.clone(), hint.clone())).collect::<Vec<_>>()
            })
            .collect();
        let messages = take_messages(input, &subjects, who, &all);
        let budget = (take_words(input.seconds) as f32 * 1.7) as u32;
        let mut text = tidy_shot(&run(Step::Shot(1, 1), &messages, budget)?, 0, 0.0, who);
        for (p, _) in &all {
            text = match text.contains(p.as_str()) {
                true => repair_phrase(&text, p, &who.noun),
                false => insert_phrase(&text, p, &who.noun),
            };
            if p.starts_with("causing") {
                text = phrase_off_expression(&text, p);
            }
        }
        let who_text = match &outfit {
            Some(o) => format!("The target video shows {}, dressed in {} {o},", who.person, possessive(&who.noun)),
            None => format!("The target video shows {}", who.person),
        };
        let end = match input.seconds {
            0 => "in one continuous take.".to_string(),
            s => format!("in one continuous take of {s} seconds."),
        };
        let plain = all.iter().fold(text.clone(), |t, (p, _)| t.replace(&format!(", {p}"), "").replace(p.as_str(), ""));
        let answer = run(Step::Summary, &summary_messages(&plain, &who_text, &end), SUMMARY_TOKENS)?;
        let action = input.shots.first().map_or("", |(_, a)| a.as_str());
        take_summary_line = Some(take_summary(&answer, &who_text, &end, action));
        shots.push(text);
    }

    // Each shot alone; a missing phrase or a broken sentence is asked once more.
    let shot_phrases = if input.video { phrases(input) } else { Vec::new() };
    for (i, phrase) in shot_phrases.into_iter().enumerate() {
        let phrase = phrase.as_ref().map(|(p, h)| (p.as_str(), h.as_str()));
        let messages = shot_messages(input, &subjects, who, i, phrase);
        let mut text = tidy_shot(&run(Step::Shot(i + 1, n), &messages, SHOT_TOKENS)?, i, input.shots[i].0, who);
        if let Some((p, _)) = phrase {
            text = one_phrase(&text, p, &triggers);
            if !phrase_is_clean(&text, p) {
                let again = tidy_shot(&run(Step::Shot(i + 1, n), &messages, SHOT_TOKENS)?, i, input.shots[i].0, who);
                let again = one_phrase(&again, p, &triggers);
                if phrase_is_clean(&again, p) || !text.contains(p) {
                    text = again;
                }
            }
            text = match text.contains(p) {
                true => repair_phrase(&text, p, &who.noun),
                false => add_phrase(&text, p, &who.noun),
            };
            if p.starts_with("causing") {
                text = phrase_off_expression(&text, p);
            }
        }
        if cast.is_some() {
            text = anchor_shot(&text, &anchor, who);
        }
        shots.push(text);
    }

    let place_line = subjects
        .lines()
        .find(|l| l.contains(" environment "))
        .map(str::to_string)
        .or_else(|| who.setting.clone())
        .unwrap_or_else(|| "the place of the pictures".to_string());
    let sound_user = match input.video {
        true => format!(
            "Place: {place_line}\nThe {} stands in place and moves her arms, hips and body through {n} short shots; she \
             does not walk, so no footsteps.",
            who.noun
        ),
        false => format!("Place: {place_line}\nWhat happens: {}", input.shots.first().map_or("", |(_, a)| a.as_str())),
    };
    let sound = run(Step::Sound, &[ChatMessage::system(SOUND_SYSTEM), ChatMessage::user(sound_user)], SOUND_TOKENS)?;
    let sound = sound.trim_start_matches("overall_soundscape:").split_whitespace().collect::<Vec<_>>().join(" ");
    let sound = match sound.as_str() {
        "" => "Soft ambient sound of the place and the light rustle of clothing as she moves.".to_string(),
        s => fix_labels(s),
    };

    let prompt = format!(
        "subject_definitions:\n{subjects}\n\nsummary:\n{}\n\nretention_analysis:\n{}\n\ndetailed_description:\n{}\n{}\n\n\
         overall_soundscape: {sound}\n\nnon_diegetic_music: N/A\n",
        take_summary_line.unwrap_or_else(|| summary(cast.as_ref(), n, outfit.as_deref())),
        retention_of(&subjects, cast.as_ref(), n, outfit.as_deref(), input.video),
        style_sentence(&input.style),
        shots.join("\n"),
    );
    Ok(ChatResult {
        content: prompt,
        reasoning: format!("Written section by section: {}.", log.join(", ")),
        finish_reason: "stop".to_string(),
        timings: None,
        usage,
        elapsed_ms,
        cancelled: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "Ref 1: a young woman with long black hair, a very full bust and wide hips, in a white \
ribbed top; place: a paved walkway (person and place). Use the place from Ref 1 as its own subject, \"the ... \
environment in <Picture 1>\".
Video 1: motion reference - another person, who never appears in the clip. Copy only its shots.
Write in the summary: \"The person in <Video 1> is someone else ...\"
Write in retention_analysis: \"<Video 1> (shots, cuts, camera moves and movement): weak_reference - ...\"
Video 1 shots (one [Shot N] for each, opening at its cut time; about 120 words per shot):
Shot 1: Medium shot from the thighs up, eye level, steady framing. The woman raises both arms.
Shot 2 (cut at 00:03.036): Wide full-body shot, facing the camera, eye level, steady framing. The woman sways.
Outfit: white heels.
11 s (real length 11.54 s), 1 cut as in Video 1. Style: natural live-action look, soft daylight, true colours.
LoRA \"Breastplay jiggle\" trigger words, write each one word for word in the description: \"causing her breasts to jiggle side to side\"; \"causing her breasts to bounce up and down\". Write 'The woman <action>, causing her breasts to jiggle side to side' for sways and turns and 'The woman <action>, causing her breasts to bounce up and down' for steps.
LoRA \"Slop bounce\" trigger words, write each one word for word in the description: \"breasts bounce, shake, jiggle and sway\".
Per shot, put its LoRA phrase word for word into that [Shot N], once, tied to the shot's movement: Shot 1 \"causing her breasts to bounce up and down\"; Shot 2 \"breasts bounce, shake, jiggle and sway\".";

    #[test]
    fn a_motion_request_is_read_into_its_parts() {
        let input = parse(REQUEST).expect("a motion request");
        assert_eq!(input.refs.len(), 1);
        assert!(input.refs[0].line.ends_with("environment in <Picture 1>\"."));
        assert_eq!(input.shots.len(), 2);
        assert_eq!(input.shots[1].0, 3.036);
        assert!(input.shots[1].1.starts_with("Wide full-body shot"));
        assert_eq!(input.style, "natural live-action look, soft daylight, true colours");
        assert_eq!(input.loras.len(), 2);
        assert_eq!(input.loras[0].triggers.len(), 2);
        assert!(input.loras[0].hint.starts_with("Write 'The woman"), "{:?}", input.loras[0].hint);
        assert_eq!(input.plan, ["causing her breasts to bounce up and down", "breasts bounce, shake, jiggle and sway"]);
        assert_eq!(input.extra, ["Outfit: white heels."]);
        let p = phrases(&input);
        // The hint quotes the other phrase too, so the shot gets where its own phrase goes instead.
        assert_eq!(
            p[0].as_ref().map(|(_, h)| h.as_str()),
            Some("End the clause of the movement with \", causing her breasts to bounce up and down\".")
        );
        assert_eq!(p[1].as_ref().map(|(_, h)| h.as_str()), Some(""), "Slop's own hint is empty here");

        // Not for other roles, dialogue or a request without a video.
        assert!(parse(&REQUEST.replace("motion reference", "camera reference only")).is_none());
        assert!(parse(&format!("{REQUEST}\nShe says \"hi.\"")).is_none());
        assert!(parse("Ref 1: a woman (person). 6 s, one take: she waves.").is_none());
    }

    #[test]
    fn only_a_fresh_motion_write_with_the_setting_on_goes_by_sections() {
        use crate::gen::Mode;
        use crate::writer::{FollowUp, WriteJob};
        let mut job = WriteJob::from_text(Mode::R2v, REQUEST, GenParams::prompt_writer());
        assert!(job.by_sections().is_none(), "off unless the setting says so");
        job.sections = true;
        assert!(job.by_sections().is_some());
        let fix = FollowUp {
            previous_request: REQUEST.into(),
            previous_output: "x".into(),
            fix: "y".into(),
            parent_id: None,
        };
        assert!(WriteJob { followup: Some(fix), ..job.clone() }.by_sections().is_none(), "a fix never");
        assert!(WriteJob { mode: Mode::F2v, ..job.clone() }.by_sections().is_none());
        let plain = WriteJob::from_text(Mode::R2v, "Ref 1: a woman (person). 6 s, one take.", GenParams::default());
        assert!(WriteJob { sections: true, ..plain }.by_sections().is_none(), "no video: one request");
    }

    #[test]
    fn the_app_owns_labels_cuts_and_the_first_mention() {
        assert_eq!(
            fix_labels("Subject 1 is the woman in Picture 1, <Subject 2"),
            "<Subject 1> is the woman in <Picture 1>, <Subject 2>"
        );
        let subjects = "<Subject 1> is the woman in <Picture 1>, young.\n<Subject 2> is the outdoor walkway environment in <Picture 1>, with shrubs.";
        let c = cast(subjects).expect("a person");
        assert_eq!((c.person.as_str(), c.noun.as_str(), c.picture.as_str()), ("<Subject 1>", "woman", "<Picture 1>"));
        assert_eq!(c.place.as_deref(), Some("<Subject 2>"));

        assert_eq!(
            tidy_shot("A medium shot. The woman, the woman from Picture 1, stands in Subject 2.", 0, 0.0, &c),
            "[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>, stands in <Subject 2>."
        );
        assert_eq!(
            tidy_shot("[Shot 2] The camera cuts to a wide shot.", 1, 3.036, &c),
            "[Shot 2] At 00:03.036, the camera cuts to a wide shot."
        );
        assert_eq!(
            tidy_shot("[Shot 2] At 00:03.500, the camera cuts\n to a wide shot.", 1, 3.036, &c),
            "[Shot 2] At 00:03.036, the camera cuts to a wide shot."
        );
        assert_eq!(
            tidy_shot("[Shot 2] At 00:03.036, the camera cuts.", 1, 3.036, &c),
            "[Shot 2] At 00:03.036, the camera cuts."
        );
        // The slips of a written prompt: "from <Picture 1>" twice, no closing full stop.
        assert_eq!(
            tidy_shot(
                "A medium shot. <Subject 1>, the woman from <Picture 1>, from <Picture 1>, lifts her arms",
                0,
                0.0,
                &c
            ),
            "[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>, lifts her arms."
        );

        let slop = "breasts bounce, shake, jiggle and sway";
        let jiggle = "causing her breasts to jiggle side to side";
        assert!(phrase_is_clean(&format!("as she sways, her {slop}."), slop));
        assert!(!phrase_is_clean(&format!("Her chest {slop}."), slop));
        assert!(phrase_is_clean(&format!("She sways, {jiggle}."), jiggle));
        assert!(!phrase_is_clean(&format!("her hips shifting {jiggle}."), jiggle));
        assert!(!phrase_is_clean(&format!("She sways, {jiggle}, {jiggle}."), jiggle), "once");
        assert_eq!(add_phrase("She sways", jiggle, "woman"), format!("She sways. The woman keeps moving, {jiggle}."));
        assert_eq!(add_phrase("She sways.", slop, "woman"), format!("She sways. As she moves, her {slop}."));
        assert_eq!(repair_phrase(&format!("Her chest {slop}."), slop, "woman"), format!("Her {slop}."));
        assert_eq!(repair_phrase(&format!("She sways {slop}."), slop, "woman"), format!("She sways, her {slop}."));
        assert_eq!(
            repair_phrase(&format!("her hips shifting {jiggle}."), jiggle, "woman"),
            format!("her hips shifting, {jiggle}.")
        );
    }

    #[test]
    fn the_fixed_parts_pass_the_check() {
        let subjects = "<Subject 1> is the woman in <Picture 1>, young, with a very full bust.\n<Subject 2> is the \
                        outdoor walkway environment in <Picture 1>, with shrubs under soft daylight.";
        let c = cast(subjects);
        let shots = [
            "[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>, stands in <Subject 2> and raises both \
             arms, causing her breasts to bounce up and down.",
            "[Shot 2] At 00:03.036, the camera cuts to a wide full-body shot. The woman sways, and as she sways, her \
             breasts bounce, shake, jiggle and sway.",
        ];
        let prompt = format!(
            "subject_definitions:\n{subjects}\n\nsummary:\n{}\n\nretention_analysis:\n{}\n\ndetailed_description:\n{}\n{}\n\n\
             overall_soundscape: Light wind in the shrubs.\n\nnon_diegetic_music: N/A\n",
            summary(c.as_ref(), 2, Some("white ribbed top")),
            retention(subjects, c.as_ref(), 2, Some("white ribbed top")),
            style_sentence("natural live-action look, soft daylight, true colours"),
            shots.join("\n")
        );
        let ctx = crate::lint::LintContext {
            mode: crate::gen::Mode::R2v,
            ref_count: Some(1),
            duration_s: Some(4.0),
            video: Some(video::VideoFacts { role: VideoRole::Motion, shot_starts: vec![0.0, 3.036] }),
            lora_triggers: vec![
                "causing her breasts to bounce up and down".into(),
                "breasts bounce, shake, jiggle and sway".into(),
            ],
            ..crate::lint::LintContext::default()
        };
        let report = crate::lint::lint(&prompt, &ctx);
        // The two short sample shots are too short, nothing else.
        let errors: Vec<_> = report
            .issues
            .iter()
            .filter(|i| i.severity != crate::lint::Severity::Info && i.code != "description-short")
            .collect();
        assert!(errors.is_empty(), "{errors:?}\n{prompt}");
        assert!(prompt.contains(
            "<Subject 1> (appears in [Shot 1] to [Shot 2]): fully_preserved - her face, hair and figure and her white \
             ribbed top are retained, unchanged in every shot."
        ));
        assert!(prompt
            .contains("The target video shows <Subject 1>, dressed in her white ribbed top, moving in <Subject 2>"));
        assert_eq!(
            retention(subjects, c.as_ref(), 2, None).lines().next(),
            Some("<Subject 1> (appears in [Shot 1] to [Shot 2]): fully_preserved - her face, hair, figure and outfit are retained.")
        );
        assert!(
            prompt.contains("The target video is a clip with a natural live-action look, soft daylight, true colours.")
        );
    }

    #[test]
    fn her_clothes_are_named_in_every_shot() {
        // The <Subject 1> line of the prompt whose render lost her clothes.
        let subjects = "<Subject 1> is the woman in <Picture 1>, a woman in her early twenties with long straight \
                        black hair, fair skin, and a slim face. She has a very large full bust, a narrow waist, and \
                        wide full hips and thighs, and wears a white short-sleeve ribbed top with a deep V neckline \
                        and a row of small white buttons, stretched over her bust, a tight white midi skirt that ends \
                        below the knee, small pearl earrings, a thin silver necklace, and long white nails with pink \
                        tips.\n<Subject 2> is the outdoor paved path environment in <Picture 1>, with hedges.";
        let c = cast(subjects).expect("a person");
        let outfit = outfit_of(subjects, &c);
        assert_eq!(outfit.as_deref(), Some("white short-sleeve ribbed top and tight white midi skirt"));
        let blouse = "<Subject 1> is the woman in <Picture 1>, wearing a crisp white blouse and a black pencil \
                      skirt, black heels and gold earrings.";
        assert_eq!(outfit_of(blouse, &c).as_deref(), Some("crisp white blouse, black pencil skirt and black heels"));
        assert_eq!(outfit_of("<Subject 1> is the woman in <Picture 1>, young.", &c), None);

        // The line of the render whose skirt was never named again: "..., paired with a ... skirt".
        let paired = "<Subject 1> is the woman in <Picture 1>, a young woman in her early twenties with a pale, \
                      smooth face, soft features, and long straight black hair falling past her shoulders with blunt \
                      bangs across her forehead. She has a full bust with very large, heavy breasts, a narrow waist, \
                      wide hips, and thick thighs, and wears a fitted white short-sleeve top with a deep V-neckline \
                      and a row of small white buttons down the front, paired with a tight white midi skirt that hugs \
                      her hips and thighs, a thin silver necklace with a small pendant, small pearl earrings, and long \
                      white nails with pink accents.";
        assert_eq!(outfit_of(paired, &c).as_deref(), Some("fitted white short-sleeve top and tight white midi skirt"));
        assert_eq!(hair_of(paired, &c).as_deref(), Some("long straight black hair falling past her shoulders"));
        let bun = "<Subject 1> is the woman in <Picture 1>, young, with dark brown hair in a high bun and a fringe.";
        assert_eq!(hair_of(bun, &c).as_deref(), Some("dark brown hair in a high bun"));
        assert_eq!(hair_of(subjects, &c).as_deref(), Some("long straight black hair"));
        assert_eq!(hair_of(blouse, &c), None);

        // The line of the first write with the new description: "a separate ... skirt to mid-calf"
        // and "long, straight, black hair worn loose down the back over the shoulders".
        let newer = "<Subject 1> is the woman in <Picture 1>, a 25-year-old adult woman with long, straight, black \
                     hair worn loose down the back over the shoulders and straight bangs across the forehead, fair \
                     skin, dark brown eyes, pale pink lips, small white stud earrings and a thin silver chain necklace \
                     with a small round pendant. She has a slim waist and narrow hips with a very full bust and thick \
                     thighs, and wears a separate white short-sleeved ribbed knit top with a deep V neckline and \
                     small buttons, paired with a separate white fitted pencil skirt to mid-calf.";
        assert_eq!(
            outfit_of(newer, &c).as_deref(),
            Some("white short-sleeved ribbed knit top and white fitted pencil skirt")
        );
        assert_eq!(
            hair_of(newer, &c).as_deref(),
            Some("long straight black hair worn loose down the back over the shoulders")
        );
        // Cut after ten words, it does not end on "toward the".
        let cut = "<Subject 1> is the woman in <Picture 1>, with fair skin, long black hair hanging loose down her \
                   back past her hips toward the back of her thighs.";
        assert_eq!(hair_of(cut, &c).as_deref(), Some("long black hair hanging loose down her back past her hips"));
        let skin = "<Subject 1> is the woman in <Picture 1>, fair skin, long black hair, a white dress and a pair of \
                    white sneakers.";
        assert_eq!(hair_of(skin, &c).as_deref(), Some("long black hair"), "a comma after skin ends it");

        let only = |outfit: &str| Anchor { outfit: Some(outfit.to_string()), ..Anchor::default() };
        let shot = "[Shot 6] At 00:09.810, the camera cuts to a rear view, steady framing. The woman sways.";
        assert_eq!(
            anchor_shot(shot, &only("white top and skirt"), &c),
            "[Shot 6] At 00:09.810, the camera cuts to a rear view, steady framing. She is dressed in her white top \
             and skirt. The woman sways."
        );
        let named = "[Shot 1] A wide shot of her white top and skirt.";
        assert_eq!(anchor_shot(named, &only("white top and skirt"), &c), named, "named already");
        // Where she is introduced, the clothes and hair join the introduction (not "She is ..." before it).
        let all = Anchor {
            outfit: Some("white top and skirt".into()),
            hair: Some("long black hair".into()),
            place: Some(short_place("an outdoor paved path beside a red-brown building", "<Picture 1>")),
        };
        let first = "[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>, lifts both arms.";
        assert_eq!(
            anchor_shot(first, &all, &c),
            "[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>, dressed in her white top and skirt, with \
             her long black hair, lifts both arms."
        );
        // Later shots say where she is too, so a shot like the video's does not take its place.
        assert_eq!(
            anchor_shot(shot, &all, &c),
            "[Shot 6] At 00:09.810, the camera cuts to a rear view, steady framing. She is on the outdoor paved path \
             from <Picture 1>, dressed in her white top and skirt, with her long black hair. The woman sways."
        );
        let cafe =
            Anchor { place: Some("<Subject 2>".into()), hair: Some("short red hair".into()), ..Anchor::default() };
        assert!(anchor_shot(shot, &cafe, &c).contains("She is in <Subject 2>, with her short red hair. The woman"));
        let hair = Anchor { hair: Some("short red hair".into()), ..Anchor::default() };
        assert!(anchor_shot(shot, &hair, &c).contains("She has her short red hair."));
        let man = Cast { noun: "man".into(), ..c.clone() };
        assert_eq!(c.setting, None);
        assert_eq!(
            anchor_shot("[Shot 2] A wide shot", &only("white top"), &man),
            "[Shot 2] A wide shot He is dressed in his white top."
        );
        assert_eq!(short_place("A quiet cafe with tall windows", "<Picture 2>"), "the quiet cafe from <Picture 2>");
        assert_eq!(short_place("a sunny beach", "<Picture 1>"), "the sunny beach from <Picture 1>");
    }

    #[test]
    fn a_phrase_after_her_expression_goes_back_to_the_movement() {
        let jiggle = "causing her breasts to jiggle side to side";
        // Shots 1, 4 and 5 of the prompt whose phrases followed her expression.
        let one = format!(
            "[Shot 1] A medium shot, steady framing. The woman lifts both arms overhead. Her hips shift subtly, and her \
             expression stays soft and relaxed, {jiggle}."
        );
        assert_eq!(
            phrase_off_expression(&one, jiggle),
            format!(
                "[Shot 1] A medium shot, steady framing. The woman lifts both arms overhead. Her hips shift subtly, \
                 {jiggle}, and her expression stays soft and relaxed."
            )
        );
        let four = format!(
            "[Shot 4] At 00:06.373, the camera cuts to a wide shot. The woman sways her hips. Her right arm rises, then \
             lowers back down. She keeps a neutral, calm expression, {jiggle}."
        );
        assert_eq!(
            phrase_off_expression(&four, jiggle),
            format!(
                "[Shot 4] At 00:06.373, the camera cuts to a wide shot. The woman sways her hips. Her right arm rises, \
                 then lowers back down, {jiggle}. She keeps a neutral, calm expression."
            )
        );
        let five = format!(
            "[Shot 5] At 00:08.041, the camera cuts to a low angle. The woman turns her body to the right as her right \
             hand drops toward her thigh, her expression staying open and relaxed, {jiggle}."
        );
        assert!(phrase_off_expression(&five, jiggle)
            .ends_with(&format!("drops toward her thigh, {jiggle}, her expression staying open and relaxed.")));
        // Tied to a movement already, or nothing to move it to: as it is.
        let fine = format!("[Shot 2] A wide shot. The woman sways her hips, {jiggle}.");
        assert_eq!(phrase_off_expression(&fine, jiggle), fine);
        let smile = format!("[Shot 2] A wide shot. She smiles and sways, {jiggle}.");
        assert_eq!(phrase_off_expression(&smile, jiggle), smile);
        let alone = format!("[Shot 3] A close shot. Her expression stays calm, {jiggle}.");
        assert_eq!(phrase_off_expression(&alone, jiggle), alone, "the framing sentence takes no phrase");
    }

    #[test]
    fn a_person_and_place_picture_gives_one_subject() {
        let answer = "Subject 1 is the woman in Picture 1, young, and wears a white ribbed top and a white midi \
                      skirt.\nPlace: An outdoor paved path beside a reddish-brown building under soft daylight.";
        assert_eq!(
            place_of(answer).as_deref(),
            Some("an outdoor paved path beside a reddish-brown building under soft daylight")
        );
        assert_eq!(place_of("- Place: a cafe."), Some("a cafe".to_string()));
        assert_eq!(place_of("<Subject 1> is the woman in <Picture 1>."), None);

        let subjects = fix_labels(answer).lines().next().unwrap_or_default().to_string();
        let c = Cast { setting: place_of(answer), ..cast(&subjects).expect("a person") };
        assert_eq!(c.place, None, "no place subject");
        // Her line ends with what is kept, her clothes by name (as in the prompts written from the photo).
        let outfit = outfit_of(&subjects, &c);
        assert_eq!(outfit.as_deref(), Some("white ribbed top and white midi skirt"));
        let kept = with_preserve(&subjects, &c, outfit.as_deref());
        assert!(
            kept.ends_with(
                "white midi skirt. Preserve her exact identity, face, hairstyle, body proportions, white ribbed top and \
                 white midi skirt."
            ),
            "{kept}"
        );
        assert_eq!(with_preserve(&kept, &c, outfit.as_deref()), kept, "once");
        assert!(with_preserve(&subjects, &c, None)
            .ends_with("Preserve her exact identity, face, hairstyle and body proportions."));

        let s = summary(Some(&c), 6, Some("white ribbed top and white midi skirt"));
        assert!(
            s.ends_with(
                "The target video shows <Subject 1>, dressed in her white ribbed top and white midi skirt, moving on an \
                 outdoor paved path beside a reddish-brown building under soft daylight, in 6 shots that follow the \
                 cuts, camera and movement of <Video 1>."
            ),
            "{s}"
        );
        let r = retention(&kept, Some(&c), 6, Some("white ribbed top"));
        assert_eq!(r.lines().count(), 2, "her line and <Video 1>'s: {r}");

        let input = parse(REQUEST).expect("parts");
        let first = shot_messages(&input, &kept, &c, 0, None);
        assert!(first[1].content.contains("The place, from <Picture 1> (name it in a few words): an outdoor paved"));
        assert!(first[1].content.contains("<Subject 1>, the woman from <Picture 1>, <where she is in the place>"));
    }

    #[test]
    fn each_shot_keeps_exactly_its_own_phrase() {
        let triggers: Vec<String> = [
            "causing her breasts to jiggle side to side",
            "causing her breasts to bounce up and down",
            "breasts bounce, shake, jiggle and sway",
        ]
        .map(String::from)
        .to_vec();
        let (jiggle, bounce) = (triggers[0].as_str(), triggers[1].as_str());
        // Shot 2 of that prompt: its own phrase twice and the other once.
        let shot2 = format!(
            "She holds her hands behind her head, {bounce}. She shifts her weight, {bounce}, then turns. Her hips sway, \
             {jiggle}, as her legs cross."
        );
        assert_eq!(
            one_phrase(&shot2, bounce, &triggers),
            format!("She holds her hands behind her head, {bounce}. She shifts her weight, then turns. Her hips sway, as her legs cross.")
        );
        // Shot 5: the wrong phrase is swapped for the planned one.
        let shot5 = format!("She turns to the right, her hips swaying, {jiggle}.");
        assert_eq!(
            one_phrase(&shot5, bounce, &triggers),
            format!("She turns to the right, her hips swaying, {bounce}.")
        );
        let slop = format!("As she sways, her {}.", triggers[2]);
        assert_eq!(one_phrase(&slop, &triggers[2], &triggers), slop, "a clean shot stays");
    }

    #[test]
    fn a_write_asks_each_part_and_joins_them() {
        let input = parse(REQUEST).expect("parts");
        let mut asked = Vec::new();
        let answer = |step: Step, messages: &[ChatMessage], _: &GenParams| -> Result<ChatResult, ()> {
            asked.push((step, messages[1].content.clone()));
            let content = match step {
                // Bonsai drops the brackets and the phrase of shot 2 the first time.
                Step::Subjects => {
                    "Subject 1 is the woman in Picture 1, young. She has a very full bust, and wears a white ribbed \
                     top with small buttons, a tight white midi skirt that ends below the knee and a silver necklace.\n\
                     Subject 2 is the outdoor walkway environment in Picture 1, with shrubs."
                        .to_string()
                }
                Step::Shot(1, _) => "[Shot 1] A medium shot from the thighs up. The woman raises both arms, causing \
                                     her breasts to bounce up and down."
                    .to_string(),
                Step::Shot(2, _) => "At 00:03.036, the camera cuts to a wide shot. Her chest breasts bounce, shake, \
                                     jiggle and sway."
                    .to_string(),
                _ => "Light wind in the shrubs.".to_string(),
            };
            Ok(ChatResult { content, elapsed_ms: 1000, ..ChatResult::default() })
        };
        let result = write(&input, &[], &GenParams::prompt_writer(), answer).expect("written");
        let steps: Vec<Step> = asked.iter().map(|(s, _)| *s).collect();
        assert_eq!(steps, [Step::Subjects, Step::Shot(1, 2), Step::Shot(2, 2), Step::Shot(2, 2), Step::Sound]);
        assert!(asked[0].1.contains("Outfit: white heels."), "the extra lines go along");
        assert!(asked[1]
            .1
            .contains("LoRA phrase, word for word, and no other: \"causing her breasts to bounce up and down\""));
        assert!(!asked[1].1.contains("causing her breasts to jiggle side to side"), "no hint quoting the other phrase");
        assert!(asked[1]
            .1
            .contains("End the clause of the movement with \", causing her breasts to bounce up and down\"."));
        assert!(!asked[1].1.contains("Shot 2"), "a shot sees only its own notes");
        let p = &result.content;
        assert!(p.starts_with("subject_definitions:\n<Subject 1> is the woman in <Picture 1>"), "{p}");
        // Her clothes in every shot: in shot 1 in her introduction, later after the framing.
        assert!(
            p.contains(
                "[Shot 1] A medium shot from the thighs up. <Subject 1>, the woman from <Picture 1>, dressed in her \
                 white ribbed top and tight white midi skirt, raises"
            ),
            "{p}"
        );
        // Still broken after the second answer: the words around the phrase are repaired.
        assert!(
            p.contains(
                "[Shot 2] At 00:03.036, the camera cuts to a wide shot. She is in <Subject 2>, dressed in her white \
                 ribbed top and tight white midi skirt. Her breasts bounce, shake, jiggle and sway."
            ),
            "{p}"
        );
        assert!(p.contains("dressed in her white ribbed top and tight white midi skirt, moving in <Subject 2>"), "{p}");
        assert!(p.contains("fully_preserved - the place, its objects and its light are retained."));
        assert_eq!(result.elapsed_ms, 5000);
        assert!(result.reasoning.starts_with("Written section by section: Writing subject_definitions"));
    }

    const TAKE: &str = "Ref 1: a young woman with long black hair in a white ribbed top and a white pencil skirt; \
an outdoor paved walkway beside red walls (person and place). Use the place from Ref 1.
6 s (real length 6.58 s), one take: she shakes her body. Camera: slow push-in. Style: film look: 35mm anamorphic, \
soft grain.
LoRA \"Breastplay jiggle\" trigger words, write each one word for word in the description: \"causing her breasts to \
jiggle side to side\". Write it for sways, not 'causing her breasts to bounce up and down'.
LoRA \"Slop bounce\" trigger words, write each one word for word in the description: \"breasts bounce, shake, jiggle \
and sway\". Tie it to her movement.";

    #[test]
    fn one_take_without_a_video_is_written_in_parts() {
        let input = parse(TAKE).expect("a take");
        assert!(!input.video);
        assert_eq!(input.seconds, 6);
        assert_eq!(input.shots, vec![(0.0, "she shakes her body.".to_string())]);
        assert_eq!(input.style, "film look: 35mm anamorphic, soft grain");
        assert!(input.extra.contains(&"Camera: slow push-in.".to_string()));
        // Cuts without a video, or no action: the one-request writer.
        assert!(parse(&TAKE.replace("one take", "2 cuts")).is_none());
        assert!(parse(&TAKE.replace(": she shakes her body.", ".")).is_none());

        let mut asked = Vec::new();
        let answer = |step: Step, messages: &[ChatMessage], _: &GenParams| -> Result<ChatResult, ()> {
            asked.push((step, messages[1].content.clone()));
            let content = match step {
                Step::Subjects => "<Subject 1> is the woman in <Picture 1>, a 25-year-old adult woman with long black \
                                   hair. She has a full figure, and wears a white ribbed top and a white pencil skirt.\n\
                                   Place: an outdoor paved walkway beside red walls."
                    .to_string(),
                // Only one of the two phrases.
                Step::Shot(..) => "A medium shot. The woman shakes her body from side to side, causing her breasts to \
                                   jiggle side to side, then slows down."
                    .to_string(),
                Step::Summary => "The target video shows <Subject 1>, dressed in her white ribbed top and white pencil \
                                  skirt, shaking her body on a paved walkway, in one continuous take of 6 seconds."
                    .to_string(),
                Step::Sound => "Soft wind.".to_string(),
            };
            Ok(ChatResult { content, ..ChatResult::default() })
        };
        let result = write(&input, &[], &GenParams::prompt_writer(), answer).expect("written");
        let steps: Vec<Step> = asked.iter().map(|(s, _)| *s).collect();
        assert_eq!(steps, [Step::Subjects, Step::Shot(1, 1), Step::Summary, Step::Sound]);
        let take = &asked[1].1;
        assert!(take.contains("What happens in the take (6 seconds): she shakes her body."), "{take}");
        assert!(
            take.contains("\"causing her breasts to jiggle side to side\"; \"breasts bounce, shake, jiggle and sway\"")
        );
        assert!(!take.contains("bounce up and down"), "a hint quoting another phrase is left out: {take}");
        assert!(take.contains(&format!("About {} words.", take_words(6))));
        let p = &result.content;
        assert!(p.contains("Preserve her exact identity, face, hairstyle, body proportions,"), "{p}");
        assert!(p.contains("in one continuous take of 6 seconds."), "{p}");
        assert!(p.contains("breasts bounce, shake, jiggle and sway"), "the missing phrase is added: {p}");
        assert!(!p.contains("<Video 1>"), "{p}");
        assert!(p.contains("[Shot 1] A medium shot. <Subject 1>, the woman from <Picture 1>,"), "{p}");
        assert_eq!(p.matches("[Shot ").count(), 2, "one shot (and the retention line): {p}");
    }

    #[test]
    fn a_take_summary_always_says_who_and_how_long() {
        let begin = "The target video shows <Subject 1>, dressed in her white top,";
        let end = "in one continuous take of 6 seconds.";
        assert_eq!(
            take_summary("The target video shows <Subject 1>, dressed in her white top, dancing on the path.", begin, end, "x"),
            "[reference generation] The target video shows <Subject 1>, dressed in her white top, dancing on the path, \
             in one continuous take of 6 seconds."
        );
        assert_eq!(
            take_summary("Sure! Here it is", begin, end, "she shakes her body."),
            "[reference generation] The target video shows <Subject 1>, dressed in her white top, shakes her body, in \
             one continuous take of 6 seconds."
        );
    }

    #[test]
    fn a_missing_phrase_goes_where_the_movement_is() {
        let take = "[Shot 1] A medium shot. She stands still, looking at the camera. Then she shakes her torso from \
                    side to side. Finally she stops, her expression calm as the clip ends.";
        let jiggle = "causing her breasts to jiggle side to side";
        assert_eq!(
            insert_phrase(take, jiggle, "woman"),
            "[Shot 1] A medium shot. She stands still, looking at the camera. Then she shakes her torso from side to \
             side, causing her breasts to jiggle side to side. Finally she stops, her expression calm as the clip ends."
        );
        let slop = "breasts bounce, shake, jiggle and sway";
        assert!(insert_phrase(take, slop, "woman")
            .contains("from side to side. As she moves, her breasts bounce, shake, jiggle and sway. Finally"));
        // No movement sentence: at the end, as before.
        assert!(
            insert_phrase("[Shot 1] A wide shot. The light is soft.", jiggle, "woman").ends_with(&format!("{jiggle}."))
        );
    }
}
