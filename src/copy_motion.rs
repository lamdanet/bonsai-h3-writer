//! Copy motion: a watched video's movements done by another subject (or in another place) with
//! no reference video in the render, and no times inside a shot.
//!
//! Without `<Video 1>` H3 has only the words. The Watch prompt's beats keep the video's times
//! (`From 0.00 to 0.25 s, ... From 0.25 to 0.50 s, ...`), and H3, playing each move at a normal
//! pace, skipped or ran together the ones that did not fit. So:
//!
//! - [`moves_messages`]: the model turns a shot's timed beats into its whole movements, in order,
//!   without times (a move told in several beats becomes one; a pose held after a move belongs to
//!   it), parsed by [`parse_moves`] and kept per shot in [`CopySetup`] (editable).
//! - [`timing`]: each movement gets about [`SECONDS_PER_MOVE`] (a shot never shorter than in the
//!   video), the clip the next offered length that holds them all (at most [`MAX_SECONDS`]), or
//!   the length the user picked; the shots share it by their need, which gives the cut times.
//! - [`prompt`]: the Watch prompt (written with the video) without the video
//!   ([`crate::variants::without_video`]), its shots written again by
//!   [`video_prompt::untimed_paragraphs`] - the movements one after another, each to play out at a
//!   natural pace - and the summary saying so.

use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ThinkingMode};
use crate::lengths;
use crate::motion_text;
use crate::variants;
use crate::video_prompt::{self, Setup, Untimed};
use crate::watch::SavedShot;

/// About how long one movement takes at a natural pace (seconds).
pub const SECONDS_PER_MOVE: f32 = 2.0;
/// The longest clip worked out by itself (seconds requested; a longer one can be picked).
pub const MAX_SECONDS: u32 = 20;
pub const TEMPERATURE: f32 = 0.2;
pub const MAX_TOKENS: u32 = 1_500;

pub const SYSTEM_PROMPT: &str = "You turn notes of what people do in a shot of a video - beat by beat, with \
times - into the list of whole movements they make, in order, for someone who writes a prompt for a video model \
that gets no video and no times. You keep every movement the notes give and add none.";

/// The movements of one shot: from which notes, the model's list and the one used (edited or not).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShotMoves {
    pub shot: usize,
    /// The key of the notes they were made from ([`source_key`]).
    pub from: String,
    /// One movement per line.
    pub text: String,
    /// The model's own list.
    pub auto: String,
}

impl ShotMoves {
    pub fn edited(&self) -> bool {
        self.auto.trim() != self.text.trim()
    }

    pub fn list(&self) -> Vec<String> {
        parse_moves(&self.text)
    }
}

/// What Copy motion keeps per video (in [`crate::watch::Saved`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CopySetup {
    pub moves: Vec<ShotMoves>,
    /// The length picked (seconds requested); `None`: worked out from the movements.
    pub seconds: Option<u32>,
}

impl CopySetup {
    /// The movements of `shot`, when they are made from its notes as they are now (or edited).
    pub fn moves_of(&self, shot: &SavedShot) -> Option<&ShotMoves> {
        let key = source_key(shot);
        self.moves
            .iter()
            .find(|m| m.shot == shot.shot)
            .filter(|m| !m.text.trim().is_empty() && (m.from == key || m.edited()))
    }

    /// The movements of `shot` (whatever they were made from), to edit.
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
        let list = join_continuations(&parse_moves(answer)).join("\n");
        let entry = self.entry(shot.shot);
        entry.from = source_key(shot);
        entry.auto = list.clone();
        entry.text = list;
    }

    /// Every shot's movements in order (`None` while one is missing).
    pub fn all(&self, shots: &[SavedShot]) -> Option<Vec<Vec<String>>> {
        shots.iter().map(|s| self.moves_of(s).map(ShotMoves::list).filter(|l| !l.is_empty())).collect()
    }

    /// The shots whose movements are still to find.
    pub fn missing<'a>(&self, shots: &'a [SavedShot]) -> Vec<&'a SavedShot> {
        shots.iter().filter(|s| self.moves_of(s).is_none()).collect()
    }
}

/// What a shot's movements are made from: the people step's beats, else the shot text's Beats or
/// Motion, else the whole text (edited by hand).
pub fn source_of(shot: &SavedShot) -> String {
    if !shot.beats.trim().is_empty() {
        return shot.beats.trim().to_string();
    }
    video_prompt::section(&shot.text, "beats")
        .or_else(|| video_prompt::section(&shot.text, "motion"))
        .unwrap_or_else(|| shot.text.trim().to_string())
}

