//! Checks a written H3 prompt against the official guides (and the laptop rules).
//!
//! r2v (reference mode) rules - see `assets/library/guide_r2v.md`:
//! - six sections in this order, each written as `name:` on its own line (NOT markdown like
//!   `**subject_definitions**`): subject_definitions, summary, retention_analysis,
//!   detailed_description, overall_soundscape, non_diegetic_music.
//! - summary starts with a task tag: `[reference generation]`, `[keyframe completion]` or both
//!   joined with ` + ` (`video editing`, `video continuation`, `audio reuse`... are errors here:
//!   this app's reference video only guides shots, camera and movement, and it has no audio).
//! - `[keyframe completion]`, `<Picture N> is the first frame`, `the shot begins from <Picture N>`
//!   only when a picture is a real frame (context `first_frame_pinned`).
//! - `<Picture N>` numbers must not exceed the reference count (max 9).
//! - retention lines: `<Subject N> (appears in [Shot 1], ...): marker - ...` with marker in
//!   fully_preserved | partially_preserved | attribute_transfer | weak_reference;
//!   `<Picture N> ([Shot 1] first frame): marker - ...`; no `(S1)` speaker ids in this section.
//! - detailed_description: style sentence(s) before `[Shot 1]` (should start "The target video is");
//!   `[Shot 1]` has no time; later shots open with `[Shot N] At MM:SS.mmm,`; times strictly
//!   increase and stay inside the real clip length; no `At MM:SS` / `Around 00:05` inside a shot;
//!   350-500 words is the guide's target (warning below 200, info below 350).
//! - each `<Subject N>` used later must be defined in subject_definitions.
//! - a reference video (context `video`, [`crate::video`]): only `<Video 1>`, cited; its line
//!   `<Video 1> (cut and pacing structure): weak_reference - ...` is a retention line; one
//!   `[Shot N]` per shot of the video at its cut time (within [`crate::video::CUT_TOLERANCE_S`]);
//!   a motion or camera reference never defines a person from `<Video 1>`, a motion reference says
//!   that its person is someone else, a recreation defines its person from `<Video 1>`.
//! - overall_soundscape 1-4 sentences, non_diegetic_music 1-3 sentences or `N/A`.
//!
//! The first-frame mode (f2v: I2VA / FL2VA) was removed on 2026-11-16; text of that format pasted
//! into an r2v prompt is reported (`f2v-words-in-r2v`).
//!
//! Also: LoRA triggers of the context ([`LintContext::lora_triggers`]) must appear word for word
//! (see [`crate::lora::find_trigger`]); `No subtitles, captions, text, watermarks or logos.`
//! recommended (info; an app rule, not in the official guides); a `[Shot N]` opens a shot only at a line or sentence start (others are
//! references); quoted on-screen text may hold times; dialogue must use
//! `<d>[Language] ...</d>` with a speaker id `(S1)` before it.
//!
//! # Issue codes
//!
//! Codes are stable (scripts and the CLI's `--json` output match on them). Score = 100 - 25 per
//! error - 8 per warning - 2 per info, floored at 0. Facts missing from the [`LintContext`] skip
//! the checks that need them.
//!
//! | Code | Severity | Meaning |
//! |---|---|---|
//! | `empty-prompt` | error | nothing to check |
//! | `internal` | error | the checker itself could not run |
//! | `markdown-headings` | error | `**summary**` / `### summary` instead of `summary:` (sections are still parsed) |
//! | `missing-section` | error | a required section / field is missing |
//! | `duplicate-section` | error | a section appears twice |
//! | `section-order` | error | sections are not in the required order |
//! | `empty-section` | error | a section has no text |
//! | `text-before-sections` | warning | lead-in text before the first section |
//! | `text-after-sections` | warning | notes after the last section, separated by a blank line |
//! | `prompt-cut-off` | warning | the last section stops mid-sentence (a cut or half-pasted prompt) |
//! | `missing-task-tag` | error | summary does not start with a `[task]` tag |
//! | `bad-task-tag` | error | unknown or repeated tag, or a video editing / continuation / audio tag |
//! | `keyframe-without-frame` | error | keyframe tag / "is the first frame" / "begins from <Picture" with the First-frame pin off |
//! | `pinned-frame-not-used` | warning | Ref 1 is pinned but the tag / first-frame line / "begins from" is missing |
//! | `first-frame-picture` | error | the first frame is a picture other than `<Picture 1>` |
//! | `keyframe-tag-unused` | warning | `[keyframe completion]` but no picture is named as a frame |
//! | `picture-out-of-range` | error | `<Picture N>` above the loaded pictures (or 0, or above 9) |
//! | `unused-picture` | warning | a loaded picture is never cited |
//! | `no-subjects` | error | subject_definitions defines no `<Subject N>` |
//! | `undefined-subject` | error | `<Subject N>` used but not defined |
//! | `unused-subject` | info | a defined subject never appears in detailed_description |
//! | `missing-retention` | warning | a defined label has no retention_analysis line |
//! | `retention-format` | warning | not `<Subject N> (appears in [Shot 1]): marker - ...` |
//! | `bad-retention-marker` | error | marker is not fully_preserved / partially_preserved / attribute_transfer / weak_reference |
//! | `speaker-id-in-retention` | error | `(S1)` ids in retention_analysis |
//! | `unknown-shot` | warning | `[Shot N]` cited (r2v sections, or a reference inside the description) but there is no such shot |
//! | `shot-count-mismatch` | warning | the summary's shot count differs from the description |
//! | `missing-style-sentence` | warning | no style sentence before `[Shot 1]` |
//! | `style-sentence-start` | info | the style sentence does not start "The target video is" |
//! | `missing-shot-1` | error | no `[Shot 1]` in the description |
//! | `shot-numbering` | error | shots are not numbered 1, 2, 3 ... |
//! | `shot1-time` | error | `[Shot 1]` has a time |
//! | `shot-time-missing` | error | a later shot has no time |
//! | `shot-time-format` | error | a later shot's time is not `At MM:SS.mmm,` (e.g. `Around 00:05.000`) |
//! | `shot-time-order` | error | shot times do not increase |
//! | `shot-time-past-end` | error | a shot time is at or past the real clip length |
//! | `short-shot` | info | a shot lasts under 1 s |
//! | `many-cuts` | info | more cuts than [`crate::lengths::suggested_max_cuts`] |
//! | `time-inside-shot` | warning | a time inside a shot ("At 00:01.200, she ...") |
//! | `cut-without-shot` | warning | "cuts to" inside a shot instead of a new `[Shot N]` |
//! | `single-take-with-shots` | error | "single continuous take" / "one take" (or "no cuts" in the summary / style text) but more than one shot |
//! | `description-short` | warning | description under 200 words |
//! | `description-below-target` | info | under 350 words |
//! | `description-long` | info | over 600 words |
//! | `description-too-long` | warning | over twice that (1,200 words) |
//! | `no-subtitles-line` | info | "No subtitles, captions, text, watermarks or logos." (this app's rule) is missing |
//! | `soundscape-long` | info | overall_soundscape over 4 sentences |
//! | `music-long` | info | non_diegetic_music over 3 sentences |
//! | `dialogue-in-soundscape` | warning | speech in overall_soundscape |
//! | `dialogue-unclosed` | error | `<d>` without `</d>` |
//! | `dialogue-language` | warning | `<d>` without a `[Language]` tag |
//! | `dialogue-speaker` | warning | `<d>` without a `(S1)` id before it |
//! | `dialogue-not-tagged` | warning | quoted speech (`she says "..."`) outside `<d>` (not `a sign that says "..."`) |
//! | `f2v-words-in-r2v` | error | a field or alignment line of the removed first-frame (f2v) format |
//! | `lora-trigger-missing` | error | a LoRA trigger of the context is not in the prompt word for word |
//! | `lora-trigger-altered` | warning | a LoRA trigger is there only with other case or apostrophes |
//! | `video-out-of-range` | error | a reference video is loaded and `<Video N>` is not `<Video 1>` |
//! | `unused-video` | warning | a reference video is loaded but `<Video 1>` is never cited |
//! | `video-shot-count` | warning | the description has a different number of shots than the video |
//! | `video-cut-time` | warning | a shot's time is more than 0.25 s from the video's cut |
//! | `video-person-as-subject` | warning | motion / camera reference: a person is defined from `<Video 1>` |
//! | `video-person-not-excluded` | warning | motion reference: nothing says the person in `<Video 1>` is someone else |
//! | `video-subject-missing` | warning | recreation: no `<Subject N>` comes from `<Video 1>` |

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::gen::Mode;
use crate::lengths;
use crate::lora::{self, TriggerMatch};
use crate::video::{VideoFacts, VideoRole, CUT_TOLERANCE_S};

/// How bad a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Breaks the H3 format: fix before rendering.
    Error,
    /// Likely to hurt the video.
    Warning,
    /// A hint from the guides.
    Info,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LintIssue {
    pub severity: Severity,
    /// Stable kebab-case id, e.g. `missing-section`, `markdown-headings`, `keyframe-without-frame`.
    pub code: String,
    pub message: String,
    /// 1-based line number when it applies.
    pub line: Option<usize>,
}

/// What the prompt is for (all optional: unknown facts skip their checks).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LintContext {
    pub mode: Mode,
    /// Requested duration in seconds (real length is derived).
    pub duration_s: Option<f32>,
    /// Number of reference images loaded.
    pub ref_count: Option<usize>,
    /// Ref 1 is pinned as the first frame (First-frame pin ON).
    pub first_frame_pinned: Option<bool>,
    /// Trigger phrases of the LoRAs in use ([`crate::lora`]): each must be in the prompt word for
    /// word. Empty = no LoRAs (nothing to check).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lora_triggers: Vec<String>,
    /// The reference video (`<Video 1>`): its role and shot starts ([`crate::video`]).
    /// `None`: no video, or unknown (the video checks are skipped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoFacts>,
}

/// A shot found in the description.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotInfo {
    pub number: u32,
    /// Cut time in seconds (`None` for `[Shot 1]`).
    pub time_s: Option<f32>,
    pub words: usize,
}

/// Full result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LintReport {
    pub mode: Mode,
    /// No errors.
    pub ok: bool,
    /// 100 minus 25 per error, 8 per warning, 2 per info (floored at 0).
    pub score: u8,
    pub word_count: usize,
    /// Words in detailed_description.
    pub description_words: usize,
    pub shots: Vec<ShotInfo>,
    pub issues: Vec<LintIssue>,
}

impl LintReport {
    /// Number of error issues.
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| i.severity == Severity::Error).count()
    }
    /// Number of warning issues.
    pub fn warnings(&self) -> usize {
        self.issues.iter().filter(|i| i.severity == Severity::Warning).count()
    }
    /// e.g. `score 84 - 0 errors, 2 warnings`.
    pub fn summary(&self) -> String {
        format!("score {} - {} errors, {} warnings", self.score, self.errors(), self.warnings())
    }
}

/// The six r2v sections, in the required order.
pub const R2V_SECTIONS: [&str; 6] = [
    "subject_definitions",
    "summary",
    "retention_analysis",
    "detailed_description",
    "overall_soundscape",
    "non_diegetic_music",
];

/// The four retention markers of the reference guide.
pub const RETENTION_MARKERS: [&str; 4] =
    ["fully_preserved", "partially_preserved", "attribute_transfer", "weak_reference"];

/// The no-text sentence this app's system prompts and checklist ask for, so H3 adds no captions or
/// logos. It is an app rule: the official guides only say to quote text that is visible on screen.
pub const NO_TEXT_LINE: &str = "No subtitles, captions, text, watermarks or logos.";

/// All section names the parser recognises.
const SECTION_NAMES: [&str; 6] = R2V_SECTIONS;

/// Lint `text` as a prompt of `ctx.mode`.
pub fn lint(text: &str, ctx: &LintContext) -> LintReport {
    let mut report = LintReport {
        mode: ctx.mode,
        ok: true,
        score: 100,
        word_count: word_count(text),
        description_words: 0,
        shots: Vec::new(),
        issues: Vec::new(),
    };
    let re = match patterns() {
        Ok(re) => re,
        Err(err) => {
            report.issues.push(new_issue(
                Severity::Error,
                "internal",
                format!("the checker could not start: {err}"),
                None,
            ));
            return finish(report);
        }
    };
    if text.trim().is_empty() {
        report.issues.push(new_issue(Severity::Error, "empty-prompt", "the prompt is empty".to_string(), None));
        return finish(report);
    }
    let sections = parse_sections(text, re);
    let mut linter = Linter::new(text, ctx, re);
    let (description_words, shots) = linter.r2v(&sections);
    linter.cut_off(&sections);
    linter.lora_triggers();
    report.description_words = description_words;
    report.shots = shots;
    report.issues = linter.issues;
    finish(report)
}

/// Sort issues (errors first, then by line) and compute score / ok.
fn finish(mut report: LintReport) -> LintReport {
    report.issues.sort_by_key(|i| (i.severity, i.line.unwrap_or(usize::MAX)));
    let count = |sev: Severity| report.issues.iter().filter(|i| i.severity == sev).count();
    let (errors, warnings, infos) = (count(Severity::Error), count(Severity::Warning), count(Severity::Info));
    let penalty = errors * 25 + warnings * 8 + infos * 2;
    report.score = u8::try_from(100usize.saturating_sub(penalty)).unwrap_or(0);
    report.ok = errors == 0;
    report
}

fn new_issue(severity: Severity, code: &str, message: String, line: Option<usize>) -> LintIssue {
    LintIssue { severity, code: code.to_string(), message, line }
}

