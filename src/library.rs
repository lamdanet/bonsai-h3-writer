//! Built-in texts (system prompts, templates, fixes, checklist, guides) with user overrides stored
//! in `config_dir()\library\<file_name>`. The defaults are the files in `assets/library/`, tested
//! on the user's Bonsai 27B (thinking off, temperature 0.4).
//!
//! Override files are read as UTF-8 (a BOM is stripped; UTF-16 files with a BOM are decoded too) and
//! line endings are normalised to `\n`, so the text sent to Bonsai stays byte-identical between runs
//! (llama-server only reuses its prompt cache for an identical system prompt). The built-in texts
//! are normalised the same way, so a CRLF checkout of the assets behaves like an LF one.
//!
//! [`Library::load_from`], [`Library::set_text_in`] and [`Library::reset_in`] take the library
//! folder explicitly (tests, portable use); the plain versions use [`library_dir`].

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::gen::Mode;

/// Editable library entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryItem {
    SystemR2v,
    /// The r2v rules for a reference video, added to [`LibraryItem::SystemR2v`] only when a
    /// request has one ([`Library::system_prompt_for`]).
    SystemR2vVideo,
    Templates,
    Fixes,
    Checklist,
    GuideR2v,
    /// How to build a motion prompt from a reference video (reading only).
    GuideVideo,
}

impl LibraryItem {
    /// Every item, in display order.
    pub fn all() -> &'static [LibraryItem] {
        &[
            LibraryItem::SystemR2v,
            LibraryItem::SystemR2vVideo,
            LibraryItem::Templates,
            LibraryItem::Fixes,
            LibraryItem::Checklist,
            LibraryItem::GuideR2v,
            LibraryItem::GuideVideo,
        ]
    }
    /// UI label.
    pub fn label(&self) -> &'static str {
        match self {
            LibraryItem::SystemR2v => "System prompt - r2v",
            LibraryItem::SystemR2vVideo => "System prompt - r2v video rules",
            LibraryItem::Templates => "Request templates",
            LibraryItem::Fixes => "Follow-up fixes",
            LibraryItem::Checklist => "Checklist",
            LibraryItem::GuideR2v => "Guide - r2v (images)",
            LibraryItem::GuideVideo => "Guide - motion from a video",
        }
    }
    /// File name of the built-in asset and of the override file.
    pub fn file_name(&self) -> &'static str {
        match self {
            LibraryItem::SystemR2v => "system_r2v.txt",
            LibraryItem::SystemR2vVideo => "system_r2v_video.txt",
            LibraryItem::Templates => "templates.txt",
            LibraryItem::Fixes => "fixes.txt",
            LibraryItem::Checklist => "checklist.txt",
            LibraryItem::GuideR2v => "guide_r2v.md",
            LibraryItem::GuideVideo => "guide_video.md",
        }
    }
    /// Built-in text.
    pub fn default_text(&self) -> &'static str {
        match self {
            LibraryItem::SystemR2v => include_str!("../assets/library/system_r2v.txt"),
            LibraryItem::SystemR2vVideo => include_str!("../assets/library/system_r2v_video.txt"),
            LibraryItem::Templates => include_str!("../assets/library/templates.txt"),
            LibraryItem::Fixes => include_str!("../assets/library/fixes.txt"),
            LibraryItem::Checklist => include_str!("../assets/library/checklist.txt"),
            LibraryItem::GuideR2v => include_str!("../assets/library/guide_r2v.md"),
            LibraryItem::GuideVideo => include_str!("../assets/library/guide_video.md"),
        }
    }
    /// True for the system prompts and the video rules (sent to Bonsai).
    pub fn is_system_prompt(&self) -> bool {
        matches!(self, LibraryItem::SystemR2v | LibraryItem::SystemR2vVideo)
    }
}

impl LibraryItem {
    /// Short kebab-case id for the CLI, e.g. `system-r2v`, `templates`, `guide-r2v`.
    pub fn id(&self) -> &'static str {
        match self {
            LibraryItem::SystemR2v => "system-r2v",
            LibraryItem::SystemR2vVideo => "system-r2v-video",
            LibraryItem::Templates => "templates",
            LibraryItem::Fixes => "fixes",
            LibraryItem::Checklist => "checklist",
            LibraryItem::GuideR2v => "guide-r2v",
            LibraryItem::GuideVideo => "guide-video",
        }
    }

    /// Item from its id (`system-r2v`), serde name (`system_r2v`) or file name (`system_r2v.txt`),
    /// ignoring case.
    pub fn from_id(name: &str) -> Option<LibraryItem> {
        let key: String =
            name.trim().to_ascii_lowercase().chars().map(|c| if c == '_' || c == ' ' { '-' } else { c }).collect();
        let key = key.strip_suffix(".txt").or_else(|| key.strip_suffix(".md")).unwrap_or(&key);
        LibraryItem::all().iter().copied().find(|item| item.id() == key)
    }

    /// What the item is for (shown next to the editor).
    pub fn description(&self) -> &'static str {
        match self {
            LibraryItem::SystemR2v => {
                "Sent to the model as the system prompt for r2v (reference images). Keep it unchanged \
                 between requests so llama-server can reuse its prompt cache."
            }
            LibraryItem::SystemR2vVideo => {
                "Added to the end of the r2v system prompt only when the request has a reference video (Video 1): \
                 the rules for <Video 1>, its shots and the three roles. Requests without a video never send it."
            }
            LibraryItem::Templates => {
                "Request templates for bh3 (`bh3 templates`, `bh3 template`) and MCP. \
                 \"==== r2v ... ====\" headings start a section of templates, \"--- title ---\" starts a \
                 template; other sections (and old f2v ones) are ignored."
            }
            LibraryItem::Fixes => {
                "One-line follow-up fixes offered after an answer, one per line. \"==== ... ====\" \
                 headings start sections; fixes under an old \"==== f2v ... ====\" heading are left out. \
                 The header paragraph and the closing note are not fixes."
            }
            LibraryItem::Checklist => {
                "Checks before pasting the prompt into ComfyUI. Lines starting with \"[ ]\" are items, \
                 indented lines continue the item above, other lines start a section (an old f2v section is \
                 left out)."
            }
            LibraryItem::GuideR2v => "Readable short guide for r2v prompts (not sent to the model).",
            LibraryItem::GuideVideo => {
                "How to build a motion prompt from a reference video, step by step: the roles, what to check in \
                 the model's shot texts, LoRAs, the checks and ComfyUI (not sent to the model)."
            }
        }
    }
}

