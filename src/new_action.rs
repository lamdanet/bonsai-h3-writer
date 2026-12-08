//! New action: a prompt that works, made to show another action. The user writes the action in
//! their own words; the model writes the prompt again with only the action changed - the summary's
//! sentence of what happens, every shot's movements, the sounds it makes - and the action as
//! written, even where the guide would word it otherwise.
//!
//! Shown the whole old prompt, the model (thinking off) kept old shots word for word - a cartwheel
//! asked for, both shots still the stretch they were; told so in a second request it did it again,
//! and with thinking it ran out of tokens. So the old action never reaches the writing request:
//!
//! 1. [`camera_messages`]: each shot's framing and camera alone, in one short request
//!    ([`parse_cameras`]).
//! 2. [`stub`]: the prompt with the summary and each shot's movement left out (the shot keeps its
//!    cut time, framing and camera), and [`job`]: a follow-up on it with [`instruction`], so the
//!    r2v writer's system prompt and format rules apply and History keeps it.
//! 3. [`keep_looks`]: who and what is in the video stays word for word - the subject_definitions
//!    and the style sentence of the prompt that worked come back, with any new subject the action
//!    brings (a cup, a dog) added after them. [`unchanged_shots`] finds a shot still the old one.

use std::collections::BTreeMap;

use crate::gen::{ChatMessage, GenParams, Mode};
use crate::lengths;
use crate::lint::LintContext;
use crate::variants;
use crate::writer::WriteJob;

/// Where a shot's movement is left out (the writing request fills it in).
pub const MOVEMENT_GAP: &str = "(The movement in this shot is still to be written.)";
/// Where the summary's sentence of what happens is left out.
pub const SUMMARY_GAP: &str = "(What happens is still to be written.)";

pub const CAMERA_SYSTEM: &str = "You read the shots of a video prompt and keep only how each one is filmed.";

/// Ask for each shot's framing and camera alone (`None`: the prompt has no shots).
pub fn camera_messages(prompt: &str) -> Option<Vec<ChatMessage>> {
    let p = variants::parts(prompt)?;
    if p.shots.is_empty() {
        return None;
    }
    let shots: Vec<String> = p.shots.iter().map(|s| format!("[Shot {}] {}", s.number, s.text)).collect();
    let user = format!(
        "The shots of a video prompt:\n{}\n\n\
         For each shot write one line: SHOT N: and how the shot is filmed - the shot size and the angle, what the \
         frame shows, and every camera move (tilt, pan, dolly, tracking, zoom, handheld, orbit) with its speed and \
         where it ends - in the shot's own words. Leave out everything the people or animals do: their movements, \
         poses, expressions, gestures and sounds, and the cut time. One line per shot and nothing else.",
        shots.join("\n")
    );
    Some(vec![ChatMessage::system(CAMERA_SYSTEM), ChatMessage::user(user)])
}

pub fn camera_params() -> GenParams {
    crate::gen::thinking_step(GenParams { temperature: 0.2, max_tokens: 1_500, ..GenParams::default() })
}

/// The `SHOT N:` lines of the answer, by shot number.
pub fn parse_cameras(answer: &str) -> BTreeMap<usize, String> {
    let mut out = BTreeMap::new();
    for line in answer.lines() {
        let l = line.replace("**", "");
        let l = l.trim().trim_start_matches(['-', '*', '[', ' ']);
        let Some(rest) = l.get(..5).filter(|h| h.eq_ignore_ascii_case("shot ")).map(|_| &l[5..]) else {
            continue;
        };
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        let Ok(n) = digits.parse::<usize>() else { continue };
        let text = rest[digits.len()..].trim_start_matches([']', ':', ' ', '-']).trim();
        if !text.is_empty() {
            out.insert(n, text.to_string());
        }
    }
    out
}

/// `prompt` with its action left out: the summary says [`SUMMARY_GAP`], each shot keeps its cut
/// time and the framing and camera of `cameras` (a shot missing there keeps its text) and says
/// [`MOVEMENT_GAP`]. `None` without shots.
pub fn stub(prompt: &str, cameras: &BTreeMap<usize, String>) -> Option<String> {
    let mut p = variants::parts(prompt)?;
    if p.shots.is_empty() {
        return None;
    }
    p.summary = format!("[reference generation] {SUMMARY_GAP}");
    for shot in &mut p.shots {
        let Some(camera) = cameras.get(&shot.number) else { continue };
        let camera = camera.trim().trim_end_matches('.');
        let cut = match shot.number > 1 && !camera.starts_with("At ") {
            true => format!("At {}, the camera cuts. ", lengths::shot_timestamp(shot.start_s)),
            false => String::new(),
        };
        shot.text = format!("{cut}{camera}. {MOVEMENT_GAP}");
    }
    Some(p.render())
}

