//! Copy motion: a watched video's movements done by another subject (or in another place) with
//! no reference video in the render, and no times inside a shot; the clip can be any length and
//! the motion stretches to fill it.
//!
//! How the prompt is written comes from renders of hand-written prompts against their reference
//! videos (D:\review\motion_without_video.html, 2026-11-20):
//! - the video's beat times copied into a prompt squeezed the moves and H3 skipped some; without
//!   times, describing only poses and the changes between them made the body stand still between
//!   them; shares of the clip ("for the first eighth") were only loosely kept; milestones that say
//!   where the body already is ("by about halfway through the clip she is already standing with
//!   her back to the camera") kept every part within about a tenth of the clip of the reference;
//! - framing told as where the frame cuts the body, the body's facing as the camera sees it, and
//!   the camera's height, tilt and move inside each part matched the reference's camera;
//! - the opening moment follows the character picture's pose, whatever the text says.
//!
//! - [`moves_messages`]: the model turns a shot's timed notes into a `START:` line (the opening
//!   pose and framing), `PART a-b:` lines (what the body keeps doing through that stretch of the
//!   shot, in the shot's own times) each with a `CAM:` line, and a `SUMMARY:` line; kept per shot in
//!   [`CopySetup`] (editable) and read by [`shot_lines`].
//! - [`timing`]: the length picked (or the video's own, rounded up to an offered length); the shots
//!   keep their share of the video, which gives the cut times.
//! - [`prompt`]: the Watch prompt (written with the video) without the video
//!   ([`crate::variants::without_video`]), its shots written again by
//!   [`video_prompt::untimed_paragraphs`] - each part's start turned into a milestone ([`milestone`]).

use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ThinkingMode};
use crate::lengths;
use crate::motion_text;
use crate::variants;
use crate::video_prompt::{self, Setup, TimedPart, Untimed};
use crate::watch::{self, SavedShot};

/// The longest clip worked out by itself (seconds requested; a longer one can be picked).
pub const MAX_SECONDS: u32 = 20;
pub const TEMPERATURE: f32 = 0.2;
pub const MAX_TOKENS: u32 = 2_000;

pub const SYSTEM_PROMPT: &str = "You turn notes of what people do in a shot of a video - beat by beat, with \
times - and how the camera films it into a plan of the shot for someone who writes a prompt for a video model that \
gets no video. You keep every movement and camera move the notes give, in order, and add none.";

/// The lines of one shot: from which notes, the model's lines and the ones used (edited or not).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotMoves {
    pub shot: usize,
    /// The key of the notes they were made from ([`source_key`]).
    pub from: String,
    pub text: String,
    /// The model's own lines.
    pub auto: String,
}

impl ShotMoves {
    pub fn edited(&self) -> bool {
        self.auto.trim() != self.text.trim()
    }
}

/// One shot's lines as the prompt uses them.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShotLines {
    /// The opening: pose, facing, framing, camera height.
    pub start: Option<String>,
    /// The stretches of the shot, each with where it starts (0-1 of the shot).
    pub parts: Vec<TimedPart>,
    pub summary: Option<String>,
}

/// Who does the motion and where, as the picture(s) give them: the plan is written for them, so
/// the video person's clothes, hair and place do not come back in the moves.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cast {
    /// The character: face, hair, body and outfit, from the picture (or the video's when kept).
    pub who: String,
    /// The place (empty: the video's own).
    pub place: String,
    /// Low detail: `who` only says who it is; its clothes and hair are the picture's, not described.
    pub low: bool,
}

impl Cast {
    /// From the Character step's descriptions.
    pub fn of(setup: &Setup) -> Self {
        use crate::video_prompt::{Part, PlaceFrom, Source};
        // Low detail: only who it is (the picture gives the rest of the look).
        let who: Vec<String> = match setup.low() {
            true => vec![crate::subject_detail::who(setup)],
            false => Part::ALL
                .into_iter()
                .filter(|&p| setup.from_picture(p))
                .map(|p| setup.part_text(Source::Picture, p))
                .filter(|t| !t.trim().is_empty())
                .collect(),
        };
        let place = match setup.place {
            PlaceFrom::SamePicture => {
                video_prompt::place_only(setup.text(Source::Picture, crate::request::RefRole::Place))
            }
            PlaceFrom::OtherPicture => {
                video_prompt::place_only(setup.text(Source::PlacePicture, crate::request::RefRole::Place))
            }
            PlaceFrom::Video => String::new(),
        };
        Self { who: who.join(". "), place: place.trim().to_string(), low: setup.low() }
    }
}

/// What Copy motion keeps per video (in [`crate::watch::Saved`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CopySetup {
    /// Each shot's plan (`START` / `PART` / `CAM` / `SUMMARY`).
    pub moves: Vec<ShotMoves>,
    /// Each shot's watched text written again for the picture's character and place.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub adapted: Vec<ShotMoves>,
    /// The same for the Motion transfer page, from each shot's full notes ([`rich`]): kept apart,
    /// so neither page's text (or edits) replaces the other's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transfer_adapted: Vec<ShotMoves>,
    /// The length picked (seconds requested); `None`: the video's own length.
    pub seconds: Option<u32>,
    /// Who does the motion and where (set from the Character step; part of the rewritten texts'
    /// key, so a new picture makes them out of date).
    #[serde(skip)]
    pub cast: Cast,
}

