//! What a prompt's shots say that a render goes wrong on, found by the app without Bonsai. The
//! Fix page's render check lists these problems beside what Bonsai sees differ in the render:
//!
//! - **gap**: a shot's timed beats leave a stretch untold. Shot 1 of a render told its movement
//!   only to 2.79 s of 5.58 s, and the render made up the rest.
//! - **contradiction**: the pose at a shot's start or end faces another way, or has a hand
//!   somewhere else, than the beat at that moment (`facing the picture's left` at the start, the
//!   first beat `facing the picture's right`). The render follows either.
//! - **look**: the shots name clothes, a hair colour or furniture that subject_definitions do not
//!   have. They are the video person's and place's (`the pink top` on a subject in a white
//!   bikini, `the windowsill` at a pool), and the render copies them.

use std::sync::OnceLock;

use regex::Regex;

use crate::video_prompt::{clothing_words, place_label};

/// One problem of a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// `2.79-5.58 s`, or `Shot 4` when the shot's times are not known.
    pub when: String,
    /// `gap`, `contradiction` or `look`.
    pub part: &'static str,
    /// What is wrong, plainly.
    pub what: String,
    /// The prompt's words at fault, each quoted, joined by ` / ` (none for some gaps).
    pub words: String,
}

/// An untold stretch longer than this (seconds) is a gap.
const GAP_S: f32 = 0.3;

struct Shot {
    n: usize,
    start: Option<f32>,
    end: Option<f32>,
    text: String,
}

/// A sentence of a shot: its time span when it opens with one (`From 0.60 to 1.20 s, ...`), and
/// whether it is the camera's.
struct Sentence<'a> {
    text: &'a str,
    span: Option<(f32, f32)>,
    camera: bool,
}

fn regex(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("prompt check pattern"))
}

/// The problems of `prompt`'s `[Shot N]` paragraphs. `length_s`: how long the clip is (the last
/// shot's end), when known.
pub fn problems(prompt: &str, length_s: Option<f32>) -> Vec<Problem> {
    let (subjects, shots) = read(prompt, length_s);
    let mut out = Vec::new();
    if let Some(p) = undressed(&subjects, &shots) {
        out.push(p);
    }
    for shot in &shots {
        let sentences = sentences(&shot.text);
        gaps(shot, &sentences, &mut out);
        poses(shot, &sentences, &mut out);
        look(shot, &sentences, &subjects, prompt, &mut out);
    }
    out
}

/// A person in `<Subject 1>` whom neither subject_definitions nor any shot gives clothes: the
/// render may leave them naked (a Watch prompt whose subject_definitions Bonsai wrote without the
/// picture's bikini came out so). Not for an animal or a creature, which wear none.
fn undressed(subjects: &str, shots: &[Shot]) -> Option<Problem> {
    static PERSON: OnceLock<Regex> = OnceLock::new();
    let person = regex(
        &PERSON,
        r"(?i)\b(?:woman|women|man|men|person|people|girl|boy|lady|guy|female|male|teen|teenager|adult|child|kid)\b",
    );
    let first = subjects.lines().find(|l| l.trim_start().starts_with("<Subject 1>"))?;
    // Unclothed on purpose: said so in their line.
    static BARE: OnceLock<Regex> = OnceLock::new();
    let bare = regex(&BARE, r"(?i)\b(?:nude|naked|unclothed|undressed|topless|no\s+(?:clothing|clothes|outfit))\b");
    if !person.is_match(first) || bare.is_match(first) || !clothing_words(subjects).is_empty() {
        return None;
    }
    if shots.iter().any(|s| !clothing_words(&s.text).is_empty()) {
        return None;
    }
    let when = match (shots.first().and_then(|s| s.start), shots.last().and_then(|s| s.end)) {
        (Some(a), Some(b)) => span_text(a, b),
        _ => "whole clip".to_string(),
    };
    Some(Problem {
        when,
        part: "look",
        what: "Neither subject_definitions nor any shot says what <Subject 1> wears: the render may leave them naked \
               - give <Subject 1>'s line their outfit (`wearing ...`)"
            .to_string(),
        words: quote(first),
    })
}

