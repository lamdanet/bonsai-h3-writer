//! The prompt of a watched video ([`crate::watch`]): the video as it is, in as much detail as the
//! Watch page wrote - every movement and camera move of each ticked shot, at its time - or with
//! parts of the subject taken from a picture (face and hair, body, clothes: each from the video or
//! from the picture) and the place from the video, the same picture or another one.
//!
//! Only what is used is described: the picture's parts taken, the video's parts kept (from a still
//! of the shot) and the place, each by Bonsai on its own ([`Setup::needed`]), so the picture's
//! other clothes or pose and the video's replaced looks never reach the request.
//!
//! [`request`] builds the request in the lines the r2v writer reads: the pictures (`Ref N:`), the
//! video to recreate (`Video 1: ... recreate ...`, its retention line, one `Shot N` line per shot
//! with its cut time) and the length line. The writer writes it in one request; the form without
//! the video comes from [`crate::variants::without_video`].

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::lengths;
use crate::request::RefRole;
use crate::subject_detail;
pub use crate::subject_detail::Detail;
use crate::video::VideoRole;
use crate::watch::{self, SavedShot};

/// Where the place comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceFrom {
    /// The video's place.
    #[default]
    Video,
    /// The picture's place.
    SamePicture,
    /// Another picture.
    OtherPicture,
}

/// A part of the subject's look: from the video or from the picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    FaceHair,
    Body,
    Clothes,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::FaceHair, Part::Body, Part::Clothes];

    /// On the page.
    pub fn label(self) -> &'static str {
        match self {
            Part::FaceHair => "Face & hair",
            Part::Body => "Body",
            Part::Clothes => "Clothes",
        }
    }

    /// In the request.
    pub fn words(self) -> &'static str {
        match self {
            Part::FaceHair => "face and hair",
            Part::Body => "body shape and proportions",
            Part::Clothes => "outfit",
        }
    }

    /// What Bonsai describes for it.
    pub fn roles(self) -> &'static [RefRole] {
        match self {
            Part::FaceHair => &[RefRole::Face, RefRole::Hair],
            Part::Body => &[RefRole::Body],
            Part::Clothes => &[RefRole::Outfit],
        }
    }
}

/// What a description is of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The picture (the subject's parts taken, its place).
    Picture,
    /// A still of the video's first ticked shot (the subject's parts kept).
    Video,
    /// The place's own picture.
    PlacePicture,
}

impl Source {
    pub fn id(self) -> &'static str {
        match self {
            Source::Picture => "picture",
            Source::Video => "video",
            Source::PlacePicture => "place",
        }
    }

    /// On the page.
    pub fn label(self) -> &'static str {
        match self {
            Source::Picture => "your picture",
            Source::Video => "the video",
            Source::PlacePicture => "the place's picture",
        }
    }
}

/// A description: the text used (Bonsai's or edited), Bonsai's own and the image it is of.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Text {
    pub text: String,
    pub auto: Option<String>,
    pub from: Option<PathBuf>,
}

impl Text {
    /// Edited by hand.
    pub fn edited(&self) -> bool {
        self.auto.as_deref().is_some_and(|a| a.trim() != self.text.trim())
    }
}

/// What the prompt changes, and the prompt last written (kept per video in [`watch::Saved`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// The picture the subject's parts (or the place) can come from.
    pub picture: Option<PathBuf>,
    /// The parts taken from the picture (the others stay as in the video).
    pub face_hair: bool,
    pub body: bool,
    pub outfit: bool,
    pub place: PlaceFrom,
    pub place_picture: Option<PathBuf>,
    /// What Bonsai sees, by [`Setup::key`] (`picture:face`, `video:outfit`, `place:place`).
    pub texts: BTreeMap<String, Text>,
    /// Write it with the video as a reference (`<Video 1>`); else the prompt alone.
    pub with_video: bool,
    /// The prompt as written (with the video; [`crate::variants::without_video`] gives the other).
    pub prompt: String,
    /// How much of the picture's subject the prompt writes (Low: who it is, the picture gives the
    /// rest).
    pub detail: Detail,
    /// The key of the request `prompt` was written from (empty: not known): another request now
    /// means the prompt is out of date.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub made_from: String,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            picture: None,
            face_hair: true,
            body: true,
            outfit: true,
            place: PlaceFrom::Video,
            place_picture: None,
            texts: BTreeMap::new(),
            with_video: true,
            prompt: String::new(),
            detail: Detail::Low,
            made_from: String::new(),
        }
    }
}

impl Setup {
    /// The key of a description.
    pub fn key(source: Source, role: RefRole) -> String {
        format!("{}:{}", source.id(), role.id())
    }

    /// `part` comes from the picture (there is one and it is picked).
    pub fn from_picture(&self, part: Part) -> bool {
        self.picture.is_some()
            && match part {
                Part::FaceHair => self.face_hair,
                Part::Body => self.body,
                Part::Clothes => self.outfit,
            }
    }

    pub fn set_from_picture(&mut self, part: Part, on: bool) {
        match part {
            Part::FaceHair => self.face_hair = on,
            Part::Body => self.body = on,
            Part::Clothes => self.outfit = on,
        }
    }

    /// The character: all of it from the picture (`true`) or from the video.
    pub fn set_character(&mut self, from_picture: bool) {
        for part in Part::ALL {
            self.set_from_picture(part, from_picture);
        }
    }

    /// The whole character comes from the picture.
    pub fn whole_from_picture(&self) -> bool {
        Part::ALL.into_iter().all(|p| self.from_picture(p))
    }

    /// Low detail for a character from the picture: the prompt says who it is and keeps the
    /// picture's look ([`subject_detail::low_line`]); nothing else of it is described.
    pub fn low(&self) -> bool {
        self.detail == Detail::Low && self.whole_from_picture()
    }

    /// Some part of the subject comes from the picture.
    pub fn swaps(&self) -> bool {
        Part::ALL.into_iter().any(|p| self.from_picture(p))
    }

    /// The place comes from the picture (there is one).
    pub fn place_from_picture(&self) -> bool {
        self.place == PlaceFrom::SamePicture && self.picture.is_some()
    }

    /// The descriptions the request needs: with a swap every part of the subject (from the
    /// picture or, kept, from the video), and the place from a picture.
    pub fn needed(&self) -> Vec<(Source, RefRole)> {
        let mut out = Vec::new();
        if self.low() {
            out.push((Source::Picture, RefRole::Who));
        } else if self.swaps() {
            for part in Part::ALL {
                let source = if self.from_picture(part) { Source::Picture } else { Source::Video };
                out.extend(part.roles().iter().map(|&r| (source, r)));
            }
        }
        if self.place_from_picture() {
            out.push((Source::Picture, RefRole::Place));
        }
        if self.place == PlaceFrom::OtherPicture && self.place_picture.is_some() {
            out.push((Source::PlacePicture, RefRole::Place));
        }
        out
    }

    /// A description's text ("" when there is none).
    pub fn text(&self, source: Source, role: RefRole) -> &str {
        self.texts.get(&Self::key(source, role)).map_or("", |t| t.text.as_str())
    }

    /// A part's description from `source` (its roles' texts one after another).
    pub fn part_text(&self, source: Source, part: Part) -> String {
        let texts: Vec<String> =
            part.roles().iter().map(|&r| one_line(self.text(source, r))).filter(|t| !t.is_empty()).collect();
        texts.join(". ")
    }

    /// Why it cannot be written yet (`None`: it can).
    pub fn missing(&self) -> Option<&'static str> {
        match self.place {
            PlaceFrom::SamePicture if self.picture.is_none() => {
                return Some("The place is your picture's, but there is no picture: choose one, or another place.");
            }
            PlaceFrom::OtherPicture if self.place_picture.is_none() => {
                return Some("Choose the picture of the place.");
            }
            _ => {}
        }
        if self.needed().into_iter().any(|(s, r)| self.text(s, r).trim().is_empty()) {
            return Some("The model has not described the pictures yet.");
        }
        None
    }
}

/// The new video in a sentence, for the page: who, where, and that it moves like the video.
pub fn summary(setup: &Setup, picture: &str, place_picture: &str) -> String {
    let (taken, kept): (Vec<Part>, Vec<Part>) = Part::ALL.into_iter().partition(|&p| setup.from_picture(p));
    let names = |parts: &[Part]| {
        let labels: Vec<String> = parts.iter().map(|p| p.label().to_lowercase()).collect();
        list(&labels.iter().map(String::as_str).collect::<Vec<_>>())
    };
    let who = match (taken.is_empty(), kept.is_empty()) {
        (true, _) => "The subject as in the video".to_string(),
        (false, true) => format!("The subject from {picture} (face & hair, body and clothes)"),
        (false, false) => {
            format!("The subject with the {} from {picture} and the {} from the video", names(&taken), names(&kept))
        }
    };
    let place = match setup.place {
        PlaceFrom::Video => "at the video's place".to_string(),
        PlaceFrom::SamePicture if setup.picture.is_some() => format!("at the place in {picture}"),
        PlaceFrom::OtherPicture if setup.place_picture.is_some() => format!("at the place in {place_picture}"),
        _ => "at a place still to choose".to_string(),
    };
    format!("{who}, {place}, moving like the video.")
}

/// The ticked shots make one clip: where it starts in the video and how long it is (`None` when
/// they leave a gap - the reference video would not match).
pub fn span(shots: &[SavedShot]) -> Option<(f32, f32)> {
    let (first, last) = (shots.first()?, shots.last()?);
    let gap = shots.windows(2).any(|w| (w[1].start_s - w[0].end_s).abs() > 0.06);
    (!gap).then_some((first.start_s, last.end_s - first.start_s))
}

/// The requested length (seconds) for a clip of `length` seconds: the longest whose real H3 length
/// fits. Under 3.04 s the shorter H3 lengths (0.92, 1.63, 2.33 s) as 0.9 / 1.6 / 2.3 s: a 3 s
/// render of a 1.67 s motion video stretched the movement and made up the rest.
pub fn duration(length: f32) -> f32 {
    if length + 0.06 >= lengths::real_seconds(3.0) {
        return crate::video::suggested_duration(length) as f32;
    }
    // The H3 grid is 17k+5 frames: 22, 39, 56 (the nearest at or under the clip, a hair over is
    // fine: the last frame holds).
    let frames = [22_u32, 39, 56].into_iter().rev().find(|&f| f as f32 / 24.0 <= length + 0.06).unwrap_or(22);
    (frames as f32 / 24.0 * 10.0).floor() / 10.0
}

/// A requested duration as written (`3`, `1.6`).
pub fn duration_text(seconds: f32) -> String {
    match seconds.fract().abs() < 0.01 {
        true => format!("{seconds:.0}"),
        false => format!("{seconds:.1}"),
    }
}

/// The longest H3 prompt (seconds requested).
pub const MAX_DURATION: u32 = 30;

/// A clip of `length` seconds fits in one prompt.
pub fn fits(length: f32) -> bool {
    length <= lengths::real_seconds(MAX_DURATION as f32) + 0.05
}

/// Words per shot: the guide's 350-500 words of detailed_description shared by the shots, at
/// least 60 each (a clip of many shots goes a little over).
pub fn words_per_shot(shots: usize) -> usize {
    (500 / shots.max(1)).clamp(60, 450) / 10 * 10
}

/// `<Video 1>`'s line in subject_definitions (the guide's video-structure item).
pub const VIDEO_LINE: &str =
    "<Video 1> is the reference for the target video's cuts, camera moves, movement and timing.";