impl CopySetup {
    /// The text is written again for the picture (a character or a place comes from one).
    pub fn adapts(&self) -> bool {
        !self.cast.who.trim().is_empty() || !self.cast.place.trim().is_empty()
    }

    /// The rewritten texts of a page (Copy motion's, or Motion transfer's).
    pub fn rewrites(&self, transfer: bool) -> &Vec<ShotMoves> {
        if transfer {
            &self.transfer_adapted
        } else {
            &self.adapted
        }
    }

    fn rewrites_mut(&mut self, transfer: bool) -> &mut Vec<ShotMoves> {
        if transfer {
            &mut self.transfer_adapted
        } else {
            &mut self.adapted
        }
    }

    /// The shot's watched text written again for the cast, when made from the text and cast as they
    /// are now (an edit keeps it; a new picture, detail or shot makes it out of date, edited or
    /// not).
    pub fn adapted_of(&self, shot: &SavedShot, transfer: bool) -> Option<&ShotMoves> {
        let key = adapt_key(shot, &self.cast);
        self.rewrites(transfer)
            .iter()
            .find(|m| m.shot == shot.shot)
            .filter(|m| !m.text.trim().is_empty() && m.from == key)
    }

    /// The rewritten text of `shot` (whatever it was made from), to edit.
    pub fn adapted_entry(&mut self, shot: usize, transfer: bool) -> &mut ShotMoves {
        let list = self.rewrites_mut(transfer);
        let at = match list.iter().position(|m| m.shot == shot) {
            Some(at) => at,
            None => {
                list.push(ShotMoves { shot, ..ShotMoves::default() });
                list.len() - 1
            }
        };
        &mut list[at]
    }

    /// Keep the model's rewritten text for `shot`, written for `cast` (the one asked with: the
    /// picture may have changed while it was written).
    pub fn put_adapted(&mut self, shot: &SavedShot, answer: &str, cast: &Cast, transfer: bool) {
        let mut text = tidy_adapted(answer);
        // Low detail: the look is only who it is (Bonsai still made up a face and hair, partly the
        // video person's: "short black hair, ... pink lips ... barefoot").
        if cast.low {
            text = low_look(&text, &cast.who);
        }
        let key = adapt_key(shot, cast);
        let entry = self.adapted_entry(shot.shot, transfer);
        entry.from = key;
        entry.auto = text.clone();
        entry.text = text;
    }

    /// Forget the rewritten texts of these shots (Write again / Find again).
    pub fn clear_adapted(&mut self, shots: &[usize], transfer: bool) {
        self.rewrites_mut(transfer).retain(|m| !shots.contains(&m.shot));
    }

    /// The shots whose text is still to write again for the picture.
    pub fn adapt_missing<'a>(&self, shots: &'a [SavedShot], transfer: bool) -> Vec<&'a SavedShot> {
        match self.adapts() {
            true => shots.iter().filter(|s| self.adapted_of(s, transfer).is_none()).collect(),
            false => Vec::new(),
        }
    }

    /// What the plan of `shot` is made from: its text written for the picture (`None` while that is
    /// missing), or the watched text itself when nothing comes from a picture.
    pub fn notes_of(&self, shot: &SavedShot) -> Option<String> {
        match self.adapts() {
            true => self.adapted_of(shot, false).map(|m| m.text.clone()),
            false => Some(shot.text.clone()),
        }
    }

    /// The plan of `shot`, when made from its notes as they are now (or edited).
    pub fn moves_of(&self, shot: &SavedShot) -> Option<&ShotMoves> {
        let key = source_key(&self.notes_of(shot)?);
        self.moves
            .iter()
            .find(|m| m.shot == shot.shot)
            .filter(|m| !m.text.trim().is_empty() && (m.from == key || m.edited()))
    }

    /// The lines of `shot` (whatever they were made from), to edit.
    pub fn entry(&mut self, shot: usize) -> &mut ShotMoves {
        let at = match self.moves.iter().position(|m| m.shot == shot) {
            Some(at) => at,
            None => {
                self.moves.push(ShotMoves { shot, ..ShotMoves::default() });
                self.moves.len() - 1
            }
        };
        &mut self.moves[at]
    }

    /// Keep the model's answer for `shot`.
    pub fn put(&mut self, shot: &SavedShot, answer: &str) {
        let list = tidy_list(answer);
        let key = source_key(&self.notes_of(shot).unwrap_or_default());
        let entry = self.entry(shot.shot);
        entry.from = key;
        entry.auto = list.clone();
        entry.text = list;
    }

    /// Every shot's lines in order (`None` while one is missing or has no part).
    pub fn lines(&self, shots: &[SavedShot]) -> Option<Vec<ShotLines>> {
        shots
            .iter()
            .map(|s| {
                let m = self.moves_of(s)?;
                let lines = shot_lines(&m.text, s.end_s - s.start_s);
                (!lines.parts.is_empty()).then_some(lines)
            })
            .collect()
    }

    /// The shots whose lines are still to find.
    pub fn missing<'a>(&self, shots: &'a [SavedShot]) -> Vec<&'a SavedShot> {
        shots.iter().filter(|s| self.moves_of(s).is_none()).collect()
    }
}

/// The key of the notes a plan is made from (with the line format's version: plans of an older
/// format are made again).
pub fn source_key(notes: &str) -> String {
    motion_text::from_key(&["parts-v4", notes])
}

