//! The Chat page's templates: write an H3 prompt by hand in two chats, with the words the Write
//! page sends. First a chat that describes the attached picture (the describe system prompt and
//! the person-and-place instruction, at the describe settings), then a chat with the H3 r2v
//! writer prompt and the request Write builds - the description and what happens are the only
//! parts to fill in (the description comes from the describe chat's last answer when there is one).

use bh3::describe;
use bh3::gen::{GenParams, Role};
use bh3::request::{CameraPreset, RefImage, RefRole, RequestSpec, StylePreset};

use super::{ChatEntry, Conversation, SystemChoice};

/// Where the description goes when there is none to take.
pub const DESCRIPTION_BLANK: &str = "[the picture's description]";
/// Where what happens goes.
pub const ACTION_BLANK: &str = "[what happens]";

/// A template from the Templates menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Template {
    /// Describe the attached picture.
    Describe,
    /// Write the H3 prompt of this many seconds.
    Prompt(u32),
}

/// What a template sets up: the new chat's system message and settings, and the message box text.
#[derive(Debug, Clone, PartialEq)]
pub struct Filled {
    pub system: SystemChoice,
    pub params: GenParams,
    pub input: String,
}

/// The template filled in; `current` is the chat shown when it was picked (its description is
/// taken for the prompt).
pub fn fill(template: Template, current: Option<&Conversation>) -> Filled {
    match template {
        Template::Describe => Filled {
            system: SystemChoice::Custom(describe::SYSTEM_PROMPT.to_string()),
            params: describe::Look::default().params(),
            input: describe_text(),
        },
        Template::Prompt(seconds) => {
            let description = current.and_then(last_description);
            Filled {
                system: SystemChoice::H3R2v,
                params: GenParams::prompt_writer(),
                input: prompt_text(description.as_deref().unwrap_or(DESCRIPTION_BLANK), ACTION_BLANK, seconds),
            }
        }
    }
}

/// The person-and-place instruction the Write page sends with a picture. Its pose is left out
/// here too: the prompt request drops a picture's pose (the action says what the body does).
pub fn describe_text() -> String {
    describe::instruction(RefRole::PersonAndPlace).replace(": they are asked next.", ".")
}

/// The request Write sends for one person-and-place picture: `description`, `seconds` long,
/// Bonsai choosing the shots, the natural look and the camera left to it.
pub fn prompt_text(description: &str, action: &str, seconds: u32) -> String {
    RequestSpec {
        refs: vec![RefImage {
            role: RefRole::PersonAndPlace,
            description: description.to_string(),
            send_image: false,
            ..RefImage::default()
        }],
        duration_s: seconds,
        cuts: 0,
        cuts_auto: true,
        action: action.to_string(),
        style: StylePreset::Natural,
        camera: CameraPreset::Auto,
        first_frame_pinned: false,
        ..RequestSpec::default()
    }
    .build_text()
}

/// The last answer of a describe chat (one set up by [`Template::Describe`]), cleaned like the
/// Write page's descriptions; `None` for any other chat or without an answer.
pub fn last_description(conv: &Conversation) -> Option<String> {
    let SystemChoice::Custom(system) = &conv.system else { return None };
    if system.trim() != describe::SYSTEM_PROMPT {
        return None;
    }
    conv.messages
        .iter()
        .rev()
        .find(|m: &&ChatEntry| m.role == Role::Assistant && m.error.is_none() && !m.content.trim().is_empty())
        .map(|m| describe::clean_description(&m.content))
        .filter(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_describe_template_asks_what_write_asks() {
        let filled = fill(Template::Describe, None);
        assert_eq!(filled.system, SystemChoice::Custom(describe::SYSTEM_PROMPT.to_string()));
        assert_eq!(filled.params, describe::Look::default().params());
        assert!(filled.input.starts_with("In up to 150 words, describe the person first"), "{}", filled.input);
        assert!(filled.input.contains("Then the place around them"), "{}", filled.input);
        assert!(filled.input.ends_with("Leave out the pose and the expression."), "{}", filled.input);
    }

    #[test]
    fn the_prompt_template_is_the_write_request_with_two_blanks() {
        let filled = fill(Template::Prompt(10), None);
        assert_eq!(filled.system, SystemChoice::H3R2v);
        assert_eq!(filled.params, GenParams::prompt_writer());
        let text = &filled.input;
        assert!(text.starts_with(&format!("Ref 1: {DESCRIPTION_BLANK}")), "{text}");
        assert!(
            text.contains(&format!(
                "10 s (real length {} s), {}: {ACTION_BLANK}",
                bh3::lengths::format_real(10.0),
                bh3::request::AUTO_SHOTS
            )),
            "{text}"
        );
        assert!(text.contains("Length: detailed_description about 450 words in all"), "{text}");
    }

    #[test]
    fn the_prompt_takes_the_description_of_a_describe_chat() {
        let describe = fill(Template::Describe, None);
        let mut conv = Conversation { system: describe.system, ..Conversation::default() };
        let answer =
            |content: &str| ChatEntry { role: Role::Assistant, content: content.into(), ..ChatEntry::default() };
        conv.messages.push(ChatEntry::user(describe.input, Vec::new()));
        conv.messages.push(answer("This image shows a man in his 40s with short grey hair. Pose: sitting."));
        let text = fill(Template::Prompt(6), Some(&conv)).input;
        assert!(text.starts_with("Ref 1: a man in his 40s with short grey hair (person and place)."), "{text}");
        assert!(!text.contains("Pose:") && !text.contains(DESCRIPTION_BLANK), "{text}");
        // A failed answer is not taken, nor the answer of another chat.
        conv.messages.push(ChatEntry { error: Some("cut off".into()), ..answer("") });
        assert_eq!(last_description(&conv).as_deref(), Some("a man in his 40s with short grey hair. Pose: sitting."));
        conv.system = SystemChoice::None;
        assert_eq!(last_description(&conv), None);
    }
}
