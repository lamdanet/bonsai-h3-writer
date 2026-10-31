//! Planning a clip before its prompt is written: Bonsai turns the user's short action into
//! worked-out options that fit the pictures, the length and the take, picks a camera and suggests
//! the clip's length and cuts; the user chooses, edits or asks for another round, and the chosen
//! action, camera, length and cuts go into the form.
//!
//! - [`first_messages`]: the request (the form's request text) and [`SYSTEM`], which asks for
//!   fixed lines: `UNDERSTOOD:`, three `ACTION:` and three `CAMERA:` lines (the best first),
//!   `DURATION:`, `CUTS:` and an optional `QUESTION:`.
//! - [`parse`]: those lines into a [`Plan`] (lenient: list marks, "Action 1 (recommended):",
//!   missing parts; a length snaps to one the workflow offers).
//! - [`revise_messages`]: the conversation so far plus the user's choice and changes, for the
//!   next round (the choice, changed, comes back first).
//! - A motion clip (her picture and another person's video) is planned shot by shot instead
//!   ([`MOTION_SYSTEM`], [`motion_first_messages`], [`parse_motion`], [`revise_motion`]): for each
//!   of the video's shots the camera and what she does in her own place and clothes, and a CHECK
//!   line for what will not fit (the video's props or ground, her shoes).

use crate::gen::{ChatMessage, GenParams, ThinkingMode};

/// The planner's rules.
pub const SYSTEM: &str = "You help plan a short video for the MiniMax H3 model before its prompt is written. You get \
the request: the pictures described in words, the clip's length and cuts and the user's short action. Work the action \
out into concrete options that fit the pictures (the person's pose, clothes and place), choose a camera, and say how \
long the clip should be and whether it needs cuts.
Answer only with these lines, nothing else:
UNDERSTOOD: <one sentence: what the user wants to see>
ACTION: <a short title> | <2-3 sentences: how the movement starts, how it builds, how it ends, with body detail>
(three ACTION lines, the best first)
CAMERA: <a short title> | <the framing, angle, height and how the camera holds or moves, in one sentence> | <why it \
suits the action, under 15 words>
(three CAMERA lines, the best first)
DURATION: <the seconds the best action needs: 3, 4, 5, 6, 8, 10, 12, 15 or 20> | <why, under 15 words>
CUTS: <0 for one continuous take, else the number of cuts, about one per 3 seconds at most> | <why, under 15 words>
QUESTION: <one short question when something important is unclear, else leave this line out>
Rules: keep the user's intent and make it richer, not different; only the place and clothes the pictures show; \
physically plausible within the length; one continuous take unless the action has clearly separate moments; no \
dialogue unless asked; no new people; when LoRA phrases are listed, give the movement room for them (a sway for a \
side-to-side jiggle, steps or a bounce for an up-and-down one) but do not write the phrases; plain words, no labels \
like <Subject 1>.";

/// The planner's rules for a motion clip (shots from a reference video).
pub const MOTION_SYSTEM: &str = "You help plan a motion clip for the MiniMax H3 model before its prompt is written. \
You get the request: the woman's picture described in words and the shots of a reference video in which another \
person moves. She will do the video's moves, shot by shot, in her own place and her own clothes. Plan each shot.
Answer only with these lines, nothing else:
UNDERSTOOD: <one sentence: what the whole clip shows>
SHOT 1: <a short title> | <the framing and camera of the video's shot, in one sentence> | <what she does in it, 1-2 \
sentences: how the move starts and how it ends>
(one SHOT line per shot of the request, in order, numbered)
CHECK: <one line on what will not fit - the video's ground, water or props in her place, her clothes against a \
move, shoes the picture does not show - else leave this line out>
QUESTION: <one short question when something important is unclear, else leave this line out>
Rules: keep each shot's framing, camera and movement as the request says; only her place and her clothes from the \
picture; never the other person's looks; plain words, no labels like <Subject 1>, no LoRA phrases.";

/// One shot of a motion plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShotPlan {
    pub title: String,
    /// The framing and camera.
    pub camera: String,
    /// What she does.
    pub action: String,
}