/// The key of a rewritten text: the watched text and the cast it was written for.
pub fn adapt_key(shot: &SavedShot, cast: &Cast) -> String {
    let low = if cast.low { "low" } else { "" };
    motion_text::from_key(&["adapt-v1", &shot.text, &cast.who, &cast.place, low])
}

pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: TEMPERATURE, max_tokens: MAX_TOKENS, ..GenParams::default() }
}

/// The rewrite is as long as the watched text: room for it.
pub fn adapt_params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: TEMPERATURE, max_tokens: 3_000, ..GenParams::default() }
}

/// Ask for the plan of `shot` (`of`: the shots ticked): `START:`, `PART a-b:` with `CAM:`, and
/// `SUMMARY:`, in the shot's own times (the app turns them into milestones).
pub fn moves_messages(shot: &SavedShot, number: usize, of: usize, notes: &str) -> Vec<ChatMessage> {
    let local = |t: &str| watch::shift_times(t.trim(), -shot.start_s);
    let len = shot.end_s - shot.start_s;
    let user = format!(
        "Shot {number} of {of}, {len:.2} s long. What happens in it - the look, every movement with its time from \
         the start of the shot, the camera and the place:\n{}\n\n\
         Write a plan of this shot for a video model that gets no video. The clip may be made longer than the shot; \
         the app keeps every part's place in the shot, so use the shot's own times.\n\
         START line - the opening moment: where the body is and how it is posed, which way it faces as the camera \
         sees it (from the front, three-quarter with the chest toward the picture's left, in profile, from behind), \
         how the frame cuts the body (head to feet, from the knees up, face and chest) and the camera's height and \
         tilt (high above looking down, at eye level, near the ground looking up). Read the camera angle before the \
         pose: a camera close above with a wide lens makes a standing person look short or crouched.\n\
         PART lines - the shot split into 2 to 6 stretches in order, covering it from 0 to {len:.2} with no gaps, \
         each written PART from-to: with the stretch's times. Each stretch is one main thing the body does. Say what \
         the body keeps doing all through the stretch - weight shifts, hip swings, steps, head tilts - and the change \
         it makes: which body parts move, which side (the picture's left or right), which way, how far (a hand's \
         width, to shoulder height, a quarter turn) and where it ends. Steps from place to place are walking: write \
         them as walking. At most 50 words; no soft words alone (gently, slightly, subtly).\n\
         - The body never stops: never write that someone holds still or holds a pose. Where the notes say a pose is \
         held, write what keeps moving in it (breathing, a small sway of the hips, head tilts, shifting weight).\n\
         - Say slowly only where the notes say slow; a move the notes give a short time is quick.\n\
         CAM line after each PART line - the camera during that stretch, starting with \"The camera\": how the frame \
         cuts the body, its height and tilt, and how it moves (drifts, pushes in, pulls back, circles to the right, \
         tracks alongside, rises, swoops down), with its speed. A camera the notes call still is \"held steady by \
         hand\", never frozen. At most 30 words.\n\
         SUMMARY line - what happens in the shot in one plain sentence, in order.\n\
         Do not describe how the people look or the place itself (the prompt already does). Name the people as \
         the notes do (Subject 1, Subject 2).\n\
         Answer only with these lines and nothing else:\n\
         START: ...\n\
         PART 0.00-0.80: Subject 1 ...\n\
         CAM: The camera ...\n\
         PART 0.80-{len:.2}: Subject 1 ...\n\
         CAM: The camera ...\n\
         SUMMARY: ...",
        local(notes),
    );
    vec![ChatMessage::system(SYSTEM_PROMPT), ChatMessage::user(user)]
}

pub const ADAPT_SYSTEM: &str = "You rewrite the description of a shot of a video for a different person in a \
different place, keeping every movement, time and camera move exactly as it is.";

/// Ask for the shot's watched text (`What Bonsai saw`, the video's times) written again for the
/// picture's character and place: the same format and detail, the same movements, times and camera;
/// only the look, the place and the words about the old person's clothes, hair and surroundings
/// change.
pub fn adapt_messages(text: &str, cast: &Cast) -> Vec<ChatMessage> {
    let mut who = String::new();
    if !cast.who.trim().is_empty() {
        who.push_str(&format!("The subject: {}\n", cast.who.trim()));
    }
    if !cast.place.trim().is_empty() {
        who.push_str(&format!("The place: {}\n", cast.place.trim()));
    }
    let look = match cast.who.trim().is_empty() {
        true => "- Look: keep it as it is.\n",
        false if cast.low => {
            "- Look: only who the new subject is, as given - their face, hair, body and clothes come from their \
                  picture and are not described: never name a garment, swimwear, a colour of clothing, a hairstyle \
                  or a body shape anywhere.\n"
        }
        false => {
            "- Look: the new subject only, from their description - nothing of the old subject's face, hair, \
                  body or clothes.\n"
        }
    };
    let place = match cast.place.trim().is_empty() {
        true => "- Environment: keep it as it is.\n",
        false => {
            "- Environment: the new place only, from its description, with its light - nothing of the old place.\n"
        }
    };
    // With Low detail nothing of the new clothes is known: a movement onto the old ones names the
    // body place instead.
    let clothes = match cast.low {
        true => {
            "Where a movement touches or moves the old clothes or hair, name the body part instead (touches the \
             bikini bottom -> touches the front of the hips; the ponytail swings -> the hair swings); never name a \
             garment."
        }
        false => {
            "Only the words about the old subject's clothes, hair and surroundings change to the new ones - the old \
             top stretching becomes the new subject's own clothes moving; a ponytail swaying becomes their own hair \
             moving as it can."
        }
    };
    // The Motion transfer page's fuller notes have the poses too ([`rich`]).
    let format = match video_prompt::section(text, "pose") {
        Some(_) => "(Look:, Pose:, Motion:, Camera:, Environment:, Beats:)",
        None => "(Look:, Motion:, Camera:, Environment:, Beats:)",
    };
    let user = format!(
        "This is what happens in a shot of a video - how the person looks, every movement with its time, the \
         camera, the place and the beats:\n\n{}\n\n\
         The shot will be made again with this person and place:\n{who}\n\
         Write the same description for them, in the same format {format} and \
         as long and detailed as it is.\n{look}{place}\
         - Motion, Camera and Beats: every movement, pose, time, side (the picture's left or right) and camera move \
         stays exactly as it is. {clothes} Standing on grass by a lake becomes standing on the new place's ground - \
         or it goes when nothing fits.\n\
         - Use the new subject's own pronoun (he, she, they or it) everywhere.\n\
         - Keep the names (Subject 1, Subject 2).\n\
         Answer only with the description.",
        text.trim()
    );
    vec![ChatMessage::system(ADAPT_SYSTEM), ChatMessage::user(user)]
}