/// A request template parsed from the templates text (`--- title ---` blocks under
/// `==== r2v ... ====` headings).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    /// kebab-case id from the title, e.g. `person-place-photo`.
    pub id: String,
    pub title: String,
    pub mode: Mode,
    /// The template body (with `<placeholders>`).
    pub text: String,
}

/// Library texts currently in use.
#[derive(Debug, Clone, PartialEq)]
pub struct Library {
    texts: HashMap<LibraryItem, String>,
    overridden: HashMap<LibraryItem, bool>,
}

impl Default for Library {
    fn default() -> Self {
        Self::builtin()
    }
}

/// `config_dir()\library`, where override files live (not created by this call).
pub fn library_dir() -> PathBuf {
    crate::config::config_dir().join("library")
}

/// Path of the override file of `item` inside `dir`.
pub fn override_path_in(dir: &Path, item: LibraryItem) -> PathBuf {
    dir.join(item.file_name())
}

/// Path of the override file of `item` in [`library_dir`] (it may not exist).
pub fn override_path(item: LibraryItem) -> PathBuf {
    override_path_in(&library_dir(), item)
}

impl Library {
    /// Built-in texts only (no disk access).
    pub fn builtin() -> Self {
        let texts = LibraryItem::all().iter().map(|&item| (item, builtin_text(item))).collect();
        let overridden = LibraryItem::all().iter().map(|&item| (item, false)).collect();
        Self { texts, overridden }
    }

    /// Built-ins replaced by any override files in `config_dir()\library`.
    pub fn load() -> Self {
        Self::load_from(&library_dir())
    }

    /// Built-ins replaced by any override files in `dir`. Missing, unreadable or blank files
    /// keep the built-in text. An override equal to the built-in does not count as overridden.
    pub fn load_from(dir: &Path) -> Self {
        let mut library = Self::builtin();
        for &item in LibraryItem::all() {
            let Some(text) = read_override(&override_path_in(dir, item)) else {
                continue;
            };
            let differs = !same_text(&text, &builtin_text(item));
            library.texts.insert(item, text);
            library.overridden.insert(item, differs);
        }
        library
    }

    /// Current text of an item.
    pub fn text(&self, item: LibraryItem) -> &str {
        self.texts.get(&item).map(String::as_str).unwrap_or_else(|| item.default_text())
    }

    /// Replace a text and save it as an override file.
    ///
    /// Line endings are normalised to `\n`. A blank text, or one equal to the built-in text,
    /// resets the item instead (deletes the override file).
    pub fn set_text(&mut self, item: LibraryItem, text: String) -> anyhow::Result<()> {
        self.set_text_in(&library_dir(), item, text)
    }

    /// [`Library::set_text`] with the override folder given explicitly.
    pub fn set_text_in(&mut self, dir: &Path, item: LibraryItem, text: String) -> anyhow::Result<()> {
        let text = normalize_text(&text);
        if text.trim().is_empty() || same_text(&text, &builtin_text(item)) {
            return self.reset_in(dir, item);
        }
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        let path = override_path_in(dir, item);
        crate::history::write_atomic(&path, text.as_bytes()).with_context(|| format!("saving {}", item.label()))?;
        self.texts.insert(item, text);
        self.overridden.insert(item, true);
        Ok(())
    }

    /// Go back to the built-in text (deletes the override file).
    pub fn reset(&mut self, item: LibraryItem) -> anyhow::Result<()> {
        self.reset_in(&library_dir(), item)
    }