// ---------------------------------------------------------------------------------------------
// Patterns

struct Patterns {
    header: Regex,
    subject: Regex,
    subject_def: Regex,
    picture: Regex,
    picture_line: Regex,
    video: Regex,
    video_line: Regex,
    not_shown: Regex,
    first_frame_line: Regex,
    begins_from: Regex,
    other_frame: Regex,
    task_tag: Regex,
    retention: Regex,
    marker: Regex,
    speaker: Regex,
    shot: Regex,
    strict_time: Regex,
    loose_time: Regex,
    inner_time: Regex,
    single_take: Regex,
    no_cuts: Regex,
    shot_count: Regex,
    lang_tag: Regex,
    untagged_speech: Regex,
    cut_words: Regex,
    f2v_words: Regex,
}

impl Patterns {
    fn compile() -> Result<Self, regex::Error> {
        Ok(Self {
            header: Regex::new(
                r"(?i)^[ \t]*(?P<pre>#{1,6}[ \t]*|\*\*|__)?[ \t]*(?P<name>subject_definitions|summary|retention_analysis|detailed_description|overall_soundscape|non_diegetic_music)[ \t]*(?P<post>\*\*|__)?[ \t]*(?P<colon>:)?[ \t]*(?P<post2>\*\*|__)?[ \t]*(?P<rest>.*?)[ \t]*$",
            )?,
            subject: Regex::new(r"<Subject\s*(\d+)>")?,
            subject_def: Regex::new(r"(?m)^[ \t]*(?:[-*][ \t]*)?<Subject\s*(\d+)>|<Subject\s*(\d+)>\s+(?:is|are)\b")?,
            picture: Regex::new(r"\bPicture\s*(\d+)")?,
            picture_line: Regex::new(r"(?m)^[ \t]*(?:[-*][ \t]*)?<Picture\s*(\d+)>")?,
            video: Regex::new(r"<Video\s*(\d+)>")?,
            video_line: Regex::new(r"(?m)^[ \t]*(?:[-*][ \t]*)?<Video\s*(\d+)>")?,
            not_shown: Regex::new(
                r"(?i)\b(?:different|another|other|separate)\s+(?:person|woman|man|girl|boy|individual|dancer|model|people)\b|\bsomeone\s+else\b|\b(?:does|do)\s+not\s+appear\b|\bnever\s+appears?\b|\bnot\s+(?:the\s+same|shown|visible)\b|\bonly\s+(?:a\s+)?(?:reference|guide)\s+for\b",
            )?,
            first_frame_line: Regex::new(r"(?i)<Picture\s*(\d+)>\s+is\s+the\s+first\s+frame")?,
            begins_from: Regex::new(
                r"(?i)\b(?:begins?|starts?|opens?)\s+(?:exactly\s+)?(?:from|on|with)\s+<Picture\s*(\d+)>",
            )?,
            other_frame: Regex::new(
                r"(?i)<Picture\s*\d+>\s+is\s+(?:the|a)\s+(?:keyframe|key\s+frame|last\s+frame|final\s+frame|edited\s+keyframe)|keyframe\s+corresponds\s+to\s+<Picture|\bends\s+on\s+<Picture",
            )?,
            task_tag: Regex::new(r"^\[([^\]\n]*)\]")?,
            retention: Regex::new(
                r"^[ \t]*(?:[-*][ \t]*)?<(Subject|Picture|Video)\s*(\d+)>[ \t]*(\([^)\n]*\))?[ \t]*:?[ \t]*(.*)$",
            )?,
            marker: Regex::new(r"^([A-Za-z][A-Za-z_ ]*?)[ \t]*(?:[-–—:;,.(]|$)")?,
            speaker: Regex::new(r"\(S\d+\)")?,
            shot: Regex::new(r"(?i)\[Shot\s*(\d+)\]")?,
            strict_time: Regex::new(r"^[ \t]*At[ \t]+(\d{2}:\d{2}\.\d{3}),")?,
            loose_time: Regex::new(
                r"(?i)^[ \t]*[(\[]?[ \t]*(?:(?:at|around|from|about|approximately|approx\.?|by|after|~)[ \t]*)?(\d{1,2}:\d{2}(?:[.,]\d{1,3})?|\d+(?:\.\d+)?[ \t]*(?:s|sec|secs|seconds)\b)[)\]]?,?",
            )?,
            inner_time: Regex::new(
                r"(?i)\b\d{1,2}:\d{2}(?:[.,]\d{1,3})?\b|\b(?:at|around|by|until|after)\s+(?:the\s+)?\d+(?:\.\d+)?\s*(?:s|sec|secs|seconds)\b",
            )?,
            single_take: Regex::new(
                r"(?i)\b(?:single[\s-]+(?:continuous[\s-]+|unbroken[\s-]+)?(?:take|shot)|one[\s-]+(?:single[\s-]+)?(?:continuous[\s-]+|unbroken[\s-]+)?take|continuous[\s-]+single[\s-]+take|unbroken[\s-]+(?:take|shot))\b",
            )?,
            no_cuts: Regex::new(r"(?i)\b(?:no[\s-]+cuts?|without[\s-]+(?:any[\s-]+)?(?:cuts?|cutting))\b")?,
            shot_count: Regex::new(
                r"(?i)\b(?:in|across|over|with)\s+(one|two|three|four|five|six|seven|eight|nine|ten|\d+)\s+(?:separate\s+|distinct\s+)?shots?\b|\b(one|two|three|four|five|six|seven|eight|nine|ten|\d+)-shot\s+(?:[a-z]+\s+){0,2}?(?:scene|sequence|video|clip|edit|montage|story)\b",
            )?,
            lang_tag: Regex::new(r"^\s*\[[^\]\n]{1,40}\]")?,
            untagged_speech: Regex::new(
                r#"(?i)\b(?:says|said|asks|asked|answers|answered|replies|replied|whispers|whispered|shouts|shouted)\b[^"“<\n.]{0,30}["“][^"”\n]{1,300}["”]"#,
            )?,
            cut_words: Regex::new(r"(?i)\bcuts?\s+(?:back\s+)?to\b|\b(?:hard|jump)\s+cut\b")?,
            f2v_words: Regex::new(
                r"(?im)\bintegrated_multimodal_description\b|^[ \t]*For the target video, at 0\.00 seconds|^[ \t]*How the reference pictures align",
            )?,
        })
    }
}

/// Compiled once; an error here is a bug in a pattern above (covered by a unit test).
fn patterns() -> Result<&'static Patterns, String> {
    static PATTERNS: OnceLock<Result<Patterns, String>> = OnceLock::new();
    match PATTERNS.get_or_init(|| Patterns::compile().map_err(|e| e.to_string())) {
        Ok(p) => Ok(p),
        Err(e) => Err(e.clone()),
    }
}

// ---------------------------------------------------------------------------------------------
// Sections

/// A section found in the text. Offsets are byte offsets into the whole prompt.
#[derive(Debug, Clone)]
struct Section {
    name: &'static str,
    /// 1-based line of the heading.
    line: usize,
    /// Offset of the heading line.
    header: usize,
    /// Content range (inline text after `name:` included).
    start: usize,
    end: usize,
    markdown: bool,
}

/// Find headings (`name:`, `name: text`, `**name**`, `### name` ...) of all known sections.
fn parse_sections(text: &str, re: &Patterns) -> Vec<Section> {
    let mut out: Vec<Section> = Vec::new();
    let mut offset = 0;
    for (idx, raw) in text.split_inclusive('\n').enumerate() {
        let line = raw.trim_end_matches(['\n', '\r']);
        if let Some(c) = re.header.captures(line) {
            let pre = c.name("pre").is_some();
            let post = c.name("post").is_some() || c.name("post2").is_some();
            let colon = c.name("colon").is_some();
            let rest = c.name("rest").filter(|m| !m.as_str().is_empty());
            let name =
                c.name("name").and_then(|m| SECTION_NAMES.iter().copied().find(|n| n.eq_ignore_ascii_case(m.as_str())));
            if let (Some(name), true) = (name, colon || post || (pre && rest.is_none())) {
                if let Some(prev) = out.last_mut() {
                    prev.end = offset;
                }
                let start = rest.map_or(offset + raw.len(), |m| offset + m.start());
                out.push(Section {
                    name,
                    line: idx + 1,
                    header: offset,
                    start,
                    end: text.len(),
                    markdown: pre || post,
                });
            }
        }
        offset += raw.len();
    }
    out
}

fn find_section<'s>(sections: &'s [Section], name: &str) -> Option<&'s Section> {
    sections.iter().find(|s| s.name == name)
}

// ---------------------------------------------------------------------------------------------
// The checker

struct Linter<'a> {
    text: &'a str,
    ctx: &'a LintContext,
    re: &'static Patterns,
    line_starts: Vec<usize>,
    issues: Vec<LintIssue>,
}

impl<'a> Linter<'a> {
    fn new(text: &'a str, ctx: &'a LintContext, re: &'static Patterns) -> Self {
        let mut line_starts = vec![0];
        line_starts.extend(text.match_indices('\n').map(|(i, _)| i + 1));
        Self { text, ctx, re, line_starts, issues: Vec::new() }
    }

    fn line_of(&self, offset: usize) -> usize {
        self.line_starts.partition_point(|&s| s <= offset).max(1)
    }

    fn push(&mut self, severity: Severity, code: &str, message: impl Into<String>, offset: Option<usize>) {
        let line = offset.map(|o| self.line_of(o));
        self.issues.push(new_issue(severity, code, message.into(), line));
    }
    fn error(&mut self, code: &str, message: impl Into<String>, offset: Option<usize>) {
        self.push(Severity::Error, code, message, offset);
    }
    fn warn(&mut self, code: &str, message: impl Into<String>, offset: Option<usize>) {
        self.push(Severity::Warning, code, message, offset);
    }
    fn info(&mut self, code: &str, message: impl Into<String>, offset: Option<usize>) {
        self.push(Severity::Info, code, message, offset);
    }