/// A `name:` line that opens a section.
fn section_head(line: &str) -> Option<(&str, &str)> {
    let (head, rest) = line.split_once(':')?;
    (!head.is_empty() && head.chars().all(|c| c.is_ascii_lowercase() || c == '_')).then_some((head, rest))
}

/// The prompt's subject_definitions and its `[Shot N]` paragraphs, each shot ending where the
/// next one starts (the last at `length_s`).
fn read(prompt: &str, length_s: Option<f32>) -> (String, Vec<Shot>) {
    static SHOT: OnceLock<Regex> = OnceLock::new();
    let shot_re = regex(&SHOT, r"^\[Shot (\d+)\]\s*(?:At\s+(\d+):(\d+(?:\.\d+)?)\b)?");
    let mut subjects = String::new();
    let mut shots: Vec<Shot> = Vec::new();
    let mut section = "";
    let mut in_shot = false;
    for line in prompt.lines() {
        let t = line.trim();
        if let Some((head, rest)) = section_head(t) {
            section = head;
            in_shot = false;
            if head == "subject_definitions" {
                subjects.push_str(rest.trim());
                subjects.push('\n');
            }
            continue;
        }
        if t.is_empty() {
            in_shot = false;
            continue;
        }
        match section {
            "subject_definitions" => {
                subjects.push_str(t);
                subjects.push('\n');
            }
            "detailed_description" => {
                if let Some(c) = shot_re.captures(t) {
                    let n: usize = c[1].parse().unwrap_or(0);
                    let start = match (c.get(2), c.get(3)) {
                        (Some(m), Some(s)) => Some(
                            m.as_str().parse::<f32>().unwrap_or(0.0) * 60.0 + s.as_str().parse::<f32>().unwrap_or(0.0),
                        ),
                        _ if n == 1 => Some(0.0),
                        _ => None,
                    };
                    let rest = t[c.get(0).map_or(0, |m| m.end())..].trim_start_matches([',', ' ']);
                    shots.push(Shot { n, start, end: None, text: rest.to_string() });
                    in_shot = true;
                } else if in_shot {
                    if let Some(shot) = shots.last_mut() {
                        shot.text.push(' ');
                        shot.text.push_str(t);
                    }
                }
            }
            _ => {}
        }
    }
    let starts: Vec<Option<f32>> = shots.iter().map(|s| s.start).collect();
    for (k, shot) in shots.iter_mut().enumerate() {
        shot.end = match starts.get(k + 1) {
            Some(next) => *next,
            None => length_s,
        };
    }
    (subjects, shots)
}

fn sentences(text: &str) -> Vec<Sentence<'_>> {
    static BEAT: OnceLock<Regex> = OnceLock::new();
    let beat_re = regex(&BEAT, r"(?i)^from\s+(\d+(?:\.\d+)?)\s*(?:s\s+)?(?:to|-|–)\s*(\d+(?:\.\d+)?)\s*s\b,?\s*");
    text.split(". ")
        .map(|s| s.trim().trim_end_matches('.'))
        .filter(|s| !s.is_empty())
        .map(|s| match beat_re.captures(s) {
            Some(c) => {
                let rest = s[c.get(0).map_or(0, |m| m.end())..].to_lowercase();
                let camera = ["the camera", "the shot", "the framing", "the frame", "the view"]
                    .iter()
                    .any(|w| rest.starts_with(w));
                let span = (c[1].parse().unwrap_or(0.0), c[2].parse().unwrap_or(0.0));
                Sentence { text: s, span: Some(span), camera }
            }
            None => Sentence { text: s, span: None, camera: false },
        })
        .collect()
}

/// `2.79-5.58 s`.
fn span_text(a: f32, b: f32) -> String {
    format!("{a:.2}-{b:.2} s")
}