/// The summary sentence when the subject is another one than the video's: what of the video's
/// subject does not appear (the parts the picture gives, the place when it is not the video's).
fn excluded(setup: &Setup) -> String {
    let mut gone: Vec<&str> = Vec::new();
    if setup.from_picture(Part::FaceHair) {
        gone.extend(["face", "hair"]);
    }
    if setup.from_picture(Part::Body) {
        gone.push("figure");
    }
    if setup.from_picture(Part::Clothes) {
        gone.push("clothes");
    }
    if setup.place != PlaceFrom::Video {
        gone.push("place");
    }
    let keeps = match setup.from_picture(Part::Body) {
        true => ", and <Subject 1> keeps exactly their own body size and proportions",
        false => "",
    };
    format!(
        "<Subject 1> moves exactly as the person in <Video 1> does, beat for beat, with the same turns, arm and leg \
         moves, poses and timing; that person is someone else, and their {} do not appear{keeps}.",
        list(&gone)
    )
}

fn plural(n: usize, word: &str) -> String {
    match n {
        1 => format!("one {word}"),
        n => format!("{n} {word}s"),
    }
}

/// The `name:` sections of a Watch text (`Look`, `Pose`, `Motion`, `Camera`, `Environment`, `Beats`),
/// each as one paragraph, in order.
pub fn sections(text: &str) -> Vec<(String, String)> {
    const NAMES: [&str; 7] = ["look", "pose", "motion", "character", "camera", "environment", "beats"];
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches(['*', '#', ' ']).replace("**", "");
        let head = trimmed.split_once(':').map(|(h, rest)| (h.trim().to_ascii_lowercase(), rest.trim().to_string()));
        // "Start pose:", "End pose:", "Pose (start/end):", "Poses:" are the pose; a second one joins
        // the first (the start and the end pose).
        let head = head.map(|(h, rest)| match h.as_str() {
            "start pose" | "end pose" | "poses" => ("pose".to_string(), rest),
            _ if h.starts_with("pose (") => ("pose".to_string(), rest),
            _ => (h, rest),
        });
        if let (Some((h, rest)), Some((last, body))) = (&head, out.last_mut()) {
            if h == "pose" && last == "pose" {
                body.push(' ');
                body.push_str(rest);
                continue;
            }
        }
        match head {
            Some((h, rest)) if NAMES.contains(&h.as_str()) => out.push((h, rest)),
            _ if trimmed.is_empty() => {}
            _ => {
                if let Some((head, body)) = out.last_mut() {
                    if !body.is_empty() {
                        // The beats are one per line: kept apart in the paragraph (without a full
                        // stop before the semicolon).
                        if head == "beats" {
                            body.truncate(body.trim_end_matches('.').len());
                            body.push_str("; ");
                        } else {
                            body.push(' ');
                        }
                    }
                    body.push_str(&trimmed);
                }
            }
        }
    }
    out
}

/// The `name` section of a Watch text (`motion` also finds `character`).
pub fn section(text: &str, name: &str) -> Option<String> {
    sections(text)
        .into_iter()
        .find(|(h, _)| h == name || (name == "motion" && h == "character"))
        .map(|(_, b)| b)
        .filter(|b| !b.is_empty())
}

/// The `[Shot N]` paragraphs made from what Bonsai wrote watching each shot - its camera, the pose
/// at the start, every beat and the pose at the end, in those words - for the prompt in place of
/// the shots Bonsai writes from them: rewriting the notes once more, it swapped arms, sides and
/// front and back, and dropped the end pose. `place` is the label number of the place in the
/// prompt's subject_definitions. `None` when a shot has no beats (its text is used as Bonsai
/// writes it).
pub fn shot_paragraphs(shots: &[SavedShot], setup: &Setup, written: &str) -> Option<Vec<String>> {
    paragraphs(shots, setup, written, None)
}

/// One stretch of a shot without times ([`crate::copy_motion`]): where it starts (0-1 of the
/// shot), what the body keeps doing through it, and the camera during it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TimedPart {
    pub at: f32,
    pub body: String,
    pub camera: Option<String>,
}

/// The shots of a prompt without the video and without times ([`crate::copy_motion`]): each shot's
/// stretches (`parts`), its opening moment (`openings`), where each shot starts in the clip of the
/// length picked (`starts`), and whether the clip is one shot (milestones then say "the clip").
#[derive(Debug, Clone, Copy)]
pub struct Untimed<'a> {
    pub parts: &'a [Vec<TimedPart>],
    pub openings: &'a [Option<String>],
    pub starts: &'a [f32],
    pub single: bool,
}

/// The `[Shot N]` paragraphs of a prompt with no reference video and no times inside a shot: the
/// place and the outfit as [`shot_paragraphs`] gives them, the opening moment, then each stretch of
/// the shot from its milestone ("By about halfway through the clip, ...") with its camera. Only the
/// cuts keep a time (`At MM:SS.mmm`, from `starts`).
pub fn untimed_paragraphs(shots: &[SavedShot], setup: &Setup, written: &str, how: Untimed<'_>) -> Option<Vec<String>> {
    let n = shots.len();
    if how.parts.len() != n || how.starts.len() != n || how.openings.len() != n {
        return None;
    }
    paragraphs(shots, setup, written, Some(how))
}

/// Said in each shot without times: the camera keeps moving.
pub const HANDHELD_SENTENCE: &str =
    "The camera is handheld and always moving a little - drifting, tilting and rolling - and never locks off";

/// Said after a shot's stretches: in order, none skipped.
pub const PACE_SENTENCE: &str = "Each part plays out fully in this order, and none of them is skipped";

/// `text` without its times (`From 0.00 s to 1.67 s`, `between 0.5 and 1 s`, `(0.25-0.50 s)`, `at
/// 1.2 s`, `over 2 seconds`), each sentence starting with a capital.
pub fn untimed(text: &str) -> String {
    static RES: std::sync::OnceLock<[regex::Regex; 4]> = std::sync::OnceLock::new();
    let res = RES.get_or_init(|| {
        let n = r"\d+(?:\.\d+)?";
        [
            regex::Regex::new(&format!(
                r"(?i)\b(?:from|between)\s+{n}\s*(?:s|sec|seconds?)?\s*(?:to|and|until|-|–)\s*{n}\s*(?:s|sec|seconds?)\b,?\s*"
            ))
            .expect("from-to"),
            regex::Regex::new(&format!(r"(?i),?\s*\(?\s*{n}\s*(?:-|–|to)\s*{n}\s*(?:s|sec|seconds?)\s*\)?:?")).expect("range"),
            regex::Regex::new(&format!(
                r"(?i),?\s+(?:at|around|by|until|after|before|over|for|within|in|about)\s+(?:the\s+)?(?:first\s+|last\s+|about\s+|roughly\s+)?{n}\s*(?:s|sec|seconds?)\b"
            ))
            .expect("at time"),
            regex::Regex::new(&format!(r"(?i)\b{n}\s*(?:s|sec|seconds?)\b")).expect("bare time"),
        ]
    });
    let mut out = text.to_string();
    for re in res.iter() {
        out = re.replace_all(&out, "").into_owned();
    }
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let out = out.replace(" ,", ",").replace(",,", ",").replace(" .", ".").replace(".,", ".");
    let sentences: Vec<String> = out
        .split(". ")
        .map(|s| {
            let s = s.trim().trim_start_matches([',', ';', ' ']);
            let mut c = s.chars();
            c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
        })
        .filter(|s| !s.is_empty())
        .collect();
    sentences.join(". ")
}

