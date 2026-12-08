//! LoRA trigger words from text, and the triggers that fit a shot.
//!
//! - [`from_description`]: trigger phrases found in a pasted LoRA description (a Civitai page, a
//!   README, a long trigger the user pasted whole): `Trigger words: ...` lines and the short lines
//!   under a `Trigger Words` heading, quoted phrases, template sentences with a placeholder
//!   ("The woman <insert action here>, causing her breasts to jiggle side to side/bounce up and
//!   down" gives "causing her breasts to jiggle side to side" and "causing her breasts to bounce up
//!   and down") and `a/b` choices ([`expand_slashes`]).
//! - [`ask_messages`] / [`parse_answer`]: the same with Bonsai, for descriptions the rules miss;
//!   only phrases whose words are in the description are kept.
//! - [`usable`]: triggers a prompt can hold word for word (no `<action>` placeholder, no `a/b`
//!   choice, not a whole paragraph).
//! - [`fit`]: how well a trigger fits a movement; [`shot_plan`]: one trigger per shot, the one that
//!   fits its movement best, every LoRA at least once; [`chosen`]: the triggers of a LoRA for a
//!   prompt without shots (one-word keywords, and the phrase that fits the action best). A LoRA
//!   with many triggers then puts only the fitting ones into the prompt.

use std::sync::OnceLock;

use regex::Regex;

use crate::gen::{ChatMessage, GenParams};
use crate::lora::{clean_trigger, Lora};

/// What each earlier shot with the same trigger takes off its fit ([`shot_plan`]): six swaying
/// shots all got the same phrase without it.
const REPEAT_COST: f32 = 0.35;
/// Longest phrase (in words) taken as a trigger: longer ones are example prompts.
const MAX_TRIGGER_WORDS: usize = 16;
/// At most this many phrases come out of one `a/b/c` expansion.
const MAX_EXPANSIONS: usize = 8;

// ---------------------------------------------------------------------------------------------
// Triggers in a description
// ---------------------------------------------------------------------------------------------

/// The trigger phrases in `text`, each once, in the order found.
pub fn from_description(text: &str) -> Vec<String> {
    let text = normalize_quotes(text);
    let mut out: Vec<String> = Vec::new();
    let add = |phrase: &str, out: &mut Vec<String>| {
        for p in expand_slashes(phrase) {
            let p = tidy_phrase(&p);
            if is_phrase(&p) && !out.iter().any(|o| o.eq_ignore_ascii_case(&p)) {
                out.push(p);
            }
        }
    };

    // "Trigger words: a, b" lines, and the short lines under a "Trigger Words" heading.
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some(rest) = trigger_label(line) {
            if rest.is_empty() {
                let mut j = i + 1;
                while j < lines.len() {
                    let next = lines[j].trim();
                    if next.is_empty() && j > i + 1 {
                        break;
                    }
                    if next.ends_with(':') || next.split_whitespace().count() > MAX_TRIGGER_WORDS {
                        break;
                    }
                    for piece in split_list(next) {
                        add(&piece, &mut out);
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
            for piece in split_list(rest) {
                add(&piece, &mut out);
            }
        }
        i += 1;
    }

    // Template sentences: the words after the placeholder are the trigger.
    for sentence in sentences(&text) {
        if let Some(after) = after_placeholder(&sentence) {
            add(&after, &mut out);
        }
    }

    // Quoted phrases (not whole example prompts).
    if let Some(re) = quoted_re() {
        for caps in re.captures_iter(&text) {
            let quoted = caps[1].trim();
            match after_placeholder(quoted) {
                Some(after) => add(&after, &mut out),
                None if !quoted.contains(['<', '[', '{']) => add(quoted, &mut out),
                None => {}
            }
        }
    }
    out
}

/// `text` with typographic quotes made plain.
fn normalize_quotes(text: &str) -> String {
    text.replace(['“', '”', '„'], "\"").replace(['‘', '’'], "'")
}

/// The rest of a `Trigger words: ...` / `Activation text - ...` / `Trained words` line (empty when
/// the line is only the label, a heading for the lines below).
fn trigger_label(line: &str) -> Option<&str> {
    let caps = label_re()?.captures(line)?;
    Some(caps.name("rest").map_or("", |m| m.as_str()).trim())
}

fn label_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)^[#*\-•\s]*(?:trigger(?:\s*(?:words?|phrases?|prompts?))?|activation\s*(?:text|words?|phrases?)|trained\s*words?|keywords?|prompt\s+with)\s*(?:\(s\))?\s*(?:[:\-–=]\s*(?P<rest>.*)|$)",
        )
        .ok()
    })
    .as_ref()
}

