//! Planning a fix before the prompt is changed, like a director would: the user writes a fix in a
//! few quick words (maybe misspelled or vague); Bonsai thinks it through with the whole prompt -
//! the fix spelled right, what the scene does now where the fix is about, what the user most
//! likely means and what it will do - then one plan in steps, in the order it will do them, each
//! with its changes worked through the whole movement (how it starts, builds and ends). When parts
//! of the fix go against each other or the prompt, or something is unclear, it asks one question
//! (and says which way it planned meanwhile); the answer goes back ([`answer_messages`]) and it
//! goes on with the plan, asking again only when something still conflicts. The prompt is written
//! with the plan's ticked changes only ([`edit_list`]).
//!
//! - [`first_messages`]: the prompt and the fix, with [`SYSTEM`], which asks for fixed lines:
//!   `FIX:`, `SCENE:`, `MEANING:`, per step `STEP: what it does` and its `CHANGE: where | now |
//!   new` lines, `KEEP:` and an optional `QUESTION:`. Thinking is on ([`params`]).
//! - [`parse`]: those lines into a [`FixPlan`] (lenient: list marks, bold, numbered keys, changes
//!   before any STEP line, `UNDERSTOOD:` for `MEANING:`; the `OPTION:` / `IDEA:` lines of older
//!   plans are still read). A plan with only a question is a plan to answer first.
//! - [`revise_messages`]: the conversation so far, the option the user picked and what to
//!   change; [`reread_messages`] when the user says in their own words what they mean.

use crate::gen::{ChatMessage, GenParams, ThinkingMode};

/// The fix planner's rules.
pub const SYSTEM: &str = "You help a user fix a prompt for the MiniMax H3 video model, like a film director. The user \
writes the fix in a few quick words, maybe misspelled, vague or saying the thing the wrong way. Think it through \
first: read the whole prompt and see the scene - who is there, where, what the body does from the start of each \
shot to its end, how the camera frames it - then work out what the user is after and what would make that part of \
the clip look best and fit the rest of the movement. Do not rewrite the prompt. Answer only in these lines, in plain \
text, with no other text:
FIX: the user's fix, spelled right, in their own words.
SCENE: what the clip does now in the part the fix is about, in one or two plain sentences (how the movement starts, \
builds and ends, and what that part does now).
MEANING: what you will do to carry out the fix, in one or two plain sentences.
Then the plan: how you will do it, step by step in the order you will do it (1 to 5 steps), each:
STEP: what this step does, in one short plain sentence
CHANGE: where in the prompt (the section name or [Shot N]) | the words there now, quoted from the prompt | the new \
words, written out in full
(1 to 3 CHANGE lines under each STEP: carry the change through the whole movement - how it starts, how it builds \
with the rest of the body and how it ends - and the summary when the clip's action changes, so it is part of the \
scene and not one clause added somewhere.)
KEEP: what stays as it is, in one sentence.
QUESTION: only when two parts of the fix go against each other or against the prompt, or something important is \
unclear: one short question that names the choice, and which way you planned it meanwhile (else leave this line \
out). Never ask about what the fix or the prompt already says.
Make one plan, not options. Rules for the CHANGE lines: change only what the fix needs and keep the rest of the \
prompt's words. Where the prompt already says \
something the change goes against, quote those words and replace them - never add new words next to old ones that \
say the opposite. Write the new words as fully as the rest of the prompt: which body part moves, which way, how \
far, how fast and in time with what. Move the body part the user names itself: hands means the hands and forearms \
move, not only the fingers. Never add sounds, music or other sections the fix does not ask for.";

/// One place the fix changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixChange {
    /// The section or `[Shot N]`.
    pub place: String,
    /// What it says now.
    pub now: String,
    /// What it will say.
    pub will: String,
}

/// One way to carry out the fix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixOption {
    /// A short name ("Hands at the hips").
    pub title: String,
    /// What the viewer will see and how it differs from the other options.
    pub looks: String,
    pub changes: Vec<FixChange>,
}