    /// Content of a section.
    fn body(&self, s: &Section) -> &'a str {
        let text: &'a str = self.text;
        &text[s.start..s.end]
    }

    // ----- r2v ----------------------------------------------------------------------------

    fn r2v(&mut self, sections: &[Section]) -> (usize, Vec<ShotInfo>) {
        let (text, re) = (self.text, self.re);
        self.structure(sections, &R2V_SECTIONS);
        if let Some(m) = re.f2v_words.find(text) {
            let msg = format!(
                "\"{}\" belongs to the removed first-frame (f2v) format; prompts use the six r2v sections only",
                snippet(m.as_str())
            );
            self.error("f2v-words-in-r2v", msg, Some(m.start()));
        }
        self.text_before(sections);
        let defs = find_section(sections, "subject_definitions");
        let summary = find_section(sections, "summary");
        let retention = find_section(sections, "retention_analysis");
        let desc = find_section(sections, "detailed_description");

        // Subjects, picture and video lines.
        let mut defined = BTreeSet::new();
        let mut picture_lines = BTreeMap::new();
        let mut video_lines = BTreeMap::new();
        if let Some(d) = defs {
            let body = self.body(d);
            for c in re.subject_def.captures_iter(body) {
                if let Some(n) = c.get(1).or_else(|| c.get(2)).and_then(|m| m.as_str().parse::<u32>().ok()) {
                    defined.insert(n);
                }
            }
            for (offset, n) in numbered_matches(&re.picture_line, body) {
                picture_lines.entry(n).or_insert(d.start + offset);
            }
            for (offset, n) in numbered_matches(&re.video_line, body) {
                video_lines.entry(n).or_insert(d.start + offset);
            }
            if !body.trim().is_empty() && defined.is_empty() && picture_lines.is_empty() && video_lines.is_empty() {
                let msg = "subject_definitions defines no <Subject N>: write \"<Subject 1> is the woman in <Picture 1>, ...\"";
                self.error("no-subjects", msg, Some(d.header));
            }
            let mut reported = BTreeSet::new();
            for (offset, n) in numbered_matches(&re.subject, text) {
                let inside_defs = offset >= d.start && offset < d.end;
                if !inside_defs && !defined.contains(&n) && reported.insert(n) {
                    let msg = format!("<Subject {n}> is used but not defined in subject_definitions");
                    self.error("undefined-subject", msg, Some(offset));
                }
            }
        }

        // Summary task tag.
        let mut keyframe_tag = false;
        let mut tag_offset = None;
        if let Some(s) = summary {
            let body = self.body(s);
            let lead = body.trim_start();
            if !lead.is_empty() {
                let lead_offset = s.start + (body.len() - lead.len());
                tag_offset = Some(lead_offset);
                keyframe_tag = self.task_tags(lead, lead_offset);
            }
        }
        self.frame_rules(keyframe_tag, tag_offset);
        self.pictures();
        if let Some(r) = retention {
            self.retention(r, &defined, &picture_lines, &video_lines);
        }

        let (words, shots) = match desc {
            Some(d) => self.r2v_description(d),
            None => (0, Vec::new()),
        };

        if let Some(d) = desc {
            let used: BTreeSet<u32> = numbered_matches(&re.subject, self.body(d)).into_iter().map(|(_, n)| n).collect();
            for n in defined.iter().filter(|n| !used.contains(n)) {
                let msg = format!("<Subject {n}> is defined but never appears in detailed_description");
                self.info("unused-subject", msg, defs.map(|s| s.header));
            }
        }
        let max_shot = shots.iter().map(|s| s.number).max().unwrap_or(0);
        if max_shot > 0 {
            let mut reported = BTreeSet::new();
            for s in [defs, summary, retention].into_iter().flatten() {
                for (offset, n) in numbered_matches(&re.shot, self.body(s)) {
                    if n > max_shot && reported.insert(n) {
                        let msg = format!("[Shot {n}] is cited but detailed_description has only {max_shot} shot(s)");
                        self.warn("unknown-shot", msg, Some(s.start + offset));
                    }
                }
            }
        }
        if let (Some(s), false) = (summary, shots.is_empty()) {
            let body = self.body(s);
            if let Some(c) = re.shot_count.captures(body) {
                let said = c.get(1).or_else(|| c.get(2)).and_then(|m| number_word(m.as_str()));
                let offset = c.get(0).map(|m| s.start + m.start());
                if let Some(n) = said.filter(|&n| n as usize != shots.len()) {
                    let msg = format!("the summary says {n} shot(s) but detailed_description has {}", shots.len());
                    self.warn("shot-count-mismatch", msg, offset);
                }
            }
        }
        self.single_take(shots.len(), &[summary, desc]);
        self.video(defs, retention, &shots);
        self.sound_and_music(sections);
        self.trailing_text(sections);
        self.dialogue();
        self.no_text_line();
        (words, shots)
    }

    /// Checks the leading `[tag]` of the summary; returns whether `[keyframe completion]` is used.
    fn task_tags(&mut self, lead: &str, offset: usize) -> bool {
        let Some(c) = self.re.task_tag.captures(lead) else {
            let msg = "summary must start with [reference generation] (or [keyframe completion] when a picture is a real frame)";
            self.error("missing-task-tag", msg, Some(offset));
            return false;
        };
        let inner = c.get(1).map_or("", |m| m.as_str());
        let mut seen = BTreeSet::new();
        let mut keyframe = false;
        for tag in inner.split('+').map(|t| t.trim().to_ascii_lowercase()) {
            match tag.as_str() {
                "reference generation" | "keyframe completion" => {
                    keyframe |= tag == "keyframe completion";
                    if !seen.insert(tag.clone()) {
                        let msg = format!("[{tag}] is repeated: join different tags with \" + \" and never repeat one");
                        self.error("bad-task-tag", msg, Some(offset));
                    }
                }
                _ if tag.contains("video") => {
                    let msg = format!(
                        "[{tag}] is for editing or continuing a source video; a reference video that gives shots, \
                         cuts, camera or movement is [reference generation]"
                    );
                    self.error("bad-task-tag", msg, Some(offset));
                }
                _ if tag.contains("audio") => {
                    let msg = format!("[{tag}] needs a reference audio; this app has none: use [reference generation]");
                    self.error("bad-task-tag", msg, Some(offset));
                }
                _ => {
                    let msg =
                        format!("unknown task tag [{tag}]: use [reference generation] and/or [keyframe completion]");
                    self.error("bad-task-tag", msg, Some(offset));
                }
            }
        }
        keyframe
    }

    /// Keyframe tag / first-frame wording against the First-frame pin.
    fn frame_rules(&mut self, keyframe_tag: bool, tag_offset: Option<usize>) {
        let (text, re) = (self.text, self.re);
        let first_lines = numbered_matches(&re.first_frame_line, text);
        let begins = numbered_matches(&re.begins_from, text);
        let other_frames = re.other_frame.is_match(text);
        let mut claims: Vec<(usize, u32)> = first_lines.iter().chain(begins.iter()).copied().collect();
        claims.sort_unstable();
        match self.ctx.first_frame_pinned {
            Some(false) => {
                if keyframe_tag && !other_frames {
                    let msg = "[keyframe completion] is only for a picture that is a real frame, and the First-frame pin is off: use [reference generation]";
                    self.error("keyframe-without-frame", msg, tag_offset);
                }
                if let Some(&(offset, n)) = claims.first() {
                    let msg = format!(
                        "<Picture {n}> is written as the first frame (\"is the first frame\" / \"begins from <Picture {n}>\"), \
                         but the First-frame pin is off: the pictures only give the look"
                    );
                    self.error("keyframe-without-frame", msg, Some(offset));
                }
            }
            Some(true) => {
                let mut missing = Vec::new();
                if !keyframe_tag {
                    missing.push("[keyframe completion] in the summary");
                }
                if !first_lines.iter().any(|&(_, n)| n == 1) {
                    missing.push("\"<Picture 1> is the first frame of [Shot 1], showing ...\" in subject_definitions");
                }
                if !begins.iter().any(|&(_, n)| n == 1) {
                    missing.push("\"the shot begins from <Picture 1>\" in [Shot 1]");
                }
                if !missing.is_empty() {
                    let msg =
                        format!("Ref 1 is pinned as the first frame, but the prompt lacks {}", missing.join("; "));
                    self.warn("pinned-frame-not-used", msg, tag_offset);
                }
                if let Some(&(offset, n)) = claims.iter().find(|&&(_, n)| n != 1) {
                    let msg = format!(
                        "<Picture {n}> is written as the first frame, but only Ref 1 (<Picture 1>) can be pinned"
                    );
                    self.error("first-frame-picture", msg, Some(offset));
                }
            }
            None => {
                if keyframe_tag && claims.is_empty() && !other_frames {
                    let msg = "[keyframe completion] is used, but no picture is named as a first, key or last frame";
                    self.warn("keyframe-tag-unused", msg, tag_offset);
                }
            }
        }
    }

    /// `<Picture N>` against the loaded pictures.
    fn pictures(&mut self) {
        let (text, re) = (self.text, self.re);
        let mode = self.ctx.mode;
        let max = 9;
        let loaded = self.ctx.ref_count;
        let limit = loaded.map_or(max, |c| c.min(max));
        let mut seen: BTreeMap<u32, usize> = BTreeMap::new();
        for (offset, n) in numbered_matches(&re.picture, text) {
            seen.entry(n).or_insert(offset);
        }
        for (&n, &offset) in &seen {
            if n == 0 || n as usize > limit {
                let why = match loaded {
                    _ if n == 0 => "pictures are numbered from 1".to_string(),
                    Some(c) if (n as usize) <= max => format!("only {c} picture(s) are loaded"),
                    _ => format!("{mode} uses Picture 1 to Picture {max}"),
                };
                self.error("picture-out-of-range", format!("Picture {n} is cited, but {why}"), Some(offset));
            }
        }
        if let Some(c) = loaded {
            for n in 1..=c.min(max) {
                if !seen.contains_key(&(n as u32)) {
                    self.warn(
                        "unused-picture",
                        format!("Ref {n} is loaded but the prompt never cites Picture {n}"),
                        None,
                    );
                }
            }
        }
    }

    fn retention(
        &mut self,
        s: &Section,
        defined: &BTreeSet<u32>,
        picture_lines: &BTreeMap<u32, usize>,
        video_lines: &BTreeMap<u32, usize>,
    ) {
        let re = self.re;
        let body = self.body(s);
        let mut subjects = BTreeSet::new();
        let mut pictures = BTreeSet::new();
        let mut videos = BTreeSet::new();
        let mut speaker_reported = false;
        let mut offset = s.start;
        for raw in body.split_inclusive('\n') {
            let here = offset;
            offset += raw.len();
            let line = raw.trim_end_matches(['\n', '\r']);
            if line.trim().is_empty() {
                continue;
            }
            if let (false, Some(m)) = (speaker_reported, re.speaker.find(line)) {
                let msg = format!("speaker id {} in retention_analysis: (S1) ids belong in the shots only", m.as_str());
                self.error("speaker-id-in-retention", msg, Some(here + m.start()));
                speaker_reported = true;
            }
            let Some(c) = re.retention.captures(line) else {
                let msg =
                    "retention lines start with a label: \"<Subject 1> (appears in [Shot 1]): fully_preserved - ...\"";
                self.warn("retention-format", msg, Some(here));
                continue;
            };
            let n = c.get(2).and_then(|m| m.as_str().parse::<u32>().ok()).unwrap_or(0);
            let kind = c.get(1).map_or("", |m| m.as_str());
            let label = match kind {
                "Picture" => {
                    pictures.insert(n);
                    format!("<Picture {n}>")
                }
                "Video" => {
                    videos.insert(n);
                    format!("<Video {n}>")
                }
                _ => {
                    subjects.insert(n);
                    format!("<Subject {n}>")
                }
            };
            if c.get(3).is_none() {
                let msg = match kind {
                    "Video" => format!(
                        "{label} needs what it gives in brackets: \"{label} (cut and pacing structure): weak_reference - ...\""
                    ),
                    _ => format!("{label} needs its shots in brackets: \"{label} (appears in [Shot 1]): ...\""),
                };
                self.warn("retention-format", msg, Some(here));
            }
            let rest = c.get(4).map_or("", |m| m.as_str());
            let marker =
                re.marker.captures(rest).and_then(|m| m.get(1)).map(|m| m.as_str().trim().to_ascii_lowercase());
            let markers = RETENTION_MARKERS.join(" | ");
            match marker {
                Some(mk) if RETENTION_MARKERS.contains(&mk.as_str()) => {}
                Some(mk) => self.error(
                    "bad-retention-marker",
                    format!("{label}: \"{mk}\" is not a marker; use {markers}"),
                    Some(here),
                ),
                None => self.error("bad-retention-marker", format!("{label} has no marker; use {markers}"), Some(here)),
            }
        }
        for n in defined.difference(&subjects) {
            self.warn("missing-retention", format!("<Subject {n}> has no retention_analysis line"), Some(s.header));
        }
        for n in picture_lines.keys().filter(|n| !pictures.contains(n)) {
            let msg = format!("<Picture {n}> has its own line in subject_definitions but no retention_analysis line");
            self.warn("missing-retention", msg, Some(s.header));
        }
        for n in video_lines.keys().filter(|n| !videos.contains(n)) {
            let msg = format!(
                "<Video {n}> has its own line in subject_definitions but no retention_analysis line: \
                 \"<Video {n}> (cut and pacing structure): weak_reference - ...\""
            );
            self.warn("missing-retention", msg, Some(s.header));
        }
    }

    /// The reference video of the context: `<Video 1>` only and cited, one shot per shot of the
    /// video at its cut time, and the person rules of its role.
    fn video(&mut self, defs: Option<&Section>, retention: Option<&Section>, shots: &[ShotInfo]) {
        let Some(facts) = self.ctx.video.as_ref() else { return };
        let (text, re) = (self.text, self.re);
        let cited = numbered_matches(&re.video, text);
        let mut reported = BTreeSet::new();
        for &(offset, n) in &cited {
            if n != 1 && reported.insert(n) {
                let msg = format!("<Video {n}> is cited, but only one reference video (<Video 1>) is loaded");
                self.error("video-out-of-range", msg, Some(offset));
            }
        }
        if !cited.iter().any(|&(_, n)| n == 1) {
            let msg = "the reference video is loaded but the prompt never cites <Video 1>: name it in \
                       subject_definitions or the summary, and give it a retention_analysis line";
            self.warn("unused-video", msg, defs.map(|d| d.header));
        }

        let starts = &facts.shot_starts;
        if !starts.is_empty() && !shots.is_empty() {
            if shots.len() != starts.len() {
                let msg = format!(
                    "<Video 1> has {} shot(s) in this clip but detailed_description has {}: write one [Shot N] \
                     for each shot of the video, at its cut time",
                    starts.len(),
                    shots.len()
                );
                self.warn("video-shot-count", msg, None);
            }
            for shot in shots.iter().filter(|s| s.number > 1) {
                let (Some(t), Some(&cut)) = (shot.time_s, starts.get(shot.number as usize - 1)) else { continue };
                if (t - cut).abs() > CUT_TOLERANCE_S {
                    let (at, want) = (lengths::shot_timestamp(t), lengths::shot_timestamp(cut));
                    let n = shot.number;
                    let msg = format!(
                        "[Shot {n}] opens at {at} but <Video 1> cuts at {want}: write \"[Shot {n}] At {want},\""
                    );
                    self.warn("video-cut-time", msg, None);
                }
            }
        }

        // Person lines of subject_definitions that cite the video, and whether a picture comes first.
        let mut from_video: Vec<(usize, bool)> = Vec::new();
        if let Some(d) = defs {
            let mut offset = d.start;
            for line in self.body(d).split_inclusive('\n') {
                let here = offset;
                offset += line.len();
                let trimmed = line.trim_start_matches([' ', '\t', '-', '*']);
                if !trimmed.starts_with("<Subject") {
                    continue;
                }
                let Some(v) = re.video.find(line) else { continue };
                let before = &line[..v.start()];
                let picture_first = re.picture.is_match(before);
                from_video.push((here, !picture_first && names_a_person(before)));
            }
        }
        match facts.role {
            VideoRole::Motion | VideoRole::Camera => {
                let has_line = retention
                    .is_some_and(|r| numbered_matches(&re.video_line, self.body(r)).iter().any(|&(_, n)| n == 1));
                if let (Some(r), false) = (retention, has_line) {
                    let msg = format!(
                        "<Video 1> gives the shots, cuts, camera and movement but has no retention_analysis line: \
                         \"{}\"",
                        facts.role.retention_line()
                    );
                    self.warn("missing-retention", msg, Some(r.header));
                }
                if let Some(&(offset, _)) = from_video.iter().find(|(_, person)| *person) {
                    let msg = "a person is defined from <Video 1>, but the person in the video is someone else \
                               (motion / camera reference): take her look from the pictures (\"<Subject 1> is the \
                               woman whose look comes from <Picture 1> and whose body movement comes from <Video \
                               1>, ...\") and keep <Video 1> for the shots, camera and movement";
                    self.warn("video-person-as-subject", msg, Some(offset));
                }
                if facts.role == VideoRole::Motion && !re.not_shown.is_match(text) {
                    let msg = "say that the person in <Video 1> is a different person who does not appear (her \
                               face, hair, body, clothes and place are not used), or H3 may copy her look";
                    self.warn("video-person-not-excluded", msg, defs.map(|d| d.header));
                }
            }
            VideoRole::Recreate => {
                if from_video.is_empty() {
                    let msg = "the person to recreate comes from <Video 1>: define her as \"<Subject 1> is the woman \
                               in <Video 1>, ...\"";
                    self.warn("video-subject-missing", msg, defs.map(|d| d.header));
                }
            }
        }
    }

    fn r2v_description(&mut self, d: &Section) -> (usize, Vec<ShotInfo>) {
        let re = self.re;
        let body = self.body(d);
        match re.shot.find(body) {
            None => {
                let msg = "detailed_description has no [Shot 1]: write the style sentence, then \"[Shot 1] ...\"";
                self.error("missing-shot-1", msg, Some(d.header));
            }
            Some(m) => {
                let style = body[..m.start()].trim();
                if style.is_empty() {
                    let msg = "start detailed_description with 1-2 style sentences (\"The target video is ...\") before [Shot 1]";
                    self.warn("missing-style-sentence", msg, Some(d.start));
                } else if !style.to_ascii_lowercase().starts_with("the target video is") {
                    self.info(
                        "style-sentence-start",
                        "the style sentence should start \"The target video is ...\"",
                        Some(d.start),
                    );
                }
            }
        }
        let shots = self.shots(d.start, d.end);
        let words = word_count(body);
        self.word_limits(words, d.header);
        (words, shots)
    }

    // ----- shared -------------------------------------------------------------------------

    /// Headings: markdown, duplicates, missing, order, empty.
    fn structure(&mut self, sections: &[Section], expected: &[&'static str]) {
        if let Some(s) = sections.iter().find(|s| s.markdown) {
            let msg = format!(
                "section headings are written in markdown (line {}): write each one as `{}:` on its own line, \
                 not **{}** or ### {}",
                s.line, s.name, s.name, s.name
            );
            self.error("markdown-headings", msg, Some(s.header));
        }
        let mut seen = BTreeSet::new();
        let mut order: Vec<&Section> = Vec::new();
        for s in sections.iter().filter(|s| expected.contains(&s.name)) {
            if seen.insert(s.name) {
                order.push(s);
            } else {
                self.error("duplicate-section", format!("`{}:` appears twice", s.name), Some(s.header));
            }
        }
        let wanted = expected.join(" / ");
        for name in expected.iter().filter(|n| !seen.contains(*n)) {
            let msg = format!("the section `{name}:` is missing: write it (the order is {wanted})");
            self.error("missing-section", msg, None);
        }
        let rank = |s: &Section| expected.iter().position(|n| *n == s.name).unwrap_or(0);
        if let Some(pair) = order.windows(2).find(|w| rank(w[1]) < rank(w[0])) {
            let msg = format!("`{}:` comes after `{}:`; the order is {wanted}", pair[1].name, pair[0].name);
            self.error("section-order", msg, Some(pair[1].header));
        }
        for s in &order {
            if self.body(s).trim().is_empty() {
                self.error("empty-section", format!("`{}:` is empty", s.name), Some(s.header));
            }
        }
    }

    /// Lead-in text before the first heading (`Here is the prompt:` ...).
    fn text_before(&mut self, sections: &[Section]) {
        let text = self.text;
        let end = sections.first().map_or(text.len(), |s| s.header);
        let mut offset = 0;
        for raw in text[..end].split_inclusive('\n') {
            let here = offset;
            offset += raw.len();
            let line = raw.trim();
            if line.is_empty() {
                continue;
            }
            let msg = format!("text before the first section: \"{}\" - remove it", snippet(line));
            self.warn("text-before-sections", msg, Some(here));
            return;
        }
    }

    /// Notes after the last section (after a blank line).
    fn trailing_text(&mut self, sections: &[Section]) {
        let Some(last) = sections.last() else { return };
        if last.name != "non_diegetic_music" && last.name != "overall_soundscape" {
            return;
        }
        let body = self.body(last);
        let mut offset = last.start;
        let (mut seen_text, mut gap) = (false, false);
        for raw in body.split_inclusive('\n') {
            let here = offset;
            offset += raw.len();
            if raw.trim().is_empty() {
                gap |= seen_text;
                continue;
            }
            if gap {
                let msg = format!("text after `{}:`: \"{}\" - remove it", last.name, snippet(raw));
                self.warn("text-after-sections", msg, Some(here));
                return;
            }
            seen_text = true;
        }
    }

    /// The last section stops mid-sentence: the prompt was cut (pasted in part, or an answer that
    /// hit the token limit). Not reported when notes follow the last section (`text-after-sections`).
    fn cut_off(&mut self, sections: &[Section]) {
        let Some(last) = sections.last() else { return };
        if self.issues.iter().any(|i| i.code == "text-after-sections") {
            return;
        }
        let body = self.body(last).trim_end();
        if body.trim().is_empty() || is_na(body) || ends_sentence(body) {
            return;
        }
        let msg = format!(
            "the prompt stops mid-sentence at the end of `{}:` (\"...{}\"): it looks cut off - finish that \
             sentence and complete the prompt",
            last.name,
            tail_snippet(body)
        );
        self.warn("prompt-cut-off", msg, Some(last.start + body.len().saturating_sub(1)));
    }

    /// `[Shot N]` markers of a description range. A marker opens a shot at the start of the range
    /// or of a line, or after a sentence end (`... she sits. [Shot 2] At ...`); the first one always
    /// does. Others refer back to a shot (`framed like the opening of [Shot 1]`).
    fn shot_markers(&self, start: usize, end: usize) -> Vec<ShotMarker> {
        let text = self.text;
        let mut out: Vec<ShotMarker> = Vec::new();
        for c in self.re.shot.captures_iter(&text[start..end]) {
            let (Some(all), Some(n)) = (c.get(0), c.get(1)) else { continue };
            let at = start + all.start();
            let opens = out.is_empty() || opens_shot(&text[start..at]);
            out.push(ShotMarker { start: at, end: start + all.end(), number: n.as_str().parse().unwrap_or(0), opens });
        }
        out
    }

    /// Shots of a description range: numbering, times, cuts; references to missing shots.
    fn shots(&mut self, start: usize, end: usize) -> Vec<ShotInfo> {
        let (text, re) = (self.text, self.re);
        let all_markers = self.shot_markers(start, end);
        let markers: Vec<(usize, usize, u32)> =
            all_markers.iter().filter(|m| m.opens).map(|m| (m.start, m.end, m.number)).collect();
        let last_number = markers.iter().map(|m| m.2).max().unwrap_or(0);
        let mut reported = BTreeSet::new();
        for m in all_markers.iter().filter(|m| !m.opens && m.number > last_number) {
            if reported.insert(m.number) {
                let msg = format!("[Shot {}] is cited but the description has only {last_number} shot(s)", m.number);
                self.warn("unknown-shot", msg, Some(m.start));
            }
        }
        let duration = self.ctx.duration_s;
        let real = duration.map(lengths::real_seconds);
        let mut shots = Vec::with_capacity(markers.len());
        let mut numbering_reported = false;
        let mut prev = 0.0_f32;
        let mut times_ok = true;
        let mut cuts_at = Vec::new();
        for (i, &(m_start, m_end, number)) in markers.iter().enumerate() {
            let seg_end = markers.get(i + 1).map_or(end, |next| next.0);
            let body = &text[m_end..seg_end];
            if number as usize != i + 1 && !numbering_reported {
                let msg = format!("[Shot {number}] should be [Shot {}]: number the shots 1, 2, 3 ...", i + 1);
                self.error("shot-numbering", msg, Some(m_start));
                numbering_reported = true;
            }
            let mut opener = 0;
            let mut time_s = None;
            if i == 0 {
                if let Some(m) = re.loose_time.find(body) {
                    let msg = format!(
                        "[Shot {number}] must not have a time (\"{}\"): times only open [Shot 2] and later",
                        m.as_str().trim()
                    );
                    self.error("shot1-time", msg, Some(m_start));
                    opener = m.end();
                }
            } else if let Some(c) = re.strict_time.captures(body) {
                time_s = c.get(1).and_then(|m| lengths::parse_timestamp(m.as_str()));
                opener = c.get(0).map_or(0, |m| m.end());
            } else if let Some(c) = re.loose_time.captures(body) {
                let found = c.get(0).map_or("", |m| m.as_str().trim());
                time_s = c.get(1).and_then(|m| parse_loose_time(m.as_str()));
                opener = c.get(0).map_or(0, |m| m.end());
                let want = lengths::shot_timestamp(time_s.unwrap_or(3.0));
                let msg = format!("[Shot {number}] opens with \"{found}\"; write \"[Shot {number}] At {want}, ...\"");
                self.error("shot-time-format", msg, Some(m_start));
            } else {
                let msg = format!(
                    "[Shot {number}] needs its cut time: \"[Shot {number}] At 00:03.000, the camera cuts to ...\""
                );
                self.error("shot-time-missing", msg, Some(m_start));
            }
            if i > 0 {
                match time_s {
                    Some(t) if t <= prev + 1e-4 => {
                        let msg = format!(
                            "[Shot {number}] at {} is not after the previous shot's start ({}): times must increase",
                            lengths::shot_timestamp(t),
                            lengths::shot_timestamp(prev)
                        );
                        self.error("shot-time-order", msg, Some(m_start));
                        times_ok = false;
                    }
                    Some(t) => {
                        if let (Some(real), Some(d)) = (real, duration) {
                            if t >= real - 1e-4 {
                                let msg = format!(
                                    "[Shot {number}] at {} is past the end: a {d} s clip is {} s long",
                                    lengths::shot_timestamp(t),
                                    lengths::format_real(d)
                                );
                                self.error("shot-time-past-end", msg, Some(m_start));
                                times_ok = false;
                            }
                        }
                        prev = t;
                        cuts_at.push(t);
                    }
                    None => times_ok = false,
                }
            }
            let rest = &body[opener..];
            let rest_offset = m_end + opener;
            // On-screen text ("4:15" on a clock) and spoken words may hold times.
            let quoted = quoted_spans(rest);
            let unquoted = |m: &regex::Match| !quoted.iter().any(|&(a, b)| m.start() >= a && m.start() < b);
            if let Some(m) = re.inner_time.find_iter(rest).find(unquoted) {
                let msg = format!(
                    "time \"{}\" inside [Shot {number}]: order actions with \"then\", \"as\", \"while\" (times only open later shots)",
                    m.as_str()
                );
                self.warn("time-inside-shot", msg, Some(rest_offset + m.start()));
            }
            let skip = if i == 0 { 0 } else { first_sentence_end(rest) };
            if let Some(m) = re.cut_words.find(&rest[skip..]) {
                let msg = format!(
                    "\"{}\" inside [Shot {number}]: start a new [Shot N] with its time for a cut, or move the camera instead",
                    m.as_str()
                );
                self.warn("cut-without-shot", msg, Some(rest_offset + skip + m.start()));
            }
            shots.push(ShotInfo { number, time_s, words: word_count(body) });
        }
        if let (true, false, Some(real)) = (times_ok, cuts_at.is_empty(), real) {
            let mut bounds = vec![0.0_f32];
            bounds.extend(&cuts_at);
            bounds.push(real);
            if let Some(pos) = bounds.windows(2).position(|w| w[1] - w[0] < 1.0) {
                let msg = format!(
                    "[Shot {}] lasts only {:.2} s; shots under 1 s rarely work",
                    pos + 1,
                    bounds[pos + 1] - bounds[pos]
                );
                self.info("short-shot", msg, None);
            }
        }
        let video_cuts = self.ctx.video.as_ref().is_some_and(|v| v.shot_starts.len() == shots.len());
        if let (Some(d), false) = (duration, video_cuts) {
            let cuts = shots.len().saturating_sub(1);
            let max = lengths::suggested_max_cuts(d) as usize;
            if cuts > max {
                let msg = format!("{cuts} cuts in a {d} s clip; about one cut per 3 s (up to {max}) works best");
                self.info("many-cuts", msg, None);
            }
        }
        shots
    }

    /// A one-take claim with several shots: `one take`, `single continuous shot` anywhere; `no cuts`,
    /// `without cutting` only where they speak about the whole video (the summary, the style text
    /// before the first shot), since inside a shot they describe that shot (`holds without cutting away`).
    fn single_take(&mut self, shot_count: usize, sections: &[Option<&Section>]) {
        if shot_count <= 1 {
            return;
        }
        for s in sections.iter().flatten() {
            let body = self.body(s);
            let is_description = s.name.ends_with("description");
            let whole_video = match self.re.shot.find(body) {
                Some(first) if is_description => &body[..first.start()],
                _ => body,
            };
            let claim = self.re.single_take.find(body).or_else(|| self.re.no_cuts.find(whole_video));
            if let Some(m) = claim {
                let msg = format!(
                    "\"{}\" but the description has {shot_count} shots: a one-take video uses only [Shot 1] (or remove the claim)",
                    m.as_str()
                );
                self.error("single-take-with-shots", msg, Some(s.start + m.start()));
                return;
            }
        }
    }

    fn word_limits(&mut self, words: usize, offset: usize) {
        let (name, warn_below, info_below, info_above, target) = ("detailed_description", 200, 350, 600, "350-500");
        // Each shot of a reference video needs its own words: 6 shots of ~110 words are no fault.
        let video_shots = self.ctx.video.as_ref().map_or(0, |v| v.shot_starts.len());
        let info_above = info_above.max(150 + 110 * video_shots);
        if words < warn_below {
            self.warn("description-short", format!("{name} has {words} words; aim for {target}"), Some(offset));
        } else if words < info_below {
            self.info(
                "description-below-target",
                format!("{name} has {words} words; the guide's target is {target}"),
                Some(offset),
            );
        } else if words > 2 * info_above {
            // Far past the guide: H3 reads a long prompt no better, and the shots blur together.
            self.warn(
                "description-too-long",
                format!("{name} has {words} words, much more than the guide's {target}: shorten it"),
                Some(offset),
            );
        } else if words > info_above {
            self.info(
                "description-long",
                format!("{name} has {words} words; the guide's target is {target}"),
                Some(offset),
            );
        }
    }

    fn sound_and_music(&mut self, sections: &[Section]) {
        let re = self.re;
        if let Some(s) = find_section(sections, "overall_soundscape") {
            let body = self.body(s);
            if body.contains("<d>") || re.speaker.is_match(body) {
                let msg = "overall_soundscape is for ambience and physical sounds: put speech in the shots";
                self.warn("dialogue-in-soundscape", msg, Some(s.header));
            }
            let n = sentence_count(body);
            if n > 4 {
                self.info("soundscape-long", format!("overall_soundscape has {n} sentences; use 1-4"), Some(s.header));
            }
        }
        if let Some(s) = find_section(sections, "non_diegetic_music") {
            let body = self.body(s).trim();
            let n = sentence_count(body);
            if !is_na(body) && n > 3 {
                self.info(
                    "music-long",
                    format!("non_diegetic_music has {n} sentences; use 1-3 (or N/A)"),
                    Some(s.header),
                );
            }
        }
    }

    /// `<d>` tags: closed, language tag, speaker id; quoted speech outside `<d>`.
    fn dialogue(&mut self) {
        let (text, re) = (self.text, self.re);
        let mut spans = Vec::new();
        let (mut search, mut prev_close) = (0, 0);
        let (mut no_lang, mut no_speaker) = (Vec::new(), Vec::new());
        let mut unclosed_reported = false;
        while let Some(rel) = text[search..].find("<d>") {
            let open = search + rel;
            let content = open + 3;
            let close = text[content..].find("</d>").map(|r| content + r);
            let next_open = text[content..].find("<d>").map(|r| content + r);
            let close = match (close, next_open) {
                (Some(c), Some(n)) if n < c => None,
                (c, _) => c,
            };
            let Some(close) = close else {
                if !unclosed_reported {
                    self.error("dialogue-unclosed", "a <d> dialogue tag is not closed with </d>", Some(open));
                    unclosed_reported = true;
                }
                search = content;
                continue;
            };
            if !re.lang_tag.is_match(&text[content..close]) {
                no_lang.push(open);
            }
            let window = floor_boundary(text, open.saturating_sub(200)).max(prev_close);
            if !re.speaker.is_match(&text[window..open]) {
                no_speaker.push(open);
            }
            spans.push((open, close + 4));
            prev_close = close + 4;
            search = prev_close;
        }
        if let Some(&first) = no_lang.first() {
            let msg = format!("{} dialogue line(s) without a language tag: write <d>[English] ...</d>", no_lang.len());
            self.warn("dialogue-language", msg, Some(first));
        }
        if let Some(&first) = no_speaker.first() {
            let msg = format!(
                "{} dialogue line(s) without a speaker id before them: write \"... (S1) says, <d>[English] ...</d>\"",
                no_speaker.len()
            );
            self.warn("dialogue-speaker", msg, Some(first));
        }
        // `a sign that says "OPEN"` is on-screen text, written in quotes as the guides ask.
        let outside = re
            .untagged_speech
            .find_iter(text)
            .find(|m| !spans.iter().any(|&(a, b)| m.start() >= a && m.start() < b) && !shows_text(text, m.start()));
        if let Some(m) = outside {
            let msg =
                format!("speech in quotes (\"{}\"): write it as (S1) says, <d>[English] ...</d>", snippet(m.as_str()));
            self.warn("dialogue-not-tagged", msg, Some(m.start()));
        }
    }

    /// Every LoRA trigger word for word (LoRAs only fire on their exact words).
    fn lora_triggers(&mut self) {
        let ctx: &LintContext = self.ctx;
        for trigger in &ctx.lora_triggers {
            match lora::find_trigger(self.text, trigger) {
                TriggerMatch::Exact(_) => {}
                TriggerMatch::Altered { offset, found } => {
                    let msg = format!(
                        "the LoRA trigger \"{trigger}\" is written \"{found}\": write it exactly \"{trigger}\" (same case and apostrophes)"
                    );
                    self.warn("lora-trigger-altered", msg, Some(offset));
                }
                TriggerMatch::Missing => {
                    let msg = format!(
                        "the LoRA trigger \"{trigger}\" is missing: put it word for word into the description, as part of a sentence about the action"
                    );
                    self.error("lora-trigger-missing", msg, None);
                }
            }
        }
    }

    fn no_text_line(&mut self) {
        if !self.text.to_lowercase().contains("no subtitles, captions, text, watermarks or logos") {
            let msg =
                format!("add \"{NO_TEXT_LINE}\" (this app's rule: after the style sentence of detailed_description)");
            self.info("no-subtitles-line", msg, None);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Small helpers

/// A `[Shot N]` marker in a description (see `Linter::shot_markers`).
#[derive(Debug, Clone, Copy)]
struct ShotMarker {
    start: usize,
    end: usize,
    number: u32,
    /// Opens a shot (else it refers back to one).
    opens: bool,
}

/// A person noun in a subject definition (`the young woman`, `a man`, `the dancer`).
fn names_a_person(text: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric()).any(|w| {
        matches!(
            w.to_ascii_lowercase().as_str(),
            "woman" | "man" | "girl" | "boy" | "person" | "lady" | "guy" | "dancer" | "model" | "people" | "couple"
        )
    })
}

/// The text before a `[Shot N]` marker lets it open a shot: nothing, a line break or a sentence
/// end (`.`, `!`, `?`, also before closing quotes or brackets, or `</d>`), markdown markers aside.
fn opens_shot(before: &str) -> bool {
    let before = before.trim_end_matches([' ', '\t']);
    if before.ends_with("</d>") {
        return true;
    }
    let before = before.trim_end_matches([' ', '\t', '*', '_', '-', '\u{2022}', '>', '#']);
    if before.is_empty() || before.ends_with('\n') {
        return true;
    }
    let before = before.trim_end_matches(['"', '\u{201d}', '\'', '\u{2019}', ')', ']']);
    before.ends_with(['.', '!', '?', '\u{2026}'])
}

/// Byte ranges of quoted text (`"..."`, `“...”`) and spoken lines (`<d>...</d>`).
fn quoted_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    for (open, close) in [("\"", "\""), ("\u{201c}", "\u{201d}"), ("<d>", "</d>")] {
        let mut from = 0;
        while let Some(a) = text[from..].find(open).map(|i| from + i) {
            let inner = a + open.len();
            let Some(b) = text[inner..].find(close).map(|i| inner + i) else { break };
            spans.push((a, b + close.len()));
            from = b + close.len();
        }
    }
    spans
}

/// Things that show text rather than speak it.
const TEXT_CARRIERS: [&str; 24] = [
    "sign",
    "signs",
    "signboard",
    "billboard",
    "banner",
    "poster",
    "placard",
    "label",
    "sticker",
    "screen",
    "display",
    "monitor",
    "note",
    "card",
    "page",
    "menu",
    "plaque",
    "neon",
    "caption",
    "headline",
    "logo",
    "notice",
    "t-shirt",
    "tattoo",
];

/// The speech verb at `at` belongs to something that shows text: the word before it (past `that`,
/// `which`, `it`) is a sign, screen, label ... (`a neon sign that says "OPEN"`, `her T-shirt says "NYC"`).
fn shows_text(text: &str, at: usize) -> bool {
    let mut words = text[..at].split_whitespace().rev();
    let word = loop {
        match words.next() {
            Some(w) if matches!(w.to_ascii_lowercase().as_str(), "that" | "which" | "it" | "also" | "clearly") => {}
            other => break other,
        }
    };
    word.is_some_and(|w| {
        let w = w.to_ascii_lowercase();
        let bare = w.trim_matches(|c: char| !c.is_alphanumeric() && c != '-');
        !w.ends_with([',', '.', ';', ':']) && TEXT_CARRIERS.contains(&bare)
    })
}

/// (offset of the match, number in group 1) for every match.
fn numbered_matches(re: &Regex, text: &str) -> Vec<(usize, u32)> {
    re.captures_iter(text).filter_map(|c| Some((c.get(0)?.start(), c.get(1)?.as_str().parse::<u32>().ok()?))).collect()
}

/// Words with at least one letter or digit.
fn word_count(text: &str) -> usize {
    text.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).count()
}