fn quoted_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#""([^"\n]{3,300})""#).ok()).as_ref()
}

/// A trigger list split into phrases: always at `;`, `|` and quotes; at commas only when every
/// piece is a phrase of 2+ words or a one-word KEYWORD ("breasts bounce, shake, jiggle and sway"
/// is one trigger, "BBWBOUNCE, bouncing breasts" two).
fn split_list(text: &str) -> Vec<String> {
    let text = text.trim();
    if text.contains('"') {
        if let Some(re) = quoted_re() {
            let quoted: Vec<String> = re.captures_iter(text).map(|c| c[1].to_string()).collect();
            if !quoted.is_empty() {
                return quoted;
            }
        }
    }
    let mut out = Vec::new();
    for part in text.split([';', '|']) {
        let pieces: Vec<&str> = part.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
        let listy = pieces.len() > 1 && pieces.iter().all(|p| p.split_whitespace().count() >= 2 || is_keyword(p));
        if listy {
            out.extend(pieces.iter().map(|p| p.to_string()));
        } else if !part.trim().is_empty() {
            out.push(part.trim().to_string());
        }
    }
    out
}

/// One word that reads as a made-up trigger: capitals, digits or `_` ("BBWBOUNCE", "sl0p_bounce").
fn is_keyword(word: &str) -> bool {
    let w = word.trim();
    !w.contains(char::is_whitespace)
        && w.chars().count() >= 3
        && w.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        && (w.chars().filter(|c| c.is_uppercase()).count() >= 3
            || w.contains('_')
            || w.chars().any(|c| c.is_ascii_digit()))
}

/// Sentences of a text: split at `.`, `!`, `?` (also without a space after them, "breasts.The")
/// and at line breaks.
fn sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut current = String::new();
        let chars: Vec<char> = line.chars().collect();
        for (i, c) in chars.iter().enumerate() {
            current.push(*c);
            let next = chars.get(i + 1).copied();
            let ends = matches!(c, '.' | '!' | '?')
                && next.is_none_or(|n| n.is_whitespace() || n.is_uppercase() || n == '"')
                && !current.trim_end_matches('.').ends_with(|ch: char| ch.is_ascii_digit());
            if ends {
                out.push(std::mem::take(&mut current).trim().to_string());
            }
        }
        if !current.trim().is_empty() {
            out.push(current.trim().to_string());
        }
    }
    out
}

/// The words after a `<action>` / `[action]` / `{action}` placeholder of a template sentence, without
/// the comma before them ("The woman <insert action here>, causing her breasts to bounce" ->
/// "causing her breasts to bounce"); `None` without a placeholder or with nothing after it.
fn after_placeholder(sentence: &str) -> Option<String> {
    let re = placeholder_re()?;
    let last = re.find_iter(sentence).last()?;
    let after = sentence[last.end()..].trim().trim_start_matches([',', ';', ':', '-']).trim();
    // A quoted template ends at its closing quote ("... side to side' for sways").
    let end = [after.find('"'), after.find("' "), after.strip_suffix('\'').map(str::len)].into_iter().flatten().min();
    let after = end.map_or(after, |e| &after[..e]);
    let after = after.trim_end_matches(['.', '!']).trim();
    (after.split_whitespace().count() >= 2).then(|| after.to_string())
}

fn placeholder_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"<[^<>\n]{1,40}>|\[[^\[\]\n]{1,40}\]|\{[^{}\n]{1,40}\}").ok()).as_ref()
}

