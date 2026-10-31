//! LoRA trigger words: a LoRA loaded next to H3 in ComfyUI only does its job when the prompt holds
//! its trigger words, word for word ("her breast is bouncing up and down" is not "her breasts
//! bounce up and down").
//!
//! - [`Lora`]: a name, its trigger phrases and an optional hint for Bonsai (how to use it, e.g.
//!   "tie the movement to her footsteps").
//! - [`LoraList`]: the user's saved LoRAs in `config_dir()\loras.json`, picked in the Write form,
//!   with `bh3 write --lora <name>` and MCP's `loras` argument.
//! - A request with LoRAs gets one line per LoRA ([`request_line`]), which
//!   [`triggers_in_request`] reads back from typed requests. The triggers go into
//!   [`crate::lint::LintContext::lora_triggers`], and the check reports a missing trigger
//!   ([`find_trigger`]: `lora-trigger-missing`) and one Bonsai changed in case or apostrophes
//!   (`lora-trigger-altered`).
//! - A fix can add a LoRA (its request line in the fix, its triggers into the check) or take one
//!   out ([`removal_line`], [`remove_triggers`]: its words leave the prompt and the check), see
//!   [`change_lines`].

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::Context;
use regex::Regex;
use serde::{Deserialize, Serialize};

/// File of the saved LoRAs in the config folder.
pub const FILE_NAME: &str = "loras.json";
/// Start of the request line of a LoRA (see [`request_line`]).
const LINE_PREFIX: &str = "LoRA";
/// Middle of the request line, before the quoted triggers.
const LINE_TRIGGERS: &str = "trigger words, write each one word for word in the description:";

/// One LoRA and the words that trigger it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Lora {
    /// Shown in lists and the request, e.g. "Bouncing".
    pub name: String,
    /// Phrases the prompt must hold word for word.
    pub triggers: Vec<String>,
    /// How to use it, for Bonsai (one sentence; empty = none).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub hint: String,
    /// Its file in ComfyUI's LoRA folders, without `.safetensors` ([`crate::lora_scan`]); empty for a
    /// LoRA typed by name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// Works without trigger words (a speed or quality LoRA): nothing goes into the prompt.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub needs_no_triggers: bool,
    /// The description it was read from (its Civitai page, pasted), kept to read it again.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
}

impl Lora {
    pub fn new(name: impl Into<String>, triggers: Vec<String>, hint: impl Into<String>) -> Self {
        Self { name: name.into(), triggers, hint: hint.into(), ..Self::default() }
    }

    /// The triggers as they go into the request and the check: tidied ([`clean_trigger`]), empty
    /// ones dropped, each once.
    pub fn clean_triggers(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for trigger in self.triggers.iter().map(|t| clean_trigger(t)) {
            if !trigger.is_empty() && !out.contains(&trigger) {
                out.push(trigger);
            }
        }
        out
    }

    /// The name, or "unnamed LoRA" when it is empty.
    pub fn label(&self) -> &str {
        match self.name.trim() {
            "" => "unnamed LoRA",
            name => name,
        }
    }

    /// Same name, ignoring case and outer spaces.
    pub fn is_named(&self, name: &str) -> bool {
        self.name.trim().eq_ignore_ascii_case(name.trim())
    }
}

/// A trigger as it is sent and checked: spaces collapsed, double quotes made single (they mark
/// the triggers in the request line), a closing `.` / `,` / `;` dropped.
pub fn clean_trigger(text: &str) -> String {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ").replace(['"', '“', '”'], "'");
    joined.trim_end_matches(['.', ',', ';']).trim().to_string()
}

/// Every trigger of `loras`, each once, in order.
pub fn triggers_of(loras: &[Lora]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for trigger in loras.iter().flat_map(Lora::clean_triggers) {
        if !out.contains(&trigger) {
            out.push(trigger);
        }
    }
    out
}

/// `extra` added to `triggers` (each once).
pub fn merge_triggers(triggers: &mut Vec<String>, extra: impl IntoIterator<Item = String>) {
    for trigger in extra.into_iter().map(|t| clean_trigger(&t)) {
        if !trigger.is_empty() && !triggers.contains(&trigger) {
            triggers.push(trigger);
        }
    }
}