/// The change sent with the prompt whose action is left out ([`stub`]).
pub fn instruction(action: &str) -> String {
    format!(
        "New action: {}\n\n\
         The prompt above has its action left out: the summary and every [Shot N] say it is still to be written. \
         Write the whole prompt with this new action. Take it exactly as written, even where it is unusual or goes \
         against how such prompts are usually written: do not soften it, add other actions or leave parts of it \
         out.\n\
         - Keep word for word: subject_definitions, retention_analysis, the style sentence at the start of \
         detailed_description, each [Shot N]'s number, cut time (At MM:SS.mmm), framing and camera, and \
         non_diegetic_music.\n\
         - Write the summary's sentence of what happens, and in every [Shot N] the part of the new action that \
         happens in it, in order over the shots: the pose it starts from, each movement with the body parts that \
         move, which side (the picture's left or right) and which way, and where it ends - as fully as a shot of \
         100 to 200 words. No \"still to be written\" stays.\n\
         - overall_soundscape: keep the place's sounds, add the sounds the new action makes, and drop sounds of \
         anything that no longer happens.",
        action.trim()
    )
}

/// The writing job: `stubbed` ([`stub`]) followed up with [`instruction`], checked as an r2v
/// prompt (of `duration_s` when known).
///
/// With `params`' thinking (xhigh by default since 2026-12-08; with Bonsai 27B, thinking spent
/// all 32,000 tokens on a four-shot prompt and wrote nothing).
pub fn job(stubbed: &str, action: &str, duration_s: Option<f32>, params: GenParams) -> WriteJob {
    let lint_ctx = LintContext { mode: Mode::R2v, duration_s, ..LintContext::default() };
    WriteJob::fix_of_prompt(stubbed, instruction(action), lint_ctx, params)
}

/// How alike two texts are by their words (shared words over the longer text's, 1.0: the same).
fn word_overlap(a: &str, b: &str) -> f32 {
    use std::collections::HashMap;
    let count = |t: &str| {
        let mut m: HashMap<String, usize> = HashMap::new();
        for w in t.split_whitespace() {
            *m.entry(w.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()).or_default() += 1;
        }
        m
    };
    let (ca, cb) = (count(a), count(b));
    let shared: usize = ca.iter().map(|(w, n)| (*n).min(cb.get(w).copied().unwrap_or(0))).sum();
    let longer = a.split_whitespace().count().max(b.split_whitespace().count()).max(1);
    shared as f32 / longer as f32
}

/// Shots this alike (by their words) still tell the old action.
pub const SAME_SHOT: f32 = 0.9;

/// The shots of `written` (numbers) that are still nearly word for word those of `original`, or
/// still say their movement is to be written.
pub fn unchanged_shots(original: &str, written: &str) -> Vec<usize> {
    let (Some(old), Some(new)) = (variants::parts(original), variants::parts(written)) else {
        return Vec::new();
    };
    new.shots
        .iter()
        .filter(|s| {
            s.text.contains("still to be written")
                || old.shots.iter().any(|o| o.number == s.number && word_overlap(&o.text, &s.text) >= SAME_SHOT)
        })
        .map(|s| s.number)
        .collect()
}

/// The `<Subject N>` number a subject_definitions line defines.
fn label_of(line: &str) -> Option<u32> {
    let rest = line.trim_start().strip_prefix("<Subject ")?;
    rest.split('>').next()?.trim().parse().ok()
}