/// Bonsai's plan for a fix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixPlan {
    /// The user's fix, spelled right.
    pub fix: String,
    /// What the clip does now where the fix is about.
    pub scene: String,
    /// What the user most likely wants and why it fits.
    pub understood: String,
    /// The plan: how the fix is carried out, step by step, each step with its changes (every step
    /// is made; `title` says what the step does).
    pub steps: Vec<FixOption>,
    /// The ways to carry it out, the most likely first (older plans).
    pub options: Vec<FixOption>,
    /// What would make the clip better along with the fix (`looks` says why).
    pub ideas: Vec<FixOption>,
    pub keep: String,
    pub question: String,
}

/// Generation settings of a plan: thinking off - the answer thinks it through in its own lines
/// (SCENE, MEANING, then the steps) - with room for a plan of 5 steps. With low thinking a plan
/// spent all 5,000 tokens thinking (170 s, the GPU at 89 °C) and gave no plan.
pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.4, max_tokens: 2500, ..GenParams::prompt_writer() }
}

/// The first request: the rules, the prompt and the fix.
pub fn first_messages(prompt: &str, fix: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage::system(SYSTEM),
        ChatMessage::user(format!("The prompt:\n{}\n\nMy fix: {}\n\nPlan the fix.", prompt.trim(), fix.trim())),
    ]
}

/// The next round: `history`, Bonsai's last answer, the option the user picked (as edited) and
/// what to change.
pub fn revise_messages(history: &[ChatMessage], answer: &str, picked: &str, change: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let change = match change.trim() {
        "" => "Give me 3 other options.".to_string(),
        c => c.to_string(),
    };
    out.push(ChatMessage::user(format!(
        "The option closest to what I want:\n{}\n\nWhat I want changed: {change}\nThink again and answer in the same \
         lines, with 3 options again (the first one is this option changed as I asked).",
        picked.trim()
    )));
    out
}

/// The next round when the user says in their own words what they mean.
pub fn reread_messages(history: &[ChatMessage], answer: &str, meaning: &str, change: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let mut text = format!(
        "None of these is what I mean. I mean: {}\nPlan the fix again for this, in the same lines: 3 options with \
         their own changes, the first one exactly what I mean (forget the changes above).",
        meaning.trim()
    );
    if !change.trim().is_empty() {
        text.push_str(&format!("\nAlso: {}", change.trim()));
    }
    out.push(ChatMessage::user(text));
    out
}