/// The request line of a LoRA (`None` without triggers):
/// `LoRA "Bouncing" trigger words, write each one word for word in the description: "a"; "b". <hint>`
pub fn request_line(lora: &Lora) -> Option<String> {
    let triggers = lora.clean_triggers();
    if triggers.is_empty() {
        return None;
    }
    let quoted: Vec<String> = triggers.iter().map(|t| format!("\"{t}\"")).collect();
    let name = match clean_trigger(&lora.name) {
        name if name.is_empty() => String::new(),
        name => format!(" \"{name}\""),
    };
    let mut line = format!("{LINE_PREFIX}{name} {LINE_TRIGGERS} {}.", quoted.join("; "));
    // Quotes in the hint would read back as triggers (see `triggers_in_request`).
    let hint = lora.hint.split_whitespace().collect::<Vec<_>>().join(" ").replace(['"', '“', '”'], "'");
    if !hint.is_empty() {
        line.push(' ');
        line.push_str(&hint);
        if !hint.ends_with(['.', '!', '?']) {
            line.push('.');
        }
    }
    Some(line)
}

/// The fix line that takes a LoRA out of a prompt (`None` without triggers):
/// `Remove the LoRA "Slop bounce" (no longer used): take its trigger words "a"; "b" out of the prompt
/// ...`. It does not start with `LoRA`, so [`triggers_in_request`] never reads it as triggers to keep.
pub fn removal_line(lora: &Lora) -> Option<String> {
    let triggers = lora.clean_triggers();
    if triggers.is_empty() {
        return None;
    }
    let quoted: Vec<String> = triggers.iter().map(|t| format!("\"{t}\"")).collect();
    let name = match clean_trigger(&lora.name) {
        name if name.is_empty() => " ".to_string(),
        name => format!(" \"{name}\" "),
    };
    // Whole phrases, not words: told to take out its "trigger words", Bonsai changed "breasts" in
    // every other LoRA's trigger too.
    let (phrase, them) = match quoted.len() {
        1 => (format!("the exact phrase {}", quoted[0]), "this whole phrase"),
        _ => (format!("the exact phrases {}", quoted.join(" and ")), "one of these whole phrases"),
    };
    Some(format!(
        "Remove the LoRA{name}(it is no longer used): find {phrase} and rewrite only the sentence that holds {them}, \
         so it describes the same movement without it. The same words elsewhere in the prompt stay exactly as they are."
    ))
}

/// The line that keeps the triggers of the LoRAs still used when another is taken out (`None`
/// without any): Bonsai took "breasts" out of every trigger when it was only told what to remove.
pub fn keep_line(triggers: &[String]) -> Option<String> {
    let quoted: Vec<String> =
        triggers.iter().map(|t| clean_trigger(t)).filter(|t| !t.is_empty()).map(|t| format!("\"{t}\"")).collect();
    (!quoted.is_empty()).then(|| {
        format!(
            "Keep the trigger words of the LoRAs still used exactly as they are, word for word, wherever they are: {}.",
            quoted.join("; ")
        )
    })
}

/// `triggers` without the triggers of `loras`.
pub fn remove_triggers(triggers: &mut Vec<String>, loras: &[Lora]) {
    let gone = triggers_of(loras);
    triggers.retain(|t| !gone.contains(&clean_trigger(t)));
}

/// The lines of a fix that takes `remove` out ([`removal_line`]) and adds `add` (their request
/// lines); with a removal, `kept` (the triggers checked afterwards) follow in a [`keep_line`].
pub fn change_lines(add: &[Lora], remove: &[Lora], kept: &[String]) -> Vec<String> {
    let mut lines: Vec<String> = remove.iter().filter_map(removal_line).collect();
    if !lines.is_empty() {
        lines.extend(keep_line(kept));
    }
    lines.extend(add.iter().filter_map(request_line));
    lines
}

/// The triggers checked after a fix that adds `add` and takes `remove` out of a prompt checked for
/// `triggers`.
pub fn changed_triggers(triggers: &[String], add: &[Lora], remove: &[Lora]) -> Vec<String> {
    let mut out = triggers.to_vec();
    merge_triggers(&mut out, triggers_of(add));
    remove_triggers(&mut out, remove);
    out
}

/// The saved LoRAs whose triggers are all in `triggers`, and the triggers no saved LoRA covers
/// (shown as LoRAs without a name).
pub fn split_by_saved(triggers: &[String], saved: &LoraList) -> (Vec<Lora>, Vec<String>) {
    let have: Vec<String> = triggers.iter().map(|t| clean_trigger(t)).collect();
    let used: Vec<Lora> = saved
        .loras
        .iter()
        .filter(|l| {
            let own = l.clean_triggers();
            !own.is_empty() && own.iter().all(|t| have.contains(t))
        })
        .cloned()
        .collect();
    let covered = triggers_of(&used);
    let rest = have.into_iter().filter(|t| !covered.contains(t)).collect();
    (used, rest)
}