/// A shot's notes in full for the Motion transfer page: its text with the camera, the beats and the
/// start and end poses as the watching steps wrote them (the joined text shortens the beats and
/// leaves the poses out), each as its section - what the prompt with the video is made from.
pub fn full_notes(shot: &SavedShot) -> String {
    let flat = |t: &str| t.split_whitespace().collect::<Vec<_>>().join(" ");
    let own = |given: &str, name: &str| match given.trim() {
        "" => video_prompt::section(&shot.text, name),
        g => Some(g.to_string()),
    };
    let mut out: Vec<String> = Vec::new();
    for (head, name) in [
        ("Look", "look"),
        ("Pose", "pose"),
        ("Motion", "motion"),
        ("Camera", "camera"),
        ("Environment", "environment"),
        ("Beats", "beats"),
    ] {
        let body = match name {
            "pose" => own(&shot.pose, name).map(|b| flat(&b)),
            "camera" => own(&shot.camera, name).map(|b| flat(&b)),
            // One beat per line, as the watching steps wrote them.
            "beats" => own(&shot.beats, name)
                .map(|b| b.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")),
            _ => video_prompt::section(&shot.text, name),
        };
        if let Some(body) = body.filter(|b| !b.trim().is_empty()) {
            out.push(format!("{head}: {}", body.trim()));
        }
    }
    match out.is_empty() {
        true => shot.text.clone(),
        false => out.join("\n"),
    }
}

/// `shot` with its full notes as its text ([`full_notes`]) and no separate beats, pose or camera:
/// what Motion transfer writes again for the picture.
pub fn rich(shot: &SavedShot) -> SavedShot {
    SavedShot {
        text: full_notes(shot),
        beats: String::new(),
        pose: String::new(),
        camera: String::new(),
        ..shot.clone()
    }
}

impl CopySetup {
    /// Motion transfer: `shot` as written again for the picture ([`rich`] notes), its sections
    /// read by the prompt; `None` while it is not written (or there is no picture to write for).
    pub fn transfer_shot(&self, shot: &SavedShot) -> Option<SavedShot> {
        let full = rich(shot);
        self.adapted_of(&full, true).map(|m| SavedShot { text: m.text.clone(), ..full })
    }
}

/// The sections of `asked` (pose, camera, beats) that the rewrite `answer` left out: the prompt
/// is made from them.
pub fn adapt_gaps(asked: &str, answer: &str) -> Vec<&'static str> {
    let answer = tidy_adapted(answer);
    ["pose", "camera", "beats"]
        .into_iter()
        .filter(|name| video_prompt::section(asked, name).is_some() && video_prompt::section(&answer, name).is_none())
        .collect()
}

/// `text` with its Look section (up to the next section) as `Look: Subject 1 is <who>.`.
pub fn low_look(text: &str, who: &str) -> String {
    let who = who.trim().trim_end_matches('.');
    if who.is_empty() {
        return text.to_string();
    }
    let heading = |l: &str| {
        let h = l.trim().trim_start_matches(['*', '#', ' ']).replace("**", "");
        h.split_once(':').map(|(h, _)| h.trim().to_ascii_lowercase())
    };
    let is_section = |l: &str| {
        heading(l).is_some_and(|h| {
            ["look", "pose", "motion", "character", "camera", "environment", "beats"].contains(&h.as_str())
        })
    };
    let mut out: Vec<String> = Vec::new();
    let mut in_look = false;
    for line in text.lines() {
        if is_section(line) {
            in_look = heading(line).as_deref() == Some("look");
            if in_look {
                out.push(format!("Look: Subject 1 is {who}."));
                continue;
            }
        }
        if !in_look {
            out.push(line.to_string());
        }
    }
    out.join("\n")
}

/// The model's rewritten description, from its first section on.
pub fn tidy_adapted(answer: &str) -> String {
    motion_text::clean_answer(answer)
}

/// A line without list marks and bold.
fn clean_line(l: &str) -> String {
    let l = l.replace("**", "");
    l.trim().trim_start_matches(['-', '*', '•', ' ']).trim().to_string()
}