    /// [`Library::reset`] with the override folder given explicitly.
    pub fn reset_in(&mut self, dir: &Path, item: LibraryItem) -> anyhow::Result<()> {
        let path = override_path_in(dir, item);
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).with_context(|| format!("deleting {}", path.display())),
        }
        self.texts.insert(item, builtin_text(item));
        self.overridden.insert(item, false);
        Ok(())
    }

    /// True when the item's text differs from the built-in one (an override is in use).
    pub fn is_overridden(&self, item: LibraryItem) -> bool {
        self.overridden.get(&item).copied().unwrap_or(false)
    }

    /// System prompt for a mode.
    pub fn system_prompt(&self, mode: Mode) -> &str {
        match mode {
            Mode::R2v => self.text(LibraryItem::SystemR2v),
        }
    }

    /// The system prompt of a request: [`Self::system_prompt`], with the video rules
    /// ([`LibraryItem::SystemR2vVideo`]) after it when the request has a reference video. The
    /// rules go last, so the common part stays the same text and llama-server keeps it cached.
    pub fn system_prompt_for(&self, mode: Mode, video: bool) -> String {
        let base = self.system_prompt(mode);
        let rules = self.text(LibraryItem::SystemR2vVideo).trim();
        if video && !rules.is_empty() {
            format!("{}\n\n{rules}", base.trim_end())
        } else {
            base.to_string()
        }
    }

    /// Readable guide for a mode.
    pub fn guide(&self, mode: Mode) -> &str {
        match mode {
            Mode::R2v => self.text(LibraryItem::GuideR2v),
        }
    }

    /// Parsed request templates.
    pub fn templates(&self) -> Vec<Template> {
        parse_templates(self.text(LibraryItem::Templates))
    }

    /// One-line follow-up fixes (the lines of the fixes text that are fixes, not headings/notes).
    pub fn fixes(&self) -> Vec<String> {
        parse_fixes(self.text(LibraryItem::Fixes))
    }

    /// Follow-up fixes that suit `mode`: those under a heading of that mode or of no mode; see
    /// [`parse_fixes_by_mode`].
    pub fn fixes_for(&self, mode: Mode) -> Vec<String> {
        parse_fixes_by_mode(self.text(LibraryItem::Fixes))
            .into_iter()
            .filter(|(fix_mode, _)| fix_mode.is_none_or(|m| m == mode))
            .map(|(_, fix)| fix)
            .collect()
    }

    /// Checklist as (section, item) pairs from the `[ ]` lines.
    pub fn checklist_items(&self) -> Vec<(String, String)> {
        parse_checklist(self.text(LibraryItem::Checklist))
    }
}

// ---------------------------------------------------------------------------------------------
// Text helpers
// ---------------------------------------------------------------------------------------------

/// Strip a leading BOM and normalise CRLF / lone CR line endings to `\n`.
pub(crate) fn normalize_text(text: &str) -> String {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_string()
    }
}

/// The normalised built-in text of an item.
fn builtin_text(item: LibraryItem) -> String {
    normalize_text(item.default_text())
}

/// Equal apart from trailing whitespace (an editor dropping the final newline is no edit).
fn same_text(a: &str, b: &str) -> bool {
    a.trim_end() == b.trim_end()
}

/// Read an override file; `None` when it is missing, unreadable or blank.
fn read_override(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let text = normalize_text(&decode_text(&bytes));
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Bytes to text: UTF-8 (BOM optional), UTF-16 LE/BE with BOM; invalid UTF-8 is decoded lossily.
fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return decode_utf16(rest, u16::from_le_bytes);
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return decode_utf16(rest, u16::from_be_bytes);
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units = bytes.as_chunks::<2>().0.iter().map(|pair| unit(*pair));
    char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

// ---------------------------------------------------------------------------------------------
// Parsers (public so editors can preview unsaved text)
// ---------------------------------------------------------------------------------------------

/// A template block being collected.
struct PendingTemplate<'a> {
    title: String,
    mode: Mode,
    lines: Vec<&'a str>,
}

/// Parse request templates from a templates text.
///
/// `==== <heading> ====` lines start a section whose mode comes from the heading (`r2v`; sections
/// without a mode, such as `length words`, and sections of the removed first-frame mode, `f2v`,
/// which old user-edited files may still have, are skipped). `--- <title> ---` lines start a
/// template; its text runs until the next template or heading. Lines before the first template
/// (the intro) are ignored; templates before the first heading count as r2v. Empty templates are
/// skipped and duplicate ids get `-2`, `-3` suffixes.
pub fn parse_templates(text: &str) -> Vec<Template> {
    let text = normalize_text(text);
    let mut out: Vec<Template> = Vec::new();
    let mut section: Option<Mode> = Some(Mode::R2v);
    let mut current: Option<PendingTemplate<'_>> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("===") {
            finish_template(current.take(), &mut out);
            let heading = trimmed.trim_matches('=').trim();
            if !heading.is_empty() {
                section = match heading_mode(heading) {
                    HeadingMode::Mode(mode) => Some(mode),
                    HeadingMode::Removed | HeadingMode::None => None,
                };
            }
            continue;
        }
        if trimmed.starts_with("---") {
            finish_template(current.take(), &mut out);
            let title = trimmed.trim_matches('-').trim();
            if !title.is_empty() {
                current = section.map(|mode| PendingTemplate { title: title.to_string(), mode, lines: Vec::new() });
            }
            continue;
        }
        if let Some(pending) = current.as_mut() {
            pending.lines.push(line.trim_end());
        }
    }
    finish_template(current.take(), &mut out);
    out
}