/// Bonsai's plan of a motion clip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MotionPlan {
    pub understood: String,
    pub shots: Vec<ShotPlan>,
    /// What will not fit (empty: nothing).
    pub check: String,
    pub question: String,
}

/// The first request of a motion plan.
pub fn motion_first_messages(request: &str) -> Vec<ChatMessage> {
    vec![ChatMessage::system(MOTION_SYSTEM), ChatMessage::user(format!("The request:\n{}\n\nPlan it.", request.trim()))]
}

/// The next round of a motion plan: the shots as the user has them now and what to change.
pub fn revise_motion(history: &[ChatMessage], answer: &str, shots: &[ShotPlan], change: &str) -> Vec<ChatMessage> {
    let lines: Vec<String> = shots
        .iter()
        .enumerate()
        .map(|(i, s)| format!("Shot {}: {} | {}", i + 1, s.camera.trim(), s.action.trim()))
        .collect();
    revise_with(history, answer, &format!("\n{}", lines.join("\n")), change, "Keep my shots, changed as I asked")
}

/// The plan of a motion clip in Bonsai's answer (`None` without a SHOT line). Shots beyond
/// `shots` are dropped.
pub fn parse_motion(answer: &str, shots: usize) -> Option<MotionPlan> {
    let mut plan = MotionPlan::default();
    for raw in crate::writer::after_think(answer).lines() {
        let line = raw.trim().trim_start_matches(['-', '*', '•', '#']).trim().replace("**", "");
        let Some((key, rest)) = line.split_once(':') else { continue };
        let key = key.trim().to_ascii_uppercase();
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let word = key.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("");
        match word {
            "UNDERSTOOD" => plan.understood = rest.to_string(),
            "QUESTION" if !rest.eq_ignore_ascii_case("none") => plan.question = rest.to_string(),
            "CHECK" if !rest.eq_ignore_ascii_case("none") => plan.check = rest.to_string(),
            "SHOT" => {
                let parts: Vec<&str> = rest.split('|').map(str::trim).collect();
                let shot = match parts.as_slice() {
                    [title, camera, action, ..] => {
                        ShotPlan { title: title.to_string(), camera: camera.to_string(), action: action.to_string() }
                    }
                    [camera, action] => {
                        ShotPlan { title: short_title(action), camera: camera.to_string(), action: action.to_string() }
                    }
                    [action] => {
                        ShotPlan { title: short_title(action), camera: String::new(), action: action.to_string() }
                    }
                    [] => continue,
                };
                plan.shots.push(shot);
            }
            _ => {}
        }
    }
    plan.shots.truncate(shots.max(1));
    (!plan.shots.is_empty()).then_some(plan)
}

/// One option of a plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Choice {
    pub title: String,
    pub text: String,
    /// Why it suits (cameras).
    pub why: String,
}

/// Bonsai's plan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub understood: String,
    /// The best first.
    pub actions: Vec<Choice>,
    /// The best first.
    pub cameras: Vec<Choice>,
    /// The length Bonsai suggests (seconds, one the workflow offers) and why.
    pub duration: Option<u32>,
    pub duration_why: String,
    /// The cuts Bonsai suggests (0: one continuous take) and why.
    pub cuts: Option<u32>,
    pub cuts_why: String,
    pub question: String,
}

/// What the user chose for the next round.
#[derive(Debug, Clone, Copy)]
pub struct Chosen<'a> {
    pub action: &'a str,
    pub camera: &'a str,
    pub seconds: u32,
    pub cuts: u32,
}

/// The generation settings of a plan request: no thinking, a little freedom, room for the options.
pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.6, max_tokens: 1000, ..GenParams::prompt_writer() }
}

/// The first request: the rules and the form's request text.
pub fn first_messages(request: &str) -> Vec<ChatMessage> {
    vec![ChatMessage::system(SYSTEM), ChatMessage::user(format!("The request:\n{}\n\nPlan it.", request.trim()))]
}