/// Sentences ending in `.`, `!` or `?` (a final unterminated one counts too).
fn sentence_count(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let (mut count, mut has_word) = (0, false);
    for (i, &c) in chars.iter().enumerate() {
        if c.is_alphanumeric() {
            has_word = true;
        }
        let ends = matches!(c, '.' | '!' | '?') && chars.get(i + 1).is_none_or(|n| n.is_whitespace());
        if ends && has_word {
            count += 1;
            has_word = false;
        }
    }
    count + usize::from(has_word)
}

/// Byte index just after the first sentence of `text` (or its length).
fn first_sentence_end(text: &str) -> usize {
    let bytes = text.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if matches!(b, b'.' | b'!' | b'?') && bytes.get(i + 1).is_none_or(u8::is_ascii_whitespace) {
            return i + 1;
        }
    }
    text.len()
}

/// `00:05.000`, `00:05,250`, `5 s`, `3.5 seconds` -> seconds.
fn parse_loose_time(text: &str) -> Option<f32> {
    let text = text.trim();
    if text.contains(':') {
        lengths::parse_timestamp(&text.replace(',', "."))
    } else {
        text.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c.is_whitespace()).parse().ok()
    }
}

fn number_word(word: &str) -> Option<u32> {
    let n = match word.to_ascii_lowercase().as_str() {
        "one" => 1,
        "two" => 2,
        "three" => 3,
        "four" => 4,
        "five" => 5,
        "six" => 6,
        "seven" => 7,
        "eight" => 8,
        "nine" => 9,
        "ten" => 10,
        other => return other.parse().ok(),
    };
    Some(n)
}