/// "touches the front of her bikini bottom" -> "touches the hips", "pulls at his shirt" -> "pulls at
/// the chest": where a movement goes, without the garment.
fn onto_body(text: &str) -> String {
    static RES: std::sync::OnceLock<[(regex::Regex, &'static str); 2]> = std::sync::OnceLock::new();
    let [bottoms, tops] = RES.get_or_init(|| {
        // Only colours, materials and cuts between the owner and the garment ("her pale pink
        // bikini bottom"); any other word ("the top of her head near the top") is not a garment.
        let lead = r"(?i)\b(to|at|near|on|over|against|toward|towards|of|from|with|by|along|across|touch(?:es)?|brush(?:es)?)\s+(?:the\s+(?:front|side|back|edge|hem|waistband)\s+of\s+)?(?:her|his|their|its|the)\s+(?:(?:pale|light|dark|bright|deep|pink|black|white|red|blue|navy|green|yellow|orange|purple|grey|gray|brown|beige|cream|gold|golden|silver|sheer|tight|loose|thin|wet|wet-look|cropped|denim|lace|cotton|silk|satin|leather|striped|floral|two-piece|one-piece|halter-neck|high-waisted)\s+){0,3}";
        [
            (
                regex::Regex::new(&format!(
                    r"{lead}(?:bikini\s+bottoms?|swimsuit\s+bottoms?|bottoms|thong|panties|underwear|briefs|shorts|skirt|trousers|pants|jeans)\b"
                ))
                .expect("bottoms"),
                "$1 the hips",
            ),
            (
                regex::Regex::new(&format!(
                    r"{lead}(?:bikini\s+top|crop\s+top|tank\s+top|halter\s+top|tube\s+top|swimsuit\s+top|bra|shirt|blouse|sweater|jumper|hoodie|jacket|neckline)\b"
                ))
                .expect("tops"),
                "$1 the chest",
            ),
        ]
    });
    let text = bottoms.0.replace_all(text, bottoms.1);
    tops.0.replace_all(&text, tops.1).into_owned()
}

/// A place's description without the people in it: Bonsai's place text of a picture of a person
/// named their skin, sheen and bikini ("highlights on wet skin ... warm orange from the bikini
/// bottom"), which brought the look back into the prompt.
pub fn place_only(text: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let body = RE.get_or_init(|| {
        regex::Regex::new(r"(?i)\b(?:skin|sheen|body|bodies|her|his|their|woman|man|person|people|subject)\b")
            .expect("body")
    });
    let kept: Vec<&str> = text.split_inclusive(". ").filter(|s| !names_clothes(s) && !body.is_match(s)).collect();
    match kept.is_empty() {
        true => text.trim().to_string(),
        false => kept.concat().trim().to_string(),
    }
}

fn upper_first(text: &str) -> String {
    let mut c = text.chars();
    c.next().map_or_else(String::new, |f| f.to_uppercase().chain(c).collect())
}

fn paragraphs(shots: &[SavedShot], setup: &Setup, written: &str, copy: Option<Untimed<'_>>) -> Option<Vec<String>> {
    let (offset, _) = span(shots)?;
    let (place, outfit) = (place_label(written), outfit_label(written));
    // Without an outfit label, each shot names the outfit chosen (the picture's, or the video
    // person's when kept) in short: the video person's clothes are taken out of the notes, and a
    // prompt with no clothes left came out naked.
    let worn = setup.swaps().then(|| short_outfit(setup)).flatten();
    // No outfit: bare, as in its reference (see `bare`).
    let is_bare = worn.is_none() && setup.swaps() && bare(setup, written);
    // "at 0.00 s" inside a shot (the check warns: times only open shots); "From a to b s" stays.
    static AT: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let at_re = AT.get_or_init(|| {
        regex::Regex::new(r"(?i),?\s+(?:at|around|by|until|after)\s+(?:the\s+)?\d+(?:\.\d+)?\s*s\b").expect("at time")
    });
    let drop_hair = setup.from_picture(Part::FaceHair);
    let drop_clothes = setup.from_picture(Part::Clothes);
    let drop_place = setup.place != PlaceFrom::Video;
    let mut out = Vec::new();
    for (i, shot) in shots.iter().enumerate() {
        let own = |given: &str, name: &str| {
            Some(given.to_string())
                .filter(|g| !g.trim().is_empty())
                .or_else(|| section(&shot.text, name))
                .map(|t| one_line(&watch::shift_times(&t, -offset)))
        };
        // Without times the beats are not needed: the shot's movements take their place.
        let beats = match copy {
            None => own(&shot.beats, "beats")?,
            Some(_) => String::new(),
        };
        let tidy = |t: &str| {
            let t = at_re.replace_all(&labels(&clean_note(t, drop_hair, drop_clothes, drop_place)), "").to_string();
            if copy.is_some() {
                untimed(&t)
            } else {
                t
            }
        };
        // A pose note without its time, opened by where it is in the shot.
        let pose_at = |pose: &str, when: &str| {
            let rest = pose_time_re().replace(pose, "").trim_start_matches([',', ' ']).to_string();
            format!("{when}, {}", watch::lower_first(&tidy(&rest)))
        };
        let mut sentences: Vec<String> = Vec::new();
        if i > 0 {
            let start = copy.map_or(shot.start_s - offset, |c| c.starts[i]);
            sentences.push(format!("At {}, the camera cuts", lengths::shot_timestamp(start)));
        }
        // Without times the stretches carry the camera; the watched camera notes only when they do not.
        let parts_film = copy.is_some_and(|c| c.parts[i].iter().any(|p| p.camera.is_some()));
        if !parts_film {
            if let Some(camera) = own(&shot.camera, "camera") {
                sentences.push(tidy(&camera));
            }
        }
        // A camera that never locks off: renders written so moved like the reference's; written as
        // holding, the camera froze between moves. Not for a shot the notes call static.
        if copy.is_some() {
            let notes = own(&shot.camera, "camera").unwrap_or_default().to_lowercase();
            let fixed =
                ["static", "locked", "tripod", "fixed camera", "does not move"].iter().any(|w| notes.contains(w));
            if !fixed {
                sentences.push(HANDHELD_SENTENCE.to_string());
            }
        }
        if let Some(n) = place {
            sentences.push(format!("The shot takes place in <Subject {n}>"));
        }
        match (outfit, &worn) {
            (Some(_), _) if setup.low() => {}
            (Some(n), _) => sentences.push(format!("<Subject 1> wears <Subject {n}>")),
            (None, Some(w)) => {
                sentences.push(format!("<Subject 1> wears {} from {}", definite(w), outfit_source(setup)))
            }
            (None, None) if is_bare => {
                sentences.push(format!("<Subject 1> is bare, with no clothing, as in {}", outfit_source(setup)))
            }
            _ => {}
        }
        let poses = own(&shot.pose, "pose").map(|p| split_pose(&p));
        let unit = if copy.is_some_and(|c| c.single) { "clip" } else { "shot" };
        let opening = copy.and_then(|c| c.openings[i].clone()).filter(|o| !o.trim().is_empty());
        match (&opening, &poses) {
            (Some(o), _) => sentences.push(format!("As the {unit} opens, {}", watch::lower_first(&tidy(o)))),
            (None, Some((start, _))) => sentences.push(pose_at(start, "At the start")),
            _ => {}
        }
        match copy {
            None => {
                for (a, b, text) in beat_list(&beats) {
                    let text = tidy(&text);
                    if !text.is_empty() {
                        sentences.push(format!("From {a} to {b} s, {}", watch::lower_first(&text)));
                    }
                }
            }
            Some(c) => {
                // Each stretch from where it starts: milestones kept the reference's timing, where
                // "first ... then" and shares of the clip let the early parts run long.
                let parts: Vec<(f32, String, Option<String>)> = c.parts[i]
                    .iter()
                    .map(|p| (p.at, tidy(&p.body), p.camera.as_deref().map(tidy)))
                    .filter(|(_, b, _)| !b.trim().trim_end_matches('.').is_empty())
                    .collect();
                let n = parts.len();
                let end = match (unit, i + 1 == shots.len()) {
                    ("clip", _) | (_, true) => "the very end of the clip",
                    _ => "the cut",
                };
                for (k, (at, body, camera)) in parts.iter().enumerate() {
                    let body = watch::lower_first(body.trim().trim_end_matches(['.', ';', ' ']));
                    let lead = match crate::copy_motion::milestone(*at, unit) {
                        Some(m) if k > 0 => format!("{m}, "),
                        _ if k == 0 => "Straight away, ".to_string(),
                        _ => "Then ".to_string(),
                    };
                    let mut s = format!("{lead}{body}");
                    if k + 1 == n {
                        s.push_str(&format!(", and keeps moving like this until {end}, never frozen"));
                    }
                    sentences.push(s);
                    if let Some(cam) = camera.as_deref().filter(|c| !c.trim().is_empty()) {
                        sentences.push(upper_first(cam.trim()));
                    }
                }
                if n > 1 {
                    sentences.push(PACE_SENTENCE.to_string());
                }
            }
        }
        // The end pose only with the video's times: without them it fought the rhythm that fills the
        // clip and the length the user picks.
        if let (None, Some((_, Some(end)))) = (copy, &poses) {
            sentences.push(pose_at(end, "At the end of the shot"));
        }
        if copy.is_none() {
            sentences.push("The shot's camera and movement follow <Video 1>".to_string());
        }
        let body: Vec<String> =
            sentences.iter().map(|s| s.trim().trim_end_matches(['.', ';', ',', ' ']).to_string()).collect();
        out.push(format!("[Shot {}] {}.", i + 1, body.join(". ")));
    }
    Some(out)
}

/// `Subject 2` -> `<Subject 2>`, `the subject` -> `<Subject 1>` (a note names the people so).
/// `Subject 2` -> `<Subject 2>` in a line the model wrote (as the notes name the people).
pub fn with_labels(text: &str) -> String {
    labels(text)
}

fn labels(text: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(^|[^<])\bSubject (\d+)\b").expect("subject label"));
    let text = re.replace_all(text, "${1}<Subject ${2}>").to_string();
    text.replace("the subject's", "<Subject 1>'s").replace("the subject", "<Subject 1>")
}

/// A note without what the target video does not have: the video person's hair and clothes
/// when the picture gives them, and the video's ground and place when the place is another.
/// A clause that opens with the hair goes. Clothes go wherever a clause names them, from that
/// part of the clause on (`so her belly drops and the top stretches` keeps `so her belly drops`):
/// the notes said `stretching the pink top across her chest and pulling the skirt taut` of a
/// person in a white bikini, and the render put her in the top and skirt. Furniture the person
/// is on becomes `the surface` (`sits on the windowsill` at a pool), the room `the scene`, and a
/// clause that names the ground or the room goes unless it is the camera's.
fn clean_note(text: &str, hair: bool, clothes: bool, place: bool) -> String {
    static HAIR: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    static PLACE: std::sync::OnceLock<[regex::Regex; 5]> = std::sync::OnceLock::new();
    let hair_re = HAIR.get_or_init(|| {
        regex::Regex::new(
            r"(?i)^(?:(?:and|then|while|as|with|her|his|their|the|its|a)\s+)*(?:[a-z-]+\s+)?(?:hair|ponytails?|pigtails?|braids?|bangs|bun)\b",
        )
        .expect("hair")
    });
    let [place_re, camera_re, on_re, seat_re, room_re] = PLACE.get_or_init(|| {
        let nouns = "grass|grassy|lawn|shoreline|shore|lake|river|sea|ocean|path|pathway|bank|hills?|mountains?|trees?|sky|road|street|sidewalk|field|park|rocks?|beach|walls?|windows?|curtains?|doors?|doorway|mirror|lamp|shelf|shelves|wardrobe|carpet|rug|tiles?|room|bedroom|kitchen|bathroom|balcony|railing";
        let seats = "windowsill|window sill|sill|ledge|bed|sofa|couch|armchair|chair|stool|bench|table|desk|counter|mattress|cushion|pillows?|blanket|sheets?";
        [
            regex::Regex::new(&format!(r"(?i)\b(?:{nouns})\b")).expect("place"),
            regex::Regex::new(r"(?i)\b(?:arcs?|orbits?|pans?|push(?:es)?|pulls?|zooms?|tilts?|trucks?|camera)\b")
                .expect("camera"),
            regex::Regex::new(&format!(r"(?i)\s+(?:on|across|along|over|onto)\s+(?:the\s+)?(?:[a-z-]+\s+)?(?:{nouns})\b"))
                .expect("on the place"),
            regex::Regex::new(&format!(
                r"(?i)\b(?:(?:the|a|an|her|his|their)\s+(?:[a-z-]+\s+){{0,2}}?)?(?:{seats})\b(?:\s+(?:or|and)\s+(?:(?:the|a|an)\s+)?(?:{seats})\b)?"
            ))
            .expect("seat"),
            regex::Regex::new(r"(?i)\bthe\s+(?:[a-z-]+\s+)?(?:room|bedroom|living room|kitchen|bathroom)\b")
                .expect("room"),
        ]
    });
    // "with no zoom, push in, pull back, pan, ..." names moves the camera does not make (to the
    // end of the sentence, past the point of "2.46-second").
    static NONE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let none_re = NONE.get_or_init(|| {
        regex::Regex::new(
            r"(?i),?\s*(?:with\s+)?no\s+(?:zoom|push|pull|pan|truck|tilt|rise|camera move)(?:[^.]|\.[0-9])*",
        )
        .expect("no moves")
    });
    let text = none_re.replace_all(text, "");
    // A movement onto the old clothes stays, said by the body place ("touches the front of her
    // bikini bottom" -> "touches the hips"): taking the clause out lost the movement.
    let text = if clothes { onto_body(&text) } else { text.into_owned() };
    // A clause with its clothes taken out (`None`: nothing of it is left).
    let unclothed = |clause: &str| -> Option<String> {
        if !clothes || !names_clothes(clause) {
            return Some(clause.to_string());
        }
        let parts: Vec<&str> = clause.split(" and ").take_while(|p| !names_clothes(p)).collect();
        (!parts.is_empty()).then(|| parts.join(" and "))
    };
    let unplaced = |clause: &str| -> Option<String> {
        if !place {
            return Some(clause.to_string());
        }
        let c = room_re.replace_all(clause, "the scene");
        let c = seat_re.replace_all(&c, "the surface");
        let c = on_re.replace_all(&c, "").to_string();
        (camera_re.is_match(&c) || c.contains("Subject") || !place_re.is_match(&c)).then_some(c)
    };
    // "her long blonde hair" -> "her hair": the video person's hair is not the picture's.
    static HAIR_LOOK: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let hair_look = HAIR_LOOK.get_or_init(|| {
        let look = "long|short|shoulder-length|waist-length|chin-length|mid-length|straight|wavy|curly|loose|thick|fine|silky|shiny|glossy|sleek|messy|voluminous|blonde|blond|platinum|platinum-blonde|brown|dark|dark-brown|light-brown|black|jet-black|red|auburn|ginger|grey|gray|silver|white|pink|blue|green|purple|golden|honey|ash|strawberry|dyed";
        regex::Regex::new(&format!(r"(?i)\b(her|his|their|the)\s+(?:(?:{look}),?\s+(?:and\s+)?){{1,4}}(hair|ponytail|braids?|bangs)\b"))
            .expect("hair look")
    });
    let text = if hair { hair_look.replace_all(&text, "$1 $2").to_string() } else { text.to_string() };
    let sentences: Vec<String> = text
        .split(". ")
        .map(|s| {
            let mut kept: Vec<String> = Vec::new();
            // After clothes were taken out, "which stretches taut across her" is about them.
            let mut cut = false;
            for c in s.split(", ") {
                if hair && hair_re.is_match(c.trim()) {
                    continue;
                }
                let lead = c.split_whitespace().next().unwrap_or("").to_lowercase();
                if cut && (lead == "which" || lead == "that") {
                    continue;
                }
                let Some(part) = unclothed(c) else {
                    cut = true;
                    continue;
                };
                cut = part.len() < c.len();
                if let Some(c) = unplaced(&part).filter(|c| !c.trim().is_empty()) {
                    kept.push(c);
                }
            }
            kept.join(", ")
        })
        .filter(|s| !s.trim().trim_end_matches('.').is_empty())
        .collect();
    sentences.join(". ").trim().to_string()
}

/// `text` names a piece of clothing (`top` only as one: not `the top of her head`, `top edge`).
pub(crate) fn names_clothes(text: &str) -> bool {
    !clothing_words(text).is_empty()
}

/// Where `text` names clothing (byte ranges of the words; `top` only as one).
pub(crate) fn clothing_words(text: &str) -> Vec<std::ops::Range<usize>> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)\b(?:tops?|bikini|swimsuit|swimwear|dress|skirt|shirt|t-shirt|blouse|shorts|pants|trousers|jeans|leggings|stockings|tights|socks|shoes|heels|boots|sneakers|sandals|jacket|coat|hoodie|sweater|cardigan|lingerie|bra|panties|thong|corset|bodysuit|robe|gown|kimono|sari|saree|hanbok|uniform|suit|armou?r|cape|cloak|tunic|vest|apron|scarf|hat|costume|jumpsuit|romper|overalls|pajamas|leotard|outfit|clothing|clothes|garment|fabric|cloth|straps?|waistband|neckline|sleeves?|hem|collar|trim|belt|lace)\b",
        )
        .expect("clothes")
    });
    re.find_iter(text)
        .filter(|m| {
            let word = m.as_str().to_lowercase();
            if word != "top" && word != "tops" {
                return true;
            }
            let next = text[m.end()..].split_whitespace().next().unwrap_or("").to_lowercase();
            let before = text[..m.start()].split_whitespace().last().unwrap_or("").to_lowercase();
            let place = ["of", "edge", "left", "right", "half", "corner", "part", "border", "row", "frame", "third"];
            !(place.iter().any(|w| next.trim_matches(|c: char| !c.is_alphanumeric()) == *w)
                || next.starts_with('-')
                || before == "on")
        })
        .map(|m| m.range())
        .collect()
}

