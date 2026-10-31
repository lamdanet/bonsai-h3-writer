//! Planning a fix before the prompt is changed: Bonsai says what it understood of the user's fix
//! (which may be short, vague or say the thing the wrong way), lists each place it would change
//! with what it says now and what it will say, what stays, other ways to read the fix and maybe a
//! question. The user ticks, edits or asks for another round; the agreed plan then goes with the
//! fix ([`FixPlan::agreed_fix`]), so the rewrite does what was agreed and nothing else.
//!
//! - [`first_messages`]: the prompt and the fix, with [`SYSTEM`], which asks for fixed lines:
//!   `UNDERSTOOD:`, `CHANGE: where | now | will be` (one per place), `KEEP:`, up to two `OTHER:`
//!   and an optional `QUESTION:`.
//! - [`parse`]: those lines into a [`FixPlan`] (lenient: list marks, bold, missing parts).
//! - [`revise_messages`]: the conversation so far plus what the user agreed to and wants changed;
//!   [`reread_messages`] when the user picked another meaning (the changes are planned anew).

use crate::gen::{ChatMessage, GenParams, ThinkingMode};

/// The fix planner's rules.
pub const SYSTEM: &str = "You help fix a prompt for the MiniMax H3 video model. You get the prompt and the user's \
fix. The fix may be short, vague or say the thing the wrong way: work out what the user wants for the clip. Do not \
rewrite the prompt. Answer only in these lines, in plain text, with no other text:
UNDERSTOOD: the most likely meaning, as what happens in the clip, in one concrete sentence.
CHANGE: where in the prompt (the section name or [Shot N]) | the words it says now, quoted from the prompt | the \
new words, written out in full
(one CHANGE line per place, 1 to 6 lines; change only what the fix needs, keep the rest of the prompt's words. \
Where the prompt already says something the fix goes against, that is the place: quote those words and replace \
them - never add new words next to old ones that say the opposite. Write the new words as fully as the rest of \
the prompt, one to three sentences: which body part moves, which way, how far, how fast and in time with what; a \
short fix is worked out, not copied. Move the body part the user names itself: hands means the hands and forearms \
move, not only the fingers. Touch the summary only when the clip's action changes, and never add sounds, music or \
other sections the fix does not ask for)
KEEP: what stays as it is, in one sentence.
OTHER: another meaning, written like UNDERSTOOD as what happens in the clip (\"Her hands rise to her chest and \
...\", never \"The user might mean ...\")
(always 2 or 3 OTHER lines, each clearly different from UNDERSTOOD and from each other: a different body part, \
size, speed, direction or moment in the clip)
QUESTION: one short question when something is unclear (leave this line out when nothing is).";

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

/// Bonsai's plan for a fix.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FixPlan {
    pub understood: String,
    pub changes: Vec<FixChange>,
    pub keep: String,
    /// Other ways to read the fix.
    pub others: Vec<String>,
    pub question: String,
}

/// Generation settings of a plan: thinking off, a little room, not too free.
pub fn params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.3, max_tokens: 900, ..GenParams::prompt_writer() }
}

/// The first request: the rules, the prompt and the fix.
pub fn first_messages(prompt: &str, fix: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage::system(SYSTEM),
        ChatMessage::user(format!("The prompt:\n{}\n\nMy fix: {}\n\nPlan the fix.", prompt.trim(), fix.trim())),
    ]
}

/// The next round: `history`, Bonsai's last answer, what the user agreed to so far and what to
/// change (an answer to the question, another reading, a place to leave alone ...).
pub fn revise_messages(history: &[ChatMessage], answer: &str, agreed: &str, change: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let change = match change.trim() {
        "" => "Check the plan again.".to_string(),
        c => c.to_string(),
    };
    out.push(ChatMessage::user(format!(
        "What I agree with so far:\n{}\n\nWhat I want changed: {change}\nThink again and answer in the same lines, \
         with 2 or 3 OTHER meanings again.",
        agreed.trim()
    )));
    out
}

/// The next round when the user picked another meaning than the one the changes were planned for:
/// only the meaning goes back (not the old changes), and the changes are planned for it.
pub fn reread_messages(history: &[ChatMessage], answer: &str, meaning: &str, change: &str) -> Vec<ChatMessage> {
    let mut out = history.to_vec();
    out.push(ChatMessage::assistant(answer.trim()));
    let mut text = format!(
        "That is not what I mean. I mean: {}\nPlan the fix again for this meaning: UNDERSTOOD says it, the CHANGE \
         lines make it happen (forget the changes above), then KEEP and 2 or 3 OTHER meanings.",
        meaning.trim()
    );
    if !change.trim().is_empty() {
        text.push_str(&format!("\nAlso: {}", change.trim()));
    }
    out.push(ChatMessage::user(text));
    out
}

