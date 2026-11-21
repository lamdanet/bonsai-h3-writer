//! How much of the picture's subject the Watch pages' prompts write out ([`Detail`]), the Low
//! subject line, and corrections: the user says what is wrong ("her chest is big and her hips are
//! wide, not narrow"; "make the outfit a red dress") and the model rewrites the descriptions.
//!
//! Low is the default: the picture is a reference, so the prompt only says who it is and that the
//! picture's look is kept. Bonsai's descriptions got bodies wrong (a "slim, petite figure with a
//! narrow waist" for a curvy woman) or brought the video person's look in, and the render followed
//! the words over the picture.

use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, ThinkingMode};
use crate::request::RefRole;
use crate::video_prompt::{Setup, Source};

/// How much of how the picture's subject looks the prompt writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detail {
    /// Who it is in a few words; the picture gives the whole look.
    #[default]
    Low,
    /// The key features, short.
    Normal,
    /// Every description in full.
    Detailed,
}

impl Detail {
    pub const ALL: [Detail; 3] = [Detail::Low, Detail::Normal, Detail::Detailed];

    pub fn label(self) -> &'static str {
        match self {
            Detail::Low => "Low",
            Detail::Normal => "Normal",
            Detail::Detailed => "Detailed",
        }
    }

    /// On the page.
    pub fn hint(self) -> &'static str {
        match self {
            Detail::Low => {
                "Only who it is: the picture gives the face, hair, body and clothes (nothing invented, nothing \
                 from the video)."
            }
            Detail::Normal => "The key features of the face, hair, body and clothes, short.",
            Detail::Detailed => "Every description in full. Check them, and correct what is wrong.",
        }
    }
}

/// `<Subject 1>`'s line with Low detail: who it is, that its look comes from the picture (kept
/// exactly) and its movement from the video. `who` is the model's few words ("a young woman").
pub fn low_line(who: &str) -> String {
    let who = who.trim().trim_end_matches('.').trim();
    let who = match who {
        "" => "the character".to_string(),
        w => definite(w),
    };
    format!(
        "<Subject 1> is {who} whose whole look comes from <Picture 1> and whose body movement comes from \
         <Video 1>; preserve the exact facial identity, hairstyle, age appearance, body proportions and clothing \
         of <Picture 1>."
    )
}

/// `a young woman` -> `the young woman`.
fn definite(text: &str) -> String {
    let low = text.to_lowercase();
    for article in ["a ", "an ", "the "] {
        if low.starts_with(article) {
            return format!("the {}", &text[article.len()..]);
        }
    }
    format!("the {text}")
}

/// `prompt` with `<Subject 1>`'s line in subject_definitions replaced by `line` (unchanged when
/// there is none).
pub fn put_subject_line(prompt: &str, line: &str) -> String {
    put_line(prompt, "subject_definitions:", |_| line.to_string())
}

/// `prompt` with Low detail's lines: `<Subject 1>`'s line in subject_definitions, and its
/// retention line (`<Subject 1> (appears in [Shot 1]): fully_preserved - ...`) saying only that
/// the picture's look is kept (Bonsai named the video person's bikini there).
pub fn low_lines(prompt: &str, who: &str) -> String {
    let prompt = put_subject_line(prompt, &low_line(who));
    put_line(&prompt, "retention_analysis:", |old| {
        let head = old.find("):").map_or("<Subject 1>:", |k| &old[..k + 2]);
        format!(
            "{} fully_preserved - the face, hairstyle, age appearance, body proportions and clothing of \
             <Picture 1> are kept exactly.",
            head.trim_end()
        )
    })
}

/// `prompt` with `<Subject 1>`'s line in the section that starts with `section` made by `make`
/// from the old one (unchanged when there is none).
fn put_line(prompt: &str, section: &str, make: impl Fn(&str) -> String) -> String {
    let lines: Vec<&str> = prompt.lines().collect();
    let Some(head) = lines.iter().position(|l| l.trim_start().starts_with(section)) else {
        return prompt.to_string();
    };
    let is_section = |l: &str| {
        let h = l.split(':').next().unwrap_or("");
        l.contains(':') && !h.is_empty() && h.chars().all(|c| c.is_ascii_lowercase() || c == '_')
    };
    let end = lines[head + 1..].iter().position(|l| is_section(l.trim())).map_or(lines.len(), |k| head + 1 + k);
    let Some(at) = (head + 1..end).find(|&k| lines[k].trim_start().starts_with("<Subject 1>")) else {
        return prompt.to_string();
    };
    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    out[at] = make(lines[at].trim());
    let mut text = out.join("\n");
    if prompt.ends_with('\n') {
        text.push('\n');
    }
    text
}

/// Tested on Bonsai: without thinking it put the user's words in and kept what disagreed ("a curvy
/// and thick figure with a very big chest, ... a small chest ... a small frame"; "a red one-piece
/// swimsuit ... with an orange front triangle"); with low thinking both came out clean.
const CORRECT_SYSTEM: &str = "You correct descriptions of a picture for a video prompt. The user knows the \
     picture; the descriptions were written by a model and may be wrong. Apply the user's correction like this: \
     (1) find every description the correction touches; (2) write each of those again: keep the details that \
     still fit, take out every word that disagrees with the correction - sizes, shapes, builds, garments, cuts, \
     colours, materials - even when it is only implied (a small frame disagrees with a thick build; an orange \
     triangle top disagrees with a red one-piece), and put the user's words in; (3) copy every description the \
     correction does not touch word for word. Never add details the user did not give. Answer with every \
     description, each starting with its [key] on its own line, in the same order, and nothing else.";