fn finish_template(pending: Option<PendingTemplate<'_>>, out: &mut Vec<Template>) {
    let Some(pending) = pending else {
        return;
    };
    let text = pending.lines.join("\n").trim().to_string();
    if text.is_empty() {
        return;
    }
    let base = template_id(&pending.title);
    let mut id = base.clone();
    let mut n = 2;
    while out.iter().any(|t| t.id == id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    out.push(Template { id, title: pending.title, mode: pending.mode, text });
}

/// Words in a section heading that name a mode: `Some(mode)`, or `None` for the removed
/// first-frame mode (f2v), whose sections old user-edited library files may still have.
const MODE_KEYS: [(&str, Option<Mode>); 7] = [
    ("r2v", Some(Mode::R2v)),
    ("reference", Some(Mode::R2v)),
    ("f2v", None),
    ("i2v", None),
    ("fl2v", None),
    ("first frame", None),
    ("first-frame", None),
];

/// What a section heading names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadingMode {
    /// A mode (`r2v (use system prompt 2a)`).
    Mode(Mode),
    /// The removed first-frame mode (`f2v (use system prompt 2b)`): the section is left out.
    Removed,
    /// No mode (`length words`, `both modes`).
    None,
}

/// The mode a section heading names first (`r2v (use system prompt 2a)` -> r2v).
fn heading_mode(heading: &str) -> HeadingMode {
    let lower = heading.to_lowercase();
    MODE_KEYS
        .iter()
        .filter_map(|&(key, mode)| lower.find(key).map(|pos| (pos, mode)))
        .min_by_key(|&(pos, _)| pos)
        .map_or(HeadingMode::None, |(_, mode)| mode.map_or(HeadingMode::Removed, HeadingMode::Mode))
}

/// What a fixes section heading holds: `Some(Some(mode))` fixes for the one mode it names,
/// `Some(None)` fixes for any prompt (it names no mode, or r2v and f2v both), `None` fixes of the
/// removed first-frame mode only (left out).
fn fix_heading_mode(heading: &str) -> Option<Option<Mode>> {
    let lower = heading.to_lowercase();
    let named = |removed: bool| MODE_KEYS.iter().any(|&(key, m)| m.is_none() == removed && lower.contains(key));
    match (named(false), named(true)) {
        (true, false) => Some(Some(Mode::R2v)),
        (false, true) => None,
        _ => Some(None),
    }
}

/// A checklist section of the removed first-frame mode (`f2v prompt (workflow: ...)`), which old
/// user-edited checklists may still have: it names f2v, i2v or fl2v and not r2v.
fn names_removed_mode(section: &str) -> bool {
    let lower = section.to_lowercase();
    ["f2v", "i2v", "fl2v"].iter().any(|key| lower.contains(key)) && !lower.contains("r2v")
}

/// kebab-case id from a title; parenthetical remarks are left out when something else remains
/// (`Ref 1 is the exact first frame (turn the First-frame pin group ON in ComfyUI)` ->
/// `ref-1-is-the-exact-first-frame`).
fn template_id(title: &str) -> String {
    let mut depth = 0usize;
    let mut outside = String::new();
    for c in title.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            _ if depth == 0 => outside.push(c),
            _ => {}
        }
    }
    let id = kebab(&outside);
    if !id.is_empty() {
        return id;
    }
    let id = kebab(title);
    if id.is_empty() {
        "template".to_string()
    } else {
        id
    }
}

fn kebab(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        if c.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.extend(c.to_lowercase());
        } else {
            gap = true;
        }
    }
    out
}

/// Parse the follow-up fixes (see [`parse_fixes_by_mode`]).
pub fn parse_fixes(text: &str) -> Vec<String> {
    parse_fixes_by_mode(text).into_iter().map(|(_, fix)| fix).collect()
}

/// Parse the follow-up fixes with their mode (`None` = any prompt): every non-empty line, except
/// - `==== <heading> ====` lines, which start a section in the style of the templates text: a
///   heading that names r2v holds fixes for r2v, a heading that names only the removed
///   first-frame mode (`f2v`, in old user-edited files) holds fixes that are left out, any other
///   heading (`both modes`) fixes for any prompt; fixes before the first heading are for any,
/// - the intro paragraph when it opens with a title in capitals (`FOLLOW-UP FIXES - ...`);
///   when the whole text is one paragraph, only the title line is dropped,
/// - a closing one-line note paragraph (`If an answer goes badly wrong, ...`, `Note: ...`),
/// - comment lines starting with `#` or `//`.
///
/// List markers (`- `, `* `, `1. `) are removed.
pub fn parse_fixes_by_mode(text: &str) -> Vec<(Option<Mode>, String)> {
    let text = normalize_text(text);
    let mut paragraphs: Vec<Vec<(Option<Mode>, &str)>> = Vec::new();
    let mut current: Vec<(Option<Mode>, &str)> = Vec::new();
    let mut section: Option<Option<Mode>> = Some(None);
    for line in text.lines() {
        let trimmed = line.trim();
        let heading = trimmed.starts_with("===");
        if trimmed.is_empty() || heading {
            if !current.is_empty() {
                paragraphs.push(std::mem::take(&mut current));
            }
            if heading {
                section = fix_heading_mode(trimmed.trim_matches('=').trim());
            }
            continue;
        }
        if trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        if let Some(mode) = section {
            current.push((mode, trimmed));
        }
    }
    if !current.is_empty() {
        paragraphs.push(current);
    }

    let opens_with_title = paragraphs.first().and_then(|p| p.first()).is_some_and(|(_, line)| is_caps_title(line));
    if opens_with_title {
        if paragraphs.len() >= 2 {
            paragraphs.remove(0);
        } else if let Some(only) = paragraphs.first_mut() {
            while only.first().is_some_and(|(_, line)| is_caps_title(line)) {
                only.remove(0);
            }
        }
    }
    if paragraphs.len() >= 2 {
        let closing_note = paragraphs.last().is_some_and(|p| p.len() == 1 && is_note_line(p[0].1));
        if closing_note {
            paragraphs.pop();
        }
    }

    paragraphs
        .into_iter()
        .flatten()
        .map(|(mode, line)| (mode, strip_list_marker(line)))
        .filter(|(_, line)| !line.is_empty())
        .map(|(mode, line)| (mode, line.to_string()))
        .collect()
}