pub fn source_key(shot: &SavedShot) -> String {
    motion_text::from_key(&[&source_of(shot)])
}

pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: TEMPERATURE, max_tokens: MAX_TOKENS, ..GenParams::default() }
}

/// Ask for the whole movements of `shot` (`of`: the shots ticked, for the heading).
pub fn moves_messages(shot: &SavedShot, number: usize, of: usize) -> Vec<ChatMessage> {
    let pose = shot.pose.trim();
    let pose = match pose.is_empty() {
        true => String::new(),
        false => format!("\nWhere the body is at the start and the end:\n{pose}\n"),
    };
    let user = format!(
        "Shot {number} of {of}, {:.2} s long in the video. What happens in it, beat by beat, with times:\n{}\n{pose}\n\
         Write the whole movements of this shot, in the order they happen, for a video model that gets no video and \
         no times.\n\
         - One movement is one action of the body from start to end: a move told in several beats (starts to \
         sway, continues the sway, ends the sway; begins a turn, completes the turn) is ONE movement.\n\
         - Holding still is not a movement: a pose held after a move ends that move's line (\"... and holds \
         it\").\n\
         - Each line is exactly one movement: never two or more movements on one line, never one movement over \
         two lines. A shot with many movements has many lines.\n\
         - Keep every movement the notes give, in their order, none left out, none added.\n\
         - Say each movement in one sentence of at most 40 words: which body parts move (head, torso, hips, arms, \
         hands, legs, feet), which side (the picture's left or right), which way and how far, and where it ends.\n\
         - Leave out every time and number of seconds, how the people look, their hair and clothes, the place, \
         the background and the camera.\n\
         - Name the people as the notes do (Subject 1, Subject 2) and start each movement with who moves.\n\
         Answer only with lines in this form, one per movement, and nothing else:\n\
         MOVE: Subject 1 ...",
        shot.end_s - shot.start_s,
        source_of(shot),
    );
    vec![ChatMessage::system(SYSTEM_PROMPT), ChatMessage::user(user)]
}

/// The movements of an answer (or of an edited list): the `MOVE:` lines, or, without any, every
/// line that is not empty (list marks and numbers dropped).
pub fn parse_moves(answer: &str) -> Vec<String> {
    let clean = |l: &str| {
        let l = l.replace("**", "");
        let l = l.trim().trim_start_matches(['-', '*', '•', ' ']);
        let l = l.trim_start_matches(|c: char| c.is_ascii_digit());
        l.trim_start_matches(['.', ')', ':', ' ']).trim().to_string()
    };
    let lines: Vec<String> = answer.lines().map(clean).filter(|l| !l.is_empty()).collect();
    let tagged: Vec<String> = lines
        .iter()
        .filter_map(|l| {
            let (head, rest) = l.split_once(':')?;
            head.trim().eq_ignore_ascii_case("move").then(|| rest.trim().to_string())
        })
        .filter(|l| !l.is_empty())
        .collect();
    if !tagged.is_empty() {
        return tagged;
    }
    lines
}

/// The movements with every line that only goes on with the one before it (`Subject 1 continues
/// the sway`, `completes the turn`, `holds still`) joined to it: the model listed one turn as
/// three lines and a held pose as a movement of its own, and each line gets its own time.
pub fn join_continuations(moves: &[String]) -> Vec<String> {
    const ON: [&str; 14] = [
        "continues",
        "continue",
        "completes",
        "finishes",
        "keeps",
        "holds",
        "stays",
        "remains",
        "settles",
        "still",
        "then",
        "pauses",
        "freezes",
        "rests",
    ];
    let mut out: Vec<String> = Vec::new();
    for m in moves {
        let words: Vec<&str> = m.split_whitespace().collect();
        // "Subject 1 continues ..." / "She holds ...": the verb after who moves.
        let (who, rest) = match words.as_slice() {
            [s, n, rest @ ..] if s.eq_ignore_ascii_case("subject") && n.chars().all(|c| c.is_ascii_digit()) => {
                (2, rest)
            }
            [_, rest @ ..] => (1, rest),
            [] => continue,
        };
        let verb = rest.first().map(|v| v.to_ascii_lowercase()).unwrap_or_default();
        match out.last_mut() {
            Some(prev) if ON.contains(&verb.as_str()) => {
                let tail = words[who..].join(" ");
                let prev_end = prev.trim_end().trim_end_matches(['.', ';', ',']).to_string();
                *prev = format!("{prev_end}, then {}", tail.trim_end_matches('.'));
                if !prev.ends_with('.') {
                    prev.push('.');
                }
            }
            _ => out.push(m.trim().to_string()),
        }
    }
    out
}