/// The next round: `history` (the messages so far), Bonsai's last answer, then the user's choice
/// (as chosen or edited) and what to change.
pub fn revise_messages(history: &[ChatMessage], answer: &str, chosen: Chosen<'_>, change: &str) -> Vec<ChatMessage> {
    let take = match chosen.cuts {
        0 => "one continuous take".to_string(),
        1 => "1 cut".to_string(),
        n => format!("{n} cuts"),
    };
    let choice = format!(
        " action: {}; camera: {}; length: {} s; {take}.",
        chosen.action.trim(),
        chosen.camera.trim(),
        chosen.seconds
    );
    revise_with(history, answer, &choice, change, "Put my choice, changed as I asked, first; then two other ideas")
}

/// The next round: the last answer, the user's choice so far and what to change.
fn revise_with(history: &[ChatMessage], answer: &str, choice: &str, change: &str, keep: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let change = match change.trim() {
        "" => "Make it better.".to_string(),
        c => c.to_string(),
    };
    out.push(ChatMessage::user(format!(
        "My choice so far -{choice}\nWhat I want changed: {change}\nThink again and answer in the same lines. {keep}."
    )));
    out
}

/// The plan in Bonsai's answer (`None` when it has no ACTION line).
pub fn parse(answer: &str) -> Option<Plan> {
    let mut plan = Plan::default();
    for raw in crate::writer::after_think(answer).lines() {
        let line = raw.trim().trim_start_matches(['-', '*', '•', '#']).trim().replace("**", "");
        let Some((key, rest)) = line.split_once(':') else { continue };
        let key = key.trim().to_ascii_uppercase();
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let word = key.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("");
        match word {
            "UNDERSTOOD" => plan.understood = rest.to_string(),
            "QUESTION" if !rest.eq_ignore_ascii_case("none") => plan.question = rest.to_string(),
            "ACTION" => plan.actions.push(choice(rest)),
            "CAMERA" => plan.cameras.push(choice(rest)),
            "DURATION" | "LENGTH" => {
                let (n, why) = number_and_why(rest);
                plan.duration = n.map(nearest_duration);
                plan.duration_why = why;
            }
            "CUTS" => {
                let (n, why) = number_and_why(rest);
                let one_take =
                    rest.to_ascii_lowercase().contains("one take") || rest.to_ascii_lowercase().contains("none");
                plan.cuts = n.or(one_take.then_some(0)).map(|c| c.min(6));
                plan.cuts_why = why;
            }
            _ => {}
        }
    }
    plan.actions.truncate(4);
    plan.cameras.truncate(4);
    // At most about one cut per 3 s of the suggested length.
    if let (Some(cuts), Some(seconds)) = (plan.cuts, plan.duration) {
        plan.cuts = Some(cuts.min(crate::lengths::suggested_max_cuts(seconds as f32)));
    }
    (!plan.actions.is_empty()).then_some(plan)
}

/// The first number of `rest` (before a `|`) and the text after the `|`.
fn number_and_why(rest: &str) -> (Option<u32>, String) {
    let (head, why) = rest.split_once('|').unwrap_or((rest, ""));
    let n = head.split(|c: char| !c.is_ascii_digit()).find(|n| !n.is_empty()).and_then(|n| n.parse::<u32>().ok());
    (n, why.trim().to_string())
}

/// The length H3's workflow offers that is nearest `seconds` ([`crate::lengths::DURATIONS`]).
pub fn nearest_duration(seconds: u32) -> u32 {
    crate::lengths::DURATIONS.iter().copied().min_by_key(|d| d.abs_diff(seconds)).unwrap_or(6)
}

/// `title | text | why` (a missing title: the text's first words).
fn choice(rest: &str) -> Choice {
    let parts: Vec<&str> = rest.split('|').map(str::trim).collect();
    let (title, text, why) = match parts.as_slice() {
        [text] => (short_title(text), text.to_string(), String::new()),
        [title, text] => (title.to_string(), text.to_string(), String::new()),
        [title, text, why, ..] => (title.to_string(), text.to_string(), why.to_string()),
        [] => (String::new(), String::new(), String::new()),
    };
    Choice { title: title.trim_matches(['"', '*']).to_string(), text, why }
}