/// `a/b` choices written out: a one-word choice in the middle ("grabs/squeezes her breasts") gives
/// one phrase per word; the last choice of a phrase that runs to its end replaces as many words
/// before the `/` as it has ("causing her breasts to jiggle side to side/bounce up and down" ->
/// "... to jiggle side to side" and "... to bounce up and down"). URLs are left alone.
pub fn expand_slashes(phrase: &str) -> Vec<String> {
    let words: Vec<&str> = phrase.split_whitespace().collect();
    let Some(at) = words.iter().rposition(|w| w.contains('/') && !w.contains("://") && !w.starts_with("http")) else {
        return vec![phrase.trim().to_string()];
    };
    let token = words[at];
    let choices: Vec<&str> = token.split('/').filter(|c| !c.is_empty()).collect();
    if choices.len() < 2 {
        return vec![words.iter().map(|w| w.replace('/', "")).collect::<Vec<_>>().join(" ")];
    }
    let before = &words[..at];
    let after = &words[at + 1..];
    let mut outs: Vec<String> = Vec::new();
    // The last choice runs to the end: it may stand for as many words before the slash.
    let span = 1 + after.len();
    let runs_to_end = !after.is_empty() && choices.len() == 2 && span < before.len() + 1;
    if runs_to_end {
        let left: Vec<&str> = before.iter().copied().chain(std::iter::once(choices[0])).collect();
        let keep = left.len() - span.min(left.len() - 1);
        let right: Vec<&str> =
            left[..keep].iter().copied().chain(std::iter::once(choices[1])).chain(after.iter().copied()).collect();
        outs.push(left.join(" "));
        outs.push(right.join(" "));
    } else {
        for choice in &choices {
            let words: Vec<&str> =
                before.iter().copied().chain(std::iter::once(*choice)).chain(after.iter().copied()).collect();
            outs.push(words.join(" "));
        }
    }
    let mut all: Vec<String> = Vec::new();
    for out in outs {
        for p in expand_slashes(&out) {
            if !all.contains(&p) && all.len() < MAX_EXPANSIONS {
                all.push(p);
            }
        }
    }
    all
}

/// A found phrase tidied: outer quotes, brackets and list marks off, spaces collapsed, closing
/// punctuation dropped.
fn tidy_phrase(text: &str) -> String {
    let t = text.trim().trim_start_matches(['-', '*', '•', '#']).trim();
    let t = t.trim_matches(['"', '\'', '`', '(', ')']).trim();
    clean_trigger(t)
}

/// Worth offering as a trigger: some letters, at most [`MAX_TRIGGER_WORDS`] words, no placeholder,
/// not a link.
fn is_phrase(text: &str) -> bool {
    let words = text.split_whitespace().count();
    (1..=MAX_TRIGGER_WORDS).contains(&words)
        && text.chars().filter(|c| c.is_alphabetic()).count() >= 3
        && !text.contains(['<', '>', '[', ']', '{', '}'])
        && !text.contains("://")
        && (words >= 2 || is_keyword(text) || text.chars().count() >= 4)
}

/// A trigger a prompt can hold word for word: no placeholder, no `a/b` choice left, not a whole
/// paragraph.
pub fn usable(trigger: &str) -> bool {
    let t = trigger.trim();
    !t.is_empty()
        && !t.contains(['<', '>', '/', '[', ']', '{', '}'])
        && t.split_whitespace().count() <= MAX_TRIGGER_WORDS
}

/// The triggers of `lora` that are not [`usable`], e.g. a pasted template sentence.
pub fn unusable(lora: &Lora) -> Vec<String> {
    lora.clean_triggers().into_iter().filter(|t| !usable(t)).collect()
}

// ---------------------------------------------------------------------------------------------
// Asking Bonsai
// ---------------------------------------------------------------------------------------------

const ASK_SYSTEM: &str = "You read the description of a LoRA for the MiniMax H3 video model and find its trigger \
phrases: the exact words a video prompt must contain for the LoRA to work.
Answer only with lines in this form, nothing else:
TRIGGER: <one phrase>
HINT: <one sentence: which phrase suits which kind of movement>
Rules:
- Copy each phrase word for word from the description. Never invent one.
- Write each choice of a phrase like \"side to side/up and down\" as its own phrase.
- Leave out placeholders like <insert action here> and the words before them.
- One TRIGGER line per phrase, at most 8; one HINT line.
- If the description names no trigger words, answer only: NONE";