/// The shot's times, or `Shot N`.
fn shot_when(shot: &Shot) -> String {
    match (shot.start, shot.end) {
        (Some(a), Some(b)) => span_text(a, b),
        _ => format!("Shot {}", shot.n),
    }
}

/// `"text"`, cut at a word near 160 characters.
fn quote(text: &str) -> String {
    let text = text.trim().trim_end_matches(['.', ',', ';']);
    if text.chars().count() <= 160 {
        return format!("\"{text}\"");
    }
    let cut: String = text.chars().take(160).collect();
    let cut = cut.rsplit_once(' ').map_or(cut.as_str(), |(a, _)| a);
    format!("\"{cut} ...\"")
}

/// Stretches of the shot no beat tells (the camera's sentences do not count).
fn gaps(shot: &Shot, sentences: &[Sentence<'_>], out: &mut Vec<Problem>) {
    let mut moves: Vec<(f32, f32, &str)> =
        sentences.iter().filter(|s| !s.camera).filter_map(|s| s.span.map(|(a, b)| (a, b, s.text))).collect();
    if moves.is_empty() {
        return;
    }
    moves.sort_by(|a, b| a.0.total_cmp(&b.0));
    let n = shot.n;
    let mut told = shot.start.unwrap_or(moves[0].0);
    let mut before: Option<&str> = None;
    for &(a, b, text) in &moves {
        if a - told > GAP_S {
            out.push(Problem {
                when: span_text(told, a),
                part: "gap",
                what: format!(
                    "Shot {n}'s beats skip {told:.2} to {a:.2} s: nothing tells the render what happens then, so it \
                     makes it up or holds still"
                ),
                words: before.map(quote).unwrap_or_default(),
            });
        }
        told = told.max(b);
        before = Some(text);
    }
    if let Some(end) = shot.end.filter(|end| end - told > GAP_S) {
        out.push(Problem {
            when: span_text(told, end),
            part: "gap",
            what: format!(
                "Shot {n}'s beats stop at {told:.2} s, but the shot runs to {end:.2} s: nothing tells the render \
                 what happens from {told:.2} to {end:.2} s, so it makes it up or holds still"
            ),
            words: before.map(quote).unwrap_or_default(),
        });
    }
}

/// Where a sentence has the body face (the first `facing ...` in it): `left`, `right`, `camera`
/// or `away`, and the words.
fn facing(text: &str) -> Option<(&'static str, std::ops::Range<usize>)> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = regex(
        &RE,
        r"(?i)\bfac(?:e|es|ing)\s+(?:(?:toward|towards|to)\s+)?(?:the\s+)?(?:(?:picture|frame|screen|camera)'s\s+)?(left|right|camera|lens|viewer)\b|\bfac(?:e|es|ing)\s+away\b|\bback\s+(?:is\s+)?(?:turned\s+)?to\s+the\s+camera\b",
    );
    let c = re.captures(text)?;
    let way = match c.get(1).map(|m| m.as_str().to_ascii_lowercase()) {
        Some(w) if w == "left" => "left",
        Some(w) if w == "right" => "right",
        Some(_) => "camera",
        None => "away",
    };
    Some((way, c.get(0)?.range()))
}

fn way_name(way: &str) -> &'static str {
    match way {
        "left" => "the picture's left",
        "right" => "the picture's right",
        "camera" => "the camera",
        _ => "away from the camera",
    }
}

fn opposite(a: &str, b: &str) -> bool {
    matches!((a, b), ("left", "right") | ("right", "left") | ("camera", "away") | ("away", "camera"))
}

fn turns(text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    regex(&RE, r"(?i)\b(?:turn(?:s|ing|ed)?|rotat\w*|pivot\w*|spin\w*|swivel\w*|twist\w*)\b").is_match(text)
}

/// The comma-separated part of `text` around `at`.
fn clause(text: &str, at: std::ops::Range<usize>) -> &str {
    let from = text[..at.start].rfind([',', ';']).map_or(0, |i| i + 1);
    let to = text[at.end..].find([',', ';']).map_or(text.len(), |i| at.end + i);
    text[from..to].trim()
}