/// `written` with the subject_definitions and the style sentence of `original` (the looks and
/// the place stay word for word); subjects the new action adds (a number past the original's) are
/// kept after them. `written` as it is when either has no shots.
pub fn keep_looks(original: &str, written: &str) -> String {
    let (Some(old), Some(mut new)) = (variants::parts(original), variants::parts(written)) else {
        return written.to_string();
    };
    let last = old.subjects.iter().filter_map(|l| label_of(l)).max().unwrap_or(0);
    let added: Vec<String> = new.subjects.iter().filter(|l| label_of(l).is_some_and(|n| n > last)).cloned().collect();
    new.subjects = old.subjects.clone();
    new.subjects.extend(added);
    if !old.style.is_empty() {
        new.style = old.style.clone();
    }
    new.render()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::ThinkingMode;

    const OLD: &str = "subject_definitions:\n<Subject 1> is the woman from <Picture 1>, with long dark hair.\n\
        <Subject 2> is the beach.\n\nsummary:\n[reference generation] A woman sways.\n\nretention_analysis:\n\
        <Subject 1> (appears in [Shot 1]): fully_preserved - her face.\n\ndetailed_description:\nA natural clip.\n\
        [Shot 1] A medium shot frames <Subject 1>. <Subject 1> sways her hips.\n\
        [Shot 2] At 00:04.000, the camera cuts to a close-up. She waves.\n\n\
        overall_soundscape: Waves.\n\nnon_diegetic_music: N/A\n";

    #[test]
    fn the_looks_and_style_stay_and_a_new_subject_is_kept() {
        let new = "subject_definitions:\n<Subject 1> is a woman with short hair.\n<Subject 2> is the beach.\n\
            <Subject 3> is a red ball.\n\nsummary:\n[reference generation] A woman throws a ball.\n\n\
            retention_analysis:\n<Subject 1> (appears in [Shot 1]): fully_preserved - her face.\n\n\
            detailed_description:\nA cartoon clip.\n[Shot 1] <Subject 1> throws <Subject 3>.\n\n\
            overall_soundscape: A thud.\n\nnon_diegetic_music: N/A\n";
        let out = keep_looks(OLD, new);
        assert!(out.contains("with long dark hair"), "{out}");
        assert!(!out.contains("short hair"), "{out}");
        assert!(out.contains("<Subject 3> is a red ball."), "{out}");
        assert!(out.contains("A natural clip."), "{out}");
        assert!(out.contains("throws <Subject 3>"), "{out}");
        assert!(out.contains("A thud."), "{out}");
    }

    #[test]
    fn the_stub_keeps_the_camera_and_cut_and_leaves_the_action_out() {
        let cameras = parse_cameras(
            "Here:\nSHOT 1: A medium shot frames <Subject 1>, the camera tilts up slowly.\n**SHOT 2:** A close-up.",
        );
        assert_eq!(cameras.len(), 2);
        let out = stub(OLD, &cameras).expect("stub");
        assert!(!out.contains("sways") && !out.contains("waves.") && !out.contains("A woman sways"), "{out}");
        assert!(
            out.contains(&format!(
                "[Shot 1] A medium shot frames <Subject 1>, the camera tilts up slowly. {MOVEMENT_GAP}"
            )),
            "{out}"
        );
        assert!(out.contains(&format!("[Shot 2] At 00:04.000, the camera cuts. A close-up. {MOVEMENT_GAP}")), "{out}");
        assert!(out.contains(SUMMARY_GAP), "{out}");
        assert!(out.contains("with long dark hair") && out.contains("A natural clip."), "{out}");
    }

    #[test]
    fn shots_left_as_they_were_or_unwritten_are_found() {
        let same = OLD.replace("A woman sways.", "A woman jumps.");
        assert_eq!(unchanged_shots(OLD, &same), vec![1, 2]);
        let changed = OLD
            .replace("<Subject 1> sways her hips.", "<Subject 1> jumps high with both arms up and lands softly.")
            .replace("She waves.", MOVEMENT_GAP);
        assert_eq!(unchanged_shots(OLD, &changed), vec![2]);
    }

    #[test]
    fn the_instruction_takes_the_action_as_written_and_the_job_thinks_as_asked() {
        let text = instruction("  she does a cartwheel  ");
        assert!(text.starts_with("New action: she does a cartwheel\n"));
        assert!(text.contains("exactly as written"));
        let job = job(OLD, "she jumps", None, GenParams { thinking: ThinkingMode::Medium, ..GenParams::default() });
        assert_eq!(job.params.thinking, ThinkingMode::Medium);
        assert_eq!(camera_params().thinking, ThinkingMode::High, "xhigh with room for it");
        assert_eq!(camera_params().max_tokens, 1_500 + crate::gen::STEP_THINKING_ROOM);
    }
}