/// A meaning without a lead-in such as "The user might mean" (said as what happens in the clip).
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

/// The plan in Bonsai's answer (`None` without an UNDERSTOOD or CHANGE line).
pub fn parse(answer: &str) -> Option<FixPlan> {
    let mut plan = FixPlan::default();
    for raw in crate::writer::after_think(answer).lines() {
        let line = raw.trim().trim_start_matches(['-', '*', '•', '#']).trim().replace("**", "");
        let Some((key, rest)) = line.split_once(':') else { continue };
        let rest = rest.trim();
        if rest.is_empty() {
            continue;
        }
        let key = key.trim().to_ascii_uppercase();
        match key.split(|c: char| !c.is_ascii_alphabetic()).next().unwrap_or("") {
            "UNDERSTOOD" => plan.understood = rest.to_string(),
            "CHANGE" => plan.changes.push(change(rest)),
            "KEEP" => plan.keep = rest.to_string(),
            "OTHER" if !rest.eq_ignore_ascii_case("none") => plan.others.push(meaning(rest)),
            "QUESTION" if !rest.eq_ignore_ascii_case("none") => plan.question = rest.to_string(),
            _ => {}
        }
    }
    plan.changes.retain(|c| !c.will.is_empty());
    plan.changes.truncate(8);
    plan.others.truncate(3);
    (!plan.understood.is_empty() || !plan.changes.is_empty()).then_some(plan)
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

/// The fix as agreed: the user's words, what it means and each change to make, so the rewrite
/// does that and leaves everything else. `reading`: what the fix means (Bonsai's or another one).
pub fn agreed_fix(fix: &str, reading: &str, changes: &[FixChange], keep: &str) -> String {
    let mut out = fix.trim().to_string();
    if !reading.trim().is_empty() {
        out.push_str(&format!("\nMeaning: {}", reading.trim()));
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

    #[test]
    fn a_plan_is_read_from_its_lines() {
        let answer = "**UNDERSTOOD:** She should laugh at the end instead of smiling.
- CHANGE: [Shot 3] | she smiles softly | she laughs, head tipped back
CHANGE: summary | ends with a smile | ends with her laughing
KEEP: Her looks, the camera and the other shots.
OTHER: She laughs through the whole clip.
OTHER: none
QUESTION: none";
        let plan = parse(answer).unwrap();
        assert_eq!(plan.understood, "She should laugh at the end instead of smiling.");
        assert_eq!(plan.changes.len(), 2);
        assert_eq!(
            plan.changes[0],
            FixChange {
                place: "[Shot 3]".into(),
                now: "she smiles softly".into(),
                will: "she laughs, head tipped back".into()
            }
        );
        assert_eq!(plan.keep, "Her looks, the camera and the other shots.");
        assert_eq!(plan.others, vec!["She laughs through the whole clip.".to_string()]);
        assert!(plan.question.is_empty());
        assert!(parse("I can not help with that.").is_none());
    }

    #[test]
    fn the_agreed_fix_says_what_to_change_and_nothing_else() {
        let changes = vec![FixChange { place: "[Shot 3]".into(), now: "she smiles".into(), will: "she laughs".into() }];
        let text = agreed_fix("make her laugh", "She laughs at the end.", &changes, "Everything else.");
        assert_eq!(
            text,
            "make her laugh\nMeaning: She laughs at the end.\nMake exactly these changes:\n- In [Shot 3]: instead of \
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
        let next = revise_messages(&first, "UNDERSTOOD: x", "Meaning: x", "only in shot 3");
        assert_eq!(next.len(), 4);
        assert!(next[3].content.contains("What I want changed: only in shot 3"));
        // Another meaning picked: only the meaning goes back, the old changes are forgotten.
        let other = reread_messages(&first, "UNDERSTOOD: x\nCHANGE: a | b | c", "Her hands rise to her chest.", "");
        assert!(other[3].content.contains("I mean: Her hands rise to her chest."));
        assert!(other[3].content.contains("forget the changes above"));
    }

    #[test]
    fn other_meanings_lose_their_lead_in() {
        let plan = parse(
            "UNDERSTOOD: Her hands shake with her body.\nCHANGE: [Shot 1] | a | b\nOTHER: The user might mean her \
             hands should be raised.\nOTHER: Her hands clap.\nOTHER: Her hands wave.\nOTHER: Too many.",
        )
        .unwrap();
        assert_eq!(plan.others, vec!["Her hands should be raised.", "Her hands clap.", "Her hands wave."]);
    }
}