/// Parse the checklist into (section, item) pairs.
///
/// Lines starting with `[ ]` (also `[x]`, `[]`, `- [ ]`) are items; indented lines right after an
/// item continue it (joined with a space); any other non-empty line names the section of the
/// following items (a trailing `:` is dropped). The items of a section of the removed first-frame
/// mode (`f2v prompt ...`, in old user-edited checklists) are left out.
pub fn parse_checklist(text: &str) -> Vec<(String, String)> {
    let text = normalize_text(text);
    let mut out: Vec<(String, String)> = Vec::new();
    let mut section = String::new();
    let mut in_item = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            in_item = false;
            continue;
        }
        if let Some(item) = checklist_item(trimmed) {
            out.push((section.clone(), item.to_string()));
            in_item = true;
            continue;
        }
        let indented = line.starts_with(char::is_whitespace);
        if indented && in_item {
            if let Some((_, last)) = out.last_mut() {
                if !last.is_empty() {
                    last.push(' ');
                }
                last.push_str(trimmed);
            }
            continue;
        }
        section = trimmed.trim_end_matches(':').trim_end().to_string();
        in_item = false;
    }
    out.retain(|(section, item)| !item.is_empty() && !names_removed_mode(section));
    out
}

/// Text of a checklist item line, `None` for other lines.
fn checklist_item(trimmed: &str) -> Option<&str> {
    let line =
        trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix("* ")).map(str::trim_start).unwrap_or(trimmed);
    ["[ ]", "[x]", "[X]", "[]"].iter().find_map(|checkbox| line.strip_prefix(checkbox)).map(str::trim)
}

/// A title line in capitals: the part before ` - ` / `:` has 3+ letters, all upper case
/// (`FOLLOW-UP FIXES - send one ...`, `CHECKLIST BEFORE YOU PASTE ...`).
fn is_caps_title(line: &str) -> bool {
    let mut end = line.len();
    for sep in [" - ", " \u{2013} ", " \u{2014} ", ":"] {
        if let Some(pos) = line.find(sep) {
            end = end.min(pos);
        }
    }
    let letters: Vec<char> = line[..end].chars().filter(|c| c.is_alphabetic()).collect();
    letters.len() >= 3 && letters.iter().all(|c| c.is_uppercase())
}

/// Advice for the user rather than a fix (`If an answer goes badly wrong ...`, `Note: ...`).
fn is_note_line(line: &str) -> bool {
    let lower = line.to_lowercase();
    ["if ", "note:", "notes:", "note -", "tip:", "tips:", "remember"].iter().any(|prefix| lower.starts_with(prefix))
}