/// `PART 0.00-0.80: text` -> (0.0, 0.8, text).
fn part_line(line: &str) -> Option<(f32, f32, String)> {
    let (head, rest) = line.split_once(':')?;
    let head = head.trim();
    let range = head.get(..4).filter(|h| h.eq_ignore_ascii_case("part")).map(|_| head[4..].trim())?;
    let range = range.trim_end_matches(['s', ' ']);
    let (a, b) = range.split_once(['-', '–'])?;
    let num = |x: &str| x.trim().trim_end_matches(['s', ' ']).parse::<f32>().ok();
    Some((num(a)?, num(b)?, rest.trim().to_string()))
}

/// A line's tag (`START`, `CAM`, `SUMMARY`) and its text.
fn tagged<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let (head, rest) = line.split_once(':')?;
    head.trim().eq_ignore_ascii_case(tag).then(|| rest.trim()).filter(|r| !r.is_empty())
}

/// The lines as kept and shown: the answer's tagged lines only, tidied.
pub fn tidy_list(answer: &str) -> String {
    let mut out = Vec::new();
    for l in answer.lines().map(clean_line) {
        if let Some((a, b, text)) = part_line(&l) {
            out.push(format!("PART {a:.2}-{b:.2}: {text}"));
        } else if let Some(t) = ["START", "CAM", "SUMMARY"].into_iter().find(|t| tagged(&l, t).is_some()) {
            out.push(format!("{t}: {}", tagged(&l, t).unwrap_or_default()));
        }
    }
    out.join("\n")
}

/// `text` with the words that stop the body or the camera turned into small motion: the model wrote
/// "holds still" and "the camera holds its position" against its rules, and renders froze there.
pub fn never_still(text: &str) -> String {
    static RES: std::sync::OnceLock<[(regex::Regex, &str); 4]> = std::sync::OnceLock::new();
    let res = RES.get_or_init(|| {
        [
            (
                regex::Regex::new(r"(?i)\bthe camera holds (?:its position|still|steady)\b").expect("cam"),
                "the camera drifts a little",
            ),
            (
                regex::Regex::new(r"(?i)\bholds? (?:still|perfectly still|motionless)\b").expect("still"),
                "stays there, still moving a little",
            ),
            (
                regex::Regex::new(r"(?i)\bholds? (?:the|this|that|her|his|their) pose\b").expect("pose"),
                "keeps the pose, moving a little",
            ),
            (regex::Regex::new(r"(?i)\bfreezes?\b").expect("freeze"), "slows"),
        ]
    });
    let mut out = text.to_string();
    for (re, with) in res.iter() {
        out = re.replace_all(&out, *with).into_owned();
    }
    out
}

/// The lines of a shot `len` seconds long: the opening, the parts with where each starts (0-1) and
/// the camera after it, the summary. A list without `PART` lines (an older one, or edited without
/// tags) gives its lines as parts spread evenly.
pub fn shot_lines(text: &str, len: f32) -> ShotLines {
    let lines: Vec<String> = text.lines().map(clean_line).filter(|l| !l.is_empty()).collect();
    let mut out = ShotLines::default();
    let mut timed = false;
    for l in &lines {
        if let Some((a, _, body)) = part_line(l) {
            timed = true;
            let at = if len > 0.0 { (a / len).clamp(0.0, 1.0) } else { 0.0 };
            out.parts.push(TimedPart { at, body: never_still(&body), camera: None });
        } else if let Some(c) = tagged(l, "CAM") {
            if let Some(p) = out.parts.last_mut() {
                p.camera = Some(never_still(c));
            }
        } else if let Some(s) = tagged(l, "START") {
            out.start = Some(s.to_string());
        } else if let Some(s) = tagged(l, "SUMMARY") {
            out.summary = Some(s.to_string());
        }
    }
    if !timed {
        let loose: Vec<String> = lines
            .iter()
            .filter(|l| ["START", "CAM", "SUMMARY"].iter().all(|t| tagged(l, t).is_none()))
            .map(|l| {
                l.split_once(':')
                    .filter(|(h, _)| h.trim().eq_ignore_ascii_case("move"))
                    .map_or(l.clone(), |(_, r)| r.trim().to_string())
            })
            .collect();
        let n = loose.len().max(1) as f32;
        out.parts =
            loose.into_iter().enumerate().map(|(k, body)| TimedPart { at: k as f32 / n, body, camera: None }).collect();
    }
    out
}

/// "By about halfway through the clip" / "By about a third of the way into the shot" for a part
/// starting at `at` (0-1); `None` for the opening part (it starts straight away).
pub fn milestone(at: f32, unit: &str) -> Option<String> {
    const MARKS: [(f32, &str); 12] = [
        (0.10, "a tenth"),
        (0.125, "an eighth"),
        (0.20, "a fifth"),
        (0.25, "a quarter"),
        (1.0 / 3.0, "a third"),
        (0.40, "two-fifths"),
        (0.50, "halfway"),
        (0.60, "three-fifths"),
        (2.0 / 3.0, "two-thirds"),
        (0.75, "three-quarters"),
        (0.80, "four-fifths"),
        (0.90, "nine-tenths"),
    ];
    if at < 0.07 {
        return None;
    }
    let (_, word) = MARKS.into_iter().min_by(|a, b| (a.0 - at).abs().total_cmp(&(b.0 - at).abs()))?;
    Some(match word {
        "halfway" => format!("By about halfway through the {unit}"),
        w => format!("By about {w} of the way into the {unit}"),
    })
}