/// The descriptions a correction rewrites: those the prompt uses that have a text ([key], text).
pub fn correctable(setup: &Setup) -> Vec<(String, String)> {
    setup
        .needed()
        .into_iter()
        .map(|(s, r)| Setup::key(s, r))
        .filter_map(|k| setup.texts.get(&k).map(|t| (k, t.text.trim().to_string())))
        .filter(|(_, t)| !t.is_empty())
        .collect()
}

/// Ask the model to apply `correction` to the descriptions.
pub fn correct_messages(texts: &[(String, String)], correction: &str) -> Vec<ChatMessage> {
    let mut user = String::from("The descriptions:\n");
    for (key, text) in texts {
        user.push_str(&format!("[{key}]\n{text}\n\n"));
    }
    user.push_str(&format!("What is wrong, or what to change:\n{}\n", correction.trim()));
    vec![ChatMessage::system(CORRECT_SYSTEM), ChatMessage::user(user)]
}

pub fn correct_params() -> GenParams {
    // Room for the thinking and every description written out again.
    GenParams { thinking: ThinkingMode::Low, temperature: 0.2, max_tokens: 6_000, ..GenParams::default() }
}

/// The corrected descriptions from the answer (only keys that were asked; an empty text is left
/// out).
pub fn parse_corrected(answer: &str, asked: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    let flush = |cur: &mut Option<(String, Vec<String>)>, out: &mut Vec<(String, String)>| {
        if let Some((k, lines)) = cur.take() {
            let text = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                out.push((k, text));
            }
        }
    };
    for line in answer.lines() {
        let t = line.trim();
        let key = t.strip_prefix('[').and_then(|r| r.split_once(']')).map(|(k, rest)| (k.trim(), rest.trim()));
        match key {
            Some((k, rest)) if asked.iter().any(|(a, _)| a == k) => {
                flush(&mut current, &mut out);
                let mut lines = Vec::new();
                if !rest.is_empty() {
                    lines.push(rest.to_string());
                }
                current = Some((k.to_string(), lines));
            }
            // Another key: its text is not used.
            Some(_) => flush(&mut current, &mut out),
            None => {
                if let Some((_, lines)) = current.as_mut() {
                    if !t.is_empty() {
                        lines.push(t.to_string());
                    }
                }
            }
        }
    }
    flush(&mut current, &mut out);
    out
}

/// The picture's "who" text (Low detail).
pub fn who(setup: &Setup) -> String {
    few_words(setup.text(Source::Picture, RefRole::Who))
}

/// The model's "who it is" in a few words: up to its first detail ("a young woman with long hair"
/// -> "a young woman"), six words at most.
pub fn few_words(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let low = text.to_lowercase();
    let cut = [" with ", " in ", " wearing ", " who ", ",", ";", ". ", " - "]
        .iter()
        .filter_map(|s| low.find(s))
        .min()
        .unwrap_or(text.len());
    text[..cut].split_whitespace().take(6).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_low_line_names_who_and_keeps_the_picture() {
        let l = low_line("A young woman.");
        assert!(l.starts_with("<Subject 1> is the young woman whose whole look comes from <Picture 1>"), "{l}");
        assert!(l.contains("body proportions and clothing of <Picture 1>"));
        assert!(low_line("").contains("is the character whose"));
        // Without the video, the movement clause goes (variants::without_video).
        let p = format!(
            "subject_definitions:\n{l}\n<Subject 2> is a lake.\nsummary: A clip.\ndetailed_description:\n[Shot 1] \
             <Subject 1> turns.\nretention_analysis:\n<Picture 1> gives the look.\n"
        );
        let without = crate::variants::without_video(&p).expect("a prompt");
        assert!(!without.contains("<Video 1>"), "{without}");
        assert!(without.contains("the young woman whose whole look comes from <Picture 1>; preserve"), "{without}");
    }

    #[test]
    fn who_is_a_few_words() {
        assert_eq!(few_words("A young woman with long black hair in a pink bikini."), "A young woman");
        assert_eq!(few_words("a ginger cat"), "a ginger cat");
        assert_eq!(few_words("an old man, smiling"), "an old man");
        assert_eq!(few_words("one two three four five six seven eight"), "one two three four five six");
    }

    #[test]
    fn the_subject_line_is_replaced() {
        let p = "subject_definitions:\n<Subject 1> is a slim petite woman.\n<Subject 2> is a lake.\nsummary: x\n";
        let out = put_subject_line(p, "<Subject 1> is X.");
        assert_eq!(out, "subject_definitions:\n<Subject 1> is X.\n<Subject 2> is a lake.\nsummary: x\n");
        assert_eq!(put_subject_line("summary: x", "y"), "summary: x");
        let r = "subject_definitions:\n<Subject 1> is x.\nretention_analysis:\n<Subject 1> (appears in [Shot 1]): \
                 fully_preserved - her face and bikini are retained.\n<Video 1> (shots): y\n";
        let out = low_lines(r, "a man");
        assert!(out.contains("<Subject 1> is the man whose whole look"), "{out}");
        assert!(
            out.contains(
                "<Subject 1> (appears in [Shot 1]): fully_preserved - the face, hairstyle, age appearance, body \
                 proportions and clothing of <Picture 1> are kept exactly.\n<Video 1> (shots): y"
            ),
            "{out}"
        );
    }

    #[test]
    fn corrections_are_read_back() {
        let asked =
            vec![("picture:body".to_string(), "slim".to_string()), ("picture:outfit".to_string(), "x".to_string())];
        let answer = "[picture:body]\nA curvy figure with a large chest\nand wide hips.\n\n[picture:outfit] A red dress.\n[other] no";
        let got = parse_corrected(answer, &asked);
        assert_eq!(
            got,
            vec![
                ("picture:body".to_string(), "A curvy figure with a large chest and wide hips.".to_string()),
                ("picture:outfit".to_string(), "A red dress.".to_string()),
            ]
        );
    }
}