/// The clip's length and where each shot starts in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Timing {
    /// The length to ask ComfyUI for (seconds) and its real length on H3's grid.
    pub requested: u32,
    pub real: f32,
    /// What the movements need (seconds) and whether the length was worked out from it.
    pub needed: f32,
    pub auto: bool,
    pub starts: Vec<f32>,
    pub lengths: Vec<f32>,
}

/// The offered length (seconds requested) whose real length holds `needed` seconds, at most
/// [`MAX_SECONDS`].
pub fn auto_seconds(needed: f32) -> u32 {
    lengths::DURATIONS
        .into_iter()
        .filter(|&d| d <= MAX_SECONDS)
        .find(|&d| lengths::real_seconds(d as f32) + 0.05 >= needed)
        .unwrap_or(MAX_SECONDS)
}

/// The length of the clip and the shots in it: each shot needs [`SECONDS_PER_MOVE`] per movement
/// and at least its length in the video; the clip is `chosen` or the offered length that holds
/// them all, shared by the shots in proportion to their need.
pub fn timing(shots: &[SavedShot], moves: &[usize], chosen: Option<u32>) -> Timing {
    let need: Vec<f32> = shots
        .iter()
        .zip(moves.iter().copied().chain(std::iter::repeat(1)))
        .map(|(s, n)| (n.max(1) as f32 * SECONDS_PER_MOVE).max(s.end_s - s.start_s))
        .collect();
    let needed: f32 = need.iter().sum();
    let requested = chosen.unwrap_or_else(|| auto_seconds(needed));
    let real = lengths::real_seconds(requested as f32);
    let total = needed.max(0.01);
    let lengths: Vec<f32> = need.iter().map(|n| n / total * real).collect();
    let mut starts = Vec::with_capacity(lengths.len());
    let mut at = 0.0;
    for l in &lengths {
        starts.push(at);
        at += l;
    }
    Timing { requested, real, needed, auto: chosen.is_none(), starts, lengths }
}

/// `n` in words for the summary (`three`).
fn count_words(n: usize) -> String {
    const WORDS: [&str; 13] =
        ["no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve"];
    WORDS.get(n).map_or_else(|| n.to_string(), |w| w.to_string())
}