fn is_na(text: &str) -> bool {
    let t = text.trim().trim_end_matches('.');
    t.eq_ignore_ascii_case("n/a") || t.eq_ignore_ascii_case("none")
}

/// `text` ends a sentence: `.` `!` `?` `…`, maybe inside closing quotes, brackets or `</d>`.
fn ends_sentence(text: &str) -> bool {
    let mut t = text.trim_end();
    loop {
        let trimmed = t.trim_end_matches(['"', '\'', '\u{201d}', '\u{2019}', ')', ']', '*', '`', '_']).trim_end();
        let trimmed = trimmed.strip_suffix("</d>").unwrap_or(trimmed).trim_end();
        if trimmed.len() == t.len() {
            break;
        }
        t = trimmed;
    }
    t.ends_with(['.', '!', '?', '\u{2026}'])
}

/// Last 40 characters of `text`, trimmed.
fn tail_snippet(text: &str) -> String {
    let text = text.trim();
    let skip = text.chars().count().saturating_sub(40);
    text.chars().skip(skip).collect::<String>().trim_start().to_string()
}

/// First 60 characters of `text`, trimmed.
fn snippet(text: &str) -> String {
    let text = text.trim();
    let mut out: String = text.chars().take(60).collect();
    if text.chars().count() > 60 {
        out.push_str("...");
    }
    out
}