/// `At 1.62 s` in a pose note.
fn pose_time_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?i)\bat\s+\d+(?:\.\d+)?\s*s\b").expect("pose time"))
}

/// The beats of a note (`0.00-0.25 s: ...; 0.25-0.50 s: ...`) as (start, end, text).
fn beat_list(beats: &str) -> Vec<(String, String, String)> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r"(\d+(?:\.\d+)?)\s*(?:-|to|–)\s*(\d+(?:\.\d+)?)\s*s\s*:").expect("beat times")
    });
    let found: Vec<regex::Captures<'_>> = re.captures_iter(beats).collect();
    found
        .iter()
        .enumerate()
        .map(|(k, c)| {
            let from = c.get(0).map_or(0, |m| m.end());
            let to = found.get(k + 1).and_then(|n| n.get(0)).map_or(beats.len(), |m| m.start());
            let text = beats[from..to].trim().trim_end_matches([';', '.', ' ']).to_string();
            (c[1].to_string(), c[2].to_string(), text)
        })
        .collect()
}

/// The number of the place's label in a prompt's subject_definitions (`<Subject 2> is the bright
/// outdoor poolside scene ...`): a line other than the person's that names a place.
pub fn place_label(prompt: &str) -> Option<u32> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^<Subject (\d+)> is ([^,]*)").expect("subject line"));
    let words = [
        "scene",
        "environment",
        "setting",
        "place",
        "background",
        "room",
        "interior",
        "street",
        "beach",
        "pool",
        "park",
        "garden",
        "studio",
        "landscape",
        "location",
        "cafe",
        "café",
        "bar",
        "shop",
        "kitchen",
        "bedroom",
        "lake",
        "lakeside",
        "shore",
        "forest",
        "field",
        "city",
        "terrace",
        "balcony",
    ];
    prompt.lines().find_map(|line| {
        let c = re.captures(line.trim())?;
        let n: u32 = c[1].parse().ok()?;
        let head = c[2].to_lowercase();
        let named = head.split(|c: char| !c.is_alphanumeric() && c != 'é').any(|w| words.contains(&w));
        (n != 1 && named).then_some(n)
    })
}

/// The number of the outfit's label in a prompt's subject_definitions, when Bonsai gives the
/// clothes their own (`<Subject 2> is the white one-piece bikini worn by <Subject 1>, ...`).
pub fn outfit_label(prompt: &str) -> Option<u32> {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"^<Subject (\d+)> is ([^,]*)").expect("subject line"));
    let words = [
        "worn by", "outfit", "clothes", "clothing", "dress", "bikini", "swimsuit", "shirt", "suit", "uniform",
        "costume", "skirt", "jacket",
    ];
    prompt.lines().find_map(|line| {
        let c = re.captures(line.trim())?;
        let n: u32 = c[1].parse().ok()?;
        let head = c[2].to_lowercase();
        (n != 1 && words.iter().any(|w| head.contains(w))).then_some(n)
    })
}

/// `prompt` with its `[Shot N]` paragraphs (up to the next shot, blank line or section) replaced
/// by `paragraphs`; the ones it lacks go at the end of detailed_description.
pub fn put_shots(prompt: &str, paragraphs: &[String]) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let shot_re = RE.get_or_init(|| regex::Regex::new(r"^\[Shot (\d+)\]").expect("shot line"));
    let is_section = |l: &str| {
        let head = l.split(':').next().unwrap_or("");
        l.contains(':') && !head.is_empty() && head.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    };
    let mut out: Vec<String> = Vec::new();
    let mut used = vec![false; paragraphs.len()];
    let mut skipping = false;
    let mut in_description = false;
    for line in prompt.lines() {
        let t = line.trim();
        if is_section(t) {
            if in_description {
                push_unused(&mut out, &mut used, paragraphs);
                if out.last().is_some_and(|l| !l.trim().is_empty()) {
                    out.push(String::new());
                }
            }
            in_description = t.starts_with("detailed_description:");
            skipping = false;
            out.push(line.to_string());
            continue;
        }
        if let Some(n) = shot_re.captures(t).and_then(|c| c[1].parse::<usize>().ok()) {
            skipping = false;
            if let Some(p) = n.checked_sub(1).and_then(|k| paragraphs.get(k)) {
                used[n - 1] = true;
                out.push(p.clone());
                skipping = true;
                continue;
            }
        }
        if skipping && !t.is_empty() {
            continue;
        }
        skipping = false;
        out.push(line.to_string());
    }
    if in_description {
        push_unused(&mut out, &mut used, paragraphs);
    }
    out.join("\n")
}

/// `prompt` with the outfit in `<Subject 1>`'s line when Bonsai left it out: the description of
/// the outfit the setup takes (the picture's, or the video person's when kept) goes at the line's
/// end as `wearing ...`. Bonsai wrote the face, hair and body of a subject from the picture and no
/// clothes; the shots name none either (the video person's are taken out), and the render came
/// out naked. Unchanged when subject_definitions already name clothes, give the outfit its own
/// label, or there is no outfit description.
///
/// A subject with no outfit (its description names no garment: `None.`, fur, feathers) is said
/// to be bare as in its reference (`..., bare with no clothing, as in <Picture 1>.`) - never when
/// the subject's descriptions may describe someone under 18.
pub fn keep_outfit(prompt: &str, setup: &Setup) -> String {
    if setup.low() {
        let lowered = subject_detail::low_lines(prompt, &subject_detail::who(setup));
        // Bonsai's outfit label (`<Subject 3> is the pink bikini ...`) goes with its retention line.
        return match outfit_label(&lowered) {
            Some(n) => {
                let label = format!("<Subject {n}>");
                lowered.lines().filter(|l| !l.trim_start().starts_with(&label)).collect::<Vec<_>>().join("\n")
            }
            None => lowered,
        };
    }
    if !setup.swaps() || outfit_label(prompt).is_some() {
        return prompt.to_string();
    }
    let outfit = chosen_outfit(setup);
    if outfit.is_none() && !bare(setup, prompt) {
        return prompt.to_string();
    }
    // subject_definitions: from its head to the next section.
    let lines: Vec<&str> = prompt.lines().collect();
    let Some(head) = lines.iter().position(|l| l.trim_start().starts_with("subject_definitions:")) else {
        return prompt.to_string();
    };
    let is_section = |l: &str| {
        let h = l.split(':').next().unwrap_or("");
        l.contains(':') && !h.is_empty() && h.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    };
    let end = lines[head + 1..].iter().position(|l| is_section(l.trim())).map_or(lines.len(), |k| head + 1 + k);
    if lines[head..end].iter().any(|l| names_clothes(l)) {
        return prompt.to_string();
    }
    let Some(at) = (head..end).find(|&k| lines[k].trim_start().starts_with("<Subject 1>")) else {
        return prompt.to_string();
    };
    let line = lines[at].trim_end().trim_end_matches('.');
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let Some(outfit) = outfit else {
        // Bare, as in its reference (once).
        let low = line.to_lowercase();
        if low.contains("bare") || low.contains("no clothing") {
            return prompt.to_string();
        }
        out[at] = format!("{line}, bare with no clothing, as in {}.", outfit_source(setup));
        return out.join("\n");
    };
    // The description's sentences as one clause: "a white bikini ... The top has ..." ->
    // "a white bikini ..., the top has ...".
    let worn: Vec<String> = outfit
        .split(". ")
        .map(|s| s.trim().trim_end_matches('.'))
        .filter(|s| !s.is_empty())
        .enumerate()
        .map(|(k, s)| if k == 0 { lower_article(s) } else { watch::lower_first(s) })
        .collect();
    out[at] = format!("{line}, wearing the outfit from {}, {}.", outfit_source(setup), worn.join(", "));
    out.join("\n")
}

/// What each reference gives the person (the guide's "state what each asset provides"):
/// `whose face, hair, body and outfit come from <Picture 1> and whose body movement comes from
/// <Video 1>`, or with the outfit kept `... and whose outfit and body movement come from <Video 1>`.
fn provenance(setup: &Setup, picture: usize) -> String {
    let short = |p: Part| -> &'static [&'static str] {
        match p {
            Part::FaceHair => &["face", "hair"],
            Part::Body => &["body"],
            Part::Clothes => &["outfit"],
        }
    };
    let join = |parts: &[&str]| match parts {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    };
    let verb = |parts: &[&str]| if parts.len() == 1 { "comes" } else { "come" };
    let from_picture: Vec<&str> =
        Part::ALL.into_iter().filter(|&p| setup.from_picture(p)).flat_map(|p| short(p).iter().copied()).collect();
    let mut from_video: Vec<&str> =
        Part::ALL.into_iter().filter(|&p| !setup.from_picture(p)).flat_map(|p| short(p).iter().copied()).collect();
    from_video.push("body movement");
    format!(
        "whose {} {} from <Picture {picture}> and whose {} {} from <Video 1>",
        join(&from_picture),
        verb(&from_picture),
        join(&from_video),
        verb(&from_video)
    )
}

/// `a white bikini` -> `the white bikini` (named again, as the guide's shots do: "the blonde woman
/// in the light-pink shirt").
fn definite(text: &str) -> String {
    for article in ["a ", "an "] {
        if let Some(rest) = text.strip_prefix(article) {
            return format!("the {rest}");
        }
    }
    text.to_string()
}

/// Where the chosen outfit comes from, as the prompt cites it: `<Picture 1>` (the picture is the
/// first reference) or `<Video 1>` (kept).
fn outfit_source(setup: &Setup) -> &'static str {
    if setup.from_picture(Part::Clothes) {
        "<Picture 1>"
    } else {
        "<Video 1>"
    }
}