/// Remove a list marker (`- `, `* `, `• `, `+ `, `1. `, `2) `).
fn strip_list_marker(line: &str) -> &str {
    let line = line.trim_start();
    for marker in ["- ", "* ", "\u{2022} ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return rest.trim_start();
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&digits) {
        let rest = &line[digits..];
        if let Some(rest) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) {
            return rest.trim_start();
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh, empty temp folder for one test (never the real config dir).
    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bh3-library-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn system_prompt_examples_pass_the_check() {
        use crate::lint::{self, LintContext};
        let lib = Library::builtin();
        // The first EXAMPLE of a system prompt, without its `EXAMPLE (user: ...)` line.
        let example = |mode: Mode| {
            let text = lib.system_prompt(mode);
            let body = &text[text.find("EXAMPLE (user:").expect("example")..];
            let body = &body[body.find('\n').expect("example line") + 1..];
            body[..body.find("\n\nSTRICT:").unwrap_or(body.len())].to_string()
        };
        // The examples teach Bonsai the format and the length: they pass the check without a note.
        let r2v_ctx = LintContext {
            mode: Mode::R2v,
            duration_s: Some(6.0),
            ref_count: Some(2),
            first_frame_pinned: Some(false),
            ..LintContext::default()
        };
        let r2v = lint::lint(&example(Mode::R2v), &r2v_ctx);
        assert!(r2v.issues.is_empty(), "{:#?}", r2v.issues);
        assert!((350..=500).contains(&r2v.description_words), "{}", r2v.description_words);
        // The length tables name every length the builder offers, with its real length.
        for d in crate::lengths::DURATIONS {
            let entry = format!("{d}s={}", crate::lengths::format_real(d as f32));
            assert!(lib.system_prompt(Mode::R2v).contains(&entry), "{entry} missing from the system prompt");
            assert!(lib.text(LibraryItem::Checklist).contains(&entry), "{entry} missing from the checklist");
        }
    }

    #[test]
    fn builtin_has_every_item_unmodified() {
        let lib = Library::builtin();
        for &item in LibraryItem::all() {
            assert!(!lib.is_overridden(item), "{item:?}");
            assert_eq!(lib.text(item), normalize_text(item.default_text()));
            assert!(!lib.text(item).contains('\r'));
            assert!(!lib.text(item).trim().is_empty());
        }
        assert!(lib.system_prompt(Mode::R2v).starts_with("You write MiniMax H3 reference-to-video prompts"));
        assert!(lib.guide(Mode::R2v).starts_with("# H3 r2v prompt guide"));
        assert!(LibraryItem::all().iter().all(|item| !item.file_name().contains("f2v")), "f2v was removed");
        assert_eq!(Library::default(), lib);
    }

    #[test]
    fn item_ids_round_trip() {
        for &item in LibraryItem::all() {
            assert_eq!(LibraryItem::from_id(item.id()), Some(item));
            assert_eq!(LibraryItem::from_id(item.file_name()), Some(item));
            assert!(!item.description().is_empty());
        }
        assert_eq!(LibraryItem::from_id("SYSTEM_R2V"), Some(LibraryItem::SystemR2v));
        assert_eq!(LibraryItem::from_id("guide r2v"), Some(LibraryItem::GuideR2v));
        assert_eq!(LibraryItem::from_id("guide f2v"), None, "f2v was removed");
        assert_eq!(LibraryItem::from_id("nope"), None);
    }

    #[test]
    fn builtin_templates_parse() {
        let templates = Library::builtin().templates();
        assert_eq!(templates.len(), 10, "{templates:#?}");
        assert!(templates.iter().all(|t| t.mode == Mode::R2v));

        let first = &templates[0];
        assert_eq!(first.id, "1-photo-of-a-person");
        assert_eq!(first.title, "1 photo of a person");
        assert_eq!(
            first.text,
            "Ref 1: <age, hair, face, clothes>.\nPlace: <where the video happens, light, time of day>.\n\
             <6> s, <one take / N cuts>: <what she does, one continuous action>. Style: <film look / natural / ...>."
        );
        let ids: Vec<&str> = templates.iter().map(|t| t.id.as_str()).collect();
        for expected in
            ["person-place-photo", "style-mood-from-a-photo", "ref-1-is-the-exact-first-frame", "with-dialogue"]
        {
            assert!(ids.contains(&expected), "{expected} missing from {ids:?}");
        }
        let mut unique = ids.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "ids must be unique");

        let pinned = templates.iter().find(|t| t.id == "ref-1-is-the-exact-first-frame").map(|t| t.title.as_str());
        assert_eq!(pinned, Some("Ref 1 is the exact first frame (turn the First-frame pin group ON in ComfyUI)"));

        // Section boundaries: no heading, intro or "length words" text leaks into a template.
        for t in &templates {
            assert!(!t.text.contains("===="), "{}", t.id);
            assert!(!t.text.contains("---"), "{}", t.id);
            assert!(!t.text.contains("quick test"), "{}", t.id);
            assert!(!t.text.contains("REQUEST TEMPLATES"), "{}", t.id);
            assert_eq!(t.text.trim(), t.text, "{}", t.id);
        }
        let dialogue = templates.iter().find(|t| t.id == "with-dialogue").map(|t| t.text.as_str());
        assert_eq!(
            dialogue,
            Some("... <she> says \"<exact words>\". <he> answers \"<exact words>\". (the model adds the (S1)/(S2) IDs and <d> tags.)")
        );
        assert_eq!(templates.last().map(|t| t.id.as_str()), Some("with-dialogue"));
    }

    #[test]
    fn templates_parse_crlf_and_user_variants() {
        let text = "\u{feff}intro line\r\n--- loose block ---\r\nbefore any heading\r\n\
                    ======== r2v templates ========\r\n--- Same Title ---\r\nA\r\n\r\n--- Same Title ---\r\nB\r\n\
                    --- empty ---\r\n\r\n=== notes ===\r\n--- skipped ---\r\nnot a template\r\n\
                    ==== F2V (first frame), from an old file ====\r\n--- first frame only ---\r\nPicture 1: x.\r\n\
                    ==== Reference mode ====\r\n--- (only remarks) ---\r\nC\r\n";
        let templates = parse_templates(text);
        let summary: Vec<(&str, Mode, &str)> =
            templates.iter().map(|t| (t.id.as_str(), t.mode, t.text.as_str())).collect();
        assert_eq!(
            summary,
            vec![
                ("loose-block", Mode::R2v, "before any heading"),
                ("same-title", Mode::R2v, "A"),
                ("same-title-2", Mode::R2v, "B"),
                ("only-remarks", Mode::R2v, "C"),
            ]
        );
    }

    #[test]
    fn builtin_fixes_parse() {
        let lib = Library::builtin();
        let fixes = lib.fixes();
        assert_eq!(fixes.len(), 11, "{fixes:#?}");
        assert_eq!(fixes[0], "This is a single take: use only [Shot 1] and no times inside it.");
        assert!(fixes.contains(&"Remove the music (non_diegetic_music: N/A).".to_string()));
        for fix in &fixes {
            assert!(!fix.contains("FOLLOW-UP"), "{fix}");
            assert!(!fix.starts_with("Each costs") && !fix.starts_with("To switch"), "{fix}");
            assert!(!fix.starts_with("If an answer"), "{fix}");
            assert!(!fix.contains("===") && !fix.contains("Rewrite it as"), "{fix}");
        }

        // Every fix, in file order; none is written for the removed first-frame format.
        let r2v = lib.fixes_for(Mode::R2v);
        assert_eq!(r2v, fixes);
        assert_eq!(
            r2v[5],
            "Make the detailed_description longer (about 350 words): add light, fabric, hair movement, small gestures and the camera."
        );
        for fix in &r2v {
            assert!(!fix.contains("integrated_multimodal_description") && !fix.contains("Picture 2"), "{fix}");
        }
    }

    #[test]
    fn fixes_sections_pick_the_mode_and_skip_old_f2v_ones() {
        // An old user-edited file with an f2v section: its fixes are left out, not offered for r2v.
        let text = "MY FIXES - mine\n\nShared before any heading.\n=== r2v only ===\nR one.\n- R two.\n\n\
                    ==== F2V (first frame) ====\nF one.\n==== i2va ====\nF two.\n==== r2v and f2v ====\nBoth again.\n\
                    ==== notes ====\nNo mode.";
        assert_eq!(
            parse_fixes_by_mode(text),
            vec![
                (None, "Shared before any heading.".to_string()),
                (Some(Mode::R2v), "R one.".to_string()),
                (Some(Mode::R2v), "R two.".to_string()),
                (None, "Both again.".to_string()),
                (None, "No mode.".to_string()),
            ]
        );
        let mut lib = Library::builtin();
        lib.texts.insert(LibraryItem::Fixes, text.to_string());
        assert_eq!(lib.fixes().len(), 5);
        assert_eq!(lib.fixes_for(Mode::R2v), lib.fixes());
        // Without headings every fix is offered.
        lib.texts.insert(LibraryItem::Fixes, "Make it rain.\nAdd a red umbrella.\n".to_string());
        assert_eq!(lib.fixes_for(Mode::R2v), vec!["Make it rain.", "Add a red umbrella."]);
    }

    #[test]
    fn fixes_parse_user_variants() {
        // No header, list markers, comments and CRLF.
        let text = "- Make it longer.\r\n# my own note\r\n* Remove the music.\r\n2. Add a smile.\r\n";
        assert_eq!(parse_fixes(text), vec!["Make it longer.", "Remove the music.", "Add a smile."]);
        // Header line directly above the fixes (one paragraph): only the title is dropped.
        assert_eq!(
            parse_fixes("MY FIXES\nMake it longer.\nUse a film look."),
            vec!["Make it longer.", "Use a film look."]
        );
        // A last paragraph that is a fix, not a note, is kept.
        assert_eq!(parse_fixes("Make it longer.\n\nUse a film look."), vec!["Make it longer.", "Use a film look."]);
        // Fixes that start with an abbreviation are not titles.
        assert_eq!(
            parse_fixes("R2V line: keep it exact.\nOK, now make it longer."),
            vec!["R2V line: keep it exact.", "OK, now make it longer."]
        );
        assert!(parse_fixes("").is_empty());
    }

    #[test]
    fn builtin_checklist_parse() {
        let items = Library::builtin().checklist_items();
        assert_eq!(items.len(), 12, "{items:#?}");
        let r2v_section = r"r2v prompt (workflow: 1 - Jiggle (use these)\minimaxh3_r2v jiggle (original layout).json)";
        assert_eq!(items[0].0, r2v_section);
        assert_eq!(
            items[0].1,
            "6 sections: subject_definitions, summary, retention_analysis, detailed_description, overall_soundscape, non_diegetic_music"
        );
        let mut sections: Vec<&str> = items.iter().map(|(s, _)| s.as_str()).collect();
        sections.dedup();
        assert_eq!(sections, vec![r2v_section, "ComfyUI settings"]);
        assert!(items.iter().all(|(s, i)| !s.starts_with("CHECKLIST") && !i.starts_with("[ ]")));
    }

    #[test]
    fn checklist_parse_user_variants() {
        let text = "Before:\r\n- [ ] one\r\n  more of one\r\n[x] two\r\n\r\n   not a continuation\r\n[ ]\r\n    filled later\r\n[] three";
        assert_eq!(
            parse_checklist(text),
            vec![
                ("Before".to_string(), "one more of one".to_string()),
                ("Before".to_string(), "two".to_string()),
                ("not a continuation".to_string(), "filled later".to_string()),
                ("not a continuation".to_string(), "three".to_string()),
            ]
        );
        // An old user-edited checklist with an f2v section: its items are left out.
        let old = "r2v prompt\n[ ] six sections\n\nf2v prompt (minimaxh3_f2v.json)\n[ ] line 1 = \"For the target video ...\"\n\
                   [ ] no <Subject>\n\nComfyUI settings\n[ ] Duration box\n";
        assert_eq!(
            parse_checklist(old),
            vec![
                ("r2v prompt".to_string(), "six sections".to_string()),
                ("ComfyUI settings".to_string(), "Duration box".to_string()),
            ]
        );
    }

    #[test]
    fn overrides_load_set_and_reset_in_temp_dir() {
        let dir = temp_dir("overrides");
        std::fs::create_dir_all(&dir).unwrap();
        // A Notepad-style file: BOM + CRLF.
        std::fs::write(
            override_path_in(&dir, LibraryItem::Fixes),
            b"\xEF\xBB\xBFMY FIXES\r\n\r\nFix one.\r\nFix two.\r\n",
        )
        .unwrap();
        // Blank override files are ignored.
        std::fs::write(override_path_in(&dir, LibraryItem::Checklist), "  \r\n").unwrap();
        // An override equal to the built-in text (CRLF copy) is not an edit.
        let crlf_guide = normalize_text(LibraryItem::GuideR2v.default_text()).replace('\n', "\r\n");
        std::fs::write(override_path_in(&dir, LibraryItem::GuideR2v), crlf_guide).unwrap();
        // An old override of the removed f2v system prompt is ignored.
        std::fs::write(dir.join("system_f2v.txt"), "Old f2v system prompt.").unwrap();

        let mut lib = Library::load_from(&dir);
        assert!(lib.is_overridden(LibraryItem::Fixes));
        assert_eq!(lib.text(LibraryItem::Fixes), "MY FIXES\n\nFix one.\nFix two.\n");
        assert_eq!(lib.fixes(), vec!["Fix one.", "Fix two."]);
        assert!(!lib.is_overridden(LibraryItem::Checklist));
        assert_eq!(lib.text(LibraryItem::Checklist), normalize_text(LibraryItem::Checklist.default_text()));
        assert!(!lib.is_overridden(LibraryItem::GuideR2v));
        assert!(LibraryItem::all().iter().all(|&item| !lib.text(item).contains("Old f2v system prompt")));
        assert!(!lib.is_overridden(LibraryItem::SystemR2v));

        // set_text writes the override (normalised) and a reload sees it.
        lib.set_text_in(&dir, LibraryItem::SystemR2v, "Custom system prompt.\r\nLine two.".to_string()).unwrap();
        assert!(lib.is_overridden(LibraryItem::SystemR2v));
        assert_eq!(lib.system_prompt(Mode::R2v), "Custom system prompt.\nLine two.");
        let on_disk = std::fs::read_to_string(override_path_in(&dir, LibraryItem::SystemR2v)).unwrap();
        assert_eq!(on_disk, "Custom system prompt.\nLine two.");
        let reloaded = Library::load_from(&dir);
        assert_eq!(reloaded.system_prompt(Mode::R2v), "Custom system prompt.\nLine two.");
        assert!(reloaded.is_overridden(LibraryItem::SystemR2v));

        // Saving the built-in text (even without its final newline) or a blank text resets.
        let builtin = normalize_text(LibraryItem::SystemR2v.default_text()).trim_end().to_string();
        lib.set_text_in(&dir, LibraryItem::SystemR2v, builtin).unwrap();
        assert!(!lib.is_overridden(LibraryItem::SystemR2v));
        assert!(!override_path_in(&dir, LibraryItem::SystemR2v).exists());
        lib.set_text_in(&dir, LibraryItem::Fixes, "   ".to_string()).unwrap();
        assert!(!lib.is_overridden(LibraryItem::Fixes));
        assert!(!override_path_in(&dir, LibraryItem::Fixes).exists());
        assert_eq!(lib.fixes().len(), 11);

        // reset deletes the file; resetting again (no file) is fine.
        lib.set_text_in(&dir, LibraryItem::Templates, "--- mine ---\nRef 1: me.".to_string()).unwrap();
        assert_eq!(lib.templates().len(), 1);
        lib.reset_in(&dir, LibraryItem::Templates).unwrap();
        assert!(!override_path_in(&dir, LibraryItem::Templates).exists());
        assert_eq!(lib.templates().len(), 10);
        lib.reset_in(&dir, LibraryItem::Templates).unwrap();
        assert_eq!(Library::load_from(&dir).text(LibraryItem::Templates), lib.text(LibraryItem::Templates));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_dir_gives_builtins_and_utf16_overrides_decode() {
        let dir = temp_dir("utf16");
        assert_eq!(Library::load_from(&dir), Library::builtin());
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = vec![0xFF, 0xFE];
        for unit in "Fix \u{2014} one.\r\n".encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(override_path_in(&dir, LibraryItem::Fixes), bytes).unwrap();
        let lib = Library::load_from(&dir);
        assert_eq!(lib.fixes(), vec!["Fix \u{2014} one."]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