/// The clip's length and where each shot starts in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Timing {
    /// The length to ask ComfyUI for (seconds) and its real length on H3's grid.
    pub requested: u32,
    pub real: f32,
    /// The video's length (seconds) and whether the length is the one worked out from it.
    pub video: f32,
    pub auto: bool,
    pub starts: Vec<f32>,
    pub lengths: Vec<f32>,
}

/// The offered length (seconds requested) whose real length holds `seconds`, at most
/// [`MAX_SECONDS`].
pub fn auto_seconds(seconds: f32) -> u32 {
    lengths::DURATIONS
        .into_iter()
        .filter(|&d| d <= MAX_SECONDS)
        .find(|&d| lengths::real_seconds(d as f32) + 0.05 >= seconds)
        .unwrap_or(MAX_SECONDS)
}

/// The length of the clip and the shots in it: `chosen` or the video's own length rounded up to an
/// offered one; the motion stretches to fill it, each shot keeping its share of the video.
pub fn timing(shots: &[SavedShot], chosen: Option<u32>) -> Timing {
    let need: Vec<f32> = shots.iter().map(|s| (s.end_s - s.start_s).max(0.04)).collect();
    let video: f32 = need.iter().sum();
    let requested = chosen.unwrap_or_else(|| auto_seconds(video));
    let real = lengths::real_seconds(requested as f32);
    let lengths: Vec<f32> = need.iter().map(|n| n / video.max(0.01) * real).collect();
    let mut starts = Vec::with_capacity(lengths.len());
    let mut at = 0.0;
    for l in &lengths {
        starts.push(at);
        at += l;
    }
    Timing { requested, real, video, auto: chosen.is_none(), starts, lengths }
}