/// `text` with the request lines of `loras` that it does not hold yet, at the end.
pub fn with_request_lines(text: &str, loras: &[Lora]) -> String {
    let mut out = text.trim_end().to_string();
    for line in loras.iter().filter_map(request_line) {
        if !out.lines().any(|l| l.trim() == line) {
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&line);
        }
    }
    out
}

/// The triggers of the LoRA lines of a typed request (lines like [`request_line`]'s; also
/// `LoRA trigger: "..."` / `LoRA triggers: "..."; "..."`): the quoted phrases after the name.
pub fn triggers_in_request(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(re) = lora_line_re() else { return out };
    for line in text.lines() {
        let Some(caps) = re.captures(line.trim()) else { continue };
        let Some(rest) = caps.name("rest") else { continue };
        merge_triggers(
            &mut out,
            quoted_re()
                .into_iter()
                .flat_map(|q| q.captures_iter(rest.as_str()))
                .filter_map(|c| c.get(1).map(|m| m.as_str().to_string())),
        );
    }
    out
}

fn cached_regex(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

/// A LoRA line: `LoRA` (+ optional quoted name) then `trigger`, and the rest after the first `:`.
fn lora_line_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r#"(?i)^lora\b(?:\s*"[^"]*")?[^:"]*\btrigger[^:]*:(?P<rest>.*)$"#)
}

fn quoted_re() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    cached_regex(&RE, r#""([^"]+)""#)
}

// ---------------------------------------------------------------------------------------------
// Finding a trigger in a prompt
// ---------------------------------------------------------------------------------------------

/// Where a trigger is in a prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TriggerMatch {
    /// Word for word (spaces and line breaks between the words may differ), at this byte offset.
    Exact(usize),
    /// Only with other upper/lower case or apostrophes (`'` / `’`): the text found and its offset.
    Altered {
        offset: usize,
        found: String,
    },
    Missing,
}

/// Look for `trigger` in `text`. Words must not be part of longer words ("bounce" is not found in
/// "bounces"), so an inflected trigger counts as missing.
pub fn find_trigger(text: &str, trigger: &str) -> TriggerMatch {
    let words: Vec<&str> = trigger.split_whitespace().collect();
    if words.is_empty() {
        return TriggerMatch::Missing;
    }
    let exact = trigger_pattern(&words, false);
    if let Some(m) = Regex::new(&exact).ok().and_then(|re| re.find(text)) {
        return TriggerMatch::Exact(m.start());
    }
    let loose = trigger_pattern(&words, true);
    match Regex::new(&loose).ok().and_then(|re| re.find(text)) {
        Some(m) => TriggerMatch::Altered { offset: m.start(), found: m.as_str().to_string() },
        None => TriggerMatch::Missing,
    }
}

/// The words of a trigger joined by any whitespace, with word boundaries at the ends where the
/// trigger starts / ends with a letter or digit; `loose`: any case, `'` and `’` alike.
fn trigger_pattern(words: &[&str], loose: bool) -> String {
    let escape = |word: &str| {
        let escaped = regex::escape(word);
        if loose {
            escaped.replace(['\'', '’'], "['’]")
        } else {
            escaped
        }
    };
    let body = words.iter().map(|w| escape(w)).collect::<Vec<_>>().join(r"\s+");
    let first = words.first().and_then(|w| w.chars().next()).is_some_and(char::is_alphanumeric);
    let last = words.last().and_then(|w| w.chars().last()).is_some_and(char::is_alphanumeric);
    format!(
        "{}{}{body}{}",
        if loose { "(?i)" } else { "" },
        if first { r"\b" } else { "" },
        if last { r"\b" } else { "" }
    )
}

// ---------------------------------------------------------------------------------------------
// Saved LoRAs
// ---------------------------------------------------------------------------------------------

/// The user's saved LoRAs (`loras.json`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoraList {
    pub loras: Vec<Lora>,
}

/// `config_dir()\loras.json`.
pub fn list_path() -> PathBuf {
    crate::config::config_dir().join(FILE_NAME)
}

impl LoraList {
    /// The saved LoRAs; a missing or unreadable file gives an empty list.
    pub fn load() -> Self {
        Self::load_from(&list_path()).unwrap_or_default()
    }