/// The description of the outfit chosen in the setup: the picture's when the clothes come from
/// it, else the video person's. A picture's description of another picture (one chosen before)
/// is none: another woman must not get the last one's clothes.
fn chosen_outfit(setup: &Setup) -> Option<&str> {
    outfit_text(setup).filter(|t| !no_outfit(t))
}

/// The chosen outfit's description as Bonsai wrote it (none for another picture's).
fn outfit_text(setup: &Setup) -> Option<&str> {
    // Low detail names no outfit: the picture gives it (an old description stays unused).
    if setup.low() {
        return None;
    }
    let picture = setup.from_picture(Part::Clothes);
    let source = if picture { Source::Picture } else { Source::Video };
    let text = setup.texts.get(&Setup::key(source, RefRole::Outfit))?;
    if picture && text.from.is_some() && text.from != setup.picture {
        return None;
    }
    Some(text.text.trim()).filter(|t| !t.is_empty())
}

/// The subject is bare as in its reference: the chosen outfit's description names no garment, and
/// nothing in the subject's descriptions or `written`'s `<Subject 1>` line may describe someone
/// under 18.
fn bare(setup: &Setup, written: &str) -> bool {
    if !outfit_text(setup).is_some_and(no_outfit) {
        return false;
    }
    let line = written.lines().find(|l| l.trim_start().starts_with("<Subject 1>")).unwrap_or("");
    let described = setup.texts.values().map(|t| t.text.as_str());
    !std::iter::once(line).chain(described).any(may_be_minor)
}

/// `text` may describe someone under 18 (an age, `teen`, `girl`, `child` ...).
pub(crate) fn may_be_minor(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)\b(?:teen\w*|mid-teens|adolescen\w*|pre-?teens?|tweens?|child\w*|kids?|girls?|boys?|minors?|underage|juvenile|schoolgirl|schoolboy|school\s+uniform|loli\w*|youthful-looking|baby-faced)\b|\b(?:1[0-7]|[1-9])\s*(?:-\s*)?(?:years?[\s-]*old|yo|y/o)\b",
        )
        .expect("minor")
    });
    re.is_match(text)
}

/// A description of no outfit: an animal or a creature (fur, feathers, scales), or a subject
/// with no clothes on purpose (`None.`, `no clothing`, `nude`) - nothing is put in for it.
pub(crate) fn no_outfit(text: &str) -> bool {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)^\W*(?:none|nothing|n/?a)\b|\b(?:no|without|not\s+wearing\s+any)\s+(?:visible\s+)?(?:clothing|clothes|outfit|garments?)\b|\b(?:nude|naked|unclothed|undressed)\b",
        )
        .expect("no outfit")
    });
    re.is_match(text) || !names_clothes(text)
}

/// The chosen outfit in a few words: its description up to the first `with`, comma or full stop
/// (`A white one-piece bikini with a halter neck ...` -> `a white one-piece bikini`).
fn short_outfit(setup: &Setup) -> Option<String> {
    let text = chosen_outfit(setup)?;
    let cut = [" with ", ", ", ". ", "; "].iter().filter_map(|s| text.find(s)).min().unwrap_or(text.len());
    let short = lower_article(text[..cut].trim().trim_end_matches('.'));
    (!short.is_empty()).then_some(short)
}

/// `A white bikini` -> `a white bikini` (a leading article only; names stay).
fn lower_article(text: &str) -> String {
    for article in ["A ", "An ", "The "] {
        if let Some(rest) = text.strip_prefix(article) {
            return format!("{}{rest}", article.to_lowercase());
        }
    }
    text.to_string()
}

/// The paragraphs not put in yet, at the end of `out`.
fn push_unused(out: &mut Vec<String>, used: &mut [bool], paragraphs: &[String]) {
    for (k, p) in paragraphs.iter().enumerate() {
        if !used[k] {
            used[k] = true;
            out.push(p.clone());
        }
    }
}

/// A Pose note as the pose at the start and the one at the end: its first `At <time> s` part and
/// its last (one time only: all of it is the start). The poses between them (several pieces'
/// notes) are left out: the beats tell the middle, and the start ran them together (`... cut off
/// at the lower thighs., her body is turned ...`).
fn split_pose(pose: &str) -> (String, Option<String>) {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"(?i)\bat\s+\d+(?:\.\d+)?\s*s\b").expect("pose time"));
    let starts: Vec<usize> = re.find_iter(pose).map(|m| m.start()).collect();
    let tidy = |s: &str| s.trim().trim_end_matches(['.', ';', ' ']).to_string();
    match starts.as_slice() {
        [first, next, ..] => {
            let last = starts[starts.len() - 1];
            // The start: the first timed part, or the text before the first time when there is.
            let end = if *first == 0 { *next } else { *first };
            (tidy(&pose[..end]), Some(tidy(&pose[last..])))
        }
        _ => (tidy(pose), None),
    }
}

fn list(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches('.').to_string()
}