/// The prompt without the video and without times: `written` is the Watch prompt with the video
/// (as Make the prompt keeps it). `None` when it has no shots or the shots do not match.
pub fn prompt(written: &str, shots: &[SavedShot], setup: &Setup, lines: &[ShotLines], t: &Timing) -> Option<String> {
    let without = variants::without_video(written)?;
    let parts: Vec<Vec<TimedPart>> = lines.iter().map(|l| l.parts.clone()).collect();
    let openings: Vec<Option<String>> = lines.iter().map(|l| l.start.clone()).collect();
    let how = Untimed { parts: &parts, openings: &openings, starts: &t.starts, single: shots.len() == 1 };
    let paragraphs = video_prompt::untimed_paragraphs(shots, setup, written, how)?;
    let mut p = variants::parts(&video_prompt::put_shots(&without, &paragraphs))?;
    let summary = p.summary.trim_end().trim_end_matches('.').to_string();
    let told: Vec<String> = lines
        .iter()
        .filter_map(|l| l.summary.as_deref())
        .map(|s| video_prompt::with_labels(s.trim().trim_end_matches('.')))
        .filter(|s| !s.is_empty())
        .collect();
    let what = match told.is_empty() {
        true => String::new(),
        false => format!(" {}.", told.join(". Then ")),
    };
    p.summary = format!(
        "{summary}.{what} The body and the camera keep moving all through the clip, each part in its place, none \
         skipped."
    );
    Some(p.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(n: usize, a: f32, b: f32, beats: &str) -> SavedShot {
        SavedShot { shot: n, start_s: a, end_s: b, text: "Look: x".into(), beats: beats.into(), ..SavedShot::default() }
    }

    /// The Motion transfer rewrite request for a saved video's first shot, as the page sends it:
    /// `BH3_TEST_SAVED=<watch json> BH3_TEST_WHO=... BH3_TEST_PLACE=... BH3_TEST_OUT=<file>`.
    #[test]
    #[ignore = "needs a saved Watch file (BH3_TEST_SAVED)"]
    fn live_transfer_adapt_request() {
        let saved: watch::Saved =
            serde_json::from_str(&std::fs::read_to_string(std::env::var("BH3_TEST_SAVED").unwrap()).unwrap()).unwrap();
        let shot = saved.shots.first().expect("a watched shot");
        let cast = Cast {
            who: std::env::var("BH3_TEST_WHO").unwrap_or_default(),
            place: std::env::var("BH3_TEST_PLACE").unwrap_or_default(),
            low: std::env::var("BH3_TEST_LOW").is_ok_and(|v| v == "1"),
        };
        let full = full_notes(shot);
        let messages = adapt_messages(&full, &cast);
        let out = serde_json::json!({"full": full, "messages": messages, "params": adapt_params()});
        std::fs::write(std::env::var("BH3_TEST_OUT").unwrap(), serde_json::to_string_pretty(&out).unwrap()).unwrap();
    }

    #[test]
    fn low_detail_keeps_only_who_in_the_look() {
        let text = "Look: Subject 1 is a young man with short black hair,\nfair skin and pink lips. He is barefoot.\n\
                    Pose: At 0.00 s he faces the camera.\nMotion: he sways.";
        assert_eq!(
            low_look(text, "a young man"),
            "Look: Subject 1 is a young man.\nPose: At 0.00 s he faces the camera.\nMotion: he sways."
        );
        assert_eq!(low_look(text, " "), text);
    }

    #[test]
    fn full_notes_keep_the_steps_pose_beats_and_camera_for_the_prompt() {
        let watched = SavedShot {
            shot: 1,
            start_s: 0.0,
            end_s: 1.5,
            text: "Look: a woman in a pink bikini.\nMotion: she sways.\nCamera: short camera.\nEnvironment: a lake.\n\
                   Beats: 0.0-0.5 sways"
                .into(),
            beats: "From 0.00 to 0.50 s, Subject 1 sways her hips to the picture's left.\n\
                    From 0.50 to 1.50 s, Subject 1 raises her right arm."
                .into(),
            pose: "At 0.00 s she faces the camera, arms down.\nAt 1.50 s her right arm is up.".into(),
            camera: "Medium-full shot from head to knees, eye level; the camera arcs right.".into(),
        };
        let full = full_notes(&watched);
        assert!(full.starts_with("Look: a woman in a pink bikini.\nPose: At 0.00 s she faces"), "{full}");
        assert!(full.contains("Camera: Medium-full shot from head to knees"), "{full}");
        assert!(full.contains("Beats: From 0.00 to 0.50 s, Subject 1 sways her hips"), "{full}");
        assert!(!full.contains("short camera") && !full.contains("0.0-0.5 sways"), "the steps' own: {full}");
        // The adapt request lists the Pose heading for these notes, and not for plain ones.
        assert!(adapt_messages(&full, &Cast::default())[1].content.contains("(Look:, Pose:, Motion:"));
        // Written for the picture, the prompt reads the sections back from the text.
        let adapted = SavedShot { text: full.replace("a woman in a pink bikini", "a young man"), ..rich(&watched) };
        let setup = video_prompt::Setup { picture: Some("p.jpg".into()), ..video_prompt::Setup::default() };
        let request = video_prompt::request(&[adapted], &setup).expect("a request");
        assert!(request.contains("Camera: Medium-full shot from head to knees"), "{request}");
        assert!(request.contains("Start pose: At 0.00 s she faces the camera, arms down"), "{request}");
        assert!(request.contains("Beats: From 0.00 to 0.50 s, Subject 1 sways her hips"), "{request}");
        assert!(request.contains("End pose: At 1.50 s her right arm is up"), "{request}");
    }

    const ANSWER: &str = "Here is the plan:\nSTART: Subject 1 stands in profile, chest toward the picture's left, \
        head to feet, the camera at eye level.\n**PART 0.00-0.80 s:** Subject 1 turns to face the camera, sweeping her \
        right arm out to chest height.\nCAM: The camera circles slowly to the right.\nPART 0.80-1.67: Subject 1 sways \
        her hips a hand's width to each side.\nCAM: The camera keeps circling to the right.\nSUMMARY: She turns to the \
        camera and sways.";

    #[test]
    fn the_plan_is_read_into_parts_with_their_place_in_the_shot() {
        let tidy = tidy_list(ANSWER);
        assert!(tidy.starts_with("START: Subject 1 stands in profile"), "{tidy}");
        assert!(tidy.contains("PART 0.00-0.80: Subject 1 turns"), "{tidy}");
        assert!(!tidy.contains("Here is the plan"), "{tidy}");
        let l = shot_lines(&tidy, 1.67);
        assert_eq!(l.parts.len(), 2);
        assert!((l.parts[1].at - 0.48).abs() < 0.01, "{:?}", l.parts);
        assert_eq!(l.parts[0].camera.as_deref(), Some("The camera circles slowly to the right."));
        assert_eq!(l.summary.as_deref(), Some("She turns to the camera and sways."));
        // An older list without parts: its lines spread evenly.
        let old = shot_lines("MOVE: Subject 1 waves\nSubject 1 sits", 2.0);
        assert_eq!(old.parts.iter().map(|p| p.at).collect::<Vec<_>>(), vec![0.0, 0.5]);
        assert_eq!(old.parts[0].body, "Subject 1 waves");
    }

    #[test]
    fn the_watched_text_is_written_again_for_the_picture_then_planned() {
        let s = SavedShot {
            text: "Look: a woman in a pink bikini.\nMotion: From 0.00 to 1.00 s, she stands on grass; the pink top \
                   stretches.\nEnvironment: a lake."
                .into(),
            ..shot(1, 0.0, 2.0, "")
        };
        let cast = Cast { who: "a man in a navy suit".into(), place: "a sunlit café".into(), low: false };
        let user = adapt_messages(&s.text, &cast).into_iter().map(|m| format!("{m:?}")).collect::<String>();
        assert!(
            user.contains("The subject: a man in a navy suit") && user.contains("The place: a sunlit café"),
            "{user}"
        );
        assert!(user.contains("From 0.00 to 1.00 s, she stands on grass"), "the watched text goes along: {user}");
        assert!(user.contains("same format (Look:, Motion:, Camera:, Environment:, Beats:)"), "{user}");
        // Nothing from a picture: the watched text is planned as it is.
        let mut c = CopySetup::default();
        assert!(!c.adapts() && c.adapt_missing(std::slice::from_ref(&s), false).is_empty());
        assert_eq!(c.notes_of(&s).as_deref(), Some(s.text.as_str()));
        // A picture: the rewrite comes first, the plan is made from it, a new picture makes both stale.
        c.cast = cast.clone();
        assert_eq!(c.adapt_missing(std::slice::from_ref(&s), false).len(), 1);
        assert!(c.notes_of(&s).is_none());
        let asked = c.cast.clone();
        c.put_adapted(
            &s,
            "Sure!\nLook: a man in a navy suit.\nMotion: From 0.00 to 1.00 s, he stands on the café floor.",
            &asked,
            false,
        );
        assert!(c.notes_of(&s).is_some_and(|n| n.starts_with("Look: a man in a navy suit")));
        c.put(&s, "PART 0.00-2.00: Subject 1 straightens his jacket");
        assert!(c.moves_of(&s).is_some());
        let plan = moves_messages(&s, 1, 1, &c.notes_of(&s).unwrap_or_default())
            .into_iter()
            .map(|m| format!("{m:?}"))
            .collect::<String>();
        assert!(plan.contains("he stands on the café floor"), "{plan}");
        c.cast = Cast { who: "a woman in a red dress".into(), ..cast };
        assert!(c.adapted_of(&s, false).is_none() && c.moves_of(&s).is_none());
    }

    #[test]
    fn words_that_stop_the_body_or_camera_become_small_motion() {
        assert_eq!(
            never_still("then holds still, facing the camera"),
            "then stays there, still moving a little, facing the camera"
        );
        assert_eq!(never_still("The camera holds its position."), "the camera drifts a little.");
        assert_eq!(never_still("and holds the pose"), "and keeps the pose, moving a little");
        let l = shot_lines("PART 0.00-1.00: Subject 1 holds still.\nCAM: The camera holds steady.", 1.0);
        assert!(
            !l.parts[0].body.contains("holds still")
                && !l.parts[0].camera.as_deref().unwrap_or("").contains("holds steady")
        );
    }

    #[test]
    fn a_part_start_becomes_a_milestone() {
        assert_eq!(milestone(0.0, "clip"), None);
        assert_eq!(milestone(0.48, "clip").as_deref(), Some("By about halfway through the clip"));
        assert_eq!(milestone(0.21, "shot").as_deref(), Some("By about a fifth of the way into the shot"));
        assert_eq!(milestone(0.74, "clip").as_deref(), Some("By about three-quarters of the way into the clip"));
    }

    #[test]
    fn the_motion_stretches_to_the_length_picked_and_shots_keep_their_share() {
        let shots = [shot(1, 0.0, 1.0, ""), shot(2, 1.0, 4.0, "")];
        let t = timing(&shots, None);
        assert_eq!(t.requested, 4);
        let t = timing(&shots, Some(10));
        assert!((t.starts[1] - t.real * 0.25).abs() < 0.01, "{:?}", t.starts);
        assert_eq!(timing(&[shot(1, 0.0, 30.0, "")], None).requested, MAX_SECONDS);
    }

    #[test]
    fn lines_are_stale_when_the_notes_change_unless_edited() {
        let s = SavedShot { text: "Motion: she waves".into(), ..shot(1, 0.0, 2.0, "") };
        let mut c = CopySetup::default();
        c.put(&s, "PART 0.00-2.00: Subject 1 waves");
        assert!(c.moves_of(&s).is_some());
        let changed = SavedShot { text: "Motion: she jumps".into(), ..shot(1, 0.0, 2.0, "") };
        assert!(c.moves_of(&changed).is_none());
        c.entry(1).text = "PART 0.00-2.00: Subject 1 jumps".into();
        assert!(c.moves_of(&changed).is_some());
    }

    #[test]
    fn the_prompt_has_no_video_no_times_and_milestones() {
        let written = "subject_definitions:\n<Subject 1> is the woman whose face, hair, body and outfit come from \
            <Picture 1> and whose body movement comes from <Video 1>, with long dark hair.\n<Video 1> is the \
            reference for the target video's cuts, camera moves, movement and timing.\n\nsummary:\n[reference \
            generation] A woman sways. <Subject 1> moves exactly as the person in <Video 1> does.\n\n\
            retention_analysis:\n<Subject 1> (appears in [Shot 1]): fully_preserved - her face.\n<Video 1> (shots): \
            attribute_transfer - the movement.\n\ndetailed_description:\nThe target video is a natural clip.\n\
            [Shot 1] Old text.\n\noverall_soundscape: Wind.\n\nnon_diegetic_music: N/A\n";
        let s = SavedShot {
            camera: "From 0.00 s to 1.67 s the camera slowly arcs to the right around Subject 1.".into(),
            ..shot(1, 0.0, 1.67, "0.00-0.25 s: she sways")
        };
        let lines = vec![shot_lines(&tidy_list(ANSWER), 1.67)];
        let t = timing(std::slice::from_ref(&s), Some(10));
        let out = prompt(written, std::slice::from_ref(&s), &Setup::default(), &lines, &t).expect("prompt");
        assert!(!out.contains("<Video 1>") && !out.contains("whose body movement comes"), "{out}");
        let shot1 = out.lines().find(|l| l.starts_with("[Shot 1]")).expect("shot");
        assert!(!shot1.contains("0.00") && !shot1.contains("0.80") && !shot1.contains(" s,"), "{shot1}");
        assert!(shot1.contains("As the clip opens, <Subject 1> stands in profile"), "{shot1}");
        assert!(shot1.contains("Straight away, <Subject 1> turns to face the camera"), "{shot1}");
        assert!(shot1.contains("By about halfway through the clip, <Subject 1> sways"), "{shot1}");
        assert!(shot1.contains("The camera circles slowly to the right"), "{shot1}");
        assert!(
            !shot1.contains("arcs to the right around"),
            "the watched camera notes give way to the parts' cameras: {shot1}"
        );
        assert!(shot1.contains("until the very end of the clip"), "{shot1}");
        assert!(out.contains("She turns to the camera and sways."), "{out}");
    }
}