    /// Read from `path` (a missing file is an empty list; a broken one is an error).
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let text = text.trim_start_matches('\u{feff}');
        serde_json::from_str(text).with_context(|| format!("parsing {}", path.display()))
    }

    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&list_path())
    }

    /// Write to `path` (temp file + rename).
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self)?;
        crate::history::write_atomic(path, text.as_bytes())
    }

    /// The LoRA called `name` (any case).
    pub fn find(&self, name: &str) -> Option<&Lora> {
        self.loras.iter().find(|l| l.is_named(name))
    }

    /// Add `lora`, or replace the one with its name; true when one was replaced.
    pub fn upsert(&mut self, lora: Lora) -> bool {
        match self.loras.iter_mut().find(|l| l.is_named(&lora.name)) {
            Some(old) => {
                *old = lora;
                true
            }
            None => {
                self.loras.push(lora);
                false
            }
        }
    }

    /// Remove the LoRA called `name`.
    pub fn remove(&mut self, name: &str) -> Option<Lora> {
        let index = self.loras.iter().position(|l| l.is_named(name))?;
        Some(self.loras.remove(index))
    }

    /// The LoRAs called `names`, in that order; `Err` names the unknown ones.
    pub fn resolve(&self, names: &[String]) -> Result<Vec<Lora>, Vec<String>> {
        let mut found = Vec::new();
        let mut unknown = Vec::new();
        for name in names {
            match self.find(name) {
                Some(lora) if !found.contains(lora) => found.push(lora.clone()),
                Some(_) => {}
                None => unknown.push(name.trim().to_string()),
            }
        }
        if unknown.is_empty() {
            Ok(found)
        } else {
            Err(unknown)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lora(name: &str, triggers: &[&str], hint: &str) -> Lora {
        Lora::new(name, triggers.iter().map(|t| t.to_string()).collect(), hint)
    }

    #[test]
    fn triggers_are_tidied_and_kept_once() {
        let l = lora("Wind", &["  hair  blowing in\tthe wind. ", "", "hair blowing in the wind", "a \"gust\""], "");
        assert_eq!(l.clean_triggers(), vec!["hair blowing in the wind", "a 'gust'"]);
        let two = [l.clone(), lora("Rain", &["rain streaks", "hair blowing in the wind"], "")];
        assert_eq!(triggers_of(&two), vec!["hair blowing in the wind", "a 'gust'", "rain streaks"]);
    }

    #[test]
    fn request_lines_round_trip() {
        let l = lora("Wind", &["hair blowing in the wind", "dress fluttering"], "tie it to the gusts");
        let line = request_line(&l).unwrap();
        assert_eq!(
            line,
            "LoRA \"Wind\" trigger words, write each one word for word in the description: \
             \"hair blowing in the wind\"; \"dress fluttering\". tie it to the gusts."
        );
        assert_eq!(request_line(&lora("Empty", &["  "], "x")), None);
        let unnamed = request_line(&lora("", &["rim light"], "use \"soft\" light")).unwrap();
        assert_eq!(unnamed, format!("LoRA {LINE_TRIGGERS} \"rim light\". use 'soft' light."));
        assert_eq!(triggers_in_request(&unnamed), vec!["rim light"], "quotes in the hint are not triggers");
        let text = with_request_lines("Ref 1: a woman (person).\n6 s, one take: she walks.", std::slice::from_ref(&l));
        assert!(text.ends_with(&line), "{text}");
        assert_eq!(with_request_lines(&text, &[l]), text, "a line is added once");
        assert_eq!(triggers_in_request(&text), vec!["hair blowing in the wind", "dress fluttering"]);
    }

    #[test]
    fn typed_lora_lines_are_read() {
        let text = "6 s, one take: she runs. Style: \"film\".\nLoRA trigger: \"slow motion\"\n\
                    lora triggers: \"rim light\"; \"lens flare\"\nLoRA: use it subtly";
        assert_eq!(triggers_in_request(text), vec!["slow motion", "rim light", "lens flare"]);
        assert!(triggers_in_request("She says \"trigger: hello\".").is_empty());
    }

    #[test]
    fn triggers_are_found_word_for_word() {
        let text = "[Shot 1] She walks on,\nher hair blowing in the wind, as the Dress Fluttering starts. It's done.";
        assert!(matches!(find_trigger(text, "her hair blowing in the wind"), TriggerMatch::Exact(_)));
        assert_eq!(
            find_trigger(text, "dress fluttering"),
            TriggerMatch::Altered { offset: text.find("Dress").unwrap(), found: "Dress Fluttering".to_string() }
        );
        assert!(matches!(find_trigger(text, "it’s done"), TriggerMatch::Altered { .. }));
        assert_eq!(find_trigger(text, "walk"), TriggerMatch::Missing, "part of a longer word");
        assert_eq!(find_trigger(text, "wind blowing"), TriggerMatch::Missing);
        assert_eq!(find_trigger(text, "  "), TriggerMatch::Missing);
        assert!(matches!(find_trigger("a (4k) shot", "(4k)"), TriggerMatch::Exact(2)));
    }

    #[test]
    fn saved_list_round_trips() {
        let dir = std::env::temp_dir().join(format!("bh3-loras-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let _ = std::fs::remove_file(&path);
        assert_eq!(LoraList::load_from(&path).unwrap(), LoraList::default(), "missing file = empty");
        let mut list = LoraList::default();
        assert!(!list.upsert(lora("Wind", &["hair blowing in the wind"], "")));
        assert!(list.upsert(lora("wind", &["hair in the wind"], "subtle")));
        list.upsert(lora("Rain", &["rain streaks"], ""));
        list.save_to(&path).unwrap();
        let back = LoraList::load_from(&path).unwrap();
        assert_eq!(back, list);
        assert_eq!(back.find(" WIND ").unwrap().triggers, vec!["hair in the wind"]);
        let names = ["rain".to_string(), "Wind".to_string(), "Rain".to_string()];
        let found = back.resolve(&names).unwrap();
        assert_eq!(found.iter().map(Lora::label).collect::<Vec<_>>(), vec!["Rain", "wind"]);
        assert_eq!(back.resolve(&["Snow".to_string()]), Err(vec!["Snow".to_string()]));
        let mut list = back;
        assert!(list.remove("RAIN").is_some());
        assert!(list.remove("rain").is_none());
        std::fs::write(&path, "{ broken").unwrap();
        assert!(LoraList::load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_fix_takes_a_lora_out_or_adds_one() {
        let slop = Lora::new("Slop bounce", vec!["breasts bounce, shake, jiggle and sway".into()], "");
        let play = Lora::new(
            "Breastplay jiggle",
            vec![
                "causing her breasts to jiggle side to side".into(),
                "causing her breasts to bounce up and down".into(),
            ],
            "",
        );
        let line = removal_line(&slop).expect("line");
        assert!(line.starts_with(
            "Remove the LoRA \"Slop bounce\" (it is no longer used): find the exact phrase \"breasts bounce, shake, \
             jiggle and sway\" and rewrite only the sentence that holds this whole phrase"
        ));
        assert!(line.ends_with("The same words elsewhere in the prompt stay exactly as they are."));
        assert!(triggers_in_request(&line).is_empty(), "a removal is never read as triggers to keep");
        assert!(removal_line(&Lora::new("x", Vec::new(), "")).is_none());
        let mut triggers = triggers_of(&[play.clone(), slop.clone()]);
        remove_triggers(&mut triggers, std::slice::from_ref(&slop));
        assert_eq!(triggers, play.clean_triggers());
        let after = changed_triggers(
            &triggers_of(std::slice::from_ref(&slop)),
            std::slice::from_ref(&play),
            std::slice::from_ref(&slop),
        );
        assert_eq!(after, play.clean_triggers());
        let lines = change_lines(std::slice::from_ref(&play), std::slice::from_ref(&slop), &after);
        assert!(lines[0].starts_with("Remove the LoRA") && lines[1].starts_with("Keep the trigger words"));
        assert!(lines[2].starts_with("LoRA \"Breastplay jiggle\""));
        assert_eq!(change_lines(std::slice::from_ref(&play), &[], &after).len(), 1, "no keep line without a removal");
        let keep = keep_line(&triggers).expect("keep");
        assert!(keep
            .contains("\"causing her breasts to jiggle side to side\"; \"causing her breasts to bounce up and down\""));
        assert!(triggers_in_request(&keep).is_empty() && keep_line(&[]).is_none());
        assert_eq!(triggers_in_request(&lines.join("\n")), play.clean_triggers());

        let saved = LoraList { loras: vec![play.clone(), slop.clone()] };
        let mut used = triggers_of(std::slice::from_ref(&play));
        used.push("hair blowing in the wind".into());
        let (named, rest) = split_by_saved(&used, &saved);
        assert_eq!((named, rest), (vec![play], vec!["hair blowing in the wind".to_string()]));
    }
}