fn short_title(text: &str) -> String {
    text.split_whitespace().take(5).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = "Here is the plan.
UNDERSTOOD: She shakes her body playfully on the path.
ACTION: Playful shimmy | She starts with a shoulder roll, builds into a full side-to-side shimmy, and ends laughing.
- **ACTION 2:** Slow sway | She sways her hips slowly.
ACTION: A quick shake, then a pose.
CAMERA 1 (recommended): Medium, eye level | Thighs-up, eye level, steady. | Shows body and face.
CAMERA: Slow push-in | Starts full body, pushes in to waist.
DURATION: 7 seconds | the shimmy needs time to build.
CUTS: 0 | one move, one take.
QUESTION: none";

    #[test]
    fn a_plan_is_read_from_its_lines() {
        let plan = parse(ANSWER).expect("plan");
        assert_eq!(plan.understood, "She shakes her body playfully on the path.");
        assert_eq!(plan.actions.len(), 3);
        assert_eq!(plan.actions[0].title, "Playful shimmy");
        assert!(plan.actions[0].text.starts_with("She starts with a shoulder roll"));
        assert_eq!(plan.actions[1].title, "Slow sway");
        assert_eq!(plan.actions[2].title, "A quick shake, then a");
        assert_eq!(plan.cameras[0].why, "Shows body and face.");
        assert_eq!(plan.cameras[1].title, "Slow push-in");
        assert_eq!(plan.duration, Some(6), "7 s is not offered: the nearest is 6 s");
        assert_eq!(plan.duration_why, "the shimmy needs time to build.");
        assert_eq!((plan.cuts, plan.cuts_why.as_str()), (Some(0), "one move, one take."));
        assert!(plan.question.is_empty());
        assert!(parse("Sorry, I can't.").is_none());
        // Too many cuts for the length are cut down.
        let busy = ANSWER.replace("CUTS: 0 | one move, one take.", "CUTS: 5 | many moments");
        assert_eq!(parse(&busy).and_then(|p| p.cuts), Some(crate::lengths::suggested_max_cuts(6.0)));
    }

    #[test]
    fn a_revision_carries_the_choice_and_the_change() {
        let first = first_messages("Ref 1: a woman.\n6 s, one take: she dances.");
        assert!(first[1].content.contains("6 s, one take: she dances."));
        let chosen = Chosen { action: "She sways slowly", camera: "Medium shot", seconds: 8, cuts: 0 };
        let next = revise_messages(&first, "UNDERSTOOD: x\nACTION: a | b", chosen, "faster");
        assert_eq!(next.len(), 4);
        assert!(next[3]
            .content
            .contains("action: She sways slowly; camera: Medium shot; length: 8 s; one continuous take"));
        assert!(next[3].content.contains("What I want changed: faster"));
    }

    #[test]
    fn a_motion_plan_is_read_shot_by_shot() {
        let answer = "UNDERSTOOD: She poses and sways on the path in six shots.\n\
            SHOT 1: Arms up | Thighs-up, three-quarter, eye level, steady. | She raises both arms overhead and tilts her \
            head back.\n\
            SHOT 2: Step back | Thighs-up, front; the camera pulls back to full body. | She crosses one leg in front.\n\
            Shot 3: She sways her hips.\n\
            SHOT 4: Extra | x | y\n\
            CHECK: Her picture shows no feet: name her shoes.\nQUESTION: none";
        let plan = parse_motion(answer, 3).expect("plan");
        assert_eq!(plan.understood, "She poses and sways on the path in six shots.");
        assert_eq!(plan.shots.len(), 3, "only the request's shots");
        assert_eq!(plan.shots[0].camera, "Thighs-up, three-quarter, eye level, steady.");
        assert_eq!(plan.shots[1].action, "She crosses one leg in front.");
        assert_eq!(plan.shots[2].action, "She sways her hips.");
        assert_eq!(plan.check, "Her picture shows no feet: name her shoes.");
        assert!(plan.question.is_empty());
        let next = revise_motion(&motion_first_messages("Shot 1: x"), answer, &plan.shots, "slower");
        assert!(next[3]
            .content
            .contains("Shot 2: Thighs-up, front; the camera pulls back to full body. | She crosses"));
        assert!(next[3].content.contains("What I want changed: slower"));
    }
}