/// The request for the ticked `shots` (in order, without gaps) with `setup`'s changes. Times are
/// the clip's: from the first shot's start.
pub fn request(shots: &[SavedShot], setup: &Setup) -> Option<String> {
    let (offset, length) = span(shots)?;
    let mut lines: Vec<String> = Vec::new();
    let taken: Vec<Part> = Part::ALL.into_iter().filter(|&p| setup.from_picture(p)).collect();
    let swaps = !taken.is_empty();
    let pic_place = setup.place_from_picture();
    let mut next_ref = 1;
    let mut new_ref = || {
        let n = next_ref;
        next_ref += 1;
        n
    };
    // The picture: only what is taken from it.
    let picture_ref = (swaps || pic_place).then(&mut new_ref);
    if let Some(n) = picture_ref {
        let mut what: Vec<String> = match setup.low() {
            true => vec![format!("The subject: {}", subject_detail::who(setup))],
            false => taken.iter().map(|&p| setup.part_text(Source::Picture, p)).filter(|t| !t.is_empty()).collect(),
        };
        if pic_place {
            what.push(format!("The place: {}", one_line(&place_only(setup.text(Source::Picture, RefRole::Place)))));
        }
        let role = match (swaps, pic_place) {
            (true, true) => "person + place",
            (true, false) if taken == [Part::Clothes] => "outfit",
            (true, false) => "person",
            _ => "place",
        };
        let mut take: Vec<&str> = taken.iter().map(|p| p.words()).collect();
        if pic_place {
            take.push("the place");
        }
        lines.push(format!("Ref {n}: {} ({role}). From Ref {n} take only the {}.", what.join(". "), list(&take)));
    }
    let place_ref = (setup.place == PlaceFrom::OtherPicture && setup.place_picture.is_some()).then(&mut new_ref);
    if let Some(n) = place_ref {
        let text = one_line(&place_only(setup.text(Source::PlacePicture, RefRole::Place)));
        lines.push(format!("Ref {n}: {text} (place). Use the place from Ref {n}."));
    }
    let place_from_video = setup.place == PlaceFrom::Video;
    // Another subject when the face and hair come from the picture: the one in the video is only a
    // reference for the shots and never appears (the official guide's motion reference); else the
    // video's subject is recreated, with the parts the picture gives.
    let other_subject = picture_ref.is_some() && setup.from_picture(Part::FaceHair);
    let mut video = match other_subject {
        true => String::from(
            "Video 1: motion reference - another person, who never appears in the clip. Copy its shots, cuts, \
             camera moves and timing, and its body movement beat for beat onto the person of the clip",
        ),
        false => String::from(
            "Video 1: the video to recreate shot for shot - the same person, cuts, camera moves, movement and timing",
        ),
    };
    video.push_str(if place_from_video { ", and the same place." } else { "." });
    match picture_ref.filter(|_| swaps) {
        None => {
            // The person of the video (the first Look the shots give).
            let look = shots.iter().find_map(|s| section(&s.text, "look")).map(|l| one_line(&l)).unwrap_or_default();
            if !look.is_empty() {
                video.push_str(&format!(" The person, as in Video 1: {look}."));
            }
        }
        Some(n) if setup.low() => {
            // Low detail: who it is, and the picture's look kept - no description that could be
            // wrong or bring the video person's look in.
            video.push_str(&format!(
                " The person of the clip is the one in Ref {n}; Ref {n} gives their whole look. In \
                 subject_definitions, write the person's line word for word as: \"{}\" Write nothing else of \
                 how they look anywhere - not in the style line, the retention lines or any shot: no clothes, \
                 swimwear, colours of clothing, hair, skin or body shape.",
                subject_detail::low_line(&subject_detail::who(setup))
            ));
        }
        Some(n) => {
            // Each part with where it comes from; the video's kept parts written out.
            let parts: Vec<String> = Part::ALL
                .into_iter()
                .map(|p| match setup.from_picture(p) {
                    true => format!("{} from Ref {n}", p.words()),
                    false => match setup.part_text(Source::Video, p) {
                        t if t.is_empty() => format!("{} as in Video 1", p.words()),
                        t => format!("{} as in Video 1: {t}", p.words()),
                    },
                })
                .collect();
            let who = if other_subject { "The person of the clip" } else { "The person in it" };
            video.push_str(&format!(
                " {who} looks like this - {}. Write all of it in subject_definitions and nothing else of how the \
                 person in Video 1 looks; where a shot line names the person's face, hair, body or clothes, use \
                 these instead.",
                parts.join("; ")
            ));
        }
    }
    // A person from a picture moving as the one in the video: the guide's "whose appearance comes
    // from <Picture 1> and whose walking motion comes from <Video 1>", saying what each reference
    // gives (its "state what each asset provides") - the outfit too, so it is not left out.
    if setup.detail == Detail::Normal && setup.swaps() {
        video.push_str(
            " Keep the person's line in subject_definitions short, about 60 words: the key features of the \
             face, hair, body and outfit, leaving out small details.",
        );
    }
    match (other_subject, picture_ref) {
        (true, Some(_)) if setup.low() => {}
        (true, Some(n)) => video.push_str(&format!(
            " Begin the person's line in subject_definitions with \"<Subject 1> is the ... {}\", and describe the \
             outfit in that line too.",
            provenance(setup, n)
        )),
        (true, None) => {}
        (false, _) => video
            .push_str(" Begin the person's line in subject_definitions with \"<Subject 1> is the ... in <Video 1>\"."),
    }
    if place_from_video {
        // The place once, from the first shot that gives it.
        let place = shots
            .iter()
            .find_map(|s| section(&s.text, "environment"))
            .map(|p| one_line(&watch::shift_times(&p, -offset)))
            .unwrap_or_default();
        if !place.is_empty() {
            video.push_str(&format!(" The place, as in Video 1: {place}."));
        }
    } else {
        let from = place_ref.or(picture_ref).unwrap_or(1);
        video.push_str(&format!(
            " The place comes from Ref {from}, never from Video 1: leave out any ground, grass, water or sky a shot \
             line names. Begin the place's line in subject_definitions with \"<Subject 2> is the ... in <Picture \
             {from}>\"."
        ));
    }
    lines.push(video);
    // <Video 1> where the guide cites it: its own line in subject_definitions, the summary, its
    // retention line and each shot.
    lines.push(format!("Write in subject_definitions, as its last line: \"{VIDEO_LINE}\""));
    let verb = if shots.len() == 1 { "follows" } else { "follow" };
    let follow = format!("in {} that {verb} the cuts, camera and movement of <Video 1>", plural(shots.len(), "shot"));
    match other_subject {
        true => {
            lines.push(format!("Write in the summary: \"{}\" and that the target video is {follow}.", excluded(setup)))
        }
        false => lines.push(format!("Write in the summary that the target video is {follow}.")),
    }
    let role = if other_subject { VideoRole::Motion } else { VideoRole::Recreate };
    lines.push(format!("Write in retention_analysis: \"{}\"", role.retention_line()));
    let words = words_per_shot(shots.len());
    lines.push(format!(
        "Video 1 shots (one [Shot N] for each, opening at its cut time; about {words} words per shot and {} in all, \
         as the guide's 350-500 words). Write each [Shot N] as plain sentences in this order: (1) the framing, \
         the camera's height and angle and the camera move from its Camera note, in its words (\"from head to \
         feet\", \"above, looking down\", \"arcs around the subject to the right\" stay as they are; an arc is not a pan), \
         once - never again in the beats; (2) the Start pose, opening with its time (\"At 0.00 s\"): which way the body and face are \
         turned, and where the arms and legs are; (3) one sentence for each beat, opening with its times (\"From \
         0.25 to 0.50 s\"), with what moves, which way and how far as the beat says it - the arm or leg by the \
         person's own right or left, every direction by the picture's sides and the camera - never shortened to \
         a general move; (4) \"The shot ends with\" the End pose (where a beat puts a body part somewhere else at \
         the start or the end, follow the pose); (5) one short sentence that the shot's camera and movement \
         follow <Video 1>. Name the person by their label and nothing else of them in a shot: no light, skin, \
         fabric, hair or jewellery, and nothing of the video person's look a beat names (a ponytail, a \
         swimsuit):",
        words * shots.len()
    ));
    for (i, shot) in shots.iter().enumerate() {
        let head = match i {
            0 => "Shot 1".to_string(),
            _ => format!("Shot {} (cut at {})", i + 1, lengths::shot_timestamp(shot.start_s - offset)),
        };
        let mut parts: Vec<String> = Vec::new();
        // The camera, where the body is at the start and the end, then the timed beats - as the
        // watching steps wrote them (the joined text repeats the camera move in every beat, cuts
        // the beats to a few words and leaves the poses out), else the text's; the long Motion
        // text only when there are no beats.
        let own = |given: &str, name: &str| {
            Some(given.to_string()).filter(|g| !g.trim().is_empty()).or_else(|| section(&shot.text, name))
        };
        if let Some(body) = own(&shot.camera, "camera") {
            parts.push(format!("Camera: {}", one_line(&watch::shift_times(&body, -offset))));
        }
        // The pose at the start and at the end as two notes (Bonsai skipped one Pose note).
        let poses = own(&shot.pose, "pose").map(|p| split_pose(&one_line(&watch::shift_times(&p, -offset))));
        if let Some((start, _)) = &poses {
            parts.push(format!("Start pose: {start}"));
        }
        match own(&shot.beats, "beats") {
            Some(body) => parts.push(format!("Beats: {}", one_line(&watch::shift_times(&body, -offset)))),
            None => {
                if let Some(body) = section(&shot.text, "motion") {
                    parts.push(format!("Motion: {}", one_line(&watch::shift_times(&body, -offset))));
                }
            }
        }
        if let Some((_, Some(end))) = &poses {
            parts.push(format!("End pose: {end}"));
        }
        if parts.is_empty() {
            // No Camera, Beats or Motion: the shot's other sections, without the video's look and
            // place (the place is given once, above); a text without sections as it is.
            let rest: Vec<String> = sections(&shot.text)
                .into_iter()
                .filter(|(h, b)| !b.is_empty() && h != "look" && h != "environment")
                .map(|(_, b)| b)
                .collect();
            let text = if sections(&shot.text).is_empty() { shot.text.clone() } else { rest.join(" ") };
            if !text.trim().is_empty() {
                parts.push(one_line(&watch::shift_times(&text, -offset)));
            }
        }
        lines.push(format!("{head}: {}.", parts.join(". ")));
    }
    let d = duration(length);
    let take = match shots.len() {
        1 => "one take as in Video 1".to_string(),
        2 => "1 cut as in Video 1".to_string(),
        n => format!("{} cuts as in Video 1", n - 1),
    };
    let hold = match lengths::real_seconds(d) > length + 0.07 {
        true => format!(" The video's part lasts {length:.2} s: the last moment holds to the end."),
        false => String::new(),
    };
    let light = match setup.place {
        PlaceFrom::Video => "Video 1's light and colours".to_string(),
        _ => format!(
            "Ref {}'s light and colours (Video 1 gives only the cuts, camera and movement)",
            place_ref.or(picture_ref).unwrap_or(1)
        ),
    };
    lines.push(format!(
        "{} s (real length {} s), {take}. Style: natural live-action look, true to {light}.{hold}",
        duration_text(d),
        lengths::format_real(d)
    ));
    // Music Bonsai made up (marimba by a pool) was not in the video.
    lines.push("Write non_diegetic_music: N/A.".to_string());
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOT2: &str =
        "Look: Subject 1 is a young woman with two high pigtails and a pink bikini.\n\nMotion: From 3.04 \
                         to 3.34 s she stands with her hands behind her head.\nShe steps forward at 3.40 s.\n\nCamera: \
                         The camera pulls back from 3.04 s to 4.57 s.\n\nEnvironment: A lake behind her.\n\nBeats:\n\
                         3.04-3.34 s: stands";

    fn shots() -> Vec<SavedShot> {
        vec![
            SavedShot { shot: 2, start_s: 3.04, end_s: 4.61, text: SHOT2.into(), ..SavedShot::default() },
            SavedShot {
                shot: 3,
                start_s: 4.61,
                end_s: 8.0,
                text: "Motion: she turns at 5.00 s.".into(),
                ..SavedShot::default()
            },
        ]
    }

    /// A swap picture with every description there.
    fn swap() -> Setup {
        let mut setup = Setup { picture: Some("new.jpg".into()), detail: Detail::Detailed, ..Setup::default() };
        let texts = [
            (Source::Picture, RefRole::Face, "An oval face with brown eyes."),
            (Source::Picture, RefRole::Hair, "A short red bob."),
            (Source::Picture, RefRole::Body, "A slim build."),
            (Source::Picture, RefRole::Outfit, "A green dress."),
            (Source::Picture, RefRole::Place, "A beach at dusk."),
            (Source::Video, RefRole::Face, "A round face."),
            (Source::Video, RefRole::Hair, "Two high pigtails."),
            (Source::Video, RefRole::Body, "A curvy build."),
            (Source::Video, RefRole::Outfit, "A pink two-piece bikini with black trim."),
        ];
        for (source, role, text) in texts {
            setup.texts.insert(Setup::key(source, role), Text { text: text.into(), ..Text::default() });
        }
        setup
    }

    #[test]
    fn a_prompt_without_the_outfit_gets_it_in_the_subjects_line() {
        let mut setup = swap();
        setup.texts.insert(
            Setup::key(Source::Picture, RefRole::Outfit),
            Text {
                text: "A white one-piece bikini with a halter neck. The top has a deep V-cut.".into(),
                ..Text::default()
            },
        );
        let naked = "subject_definitions:\n<Subject 1> is the woman from <Picture 1>, an oval face, a slim build.\n\
                     <Subject 2> is the poolside scene in <Picture 1>.\n\nsummary:\nThe clothes of the person in \
                     <Video 1> do not appear.";
        let kept = keep_outfit(naked, &setup);
        assert!(
            kept.contains(
                "<Subject 1> is the woman from <Picture 1>, an oval face, a slim build, wearing the outfit from \
                 <Picture 1>, a white one-piece bikini with a halter neck, the top has a deep V-cut.\n<Subject 2>"
            ),
            "{kept}"
        );
        // The other lines stay as they were.
        assert!(kept.ends_with("summary:\nThe clothes of the person in <Video 1> do not appear."));
        // The video person's outfit when the clothes are kept.
        let keep_theirs = Setup { outfit: false, ..swap() };
        assert!(keep_outfit(naked, &keep_theirs)
            .contains(", wearing the outfit from <Video 1>, a pink two-piece bikini with black trim.\n"));
        // Already dressed, an outfit label of its own, or no swap: unchanged.
        let dressed = naked.replace("a slim build.", "a slim build, wearing a red dress.");
        assert_eq!(keep_outfit(&dressed, &setup), dressed);
        assert_eq!(keep_outfit(WRITTEN, &setup), WRITTEN);
        assert_eq!(keep_outfit(naked, &Setup::default()), naked);
        // Another woman chosen: the last picture's outfit is not hers (Bonsai describes hers
        // before the prompt is written); with hers described, she wears her own.
        let mut other = setup.clone();
        other.picture = Some("other woman.jpg".into());
        if let Some(t) = other.texts.get_mut(&Setup::key(Source::Picture, RefRole::Outfit)) {
            t.from = Some("new.jpg".into());
        }
        assert_eq!(keep_outfit(naked, &other), naked);
        other.texts.insert(
            Setup::key(Source::Picture, RefRole::Outfit),
            Text { text: "A red silk dress.".into(), from: Some("other woman.jpg".into()), ..Text::default() },
        );
        assert!(keep_outfit(naked, &other)
            .contains("a slim build, wearing the outfit from <Picture 1>, a red silk dress.\n"));
        assert_eq!(short_outfit(&other).as_deref(), Some("a red silk dress"));
        // A subject with no outfit - an animal, a creature, nude on purpose - is bare, as in its
        // reference, in its line and in every shot.
        let shot = SavedShot {
            shot: 1,
            start_s: 0.0,
            end_s: 1.0,
            beats: "0.00-1.00 s: sits still".into(),
            ..SavedShot::default()
        };
        for none in [
            "None.",
            "No clothing; the body is covered in short orange fur with white paws.",
            "Short orange fur with white paws and a long striped tail.",
            "The subject is nude.",
            "Iridescent green scales and folded leathery wings.",
        ] {
            let mut bare = setup.clone();
            bare.texts
                .insert(Setup::key(Source::Picture, RefRole::Outfit), Text { text: none.into(), ..Text::default() });
            assert_eq!(short_outfit(&bare), None, "{none}");
            let kept = keep_outfit(naked, &bare);
            assert!(kept.contains("a slim build, bare with no clothing, as in <Picture 1>.\n"), "{none}: {kept}");
            let shots = shot_paragraphs(std::slice::from_ref(&shot), &bare, naked).unwrap();
            assert!(shots[0].contains(". <Subject 1> is bare, with no clothing, as in <Picture 1>. "), "{shots:?}");
            // Said once.
            assert_eq!(keep_outfit(&kept, &bare), kept);
            // Never for someone who may be under 18: nothing is put in.
            let mut young = bare.clone();
            young.texts.insert(
                Setup::key(Source::Picture, RefRole::Face),
                Text { text: "a face in the mid-teens to mid-twenties".into(), ..Text::default() },
            );
            assert_eq!(keep_outfit(naked, &young), naked, "{none}");
            let shots = shot_paragraphs(std::slice::from_ref(&shot), &young, naked).unwrap();
            assert!(!shots[0].contains("bare"), "{shots:?}");
            assert_eq!(
                keep_outfit(&naked.replace("the woman", "the girl"), &bare),
                naked.replace("the woman", "the girl")
            );
        }
        assert!(may_be_minor("a 16-year-old") && may_be_minor("16 years old") && may_be_minor("a teenage boy"));
        assert!(!may_be_minor("a woman in her thirties") && !may_be_minor("a 25-year-old woman"));
        // Garments beyond swimwear count as an outfit.
        assert!(!no_outfit("Silver plate armor with a long red cape."));
        assert!(!no_outfit("A blue jumpsuit."));
    }

    #[test]
    fn a_watch_text_splits_into_its_sections() {
        let s = sections(SHOT2);
        assert_eq!(
            s.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(),
            ["look", "motion", "camera", "environment", "beats"]
        );
        assert_eq!(
            section(SHOT2, "motion").as_deref(),
            Some("From 3.04 to 3.34 s she stands with her hands behind her head. She steps forward at 3.40 s.")
        );
        assert_eq!(section("Character: sways", "motion").as_deref(), Some("sways"));
        assert_eq!(section(SHOT2, "beats").as_deref(), Some("3.04-3.34 s: stands"));
        let beats = "Beats:\n0.00-0.30 s: stands\n0.30-0.60 s: steps forward";
        assert_eq!(section(beats, "beats").as_deref(), Some("0.00-0.30 s: stands; 0.30-0.60 s: steps forward"));
        assert_eq!(words_per_shot(1), 450);
        assert_eq!(words_per_shot(6), 80);
        assert_eq!(words_per_shot(12), 60);
    }

    #[test]
    fn the_video_as_it_is() {
        let text = request(&shots(), &Setup::default()).unwrap();
        assert!(!text.contains("Ref 1"), "{text}");
        assert!(
            text.starts_with(
                "Video 1: the video to recreate shot for shot - the same person, cuts, camera \
                                  moves, movement and timing, and the same place. The person, as in Video 1: Subject 1 \
                                  is a young woman"
            ),
            "{text}"
        );
        assert!(
            text.contains("Shot 1: Camera: The camera pulls back from 0.00 s to 1.53 s. Beats: 0.00-0.30 s: stands."),
            "the beats, not the long Motion text: {text}"
        );
        assert!(!text.contains("hands behind her head"), "{text}");
        assert!(text.contains("The place, as in Video 1: A lake behind her."), "{text}");
        assert_eq!(text.matches("A lake").count(), 1, "the place once: {text}");
        assert!(text.contains("Shot 2 (cut at 00:01.570): Motion: she turns at 1.96 s."), "{text}");
        assert!(text.contains("about 250 words per shot and 500 in all"), "{text}");
        assert!(text.contains(&format!("Write in subject_definitions, as its last line: \"{VIDEO_LINE}\"")));
        assert!(text.contains(
            "Write in the summary that the target video is in 2 shots that follow the cuts, camera and movement of \
             <Video 1>."
        ));
        assert!(text.contains("\"<Subject 1> is the ... in <Video 1>\""), "{text}");
        assert!(
            text.ends_with(
                "4 s (real length 4.46 s), 1 cut as in Video 1. Style: natural live-action look, true to \
                                Video 1's light and colours.\nWrite non_diegetic_music: N/A."
            ),
            "{text}"
        );
        // The writer reads it as a video to recreate with its cuts.
        let facts = crate::video::facts_from_request(&text).unwrap();
        assert_eq!(facts.role, VideoRole::Recreate);
        assert_eq!(facts.shot_starts.len(), 2);
        // A picture with nothing taken from it changes nothing.
        let unused = Setup { face_hair: false, body: false, outfit: false, ..swap() };
        assert_eq!(request(&shots(), &unused).unwrap(), text);
        assert!(unused.needed().is_empty());
    }

    /// A written prompt whose outfit and place have their own labels (as Bonsai wrote one).
    const WRITTEN: &str = "subject_definitions:\n<Subject 1> is the woman whose look comes from <Picture 1>, a \
                           woman.\n<Subject 2> is the white one-piece bikini worn by <Subject 1>, with a halter \
                           top.\n<Subject 3> is the bright outdoor poolside scene in <Picture 1>, a pool.";

    #[test]
    fn the_shot_is_written_from_the_watching_notes_in_their_words() {
        let shot = SavedShot {
            shot: 4,
            start_s: 6.37,
            end_s: 8.04,
            text: "Look: a woman.".into(),
            beats: "6.37-6.62 s: Subject 1 stands on grass, shifts weight to right leg, ponytail sways; 6.62-7.37 s: \
                    Subject 1 turns body toward camera, right arm extended to picture's left at shoulder height, top \
                    stretches across chest."
                .into(),
            pose: "At 6.37 s her body is turned three-quarter to the picture's right. At 7.99 s her right arm is \
                   extended out to the picture's left, her left hand near her left hip."
                .into(),
            camera: "A medium-full shot from head to feet. The camera arcs to the right around the subject, and the \
                     grassy bank and path shift across the lower frame, with no zoom, push in, pull back or pan."
                .into(),
        };
        // The place from the picture: the video's grass and path go.
        let setup = Setup { place: PlaceFrom::SamePicture, ..swap() };
        let paragraphs = shot_paragraphs(std::slice::from_ref(&shot), &setup, WRITTEN).unwrap();
        assert_eq!(
            paragraphs,
            ["[Shot 1] A medium-full shot from head to feet. The camera arcs to the right around <Subject 1>. The \
              shot takes place in <Subject 3>. <Subject 1> wears <Subject 2>. At the start, her body is turned \
              three-quarter to the picture's right. From 0.00 to 0.25 s, <Subject 1> stands, shifts weight to right \
              leg. From 0.25 to 1.00 s, <Subject 1> turns body toward camera, right arm extended to picture's left at \
              shoulder height. At the end of the shot, her right arm is extended out to the picture's left, her left \
              hand near her left hip. The shot's camera and movement follow <Video 1>."]
        );
        // No time inside the shot but the beats' "From a to b s" (the check's time-inside-shot).
        let shot_text = paragraphs[0].replace("From 0.00 to 0.25 s", "").replace("From 0.25 to 1.00 s", "");
        assert!(!shot_text.contains(" s,") && !shot_text.contains(" s "), "{shot_text}");
        // The video's place kept: its ground stays.
        let kept = shot_paragraphs(std::slice::from_ref(&shot), &swap(), "").unwrap();
        assert!(kept[0].contains("stands on grass") && !kept[0].contains("takes place in"), "{kept:?}");
        // No outfit label: the shot names the outfit chosen - the picture's, or the video
        // person's when kept - so it is never without clothes.
        assert!(kept[0].contains(". <Subject 1> wears the green dress from <Picture 1>. "), "{kept:?}");
        let theirs = shot_paragraphs(std::slice::from_ref(&shot), &Setup { outfit: false, ..swap() }, "").unwrap();
        assert!(theirs[0].contains(". <Subject 1> wears the pink two-piece bikini from <Video 1>. "), "{theirs:?}");
        assert!(!paragraphs[0].contains("wears the green dress"), "the outfit's own label is used instead");
        // A shot without beats: Bonsai's own is kept.
        let plain =
            SavedShot { shot: 1, start_s: 0.0, end_s: 2.0, text: "Motion: she waves.".into(), ..SavedShot::default() };
        assert!(shot_paragraphs(&[plain], &swap(), "").is_none());
    }

    #[test]
    fn the_shots_go_into_the_written_prompt() {
        let prompt = "subject_definitions:\n<Subject 1> is the woman whose look comes from <Picture 1>, a woman.\n\
                      <Subject 2> is the bright outdoor poolside scene in <Picture 1>, a pool.\n\n\
                      detailed_description:\nThe target video is a live-action clip.\n[Shot 1] She raises both \
                      arms.\nmore of shot 1\n[Shot 2] At 00:01.000, the camera cuts to her.\n\n\
                      overall_soundscape: Water.";
        assert_eq!(place_label(prompt), Some(2));
        let out = put_shots(prompt, &["[Shot 1] One.".into(), "[Shot 2] Two.".into(), "[Shot 3] Three.".into()]);
        assert_eq!(
            out,
            "subject_definitions:\n<Subject 1> is the woman whose look comes from <Picture 1>, a woman.\n<Subject 2> \
             is the bright outdoor poolside scene in <Picture 1>, a pool.\n\ndetailed_description:\nThe target video \
             is a live-action clip.\n[Shot 1] One.\n[Shot 2] Two.\n\n[Shot 3] Three.\n\noverall_soundscape: Water."
        );
    }

    #[test]
    fn a_pose_note_splits_into_the_start_and_the_end() {
        let pose = "At 0.00 s, her body is turned side-on. At 1.62 s, she faces the camera, left hand on hip.";
        assert_eq!(
            split_pose(pose),
            (
                "At 0.00 s, her body is turned side-on".to_string(),
                Some("At 1.62 s, she faces the camera, left hand on hip".to_string())
            )
        );
        assert_eq!(split_pose("She stands side-on."), ("She stands side-on".to_string(), None));
        // Two pieces: the middle poses are left out (the beats tell them).
        let (start, end) = split_pose("At 0.00 s, side-on. At 1.00 s, turning. At 1.00 s, turning. At 2.00 s, front.");
        assert_eq!((start.as_str(), end.as_deref()), ("At 0.00 s, side-on", Some("At 2.00 s, front")));
    }

    #[test]
    fn a_movement_onto_clothes_keeps_its_body_place() {
        assert_eq!(
            onto_body("her left hand moves to touch the front of her pale pink bikini bottom"),
            "her left hand moves to touch the hips"
        );
        assert_eq!(onto_body("she touches her crop top"), "she touches the chest");
        assert_eq!(
            onto_body("the top of her head near the top of the frame"),
            "the top of her head near the top of the frame"
        );
        assert_eq!(onto_body("which pulls her top taut"), "which pulls her top taut");
    }

    #[test]
    fn the_place_text_leaves_the_people_out() {
        let text = "A bright tropical beach at midday. The light creates strong highlights on wet skin and a glossy \
                    sheen across the body. The palette is sky blue and warm orange from the bikini bottom. Palms \
                    sway at the left.";
        assert_eq!(place_only(text), "A bright tropical beach at midday. Palms sway at the left.");
        // Nothing left: the text as it is.
        assert_eq!(place_only("Her skin glows."), "Her skin glows.");
    }

    #[test]
    fn start_and_end_pose_headings_are_one_pose() {
        let s = sections("Look: x\nStart pose: At 0.00 s she stands.\nEnd pose: At 1.50 s she sits.\nCamera: y");
        assert_eq!(s[1], ("pose".to_string(), "At 0.00 s she stands. At 1.50 s she sits.".to_string()));
        assert_eq!(s[2].0, "camera");
        assert_eq!(section("Pose (start/end): At 0.00 s up", "pose").as_deref(), Some("At 0.00 s up"));
    }

    #[test]
    fn the_video_persons_clothes_and_place_stay_out_of_the_shots() {
        let swap = Setup { place: PlaceFrom::SamePicture, ..swap() };
        let clean = |t: &str| clean_note(t, true, true, swap.place != PlaceFrom::Video);
        // Clothes named anywhere in a clause go, from that part on (render 6: the white-bikini
        // woman got the video's pink top and skirt).
        assert_eq!(
            clean(
                "Subject 1 shifts her weight slowly, her hips moving toward the picture's left side, stretching \
                 the pink top across her chest and pulling the skirt taut over her hips"
            ),
            "Subject 1 shifts her weight slowly, her hips moving toward the picture's left side"
        );
        assert_eq!(
            clean("She lowers her hips, bending her knees, so her belly drops and the top stretches across her middle"),
            "She lowers her hips, bending her knees, so her belly drops"
        );
        assert_eq!(
            clean("She pushes up, lifting her chest, which pulls the top taut over her chest and belly"),
            "She pushes up, lifting her chest"
        );
        assert_eq!(
            clean("Her right hand presses her knee, her left hand gripping the fabric of her skirt behind her"),
            "Her right hand presses her knee"
        );
        // What follows the clothes taken out goes with them; the hair keeps no look of its own.
        assert_eq!(
            clean(
                "Her chest is full and presses against the thin fabric of her top, which stretches taut across \
                 her, her hips settled"
            ),
            "Her chest is full, her hips settled"
        );
        assert_eq!(
            clean("Her left hand holds a section of her long blonde hair, pulling it away from her face"),
            "Her left hand holds a section of her hair, pulling it away from her face"
        );
        // Only the hair's look goes, not what the hand does with it.
        let hands =
            "She brushes her left hand through the hair on the left side, then lowers her left hand from her hair";
        assert_eq!(clean(hands), hands);
        assert_eq!(clean("She sits on a low ledge or windowsill"), "She sits on the surface");
        // "top" of a place in the picture is no clothing.
        let framing = "The top edge is above her head, the top of her head near the top of the frame";
        assert_eq!(clean(framing), framing);
        // The video's furniture and room: the surface, the scene.
        assert_eq!(
            clean("Subject 1 sits still on the windowsill, both hands flat on the sill, her right hand staying"),
            "<Subject 1> sits still on the surface, both hands flat on the surface, her right hand staying"
                .replace("<Subject 1>", "Subject 1")
        );
        assert_eq!(
            clean("The camera arcs right, bringing more of the room's left side into view"),
            "The camera arcs right, bringing more of the scene's left side into view"
        );
        assert_eq!(clean("She kneels on the bed, a lamp glowing behind her"), "She kneels on the surface");
        // A decimal does not end "with no zoom ..." early.
        assert_eq!(
            clean("The framing is stable with no zoom, push in or pan throughout the entire 2.46-second clip."),
            "The framing is stable."
        );
        // The video's own clothes and place stay when nothing comes from the picture.
        let own = "She sits on the windowsill, stretching the pink top across her chest";
        assert_eq!(clean_note(own, false, false, false), own);
    }

    #[test]
    fn a_short_clip_asks_for_the_h3_length_that_fits_it() {
        // 1.67 s of video: 39 frames (1.63 s), not 3 s with the movement stretched.
        assert_eq!(duration(1.67), 1.6);
        assert_eq!(lengths::frames_for_seconds(1.6), 39);
        assert_eq!(duration(2.4), 2.3);
        assert_eq!(lengths::frames_for_seconds(2.3), 56);
        assert_eq!(duration(0.5), 0.9);
        assert_eq!(duration(3.1), 3.0);
        assert_eq!(duration(11.75), 11.0);
        assert_eq!((duration_text(1.6).as_str(), duration_text(3.0).as_str()), ("1.6", "3"));
        let short = [SavedShot {
            shot: 1,
            start_s: 0.0,
            end_s: 1.67,
            text: "Beats: 0.00-1.67 s: turns".into(),
            ..SavedShot::default()
        }];
        let text = request(&short, &Setup::default()).unwrap();
        assert!(text.contains("\n1.6 s (real length 1.63 s), one take as in Video 1."), "{text}");
        assert!(!text.contains("holds to the end"), "{text}");
    }

    #[test]
    fn the_people_steps_beats_and_the_poses_go_in_whole() {
        // The joined text's beats are cut to a few words; the people step's and the poses are used.
        let mut shots = shots();
        shots[0].beats = "3.04-3.34 s: Subject 1 sweeps her right arm out to the side at shoulder height".into();
        shots[0].pose = "At 3.04 s, her body is turned to her left. At 4.57 s, she faces the camera.".into();
        let text = request(&shots, &swap()).unwrap();
        assert!(
            text.contains(
                "Shot 1: Camera: The camera pulls back from 0.00 s to 1.53 s. Start pose: At 0.00 s, her body is \
                 turned to her left. Beats: 0.00-0.30 s: Subject 1 sweeps her right arm out to the side at shoulder \
                 height. End pose: At 1.53 s, she faces the camera."
            ),
            "{text}"
        );
        assert!(!text.contains("0.00-0.30 s: stands"), "{text}");
        // The shot's sentences in order: the camera once, the start pose, each beat, the end pose.
        assert!(text.contains("never shortened to a general move") && text.contains("once - never again in the beats"));
        assert!(text.contains("an arc is not a pan") && text.contains("\"The shot ends with\" the End pose"));
        assert!(text.ends_with("\nWrite non_diegetic_music: N/A."), "{text}");
        // Nothing the write job takes for a template blank (it refused "At <start> s").
        assert!(crate::request::template_blanks(&text).is_empty(), "{:?}", crate::request::template_blanks(&text));
    }

    #[test]
    fn a_kept_outfit_is_the_videos_and_the_pictures_never_comes_in() {
        let keep = Setup { outfit: false, ..swap() };
        let text = request(&shots(), &keep).unwrap();
        assert!(
            text.starts_with(
                "Ref 1: An oval face with brown eyes. A short red bob. A slim build (person). From Ref 1 take \
                 only the face and hair and body shape and proportions."
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "The person of the clip looks like this - face and hair from Ref 1; body shape and proportions \
                 from Ref 1; outfit as in Video 1: A pink two-piece bikini with black trim. Write all of it in \
                 subject_definitions"
            ),
            "{text}"
        );
        // Another subject: the video's never appears (the guide's motion reference).
        assert!(text.starts_with("Ref 1:") && text.contains("\nVideo 1: motion reference - another person"));
        assert!(
            text.contains(
                "Write in the summary: \"<Subject 1> moves exactly as the person in <Video 1> does, beat for beat, \
                 with the same turns, arm and leg moves, poses and timing; that person is someone else, and their \
                 face, hair and figure do not appear, and <Subject 1> keeps exactly their own body size and \
                 proportions.\" and that the target video is in 2 shots"
            ),
            "{text}"
        );
        // The guide's person from a picture whose movement comes from the video, each reference
        // with what it gives (the outfit kept: the video's); the movement is a transfer, not a weak
        // reference.
        assert!(
            text.contains(
                "\"<Subject 1> is the ... whose face, hair and body come from <Picture 1> and whose outfit and body \
                 movement come from <Video 1>\", and describe the outfit in that line too."
            ),
            "{text}"
        );
        let all = Setup { outfit: true, ..keep.clone() };
        assert_eq!(
            provenance(&all, 1),
            "whose face, hair, body and outfit come from <Picture 1> and whose body movement comes from <Video 1>"
        );
        let face_only = Setup { body: false, outfit: false, ..keep.clone() };
        assert_eq!(
            provenance(&face_only, 2),
            "whose face and hair come from <Picture 2> and whose body, outfit and body movement come from <Video 1>"
        );
        assert!(text.contains("): attribute_transfer - the body movement, poses, timing"), "{text}");
        assert_eq!(crate::video::facts_from_request(&text).unwrap().role, VideoRole::Motion);
        assert!(!text.contains("<Subject 1> is the ... in <Video 1>"));
        for leak in ["green dress", "pigtails", "Subject 1 is a young woman", "curvy"] {
            assert!(!text.contains(leak), "{leak} leaks: {text}");
        }
        assert!(text.contains("The place, as in Video 1: A lake"), "the place stays the video's");
        assert_eq!(keep.missing(), None);
        let needed = keep.needed();
        assert!(
            needed.contains(&(Source::Video, RefRole::Outfit)) && !needed.contains(&(Source::Picture, RefRole::Outfit))
        );
        let mut bare = keep.clone();
        bare.texts.remove(&Setup::key(Source::Video, RefRole::Outfit));
        assert_eq!(bare.missing(), Some("The model has not described the pictures yet."));
    }

    #[test]
    fn everything_and_the_place_from_pictures() {
        let all = Setup { place: PlaceFrom::SamePicture, ..swap() };
        let text = request(&shots(), &all).unwrap();
        assert!(
            text.contains(
                "A green dress. The place: A beach at dusk (person + place). From Ref 1 take only the face and \
                 hair, body shape and proportions, outfit and the place."
            ),
            "{text}"
        );
        assert!(text.contains("outfit from Ref 1."), "{text}");
        assert!(text.contains("The place comes from Ref 1, never from Video 1") && !text.contains("A lake"));
        assert!(text.contains("their face, hair, figure, clothes and place do not appear"), "{text}");
        for leak in ["pigtails", "bikini", "round face"] {
            assert!(!text.contains(leak), "{leak} leaks: {text}");
        }

        // Only the clothes from the picture, the place from another one.
        let mut other = Setup {
            face_hair: false,
            body: false,
            place: PlaceFrom::OtherPicture,
            place_picture: Some("p.jpg".into()),
            ..swap()
        };
        other.texts.insert(
            Setup::key(Source::PlacePicture, RefRole::Place),
            Text { text: "A snowy street.".into(), ..Text::default() },
        );
        let text = request(&shots(), &other).unwrap();
        assert!(text.starts_with("Ref 1: A green dress (outfit). From Ref 1 take only the outfit."), "{text}");
        assert!(text.contains("Ref 2: A snowy street (place). Use the place from Ref 2."));
        assert!(text.contains("face and hair as in Video 1: A round face. Two high pigtails;"), "{text}");
        assert!(text.contains("The place comes from Ref 2"));
        // The video's own subject, with the picture's clothes: recreated.
        assert!(text.contains("\nVideo 1: the video to recreate shot for shot - the same person"), "{text}");
        assert_eq!(crate::video::facts_from_request(&text).unwrap().role, VideoRole::Recreate);
        assert_eq!(
            summary(&other, "new.jpg", "p.jpg"),
            "The subject with the clothes from new.jpg and the face & hair and body from the video, at the place \
             in p.jpg, moving like the video."
        );
    }

    #[test]
    fn the_summary_says_who_and_where() {
        assert_eq!(
            summary(&Setup::default(), "", ""),
            "The subject as in the video, at the video's place, moving like the video."
        );
        assert_eq!(
            summary(&swap(), "new.jpg", ""),
            "The subject from new.jpg (face & hair, body and clothes), at the video's place, moving like the video."
        );
        let keep = Setup { outfit: false, ..swap() };
        assert_eq!(
            summary(&keep, "new.jpg", ""),
            "The subject with the face & hair and body from new.jpg and the clothes from the video, at the video's \
             place, moving like the video."
        );
    }

    #[test]
    fn a_short_part_is_its_own_length_and_spans_need_no_gaps() {
        // 1.57 s: 1.6 s (39 frames, 1.63 s), a frame more than the video, not 3 s.
        let one = &shots()[..1];
        let text = request(one, &Setup::default()).unwrap();
        assert!(text.contains("1.6 s (real length 1.63 s), one take as in Video 1."), "{text}");
        assert!(!text.contains("holds to the end"), "{text}");
        assert!(span(&[shots()[0].clone(), SavedShot { start_s: 9.0, end_s: 10.0, ..shots()[1].clone() }]).is_none());
        assert!(fits(30.6) && !fits(31.0), "30 s is really 30.67 s");
    }

    #[test]
    fn a_shot_without_camera_or_motion_leaves_out_the_swapped_look_and_place() {
        let text = "Look: a woman in a red coat.\n\nBeats: 0.00-1.00 s: waves.\n\nEnvironment: a lake.";
        let one = [SavedShot { shot: 1, start_s: 0.0, end_s: 3.5, text: text.into(), ..SavedShot::default() }];
        let setup = Setup { place: PlaceFrom::SamePicture, ..swap() };
        let out = request(&one, &setup).unwrap();
        let shot = out.lines().find(|l| l.starts_with("Shot 1:")).unwrap();
        assert_eq!(shot, "Shot 1: Beats: 0.00-1.00 s: waves.");
        let only = "Look: a woman.\n\nEnvironment: a lake.\n\nNotes: she waves at 1.00 s.";
        let one = [SavedShot { text: only.into(), ..one[0].clone() }];
        let shot = request(&one, &setup).unwrap();
        assert!(!shot.contains("a lake") && !shot.contains("a woman"), "{shot}");
        let plain = [SavedShot { text: "She waves at 1.00 s.".into(), ..one[0].clone() }];
        assert!(request(&plain, &Setup::default()).unwrap().contains("Shot 1: She waves at 1.00 s."));
    }
}
