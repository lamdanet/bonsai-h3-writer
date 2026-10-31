//! Planning a clip before its prompt is written: Bonsai turns the user's short action into
//! worked-out options that fit the pictures, the length and the take, and picks a camera; the user
//! chooses, edits or asks for another round, and the chosen action and camera go into the form.
//!
//! - [`first_messages`]: the request (the form's request text) and [`SYSTEM`], which asks for
//!   fixed lines: `UNDERSTOOD:`, three `ACTION:` and three `CAMERA:` lines (the best first) and an
//!   optional `QUESTION:`.
//! - [`parse`]: those lines into a [`Plan`] (lenient: list marks, "Action 1 (recommended):",
//!   missing parts).
//! - [`revise_messages`]: the conversation so far plus the user's choice and changes, for the
//!   next round (the choice, changed, comes back first).

use crate::gen::{ChatMessage, GenParams, ThinkingMode};

/// The planner's rules.
pub const SYSTEM: &str = "You help plan a short video for the MiniMax H3 model before its prompt is written. You get \
the request: the pictures described in words, the clip's length and the user's short action. Work the action out \
into concrete options that fit the pictures (the person's pose, clothes and place), the length and one continuous \
take (or the cuts asked for), and choose a camera.
Answer only with these lines, nothing else:
UNDERSTOOD: <one sentence: what the user wants to see>
ACTION: <a short title> | <2-3 sentences: how the movement starts, how it builds, how it ends, with body detail, \
fitting the length>
(three ACTION lines, the best first)
CAMERA: <a short title> | <the framing, angle, height and how the camera holds or moves, in one sentence> | <why it \
suits the action, under 15 words>
(three CAMERA lines, the best first)
QUESTION: <one short question when something important is unclear, else leave this line out>
Rules: keep the user's intent and make it richer, not different; only the place and clothes the pictures show; \
physically plausible within the length; no dialogue unless asked; no new people; when LoRA phrases are listed, give \
the movement room for them (a sway for a side-to-side jiggle, steps or a bounce for an up-and-down one) but do not \
write the phrases; plain words, no labels like <Subject 1>.";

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
    pub question: String,
}

/// The generation settings of a plan request: no thinking, a little freedom, room for six options.
pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.6, max_tokens: 900, ..GenParams::prompt_writer() }
}

/// The first request: the rules and the form's request text.
pub fn first_messages(request: &str) -> Vec<ChatMessage> {
    vec![ChatMessage::system(SYSTEM), ChatMessage::user(format!("The request:\n{}\n\nPlan it.", request.trim()))]
}

/// The next round: `history` (the messages so far), Bonsai's last answer, then the user's choice
/// (`action` and `camera`, as chosen or edited) and what to change.
pub fn revise_messages(
    history: &[ChatMessage],
    answer: &str,
    action: &str,
    camera: &str,
    change: &str,
) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let change = match change.trim() {
        "" => "Make it better.".to_string(),
        c => c.to_string(),
    };
    out.push(ChatMessage::user(format!(
        "My choice so far - action: {}; camera: {}.\nWhat I want changed: {change}\nThink again and answer in the same \
         lines. Put my choice, changed as I asked, first; then two other ideas.",
        action.trim(),
        camera.trim()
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
            _ => {}
        }
    }
    plan.actions.truncate(4);
    plan.cameras.truncate(4);
    (!plan.actions.is_empty()).then_some(plan)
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

    #[test]
    fn a_plan_is_read_from_its_lines() {
        let answer = "Here is the plan.\nUNDERSTOOD: She shakes her body playfully on the path.\n\
            ACTION: Playful shimmy | She starts with a shoulder roll, builds into a full side-to-side shimmy, and ends \
            laughing.\n- **ACTION 2:** Slow sway | She sways her hips slowly.\nACTION: A quick shake, then a pose.\n\
            CAMERA 1 (recommended): Medium, eye level | Thighs-up, eye level, steady. | Shows body and face.\n\
            CAMERA: Slow push-in | Starts full body, pushes in to waist.\nQUESTION: none";
        let plan = parse(answer).expect("plan");
        assert_eq!(plan.understood, "She shakes her body playfully on the path.");
        assert_eq!(plan.actions.len(), 3);
        assert_eq!(plan.actions[0].title, "Playful shimmy");
        assert!(plan.actions[0].text.starts_with("She starts with a shoulder roll"));
        assert_eq!(plan.actions[1].title, "Slow sway");
        assert_eq!(plan.actions[2].title, "A quick shake, then a");
        assert_eq!(plan.cameras[0].why, "Shows body and face.");
        assert_eq!(plan.cameras[1].title, "Slow push-in");
        assert!(plan.question.is_empty());
        assert!(parse("Sorry, I can't.").is_none());
    }

    #[test]
    fn a_revision_carries_the_choice_and_the_change() {
        let first = first_messages("Ref 1: a woman.\n6 s, one take: she dances.");
        assert!(first[1].content.contains("6 s, one take: she dances."));
        let next = revise_messages(&first, "UNDERSTOOD: x\nACTION: a | b", "She sways slowly", "Medium shot", "faster");
        assert_eq!(next.len(), 4);
        assert!(next[3].content.contains("action: She sways slowly; camera: Medium shot"));
        assert!(next[3].content.contains("What I want changed: faster"));
    }
}