/// Where a sentence puts each hand: (side, between `behind` or not, the body part or the ground
/// it is on, that part's side, the words).
struct Hand<'a> {
    side: &'static str,
    behind: bool,
    part: Option<&'static str>,
    part_side: Option<&'static str>,
    words: &'a str,
}

fn hands(text: &str) -> Vec<Hand<'_>> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = regex(
        &RE,
        r"(?i)\b(left|right)\s+hand\b(?:\s+(?:is|are|stays|stay|remains|rests|resting|rested|still|now|placed|planted|pressed|pressing|held|kept|lies|lying|flat|firmly|lightly|loosely|back))*\s+(on|onto|behind|at|near|beside|by|against|under|over|above|in|across|around)\s+([^,.;]*)",
    );
    const PARTS: [&str; 22] = [
        "knee", "thigh", "hip", "waist", "head", "hair", "chest", "belly", "stomach", "shoulder", "neck", "face",
        "cheek", "chin", "leg", "ankle", "foot", "feet", "back", "butt", "buttock", "calf",
    ];
    const GROUND: [&str; 9] = ["floor", "ground", "surface", "sand", "deck", "mat", "bed", "sill", "ledge"];
    re.captures_iter(text)
        .map(|c| {
            let object = c[3].to_ascii_lowercase();
            let words: Vec<&str> = object.split(|ch: char| !ch.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
            let mut part = None;
            let mut part_side = None;
            for (k, w) in words.iter().enumerate() {
                let singular = w.trim_end_matches('s');
                if let Some(p) = PARTS.iter().find(|p| **p == *w || **p == singular) {
                    part = Some(*p);
                    part_side = match k.checked_sub(1).map(|j| words[j]) {
                        Some("left") => Some("left"),
                        Some("right") => Some("right"),
                        _ => None,
                    };
                    break;
                }
                if GROUND.iter().any(|g| *g == *w || *g == singular) {
                    part = Some("ground");
                    break;
                }
            }
            let side = if c[1].eq_ignore_ascii_case("left") { "left" } else { "right" };
            let behind = c[2].eq_ignore_ascii_case("behind");
            Hand { side, behind, part, part_side, words: c.get(0).map_or("", |m| m.as_str()).trim() }
        })
        .collect()
}

fn hands_differ(a: &Hand<'_>, b: &Hand<'_>) -> bool {
    if a.behind != b.behind {
        return true;
    }
    match (a.part, b.part) {
        (Some(x), Some(y)) if x != y => true,
        (Some(_), Some(_)) => matches!((a.part_side, b.part_side), (Some(x), Some(y)) if x != y),
        _ => false,
    }
}