/// The plan in Bonsai's answer (`None` without an option that changes something).
pub fn parse(answer: &str) -> Option<FixPlan> {
    let mut plan = FixPlan::default();
    // The CHANGE lines belong to the last STEP, OPTION or IDEA.
    #[derive(PartialEq)]
    enum In {
        Steps,
        Options,
        Ideas,
    }
    let mut in_list = In::Steps;
    let named = |rest: &str| {
        let (title, looks) = rest.split_once('|').unwrap_or((rest, ""));
        FixOption {
            title: title.trim().trim_matches(['"', '*']).to_string(),
            looks: meaning(looks.trim()),
            changes: Vec::new(),
        }
    };
    for raw in crate::writer::after_think(answer).lines() {
        let line = raw.trim().trim_start_matches(['-', '*', '•', '#']).trim().replace("**", "");
        let Some((key, rest)) = line.split_once(':') else { continue };
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let key = key.trim().to_ascii_uppercase();
        match key.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("") {
            "FIX" => plan.fix = rest.to_string(),
            "SCENE" => plan.scene = rest.to_string(),
            "MEANING" | "UNDERSTOOD" => plan.understood = meaning(rest),
            "STEP" => {
                in_list = In::Steps;
                plan.steps.push(FixOption { title: rest.trim_matches(['"', '*']).to_string(), ..FixOption::default() });
            }
            "OPTION" => {
                in_list = In::Options;
                plan.options.push(named(rest));
            }
            "IDEA" | "SUGGESTION" => {
                in_list = In::Ideas;
                plan.ideas.push(named(rest));
            }
            "CHANGE" => {
                let c = change(rest);
                if c.will.is_empty() {
                    continue;
                }
                let list = match in_list {
                    In::Steps => &mut plan.steps,
                    In::Options => &mut plan.options,
                    In::Ideas => &mut plan.ideas,
                };
                if list.is_empty() {
                    list.push(FixOption { title: "The change".to_string(), ..FixOption::default() });
                }
                if let Some(option) = list.last_mut() {
                    option.changes.push(c);
                }
            }
            "KEEP" => plan.keep = rest.to_string(),
            "QUESTION" if !rest.eq_ignore_ascii_case("none") => plan.question = rest.to_string(),
            _ => {}
        }
    }
    for list in [&mut plan.steps, &mut plan.options, &mut plan.ideas] {
        list.retain(|o| !o.changes.is_empty());
        for o in list.iter_mut() {
            o.changes.truncate(5);
            if o.title.is_empty() {
                o.title = o.looks.split_whitespace().take(5).collect::<Vec<_>>().join(" ");
            }
        }
    }
    plan.steps.truncate(6);
    plan.options.truncate(4);
    plan.ideas.truncate(3);
    // A plan of steps (or options), or only a question to answer first.
    (!plan.steps.is_empty() || !plan.options.is_empty() || !plan.question.is_empty()).then_some(plan)
}

/// The next round of a plan: the user's answer to Bonsai's question, or what to change in the
/// plan; Bonsai goes on with the plan and asks again only when something still conflicts.
pub fn answer_messages(history: &[ChatMessage], answer: &str, reply: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let reply = match reply.trim() {
        "" => "Plan it again.".to_string(),
        r => r.to_string(),
    };
    out.push(ChatMessage::user(format!(
        "{reply}\nGo on with the plan with this, in the same lines: one plan in steps with all its changes. Ask a \
         QUESTION again only when something still goes against something else or is unclear."
    )));
    out
}

/// A description without a lead-in such as "The user might mean" (said as what happens).
fn meaning(text: &str) -> String {
    let lower = text.to_lowercase();
    for lead in ["the user might mean ", "the user may mean ", "the user might want ", "the user may want ", "maybe "] {
        if lower.starts_with(lead) {
            let rest = text[lead.len()..].trim_start_matches("that ").trim();
            let mut chars = rest.chars();
            return chars.next().map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect());
        }
    }
    text.to_string()
}

/// `where | now | will be` (two parts: where and what it will say).
fn change(rest: &str) -> FixChange {
    let parts: Vec<&str> = rest.split('|').map(|p| p.trim().trim_matches('"')).collect();
    let (place, now, will) = match parts.as_slice() {
        [will] => ("", "", *will),
        [place, will] => (*place, "", *will),
        [place, now, will, ..] => (*place, *now, *will),
        [] => ("", "", ""),
    };
    FixChange { place: place.to_string(), now: now.to_string(), will: will.to_string() }
}

/// An option as the user picked it, for the next round.
pub fn option_text(option: &FixOption, changes: &[FixChange]) -> String {
    let mut out = format!("{}: {}", option.title.trim(), option.looks.trim());
    for c in changes {
        out.push_str(&format!("\n- In {}: \"{}\" becomes: {}", c.place.trim(), c.now.trim(), c.will.trim()));
    }
    out
}