/// Most new tokens of [`ask_params`]: High thinking reasons for thousands of tokens before the
/// few TRIGGER lines.
pub const ASK_MAX_TOKENS: u32 = 8_000;

/// Settings of [`ask_messages`]: High thinking (the user asked for it: a description says which
/// phrase is for what in many ways, and reading it right matters more than speed), temperature
/// 0.2, room for the thinking.
pub fn ask_params() -> GenParams {
    GenParams {
        thinking: crate::gen::DEFAULT_THINKING,
        temperature: 0.2,
        max_tokens: ASK_MAX_TOKENS,
        ..GenParams::default()
    }
}

/// Why an answer to [`ask_messages`] has nothing to read: the thinking used every token.
pub fn ran_out(content: &str, finish_reason: &str) -> bool {
    content.trim().is_empty() && finish_reason == "length"
}

/// The messages that ask Bonsai for the triggers of a LoRA from its description.
pub fn ask_messages(name: &str, description: &str) -> Vec<ChatMessage> {
    let name = name.trim();
    let about = if name.is_empty() { String::new() } else { format!("LoRA: {name}\n") };
    vec![ChatMessage::system(ASK_SYSTEM), ChatMessage::user(format!("{about}Description:\n{}", description.trim()))]
}

/// [`ask_messages`] as one message to paste into a chat: the instructions, then the LoRA and its
/// description (the answer goes through [`parse_answer`]).
pub fn ask_text(name: &str, description: &str) -> String {
    let name = name.trim();
    let about = if name.is_empty() { String::new() } else { format!("LoRA: {name}\n") };
    format!("{ASK_SYSTEM}\n\n{about}Description:\n{}\n", description.trim())
}

/// Bonsai's answer to [`ask_messages`]: the triggers (only phrases whose words are all in
/// `description`, so nothing made up gets in) and the hint.
pub fn parse_answer(answer: &str, description: &str) -> (Vec<String>, String) {
    let source = word_set(&normalize_quotes(description));
    let mut triggers: Vec<String> = Vec::new();
    let mut hint = String::new();
    for line in answer.lines() {
        let line = line.trim().trim_start_matches(['-', '*', '•']).trim();
        let upper = line.to_ascii_uppercase();
        if let Some(rest) = upper.strip_prefix("TRIGGER").map(|_| &line["TRIGGER".len()..]) {
            let phrase = rest.trim_start_matches(['S', 's']).trim_start_matches([':', ' ']).trim();
            for p in expand_slashes(phrase) {
                let p = tidy_phrase(&p);
                let known = word_set(&p).iter().all(|w| source.contains(w));
                if is_phrase(&p) && usable(&p) && known && !triggers.iter().any(|t| t.eq_ignore_ascii_case(&p)) {
                    triggers.push(p);
                }
            }
        } else if upper.starts_with("HINT") {
            hint = line["HINT".len()..].trim_start_matches([':', ' ']).trim().replace('"', "'");
        }
    }
    (triggers, hint)
}