/// The pose at the shot's start against its first beat, and at its end against its last.
fn poses(shot: &Shot, sentences: &[Sentence<'_>], out: &mut Vec<Problem>) {
    let n = shot.n;
    let opens = |s: &Sentence<'_>, words: &str| s.span.is_none() && s.text.to_lowercase().starts_with(words);
    let moves: Vec<&Sentence<'_>> = sentences.iter().filter(|s| !s.camera && s.span.is_some()).collect();
    let (Some(first), Some(last)) = (moves.first(), moves.last()) else { return };
    let when = |s: &Sentence<'_>| s.span.map(|(a, b)| span_text(a, b)).unwrap_or_default();
    // A pose: its sentence and the untimed ones after it (`Her right hand is ...`).
    let pose = |words: &str| -> Option<String> {
        let at = sentences.iter().position(|s| opens(s, words))?;
        let parts: Vec<&str> = sentences[at..]
            .iter()
            .enumerate()
            .take_while(|(k, s)| {
                let low = s.text.to_lowercase();
                *k == 0 || (s.span.is_none() && !low.starts_with("the shot's") && !low.starts_with("at the "))
            })
            .map(|(_, s)| s.text)
            .collect();
        Some(parts.join(". "))
    };
    // The start: the first beat that says where the body faces, before any turn.
    if let Some(start) = pose("at the start") {
        if let Some((way, at)) = facing(&start) {
            for m in &moves {
                if turns(m.text) {
                    break;
                }
                if let Some((beat_way, beat_at)) = facing(m.text) {
                    if opposite(way, beat_way) {
                        out.push(Problem {
                            when: when(m),
                            part: "contradiction",
                            what: format!(
                                "Shot {n}'s start pose faces {}, but the beat at {} faces {}: the render follows \
                                 either",
                                way_name(way),
                                when(m),
                                way_name(beat_way)
                            ),
                            words: format!("{} / {}", quote(clause(&start, at)), quote(clause(m.text, beat_at))),
                        });
                    }
                    break;
                }
            }
        }
        pose_hands(n, &start, first.text, "start", &when(first), out);
    }
    // The end: the last beat that says where the body faces, after any turn.
    if let Some(end) = pose("at the end") {
        if let Some((way, at)) = facing(&end) {
            for m in moves.iter().rev() {
                if let Some((beat_way, beat_at)) = facing(m.text) {
                    if opposite(way, beat_way) {
                        out.push(Problem {
                            when: when(m),
                            part: "contradiction",
                            what: format!(
                                "Shot {n}'s end pose faces {}, but the beat at {} faces {}: the render follows \
                                 either",
                                way_name(way),
                                when(m),
                                way_name(beat_way)
                            ),
                            words: format!("{} / {}", quote(clause(&end, at)), quote(clause(m.text, beat_at))),
                        });
                    }
                    break;
                }
                if turns(m.text) {
                    break;
                }
            }
        }
        pose_hands(n, &end, last.text, "end", &when(last), out);
    }
}

/// A hand the pose puts somewhere other than the beat at that moment does.
fn pose_hands(n: usize, pose: &str, beat: &str, which: &str, when: &str, out: &mut Vec<Problem>) {
    let beat_hands = hands(beat);
    for a in hands(pose) {
        let Some(b) = beat_hands.iter().find(|b| b.side == a.side) else { continue };
        if hands_differ(&a, b) {
            out.push(Problem {
                when: when.to_string(),
                part: "contradiction",
                what: format!(
                    "Shot {n}'s {which} pose has \"{}\", but the beat at {when} has \"{}\": the render follows either",
                    a.words, b.words
                ),
                words: format!("{} / {}", quote(a.words), quote(b.words)),
            });
        }
    }
}

/// The shot's clothes, hair colours and furniture that subject_definitions do not give.
fn look(shot: &Shot, sentences: &[Sentence<'_>], subjects: &str, prompt: &str, out: &mut Vec<Problem>) {
    let known = subjects.to_lowercase();
    let n = shot.n;
    let mut clothes: Vec<String> = Vec::new();
    let mut clothes_words: Vec<String> = Vec::new();
    let mut hair: Vec<String> = Vec::new();
    let mut hair_words: Vec<String> = Vec::new();
    let mut things: Vec<String> = Vec::new();
    let mut things_words: Vec<String> = Vec::new();
    let add = |list: &mut Vec<String>, words: &mut Vec<String>, name: String, at: &str| {
        if !list.contains(&name) {
            list.push(name);
        }
        let q = quote(at);
        if !words.contains(&q) {
            words.push(q);
        }
    };
    // Clothes: only when the picture gives them (subject_definitions name some).
    if !clothing_words(subjects).is_empty() {
        const GENERIC: [&str; 12] = [
            "fabric", "cloth", "clothing", "clothes", "outfit", "garment", "strap", "straps", "hem", "trim", "sleeve",
            "sleeves",
        ];
        for s in sentences {
            for r in clothing_words(s.text) {
                let word = s.text[r.clone()].to_lowercase();
                let coloured = colour_before(s.text, r.start);
                let generic = GENERIC.contains(&word.as_str());
                let phrase = match &coloured {
                    Some(c) => format!("{c} {word}"),
                    None if generic => continue,
                    None => word.clone(),
                };
                if gives(&known, coloured.as_deref(), &word) {
                    continue;
                }
                add(&mut clothes, &mut clothes_words, phrase, clause(s.text, r));
            }
        }
    }
    // Hair colours, when subject_definitions describe the hair.
    if known.contains("hair") {
        static HAIR: OnceLock<Regex> = OnceLock::new();
        let re = regex(&HAIR, r"(?i)\b((?:[a-z-]+,?\s+(?:and\s+)?){1,4})(hair|ponytail|braids?|bangs)\b");
        const COLOURS: [&str; 20] = [
            "blonde", "blond", "platinum", "brown", "black", "red", "auburn", "ginger", "grey", "gray", "silver",
            "white", "pink", "blue", "green", "purple", "golden", "honey", "brunette", "raven",
        ];
        for s in sentences {
            for c in re.captures_iter(s.text) {
                let before = c[1].to_lowercase();
                for w in before.split(|ch: char| !ch.is_alphanumeric()).filter(|w| COLOURS.contains(w)) {
                    if !known.contains(w) {
                        let at = c.get(0).map_or(0..0, |m| m.range());
                        add(&mut hair, &mut hair_words, format!("{w} {}", c[2].to_lowercase()), clause(s.text, at));
                    }
                }
            }
        }
    }
    // Furniture and rooms, when the place is another (its own label in subject_definitions).
    if let Some(label) = place_label(prompt) {
        let tag = format!("<subject {label}> is");
        let place = known.lines().find(|l| l.starts_with(&tag)).unwrap_or("");
        static THINGS: OnceLock<Regex> = OnceLock::new();
        let re = regex(
            &THINGS,
            r"(?i)\b(?:window ?sills?|sills?|ledges?|beds?|sofas?|couch(?:es)?|armchairs?|chairs?|stools?|benches|bench|tables?|desks?|counters?|mattress(?:es)?|cushions?|pillows?|blankets?|bedroom|kitchen|bathroom|living room|curtains?|windows?|doorway|wardrobe|carpet|rug|mirror|lamp|shel(?:f|ves))\b",
        );
        for s in sentences {
            for m in re.find_iter(s.text) {
                let word = m.as_str().to_lowercase();
                if place.contains(word.trim_end_matches('s')) {
                    continue;
                }
                add(&mut things, &mut things_words, word, clause(s.text, m.range()));
            }
        }
    }
    let when = shot_when(shot);
    let names = |list: &[String]| {
        let named: Vec<String> = list.iter().map(|w| format!("the {w}")).collect();
        match named.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
        }
    };
    if !clothes.is_empty() {
        out.push(Problem {
            when: when.clone(),
            part: "look",
            what: format!(
                "Shot {n} names {}, which subject_definitions do not give: they are the clothes of the person in \
                 <Video 1>, and the render dresses the subject in them",
                names(&clothes)
            ),
            words: clothes_words.join(" / "),
        });
    }
    if !hair.is_empty() {
        out.push(Problem {
            when: when.clone(),
            part: "look",
            what: format!(
                "Shot {n} names {}, which subject_definitions do not give: it is the hair of the person in \
                 <Video 1>, and the render copies it",
                names(&hair)
            ),
            words: hair_words.join(" / "),
        });
    }
    if !things.is_empty() {
        out.push(Problem {
            when,
            part: "look",
            what: format!(
                "Shot {n} names {}, which the place in subject_definitions does not have: it is the place of \
                 <Video 1>, and the render brings it in",
                names(&things)
            ),
            words: things_words.join(" / "),
        });
    }
}

/// subject_definitions (`known`, lower case) have the garment, with the colour up to three words
/// before it (`white one-piece bikini` gives `white bikini`; `pink lips ... halter neck top` does
/// not give `pink top`).
fn gives(known: &str, colour: Option<&str>, garment: &str) -> bool {
    // `straps` -> `strap`, `dress` stays.
    let garment = regex::escape(garment.strip_suffix('s').filter(|g| !g.ends_with('s')).unwrap_or(garment));
    let pattern = match colour {
        Some(c) => format!(r"\b{}\b(?:[\s,]+[a-z-]+){{0,3}}[\s,]+{garment}s?\b", regex::escape(c)),
        None => format!(r"\b{garment}s?\b"),
    };
    Regex::new(&pattern).is_ok_and(|re| re.is_match(known))
}

/// The colour or material word right before `at` (`the pink top` -> `pink`).
fn colour_before(text: &str, at: usize) -> Option<String> {
    const WORDS: [&str; 36] = [
        "white",
        "black",
        "red",
        "pink",
        "blue",
        "green",
        "yellow",
        "orange",
        "purple",
        "violet",
        "brown",
        "beige",
        "tan",
        "grey",
        "gray",
        "silver",
        "gold",
        "golden",
        "cream",
        "ivory",
        "navy",
        "teal",
        "turquoise",
        "maroon",
        "burgundy",
        "khaki",
        "denim",
        "leather",
        "satin",
        "silk",
        "cotton",
        "striped",
        "floral",
        "plaid",
        "sheer",
        "lace",
    ];
    let before = text[..at].split_whitespace().last()?.to_lowercase();
    let before = before.trim_matches(|c: char| !c.is_alphanumeric());
    WORDS.contains(&before).then(|| before.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROMPT: &str = "subject_definitions:\n\
<Subject 1> is the woman from <Picture 1>, dark brown shoulder-length hair, wearing a white one-piece bikini with a halter neck top and thin straps.\n\
<Subject 2> is the bright outdoor poolside scene from <Picture 1>, with a turquoise pool and a pale pool deck.\n\
<Video 1> is the reference for the target video's cuts, camera moves, movement and timing.\n\
\n\
summary:\n\
[reference generation] The target video is in 3 shots.\n\
\n\
detailed_description:\n\
The target video is a natural live-action poolside clip.\n\
[Shot 1] The framing is a medium shot. From 0.00 s to 2.79 s, the camera holds a steady position. At the start, her body faces the camera, her left hand rests flat on the surface. From 0.00 to 1.20 s, <Subject 1> sits still on the windowsill, both hands flat. From 1.20 to 2.79 s, <Subject 1> brushes her long blonde hair, stretching the pink top across her chest and pulling the skirt taut. The shot's camera and movement follow <Video 1>.\n\
[Shot 2] At 00:05.583, the camera cuts. At the start, <Subject 1> is kneeling, facing the picture's left. From 5.58 to 6.50 s, <Subject 1> remains kneeling, facing the picture's right side, her right hand on her right knee, her left hand behind her. From 6.50 to 7.20 s, she shifts her weight, the top of her head dipping. From 7.20 to 8.00 s, she holds, her right hand on her knee, her left hand behind her. At the end of the shot, <Subject 1> is still kneeling. Her right hand is resting on her right knee, and her left hand is on her left knee. The shot's camera and movement follow <Video 1>.\n\
[Shot 3] At 00:08.000, the camera cuts. From 8.00 to 9.00 s, <Subject 1> turns to face the camera. From 9.00 to 9.50 s, she smooths the white bikini straps. At the end of the shot, she faces the camera.\n\
\n\
overall_soundscape: Pool ambience, the windowsill creaks.\n";

    #[test]
    fn a_shot_told_only_halfway_is_a_gap() {
        let found = problems(PROMPT, Some(9.5));
        let gaps: Vec<&Problem> = found.iter().filter(|p| p.part == "gap").collect();
        assert_eq!(gaps.len(), 1, "{found:#?}");
        assert_eq!(gaps[0].when, "2.79-5.58 s");
        assert!(gaps[0].what.contains("stop at 2.79 s, but the shot runs to 5.58 s"));
        // The camera's own span does not tell the movement; the beat before the gap is quoted.
        assert!(gaps[0].words.starts_with("\"From 1.20 to 2.79 s"));
        // The last shot runs to the clip's end; unknown, it is not checked.
        assert!(problems(PROMPT, None).iter().all(|p| p.when != "9.50-12.00 s"));
        let short = problems(PROMPT, Some(12.0));
        assert!(short.iter().any(|p| p.part == "gap" && p.when == "9.50-12.00 s"));
    }

    #[test]
    fn a_pose_against_its_beat_is_a_contradiction() {
        let found = problems(PROMPT, Some(9.5));
        let c: Vec<&Problem> = found.iter().filter(|p| p.part == "contradiction").collect();
        assert_eq!(c.len(), 2, "{c:#?}");
        assert_eq!(c[0].when, "5.58-6.50 s");
        assert!(c[0]
            .what
            .contains("start pose faces the picture's left, but the beat at 5.58-6.50 s faces the picture's right"));
        assert_eq!(c[0].words, "\"facing the picture's left\" / \"facing the picture's right side\"");
        // The left hand ends behind her in the last beat but on her knee in the end pose; the right
        // hand "on her knee" and "on her right knee" agree.
        assert_eq!(c[1].when, "7.20-8.00 s");
        assert!(c[1].what.contains("end pose has \"left hand is on her left knee\""), "{}", c[1].what);
        assert!(c[1].what.contains("\"left hand behind her\""));
        // Shot 3 turns to face the camera and ends facing it: no contradiction.
        assert!(!found.iter().any(|p| p.what.starts_with("Shot 3") && p.part == "contradiction"));
    }

    #[test]
    fn the_video_persons_clothes_hair_and_furniture_are_found() {
        let found = problems(PROMPT, Some(9.5));
        let look: Vec<&Problem> = found.iter().filter(|p| p.part == "look").collect();
        assert_eq!(look.len(), 3, "{look:#?}");
        assert!(look[0].what.starts_with("Shot 1 names the pink top and the skirt"), "{}", look[0].what);
        assert_eq!(look[0].when, "0.00-5.58 s");
        assert!(look[0].words.contains("\"stretching the pink top across her chest and pulling the skirt taut\""));
        assert!(look[1].what.starts_with("Shot 1 names the blonde hair"));
        assert!(look[2].what.starts_with("Shot 1 names the windowsill"));
        // The picture's own clothes ("the white bikini straps"), "the top of her head", and the
        // soundscape are not the shots' look.
        assert!(!found.iter().any(|p| p.what.starts_with("Shot 2") && p.part == "look"));
        assert!(!found.iter().any(|p| p.what.starts_with("Shot 3") && p.part == "look"));
    }

    #[test]
    fn a_person_with_no_clothes_anywhere_is_found() {
        let naked =
            "subject_definitions:\n<Subject 1> is the woman from <Picture 1>, an oval face, smooth fair skin.\n\
                     \ndetailed_description:\n[Shot 1] From 0.00 to 2.00 s, <Subject 1> kneels still.";
        let found = problems(naked, Some(2.0));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!((found[0].when.as_str(), found[0].part), ("0.00-2.00 s", "look"));
        assert!(found[0].what.contains("the render may leave them naked"));
        // Dressed in subject_definitions or in a shot, or not a person: nothing.
        assert!(problems(&naked.replace("fair skin.", "fair skin, wearing a red dress."), Some(2.0)).is_empty());
        assert!(problems(&naked.replace("kneels still", "kneels still in her red dress"), Some(2.0)).is_empty());
        assert!(problems(&naked.replace("the woman", "the grey cat"), Some(2.0)).is_empty());
        // Unclothed on purpose, said in the line: not flagged.
        assert!(problems(&naked.replace("fair skin.", "fair skin, nude."), Some(2.0)).is_empty());
        // The test prompt above is dressed.
        assert!(!problems(PROMPT, Some(9.5)).iter().any(|p| p.what.contains("naked")));
    }

    #[test]
    fn a_prompt_without_shots_has_no_problems() {
        assert!(problems("subject_definitions:\n<Subject 1> is a cat.\n\ndetailed_description:\nA cat sleeps.", None)
            .is_empty());
    }
}