/// The prompt without the video and without times: `written` is the Watch prompt with the video
/// (as Make the prompt keeps it). `None` when it has no shots or the shots do not match.
pub fn prompt(written: &str, shots: &[SavedShot], setup: &Setup, moves: &[Vec<String>], t: &Timing) -> Option<String> {
    let without = variants::without_video(written)?;
    let paragraphs = video_prompt::untimed_paragraphs(shots, setup, written, Untimed { moves, starts: &t.starts })?;
    let mut p = variants::parts(&video_prompt::put_shots(&without, &paragraphs))?;
    let n: usize = moves.iter().map(Vec::len).sum();
    let summary = p.summary.trim_end().trim_end_matches('.').to_string();
    let shots_word = match shots.len() {
        1 => String::new(),
        k => format!(" over {} shots", count_words(k)),
    };
    let movements = if n == 1 { "one movement".to_string() } else { format!("{} movements", count_words(n)) };
    p.summary = format!(
        "{summary}. <Subject 1> makes {movements} one after another{shots_word}, each played out fully at a natural \
         pace, none skipped."
    );
    Some(p.render())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shot(n: usize, a: f32, b: f32, beats: &str) -> SavedShot {
        SavedShot { shot: n, start_s: a, end_s: b, text: "Look: x".into(), beats: beats.into(), ..SavedShot::default() }
    }

    #[test]
    fn moves_are_read_from_move_lines_or_plain_lines() {
        let a = "Here they are:\nMOVE: Subject 1 sways her hips to the picture's left.\n**MOVE:** Subject 1 turns.";
        assert_eq!(parse_moves(a), vec!["Subject 1 sways her hips to the picture's left.", "Subject 1 turns."]);
        assert_eq!(parse_moves("1. Subject 1 waves\n- Subject 1 sits\n\n"), vec!["Subject 1 waves", "Subject 1 sits"]);
    }

    #[test]
    fn a_line_that_goes_on_with_the_one_before_joins_it() {
        let moves: Vec<String> = [
            "Subject 1 begins to turn toward the camera.",
            "Subject 1 continues the turn to face the picture's right.",
            "Subject 1 completes the turn.",
            "Subject 1 holds still facing the camera.",
            "Subject 1 raises her right arm.",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let out = join_continuations(&moves);
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(
            out[0],
            "Subject 1 begins to turn toward the camera, then continues the turn to face the picture's right, then \
             completes the turn, then holds still facing the camera."
        );
        assert_eq!(out[1], "Subject 1 raises her right arm.");
    }

    #[test]
    fn the_length_gives_each_move_two_seconds_and_rounds_up_to_an_offered_one() {
        // Three moves in a 1.67 s shot need 6 s: the 6 s length (real 6.58 s) holds them.
        let shots = [shot(1, 0.0, 1.67, "0.00-0.25 s: x")];
        let t = timing(&shots, &[3], None);
        assert_eq!(t.requested, 6);
        assert!(t.auto);
        assert!((t.needed - 6.0).abs() < 0.01);
        assert_eq!(t.starts, vec![0.0]);
        // A long shot keeps its own length; many moves stop at the longest worked out.
        assert_eq!(timing(&[shot(1, 0.0, 9.0, "")], &[1], None).requested, 10);
        assert_eq!(timing(&shots, &[30], None).requested, MAX_SECONDS);
        // Picked by hand.
        assert_eq!(timing(&shots, &[3], Some(15)).requested, 15);
    }

    #[test]
    fn shots_share_the_clip_by_their_need() {
        let shots = [shot(1, 0.0, 1.0, ""), shot(2, 1.0, 2.0, "")];
        let t = timing(&shots, &[1, 3], None);
        // 2 s + 6 s = 8 s; the 8 s length is 8.13 s real.
        assert_eq!(t.requested, 8);
        assert!((t.starts[1] - t.real * 0.25).abs() < 0.01, "{:?}", t.starts);
    }

    #[test]
    fn movements_are_stale_when_the_notes_change_unless_edited() {
        let s = shot(1, 0.0, 2.0, "0.00-1.00 s: she waves");
        let mut c = CopySetup::default();
        c.put(&s, "MOVE: Subject 1 waves");
        assert!(c.moves_of(&s).is_some());
        let changed = shot(1, 0.0, 2.0, "0.00-1.00 s: she jumps");
        assert!(c.moves_of(&changed).is_none());
        c.entry(1).text = "Subject 1 jumps".into();
        assert!(c.moves_of(&changed).is_some());
    }

    #[test]
    fn the_prompt_has_no_video_and_no_times_inside_a_shot() {
        let written = "subject_definitions:\n<Subject 1> is the woman whose face, hair, body and outfit come from \
            <Picture 1> and whose body movement comes from <Video 1>, with long dark hair.\n<Video 1> is the \
            reference for the target video's cuts, camera moves, movement and timing.\n\nsummary:\n[reference \
            generation] A woman sways. <Subject 1> moves exactly as the person in <Video 1> does.\n\n\
            retention_analysis:\n<Subject 1> (appears in [Shot 1]): fully_preserved - her face.\n<Video 1> (shots): \
            attribute_transfer - the movement.\n\ndetailed_description:\nThe target video is a natural clip.\n\
            [Shot 1] Old text.\n\noverall_soundscape: Wind.\n\nnon_diegetic_music: N/A\n";
        let s = SavedShot {
            camera: "From 0.00 s to 1.67 s the camera slowly arcs to the right around Subject 1.".into(),
            pose: "Pose at the start: Subject 1 stands with her weight on both feet. At 1.62 s: Subject 1 faces \
                   the camera."
                .into(),
            ..shot(1, 0.0, 1.67, "0.00-0.25 s: she sways")
        };
        let moves = vec![vec![
            "Subject 1 sways her hips from the picture's left to the centre over 0.5 s.".to_string(),
            "Subject 1 turns her body toward the camera and holds the pose.".to_string(),
            "Subject 1 lowers her right arm.".to_string(),
        ]];
        let t = timing(std::slice::from_ref(&s), &[3], None);
        let out = prompt(written, std::slice::from_ref(&s), &Setup::default(), &moves, &t).expect("prompt");
        assert!(!out.contains("<Video 1>"), "{out}");
        assert!(!out.contains("whose body movement comes"), "{out}");
        let shot1 = out.lines().find(|l| l.starts_with("[Shot 1]")).expect("shot");
        assert!(!shot1.contains(" s ") && !shot1.contains("0.00"), "{shot1}");
        assert!(shot1.contains("First, <Subject 1> sways"), "{shot1}");
        assert!(shot1.contains("Then <Subject 1> turns"), "{shot1}");
        assert!(shot1.contains("Finally, <Subject 1> lowers"), "{shot1}");
        assert!(shot1.contains("none of them is skipped"), "{shot1}");
        assert!(shot1.contains("The camera slowly arcs"), "{shot1}");
        assert!(out.contains("makes three movements one after another"), "{out}");
    }
}