/// Lower-case words of a text (letters and digits).
fn word_set(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '\'')
        .filter(|w| !w.is_empty())
        .map(|w| w.trim_matches('\'').to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Which trigger fits a movement
// ---------------------------------------------------------------------------------------------

/// Kinds of movement and the word starts that name them (a trigger and a shot that share a kind
/// fit; "jiggle side to side" suits a sway, "bounce up and down" a step).
const MOVES: &[(&str, &[&str])] = &[
    (
        "sideways",
        &[
            "sway", "swing", "sideways", "turn", "twist", "rotat", "spin", "rock", "wiggl", "shimm", "shak", "pivot",
            "circl", "swivel", "sashay",
        ],
    ),
    (
        "up-down",
        &[
            "bounc",
            "jump",
            "hop",
            "step",
            "walk",
            "run",
            "squat",
            "bob",
            "rais",
            "lift",
            "rise",
            "rising",
            "bend",
            "dip",
            "drop",
            "stomp",
            "march",
            "skip",
            "leap",
            "lower",
            "crouch",
            "climb",
            "stood",
            "kneeling down",
        ],
    ),
    (
        "hands",
        &[
            "grab", "squeez", "hold", "cup", "press", "touch", "slap", "pinch", "rub", "caress", "fondl", "strok",
            "massag",
        ],
    ),
    ("hips", &["twerk", "hip", "butt", "rear", "arch", "thrust", "grind"]),
];

/// Words that say nothing about the movement.
const PLAIN: &[&str] = &[
    "a", "an", "the", "her", "his", "she", "he", "woman", "man", "girl", "and", "or", "to", "of", "with", "while",
    "as", "causing", "in", "on", "at", "is", "are", "be", "it", "its", "their", "they", "breast", "breasts", "chest",
    "body", "side", "sides", "up", "down", "into", "from", "over",
];

/// Phrases of a kind of movement that its single words miss ("side" alone is "at her sides").
const MOVE_PHRASES: &[(usize, &str)] =
    &[(0, "side to side"), (0, "from side"), (0, "left and right"), (1, "up and down"), (1, "rises and falls")];

/// The kinds of movement `text` names, with how many words of each.
fn moves_of(text: &str) -> Vec<(usize, usize)> {
    let words = word_set(text);
    let lower = text.to_lowercase();
    let mut out = Vec::new();
    for (k, (_, starts)) in MOVES.iter().enumerate() {
        let phrases: usize =
            MOVE_PHRASES.iter().filter(|(pk, _)| *pk == k).map(|(_, p)| lower.matches(p).count()).sum();
        let n = phrases
            + words
                .iter()
                .filter(|w| starts.iter().any(|s| if s.len() <= 3 { w.as_str() == *s } else { w.starts_with(s) }))
                .count();
        if n > 0 {
            out.push((k, n));
        }
    }
    out
}

/// How well `trigger` fits a movement described in `text` (0 = no sign either way): the share of
/// the text's movement words that are of the trigger's kinds (averaged over those kinds, so a
/// trigger that names every kind is no better everywhere; 3 = all of them), and shared content
/// words. A shot that sways and also raises its arms fits a sway phrase and a bounce phrase alike.
pub fn fit(trigger: &str, text: &str) -> f32 {
    let own = moves_of(trigger);
    let there = moves_of(text);
    let total: usize = there.iter().map(|(_, n)| n).sum();
    let mut score = 0.0;
    if !own.is_empty() && total > 0 {
        let share: f32 = own
            .iter()
            .map(|(k, _)| there.iter().find(|(t, _)| t == k).map_or(0.0, |(_, n)| *n as f32 / total as f32))
            .sum();
        score += 3.0 * share / own.len() as f32;
    }
    let text_words = word_set(text);
    let shared = word_set(trigger)
        .into_iter()
        .filter(|w| w.len() > 3 && !PLAIN.contains(&w.as_str()))
        .filter(|w| text_words.iter().any(|t| t.get(..4) == w.get(..4)))
        .count();
    score + 0.5 * shared as f32
}

/// The usable triggers of each LoRA (index, trigger).
fn candidates(loras: &[Lora]) -> Vec<(usize, String)> {
    loras
        .iter()
        .enumerate()
        .flat_map(|(i, l)| l.clean_triggers().into_iter().filter(|t| usable(t)).map(move |t| (i, t)))
        .collect()
}

/// One trigger per shot (`shots`: what happens in each): the one that fits the shot's movement
/// best, less [`REPEAT_COST`] for each shot it already has (so a phrase that fits nearly as well
/// gets a turn, and without any sign they take turns), then every LoRA gets at least one shot when
/// there are enough shots. `None` for every shot without usable triggers.
pub fn shot_plan(loras: &[Lora], shots: &[&str]) -> Vec<Option<String>> {
    let cands = candidates(loras);
    if cands.is_empty() {
        return vec![None; shots.len()];
    }
    let mut uses = vec![0usize; cands.len()];
    let mut plan: Vec<usize> = Vec::with_capacity(shots.len());
    for shot in shots {
        let score = |c: usize, uses: &[usize]| fit(&cands[c].1, shot) - REPEAT_COST * uses[c] as f32;
        let best = (0..cands.len())
            .max_by(|&a, &b| score(a, &uses).total_cmp(&score(b, &uses)).then(uses[b].cmp(&uses[a])).then(b.cmp(&a)))
            .unwrap_or(0);
        uses[best] += 1;
        plan.push(best);
    }
    // Every LoRA at least once: it takes the shot it fits best among those whose LoRA has more.
    let loras_used = |plan: &[usize], lora: usize| plan.iter().filter(|&&c| cands[c].0 == lora).count();
    for lora in 0..loras.len() {
        let own: Vec<usize> = (0..cands.len()).filter(|&c| cands[c].0 == lora).collect();
        if own.is_empty() || loras_used(&plan, lora) > 0 {
            continue;
        }
        let mut best: Option<(usize, usize, f32)> = None;
        for (s, shot) in shots.iter().enumerate() {
            if loras_used(&plan, cands[plan[s]].0) < 2 {
                continue;
            }
            for &c in &own {
                let f = fit(&cands[c].1, shot);
                if best.is_none_or(|(_, _, bf)| f > bf) {
                    best = Some((s, c, f));
                }
            }
        }
        if let Some((s, c, _)) = best {
            plan[s] = c;
        }
    }
    plan.into_iter().map(|c| Some(cands[c].1.clone())).collect()
}

/// The triggers of `lora` for a prompt without shots: every one-word keyword, and of the phrases
/// the one that fits `action` best (the first one when nothing fits better).
pub fn chosen(lora: &Lora, action: &str) -> Vec<String> {
    let usable: Vec<String> = lora.clean_triggers().into_iter().filter(|t| usable(t)).collect();
    let (keywords, phrases): (Vec<String>, Vec<String>) =
        usable.into_iter().partition(|t| !t.contains(char::is_whitespace));
    let mut out = keywords;
    let best = phrases
        .iter()
        .enumerate()
        .max_by(|(ia, a), (ib, b)| fit(a, action).total_cmp(&fit(b, action)).then(ib.cmp(ia)))
        .map(|(_, p)| p.clone());
    out.extend(best);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::ThinkingMode;

    fn lora(name: &str, triggers: &[&str]) -> Lora {
        Lora::new(name, triggers.iter().map(|t| t.to_string()).collect(), "")
    }

    #[test]
    fn a_template_sentence_gives_its_phrases() {
        let pasted = "The woman <insert action here>, causing her breasts to jiggle side to side/bounce up and down. \
                      The woman slaps her breasts.The woman grabs/squeezes her breasts together with her hands/upper arms";
        let found = from_description(pasted);
        assert_eq!(
            found,
            vec!["causing her breasts to jiggle side to side", "causing her breasts to bounce up and down"]
        );
    }

    #[test]
    fn slash_choices_are_written_out() {
        assert_eq!(
            expand_slashes("The woman grabs/squeezes her breasts"),
            vec!["The woman grabs her breasts", "The woman squeezes her breasts"]
        );
        assert_eq!(
            expand_slashes("causing her breasts to jiggle side to side/bounce up and down"),
            vec!["causing her breasts to jiggle side to side", "causing her breasts to bounce up and down"]
        );
        assert_eq!(expand_slashes("see https://civitai.com/models/1"), vec!["see https://civitai.com/models/1"]);
    }

    #[test]
    fn trigger_lines_and_headings_are_read() {
        let page =
            "Massive physics LoRA for H3.\n\nTrigger Words\nBBWBOUNCE\nbreasts bounce, shake, jiggle and sway\n\n\
                    Use strength 0.8.";
        assert_eq!(from_description(page), vec!["BBWBOUNCE", "breasts bounce, shake, jiggle and sway"]);
        let line = "Trigger words: \"her hips sway\"; \"she twerks\"";
        assert_eq!(from_description(line), vec!["her hips sway", "she twerks"]);
        assert_eq!(
            from_description("activation text: BBWBOUNCE, bouncing breasts"),
            vec!["BBWBOUNCE", "bouncing breasts"]
        );
        // A comma list inside one phrase stays one trigger.
        assert_eq!(
            from_description("Trigger: breasts bounce, shake, jiggle and sway"),
            vec!["breasts bounce, shake, jiggle and sway"]
        );
    }

    #[test]
    fn quoted_phrases_but_not_example_prompts() {
        let page = "Write \"The woman <action>, causing her breasts to jiggle side to side\" for sways. Example: \
                    \"A woman in a red dress walks along a beach at sunset while the camera tracks her from the side, waves \
                    rolling in and gulls overhead, soft light\"";
        assert_eq!(from_description(page), vec!["causing her breasts to jiggle side to side"]);
    }

    #[test]
    fn only_usable_triggers_go_into_a_prompt() {
        assert!(usable("causing her breasts to bounce up and down"));
        assert!(!usable("The woman <insert action here>, causing her breasts to jiggle"));
        assert!(!usable("jiggle side to side/bounce up and down"));
        let l = lora("Slop", &["breasts bounce, shake, jiggle and sway", "The woman <insert action here>, x"]);
        assert_eq!(unusable(&l), vec!["The woman <insert action here>, x"]);
    }

    #[test]
    fn bonsai_answers_keep_only_phrases_from_the_description() {
        let desc = "Use: The woman <action>, causing her breasts to jiggle side to side/bounce up and down.";
        let answer =
            "TRIGGER: causing her breasts to jiggle side to side\nTRIGGER: causing her breasts to bounce up and down\n\
                      TRIGGER: her breasts wobble wildly\nHINT: jiggle for sways, bounce for steps";
        let (triggers, hint) = parse_answer(answer, desc);
        assert_eq!(
            triggers,
            vec!["causing her breasts to jiggle side to side", "causing her breasts to bounce up and down"]
        );
        assert_eq!(hint, "jiggle for sways, bounce for steps");
        assert_eq!(parse_answer("NONE", desc), (Vec::new(), String::new()));
    }

    #[test]
    fn the_trigger_that_fits_the_movement_is_picked() {
        let jiggle = "causing her breasts to jiggle side to side";
        let bounce = "causing her breasts to bounce up and down";
        let breastplay = lora("Breastplay", &[jiggle, bounce]);
        let shots = [
            "She sways her hips from side to side and turns slowly.",
            "She steps forward and raises both arms above her head.",
            "She twists at the waist and sways.",
        ];
        let plan = shot_plan(std::slice::from_ref(&breastplay), &shots);
        assert_eq!(plan, vec![Some(jiggle.to_string()), Some(bounce.to_string()), Some(jiggle.to_string())]);
        assert_eq!(chosen(&breastplay, "she jumps up and down"), vec![bounce.to_string()]);
        assert_eq!(chosen(&breastplay, ""), vec![jiggle.to_string()]);
    }

    #[test]
    fn without_any_sign_triggers_take_turns_and_every_lora_is_used() {
        let a = lora("A", &["first phrase here", "second phrase here"]);
        let b = lora("B", &["third phrase here"]);
        let shots = ["", "", "", ""];
        let plan = shot_plan(&[a.clone(), b.clone()], &shots);
        let names: Vec<&str> = plan.iter().map(|p| p.as_deref().unwrap_or("")).collect();
        assert_eq!(names, vec!["first phrase here", "second phrase here", "third phrase here", "first phrase here"]);
        // A LoRA nothing fits still gets a shot.
        let sway = lora("Sway", &["her hips sway side to side"]);
        let plan = shot_plan(&[sway, b], &["she sways", "she sways"]);
        assert!(plan.contains(&Some("third phrase here".to_string())));
        // Keywords always go in; a LoRA with only unusable triggers gives nothing.
        let k = lora("K", &["BBWBOUNCE", "bouncing breasts", "jiggling breasts"]);
        assert_eq!(chosen(&k, "she jiggles"), vec!["BBWBOUNCE", "jiggling breasts"]);
        assert_eq!(shot_plan(&[lora("T", &["The woman <action>, x y"])], &["a"]), vec![None]);
    }

    #[test]
    fn descriptions_are_read_with_high_thinking_and_room_for_it() {
        let p = ask_params();
        assert_eq!((p.thinking, p.max_tokens), (ThinkingMode::High, ASK_MAX_TOKENS));
        assert!(ran_out("", "length") && !ran_out("TRIGGER: x", "length") && !ran_out("", "stop"));
        let text = ask_text("Sway", "Trigger: her hips sway");
        assert!(text.starts_with("You read the description of a LoRA"));
        assert!(text.ends_with("LoRA: Sway\nDescription:\nTrigger: her hips sway\n"));
    }
}