/// Largest char boundary <= `index`.
fn floor_boundary(text: &str, index: usize) -> usize {
    let mut i = index.min(text.len());
    while i > 0 && !text.is_char_boundary(i) {
        i -= 1;
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    const DEFS: &str = "subject_definitions:\n<Subject 1> is the woman in <Picture 1>, a young woman with long black hair.\n<Subject 2> is the cafe environment in <Picture 2>, with tall windows.";
    const SUMMARY: &str = "summary:\n[reference generation] The target video shows <Subject 1> sitting down in <Subject 2> in one continuous take.";
    const MULTI_SUMMARY: &str =
        "summary:\n[reference generation] The target video shows <Subject 1> sitting down in <Subject 2>, with cuts.";
    const RETENTION: &str = "retention_analysis:\n<Subject 1> (appears in [Shot 1]): fully_preserved - her face and hair are retained.\n<Subject 2> (appears in [Shot 1]): fully_preserved - the windows are retained.";
    const STYLE: &str =
        "The target video is a cinematic clip with a 35mm look. No subtitles, captions, text, watermarks or logos.";
    const SHOT1: &str = "[Shot 1] A medium shot frames <Subject 1>, the woman from <Picture 1>, in <Subject 2>. She walks to the window table and sits down. The camera pushes in with small amplitude at slow speed.";
    const SOUND: &str = "overall_soundscape: Quiet cafe room tone.";
    const MUSIC: &str = "non_diegetic_music: N/A";

    fn r2v_with(defs: &str, summary: &str, retention: &str, shots: &str) -> String {
        format!("{defs}\n\n{summary}\n\n{retention}\n\ndetailed_description:\n{STYLE}\n{shots}\n\n{SOUND}\n\n{MUSIC}\n")
    }
    fn base_r2v() -> String {
        r2v_with(DEFS, SUMMARY, RETENTION, SHOT1)
    }
    fn r2v_ctx(duration: f32, refs: usize, pinned: bool) -> LintContext {
        LintContext {
            mode: Mode::R2v,
            duration_s: Some(duration),
            ref_count: Some(refs),
            first_frame_pinned: Some(pinned),
            lora_triggers: Vec::new(),
            video: None,
        }
    }
    fn has(r: &LintReport, code: &str) -> bool {
        r.issues.iter().any(|i| i.code == code)
    }
    fn severity_of(r: &LintReport, code: &str) -> Option<Severity> {
        r.issues.iter().find(|i| i.code == code).map(|i| i.severity)
    }
    fn error_codes(r: &LintReport) -> BTreeSet<String> {
        r.issues.iter().filter(|i| i.severity == Severity::Error).map(|i| i.code.clone()).collect()
    }
    fn errs(r: &LintReport) -> Vec<&str> {
        r.issues.iter().filter(|i| i.severity == Severity::Error).map(|i| i.code.as_str()).collect()
    }
    fn fixtures_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("fixtures")
    }

    #[test]
    fn patterns_compile() {
        assert!(patterns().is_ok(), "{:?}", patterns().err());
    }

    #[test]
    fn fixtures_match_their_expectations() {
        let dir = fixtures_dir();
        let index = std::fs::read_to_string(dir.join("README.tsv")).expect("README.tsv");
        let mut checked = 0;
        for row in index.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let mut cols = row.split('\t');
            let file = cols.next().expect("file column");
            let mut ctx = LintContext::default();
            let mut expect: Option<BTreeSet<String>> = None;
            for col in cols {
                let (key, value) = col.split_once('=').expect("key=value");
                match key {
                    "mode" => ctx.mode = value.parse().expect("mode"),
                    "duration" => ctx.duration_s = Some(value.parse().expect("duration")),
                    "refs" => ctx.ref_count = Some(value.parse().expect("refs")),
                    "pinned" => ctx.first_frame_pinned = Some(value == "true"),
                    "video" => {
                        let (role, starts) = value.split_once(':').expect("video=role:starts");
                        let shot_starts = starts.split(',').map(|t| t.parse().expect("start")).collect();
                        ctx.video = Some(VideoFacts { role: role.parse().expect("video role"), shot_starts });
                    }
                    "expect" => {
                        let list = value.trim_start_matches("errors:");
                        expect = Some(
                            list.split(',').filter_map(|c| c.split_whitespace().next()).map(str::to_string).collect(),
                        );
                    }
                    other => panic!("unknown column {other} in README.tsv"),
                }
            }
            let text = std::fs::read_to_string(dir.join(file)).expect("fixture");
            let report = lint(&text, &ctx);
            let found = error_codes(&report);
            match expect {
                Some(want) => assert_eq!(found, want, "{file}: {:#?}", report.issues),
                None => {
                    assert!(file.starts_with("good_"), "{file} has no expectation");
                    assert!(found.is_empty(), "{file} should have no errors: {:#?}", report.issues);
                }
            }
            assert_eq!(report.ok, found.is_empty());
            let infos = report.issues.iter().filter(|i| i.severity == Severity::Info).count();
            let penalty = 25 * report.errors() + 8 * report.warnings() + 2 * infos;
            assert_eq!(report.score as usize, 100usize.saturating_sub(penalty), "{file}");
            assert!(report.description_words > 0, "{file}");
            checked += 1;
        }
        assert!(checked >= 16, "only {checked} fixtures checked");
    }

    #[test]
    fn fixture_shots_and_times_are_parsed() {
        let dir = fixtures_dir();
        let text = std::fs::read_to_string(dir.join("good_r2v_romance_6.txt")).expect("fixture");
        let report = lint(&text, &r2v_ctx(15.0, 2, false));
        let times: Vec<Option<f32>> = report.shots.iter().map(|s| s.time_s).collect();
        assert_eq!(times, vec![None, Some(3.0), Some(6.0), Some(9.5), Some(12.5)]);
        assert_eq!(report.shots.iter().map(|s| s.number).collect::<Vec<_>>(), vec![1, 2, 3, 4, 5]);
        assert!(report.shots.iter().all(|s| s.words > 10));

        let bad = std::fs::read_to_string(dir.join("bad_r2v_markdown_fake_shots.txt")).expect("fixture");
        let report = lint(&bad, &r2v_ctx(15.0, 2, false));
        let times: Vec<Option<f32>> = report.shots.iter().map(|s| s.time_s).collect();
        assert_eq!(times, vec![None, Some(5.0), Some(10.0), Some(13.0)]);
        assert_eq!(report.issues.iter().filter(|i| i.code == "shot-time-format").count(), 3);
        assert_eq!(report.score, 0, "score is floored at 0");
        assert!(!report.ok);
    }

    #[test]
    fn clean_r2v_has_no_errors() {
        let report = lint(&base_r2v(), &r2v_ctx(6.0, 2, false));
        assert!(errs(&report).is_empty(), "{:#?}", report.issues);
        assert!(report.ok);
        assert_eq!(report.shots.len(), 1);
        assert_eq!(report.shots[0].number, 1);
        assert_eq!(report.shots[0].time_s, None);
        // Only the (expected) short-description warning for this tiny example.
        let others: Vec<&str> =
            report.issues.iter().map(|i| i.code.as_str()).filter(|c| *c != "description-short").collect();
        assert!(others.is_empty(), "{others:?}");
        assert_eq!(report.score, 92);
        assert_eq!(report.summary(), "score 92 - 0 errors, 1 warnings");
    }

    #[test]
    fn markdown_headings_are_an_error_but_still_parsed() {
        let text = base_r2v()
            .replace("subject_definitions:", "**subject_definitions**")
            .replace("summary:\n", "### summary\n")
            .replace("overall_soundscape:", "**overall_soundscape:**");
        let report = lint(&text, &r2v_ctx(6.0, 2, false));
        assert_eq!(errs(&report), vec!["markdown-headings"], "{:#?}", report.issues);
        assert_eq!(report.issues.iter().filter(|i| i.code == "markdown-headings").count(), 1);
        assert_eq!(report.issues[0].line, Some(1));
        assert_eq!(report.shots.len(), 1);
    }

    #[test]
    fn missing_duplicate_empty_and_out_of_order_sections() {
        let ctx = r2v_ctx(6.0, 2, false);
        let missing = format!("{DEFS}\n\n{SUMMARY}\n\ndetailed_description:\n{STYLE}\n{SHOT1}\n\n{SOUND}\n\n{MUSIC}\n");
        let report = lint(&missing, &ctx);
        assert_eq!(errs(&report), vec!["missing-section"]);
        assert!(report.issues[0].message.contains("retention_analysis"));

        let swapped = r2v_with(SUMMARY, DEFS, RETENTION, SHOT1);
        assert!(has(&lint(&swapped, &ctx), "section-order"));

        let twice = format!("{}\n{SOUND}\n", base_r2v());
        assert!(has(&lint(&twice, &ctx), "duplicate-section"));

        let empty = r2v_with(DEFS, "summary:", RETENTION, SHOT1);
        let report = lint(&empty, &ctx);
        assert!(has(&report, "empty-section"));
        assert!(!has(&report, "missing-task-tag"));

        let lead_in = format!("Here is the prompt:\n\n{}", base_r2v());
        assert_eq!(severity_of(&lint(&lead_in, &ctx), "text-before-sections"), Some(Severity::Warning));

        let trailing = format!("{}\nLet me know if you want changes.\n", base_r2v());
        assert_eq!(severity_of(&lint(&trailing, &ctx), "text-after-sections"), Some(Severity::Warning));
    }

    #[test]
    fn task_tags_are_checked() {
        let ctx = r2v_ctx(6.0, 2, false);
        let none = SUMMARY.replace("[reference generation] ", "");
        assert_eq!(errs(&lint(&r2v_with(DEFS, &none, RETENTION, SHOT1), &ctx)), vec!["missing-task-tag"]);
        let video = SUMMARY.replace("[reference generation]", "[video editing]");
        assert_eq!(errs(&lint(&r2v_with(DEFS, &video, RETENTION, SHOT1), &ctx)), vec!["bad-task-tag"]);
        let repeated = SUMMARY.replace("[reference generation]", "[reference generation + reference generation]");
        assert_eq!(errs(&lint(&r2v_with(DEFS, &repeated, RETENTION, SHOT1), &ctx)), vec!["bad-task-tag"]);
        let unknown = SUMMARY.replace("[reference generation]", "[character animation]");
        assert!(has(&lint(&r2v_with(DEFS, &unknown, RETENTION, SHOT1), &ctx), "bad-task-tag"));
    }

    #[test]
    fn keyframe_wording_needs_a_pinned_frame() {
        let ctx = r2v_ctx(6.0, 2, false);
        let tag = SUMMARY.replace("[reference generation]", "[keyframe completion]");
        assert_eq!(errs(&lint(&r2v_with(DEFS, &tag, RETENTION, SHOT1), &ctx)), vec!["keyframe-without-frame"]);

        let frame_line = format!("{DEFS}\n<Picture 1> is the first frame of [Shot 1], showing her at the counter.");
        assert_eq!(
            errs(&lint(&r2v_with(&frame_line, SUMMARY, RETENTION, SHOT1), &ctx)),
            vec!["keyframe-without-frame"]
        );

        let begins =
            SHOT1.replace("[Shot 1] A medium shot", "[Shot 1] The shot begins from <Picture 1>: a medium shot");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &begins), &ctx);
        assert_eq!(errs(&report), vec!["keyframe-without-frame"]);
        assert_eq!(report.issues[0].line, Some(14)); // the [Shot 1] line
    }

    #[test]
    fn pinned_first_frame_rules() {
        let pinned = r2v_ctx(6.0, 2, true);
        // Pinned but written as a plain reference: warning only.
        let report = lint(&base_r2v(), &pinned);
        assert!(errs(&report).is_empty(), "{:#?}", report.issues);
        assert_eq!(severity_of(&report, "pinned-frame-not-used"), Some(Severity::Warning));

        // Pinned and written as a real frame: clean.
        let defs = format!("{DEFS}\n<Picture 1> is the first frame of [Shot 1], showing her at the counter.");
        let summary = SUMMARY.replace("[reference generation]", "[reference generation + keyframe completion]");
        let retention = format!(
            "{RETENTION}\n<Picture 1> ([Shot 1] first frame): fully_preserved - the framing matches <Picture 1>."
        );
        let shot = SHOT1.replace("[Shot 1] A medium shot", "[Shot 1] The shot begins from <Picture 1>: a medium shot");
        let report = lint(&r2v_with(&defs, &summary, &retention, &shot), &pinned);
        assert!(errs(&report).is_empty(), "{:#?}", report.issues);
        assert!(!has(&report, "pinned-frame-not-used"));
        assert!(!has(&report, "missing-retention"));

        // Only Ref 1 can be pinned.
        let wrong = format!("{DEFS}\n<Picture 2> is the first frame of [Shot 1], showing the cafe.");
        assert!(has(&lint(&r2v_with(&wrong, &summary, &retention, &shot), &pinned), "first-frame-picture"));

        // Unknown pin state: a lone keyframe tag only warns.
        let unknown = LintContext { first_frame_pinned: None, ..pinned };
        let tag = SUMMARY.replace("[reference generation]", "[keyframe completion]");
        let report = lint(&r2v_with(DEFS, &tag, RETENTION, SHOT1), &unknown);
        assert!(errs(&report).is_empty());
        assert!(has(&report, "keyframe-tag-unused"));
    }

    #[test]
    fn picture_numbers_are_checked() {
        let shot = format!("{SHOT1} A mirror shows <Picture 3>.");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &r2v_ctx(6.0, 2, false));
        assert_eq!(errs(&report), vec!["picture-out-of-range"]);
        assert!(report.issues[0].message.contains("only 2 picture(s)"));

        let unknown_count = LintContext { ref_count: None, ..r2v_ctx(6.0, 2, false) };
        let shot = format!("{SHOT1} A mirror shows <Picture 10>.");
        assert_eq!(
            errs(&lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &unknown_count)),
            vec!["picture-out-of-range"]
        );

        let report = lint(&base_r2v(), &r2v_ctx(6.0, 3, false));
        assert_eq!(severity_of(&report, "unused-picture"), Some(Severity::Warning));
    }

    #[test]
    fn subjects_must_be_defined() {
        let ctx = r2v_ctx(6.0, 2, false);
        let shot = format!("{SHOT1} <Subject 3> waves.");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &ctx);
        assert_eq!(errs(&report), vec!["undefined-subject"]);
        assert!(report.issues[0].message.contains("<Subject 3>"));

        let no_labels = "subject_definitions:\nThe woman from Picture 1 and the cafe from Picture 2.";
        assert!(has(&lint(&r2v_with(no_labels, SUMMARY, RETENTION, SHOT1), &ctx), "no-subjects"));

        let unused = SHOT1.replace(" in <Subject 2>", "");
        assert_eq!(
            severity_of(&lint(&r2v_with(DEFS, SUMMARY, RETENTION, &unused), &ctx), "unused-subject"),
            Some(Severity::Info)
        );
    }

    fn video_ctx(role: VideoRole, starts: &[f32]) -> LintContext {
        LintContext { video: Some(VideoFacts { role, shot_starts: starts.to_vec() }), ..r2v_ctx(6.0, 1, false) }
    }
    const MOTION_DEFS: &str =
        "subject_definitions:\n<Subject 1> is the woman in <Picture 1>, a young woman with long black hair.";
    const MOTION_SUMMARY: &str = "summary:\n[reference generation] The target video follows <Video 1> shot for shot with <Subject 1>; the woman in <Video 1> is a different person and does not appear.";
    const MOTION_RETENTION: &str = "retention_analysis:\n<Subject 1> (appears in [Shot 1], [Shot 2]): fully_preserved - her face and hair are retained.\n<Video 1> (shots, cuts, camera moves and movement): weak_reference - only the shots, cuts and movement are kept.";
    fn motion_shots(cut: &str) -> String {
        format!(
            "[Shot 1] A medium shot frames <Subject 1>, the woman from <Picture 1>, as she waves.\n\
             [Shot 2] {cut} the camera cuts to a close-up of her smiling."
        )
    }
    fn video_codes(r: &LintReport) -> Vec<&str> {
        r.issues
            .iter()
            .map(|i| i.code.as_str())
            .filter(|c| c.contains("video") || *c == "retention-format" || *c == "missing-retention")
            .collect()
    }

    #[test]
    fn a_motion_video_prompt_passes_the_video_checks() {
        let text = std::fs::read_to_string(fixtures_dir().join("good_r2v_motion_6shots.txt")).expect("fixture");
        let mut ctx = video_ctx(VideoRole::Motion, &[0.0, 3.036, 4.605, 6.373, 8.041, 9.81]);
        ctx.duration_s = Some(11.0);
        let r = lint(&text, &ctx);
        assert!(r.ok, "{:#?}", r.issues);
        assert!(video_codes(&r).is_empty(), "{:#?}", r.issues);
        assert_eq!(r.shots.len(), 6);
    }

    #[test]
    fn reference_video_rules() {
        let ctx = video_ctx(VideoRole::Motion, &[0.0, 3.04]);
        let good = r2v_with(MOTION_DEFS, MOTION_SUMMARY, MOTION_RETENTION, &motion_shots("At 00:03.040,"));
        assert!(video_codes(&lint(&good, &ctx)).is_empty(), "{:#?}", lint(&good, &ctx).issues);
        // Cut times: 0.25 s either way is fine, more is not.
        let close = r2v_with(MOTION_DEFS, MOTION_SUMMARY, MOTION_RETENTION, &motion_shots("At 00:03.200,"));
        assert!(!has(&lint(&close, &ctx), "video-cut-time"));
        let late = r2v_with(MOTION_DEFS, MOTION_SUMMARY, MOTION_RETENTION, &motion_shots("At 00:04.000,"));
        let report = lint(&late, &ctx);
        assert_eq!(severity_of(&report, "video-cut-time"), Some(Severity::Warning));
        assert!(report.issues.iter().any(|i| i.message.contains("[Shot 2] At 00:03.040,")), "{:#?}", report.issues);
        // A shot count other than the video's.
        let three = video_ctx(VideoRole::Motion, &[0.0, 3.04, 4.6]);
        assert_eq!(severity_of(&lint(&good, &three), "video-shot-count"), Some(Severity::Warning));
        // Only <Video 1> exists, and it must be cited.
        let second = good.replace("only the shots, cuts", "only the shots of <Video 2>, cuts");
        assert_eq!(severity_of(&lint(&second, &ctx), "video-out-of-range"), Some(Severity::Error));
        let no_line = good.replace(
            "
<Video 1> (shots, cuts, camera moves and movement): weak_reference - only the shots, cuts and movement are kept.",
            "",
        );
        assert_ne!(no_line, good);
        assert_eq!(severity_of(&lint(&no_line, &ctx), "missing-retention"), Some(Severity::Warning));
        let recreate_ctx = video_ctx(VideoRole::Recreate, &[0.0, 3.04]);
        assert!(!has(
            &lint(&no_line.replace("woman in <Picture 1>", "woman in <Video 1>"), &recreate_ctx),
            "missing-retention"
        ));
        let uncited = r2v_with(
            MOTION_DEFS,
            "summary:\n[reference generation] The target video shows <Subject 1>; the woman in the reference is a different person.",
            "retention_analysis:\n<Subject 1> (appears in [Shot 1], [Shot 2]): fully_preserved - her face is retained.",
            &motion_shots("At 00:03.040,"),
        );
        assert_eq!(severity_of(&lint(&uncited, &ctx), "unused-video"), Some(Severity::Warning));
        // The person in a motion video is someone else: say so, and never define her from it.
        let not_excluded =
            good.replace("; the woman in <Video 1> is a different person and does not appear", " and her moves");
        assert_eq!(severity_of(&lint(&not_excluded, &ctx), "video-person-not-excluded"), Some(Severity::Warning));
        let from_video = good.replace("the woman in <Picture 1>", "the woman in <Video 1>");
        assert_eq!(severity_of(&lint(&from_video, &ctx), "video-person-as-subject"), Some(Severity::Warning));
        let official = good.replace(
            "the woman in <Picture 1>,",
            "the woman whose appearance comes from <Picture 1> and whose walking motion comes from <Video 1>,",
        );
        assert!(!has(&lint(&official, &ctx), "video-person-as-subject"), "the guide's own form");
        // A recreation takes the person from the video.
        let recreate = video_ctx(VideoRole::Recreate, &[0.0, 3.04]);
        assert!(!has(&lint(&from_video, &recreate), "video-person-as-subject"));
        assert!(!has(&lint(&from_video, &recreate), "video-subject-missing"));
        assert_eq!(severity_of(&lint(&good, &recreate), "video-subject-missing"), Some(Severity::Warning));
        assert!(!has(&lint(&not_excluded, &recreate), "video-person-not-excluded"));
        // The video's retention line: in brackets what it gives; its own definition line needs one.
        let no_brackets = good.replace("<Video 1> (shots, cuts, camera moves and movement):", "<Video 1>:");
        let report = lint(&no_brackets, &ctx);
        assert_eq!(severity_of(&report, "retention-format"), Some(Severity::Warning));
        assert!(report.issues.iter().any(|i| i.message.contains("cut and pacing structure")));
        let own_line = r2v_with(
            &format!("{MOTION_DEFS}\n<Video 1> is the reference for the shots, cuts and movement."),
            MOTION_SUMMARY,
            "retention_analysis:\n<Subject 1> (appears in [Shot 1], [Shot 2]): fully_preserved - her face is retained.",
            &motion_shots("At 00:03.040,"),
        );
        assert_eq!(severity_of(&lint(&own_line, &ctx), "missing-retention"), Some(Severity::Warning));
        // A reference video is [reference generation], never [video editing].
        let editing = good.replace("[reference generation]", "[video editing]");
        let report = lint(&editing, &ctx);
        assert_eq!(errs(&report), vec!["bad-task-tag"]);
        assert!(report.issues.iter().any(|i| i.message.contains("is [reference generation]")));
        // Without video facts the video line is still a retention line, and nothing else is checked.
        let unknown = r2v_ctx(6.0, 1, false);
        assert!(video_codes(&lint(&late, &unknown)).is_empty(), "{:#?}", lint(&late, &unknown).issues);
        assert!(video_codes(&lint(&second, &unknown)).is_empty());
    }

    #[test]
    fn retention_rules() {
        let ctx = r2v_ctx(6.0, 2, false);
        let bad_marker = RETENTION.replace("fully_preserved - her", "fully preserved - her");
        assert_eq!(errs(&lint(&r2v_with(DEFS, SUMMARY, &bad_marker, SHOT1), &ctx)), vec!["bad-retention-marker"]);
        let no_marker =
            RETENTION.replace("fully_preserved - her face and hair are retained", "her face and hair are retained");
        assert!(has(&lint(&r2v_with(DEFS, SUMMARY, &no_marker, SHOT1), &ctx), "bad-retention-marker"));
        let speaker = RETENTION.replace("her face and hair", "her (S1) face and hair");
        assert_eq!(errs(&lint(&r2v_with(DEFS, SUMMARY, &speaker, SHOT1), &ctx)), vec!["speaker-id-in-retention"]);
        let no_parens = RETENTION.replace("<Subject 1> (appears in [Shot 1]):", "<Subject 1>:");
        let report = lint(&r2v_with(DEFS, SUMMARY, &no_parens, SHOT1), &ctx);
        assert!(errs(&report).is_empty());
        assert_eq!(severity_of(&report, "retention-format"), Some(Severity::Warning));
        let one_line =
            "retention_analysis:\n<Subject 1> (appears in [Shot 1]): weak_reference - only her look is kept.";
        assert_eq!(
            severity_of(&lint(&r2v_with(DEFS, SUMMARY, one_line, SHOT1), &ctx), "missing-retention"),
            Some(Severity::Warning)
        );
    }

    #[test]
    fn shot_one_must_not_have_a_time() {
        let shot = SHOT1.replace("[Shot 1] A medium", "[Shot 1] At 00:00.000, a medium");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &r2v_ctx(6.0, 2, false));
        assert_eq!(errs(&report), vec!["shot1-time"]);
        assert!(!has(&report, "time-inside-shot"));
    }

    fn two_shots(second: &str) -> String {
        let shots = format!("{SHOT1}\n[Shot 2] {second} the camera cuts to a close-up of <Subject 1>. She smiles.");
        r2v_with(DEFS, MULTI_SUMMARY, RETENTION, &shots)
    }

    #[test]
    fn later_shots_need_at_timestamps() {
        let ctx = r2v_ctx(6.0, 2, false);
        let ok = lint(&two_shots("At 00:03.000,"), &ctx);
        assert!(errs(&ok).is_empty(), "{:#?}", ok.issues);
        assert_eq!(ok.shots.iter().map(|s| s.time_s).collect::<Vec<_>>(), vec![None, Some(3.0)]);
        assert!(!has(&ok, "cut-without-shot"));

        let around = lint(&two_shots("Around 00:03.000"), &ctx);
        assert_eq!(errs(&around), vec!["shot-time-format"]);
        assert!(around.issues[0].message.contains("At 00:03.000,"));
        assert_eq!(around.shots[1].time_s, Some(3.0));

        let no_comma = lint(&two_shots("At 00:03.000"), &ctx);
        assert_eq!(errs(&no_comma), vec!["shot-time-format"]);
        let seconds = lint(&two_shots("At 3 seconds,"), &ctx);
        assert_eq!(errs(&seconds), vec!["shot-time-format"]);
        assert_eq!(seconds.shots[1].time_s, Some(3.0));
        let missing = lint(&two_shots("Then"), &ctx);
        assert_eq!(errs(&missing), vec!["shot-time-missing"]);
        assert_eq!(missing.shots[1].time_s, None);
    }

    #[test]
    fn shot_times_increase_and_stay_inside_the_clip() {
        let ctx = r2v_ctx(6.0, 2, false);
        let three = format!(
            "{SHOT1}\n[Shot 2] At 00:04.000, the camera cuts to <Subject 1> at the table.\n[Shot 3] At 00:03.000, the camera cuts to her face."
        );
        assert_eq!(errs(&lint(&r2v_with(DEFS, MULTI_SUMMARY, RETENTION, &three), &ctx)), vec!["shot-time-order"]);
        assert_eq!(errs(&lint(&two_shots("At 00:07.000,"), &ctx)), vec!["shot-time-past-end"]);
        assert_eq!(errs(&lint(&two_shots("At 00:06.600,"), &ctx)), vec!["shot-time-past-end"]);
        // 6 s is really 6.58 s, so 6.5 s is still inside the clip (but a very short last shot).
        let late = lint(&two_shots("At 00:06.500,"), &ctx);
        assert!(errs(&late).is_empty(), "{:#?}", late.issues);
        assert_eq!(severity_of(&late, "short-shot"), Some(Severity::Info));
        // Unknown duration: no end check.
        let free = LintContext { duration_s: None, ..ctx.clone() };
        assert!(errs(&lint(&two_shots("At 00:30.000,"), &free)).is_empty());
        let renumbered = two_shots("At 00:03.000,").replace("[Shot 2]", "[Shot 3]");
        assert!(has(&lint(&renumbered, &ctx), "shot-numbering"));
    }

    #[test]
    fn times_and_cuts_inside_a_shot_warn() {
        let ctx = r2v_ctx(6.0, 2, false);
        let timed = format!("{SHOT1} At 00:01.200, she smiles.");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &timed), &ctx);
        assert!(errs(&report).is_empty());
        assert_eq!(severity_of(&report, "time-inside-shot"), Some(Severity::Warning));
        let cut = format!("{SHOT1} Then the camera cuts to a close-up of her face.");
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, &cut), &ctx);
        assert_eq!(severity_of(&report, "cut-without-shot"), Some(Severity::Warning));
    }

    #[test]
    fn single_take_claims_with_several_shots_are_errors() {
        let ctx = r2v_ctx(6.0, 2, false);
        let shots = format!("{SHOT1}\n[Shot 2] At 00:03.000, the camera cuts to a close-up of <Subject 1>.");
        let summaries = [
            SUMMARY.to_string(),
            MULTI_SUMMARY.replace("with cuts", "with no cuts"),
            MULTI_SUMMARY.replace("with cuts", "in a single continuous take"),
        ];
        for summary in summaries {
            let report = lint(&r2v_with(DEFS, &summary, RETENTION, &shots), &ctx);
            assert_eq!(errs(&report), vec!["single-take-with-shots"], "{summary}");
        }
        let report = lint(&r2v_with(DEFS, SUMMARY, RETENTION, SHOT1), &ctx);
        assert!(!has(&report, "single-take-with-shots"));
        // "Without cutting" inside a shot describes that shot, not the whole video.
        let held = shots.replace("She walks", "The camera holds a static shot without cutting away. She walks");
        let report = lint(&r2v_with(DEFS, MULTI_SUMMARY, RETENTION, &held), &ctx);
        assert!(errs(&report).is_empty(), "{:#?}", report.issues);
        let style = format!("{STYLE} It plays with no cuts.");
        let claimed = r2v_with(DEFS, MULTI_SUMMARY, RETENTION, &shots).replace(STYLE, &style);
        assert_eq!(errs(&lint(&claimed, &ctx)), vec!["single-take-with-shots"]);
    }

    #[test]
    fn shot_references_inside_the_description_are_not_new_shots() {
        let ctx = r2v_ctx(3.0, 2, false);
        let base = std::fs::read_to_string(fixtures_dir().join("good_r2v_e2.txt")).expect("fixture");
        let referenced =
            base.replace("in her white blouse,", "in her white blouse, framed like the opening of [Shot 1],");
        assert_ne!(referenced, base);
        let report = lint(&referenced, &ctx);
        assert!(errs(&report).is_empty(), "{:#?}", report.issues);
        assert_eq!(report.shots.iter().map(|s| (s.number, s.time_s)).collect::<Vec<_>>(), [(1, None), (2, Some(1.5))]);
        assert!(!has(&report, "shot-count-mismatch") && !has(&report, "many-cuts"));
        // A reference to a shot that does not exist is reported.
        let report = lint(&base.replace("in her white blouse,", "in her white blouse, as in [Shot 4],"), &ctx);
        assert_eq!(severity_of(&report, "unknown-shot"), Some(Severity::Warning));
        // A shot opened after a sentence end on the same line still counts.
        let inline = base.replace("Hey, you made it.</d>\n[Shot 2]", "Hey, you made it.</d> [Shot 2]");
        assert_ne!(inline, base);
        assert_eq!(lint(&inline, &ctx).shots.len(), 2);
        let inline = base.replace(" (S1) says: <d>[English] Hey, you made it.</d>\n[Shot 2]", " waves.  [Shot 2]");
        assert_eq!(lint(&inline, &ctx).shots.len(), 2);
    }

    #[test]
    fn quoted_on_screen_text_is_not_speech_or_a_time() {
        let ctx = r2v_ctx(6.0, 2, false);
        let with = |line: &str| lint(&r2v_with(DEFS, SUMMARY, RETENTION, &format!("{SHOT1} {line}")), &ctx);
        let sign = with("Behind her hangs a sign that says \"NO DOGS\", and her T-shirt says \"NYC\".");
        assert!(!has(&sign, "dialogue-not-tagged"), "{:#?}", sign.issues);
        let clock = with("A park clock reading \"4:15\" hangs above the door.");
        assert!(!has(&clock, "time-inside-shot"), "{:#?}", clock.issues);
        let spoken = with("<Subject 1> (S1) says, <d>[English] Meet me at 4:15.</d>");
        assert!(!has(&spoken, "time-inside-shot") && !has(&spoken, "dialogue-not-tagged"), "{:#?}", spoken.issues);
        // People still have to be tagged.
        let talk = with("She looks at the sign and says \"Wow.\"");
        assert_eq!(severity_of(&talk, "dialogue-not-tagged"), Some(Severity::Warning));
        assert_eq!(severity_of(&with("At 00:02.000 she smiles."), "time-inside-shot"), Some(Severity::Warning));
    }

    #[test]
    fn summary_shot_count_and_unknown_shots_warn() {
        let ctx = r2v_ctx(6.0, 2, false);
        let shots = format!("{SHOT1}\n[Shot 2] At 00:03.000, the camera cuts to a close-up of <Subject 1>.");
        let summary = MULTI_SUMMARY.replace("with cuts", "in three shots");
        let report = lint(&r2v_with(DEFS, &summary, RETENTION, &shots), &ctx);
        assert_eq!(severity_of(&report, "shot-count-mismatch"), Some(Severity::Warning));
        let summary = MULTI_SUMMARY.replace("with cuts", "in two shots");
        assert!(!has(&lint(&r2v_with(DEFS, &summary, RETENTION, &shots), &ctx), "shot-count-mismatch"));
        let retention =
            RETENTION.replace("<Subject 1> (appears in [Shot 1])", "<Subject 1> (appears in [Shot 1], [Shot 3])");
        let report = lint(&r2v_with(DEFS, MULTI_SUMMARY, &retention, &shots), &ctx);
        assert_eq!(severity_of(&report, "unknown-shot"), Some(Severity::Warning));
    }

    #[test]
    fn description_word_limits() {
        let ctx = r2v_ctx(6.0, 2, false);
        let with_words = |n: usize| {
            let shot = format!("[Shot 1] <Subject 1> and <Subject 2> {}", "word ".repeat(n));
            lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &ctx)
        };
        assert_eq!(severity_of(&with_words(50), "description-short"), Some(Severity::Warning));
        let mid = with_words(250);
        assert_eq!(severity_of(&mid, "description-below-target"), Some(Severity::Info));
        assert!(!has(&mid, "description-short"));
        let good = with_words(400);
        assert!(
            !has(&good, "description-short")
                && !has(&good, "description-below-target")
                && !has(&good, "description-long")
        );
        assert!(good.description_words > 400 && good.description_words < 450, "{}", good.description_words);
        assert_eq!(severity_of(&with_words(700), "description-long"), Some(Severity::Info));
        let far = with_words(1300);
        assert_eq!(severity_of(&far, "description-too-long"), Some(Severity::Warning));
        assert!(!has(&far, "description-long"));
        // Six shots of a reference video need their words: 700 is no fault there, 900 is.
        let six = LintContext {
            video: Some(crate::video::VideoFacts {
                shot_starts: vec![0.0, 2.0, 4.0, 6.0, 8.0, 10.0],
                ..Default::default()
            }),
            ..ctx.clone()
        };
        let long_with_video = |n: usize| {
            let shot = format!("[Shot 1] <Subject 1> and <Subject 2> {}", "word ".repeat(n));
            lint(&r2v_with(DEFS, SUMMARY, RETENTION, &shot), &six)
        };
        assert!(!has(&long_with_video(700), "description-long"));
        assert!(has(&long_with_video(900), "description-long"));
    }

    #[test]
    fn no_subtitles_line_and_style_sentence() {
        let ctx = r2v_ctx(6.0, 2, false);
        let text = base_r2v().replace(" No subtitles, captions, text, watermarks or logos.", "");
        assert_eq!(severity_of(&lint(&text, &ctx), "no-subtitles-line"), Some(Severity::Info));
        assert!(!has(&lint(&base_r2v(), &ctx), "no-subtitles-line"));
        let no_style = base_r2v().replace(&format!("{STYLE}\n"), "");
        assert!(has(&lint(&no_style, &ctx), "missing-style-sentence"));
        let odd_style = base_r2v().replace("The target video is a cinematic", "A cinematic");
        assert_eq!(severity_of(&lint(&odd_style, &ctx), "style-sentence-start"), Some(Severity::Info));
    }

    #[test]
    fn soundscape_and_music_rules() {
        let ctx = r2v_ctx(6.0, 2, false);
        let talk = base_r2v().replace(SOUND, "overall_soundscape: Room tone. She (S1) says, <d>[English] Hi.</d>");
        assert_eq!(severity_of(&lint(&talk, &ctx), "dialogue-in-soundscape"), Some(Severity::Warning));
        let long_music = base_r2v().replace(MUSIC, "non_diegetic_music: Piano. Strings. Drums. Bass.");
        assert_eq!(severity_of(&lint(&long_music, &ctx), "music-long"), Some(Severity::Info));
        let long_sound = base_r2v().replace(SOUND, "overall_soundscape: Rain. Wind. Steps. Doors. Birds.");
        assert_eq!(severity_of(&lint(&long_sound, &ctx), "soundscape-long"), Some(Severity::Info));
    }

    #[test]
    fn dialogue_rules() {
        let ctx = r2v_ctx(6.0, 2, false);
        let with = |line: &str| lint(&r2v_with(DEFS, SUMMARY, RETENTION, &format!("{SHOT1} {line}")), &ctx);
        let good = with("<Subject 1> (S1) says, <d>[English] Good morning.</d>");
        assert!(
            !has(&good, "dialogue-language") && !has(&good, "dialogue-speaker") && !has(&good, "dialogue-not-tagged")
        );
        assert_eq!(
            severity_of(&with("<Subject 1> (S1) says, <d>Good morning.</d>"), "dialogue-language"),
            Some(Severity::Warning)
        );
        assert_eq!(
            severity_of(&with("She says, <d>[English] Good morning.</d>"), "dialogue-speaker"),
            Some(Severity::Warning)
        );
        assert_eq!(errs(&with("<Subject 1> (S1) says, <d>[English] Good morning.")), vec!["dialogue-unclosed"]);
        assert_eq!(severity_of(&with("She says \"Good morning.\""), "dialogue-not-tagged"), Some(Severity::Warning));
    }

    #[test]
    fn lora_triggers_must_be_word_for_word() {
        let triggers = |list: &[&str]| list.iter().map(|t| t.to_string()).collect::<Vec<_>>();
        let mut ctx = r2v_ctx(6.0, 2, false);
        let text = base_r2v();
        assert!(lint(&text, &ctx).ok);
        ctx.lora_triggers = triggers(&["walks to the window table", "pushes in with small amplitude"]);
        assert!(lint(&text, &ctx).ok, "both are there word for word");
        ctx.lora_triggers = triggers(&["her hair blowing in the wind", "Walks To The Window Table"]);
        let report = lint(&text, &ctx);
        assert_eq!(errs(&report), vec!["lora-trigger-missing"]);
        assert_eq!(severity_of(&report, "lora-trigger-altered"), Some(Severity::Warning));
        let altered = report.issues.iter().find(|i| i.code == "lora-trigger-altered").unwrap();
        assert_eq!(altered.line, Some(14));
        assert!(altered.message.contains("\"walks to the window table\""), "{}", altered.message);
        ctx.lora_triggers = triggers(&["sits down slowly"]);
        assert_eq!(errs(&lint(&text, &ctx)), vec!["lora-trigger-missing"]);
    }

    #[test]
    fn a_prompt_cut_mid_sentence_is_reported() {
        let ctx = r2v_ctx(6.0, 2, false);
        let full = base_r2v();
        let cut = &full[..full.find("The camera pushes in").unwrap() + "The camera pushes".len()];
        let report = lint(cut, &ctx);
        let issue = report.issues.iter().find(|i| i.code == "prompt-cut-off").expect("cut off");
        assert_eq!(issue.severity, Severity::Warning);
        assert!(issue.message.contains("`detailed_description:`"), "{}", issue.message);
        assert!(issue.message.contains("(\"...w table and sits down. The camera pushes\")"), "{}", issue.message);
        assert_eq!(issue.line, Some(14), "the [Shot 1] line, where it stops");
        assert_eq!(errs(&report), vec!["missing-section"; 2], "soundscape and music");
        assert!(report.issues.iter().any(|i| i.message.contains("`overall_soundscape:` is missing: write it")));

        let music = |text: &str| base_r2v().replace(MUSIC, text);
        for ok in [
            "non_diegetic_music: N/A",
            "non_diegetic_music: Soft piano!",
            "non_diegetic_music: A voice sings <d>[English] (S1) \"Hello.\"</d>",
        ] {
            assert!(!has(&lint(&music(ok), &ctx), "prompt-cut-off"), "{ok}");
        }
        assert!(has(&lint(&music("non_diegetic_music: Soft piano with a"), &ctx), "prompt-cut-off"));
        let notes = music("non_diegetic_music: N/A\n\nWant it longer");
        assert!(!has(&lint(&notes, &ctx), "prompt-cut-off"), "notes are text-after-sections");
    }

    #[test]
    fn pasted_first_frame_text_and_empty_prompt() {
        // The removed first-frame (f2v) format is reported, not checked as a kind of its own.
        let old = "For the target video, at 0.00 seconds into the target video, <Picture 1> (from [Shot 1]) is fully referenced.\n\nintegrated_multimodal_description: [Shot 1] A woman walks to a table.\n\noverall_soundscape: Quiet.\n\nnon_diegetic_music: N/A\n";
        let report = lint(old, &r2v_ctx(6.0, 1, false));
        assert_eq!(report.mode, Mode::R2v);
        assert!(has(&report, "f2v-words-in-r2v") && has(&report, "missing-section"), "{:#?}", report.issues);
        let stray = base_r2v().replace(SHOT1, &format!("{SHOT1} Her integrated_multimodal_description stays."));
        assert_eq!(errs(&lint(&stray, &r2v_ctx(6.0, 2, false))), vec!["f2v-words-in-r2v"]);

        let empty = lint("   \n", &LintContext::default());
        assert_eq!(errs(&empty), vec!["empty-prompt"]);
        assert_eq!(empty.score, 75);
        assert!(!empty.ok);
    }

    #[test]
    fn loose_timestamps_and_counters() {
        assert_eq!(parse_loose_time("00:05.000"), Some(5.0));
        assert_eq!(parse_loose_time("00:05,250"), Some(5.25));
        assert_eq!(parse_loose_time("01:02.500"), Some(62.5));
        assert_eq!(parse_loose_time("3.5 s"), Some(3.5));
        assert_eq!(parse_loose_time("4 seconds"), Some(4.0));
        assert_eq!(parse_loose_time("soon"), None);
        assert_eq!(sentence_count("N/A"), 1);
        assert_eq!(sentence_count("One. Two! Three? Four"), 4);
        assert_eq!(word_count("<Subject 1> walks - fast."), 4);
        assert_eq!(number_word("Three"), Some(3));
        assert_eq!(number_word("12"), Some(12));
    }
}