/// The fix as agreed: the user's words, the option picked and each change to make, so the
/// rewrite does that and leaves everything else (kept with the version, and the fix's text).
pub fn agreed_fix(fix: &str, picked: &str, changes: &[FixChange], keep: &str) -> String {
    let mut out = fix.trim().to_string();
    if !picked.trim().is_empty() {
        out.push_str(&format!("\nAs: {}", picked.trim()));
    }
    if !changes.is_empty() {
        out.push_str("\nMake exactly these changes:");
        for c in changes {
            let place = if c.place.trim().is_empty() { String::new() } else { format!("In {}: ", c.place.trim()) };
            let now =
                if c.now.trim().is_empty() { String::new() } else { format!("instead of \"{}\", ", c.now.trim()) };
            out.push_str(&format!("\n- {place}{now}{}", c.will.trim()));
        }
    }
    let keep = keep.trim().trim_end_matches('.');
    if !keep.is_empty() {
        out.push_str(&format!("\nKeep: {keep}."));
    }
    out.push_str("\nChange nothing else.");
    out
}

/// The agreed changes as the edit list of a focused fix (`writer::Focused::edits`): the prompt
/// is written again with these edits only, every other word kept.
pub fn edit_list(changes: &[FixChange], keep: &str) -> String {
    let mut lines: Vec<String> = changes
        .iter()
        .map(|c| {
            let place = if c.place.trim().is_empty() { String::new() } else { format!("In {}: ", c.place.trim()) };
            match c.now.trim() {
                "" => format!("- {place}{}", c.will.trim()),
                now => format!(
                    "- {place}replace \"{now}\" (and the words around it that say the same) with: {}",
                    c.will.trim()
                ),
            }
        })
        .collect();
    let keep = keep.trim().trim_end_matches('.');
    if !keep.is_empty() {
        lines.push(format!("- Keep as it is: {keep}."));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = "**UNDERSTOOD:** Her hands should move with the shake.
OPTION 1: Hands at her hips | Her hands stay low at her hips and shake side to side with her body - the smallest change.
- CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands held at hip height, shaking side to side \
with her torso
OPTION 2: Hands up at her chest | The user might mean her hands rise in front of her chest and pump up and down - \
the biggest change.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands rising in front of her chest, pumping up and \
down with each shake
CHANGE: summary | shaking her torso, hips, and hair | shaking her torso, hips, hair and hands
OPTION 3: Arms swinging wide | Her arms swing wide out to the sides in time with the shake.
KEEP: Her looks, the place and the camera.
QUESTION: none";

    #[test]
    fn options_come_with_their_own_changes() {
        let plan = parse(ANSWER).unwrap();
        assert_eq!(plan.understood, "Her hands should move with the shake.");
        // Option 3 has no change: it is left out.
        assert_eq!(plan.options.len(), 2);
        assert_eq!(plan.options[0].title, "Hands at her hips");
        assert_eq!(plan.options[0].changes.len(), 1);
        assert_eq!(
            plan.options[1].looks, "Her hands rise in front of her chest and pump up and down - the biggest change.",
            "the lead-in goes"
        );
        assert_eq!(plan.options[1].changes[1].place, "summary");
        assert_eq!(plan.keep, "Her looks, the place and the camera.");
        assert!(plan.question.is_empty());
        assert!(parse("I can not help with that.").is_none());
        // Changes without a STEP or OPTION line are one step of the plan.
        let bare = parse("UNDERSTOOD: x\nCHANGE: [Shot 3] | she smiles | she laughs").unwrap();
        assert_eq!(bare.steps[0].title, "The change");
        assert!(bare.options.is_empty());
    }

    #[test]
    fn a_plan_comes_in_steps_with_a_question_when_something_conflicts() {
        let answer = "FIX: she turns to the camera and keeps her back to it
MEANING: She turns toward the camera at the start, then back.
STEP: Turn her toward the camera at the start
CHANGE: [Shot 1] | she stands side-on | she turns from side-on to face the camera
STEP: Keep the summary in line
CHANGE: summary | standing side-on | turning to face the camera
KEEP: Her look and the place.
QUESTION: Turning to the camera and keeping her back to it go against each other: which first? Planned: the turn first.";
        let plan = parse(answer).unwrap();
        assert_eq!(plan.steps.len(), 2);
        assert_eq!(plan.steps[0].title, "Turn her toward the camera at the start");
        assert_eq!(plan.steps[1].changes[0].place, "summary");
        assert!(plan.options.is_empty());
        assert!(plan.question.starts_with("Turning to the camera"));
        // Only a question (nothing planned yet) is a plan too: it is answered first.
        let asks = parse("FIX: x\nQUESTION: Which shot do you mean?").unwrap();
        assert!(asks.steps.is_empty() && asks.question == "Which shot do you mean?");
        // The answer goes on with the plan.
        let next = answer_messages(&first_messages("PROMPT", "x"), answer, "the turn first");
        let last = &next[next.len() - 1].content;
        assert!(last.starts_with("the turn first\nGo on with the plan"), "{last}");
        assert_eq!(next[next.len() - 2].content, answer);
    }

    #[test]
    fn the_scene_reading_and_ideas_are_read() {
        let answer = "FIX: make her hands move with the shake
SCENE: She stands and shakes her torso, hips and hair harder and harder, then stops in a lean; her arms only hang.
MEANING: The hands should join the shake, so the whole body moves as one.
OPTION: Hands at her hips | Small side-to-side shakes at hip height.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands at hip height shaking side to side
IDEA: Hands stop with her | The freeze at the end reads stronger when her hands stop too.
CHANGE: [Shot 1] | her body freezing in a slight lean to the left | her body and hands freezing in a slight lean
KEEP: The rest.";
        let plan = parse(answer).unwrap();
        assert_eq!(plan.fix, "make her hands move with the shake");
        assert!(plan.scene.starts_with("She stands and shakes"));
        assert_eq!(plan.understood, "The hands should join the shake, so the whole body moves as one.");
        assert_eq!(plan.options.len(), 1);
        assert_eq!(plan.ideas.len(), 1);
        assert_eq!(plan.ideas[0].title, "Hands stop with her");
        assert_eq!(plan.ideas[0].changes[0].place, "[Shot 1]");
        assert_eq!(plan.options[0].changes.len(), 1, "the idea's change is not the option's");
    }

    #[test]
    fn the_agreed_fix_says_what_to_change_and_nothing_else() {
        let changes = vec![FixChange { place: "[Shot 3]".into(), now: "she smiles".into(), will: "she laughs".into() }];
        let text = agreed_fix("make her laugh", "Laugh at the end", &changes, "Everything else.");
        assert_eq!(
            text,
            "make her laugh\nAs: Laugh at the end\nMake exactly these changes:\n- In [Shot 3]: instead of \
             \"she smiles\", she laughs\nKeep: Everything else.\nChange nothing else."
        );
    }

    #[test]
    fn the_edit_list_names_each_place() {
        let changes = vec![FixChange {
            place: "[Shot 1]".into(),
            now: "her arms swinging loosely at her sides".into(),
            will: "her hands shaking in rhythm with her torso".into(),
        }];
        assert_eq!(
            edit_list(&changes, "Everything else"),
            "- In [Shot 1]: replace \"her arms swinging loosely at her sides\" (and the words around it that say the \
             same) with: her hands shaking in rhythm with her torso\n- Keep as it is: Everything else."
        );
    }

    #[test]
    fn a_new_round_carries_the_conversation() {
        let first = first_messages("PROMPT", "make her laugh");
        let next = revise_messages(&first, "UNDERSTOOD: x", "Laugh at the end: ...", "only in shot 3");
        assert_eq!(next.len(), 4);
        assert!(next[3].content.contains("What I want changed: only in shot 3"));
        let mine = reread_messages(&first, "UNDERSTOOD: x", "Her hands rise to her chest.", "");
        assert!(mine[3].content.contains("I mean: Her hands rise to her chest."));
        assert!(mine[3].content.contains("forget the changes above"));
    }
}
