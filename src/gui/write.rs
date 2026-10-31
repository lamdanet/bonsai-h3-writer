//! Write workspace: request builder -> Bonsai -> H3 prompt with lint report.
//!
//! Left toolbar: Mode, Templates, Tips. Centre: the **Request** area (Builder / Text tabs and the
//! Write button) above the **Prompt** area (reasoning, the prompt, Copy / Save .txt). Right
//! panel: Bonsai, Generation, Check, Fix, Checklist, Last run.
//!
//! The Motion workspace is a second view of the same form for a motion prompt from a reference
//! video. The video is its own: Write neither shows nor sends it ([`WriteState::form_to_send`]),
//! and work with a video opens there ([`WriteState::page`]).
//!
//! A job streams into the Prompt area (read-only while it runs); a failed or cancelled job puts
//! the previous prompt back. A pasted prompt, also a cut-off one, is checked as the kind it is.
//! Fixing happens in the Fix workspace (`fix_ws`): the Fix card and Fix from check hand the prompt
//! on screen over with what it was written from ([`WriteState::handoff`]), and a version comes
//! back with [`WriteState::show_fixed`].
//! Replacing the work on screen (Open in Write, a new answer over an edited prompt) offers Undo
//! for a few seconds. The form, the request text and the prompt survive a restart
//! (`draft.json` in the config folder). `BH3_DEMO=1` fills the form and the prompt instead
//! (screenshots; no draft is read or saved, and no picture is described).
//!
//! Pictures: a picture picked for a reference is described once by Bonsai's vision input
//! (`JobKind::Describe`, setting `auto_describe`) into its empty description, so the prompt is
//! written from text. Text the user typed is never overwritten: such a card offers "Describe with
//! Bonsai" instead, and a description that arrives after the user typed is offered, not written.
//!
//! LoRAs: the LoRAs panel adds LoRAs to the request (`RequestSpec::loras`), from the saved ones
//! (`loras.json`, shared with `bh3 --lora` and MCP) or new; their trigger words are asked for word
//! for word and checked (`lora-trigger-missing`). Save keeps a card's LoRA for later.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use bh3::client::Timings;
use bh3::config::AppConfig;
use bh3::describe;
use bh3::gen::{GenParams, Mode, ThinkingMode};
use bh3::history::HistoryEntry;
use bh3::lengths;
use bh3::library::{Library, Template};
use bh3::lint::{self, LintContext, LintIssue, LintReport, Severity};
use bh3::lora::{self, Lora, LoraList};
use bh3::request::{
    self, CameraPreset, DialogueLine, RefImage, RefRole, RequestSpec, StylePreset, IMAGE_SECONDS, IMAGE_TOKENS,
};
use bh3::server::ServerState;
use bh3::service::{phase, Command, Event, JobId, JobKind, StatusSnapshot};
use bh3::variants::{self, SetFacts};
use bh3::video as vid;
use bh3::writer::{self, FollowUp, WriteJob, WriteOutcome};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, TextStyle, Ui,
};
use serde::{Deserialize, Serialize};

use super::app::{AppState, ToastKind, Workspace};
use super::theme::{self, Palette};
use super::util;
use super::video_panel::{self, VideoEvent, VideoSlot, VideoWork};
use super::widgets::{self, icons};

/// Thumbnail size of a reference picture.
const THUMB: f32 = 104.0;
/// Box around one reference (an inset darker than the card it sits in).
const CARD_FILL: Color32 = Color32::from_rgb(19, 21, 26);
const CARD_LINE: Color32 = Color32::from_rgb(40, 44, 53);
/// Hover fill of clickable list rows (lint issues).
const ROW_HOVER: Color32 = Color32::from_rgb(36, 40, 49);
/// Height of the bar with the Write button under the request.
const ACTION_BAR_H: f32 = 46.0;
/// Width of the Write / Cancel button.
const ACTION_BUTTON_W: f32 = 190.0;
/// Id of the prompt editor (the Check panel moves its cursor).
const PROMPT_EDITOR: &str = "write-prompt-editor";
/// The prompt shown with `BH3_DEMO=1` (a tested r2v answer: 6 s, 2 refs, one take).
const DEMO_PROMPT: &str = include_str!("../../tests/fixtures/good_r2v_romance_1.txt");
/// The Write draft in the config folder (see [`Draft`]).
const DRAFT_FILE: &str = "draft.json";
/// The Motion page's draft in the config folder.
const MOTION_DRAFT_FILE: &str = "motion_draft.json";
/// Seconds between draft checks; it is written only when it changed.
const DRAFT_EVERY: f64 = 2.0;
/// Seconds the Undo offer stays after the work on screen was replaced.
const UNDO_SECS: f64 = 10.0;

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

/// Tab of the Request area.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum RequestTab {
    #[default]
    Builder,
    Text,
}

/// The request behind the current prompt (the earlier turn of a follow-up fix).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SentRequest {
    mode: Mode,
    text: String,
    /// The form when it was sent (its ticked pictures go along with fixes, also with own wording;
    /// Fix offers its pictures and video to show Bonsai).
    pub(super) spec: Option<RequestSpec>,
    /// `text` was built from `spec` (then the form is saved to History with the fixes).
    form_text: bool,
    lint_ctx: LintContext,
    /// The fixes that made the prompt from the answer to `text`, oldest first (a later fix sends
    /// them along, so a prompt written again keeps them). `text` is empty for a pasted prompt.
    pub(super) fixes: Vec<String>,
}

/// The prompt on screen, handed over to the Fix workspace (see [`WriteState::handoff`]).
pub(super) struct Handoff {
    pub prompt: String,
    pub ctx: LintContext,
    pub sent: Option<SentRequest>,
    pub history_id: Option<String>,
}

impl SentRequest {
    /// What a History entry's prompt was written from: its request and form, the facts it was
    /// checked against and the fixes of its chain.
    pub(super) fn of_entry(entry: &HistoryEntry) -> Self {
        Self {
            mode: entry.mode,
            text: entry.original_request().to_string(),
            spec: entry.spec.clone(),
            form_text: entry.spec.is_some(),
            lint_ctx: writer::entry_lint_context(entry),
            fixes: bh3::history::split_fixes(&entry.request).1.into_iter().map(str::to_string).collect(),
        }
    }

    /// The request behind a pasted prompt: none, checked against `lint_ctx`.
    pub(super) fn pasted(lint_ctx: LintContext) -> Self {
        Self { mode: lint_ctx.mode, lint_ctx, ..Self::default() }
    }
}

/// What the Prompt area showed before a job started (put back when it fails or is cancelled).
#[derive(Clone, Debug, Default)]
struct PromptSnapshot {
    prompt: String,
    reasoning: String,
    lint: Option<LintReport>,
    prompt_ctx: Option<LintContext>,
    /// The prompt had hand edits.
    edited: bool,
}

/// A job of this workspace that has not finished yet.
struct RunningJob {
    id: JobId,
    job: WriteJob,
    /// The request the prompt is written from, with the fixes of a fix (becomes `last_sent` when it
    /// succeeds).
    sent: Option<SentRequest>,
    phase: String,
    /// `AppState::time` when it was submitted.
    started: f64,
    cancel_requested: bool,
    previous: PromptSnapshot,
}

impl RunningJob {
    fn is_fix(&self) -> bool {
        self.job.followup.is_some()
    }

    fn status_text(&self, now: f64) -> String {
        let secs = (now - self.started).max(0.0) as u64;
        let what = if self.is_fix() { "Fix: " } else { "" };
        format!("{what}{} {}", self.phase, widgets::fmt_secs(secs))
    }
}

/// A picture Bonsai is describing for the reference cards with this picture and role.
#[derive(Clone, Debug)]
struct DescribeJob {
    id: JobId,
    path: PathBuf,
    role: RefRole,
    /// The description when it was asked for (an explicit "Describe with Bonsai" replaces it,
    /// unless the user changes it meanwhile).
    replaces: String,
    /// `AppState::time` when it was asked for.
    started: f64,
    phase: String,
    cancel_requested: bool,
}

impl DescribeJob {
    fn status_text(&self, now: f64) -> String {
        let secs = widgets::fmt_secs((now - self.started).max(0.0) as u64);
        match self.phase.as_str() {
            phase::QUEUED => format!("Waiting for the job before... {secs}"),
            phase::STARTING | phase::LOADING | phase::WAIT_STOP | phase::CANCELLING => {
                format!("{} {secs}", self.phase)
            }
            _ => format!("Describing... {secs}"),
        }
    }
}

/// What a reference card shows after a describe ended without writing its text.
#[derive(Clone, Debug, PartialEq)]
enum DescribeNote {
    /// The describe failed (the error, ready to show).
    Failed(String),
    /// The user changed the text while Bonsai looked: its description is offered instead.
    Offer(String),
}

/// Where the numbers of the Last run panel come from.
#[derive(Clone, Debug, PartialEq)]
enum RunSource {
    Written,
    Fixed,
    /// Opened from History (its date).
    Opened(String),
}

/// Numbers of the last finished job (or of the entry opened from History).
#[derive(Clone, Debug)]
struct LastRun {
    source: RunSource,
    history_id: Option<String>,
    timings: Option<Timings>,
    finish_reason: String,
    elapsed_ms: Option<u64>,
    max_tokens: u32,
}

#[derive(Default)]
pub struct WriteState {
    /// The form was set up (from the draft or the settings) or by `load_entry`.
    initialized: bool,
    /// This is the Motion page's state (`AppState::motion`): a motion prompt from a video (only
    /// its pictures, video, LoRAs, length, style and notes are sent: [`motion_only`]). Write and
    /// Motion each have their own form, prompt and draft; they share only the saved LoRAs.
    motion: bool,
    spec: RequestSpec,
    tab: RequestTab,
    /// Request text; follows `spec.build_text()` until it is edited.
    text: String,
    edited: bool,
    /// The edited text started as the form's own text (the form fills in the facts the text does
    /// not state); false for a template, a typed request from History or a text typed from scratch.
    text_from_form: bool,
    /// Check facts of a typed request opened from History (its form was not saved).
    text_ctx: Option<LintContext>,
    prompt: String,
    reasoning: String,
    lint: Option<LintReport>,
    /// What the prompt is checked against (the job's context); `None` = the request's.
    prompt_ctx: Option<LintContext>,
    /// The prompt was edited by hand since it was written or loaded.
    prompt_edited: bool,
    job: Option<RunningJob>,
    /// Jobs still running after `load_entry` replaced the view (their answers go to History).
    background: Vec<RunningJob>,
    /// The answer of a finished background job, until it is shown or dismissed.
    earlier: Option<Box<Earlier>>,
    /// The request the current prompt was written from (`None` for a pasted prompt).
    last_sent: Option<SentRequest>,
    /// History id of the current prompt (parent of the next fix).
    parent_id: Option<String>,
    last_run: Option<LastRun>,
    /// One level of undo after the work on screen was replaced.
    undo: Option<Undo>,
    /// Ticked checklist items (`section \n item`).
    ticks: HashSet<String>,
    /// r2v roles and pin before switching to f2v (restored when switching back).
    r2v_roles: Vec<RefRole>,
    r2v_pinned: bool,
    /// Select this 1-based line in the prompt editor (from the Check panel).
    jump_to_line: Option<usize>,
    /// Generation settings changed: save when the pointer is released.
    config_dirty: bool,
    /// The text this workspace last put into `app.activity`.
    activity: Option<String>,
    draft: DraftSaver,
    /// Pictures being described, at most one job per picture and role.
    describes: Vec<DescribeJob>,
    /// Failures and offers of finished describes, per picture and role.
    describe_notes: HashMap<(PathBuf, RefRole), DescribeNote>,
    /// The saved LoRAs (`loras.json`), offered in the LoRAs panel.
    saved_loras: LoraList,
    /// Why `loras.json` could not be read (then nothing is saved over it).
    loras_error: Option<String>,
    /// A saved LoRA whose Delete was clicked once (the second click deletes it).
    lora_delete: Option<String>,
    /// The jobs behind the Reference video card.
    video_work: VideoWork,
    /// The Motion page's other forms of the prompt.
    forms: FormsView,
}

/// The Motion page's other forms of the prompt ([`variants`]): without the video, and one
/// single take per cut.
#[derive(Default)]
struct FormsView {
    /// Length of each single-take clip (0: [`FormsView::DEFAULT_CLIP_S`]).
    clip_s: u32,
    /// The form shown in its window: what it is, its text and its check.
    shown: Option<(String, String, LintReport)>,
}

impl FormsView {
    /// 5 s: long enough for a shot's move and a hold (the clips that matched the video best).
    const DEFAULT_CLIP_S: u32 = 5;

    fn clip_seconds(&self) -> u32 {
        if self.clip_s == 0 {
            Self::DEFAULT_CLIP_S
        } else {
            self.clip_s
        }
    }
}

impl WriteState {
    /// The Motion page's state: an r2v form with the Builder (never an edited text) and its own
    /// draft (`motion_draft.json`).
    pub fn motion_page() -> Self {
        let mut ws = Self { motion: true, ..Self::default() };
        ws.spec.mode = Mode::R2v;
        ws
    }

    /// Load a history entry (its form when saved, else its request text, and its prompt) for editing
    /// or follow-up fixes. Called by the History workspace ("Open in Write"). Work that was on
    /// screen can be brought back with Undo for a few seconds.
    pub fn load_entry(&mut self, entry: &bh3::history::HistoryEntry) {
        let saved = (self.initialized && self.has_work()).then(|| self.snapshot());
        self.initialized = true;
        if let Some(job) = self.job.take() {
            // It keeps running and its answer is saved to History (and offered with Show).
            self.background.push(job);
        }
        let ctx = writer::entry_lint_context(entry);
        self.spec = match &entry.spec {
            Some(spec) => spec.clone(),
            None => default_spec(entry.mode, entry.duration_s.unwrap_or(0)),
        };
        self.text = entry.original_request().to_string();
        self.edited = entry.spec.is_none();
        self.text_from_form = entry.spec.is_some();
        self.text_ctx = entry.spec.is_none().then(|| ctx.clone());
        self.tab = if entry.spec.is_some() { RequestTab::Builder } else { RequestTab::Text };
        self.prompt = entry.output.clone();
        self.reasoning = entry.reasoning.clone();
        self.lint = (!self.prompt.trim().is_empty()).then(|| lint::lint(&self.prompt, &ctx));
        self.prompt_ctx = Some(ctx.clone());
        self.prompt_edited = false;
        self.parent_id = Some(entry.id.clone()).filter(|id| !id.is_empty());
        self.last_sent = Some(SentRequest::of_entry(entry));
        self.last_run = Some(LastRun {
            source: RunSource::Opened(entry.short_date()),
            history_id: self.parent_id.clone(),
            timings: entry.timings.clone(),
            finish_reason: String::new(),
            elapsed_ms: None,
            max_tokens: entry.params.max_tokens,
        });
        self.r2v_roles.clear();
        self.jump_to_line = None;
        self.undo = saved.map(|saved| {
            let title = if entry.title.trim().is_empty() { "the entry" } else { entry.title.trim() };
            Undo::new(format!("Opened \u{201c}{title}\u{201d} from History"), true, saved)
        });
    }

    /// The prompt on screen for the Fix workspace: the prompt, the facts it is checked against,
    /// what it was written from (with the fixes behind it) and its History id. `None` without a
    /// prompt or while a job writes one.
    pub(super) fn handoff(&self) -> Option<Handoff> {
        if self.job.is_some() || self.prompt.trim().is_empty() {
            return None;
        }
        Some(Handoff {
            prompt: self.prompt.clone(),
            ctx: self.prompt_context(),
            sent: self.last_sent.clone(),
            history_id: self.parent_id.clone(),
        })
    }

    /// A job is writing a prompt here.
    pub(super) fn is_busy(&self) -> bool {
        self.job.is_some()
    }

    /// Show a version from the Fix workspace: its prompt, checked against `ctx`, written from
    /// `sent` (with the fixes behind it), History id `history_id`. The prompt on screen can come
    /// back with Undo.
    pub(super) fn show_fixed(
        &mut self,
        prompt: &str,
        ctx: LintContext,
        sent: Option<SentRequest>,
        history_id: Option<String>,
    ) {
        let saved = (self.initialized && !self.prompt.trim().is_empty()).then(|| self.snapshot());
        self.prompt = prompt.to_string();
        self.reasoning.clear();
        self.prompt_ctx = Some(ctx);
        self.prompt_edited = false;
        self.parent_id = history_id;
        self.last_sent = sent;
        self.jump_to_line = None;
        self.relint();
        self.undo = saved.map(|saved| Undo::new("The prompt from Fix replaced yours".to_string(), false, saved));
    }

    /// Put Bonsai's description of `path` for `role` into the cards with that picture and role
    /// ([`describe::apply`]: an empty text, Bonsai's own text, or still `replaces`). A card whose
    /// text the user changed meanwhile keeps it and gets the description offered. Returns the
    /// number of cards written.
    fn take_description(&mut self, path: &Path, role: RefRole, text: &str, replaces: &str) -> usize {
        let (mut written, mut offered) = (0, false);
        for r in self.spec.refs.iter_mut().filter(|r| r.image_path.as_deref() == Some(path) && r.role == role) {
            if describe::apply(r, text, replaces) {
                written += 1;
            } else {
                offered = true;
            }
        }
        let key = (path.to_path_buf(), role);
        if offered {
            self.describe_notes.insert(key, DescribeNote::Offer(text.to_string()));
        } else {
            self.describe_notes.remove(&key);
        }
        written
    }

    /// The describe job of a card (its picture and role).
    fn describe_job_of(&self, r: &RefImage) -> Option<&DescribeJob> {
        let path = r.image_path.as_deref()?;
        self.describes.iter().find(|d| d.path == path && d.role == r.role)
    }

    /// The first used reference whose picture is being described (`Ref 2`), if any.
    fn describing_ref(&self) -> Option<String> {
        let mode = self.spec.mode;
        let used = &self.spec.refs[..self.spec.refs.len().min(request::max_refs(mode))];
        used.iter().position(|r| self.describe_job_of(r).is_some()).map(|i| ref_name(mode, i))
    }

    /// Keep the request text in step with the form until it is edited.
    fn sync_text(&mut self) {
        if !self.edited {
            self.text_from_form = true;
            let built = self.form_to_send().build_text();
            if built != self.text {
                self.text = built;
            }
        }
    }

    fn rebuild_text(&mut self) {
        self.edited = false;
        self.text_from_form = true;
        self.text_ctx = None;
        self.text = self.form_to_send().build_text();
    }

    fn use_template(&mut self, template: &Template) {
        self.text = template.text.clone();
        self.edited = true;
        self.text_from_form = false;
        self.text_ctx = None;
        self.tab = RequestTab::Text;
    }

    /// Check facts of the edited request text: what the text states, the rest from the form while
    /// the text started as the form's own text (or from the History entry it was opened from).
    fn text_lint_context(&self) -> LintContext {
        let mode = self.spec.mode;
        let stated = request::context_from_text(mode, &self.text);
        if self.text_from_form {
            request::fill_missing(stated, &self.form_to_send().lint_context())
        } else if let Some(entry_ctx) = self.text_ctx.as_ref().filter(|c| c.mode == mode) {
            request::fill_missing(stated, entry_ctx)
        } else {
            stated
        }
    }

    /// Write sends the Text tab's own wording: it was edited and that tab is open. With the
    /// Builder open the form is sent (an edited template behind the Builder was sent instead of
    /// the woman and video on screen, and Bonsai made up two people on a city street).
    fn sends_text(&self) -> bool {
        self.edited && self.tab == RequestTab::Text
    }

    /// Check facts of the request as it would be sent now.
    fn request_lint_context(&self) -> LintContext {
        if self.sends_text() {
            self.text_lint_context()
        } else {
            self.form_to_send().lint_context()
        }
    }

    /// The form Write sends: all of it but the reference video (the Motion page's own), or in
    /// the Motion workspace only its motion parts.
    fn form_to_send(&self) -> RequestSpec {
        if self.motion {
            motion_only(&self.spec)
        } else {
            RequestSpec { video: None, ..self.spec.clone() }
        }
    }

    /// What the prompt is checked against: its job's facts, else the request's (a pasted prompt).
    /// A pasted prompt of the other kind is checked and fixed as that kind, without the form's
    /// picture facts (they are for the form's kind) but with its LoRA triggers.
    fn prompt_context(&self) -> LintContext {
        if let Some(ctx) = &self.prompt_ctx {
            return ctx.clone();
        }
        let ctx = self.request_lint_context();
        match lint::detect_mode(&self.prompt) {
            Some(mode) if mode != ctx.mode => {
                LintContext { mode, lora_triggers: ctx.lora_triggers, ..LintContext::default() }
            }
            _ => ctx,
        }
    }

    /// Check the prompt again (after an edit).
    fn relint(&mut self) {
        if self.prompt.trim().is_empty() {
            self.lint = None;
            return;
        }
        self.lint = Some(lint::lint(&self.prompt, &self.prompt_context()));
    }

    fn clear_prompt(&mut self) {
        self.prompt.clear();
        self.reasoning.clear();
        self.lint = None;
        self.forget_prompt_source();
        self.jump_to_line = None;
    }

    /// The prompt on screen is not the answer it was (cleared, emptied or pasted over): its
    /// request, check facts and History parent no longer apply.
    fn forget_prompt_source(&mut self) {
        self.prompt_ctx = None;
        self.parent_id = None;
        self.last_sent = None;
        self.prompt_edited = false;
    }

    /// Something worth keeping: a prompt (or a job writing one), own request wording or a
    /// filled-in form.
    fn has_work(&self) -> bool {
        self.job.is_some()
            || !self.prompt.trim().is_empty()
            || (self.edited && !self.text.trim().is_empty())
            || self.spec != default_spec(self.spec.mode, self.spec.duration_s)
    }

    /// The content of the workspace (with the prompt from before a running job: its stream is
    /// not finished).
    fn snapshot(&self) -> Draft {
        let (prompt, reasoning, prompt_ctx, prompt_edited) = match &self.job {
            Some(job) => {
                let p = &job.previous;
                (p.prompt.clone(), p.reasoning.clone(), p.prompt_ctx.clone(), p.edited)
            }
            None => (self.prompt.clone(), self.reasoning.clone(), self.prompt_ctx.clone(), self.prompt_edited),
        };
        Draft {
            spec: self.spec.clone(),
            tab: self.tab,
            text: self.text.clone(),
            edited: self.edited,
            text_from_form: self.text_from_form,
            text_ctx: self.text_ctx.clone(),
            prompt,
            reasoning,
            prompt_ctx,
            prompt_edited,
            parent_id: self.parent_id.clone(),
            last_sent: self.last_sent.clone(),
            last_run: self.last_run.clone(),
        }
    }

    /// Put a snapshot back: all of it, or (`whole` false) only the prompt and what it was
    /// written from.
    fn restore(&mut self, saved: Draft, whole: bool) {
        if whole {
            self.spec = saved.spec;
            self.tab = saved.tab;
            self.text = saved.text;
            self.edited = saved.edited;
            self.text_from_form = saved.text_from_form;
            self.text_ctx = saved.text_ctx;
            self.r2v_roles.clear();
        }
        self.prompt = saved.prompt;
        self.reasoning = saved.reasoning;
        self.prompt_ctx = saved.prompt_ctx;
        self.prompt_edited = saved.prompt_edited;
        self.parent_id = saved.parent_id;
        self.last_sent = saved.last_sent;
        self.last_run = saved.last_run;
        self.jump_to_line = None;
        self.relint();
    }

    /// Undo: put back what was replaced.
    fn apply_undo(&mut self) {
        if let Some(undo) = self.undo.take() {
            self.restore(*undo.saved, undo.whole);
        }
    }

    /// Show the answer of a finished background job in the Prompt area (Undo brings back the
    /// prompt it replaces).
    fn show_earlier(&mut self) -> Vec<(ToastKind, String)> {
        let Some(earlier) = self.earlier.take() else { return Vec::new() };
        let Earlier { mut job, outcome } = *earlier;
        let saved = (!self.prompt.trim().is_empty()).then(|| self.snapshot());
        // What the job replaced back then is not on screen any more.
        job.previous = PromptSnapshot::default();
        let (toasts, _) = self.finish(job, &outcome);
        if let Some(saved) = saved {
            self.undo = Some(Undo::new("Showing the earlier prompt".to_string(), false, saved));
        }
        toasts
    }

    /// Switch r2v / f2v. f2v: Ref 1 becomes the first frame and Ref 2 the last frame; back in r2v
    /// the earlier roles return and roles r2v cannot use are fixed.
    fn set_mode(&mut self, mode: Mode) {
        if self.spec.mode == mode {
            return;
        }
        let spec = &mut self.spec;
        match mode {
            Mode::F2v => {
                self.r2v_roles = spec.refs.iter().map(|r| r.role).collect();
                self.r2v_pinned = spec.first_frame_pinned;
                if spec.refs.is_empty() {
                    spec.refs.push(RefImage { role: RefRole::FirstFrame, ..RefImage::default() });
                }
                for (i, r) in spec.refs.iter_mut().enumerate() {
                    match i {
                        0 => r.role = RefRole::FirstFrame,
                        1 => r.role = RefRole::LastFrame,
                        _ => {}
                    }
                }
            }
            Mode::R2v => {
                let saved = std::mem::take(&mut self.r2v_roles);
                let restored = !saved.is_empty();
                for (i, r) in spec.refs.iter_mut().enumerate() {
                    let forced = (i == 0 && r.role == RefRole::FirstFrame) || (i == 1 && r.role == RefRole::LastFrame);
                    if let (true, Some(&role)) = (forced, saved.get(i)) {
                        r.role = role;
                    }
                    let first_frame_elsewhere = r.role == RefRole::FirstFrame && i > 0;
                    if !r.role.allowed_in(Mode::R2v) || first_frame_elsewhere {
                        r.role = RefRole::Keyframe;
                    }
                }
                let ref1_frame = spec.refs.first().is_some_and(|r| r.role == RefRole::FirstFrame);
                spec.first_frame_pinned = if restored { self.r2v_pinned && ref1_frame } else { ref1_frame };
            }
        }
        spec.mode = mode;
    }

    /// A finished job: show its prompt, lint and numbers. Returns the toasts and the timings.
    fn finish(&mut self, job: RunningJob, outcome: &WriteOutcome) -> (Vec<(ToastKind, String)>, Option<Timings>) {
        let result = &outcome.result;
        let mut toasts = Vec::new();
        let is_fix = job.is_fix();
        let max_tokens = job.job.params.max_tokens;
        if result.cancelled {
            let restored = self.end_without_prompt(job);
            toasts.push((ToastKind::Info, cancelled_text(restored)));
            return (toasts, None);
        }
        // Hand edits are saved nowhere: a new answer over them can be undone.
        let replaced = (job.previous.edited && !job.previous.prompt.trim().is_empty()).then(|| {
            let mut saved = self.snapshot();
            saved.prompt = job.previous.prompt.clone();
            saved.reasoning = job.previous.reasoning.clone();
            saved.prompt_ctx = job.previous.prompt_ctx.clone();
            saved.prompt_edited = true;
            saved
        });
        self.last_run = Some(LastRun {
            source: if is_fix { RunSource::Fixed } else { RunSource::Written },
            history_id: outcome.history_id.clone(),
            timings: result.timings.clone(),
            finish_reason: result.finish_reason.clone(),
            elapsed_ms: Some(result.elapsed_ms),
            max_tokens,
        });
        if outcome.prompt.trim().is_empty() {
            let restored = self.end_without_prompt(job);
            let mut text = "Bonsai answered without a prompt".to_string();
            if result.finish_reason == "length" {
                text.push_str(&format!(" (it used all {max_tokens} tokens: turn thinking off or raise Max tokens)"));
            }
            if restored {
                text.push_str(" - the previous prompt is back");
            }
            toasts.push((ToastKind::Warn, text));
            return (toasts, result.timings.clone());
        }
        self.prompt = outcome.prompt.clone();
        self.reasoning = outcome.reasoning.clone();
        self.lint = Some(outcome.lint.clone());
        self.prompt_ctx = Some(writer::lint_context_for(&job.job, &outcome.prompt));
        self.prompt_edited = false;
        self.parent_id = outcome.history_id.clone();
        self.last_sent = job.sent;
        if let Some(saved) = replaced {
            let message = if is_fix { "Fix applied to your edited prompt" } else { "Your edited prompt was replaced" };
            self.undo = Some(Undo::new(message.to_string(), false, saved));
        }
        let errors = outcome.lint.errors();
        let what = if is_fix { "Fix applied" } else { "Prompt written" };
        let kind = if errors > 0 { ToastKind::Warn } else { ToastKind::Ok };
        toasts.push((kind, format!("{what} - score {}", outcome.lint.score)));
        if result.finish_reason == "length" {
            toasts.push((
                ToastKind::Warn,
                format!("Bonsai stopped at the {max_tokens} token limit: the prompt may be cut off (raise Max tokens)"),
            ));
        }
        (toasts, result.timings.clone())
    }

    /// A job ended without a usable prompt: put the previous prompt back (returns true), or keep
    /// and check what was streamed when there was none.
    fn end_without_prompt(&mut self, job: RunningJob) -> bool {
        if job.previous.prompt.trim().is_empty() {
            self.prompt_ctx = Some(job.job.lint_ctx.clone());
            self.relint();
            return false;
        }
        let previous = job.previous;
        self.prompt = previous.prompt;
        self.reasoning = previous.reasoning;
        self.lint = previous.lint;
        self.prompt_ctx = previous.prompt_ctx;
        self.prompt_edited = previous.edited;
        true
    }
}

/// One level of undo for work on screen that was replaced (Open in Write, a new answer over an
/// edited prompt, Show of an earlier prompt).
struct Undo {
    /// What happened, e.g. `Opened "..." from History`.
    message: String,
    /// Put back the whole workspace (else only the prompt and what it was written from).
    whole: bool,
    saved: Box<Draft>,
    /// `AppState::time` when the offer was first shown (it goes away `UNDO_SECS` later).
    shown_at: Option<f64>,
}

impl Undo {
    fn new(message: String, whole: bool, saved: Draft) -> Self {
        Self { message, whole, saved: Box::new(saved), shown_at: None }
    }
}

/// A job that `load_entry` moved to the background and that finished with a prompt.
struct Earlier {
    job: RunningJob,
    outcome: WriteOutcome,
}

/// The content of the Write workspace: saved as `draft.json` (restored on the next start) and
/// kept for Undo.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Draft {
    spec: RequestSpec,
    tab: RequestTab,
    text: String,
    edited: bool,
    text_from_form: bool,
    text_ctx: Option<LintContext>,
    prompt: String,
    reasoning: String,
    prompt_ctx: Option<LintContext>,
    prompt_edited: bool,
    parent_id: Option<String>,
    /// The follow-up context of the prompt.
    last_sent: Option<SentRequest>,
    /// Kept for Undo only.
    #[serde(skip)]
    last_run: Option<LastRun>,
}

/// Writes the draft when it changed, checked every `DRAFT_EVERY` seconds and on exit.
#[derive(Default)]
struct DraftSaver {
    /// `config_dir()\draft.json`; `None` = no draft (demo, tests).
    path: Option<PathBuf>,
    /// JSON of the draft on disk (written or restored).
    saved: String,
    /// `AppState::time` of the last check.
    checked: f64,
    /// A failed save was reported (once).
    warned: bool,
}

/// The draft in `path`: `None` when there is none, or when it is not a draft (then it is kept as
/// `draft.json.bad` and a new one is started).
fn read_draft(path: &Path) -> Option<Draft> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Draft>(&bytes) {
        Ok(draft) => Some(draft),
        Err(e) => {
            let bad = path.with_extension("json.bad");
            eprintln!("draft {}: {e} (kept as {})", path.display(), bad.display());
            if let Err(e) = std::fs::rename(path, &bad) {
                eprintln!("draft: could not rename it: {e}");
            }
            None
        }
    }
}

/// Write the draft through a temporary file, so a crash never leaves half a draft.
fn write_draft(path: &Path, json: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn cancelled_text(restored: bool) -> String {
    if restored {
        "Cancelled - the previous prompt is back".to_string()
    } else {
        "Cancelled".to_string()
    }
}

/// A fresh form for `mode` (Ref 1 is the first frame in f2v).
fn default_spec(mode: Mode, duration_s: u32) -> RequestSpec {
    let mut spec =
        RequestSpec { mode, duration_s: if duration_s == 0 { 6 } else { duration_s }, ..RequestSpec::default() };
    if mode == Mode::F2v {
        for r in &mut spec.refs {
            r.role = RefRole::FirstFrame;
        }
    }
    spec
}

// ---------------------------------------------------------------------------------------------
// Frame entry points
// ---------------------------------------------------------------------------------------------

/// What the user asked for this frame (applied after the panels are drawn).
#[derive(Default)]
struct Actions {
    submit: bool,
    /// Hand the prompt over to the Fix workspace, with this fix to start there.
    open_fix: Option<Option<String>>,
    cancel: bool,
    cancel_background: Option<JobId>,
    start_server: bool,
    stop_server: bool,
    save_config: bool,
    save_txt: bool,
    copy_prompt: bool,
    /// Copied with the keyboard (confirm with a toast).
    copy_by_key: bool,
    clear_prompt: bool,
    open: Option<Workspace>,
    undo: bool,
    dismiss_undo: bool,
    show_earlier: bool,
    dismiss_earlier: bool,
    /// What the reference cards asked for (pictures picked, roles changed, describes).
    refs: Vec<RefEvent>,
    /// The Tips panel's "Describe pictures automatically" changed.
    auto_describe_changed: bool,
    /// Save the form's LoRA at this index to the saved LoRAs.
    save_lora: Option<usize>,
    /// Delete the saved LoRA with this name.
    delete_lora: Option<String>,
    /// What the Reference video card asked for.
    video: Vec<VideoEvent>,
    /// Copy a form of the prompt: (what it is, its text).
    copy_form: Option<(String, String)>,
    /// Save the prompt in all its forms into a new folder.
    save_set: bool,
}

/// A reference card event that needs the service (handled in `apply_actions`).
#[derive(Debug, Clone, PartialEq)]
enum RefEvent {
    /// A new picture in a card; `more` were picked with it (added as new references).
    Picked {
        index: usize,
        more: Vec<PathBuf>,
    },
    /// A card's role changed from `from`.
    RoleChanged {
        index: usize,
        from: RefRole,
    },
    /// "Describe with Bonsai" / "Re-describe" (`fresh`: skip the saved description).
    Describe {
        index: usize,
        fresh: bool,
    },
    CancelDescribe(usize),
    /// Use the offered description (it replaces the card's text).
    UseOffer(usize),
    DismissNote(usize),
}

/// A line next to the Write button.
struct Hint {
    text: String,
    color: Color32,
    /// Workspace that solves it (an "Open" button).
    open: Option<Workspace>,
}

/// Facts the panels need, computed once per frame.
struct View {
    now: f64,
    running: bool,
    /// Bonsai can take a job (running, starting, or auto-start can start it).
    can_run: bool,
    /// `can_run` and the request is not empty.
    can_write: bool,
    hint: Option<Hint>,
}

fn view_of(app: &AppState) -> View {
    let status = &app.status;
    let known = *status != StatusSnapshot::default();
    let dim = |text: &str| Some(Hint { text: text.to_string(), color: Palette::TEXT_DIM, open: None });
    let (can_run, hint) = match &status.state {
        _ if !known => (true, None),
        ServerState::Ready => (true, None),
        ServerState::Starting | ServerState::Loading => {
            (true, dim("Bonsai is starting: the prompt is written as soon as it is ready"))
        }
        _ if !status.install_ok => (
            false,
            Some(Hint {
                text: "Choose the Bonsai folder first".to_string(),
                color: Palette::WARN,
                open: Some(Workspace::Server),
            }),
        ),
        _ if app.config.auto_start => (true, dim("Bonsai starts automatically (~7.7 GB VRAM: close ComfyUI first)")),
        _ => (
            false,
            Some(Hint {
                text: "Bonsai is not running and auto-start is off: press Start in the Bonsai panel".to_string(),
                color: Palette::WARN,
                open: None,
            }),
        ),
    };
    let ws = &app.write;
    let empty = ws.sends_text() && ws.text.trim().is_empty();
    let blanks = if ws.sends_text() { request::template_blanks(&ws.text) } else { Vec::new() };
    let describing = if ws.sends_text() { None } else { ws.describing_ref() };
    let video_busy = ws.motion && ws.video_work.busy();
    let motion_missing = match ws.motion {
        false => None,
        true if !ws.spec.refs.iter().any(|r| r.image_path.is_some() || !r.description.trim().is_empty()) => {
            Some("Add her picture first (step 1)")
        }
        // Without a place in the prompt, H3 took the video's lake and grass in a render.
        true if motion_without_place(&ws.spec).is_some() => {
            Some("Her picture gives no place yet: click \"Use Person + place\" under it (step 1)")
        }
        true if ws.spec.video.as_ref().and_then(|v| v.path.as_ref()).is_none() => {
            Some("Add the reference video (step 2)")
        }
        true => None,
    };
    let (can_write, hint) = if empty {
        (
            false,
            Some(Hint {
                text: "The request text is empty: type a request or rebuild it from the form".to_string(),
                color: Palette::WARN,
                open: None,
            }),
        )
    } else if !blanks.is_empty() {
        (false, Some(Hint { text: request::blanks_message(&blanks), color: Palette::WARN, open: None }))
    } else if let Some(text) = motion_missing {
        (false, Some(Hint { text: text.to_string(), color: Palette::TEXT_DIM, open: None }))
    } else if let Some(name) = describing {
        (
            false,
            Some(Hint {
                text: format!("Bonsai is describing the picture of {name}: the prompt is written from that text"),
                color: Palette::TEXT_DIM,
                open: None,
            }),
        )
    } else if video_busy {
        let text = match ws.video_work.scan.as_ref().filter(|s| !s.stills_only) {
            Some(_) => "ffmpeg is finding the video's shots: the prompt is written from them",
            None => "Bonsai is describing the video's shots: the prompt is written from that text",
        };
        (false, Some(Hint { text: text.to_string(), color: Palette::TEXT_DIM, open: None }))
    } else {
        (can_run, hint)
    };
    View { now: app.time, running: ws.job.is_some(), can_run, can_write, hint }
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    show_view(app, ctx, false);
}

/// The Motion workspace: the Write form for a motion prompt from a reference video - her
/// picture, the video, LoRAs, Write - with no Text tab, templates or Write-only fields.
pub fn show_motion(app: &mut AppState, ctx: &egui::Context) {
    on_motion(app, |app| show_view(app, ctx, true));
}

/// Run `f` with the Motion page's state in `app.write`: both pages run the same code, each on
/// its own state (`app.write` is Write's again afterwards).
pub(super) fn on_motion<R>(app: &mut AppState, f: impl FnOnce(&mut AppState) -> R) -> R {
    std::mem::swap(&mut app.write, &mut app.motion);
    let out = f(app);
    std::mem::swap(&mut app.write, &mut app.motion);
    out
}

/// The state of a page (Write or Motion).
pub(super) fn page_state(app: &AppState, page: Workspace) -> &WriteState {
    match page {
        Workspace::Motion => &app.motion,
        _ => &app.write,
    }
}

/// The page a prompt written from `sent` belongs on: Motion when it used a reference video.
fn page_of(sent: Option<&SentRequest>) -> Workspace {
    let spec = sent.and_then(|s| s.spec.as_ref());
    match spec.and_then(|s| s.used_video()).is_some_and(|v| v.path.is_some()) {
        true => Workspace::Motion,
        false => Workspace::Write,
    }
}

/// The prompt Review and Camera take: Motion's, else Write's (with the page it is on).
pub(super) fn latest_prompt(app: &AppState) -> (&str, Workspace) {
    match app.motion.prompt.trim().is_empty() {
        false => (&app.motion.prompt, Workspace::Motion),
        true => (&app.write.prompt, Workspace::Write),
    }
}

/// Open a History entry on its page (Motion when it used a reference video, else Write).
pub(super) fn open_entry(app: &mut AppState, entry: &bh3::history::HistoryEntry) {
    let motion = entry.spec.as_ref().and_then(|s| s.used_video()).is_some_and(|v| v.path.is_some());
    if motion {
        on_motion(app, |app| {
            app.write.load_entry(entry);
            app.write.spec = motion_only(&app.write.spec);
        });
        app.workspace = Workspace::Motion;
    } else {
        app.write.load_entry(entry);
        app.workspace = Workspace::Write;
    }
}

/// The prompt Fix takes: the one on the page shown last (Write or Motion), with that page.
pub(super) fn handoff(app: &AppState) -> Option<(Handoff, Workspace)> {
    let page = app.prompt_page;
    page_state(app, page).handoff().map(|h| (h, page))
}

/// Show a version from Fix on its page; `false` when that page is writing a prompt.
pub(super) fn show_fixed(
    app: &mut AppState,
    prompt: &str,
    ctx: LintContext,
    sent: Option<SentRequest>,
    history_id: Option<String>,
) -> Option<Workspace> {
    let page = page_of(sent.as_ref());
    let show = |app: &mut AppState| {
        if app.write.is_busy() {
            return false;
        }
        app.write.show_fixed(prompt, ctx, sent, history_id);
        true
    };
    let shown = match page {
        Workspace::Motion => on_motion(app, show),
        _ => show(app),
    };
    shown.then_some(page)
}

fn show_view(app: &mut AppState, ctx: &egui::Context, motion: bool) {
    if !app.write.initialized {
        init_page(app);
    }
    app.prompt_page = if motion { Workspace::Motion } else { Workspace::Write };
    let mut acts = Actions::default();
    if !app.show_setup {
        read_shortcuts(app, ctx, &mut acts);
    }
    app.write.sync_text();
    if motion {
        video_panel::ask_stills(app, VideoSlot::Write);
    }
    // The Undo offer counts from when it is first seen.
    let now = app.time;
    if let Some(undo) = app.write.undo.as_mut() {
        if now - *undo.shown_at.get_or_insert(now) > UNDO_SECS {
            app.write.undo = None;
        }
    }
    let view = view_of(app);

    if !motion {
        egui::SidePanel::left("write-left")
            .resizable(true)
            .default_width(250.0)
            .width_range(200.0..=380.0)
            .frame(side_frame())
            .show(ctx, |ui| left_panel(ui, &mut app.write, &app.library, &mut app.config, &mut acts));
    }

    egui::SidePanel::right("write-right")
        .resizable(true)
        .default_width(330.0)
        .width_range(280.0..=480.0)
        .frame(side_frame())
        .show(ctx, |ui| {
            let mut right = RightPanel {
                ws: &mut app.write,
                config: &mut app.config,
                status: &app.status,
                library: &app.library,
                view: &view,
                acts: &mut acts,
            };
            right.show(ui);
        });

    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::GAP).inner_margin(Margin::same(1))).show(
        ctx,
        |ui| match motion {
            true => motion_centre(ui, &mut app.write, &app.config, &view, &mut acts),
            false => centre(ui, &mut app.write, &app.config, &view, &mut acts),
        },
    );
    if motion {
        forms_window(ctx, &mut app.write, &mut acts);
    }

    apply_actions(app, ctx, acts, &view);
}

pub fn on_event(app: &mut AppState, ev: &bh3::service::Event) {
    on_page_event(app, ev);
    on_motion(app, |app| on_page_event(app, ev));
}

fn on_page_event(app: &mut AppState, ev: &bh3::service::Event) {
    if describe_event(app, ev) || video_panel::on_event(app, VideoSlot::Write, ev) {
        update_activity(app);
        return;
    }
    let ws = &mut app.write;
    let current = ws.job.as_ref().map(|j| j.id);
    let mut toasts: Vec<(ToastKind, String)> = Vec::new();
    let mut timings = None;
    match ev {
        Event::JobPhase { id, phase } if Some(*id) == current => {
            if let Some(job) = ws.job.as_mut().filter(|j| !j.cancel_requested) {
                job.phase = phase.clone();
            }
        }
        Event::JobDelta { id, reasoning, content } if Some(*id) == current => {
            ws.reasoning.push_str(reasoning);
            ws.prompt.push_str(content);
        }
        Event::WriteDone { id, outcome } if Some(*id) == current => {
            if let Some(job) = ws.job.take() {
                (toasts, timings) = ws.finish(job, outcome);
            }
        }
        Event::JobFailed { id, error } if Some(*id) == current => {
            if let Some(job) = ws.job.take() {
                ws.end_without_prompt(job);
            }
            toasts.push((ToastKind::Error, error.clone()));
        }
        Event::JobCancelled(id) if Some(*id) == current => {
            let restored = ws.job.take().is_some_and(|job| ws.end_without_prompt(job));
            toasts.push((ToastKind::Info, cancelled_text(restored)));
        }
        Event::WriteDone { id, outcome } if ws.background.iter().any(|j| j.id == *id) => {
            let job = take_background(&mut ws.background, *id);
            if !outcome.result.cancelled {
                let saved = if outcome.history_id.is_some() { " and saved to History" } else { "" };
                let text = format!("An earlier prompt finished (score {}){saved}", outcome.lint.score);
                toasts.push((ToastKind::Info, text));
                timings = outcome.result.timings.clone();
                // Kept for Show (with history off it is nowhere else).
                if let Some(job) = job.filter(|_| !outcome.prompt.trim().is_empty()) {
                    ws.earlier = Some(Box::new(Earlier { job, outcome: (**outcome).clone() }));
                }
            }
        }
        Event::JobFailed { id, error } if ws.background.iter().any(|j| j.id == *id) => {
            take_background(&mut ws.background, *id);
            toasts.push((ToastKind::Error, error.clone()));
        }
        Event::JobCancelled(id) if ws.background.iter().any(|j| j.id == *id) => {
            take_background(&mut ws.background, *id);
        }
        _ => return,
    }
    if timings.is_some() {
        app.last_timings = timings;
    }
    for (kind, text) in toasts {
        app.toast(kind, text);
    }
    update_activity(app);
}

/// Events of this workspace's describe jobs (true when `ev` was one).
fn describe_event(app: &mut AppState, ev: &Event) -> bool {
    let id = match ev {
        Event::JobPhase { id, .. } | Event::DescribeDone { id, .. } | Event::JobFailed { id, .. } => *id,
        Event::JobCancelled(id) => *id,
        _ => return false,
    };
    let ws = &mut app.write;
    let Some(pos) = ws.describes.iter().position(|d| d.id == id) else { return false };
    match ev {
        Event::JobPhase { phase, .. } => {
            let job = &mut ws.describes[pos];
            if !job.cancel_requested {
                job.phase = phase.clone();
            }
        }
        Event::DescribeDone { outcome, .. } => {
            let job = ws.describes.remove(pos);
            if !job.cancel_requested {
                ws.take_description(&job.path, job.role, &outcome.description, &job.replaces);
            }
            if outcome.timings.is_some() {
                app.last_timings = outcome.timings.clone();
            }
        }
        Event::JobFailed { error, .. } => {
            let job = ws.describes.remove(pos);
            let shown = ws.spec.refs.iter().any(|r| r.image_path.as_deref() == Some(job.path.as_path()));
            ws.describe_notes.insert((job.path, job.role), DescribeNote::Failed(error.clone()));
            if !shown {
                app.toast(ToastKind::Error, format!("Describing a picture failed: {error}"));
            }
        }
        _ => {
            ws.describes.remove(pos);
        }
    }
    true
}

/// A card's picture is described without asking: the setting is on, the card has a picture that
/// is not sent itself, and its text is empty or still Bonsai's own (typed text is never replaced).
fn wants_auto_describe(r: &RefImage, auto: bool) -> bool {
    auto && r.image_path.is_some() && !r.send_image && r.may_auto_describe()
}

/// After a role change the picture is described again for the new role only when its text is
/// still Bonsai's untouched text (or empty), with the setting on.
fn redescribe_on_role_change(r: &RefImage, auto: bool) -> bool {
    auto && r.image_path.is_some() && !r.send_image && r.may_auto_describe()
}

/// Ask Bonsai to describe the picture of reference `index` for its role (`fresh`: skip the
/// saved description). Never in the demo; a server known to have no vision projector gives the
/// error at once.
fn start_describe(app: &mut AppState, index: usize, fresh: bool) {
    if widgets::demo_mode() {
        return;
    }
    let ws = &mut app.write;
    let Some(r) = ws.spec.refs.get(index) else { return };
    let Some(path) = r.image_path.clone() else { return };
    let role = r.role;
    if ws.describe_job_of(r).is_some() {
        return;
    }
    let replaces = r.description.clone();
    let key = (path.clone(), role);
    if !path.is_file() {
        let text = format!("The picture is not found: {}", path.display());
        ws.describe_notes.insert(key, DescribeNote::Failed(text));
        return;
    }
    if app.status.props.as_ref().is_some_and(|p| !p.vision) {
        ws.describe_notes.insert(key, DescribeNote::Failed(capitalize(describe::NO_VISION)));
        return;
    }
    ws.describe_notes.remove(&key);
    let id = app.submit(JobKind::Describe { image: path.clone(), role, use_cache: !fresh });
    let job =
        DescribeJob { id, path, role, replaces, started: app.time, phase: String::new(), cancel_requested: false };
    app.write.describes.push(job);
}

/// Handle what the reference cards asked for, then cancel describes no card needs any more
/// (picture removed or replaced, role changed).
fn apply_ref_events(app: &mut AppState, events: Vec<RefEvent>) {
    // Motion always describes her picture: its prompt is written from that text.
    let auto = app.config.auto_describe || app.write.motion;
    for event in events {
        match event {
            RefEvent::Picked { index, more } => {
                let mut cards = vec![index];
                let ws = &mut app.write;
                let mode = ws.spec.mode;
                let max = request::max_refs(mode);
                let mut left_out = 0;
                for path in more {
                    if ws.spec.refs.len() >= max {
                        left_out += 1;
                        continue;
                    }
                    let role = new_ref_role(mode, &ws.spec.refs);
                    ws.spec.refs.push(RefImage { role, image_path: Some(path), ..RefImage::default() });
                    cards.push(ws.spec.refs.len() - 1);
                }
                if left_out > 0 {
                    let text = format!("{mode} uses at most {max} pictures: {left_out} picked picture(s) left out");
                    app.toast(ToastKind::Warn, text);
                }
                for i in cards {
                    if app.write.spec.refs.get(i).is_some_and(|r| wants_auto_describe(r, auto)) {
                        start_describe(app, i, false);
                    }
                }
            }
            RefEvent::RoleChanged { index, from } => {
                let Some(r) = app.write.spec.refs.get(index) else { continue };
                if r.role != from && redescribe_on_role_change(r, auto) {
                    start_describe(app, index, false);
                }
            }
            RefEvent::Describe { index, fresh } => start_describe(app, index, fresh),
            RefEvent::CancelDescribe(index) => {
                let ws = &mut app.write;
                let Some(r) = ws.spec.refs.get(index) else { continue };
                let Some(path) = r.image_path.clone() else { continue };
                let role = r.role;
                if let Some(job) = ws.describes.iter_mut().find(|d| d.path == path && d.role == role) {
                    job.cancel_requested = true;
                    job.phase = phase::CANCELLING.to_string();
                    let id = job.id;
                    app.cancel(id);
                }
            }
            RefEvent::UseOffer(index) => {
                let ws = &mut app.write;
                let Some(r) = ws.spec.refs.get_mut(index) else { continue };
                let Some(key) = r.image_path.clone().map(|p| (p, r.role)) else { continue };
                if let Some(DescribeNote::Offer(text)) = ws.describe_notes.remove(&key) {
                    r.description = text.clone();
                    r.auto_description = Some(text);
                }
            }
            RefEvent::DismissNote(index) => {
                let ws = &mut app.write;
                let Some(r) = ws.spec.refs.get(index) else { continue };
                if let Some(path) = r.image_path.clone() {
                    let role = r.role;
                    ws.describe_notes.remove(&(path, role));
                }
            }
        }
    }
    // Describes no card needs any more.
    let ws = &mut app.write;
    let needed = |d: &DescribeJob| {
        ws.spec.refs.iter().any(|r| r.image_path.as_deref() == Some(d.path.as_path()) && r.role == d.role)
    };
    let stale: Vec<JobId> = ws.describes.iter().filter(|d| !d.cancel_requested && !needed(d)).map(|d| d.id).collect();
    for id in stale {
        if let Some(job) = app.write.describes.iter_mut().find(|d| d.id == id) {
            job.cancel_requested = true;
        }
        app.cancel(id);
    }
}

/// What the shared video jobs reach in Write ([`video_panel::VideoSlot::Write`]).
pub(super) fn video_parts(app: &mut AppState) -> video_panel::Parts<'_> {
    let ws = &mut app.write;
    video_panel::Parts { work: &mut ws.video_work, video: &mut ws.spec.video, duration: Some(&mut ws.spec.duration_s) }
}

fn take_background(background: &mut Vec<RunningJob>, id: JobId) -> Option<RunningJob> {
    let i = background.iter().position(|j| j.id == id)?;
    Some(background.remove(i))
}

/// Set up Write and Motion (at start), see [`init_page`].
pub fn init(app: &mut AppState) {
    init_page(app);
    on_motion(app, init_page);
}

/// Set up a page: the draft of the last session, else the form from the settings; the demo with
/// `BH3_DEMO=1` (then no draft is read or saved). Write's draft is `draft.json`, Motion's
/// `motion_draft.json`; a draft of the time both pages shared one goes to Motion when it has a
/// video (see [`split_shared_draft`]).
fn init_page(app: &mut AppState) {
    if app.write.initialized {
        return;
    }
    let motion = app.write.motion;
    let ws = &mut app.write;
    ws.initialized = true;
    ws.spec = match motion {
        true => default_spec(Mode::R2v, app.config.default_duration),
        false => default_spec(app.config.last_mode, app.config.default_duration),
    };
    ws.text = ws.form_to_send().build_text();
    ws.text_from_form = true;
    match LoraList::load_from(&lora::list_path()) {
        Ok(list) => ws.saved_loras = list,
        Err(e) => {
            let err = format!("{e:#}");
            ws.loras_error = Some(err.clone());
            app.toast(ToastKind::Error, format!("Saved LoRAs could not be read ({err}): fix or delete loras.json"));
        }
    }
    let ws = &mut app.write;
    if widgets::demo_mode() {
        load_demo(app);
        return;
    }
    let dir = bh3::config::config_dir();
    let path = dir.join(if motion { MOTION_DRAFT_FILE } else { DRAFT_FILE });
    if !motion {
        split_shared_draft(&dir);
    }
    if let Some(draft) = read_draft(&path) {
        ws.restore(draft, true);
    }
    if motion {
        // Only the Builder, in r2v, and no Write-only fields (Motion has no place to show them).
        ws.spec = motion_only(&ws.spec);
        ws.tab = RequestTab::Builder;
    }
    ws.draft.saved = serde_json::to_string_pretty(&ws.snapshot()).unwrap_or_default();
    ws.draft.path = Some(path);
}

/// The draft of the time Write and Motion shared one (`draft.json` with a reference video, no
/// `motion_draft.json` yet) is split once: Motion gets it as it is, Write keeps it without the
/// video, and without the prompt when that prompt was written from the video.
fn split_shared_draft(dir: &Path) {
    let (shared, motion) = (dir.join(DRAFT_FILE), dir.join(MOTION_DRAFT_FILE));
    if motion.exists() {
        return;
    }
    let Some(mut draft) = std::fs::read(&shared).ok().and_then(|b| serde_json::from_slice::<Draft>(&b).ok()) else {
        return;
    };
    if draft.spec.video.as_ref().and_then(|v| v.path.as_ref()).is_none() {
        return;
    }
    if std::fs::copy(&shared, &motion).is_err() {
        return;
    }
    draft.spec.video = None;
    if page_of(draft.last_sent.as_ref()) == Workspace::Motion {
        let Draft { spec, tab, text, edited, text_from_form, text_ctx, .. } = draft;
        draft = Draft { spec, tab, text, edited, text_from_form, text_ctx, ..Draft::default() };
    }
    if let Ok(json) = serde_json::to_string_pretty(&draft) {
        let _ = write_draft(&shared, &json);
    }
}

/// Save the drafts of Write and Motion when they changed (see [`autosave_page`]).
pub fn autosave(app: &mut AppState, now: bool) {
    autosave_page(app, now);
    on_motion(app, |app| autosave_page(app, now));
}

/// Save the draft when it changed (at most every `DRAFT_EVERY` seconds; `now` forces a check, on exit).
fn autosave_page(app: &mut AppState, now: bool) {
    let time = app.time;
    let ws = &mut app.write;
    if ws.draft.path.is_none() || (!now && time - ws.draft.checked < DRAFT_EVERY) {
        return;
    }
    ws.draft.checked = time;
    let Some(path) = ws.draft.path.clone() else { return };
    let json = match serde_json::to_string_pretty(&ws.snapshot()) {
        Ok(json) if json != ws.draft.saved => json,
        _ => return,
    };
    match write_draft(&path, &json) {
        Ok(()) => ws.draft.saved = json,
        Err(e) if !ws.draft.warned => {
            ws.draft.warned = true;
            app.toast(ToastKind::Warn, format!("Could not save the Write draft to {}: {e}", path.display()));
        }
        Err(_) => {}
    }
}

/// A realistic r2v example: two refs described in words, 6 s one take, film look, with a tested
/// prompt, its check and plausible numbers of the last run.
fn load_demo(app: &mut AppState) {
    let spec = RequestSpec {
        mode: Mode::R2v,
        refs: vec![
            RefImage {
                role: RefRole::Person,
                description: "a young woman in her twenties, long black hair in a high bun with a few loose strands, \
                              fair skin, soft dark eyes, small drop earrings and a thin gold necklace"
                    .to_string(),
                image_path: None,
                send_image: false,
                auto_description: None,
            },
            RefImage {
                role: RefRole::Place,
                description: "an empty sunlit corner cafe with tall windows, light oak tables, rattan chairs and a \
                              white marble counter"
                    .to_string(),
                image_path: None,
                send_image: false,
                auto_description: None,
            },
        ],
        duration_s: 6,
        cuts: 0,
        action: "she walks to the window table, sits down across from the young man and smiles at him".to_string(),
        outfit: "a white linen sundress".to_string(),
        style: StylePreset::Film35mm,
        camera: CameraPreset::PushIn,
        dialogue: vec![DialogueLine { speaker: "she".to_string(), words: "Good morning.".to_string() }],
        extra_people: "a young man with short dark hair and light stubble, light-blue linen shirt".to_string(),
        notes: "Soft morning light through the windows.".to_string(),
        ..RequestSpec::default()
    };
    let timings = Timings {
        prompt_n: 186,
        cache_n: 3_354,
        prompt_ms: 702.0,
        prompt_per_second: 265.0,
        predicted_n: 731,
        predicted_ms: 21_480.0,
        predicted_per_second: 34.0,
    };
    let prompt = DEMO_PROMPT.replace("\r\n", "\n");
    let mut entry = HistoryEntry::new(Mode::R2v, &spec.build_text(), prompt.trim());
    entry.title = spec.title();
    entry.duration_s = Some(spec.duration_s);
    entry.timings = Some(timings.clone());
    entry.spec = Some(spec);
    let ws = &mut app.write;
    ws.load_entry(&entry);
    if let Some(run) = ws.last_run.as_mut() {
        run.source = RunSource::Written;
        run.finish_reason = "stop".to_string();
        run.elapsed_ms = Some(22_640);
    }
    let checklist = app.library.checklist_items();
    for (section, item) in checklist.iter().filter(|(s, _)| section_mode(s) == Some(Mode::R2v)).take(3) {
        ws.ticks.insert(tick_key(section, item));
    }
    app.last_timings = Some(timings);
}

/// Ctrl+Enter write, Esc cancel (unless it closes a popup or leaves a text field, see
/// `AppState::esc_free`), Ctrl+S save .txt, Ctrl+Shift+C copy the prompt (Ctrl+C too when
/// nothing is being edited).
fn read_shortcuts(app: &AppState, ctx: &egui::Context, acts: &mut Actions) {
    let esc_cancels = app.write.job.is_some() && app.esc_free;
    let nothing_focused = ctx.memory(|m| m.focused().is_none());
    let label_selected = egui::text_selection::LabelSelectionState::load(ctx).has_selection();
    ctx.input_mut(|i| {
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter)) {
            acts.submit = true;
        }
        if esc_cancels && i.consume_key(Modifiers::NONE, Key::Escape) {
            acts.cancel = true;
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::S)) {
            acts.save_txt = true;
        }
        // Ctrl+C arrives as a Copy event (also with Shift held), not as a key press.
        let copy = i.events.iter().any(|e| matches!(e, egui::Event::Copy));
        if copy && i.modifiers.command && i.modifiers.shift {
            i.events.retain(|e| !matches!(e, egui::Event::Copy));
            acts.copy_prompt = true;
            acts.copy_by_key = true;
        } else if copy && nothing_focused && !label_selected {
            acts.copy_prompt = true;
            acts.copy_by_key = true;
        }
    });
}

fn apply_actions(app: &mut AppState, ctx: &egui::Context, mut acts: Actions, view: &View) {
    if acts.cancel {
        cancel_job(app);
    }
    apply_ref_events(app, std::mem::take(&mut acts.refs));
    video_panel::apply_events(app, VideoSlot::Write, std::mem::take(&mut acts.video));
    if let Some(index) = acts.save_lora {
        save_lora(app, index);
    }
    if let Some(name) = acts.delete_lora.take() {
        delete_lora(app, &name);
    }
    if acts.auto_describe_changed {
        app.write.config_dirty = true;
    }
    if let Some(id) = acts.cancel_background {
        app.cancel(id);
    }
    if acts.submit && !view.running {
        if view.can_write {
            submit(app);
        } else if let Some(hint) = &view.hint {
            app.toast(ToastKind::Warn, hint.text.clone());
        }
    }
    if let Some(fix) = acts.open_fix.take().filter(|_| !view.running) {
        super::fix_ws::open_from_write(app, fix);
    }
    if acts.start_server {
        app.send(Command::StartServer);
    }
    if acts.stop_server {
        app.send(Command::StopServer);
    }
    if acts.clear_prompt && !view.running {
        app.write.clear_prompt();
    }
    if acts.undo && !view.running {
        app.write.apply_undo();
    } else if acts.dismiss_undo {
        app.write.undo = None;
    }
    if acts.show_earlier && !view.running {
        for (kind, text) in app.write.show_earlier() {
            app.toast(kind, text);
        }
    } else if acts.dismiss_earlier {
        app.write.earlier = None;
    }
    if acts.copy_prompt && !app.write.prompt.trim().is_empty() {
        ctx.copy_text(app.write.prompt.clone());
        if acts.copy_by_key {
            app.toast(ToastKind::Info, "Prompt copied to the clipboard");
        }
    }
    if acts.save_txt && !view.running {
        save_txt(app);
    }
    if let Some((what, text)) = acts.copy_form.take() {
        ctx.copy_text(text);
        app.toast(ToastKind::Info, format!("{what} copied to the clipboard"));
    }
    if acts.save_set && !view.running {
        save_prompt_set(app);
    }
    if let Some(ws) = acts.open {
        app.workspace = ws;
    }
    let pointer_down = ctx.input(|i| i.pointer.any_down());
    if acts.save_config || (app.write.config_dirty && !pointer_down) {
        app.write.config_dirty = false;
        app.save_config();
    }
    update_activity(app);
}

/// Status bar text while one of our jobs runs (elapsed time included), cleared when they end.
/// The app calls it every frame, so it keeps counting on other workspaces. A job that only
/// waits behind another one (a chat answer) leaves that one's text in place.
pub fn update_activity(app: &mut AppState) {
    update_page_activity(app);
    on_motion(app, update_page_activity);
}

fn update_page_activity(app: &mut AppState) {
    let now = app.time;
    let ws = &mut app.write;
    let ours = app.activity.is_none() || app.activity == ws.activity;
    let text = match &ws.job {
        Some(job) if ours || job.phase != phase::QUEUED => Some(job.status_text(now)),
        Some(_) => return,
        None if !ws.background.is_empty() && ours => Some("Writing an earlier prompt...".to_string()),
        None if ours => ws.describes.iter().find(|d| !d.cancel_requested).map(|d| {
            let name = ws
                .spec
                .refs
                .iter()
                .position(|r| r.image_path.as_deref() == Some(d.path.as_path()) && r.role == d.role)
                .map_or_else(|| "a picture".to_string(), |i| ref_name(ws.spec.mode, i));
            format!("{name}: {}", d.status_text(now))
        }),
        None => None,
    };
    let text = text.or_else(|| {
        let busy = ws.video_work.live().count();
        (ours && busy > 0).then(|| format!("Video 1: describing {} shot(s)...", busy))
    });
    match text {
        Some(text) => {
            app.activity = Some(text.clone());
            ws.activity = Some(text);
        }
        None => {
            if ws.activity.take().is_some() && ours {
                app.activity = None;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

/// Send the request: the form, or the edited text with the facts it states (see
/// [`WriteState::text_lint_context`]). The pictures ticked "Send to Bonsai" go along either way.
fn submit(app: &mut AppState) {
    if app.write.job.is_some() {
        return;
    }
    let params = app.config.writer_params.clone();
    let ws = &app.write;
    let mode = ws.spec.mode;
    let built = if ws.sends_text() {
        let text = ws.text.trim();
        let blanks = request::template_blanks(text);
        if text.is_empty() {
            Err("The request text is empty".to_string())
        } else if !blanks.is_empty() {
            Err(request::blanks_message(&blanks))
        } else {
            ws.spec
                .images()
                .map(|images| {
                    let mut job = WriteJob::from_text(mode, text, params);
                    job.lint_ctx = ws.text_lint_context();
                    job.images = images;
                    let job = job.with_video_room();
                    let sent = SentRequest {
                        mode,
                        text: text.to_string(),
                        spec: Some(ws.form_to_send()),
                        form_text: false,
                        lint_ctx: job.lint_ctx.clone(),
                        fixes: Vec::new(),
                    };
                    (job, sent)
                })
                .map_err(|e| format!("Could not send the pictures: {e:#}"))
        }
    } else {
        let form = ws.form_to_send();
        WriteJob::from_spec(&form, params)
            .map(|job| {
                let sent = SentRequest {
                    mode,
                    text: job.request.clone(),
                    spec: Some(form.clone()),
                    form_text: true,
                    lint_ctx: job.lint_ctx.clone(),
                    fixes: Vec::new(),
                };
                (job, sent)
            })
            .map_err(|e| format!("Could not send the pictures: {e:#}"))
    };
    match built {
        Err(message) => app.toast(ToastKind::Error, message),
        Ok((mut job, sent)) => {
            job.save_history = app.config.save_history;
            start_job(app, job, Some(sent));
            if app.config.last_mode != mode && !app.write.motion {
                app.config.last_mode = mode;
                app.save_config();
            }
        }
    }
}

/// Why Bonsai cannot take a job now (`None`: it can, maybe after an auto-start). Used by the
/// Nodes workspace before a run.
pub fn bonsai_blocked(app: &AppState) -> Option<String> {
    let view = view_of(app);
    (!view.can_run).then(|| view.hint.map_or_else(|| "Bonsai cannot take a job now".to_string(), |h| h.text))
}

/// The follow-up job for `fix` on `prompt` (History id `parent_id`): checked against `ctx` and in
/// its mode (an earlier fix may have changed the length or the prompt kind), after the request in
/// `sent` with that request's pictures (none for a pasted prompt), and with the fixes of `sent`
/// before it (see [`writer::build_messages`]).
pub(super) fn followup_job(
    sent: Option<&SentRequest>,
    prompt: &str,
    ctx: LintContext,
    parent_id: Option<String>,
    fix: String,
    params: GenParams,
) -> WriteJob {
    let mut job = WriteJob::from_text(ctx.mode, fix.clone(), params);
    job.lint_ctx = ctx;
    let mut previous_request = sent.map(|s| s.text.clone()).unwrap_or_default();
    if let Some(sent) = sent {
        // The pictures of the first turn go along, so llama-server can reuse its cache. Pictures
        // that can no longer be read are left out and the earlier request says so.
        if let Some(spec) = sent.spec.as_ref().filter(|s| s.sent_image_count() > 0) {
            let (read, missing) = spec.readable_images();
            if !missing.is_empty() {
                let names: Vec<String> = read.iter().map(|(name, _)| name.clone()).collect();
                previous_request = bh3::request::with_attached_line(&previous_request, &names);
            }
            job.images = read.into_iter().map(|(_, image)| image).collect();
        }
        job.spec = sent.spec.clone().filter(|_| sent.form_text);
        for earlier in &sent.fixes {
            previous_request.push_str(bh3::history::FIX_MARKER);
            previous_request.push_str(earlier);
        }
    }
    job.followup = Some(FollowUp { previous_request, previous_output: prompt.to_string(), fix, parent_id });
    job
}

fn start_job(app: &mut AppState, mut job: WriteJob, sent: Option<SentRequest>) {
    // A motion request with a video is written section by section (fixes never are): always from
    // the Motion workspace, a typed request from Write when the setting says so.
    job.sections = app.config.video_sections || app.write.motion;
    let id = app.submit(JobKind::Write(job.clone()));
    let now = app.time;
    let ws = &mut app.write;
    let previous = PromptSnapshot {
        prompt: std::mem::take(&mut ws.prompt),
        reasoning: std::mem::take(&mut ws.reasoning),
        lint: ws.lint.take(),
        prompt_ctx: ws.prompt_ctx.take(),
        edited: std::mem::take(&mut ws.prompt_edited),
    };
    ws.jump_to_line = None;
    // Undo would put back a state from before this job.
    ws.undo = None;
    ws.job = Some(RunningJob {
        id,
        job,
        sent,
        phase: "Sending...".to_string(),
        started: now,
        cancel_requested: false,
        previous,
    });
    update_activity(app);
}

fn cancel_job(app: &mut AppState) {
    let id = match app.write.job.as_mut() {
        Some(job) if !job.cancel_requested => {
            job.cancel_requested = true;
            job.phase = phase::CANCELLING.to_string();
            job.id
        }
        _ => return,
    };
    app.cancel(id);
}

/// Copy and Show for one form of the prompt (right to left: Show, then Copy).
fn form_buttons(ui: &mut Ui, what: &str, text: String, ctx: &LintContext, ws: &mut WriteState, acts: &mut Actions) {
    if ui.small_button("Show").on_hover_text(format!("{what}, with its check")).clicked() {
        let report = lint::lint(&text, ctx);
        ws.forms.shown = Some((what.to_string(), text.clone(), report));
    }
    if ui.small_button(format!("{} Copy", icons::COPY)).on_hover_text(format!("Copy {}", what.to_lowercase())).clicked()
    {
        acts.copy_form = Some((what.to_string(), text));
    }
}

/// The form shown from the Prompt forms card, in a window of its own.
fn forms_window(ctx: &egui::Context, ws: &mut WriteState, acts: &mut Actions) {
    let Some((what, text, report)) = ws.forms.shown.as_ref() else { return };
    let mut open = true;
    egui::Window::new(what.as_str())
        .id(egui::Id::new("motion-form-window"))
        .open(&mut open)
        .default_size([560.0, 620.0])
        .collapsible(false)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                widgets::badge(ui, &format!("score {}", report.score), score_color(report))
                    .on_hover_text(report.summary());
                ui.label(RichText::new(format!("{} words", word_count(text))).color(Palette::TEXT_DIM));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(format!("{} Copy", icons::COPY)).clicked() {
                        acts.copy_form = Some((what.clone(), text.clone()));
                    }
                });
            });
            for issue in report.issues.iter().filter(|i| i.severity != Severity::Info) {
                icon_line(ui, icons::WARN, Palette::WARN, issue.message.trim());
            }
            ui.separator();
            ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                let mut shown = text.as_str();
                ui.add(
                    TextEdit::multiline(&mut shown)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .desired_rows(24),
                );
            });
        });
    if !open {
        ws.forms.shown = None;
    }
}

/// Save the prompt on the Motion page in all its forms into a new folder chosen by the user
/// (default: `prompt_sets` in the config folder), with a README.
fn save_prompt_set(app: &mut AppState) {
    let ws = &app.write;
    if variants::parts(&ws.prompt).is_none() {
        app.toast(ToastKind::Warn, "The prompt has no [Shot N] lines to make clips from");
        return;
    }
    let base = bh3::config::config_dir().join("prompt_sets");
    let _ = std::fs::create_dir_all(&base);
    let Some(parent) = util::pick_folder("Save the prompt set in this folder", Some(&base)) else { return };
    let spec = ws.form_to_send();
    let title = spec.title();
    let stamp = chrono::Local::now().format("%Y-%m-%d %H%M");
    let dir = parent.join(format!("{} {stamp}", util::slug(&title, 40)));
    let facts = SetFacts {
        title,
        pictures: spec.refs.iter().filter_map(|r| r.image_path.as_deref()).map(file_name).collect(),
        video: spec.used_video().and_then(|v| v.path.as_deref()).map(file_name),
        duration_s: spec.duration_s,
        clip_s: ws.forms.clip_seconds(),
        loras: spec.loras.iter().map(|l| l.name.clone()).filter(|n| !n.trim().is_empty()).collect(),
    };
    let triggers = ws.prompt_context().lora_triggers;
    match variants::save_set(&dir, &ws.prompt, &facts, &triggers) {
        Ok(files) => {
            app.toast(ToastKind::Ok, format!("Saved the prompt set: {} files in {}", files.len(), dir.display()))
        }
        Err(e) => app.toast(ToastKind::Error, format!("Could not save the prompt set: {e:#}")),
    }
}

fn save_txt(app: &mut AppState) {
    if app.write.prompt.trim().is_empty() {
        return;
    }
    let name = format!("{}.txt", util::slug(&app.write.spec.title(), 48));
    let Some(path) = util::pick_save_txt("Save the prompt", &name) else { return };
    match util::write_text_for_windows(&path, &app.write.prompt) {
        Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", file_name(&path))),
        Err(e) => app.toast(ToastKind::Error, format!("Could not save {}: {e:#}", path.display())),
    }
}

// ---------------------------------------------------------------------------------------------
// Left toolbar
// ---------------------------------------------------------------------------------------------

fn side_frame() -> egui::Frame {
    egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::symmetric(6, 6))
}

fn left_panel(ui: &mut Ui, ws: &mut WriteState, library: &Library, config: &mut AppConfig, acts: &mut Actions) {
    ScrollArea::vertical().id_salt("write-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
        widgets::panel(ui, "write-mode", "Mode", true, |ui| {
            let mut mode = ws.spec.mode;
            if widgets::enum_buttons(ui, &mut mode, &[(Mode::R2v, "r2v"), (Mode::F2v, "f2v")]) {
                ws.set_mode(mode);
            }
            ui.add_space(2.0);
            let about = match ws.spec.mode {
                Mode::R2v => "Reference images: up to 9 pictures give the people, the place, outfits and the look.",
                Mode::F2v => "First frame: Picture 1 is the exact first frame, Picture 2 an optional last frame.",
            };
            ui.label(RichText::new(about).small().color(Palette::TEXT_DIM));
        });

        let mode = ws.spec.mode;
        let templates: Vec<Template> = library.templates().into_iter().filter(|t| t.mode == mode).collect();
        let title = format!("Templates  ·  {}", templates.len());
        widgets::panel(ui, "write-templates", &title, true, |ui| {
            if templates.is_empty() {
                ui.label(RichText::new(format!("No {mode} templates in the Library.")).color(Palette::TEXT_DIM));
            }
            ui.with_layout(Layout::top_down_justified(Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                // One line per template (Blender list rows); the full title is in the tooltip.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                for template in &templates {
                    let resp = ui.selectable_label(false, template_title(&template.title));
                    let resp = resp.on_hover_ui(|ui| {
                        ui.set_max_width(380.0);
                        ui.label(RichText::new(&template.title).strong());
                        ui.label(RichText::new(&template.text).monospace().size(12.0));
                        ui.label(
                            RichText::new("Click to put it into the Text tab, then fill in the <...> parts.")
                                .small()
                                .color(Palette::TEXT_DIM),
                        );
                    });
                    if resp.clicked() {
                        ws.use_template(template);
                    }
                }
            });
        });

        widgets::panel(ui, "write-tips", "Tips", true, |ui| {
            let image_tip = picture_tip(config.auto_describe);
            for tip in [
                "One continuous action per shot works best.",
                image_tip.as_str(),
                "Ref order = the Load Image order in ComfyUI.",
                "LoRAs: their trigger words are asked for word for word and checked.",
                "Thinking off is the tested default: valid prompts in ~10-25 s.",
            ] {
                bullet(ui, tip);
            }
            ui.add_space(2.0);
            let resp = ui.checkbox(&mut config.auto_describe, "Describe pictures automatically").on_hover_text(
                "When you pick a picture for a reference with an empty description, Bonsai looks at it once and \
                 writes the description (also in Settings > Prompt writing)",
            );
            if resp.changed() {
                acts.auto_describe_changed = true;
            }
        });
    });
}

/// The Tips line about pictures (with or without automatic descriptions).
fn picture_tip(auto_describe: bool) -> String {
    if auto_describe {
        format!(
            "Pick a picture: Bonsai describes it once (~{IMAGE_SECONDS} s) and the prompt is written from that text - \
             edit the description if something is wrong."
        )
    } else {
        format!(
            "Describe pictures in words, or use \"Describe with Bonsai\" on a card (~{IMAGE_SECONDS} s, once). Sending \
             the picture itself costs ~{} tokens and ~{IMAGE_SECONDS} s with every prompt.",
            thousands(IMAGE_TOKENS as u64)
        )
    }
}

/// Template titles without the long "(turn ... ON in ComfyUI)" part, capitalised.
fn template_title(title: &str) -> String {
    let short = match title.find(" (") {
        Some(i) if i >= 8 => &title[..i],
        _ => title,
    };
    capitalize(short.trim())
}

fn bullet(ui: &mut Ui, text: &str) {
    ui.horizontal_top(|ui| {
        ui.label(RichText::new("•").color(Palette::TEXT_DIM));
        ui.vertical(|ui| ui.label(RichText::new(text).color(Palette::TEXT)));
    });
}

// ---------------------------------------------------------------------------------------------
// Centre: Request + Prompt areas
// ---------------------------------------------------------------------------------------------

fn centre(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig, view: &View, acts: &mut Actions) {
    let total_h = ui.available_height();
    let max_h = (total_h - 150.0).max(201.0);
    egui::TopBottomPanel::top("write-request-area")
        .resizable(true)
        .show_separator_line(false)
        .default_height((total_h * 0.5).round().clamp(200.0, max_h))
        .height_range(200.0..=max_h)
        .frame(egui::Frame::new().fill(Palette::REGION).outer_margin(Margin { bottom: 2, ..Margin::ZERO }))
        .show_inside(ui, |ui| request_area(ui, ws, view, acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION))
        .show_inside(ui, |ui| prompt_area(ui, ws, config, view, acts));
}

fn request_area(ui: &mut Ui, ws: &mut WriteState, view: &View, acts: &mut Actions) {
    let warnings = ws.form_to_send().warnings();
    request_header(ui, ws, &warnings);
    egui::TopBottomPanel::bottom("write-request-actions")
        .exact_height(ACTION_BAR_H)
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::symmetric(10, 8)))
        .show_inside(ui, |ui| action_bar(ui, ws, view, acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 8, right: 2, top: 6, bottom: 0 }))
        .show_inside(ui, |ui| match ws.tab {
            RequestTab::Builder => builder(ui, ws, &warnings, view.now, acts),
            RequestTab::Text => text_tab(ui, ws),
        });
}

fn request_header(ui: &mut Ui, ws: &mut WriteState, warnings: &[String]) {
    // Own wording is sent and checked with what it states, not with the form.
    let summary = if ws.sends_text() {
        format!("{} · own wording", context_line(&ws.text_lint_context()))
    } else {
        request_summary(&ws.form_to_send())
    };
    let text_label = if ws.edited { "Text*" } else { "Text" };
    widgets::area_header(ui, "Request", |ui| {
        ui.allocate_ui_with_layout(egui::vec2(150.0, 22.0), Layout::left_to_right(Align::Center), |ui| {
            widgets::enum_buttons(ui, &mut ws.tab, &[(RequestTab::Builder, "Builder"), (RequestTab::Text, text_label)]);
        });
        if !warnings.is_empty() {
            let text = format!("{} {}", icons::WARN, warnings.len());
            widgets::badge(ui, &text, Palette::WARN).on_hover_text(warnings.join("\n"));
        }
        ui.add(egui::Label::new(RichText::new(summary).color(Palette::TEXT_DIM)).truncate());
    });
}

/// `r2v · 2 refs · 6 s (6.58 s) · one take`.
fn request_summary(spec: &RequestSpec) -> String {
    let used = spec.refs.len().min(request::max_refs(spec.mode));
    let pictures = match spec.mode {
        Mode::R2v => plural(used, "ref", "refs"),
        Mode::F2v if spec.has_last_frame() => "first + last frame".to_string(),
        Mode::F2v => "first frame".to_string(),
    };
    let cuts = match spec.used_video().map(|v| v.shots.len()).filter(|n| *n > 0) {
        Some(shots) => format!("{} (Video 1)", cuts_label(shots as u32 - 1)),
        None => cuts_label(spec.cuts),
    };
    let mut summary = format!(
        "{} · {pictures} · {} s ({} s) · {cuts}",
        spec.mode,
        spec.duration_s,
        lengths::format_real(spec.duration_s as f32),
    );
    if !spec.loras.is_empty() {
        summary.push_str(&format!(" · {}", plural(spec.loras.len(), "LoRA", "LoRAs")));
    }
    summary
}

/// The Write button (or Cancel + phase while a job runs) under the request.
fn action_bar(ui: &mut Ui, ws: &WriteState, view: &View, acts: &mut Actions) {
    ui.horizontal_centered(|ui| match &ws.job {
        None => {
            let resp = ui
                .allocate_ui(egui::vec2(ACTION_BUTTON_W, 30.0), |ui| {
                    widgets::primary_button(ui, "Write prompt", view.can_write)
                })
                .inner;
            let disabled_why = view.hint.as_ref().map_or("", |h| h.text.as_str()).to_string();
            if resp
                .on_hover_text("Write the H3 prompt with Bonsai (Ctrl+Enter)")
                .on_disabled_hover_text(disabled_why)
                .clicked()
            {
                acts.submit = true;
            }
            ui.label(RichText::new("Ctrl+Enter").small().color(Palette::TEXT_FAINT));
            ui.add_space(6.0);
            if let Some(undo) = &ws.undo {
                let tip = if undo.whole {
                    "Bring back the form, the request text and the prompt from before"
                } else {
                    "Bring back the prompt from before"
                };
                if ui.small_button("Undo").on_hover_text(tip).clicked() {
                    acts.undo = true;
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Hide").clicked() {
                    acts.dismiss_undo = true;
                }
                ui.add(egui::Label::new(RichText::new(&undo.message).color(Palette::INFO)).truncate());
            } else if let Some(earlier) = &ws.earlier {
                let show = ui
                    .small_button("Show")
                    .on_hover_text("Put it into the Prompt area (Undo brings back the prompt there now)");
                if show.clicked() {
                    acts.show_earlier = true;
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Dismiss it").clicked() {
                    acts.dismiss_earlier = true;
                }
                let text = format!("An earlier prompt finished (score {})", earlier.outcome.lint.score);
                ui.add(egui::Label::new(RichText::new(text).color(Palette::TEXT_DIM)).truncate());
            } else if !ws.background.is_empty() {
                ui.label(RichText::new("An earlier prompt is still being written").color(Palette::TEXT_DIM));
                if ui.small_button("Cancel it").on_hover_text("Cancel the earlier job").clicked() {
                    acts.cancel_background = ws.background.first().map(|j| j.id);
                }
            } else if let Some(hint) = &view.hint {
                if let Some(target) = hint.open {
                    if ui.small_button("Open").on_hover_text("Go to the Bonsai workspace").clicked() {
                        acts.open = Some(target);
                    }
                }
                ui.add(egui::Label::new(RichText::new(&hint.text).color(hint.color)).truncate());
            }
        }
        Some(job) => {
            let cancel =
                egui::Button::new(format!("{} Cancel (Esc)", icons::STOP)).min_size(egui::vec2(ACTION_BUTTON_W, 30.0));
            let resp = ui.add_enabled(!job.cancel_requested, cancel);
            if resp.on_hover_text("Stop writing (Esc)").clicked() {
                acts.cancel = true;
            }
            ui.add_space(4.0);
            ui.add(egui::Spinner::new().size(16.0).color(theme::accent(ui.ctx())));
            ui.label(RichText::new(job.status_text(view.now)).color(Palette::TEXT));
            let words = word_count(&ws.prompt);
            if words > 0 {
                ui.label(RichText::new(format!("· {} words", thousands(words as u64))).color(Palette::TEXT_DIM));
            }
        }
    });
}

// --- Motion ----------------------------------------------------------------------------------

/// The parts of the form a motion prompt uses - the pictures, the video, the LoRAs, the length,
/// the style and the notes. Write's action, place, outfit, other people, camera and dialogue are
/// not sent from the Motion workspace (hidden fields must not change what is written).
pub(super) fn motion_only(spec: &RequestSpec) -> RequestSpec {
    RequestSpec {
        mode: Mode::R2v,
        refs: spec
            .refs
            .iter()
            .cloned()
            .map(|mut r| {
                if matches!(r.role, RefRole::FirstFrame | RefRole::LastFrame | RefRole::Keyframe) {
                    r.role = RefRole::Person;
                }
                r
            })
            .collect(),
        duration_s: spec.duration_s,
        style: spec.style,
        style_custom: spec.style_custom.clone(),
        notes: spec.notes.clone(),
        loras: spec.loras.clone(),
        video: spec.video.clone(),
        ..RequestSpec::default()
    }
}

/// What ComfyUI must get for the prompt to fit: the clip length, the motion video and the
/// pictures (`None` without a video).
fn comfy_settings(spec: &RequestSpec) -> Option<String> {
    let v = spec.used_video()?;
    let video = v.path.as_ref()?;
    // Its length and shots too: two trims of one clip had the same file name (9.98 s, 5 shots
    // and 11.75 s, 6 shots), and the prompt was written from the other one.
    let facts = match (v.length_s, v.shots.len()) {
        (Some(len), n) if n > 0 => format!("{len:.2} s, {} - ", plural(n, "shot", "shots")),
        (Some(len), _) => format!("{len:.2} s - "),
        _ => String::new(),
    };
    let mut parts = vec![
        format!("duration {} (real {} s)", spec.duration_s, lengths::format_real(spec.duration_s as f32)),
        format!("motion video {} ({facts}or its 24 fps copy)", file_name(video)),
    ];
    for (i, r) in spec.refs.iter().enumerate().take(request::max_refs(spec.mode)) {
        if let Some(path) = &r.image_path {
            parts.push(format!("Picture {} {}", i + 1, file_name(path)));
        }
    }
    Some(parts.join(" · "))
}

/// A picture gives the place: a place picture, or her picture as "Person + place".
fn has_place(refs: &[RefImage]) -> bool {
    refs.iter().any(|r| matches!(r.role, RefRole::Place | RefRole::PersonAndPlace))
}

/// A picture picked on the Motion page brings its place along: the video's place is never used,
/// so while no picture gives one, a new Person picture becomes "Person + place" (before Bonsai
/// describes it, so the description has the place too).
fn give_place(spec: &mut RequestSpec, events: &[RefEvent]) {
    for event in events {
        if let RefEvent::Picked { index, .. } = event {
            if has_place(&spec.refs) {
                return;
            }
            if let Some(r) = spec.refs.get_mut(*index).filter(|r| r.role == RefRole::Person) {
                r.role = RefRole::PersonAndPlace;
            }
        }
    }
}

/// Her picture when no picture gives the place (its index): the clip would have no place.
fn motion_without_place(spec: &RequestSpec) -> Option<usize> {
    if has_place(&spec.refs) {
        return None;
    }
    spec.refs.iter().position(|r| r.role == RefRole::Person && r.image_path.is_some())
}

/// Words that name shoes (or none) in the notes.
const SHOE_WORDS: [&str; 10] =
    ["shoe", "heel", "boot", "sneaker", "trainer", "sandal", "barefoot", "flats", "loafer", "slipper"];

/// Her picture shows no feet (Bonsai's description says "feet not visible") and the notes name no
/// shoes: the prompt names none, and a render took the video woman's bare feet.
fn motion_without_shoes(spec: &RequestSpec) -> bool {
    let unseen = spec.refs.iter().any(|r| {
        let d = r.description.to_ascii_lowercase();
        matches!(r.role, RefRole::Person | RefRole::PersonAndPlace)
            && (d.contains("feet not visible") || d.contains("feet are not visible"))
    });
    let notes = spec.notes.to_ascii_lowercase();
    unseen && !SHOE_WORDS.iter().any(|w| notes.contains(w))
}

/// "No place yet" with a button that makes her picture "Person + place" and asks Bonsai to
/// describe it again with the place (a description you typed is kept; Bonsai's is offered).
fn place_notice(ui: &mut Ui, r: &mut RefImage, index: usize) -> Option<RefEvent> {
    let mut event = None;
    egui::Frame::new()
        .fill(Palette::WARN.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, Palette::WARN.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!(
                        "{} No place yet: the video's place is never used, so the clip takes its place from her \
                         picture - with the role Person, Bonsai leaves the background out.",
                        icons::WARN
                    ))
                    .color(Palette::WARN),
                );
                let tip = "Her picture becomes Person + place and Bonsai describes it again with the place (~15 s)";
                if ui.button("Use Person + place").on_hover_text(tip).clicked() {
                    r.role = RefRole::PersonAndPlace;
                    event = Some(RefEvent::Describe { index, fresh: false });
                }
            });
        });
    event
}

/// The Write-only fields that hold something (not sent from Motion).
fn motion_unused(spec: &RequestSpec) -> Vec<&'static str> {
    let mut out = Vec::new();
    for (name, used) in [
        ("action", !spec.action.trim().is_empty()),
        ("place", !spec.place.trim().is_empty()),
        ("outfit", !spec.outfit.trim().is_empty()),
        ("other people", !spec.extra_people.trim().is_empty()),
        ("camera", spec.camera != CameraPreset::Auto),
        ("dialogue", spec.dialogue.iter().any(|d| !d.words.trim().is_empty())),
    ] {
        if used {
            out.push(name);
        }
    }
    out
}

fn motion_header(ui: &mut Ui, ws: &WriteState, warnings: &[String]) {
    let summary = request_summary(&ws.form_to_send());
    widgets::area_header(ui, "Motion request", |ui| {
        if !warnings.is_empty() {
            let text = format!("{} {}", icons::WARN, warnings.len());
            widgets::badge(ui, &text, Palette::WARN).on_hover_text(warnings.join("\n"));
        }
        ui.add(egui::Label::new(RichText::new(summary).color(Palette::TEXT_DIM)).truncate());
    });
}

/// Two columns: the setup (Write on top, then her picture, the video and its shots, LoRAs) and
/// the prompt at full height.
fn motion_centre(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig, view: &View, acts: &mut Actions) {
    let total_w = ui.available_width();
    egui::SidePanel::left("motion-setup")
        .resizable(true)
        .show_separator_line(false)
        .default_width((total_w * 0.56).round())
        .width_range(420.0..=(total_w - 320.0).max(421.0))
        .frame(egui::Frame::new().fill(Palette::REGION).outer_margin(Margin { right: 2, ..Margin::ZERO }))
        .show_inside(ui, |ui| motion_setup(ui, ws, view, acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION))
        .show_inside(ui, |ui| prompt_area(ui, ws, config, view, acts));
}

fn motion_setup(ui: &mut Ui, ws: &mut WriteState, view: &View, acts: &mut Actions) {
    let warnings = ws.form_to_send().warnings();
    motion_header(ui, ws, &warnings);
    egui::TopBottomPanel::top("motion-actions")
        .exact_height(ACTION_BAR_H)
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::symmetric(10, 8)))
        .show_inside(ui, |ui| action_bar(ui, ws, view, acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 8, right: 2, top: 2, bottom: 0 }))
        .show_inside(ui, |ui| motion_builder(ui, ws, &warnings, view.now, acts));
}

/// The steps as chips: done ones ticked, with what they hold.
fn motion_steps(ui: &mut Ui, ws: &WriteState, acts: &mut Actions) {
    let spec = &ws.spec;
    let picture = spec.refs.iter().any(|r| r.image_path.is_some() || !r.description.trim().is_empty());
    let video = spec.video.as_ref().filter(|v| v.path.is_some());
    let shots = video.map_or(0, |v| v.shots.len());
    let described = video.map_or(0, |v| v.shots.iter().filter(|s| !s.description.trim().is_empty()).count());
    let loras = spec.loras.iter().filter(|l| !l.clean_triggers().is_empty()).count();
    let steps = [
        ("1 Her picture + place".to_string(), picture && motion_without_place(spec).is_none()),
        (
            match shots {
                0 => "2 Video".to_string(),
                n => format!("2 Video · {n} shots"),
            },
            video.is_some(),
        ),
        (format!("3 Shot texts · {described}/{shots}"), shots > 0 && described == shots),
        (
            match loras {
                0 => "4 LoRAs (optional)".to_string(),
                n => format!("4 LoRAs · {n}"),
            },
            loras > 0,
        ),
    ];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        for (text, done) in steps {
            let (icon, color) = if done { (icons::CHECK, Palette::OK) } else { (icons::CIRCLE, Palette::TEXT_DIM) };
            egui::Frame::new()
                .fill(Palette::WIDGET.gamma_multiply(0.6))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(8, 3))
                .show(ui, |ui| ui.label(RichText::new(format!("{icon} {text}")).small().color(color)));
        }
        let guide = ui.small_button(format!("{} Guide", icons::BOOK));
        if guide.on_hover_text("How to build a motion prompt from a video (Library)").clicked() {
            acts.video.push(VideoEvent::OpenGuide);
        }
    });
}

/// Step 1 her picture, step 2 the video and its shots, step 3 LoRAs, then notes.
fn motion_builder(ui: &mut Ui, ws: &mut WriteState, warnings: &[String], now: f64, acts: &mut Actions) {
    ScrollArea::vertical().id_salt("motion-builder-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(2.0);
        motion_steps(ui, ws, acts);
        ui.add_space(4.0);
        if let Some(settings) = comfy_settings(&ws.spec) {
            let tip = "The prompt has one [Shot N] for each of the video's shots inside this length. A longer \
                       duration or another video leaves shots without words, and H3 copies the video's place and \
                       person there (an 11.5 s render with a 6-shot video did, from a 9 s prompt).";
            ui.scope(|ui| icon_line(ui, icons::INFO, Palette::TEXT_DIM, &format!("In ComfyUI: {settings}")))
                .response
                .on_hover_text(tip);
        }
        ui.add_space(4.0);
        let unused = motion_unused(&ws.spec);
        if !unused.is_empty() {
            icon_line(
                ui,
                icons::INFO,
                Palette::TEXT_DIM,
                &format!("Not sent from here: the {} typed in Write.", unused.join(", ")),
            );
            ui.add_space(4.0);
        }
        let dv = DescribeView { now, jobs: &ws.describes, notes: &ws.describe_notes };
        let events = references_panel(ui, &mut ws.spec, &dv, true);
        give_place(&mut ws.spec, &events);
        acts.refs.extend(events);
        if let Some(index) = motion_without_place(&ws.spec) {
            if let Some(event) = place_notice(ui, &mut ws.spec.refs[index], index) {
                acts.refs.push(event);
            }
            ui.add_space(6.0);
        }
        let no_shoes = motion_without_shoes(&ws.spec);
        if no_shoes {
            icon_line(
                ui,
                icons::WARN,
                Palette::WARN,
                "Her feet are not in her picture: write her shoes in Notes below (e.g. \"white high heels\") - \
                 without them a render took the video woman's bare feet.",
            );
            ui.add_space(6.0);
        }
        let view = ws.video_work.view(now);
        let spec = &mut ws.spec;
        acts.video.extend(video_panel::video_panel(ui, &mut spec.video, &mut spec.duration_s, &view, true));
        lora_panel(ui, &mut ws.spec, &ws.saved_loras, &mut ws.lora_delete, acts);
        widgets::panel(ui, "motion-notes", "Notes", no_shoes, |ui| {
            ui.add(
                TextEdit::multiline(&mut ws.spec.notes)
                    .id_salt("motion-notes")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Anything else for Bonsai, for every shot"),
            );
        });
        if !warnings.is_empty() {
            let title = format!("Warnings  ·  {}", warnings.len());
            widgets::panel(ui, "motion-warnings", &title, true, |ui| {
                for warning in warnings {
                    icon_line(ui, icons::WARN, Palette::WARN, warning);
                }
            });
        }
    });
}

// --- Builder ---------------------------------------------------------------------------------

fn builder(ui: &mut Ui, ws: &mut WriteState, warnings: &[String], now: f64, acts: &mut Actions) {
    ScrollArea::vertical().id_salt("write-builder-scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.add_space(2.0);
        if ws.edited {
            edited_banner(ui, ws);
            ui.add_space(6.0);
        }
        let dv = DescribeView { now, jobs: &ws.describes, notes: &ws.describe_notes };
        acts.refs.extend(references_panel(ui, &mut ws.spec, &dv, false));
        shot_panel(ui, &mut ws.spec, false);
        look_panel(ui, &mut ws.spec);
        dialogue_panel(ui, &mut ws.spec);
        lora_panel(ui, &mut ws.spec, &ws.saved_loras, &mut ws.lora_delete, acts);
        widgets::panel(ui, "write-notes", "Notes", true, |ui| {
            ui.add(
                TextEdit::multiline(&mut ws.spec.notes)
                    .id_salt("write-notes")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Anything else for Bonsai: light, mood, what to avoid"),
            );
        });
        if !warnings.is_empty() {
            let title = format!("Warnings  ·  {}", warnings.len());
            widgets::panel(ui, "write-warnings", &title, true, |ui| {
                for warning in warnings {
                    icon_line(ui, icons::WARN, Palette::WARN, warning);
                }
            });
        }
    });
}

/// Shown on the Builder tab when the Text tab has edits (they are what gets sent).
fn edited_banner(ui: &mut Ui, ws: &mut WriteState) {
    egui::Frame::new()
        .fill(Palette::WARN.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, Palette::WARN.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                let pictures = match ws.spec.sent_image_count() {
                    0 => "",
                    _ => " The pictures ticked \"Send to Bonsai\" still go along.",
                };
                ui.label(
                    RichText::new(format!(
                        "{} The Text tab has your own wording. Write sends this form while the Builder is \
                         open, and that wording while the Text tab is open.{pictures}",
                        icons::WARN
                    ))
                    .color(Palette::WARN),
                );
                let rebuild =
                    ui.button("Rebuild from form").on_hover_text("Drop the edits and build the text from this form");
                if rebuild.clicked() {
                    ws.rebuild_text();
                }
            });
        });
}

/// What a reference row does.
enum RefAction {
    Up(usize),
    Down(usize),
    Remove(usize),
    /// Handled with the service ([`RefEvent`]).
    Event(RefEvent),
}

/// What the reference cards show about describing.
struct DescribeView<'a> {
    now: f64,
    jobs: &'a [DescribeJob],
    notes: &'a HashMap<(PathBuf, RefRole), DescribeNote>,
}

impl DescribeView<'_> {
    fn job(&self, r: &RefImage) -> Option<&DescribeJob> {
        let path = r.image_path.as_deref()?;
        self.jobs.iter().find(|d| d.path == path && d.role == r.role)
    }

    fn note(&self, r: &RefImage) -> Option<&DescribeNote> {
        self.notes.get(&(r.image_path.clone()?, r.role))
    }
}

/// The References panel; returns what needs the service (pictures picked, roles changed, describes).
/// The reference pictures. `motion`: the Motion view - titled "Her picture", without the first-frame
/// pin (a motion prompt's picture is never a frame) and "Send to Bonsai".
fn references_panel(ui: &mut Ui, spec: &mut RequestSpec, dv: &DescribeView<'_>, motion: bool) -> Vec<RefEvent> {
    let mode = spec.mode;
    let max = request::max_refs(mode);
    let title = match motion {
        true => "Her picture".to_string(),
        false => format!("References  ·  {}/{max}", spec.refs.len().min(max)),
    };
    let mut events = Vec::new();
    widgets::panel(ui, "write-refs", &title, true, |ui| {
        let RequestSpec { refs, first_frame_pinned, .. } = spec;
        if mode == Mode::R2v && !motion {
            let mut pinned = *first_frame_pinned;
            let resp = ui
                .checkbox(&mut pinned, "Ref 1 is the exact first frame (First-frame pin)")
                .on_hover_text("Turn the First-frame pin group ON in ComfyUI too");
            if resp.changed() {
                *first_frame_pinned = pinned;
                if pinned {
                    if refs.is_empty() {
                        refs.push(RefImage::default());
                    }
                    refs[0].role = RefRole::FirstFrame;
                } else if let Some(first) = refs.first_mut().filter(|r| r.role == RefRole::FirstFrame) {
                    first.role = RefRole::Person;
                }
            }
            ui.add_space(4.0);
        }
        let count = refs.len();
        let mut action = None;
        let mut hovered_card = None;
        for (i, r) in refs.iter_mut().enumerate() {
            let role = r.role;
            let (a, rect) = ref_card(ui, mode, i, count, r, first_frame_pinned, dv, motion);
            if a.is_some() {
                action = a;
            }
            if ui.rect_contains_pointer(rect) {
                hovered_card = Some(i);
            }
            if r.role != role {
                events.push(RefEvent::RoleChanged { index: i, from: role });
            }
            ui.add_space(6.0);
        }
        let dropped = ui.input(|i| util::dropped_images(&i.raw.dropped_files));
        if let Some(event) = drop_pictures(refs, mode, dropped, hovered_card) {
            for old in event.1 {
                ui.ctx().forget_image(&util::file_uri(&old));
            }
            events.push(event.0);
        }
        match action {
            Some(RefAction::Up(i)) if i > 0 && i < refs.len() => refs.swap(i, i - 1),
            Some(RefAction::Down(i)) if i + 1 < refs.len() => refs.swap(i, i + 1),
            Some(RefAction::Remove(i)) if i < refs.len() => {
                let removed = refs.remove(i);
                if let Some(path) = &removed.image_path {
                    ui.ctx().forget_image(&util::file_uri(path));
                }
            }
            Some(RefAction::Event(event)) => events.push(event),
            _ => {}
        }
        ui.horizontal(|ui| {
            let full = refs.len() >= max;
            let label = match (mode, refs.len()) {
                (Mode::F2v, 0) => "Add first frame",
                (Mode::F2v, _) => "Add last frame",
                (Mode::R2v, _) => "Add reference",
            };
            let resp = ui.add_enabled(!full, egui::Button::new(format!("{} {label}", icons::ADD)));
            let limit = match mode {
                Mode::R2v => format!("r2v uses at most {} reference pictures", request::MAX_R2V_REFS),
                Mode::F2v => "f2v uses a first frame and an optional last frame".to_string(),
            };
            if resp.on_hover_text("Add a picture at the end of the list").on_disabled_hover_text(limit).clicked() {
                let role = new_ref_role(mode, refs);
                refs.push(RefImage { role, ..RefImage::default() });
            }
            ui.label(
                RichText::new("Order = the Load Image order in ComfyUI · drop pictures here from Explorer")
                    .small()
                    .color(Palette::TEXT_DIM),
            );
        });
    });
    events
}

/// Pictures dropped on the window: the first goes into the card under the pointer, else the
/// first card without a picture, else a new reference; the others become new references (see
/// `RefEvent::Picked`). Returns the event and the pictures it replaced (to forget their
/// thumbnails); `None` when nothing was dropped or there is no room.
fn drop_pictures(
    refs: &mut Vec<RefImage>,
    mode: Mode,
    mut dropped: Vec<PathBuf>,
    hovered: Option<usize>,
) -> Option<(RefEvent, Vec<PathBuf>)> {
    if dropped.is_empty() {
        return None;
    }
    let first = dropped.remove(0);
    let target = hovered.or_else(|| refs.iter().position(|r| r.image_path.is_none()));
    let index = match target.filter(|i| *i < refs.len()) {
        Some(i) => i,
        None if refs.len() < request::max_refs(mode) => {
            let role = new_ref_role(mode, refs);
            refs.push(RefImage { role, ..RefImage::default() });
            refs.len() - 1
        }
        None => return None,
    };
    let replaced: Vec<PathBuf> = refs[index].image_path.replace(first).into_iter().collect();
    Some((RefEvent::Picked { index, more: dropped }, replaced))
}

/// Role of an added picture: the first / last frame in f2v; the place after a person in r2v.
fn new_ref_role(mode: Mode, refs: &[RefImage]) -> RefRole {
    match mode {
        Mode::F2v if refs.is_empty() => RefRole::FirstFrame,
        Mode::F2v => RefRole::LastFrame,
        Mode::R2v => {
            let has_person = refs.iter().any(|r| matches!(r.role, RefRole::Person | RefRole::FirstFrame));
            let has_place = refs.iter().any(|r| matches!(r.role, RefRole::Place | RefRole::PersonAndPlace));
            if has_person && !has_place {
                RefRole::Place
            } else {
                RefRole::Person
            }
        }
    }
}

/// One reference: thumbnail, name, role, "send to Bonsai", reorder/remove, description. Returns
/// what was asked for and the card's rect.
#[allow(clippy::too_many_arguments)]
fn ref_card(
    ui: &mut Ui,
    mode: Mode,
    index: usize,
    count: usize,
    r: &mut RefImage,
    pinned: &mut bool,
    dv: &DescribeView<'_>,
    motion: bool,
) -> (Option<RefAction>, Rect) {
    let name = ref_name(mode, index);
    let unused = index >= request::max_refs(mode);
    let mut action = None;
    let shown = egui::Frame::new()
        .fill(CARD_FILL)
        .stroke(Stroke::new(1.0_f32, CARD_LINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if unused {
                ui.multiply_opacity(0.55);
            }
            ui.horizontal_top(|ui| {
                if let Some(more) = thumb_slot(ui, r, &name) {
                    action = Some(RefAction::Event(RefEvent::Picked { index, more }));
                }
                ui.vertical(|ui| {
                    let narrow = ui.available_width() < 470.0;
                    egui::Sides::new().height(22.0).show(
                        ui,
                        |ui| {
                            ui.allocate_ui_with_layout(
                                egui::vec2(62.0, 22.0),
                                Layout::left_to_right(Align::Center),
                                |ui| ui.label(RichText::new(&name).font(theme::semibold(13.5)).color(Palette::TEXT)),
                            );
                            role_combo(ui, mode, index, r, pinned, if narrow { 124.0 } else { 196.0 });
                            if !motion {
                                send_checkbox(ui, r, narrow);
                            }
                        },
                        |ui| {
                            let remove = widgets::icon_button(ui, icons::TRASH, "Remove this picture");
                            if remove.clicked() {
                                action = Some(RefAction::Remove(index));
                            }
                            let down = ui
                                .add_enabled_ui(index + 1 < count, |ui| {
                                    widgets::icon_button(ui, icons::DOWN, "Move down (later in the Load Image order)")
                                })
                                .inner;
                            if down.clicked() {
                                action = Some(RefAction::Down(index));
                            }
                            let up = ui
                                .add_enabled_ui(index > 0, |ui| {
                                    widgets::icon_button(ui, icons::UP, "Move up (earlier in the Load Image order)")
                                })
                                .inner;
                            if up.clicked() {
                                action = Some(RefAction::Up(index));
                            }
                        },
                    );
                    let describing = dv.job(r).is_some();
                    let hint =
                        if describing { "Bonsai is looking at the picture..." } else { role_hint(mode, index, r.role) };
                    ui.add(
                        TextEdit::multiline(&mut r.description)
                            .id_salt(("write-ref-desc", index))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .hint_text(hint),
                    );
                    if let Some(event) = describe_row(ui, index, r, dv) {
                        action = Some(RefAction::Event(event));
                    }
                    if unused {
                        let text = match mode {
                            Mode::R2v => "Not used: r2v takes Ref 1 to Ref 9",
                            Mode::F2v => "Not used in f2v: only Picture 1 and Picture 2 are used",
                        };
                        ui.label(RichText::new(text).small().color(Palette::WARN));
                    }
                });
            });
        });
    (action, shown.response.rect)
}

fn role_combo(ui: &mut Ui, mode: Mode, index: usize, r: &mut RefImage, pinned: &mut bool, width: f32) {
    let before = r.role;
    egui::ComboBox::from_id_salt(("write-ref-role", index))
        .width(width)
        .selected_text(r.role.label())
        .show_ui(ui, |ui| {
            for &role in RefRole::all() {
                let offered = role.allowed_in(mode) && !(mode == Mode::R2v && role == RefRole::FirstFrame && index > 0);
                if offered || role == r.role {
                    ui.selectable_value(&mut r.role, role, role.label());
                }
            }
        })
        .response
        .on_hover_text("What this picture gives the video");
    // In r2v, "Exact first frame" on Ref 1 and the First-frame pin go together.
    if mode == Mode::R2v && index == 0 && r.role != before {
        *pinned = r.role == RefRole::FirstFrame;
    }
}

/// Under a card's description, for a card with a picture: describing (spinner, time, Cancel),
/// "written by Bonsai" with Re-describe, an error or an offered description, or "Describe with
/// Bonsai" when the text is the user's own (or empty).
fn describe_row(ui: &mut Ui, index: usize, r: &RefImage, dv: &DescribeView<'_>) -> Option<RefEvent> {
    r.image_path.as_ref()?;
    let mut event = None;
    let small = |text: &str, color: Color32| RichText::new(text).small().color(color);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if let Some(job) = dv.job(r) {
            ui.add(egui::Spinner::new().size(12.0).color(theme::accent(ui.ctx())));
            ui.label(small(&job.status_text(dv.now), Palette::TEXT));
            let cancel = ui.add_enabled(!job.cancel_requested, egui::Button::new("Cancel").small());
            if cancel.on_hover_text("Stop describing this picture").clicked() {
                event = Some(RefEvent::CancelDescribe(index));
            }
            return;
        }
        match dv.note(r) {
            Some(DescribeNote::Failed(error)) => {
                if ui.small_button("Retry").on_hover_text("Ask Bonsai to describe the picture again").clicked() {
                    event = Some(RefEvent::Describe { index, fresh: false });
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Hide the error").clicked() {
                    event = Some(RefEvent::DismissNote(index));
                }
                let text = format!("{} {error}", icons::WARN);
                ui.add(egui::Label::new(small(&text, Palette::ERR)).truncate()).on_hover_text(error);
            }
            Some(DescribeNote::Offer(text)) => {
                if ui.small_button("Use it").on_hover_text("Replace your text with Bonsai's description").clicked() {
                    event = Some(RefEvent::UseOffer(index));
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Keep your text").clicked() {
                    event = Some(RefEvent::DismissNote(index));
                }
                let label = format!("{} Bonsai's description is ready - your text was kept", icons::INFO);
                ui.add(egui::Label::new(small(&label, Palette::INFO)).truncate()).on_hover_text(text);
            }
            None if r.description_is_auto() => {
                let tip = "Re-describe: Bonsai looks at the picture again (~18 s; the saved description is skipped)";
                if widgets::icon_button(ui, icons::RESTART, tip).clicked() {
                    event = Some(RefEvent::Describe { index, fresh: true });
                }
                let label = format!("{} written by Bonsai - edit freely", icons::CHECK);
                ui.label(small(&label, Palette::TEXT_DIM))
                    .on_hover_text("Bonsai described the picture once; the prompt is written from this text");
            }
            None => {
                let tip = if r.description.trim().is_empty() {
                    format!("Bonsai looks at the picture once (~{IMAGE_SECONDS} s) and writes the description")
                } else {
                    format!("Replace your text with Bonsai's description of the picture (~{IMAGE_SECONDS} s)")
                };
                let button = egui::Button::new(format!("{} Describe with Bonsai", icons::IMAGE)).small();
                if ui.add(button).on_hover_text(tip).clicked() {
                    event = Some(RefEvent::Describe { index, fresh: false });
                }
            }
        }
    });
    event
}

fn send_checkbox(ui: &mut Ui, r: &mut RefImage, narrow: bool) {
    let label = if narrow { "Send" } else { "Send to Bonsai" };
    let enabled = r.image_path.is_some() || r.send_image;
    let resp = ui.add_enabled(enabled, egui::Checkbox::new(&mut r.send_image, label));
    resp.on_hover_text(format!(
        "Send the picture itself to Bonsai with every prompt: ~{} tokens and ~{IMAGE_SECONDS} s each time.\n\
         Off (default): Bonsai describes the picture once in words and the prompt is written from that text - \
         faster, cache-friendly, and you can correct the description.",
        thousands(IMAGE_TOKENS as u64)
    ))
    .on_disabled_hover_text("Pick an image first (click the slot on the left)");
    if r.send_image && !narrow {
        ui.label(RichText::new(format!("+{} tokens", thousands(IMAGE_TOKENS as u64))).small().color(Palette::WARN));
    }
}

/// Picture slot ([`THUMB`] square): the picture cropped to fill it with its role's icon, or an
/// "Add picture" placeholder. Click to choose a file (or several: the others become new
/// references, returned), right-click for more; pictures dropped from Explorer land here when the
/// pointer is on the card (see [`drop_pictures`]).
fn thumb_slot(ui: &mut Ui, r: &mut RefImage, name: &str) -> Option<Vec<PathBuf>> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(THUMB, THUMB), Sense::click());
    let radius = CornerRadius::same(8);
    let accent = theme::accent(ui.ctx());
    let dragging_files = ui.input(|i| !i.raw.hovered_files.is_empty());
    ui.painter().rect_filled(rect, radius, Palette::INPUT);
    let existing = r.image_path.clone();
    let exists = existing.as_deref().is_some_and(Path::is_file);
    let tooltip = match &existing {
        Some(path) if exists => {
            paint_cover(ui, &util::file_uri(path), rect, radius);
            role_chip(ui, rect, r.role);
            format!("{}\nClick to choose another picture · right-click for more", path.display())
        }
        Some(path) => {
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                icons::WARN,
                FontId::proportional(24.0),
                Palette::WARN,
            );
            format!("File not found:\n{}\nClick to choose the picture again", path.display())
        }
        None => {
            let color = if resp.hovered() || dragging_files { accent } else { Palette::TEXT_FAINT };
            let painter = ui.painter();
            painter.text(
                rect.center() - egui::vec2(0.0, 10.0),
                Align2::CENTER_CENTER,
                icons::IMAGE,
                FontId::proportional(28.0),
                color,
            );
            painter.text(
                rect.center() + egui::vec2(0.0, 20.0),
                Align2::CENTER_CENTER,
                "Add picture",
                FontId::proportional(11.5),
                color,
            );
            "Add a picture (optional; several at once add references, or drop them here from Explorer)\n\
             Bonsai describes the picture once in words; the picture itself is sent with the prompt only \
             with \"Send to Bonsai\""
                .to_string()
        }
    };
    let stroke = if dragging_files {
        Stroke::new(1.5_f32, accent)
    } else if resp.hovered() {
        Stroke::new(1.0_f32, Palette::BLUE_HOVER)
    } else {
        Stroke::new(1.0_f32, Palette::OUTLINE)
    };
    ui.painter().rect_stroke(rect, radius, stroke, egui::StrokeKind::Inside);

    let mut pick = resp.clicked();
    let mut remove = false;
    if existing.is_some() && ui.rect_contains_pointer(rect) {
        let x_rect = Rect::from_min_size(rect.right_top() + egui::vec2(-22.0, 4.0), egui::vec2(18.0, 18.0));
        let x = ui.interact(x_rect, ui.id().with(("write-thumb-remove", name)), Sense::click());
        let fill = if x.hovered() { Palette::ERR } else { Color32::from_black_alpha(170) };
        ui.painter().rect_filled(x_rect, CornerRadius::same(9), fill);
        ui.painter().text(
            x_rect.center(),
            Align2::CENTER_CENTER,
            icons::CLOSE,
            FontId::proportional(11.0),
            Color32::WHITE,
        );
        if x.on_hover_text("Remove the picture").clicked() {
            remove = true;
            pick = false;
        }
    }
    resp.context_menu(|ui| {
        if ui.button("Choose picture...").clicked() {
            pick = true;
            ui.close_menu();
        }
        if ui.add_enabled(existing.is_some(), egui::Button::new("Remove picture")).clicked() {
            remove = true;
            ui.close_menu();
        }
        if let Some(path) = existing.as_ref().filter(|_| exists) {
            if ui.button("Show in Explorer").clicked() {
                if let Err(e) = util::reveal_in_explorer(path) {
                    eprintln!("reveal {}: {e:#}", path.display());
                }
                ui.close_menu();
            }
        }
    });
    resp.on_hover_text(tooltip);

    let mut more = None;
    if pick {
        let mut picked = util::pick_images(&format!("Picture for {name} (pick several to add more references)"));
        if !picked.is_empty() {
            if let Some(old) = &existing {
                ui.ctx().forget_image(&util::file_uri(old));
            }
            let first = picked.remove(0);
            r.image_path = Some(first);
            more = Some(picked);
        }
    }
    if remove {
        if let Some(old) = &existing {
            ui.ctx().forget_image(&util::file_uri(old));
        }
        r.image_path = None;
        r.send_image = false;
    }
    more
}

/// The picture at `uri` cropped to fill `rect` (centred), with rounded corners. Nothing while it
/// is still loading.
pub(super) fn paint_cover(ui: &Ui, uri: &str, rect: Rect, radius: CornerRadius) {
    let poll = ui.ctx().try_load_texture(uri, egui::TextureOptions::LINEAR, egui::SizeHint::Scale(1.0.into()));
    let Ok(egui::load::TexturePoll::Ready { texture }) = poll else {
        return;
    };
    let (w, h) = (texture.size.x.max(1.0), texture.size.y.max(1.0));
    let target = rect.width() / rect.height().max(1.0);
    // Keep the middle part of the picture that has the slot's shape.
    let uv = if w / h > target {
        let keep = target * h / w;
        Rect::from_min_max(egui::pos2(0.5 - keep / 2.0, 0.0), egui::pos2(0.5 + keep / 2.0, 1.0))
    } else {
        let keep = (w / h) / target;
        Rect::from_min_max(egui::pos2(0.0, 0.5 - keep / 2.0), egui::pos2(1.0, 0.5 + keep / 2.0))
    };
    egui::Image::new(texture).uv(uv).corner_radius(radius).paint_at(ui, rect);
}

/// The role's icon in a dark chip in the bottom-left corner of a thumbnail.
fn role_chip(ui: &Ui, rect: Rect, role: RefRole) {
    let chip = Rect::from_min_size(rect.left_bottom() + egui::vec2(5.0, -25.0), egui::vec2(20.0, 20.0));
    ui.painter().rect_filled(chip, CornerRadius::same(10), Color32::from_black_alpha(170));
    ui.painter().text(
        chip.center(),
        Align2::CENTER_CENTER,
        role_icon(role),
        FontId::proportional(12.0),
        Color32::WHITE,
    );
}

/// Icon of a picture role.
pub(super) fn role_icon(role: RefRole) -> &'static str {
    use egui_phosphor::regular as ph;
    match role {
        RefRole::Person | RefRole::SamePerson => ph::USER,
        RefRole::PersonAndPlace => ph::USER_FOCUS,
        RefRole::Face => ph::SMILEY,
        RefRole::Hair => ph::SCISSORS,
        RefRole::Body => ph::PERSON,
        RefRole::Pose => ph::PERSON_SIMPLE_WALK,
        RefRole::Place => ph::MAP_PIN,
        RefRole::Outfit => ph::T_SHIRT,
        RefRole::Prop => ph::CUBE,
        RefRole::Style => ph::PALETTE,
        RefRole::FirstFrame => ph::FILM_STRIP,
        RefRole::LastFrame => ph::FLAG_CHECKERED,
        RefRole::Keyframe => ph::FILM_REEL,
        RefRole::Storyboard => ph::SQUARES_FOUR,
        RefRole::VideoMotion | RefRole::VideoShot | RefRole::VideoCamera => ph::FILM_SLATE,
    }
}

/// Duration, cuts and action. `with_video`: the spec's reference video decides the cuts (Nodes);
/// Write leaves the video to the Motion page.
pub(super) fn shot_panel(ui: &mut Ui, spec: &mut RequestSpec, with_video: bool) {
    let video = spec.used_video().filter(|_| with_video);
    let video_shots = video.map(|v| v.shots.len()).filter(|n| *n > 0);
    let video_action = video.is_some_and(|v| v.role.gives_action()) && video_shots.is_some();
    let mut durations = lengths::DURATIONS.to_vec();
    if let Some(fits) = video.and_then(|v| v.length_s).map(vid::suggested_duration) {
        durations.push(fits);
        durations.sort_unstable();
        durations.dedup();
    }
    widgets::panel(ui, "write-shot", "Shot", true, |ui| {
        widgets::prop_row(ui, "Duration", |ui| {
            let resp = egui::ComboBox::from_id_salt("write-duration")
                .width(150.0)
                .selected_text(duration_label(spec.duration_s))
                .show_ui(ui, |ui| {
                    for d in durations {
                        ui.selectable_value(&mut spec.duration_s, d, duration_label(d));
                    }
                })
                .response;
            resp.on_hover_text(
                "H3 renders 24 fps on a 17k+5 frame grid, so the clip is a little longer than asked.\n\
                 The prompt uses the real length.",
            );
            let frames = lengths::frames_for_seconds(spec.duration_s as f32);
            ui.label(RichText::new(format!("{frames} frames at 24 fps")).color(Palette::TEXT_DIM));
        });
        widgets::prop_row(ui, "Cuts", |ui| {
            if let Some(shots) = video_shots {
                ui.label(format!("{} as in Video 1", cuts_label(shots as u32 - 1)))
                    .on_hover_text("The reference video's shots decide the cuts (Reference video panel)");
                return;
            }
            let suggested = lengths::suggested_max_cuts(spec.duration_s as f32);
            ui.add(
                egui::DragValue::new(&mut spec.cuts)
                    .range(0..=suggested + 1)
                    .speed(0.05)
                    .custom_formatter(|v, _| cuts_label(v.round().max(0.0) as u32))
                    .custom_parser(parse_cuts),
            )
            .on_hover_text("0 = one continuous take. About one cut per 3 s works best.");
            let text = format!("up to {suggested} for {} s", spec.duration_s);
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        widgets::prop_row(ui, "Action", |ui| {
            ui.add(
                TextEdit::multiline(&mut spec.action)
                    .id_salt("write-action")
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(if video_action {
                        "Optional: Video 1's shots give the action - add what else happens"
                    } else {
                        "What happens: one continuous action per shot works best"
                    }),
            );
        });
    });
}

pub(super) fn look_panel(ui: &mut Ui, spec: &mut RequestSpec) {
    widgets::panel(ui, "write-look", "Look", true, |ui| {
        widgets::prop_row(ui, "Style", |ui| {
            egui::ComboBox::from_id_salt("write-style").width(170.0).selected_text(spec.style.label()).show_ui(
                ui,
                |ui| {
                    for &style in StylePreset::all() {
                        let resp = ui.selectable_value(&mut spec.style, style, style.label());
                        if !style.words().is_empty() {
                            resp.on_hover_text(style.words());
                        }
                    }
                },
            );
            if spec.style == StylePreset::Custom {
                ui.add(
                    TextEdit::singleline(&mut spec.style_custom)
                        .id_salt("write-style-custom")
                        .desired_width(f32::INFINITY)
                        .hint_text("your look: colours, light, grain, lens"),
                );
            } else {
                ui.add(egui::Label::new(RichText::new(spec.style.words()).color(Palette::TEXT_DIM)).truncate());
            }
        });
        widgets::prop_row(ui, "Camera", |ui| {
            egui::ComboBox::from_id_salt("write-camera").width(170.0).selected_text(spec.camera.label()).show_ui(
                ui,
                |ui| {
                    for &camera in CameraPreset::all() {
                        let resp = ui.selectable_value(&mut spec.camera, camera, camera.label());
                        if !camera.words().is_empty() {
                            resp.on_hover_text(camera.words());
                        }
                    }
                },
            );
            match spec.camera {
                CameraPreset::Custom => {
                    ui.add(
                        TextEdit::singleline(&mut spec.camera_custom)
                            .id_salt("write-camera-custom")
                            .desired_width(f32::INFINITY)
                            .hint_text("how the camera moves"),
                    );
                }
                CameraPreset::Auto => {
                    ui.label(RichText::new("Bonsai chooses").color(Palette::TEXT_DIM));
                }
                preset => {
                    ui.add(egui::Label::new(RichText::new(preset.words()).color(Palette::TEXT_DIM)).truncate());
                }
            }
        });
        let rows: [(&str, &mut String, &str, &str); 3] = [
            (
                "Place",
                &mut spec.place,
                "write-place",
                "where it happens, light, time of day (when no picture gives it)",
            ),
            ("Outfit", &mut spec.outfit, "write-outfit", "empty = keep the outfit of the pictures"),
            (
                "Extra people",
                &mut spec.extra_people,
                "write-extra-people",
                "people without a photo, e.g. a young man with short dark hair, blue shirt",
            ),
        ];
        for (label, value, id, hint) in rows {
            widgets::prop_row(ui, label, |ui| {
                ui.add(
                    TextEdit::multiline(value).id_salt(id).desired_rows(1).desired_width(f32::INFINITY).hint_text(hint),
                );
            });
        }
    });
}

pub(super) fn dialogue_panel(ui: &mut Ui, spec: &mut RequestSpec) {
    let title = match spec.dialogue.len() {
        0 => "Dialogue".to_string(),
        n => format!("Dialogue  ·  {n}"),
    };
    widgets::panel(ui, "write-dialogue", &title, true, |ui| {
        let mut remove = None;
        for (i, line) in spec.dialogue.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut line.speaker)
                        .id_salt(("write-dialogue-speaker", i))
                        .desired_width(110.0)
                        .hint_text("she / the man"),
                );
                let width = (ui.available_width() - 30.0).max(80.0);
                ui.add(
                    TextEdit::singleline(&mut line.words)
                        .id_salt(("write-dialogue-words", i))
                        .desired_width(width)
                        .hint_text("the exact words"),
                );
                if widgets::icon_button(ui, icons::TRASH, "Remove this line").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            spec.dialogue.remove(i);
        }
        ui.horizontal(|ui| {
            let add = ui.button(format!("{} Add line", icons::ADD)).on_hover_text("Add a line of dialogue");
            if add.clicked() {
                spec.dialogue.push(DialogueLine::default());
            }
            ui.label(
                RichText::new("Exact words are kept; Bonsai adds the speaker ids and <d> tags")
                    .small()
                    .color(Palette::TEXT_DIM),
            );
        });
    });
}

/// What a LoRA card asked for.
enum LoraAction {
    Save,
    Remove,
}

fn lora_panel(
    ui: &mut Ui,
    spec: &mut RequestSpec,
    saved: &LoraList,
    pending_delete: &mut Option<String>,
    acts: &mut Actions,
) {
    let title = match spec.loras.len() {
        0 => "LoRAs".to_string(),
        n => format!("LoRAs  ·  {n}"),
    };
    widgets::panel(ui, "write-loras", &title, true, |ui| {
        let mut remove = None;
        for (i, l) in spec.loras.iter_mut().enumerate() {
            let saved_one = saved.find(&l.name).filter(|_| !l.name.trim().is_empty());
            match lora_card(ui, i, l, saved_one) {
                Some(LoraAction::Save) => acts.save_lora = Some(i),
                Some(LoraAction::Remove) => remove = Some(i),
                None => {}
            }
            ui.add_space(4.0);
        }
        if let Some(i) = remove {
            spec.loras.remove(i);
        }
        ui.horizontal(|ui| {
            let add = ui.button(format!("{} New LoRA", icons::ADD)).on_hover_text("Add a LoRA and its trigger words");
            if add.clicked() {
                spec.loras.push(Lora::new("", vec![String::new()], ""));
            }
            ui.label(
                RichText::new("Trigger words go into the prompt word for word and are checked")
                    .small()
                    .color(Palette::TEXT_DIM),
            );
        });
        if saved.loras.is_empty() {
            return;
        }
        widgets::section_label(ui, "Saved LoRAs");
        for s in &saved.loras {
            ui.horizontal(|ui| {
                let used = spec.loras.iter().any(|l| l.is_named(&s.name));
                let label = if used { "In use" } else { "Use" };
                let resp = ui.add_enabled(!used, egui::Button::new(label)).on_hover_text("Add it to this request");
                if resp.clicked() {
                    spec.loras.push(s.clone());
                }
                ui.label(RichText::new(s.label()).strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pending_delete.as_deref().is_some_and(|name| s.is_named(name)) {
                        if ui.button(RichText::new("Delete").color(Palette::ERR)).clicked() {
                            acts.delete_lora = Some(s.name.clone());
                            *pending_delete = None;
                        }
                        if ui.button("Keep").clicked() {
                            *pending_delete = None;
                        }
                    } else if widgets::icon_button(ui, icons::TRASH, "Delete this saved LoRA").clicked() {
                        *pending_delete = Some(s.name.clone());
                    }
                    let triggers = trigger_list(s);
                    ui.add(egui::Label::new(RichText::new(&triggers).color(Palette::TEXT_DIM)).truncate())
                        .on_hover_text(triggers);
                });
            });
        }
    });
}

/// One LoRA of the request: name, state badge, Save / Remove, its triggers and its hint.
fn lora_card(ui: &mut Ui, index: usize, l: &mut Lora, saved: Option<&Lora>) -> Option<LoraAction> {
    let mut action = None;
    egui::Frame::new()
        .fill(CARD_FILL)
        .stroke(Stroke::new(1.0_f32, CARD_LINE))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut l.name)
                        .id_salt(("write-lora-name", index))
                        .desired_width(160.0)
                        .hint_text("LoRA name"),
                );
                let (text, color, tip) = lora_state(l, saved);
                widgets::badge(ui, text, color).on_hover_text(tip);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let remove = "Remove it from this request (a saved LoRA stays saved)";
                    if widgets::icon_button(ui, icons::TRASH, remove).clicked() {
                        action = Some(LoraAction::Remove);
                    }
                    let save = "Save it to your LoRAs (also used by bh3 --lora and MCP)";
                    if widgets::icon_button(ui, icons::SAVE, save).clicked() {
                        action = Some(LoraAction::Save);
                    }
                });
            });
            let mut remove_trigger = None;
            for (t, trigger) in l.triggers.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 30.0).max(80.0);
                    ui.add(
                        TextEdit::singleline(trigger)
                            .id_salt(("write-lora-trigger", index, t))
                            .desired_width(width)
                            .hint_text("trigger words, exactly as the LoRA expects them"),
                    );
                    if widgets::icon_button(ui, icons::REMOVE, "Remove this trigger").clicked() {
                        remove_trigger = Some(t);
                    }
                });
            }
            if let Some(t) = remove_trigger {
                l.triggers.remove(t);
            }
            ui.horizontal(|ui| {
                if ui.button(format!("{} Trigger", icons::ADD)).on_hover_text("Add a trigger phrase").clicked() {
                    l.triggers.push(String::new());
                }
                ui.add(
                    TextEdit::singleline(&mut l.hint)
                        .id_salt(("write-lora-hint", index))
                        .desired_width(f32::INFINITY)
                        .hint_text("how to use it, for Bonsai (optional), e.g. tie the movement to her steps"),
                );
            });
        });
    action
}

/// Badge of a LoRA card: saved as it is, changed since it was saved, or only in this request.
fn lora_state(l: &Lora, saved: Option<&Lora>) -> (&'static str, Color32, &'static str) {
    match saved {
        Some(s) if s.clean_triggers() == l.clean_triggers() && s.hint.trim() == l.hint.trim() => {
            ("saved", Palette::OK, "Saved in your LoRAs")
        }
        Some(_) => ("changed", Palette::WARN, "Differs from the saved LoRA: Save updates it"),
        None => ("this request", Palette::TEXT_DIM, "Only in this request: Save keeps it for later"),
    }
}

/// `"a"; "b"` (or a note when there are none).
fn trigger_list(l: &Lora) -> String {
    let triggers: Vec<String> = l.clean_triggers().iter().map(|t| format!("\"{t}\"")).collect();
    if triggers.is_empty() {
        "no trigger words".to_string()
    } else {
        triggers.join("; ")
    }
}

/// Save the form's LoRA `index` to `loras.json` (replacing the saved one with its name). Its name
/// and triggers are tidied in the form too, so the card shows "saved".
fn save_lora(app: &mut AppState, index: usize) {
    let ws = &mut app.write;
    let Some(l) = ws.spec.loras.get_mut(index) else { return };
    let name = l.name.split_whitespace().collect::<Vec<_>>().join(" ");
    let result = if name.is_empty() {
        Err((ToastKind::Warn, "Give the LoRA a name before saving it".to_string()))
    } else if l.clean_triggers().is_empty() {
        Err((ToastKind::Warn, format!("Add the trigger words of \"{name}\" before saving it")))
    } else if let Some(err) = &ws.loras_error {
        Err((ToastKind::Error, format!("Saved LoRAs could not be read ({err}): fix or delete loras.json first")))
    } else {
        *l = Lora { name: name.clone(), triggers: l.clean_triggers(), hint: l.hint.trim().to_string(), ..l.clone() };
        let mut list = ws.saved_loras.clone();
        let replaced = list.upsert(l.clone());
        match list.save() {
            Ok(()) => {
                ws.saved_loras = list;
                let what = if replaced { "Updated" } else { "Saved" };
                Ok(format!("{what} the LoRA \"{name}\""))
            }
            Err(e) => Err((ToastKind::Error, format!("Could not save the LoRA: {e:#}"))),
        }
    };
    match result {
        Ok(text) => app.toast(ToastKind::Info, text),
        Err((kind, text)) => app.toast(kind, text),
    }
}

/// Delete the saved LoRA `name` (requests that use it keep their copy).
fn delete_lora(app: &mut AppState, name: &str) {
    let ws = &mut app.write;
    let mut list = ws.saved_loras.clone();
    let Some(removed) = list.remove(name) else { return };
    match list.save() {
        Ok(()) => {
            ws.saved_loras = list;
            app.toast(ToastKind::Info, format!("Deleted the saved LoRA \"{}\"", removed.label()));
        }
        Err(e) => app.toast(ToastKind::Error, format!("Could not delete the LoRA: {e:#}")),
    }
}

// --- Text tab --------------------------------------------------------------------------------

fn text_tab(ui: &mut Ui, ws: &mut WriteState) {
    let mut rebuild = false;
    egui::Sides::new().height(24.0).show(
        ui,
        |ui| {
            if ws.edited {
                ui.label(
                    RichText::new("Your own wording: this text is sent instead of the form.").color(Palette::WARN),
                );
                let button =
                    ui.button("Rebuild from form").on_hover_text("Drop the edits and build the text from the form");
                rebuild = button.clicked();
            } else {
                ui.label(
                    RichText::new("Built from the form. Edit it to send your own wording.").color(Palette::TEXT_DIM),
                );
            }
        },
        |ui| {
            widgets::copy_button(ui, &ws.text, "Copy");
        },
    );
    if rebuild {
        ws.rebuild_text();
    }
    ui.add_space(4.0);
    let view_h = ui.available_height();
    ScrollArea::vertical().id_salt("write-text-scroll").auto_shrink([false, false]).show(ui, |ui| {
        let rows = rows_for(ui, view_h, &TextStyle::Monospace);
        if widgets::code_view(ui, "write-request-text", &mut ws.text, rows, true).changed() {
            ws.edited = true;
            if ws.text.trim().is_empty() {
                // What is typed now is the user's own request, not an edit of the form's.
                ws.text_from_form = false;
                ws.text_ctx = None;
            }
        }
    });
}

// --- Prompt area -----------------------------------------------------------------------------

fn prompt_area(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig, view: &View, acts: &mut Actions) {
    prompt_header(ui, ws, view, acts);
    egui::Frame::new().inner_margin(Margin { left: 8, right: 2, top: 6, bottom: 6 }).show(ui, |ui| {
        if config.show_reasoning && !ws.reasoning.trim().is_empty() {
            reasoning_section(ui, ws, view.running);
        }
        prompt_editor(ui, ws, config.monospace_prompts, view.running);
    });
}

fn prompt_header(ui: &mut Ui, ws: &WriteState, view: &View, acts: &mut Actions) {
    let has_prompt = !ws.prompt.trim().is_empty();
    let idle = !view.running;
    let words = match &ws.lint {
        Some(report) if idle => report.word_count,
        _ => word_count(&ws.prompt),
    };
    widgets::area_header(ui, "Prompt", |ui| {
        let clear =
            ui.add_enabled_ui(has_prompt && idle, |ui| widgets::icon_button(ui, icons::TRASH, "Clear the prompt"));
        if clear.inner.clicked() {
            acts.clear_prompt = true;
        }
        let save = ui
            .add_enabled(has_prompt && idle, egui::Button::new(format!("{} Save .txt", icons::SAVE)))
            .on_hover_text("Save the prompt as a .txt file for ComfyUI (Ctrl+S)");
        if save.clicked() {
            acts.save_txt = true;
        }
        let copy = ui
            .add_enabled(has_prompt, egui::Button::new(format!("{} Copy", icons::COPY)))
            .on_hover_text("Copy the prompt to the clipboard (Ctrl+Shift+C)");
        if copy.clicked() {
            acts.copy_prompt = true;
        }
        ui.add_space(6.0);
        if let Some(report) = ws.lint.as_ref().filter(|_| idle) {
            let text = format!("score {}", report.score);
            widgets::badge(ui, &text, score_color(report)).on_hover_text(report.summary());
        }
        if has_prompt {
            ui.label(RichText::new(format!("{} words", thousands(words as u64))).color(Palette::TEXT_DIM));
        }
    });
}

fn reasoning_section(ui: &mut Ui, ws: &WriteState, running: bool) {
    let title = format!("Reasoning  ·  {} words", thousands(word_count(&ws.reasoning) as u64));
    egui::CollapsingHeader::new(RichText::new(title).color(Palette::TEXT_DIM))
        .id_salt("write-reasoning")
        .default_open(true)
        .show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("write-reasoning-scroll")
                .max_height(150.0)
                .auto_shrink([false, true])
                .stick_to_bottom(running)
                .show(ui, |ui| {
                    ui.label(RichText::new(&ws.reasoning).size(12.5).color(Palette::TEXT_DIM));
                });
            widgets::copy_button(ui, &ws.reasoning, "Copy reasoning");
        });
    ui.add_space(4.0);
}

/// The prompt: streams read-only while a job runs, editable (and re-checked on edit) otherwise.
fn prompt_editor(ui: &mut Ui, ws: &mut WriteState, monospace: bool, running: bool) {
    let id = egui::Id::new((PROMPT_EDITOR, ws.motion));
    // Pasting (or typing) over the whole prompt puts in another prompt, as an empty editor does.
    let was_empty = ws.prompt.trim().is_empty();
    let replacing = !running
        && !was_empty
        && ui.memory(|m| m.has_focus(id))
        && ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Paste(_) | egui::Event::Text(_))))
        && TextEdit::load_state(ui.ctx(), id)
            .and_then(|s| s.cursor.char_range())
            .is_some_and(|r| selects_all(r.primary.index, r.secondary.index, &ws.prompt));
    let jump = ws.jump_to_line.take().and_then(|line| line_char_range(&ws.prompt, line));
    if let Some((start, end)) = jump {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(start),
            egui::text::CCursor::new(end),
        )));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
    let style = if monospace { TextStyle::Monospace } else { TextStyle::Body };
    let view_h = ui.available_height();
    ScrollArea::vertical().id_salt("write-prompt-scroll").auto_shrink([false, false]).stick_to_bottom(running).show(
        ui,
        |ui| {
            let rows = rows_for(ui, view_h, &style);
            let hint = if running {
                "Waiting for Bonsai..."
            } else {
                "The prompt appears here. You can also paste an H3 prompt, even a cut-off one, to check and fix it."
            };
            // Section names in the accent colour, `<Subject N>` / `[Shot N]` tags in blue.
            let font = ui.style().text_styles.get(&style).cloned().unwrap_or_default();
            let accent = theme::accent(ui.ctx());
            let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
                let mut job = widgets::prompt_layout(text, font.clone(), accent);
                job.wrap.max_width = wrap_width;
                ui.fonts(|f| f.layout_job(job))
            };
            let output = TextEdit::multiline(&mut ws.prompt)
                .id(id)
                .font(style.clone())
                .layouter(&mut layouter)
                .desired_rows(rows)
                .desired_width(f32::INFINITY)
                .lock_focus(true)
                .interactive(!running)
                .background_color(Palette::INPUT)
                .hint_text(hint)
                .show(ui);
            if output.response.changed() {
                if replacing || was_empty || ws.prompt.trim().is_empty() {
                    ws.forget_prompt_source();
                }
                // Hand edits and a pasted prompt are saved nowhere: a new answer over them offers Undo.
                ws.prompt_edited = !ws.prompt.trim().is_empty();
                ws.relint();
            }
            if let Some((start, _)) = jump {
                let cursor = output.galley.pos_from_ccursor(egui::text::CCursor::new(start));
                ui.scroll_to_rect(cursor.translate(output.galley_pos.to_vec2()), Some(Align::Center));
            }
        },
    );
}

// ---------------------------------------------------------------------------------------------
// Right N-panel
// ---------------------------------------------------------------------------------------------

struct RightPanel<'a> {
    ws: &'a mut WriteState,
    config: &'a mut AppConfig,
    status: &'a StatusSnapshot,
    library: &'a Library,
    view: &'a View,
    acts: &'a mut Actions,
}

impl RightPanel<'_> {
    fn show(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().id_salt("write-right-scroll").auto_shrink([false, false]).show(ui, |ui| {
            self.bonsai(ui);
            if !self.ws.motion {
                self.generation(ui);
            }
            self.check(ui);
            if self.ws.motion {
                self.forms(ui);
            }
            self.fix(ui);
            if !self.ws.motion {
                self.checklist(ui);
                self.last_run(ui);
            }
        });
    }

    fn bonsai(&mut self, ui: &mut Ui) {
        let status = self.status;
        let acts = &mut *self.acts;
        let config = &mut *self.config;
        widgets::panel(ui, "write-bonsai", "Bonsai", true, |ui| {
            let state = &status.state;
            egui::Sides::new().show(
                ui,
                |ui| {
                    widgets::status_dot(ui, state_color(state), &state_text(state));
                },
                |ui| match state {
                    ServerState::Stopped | ServerState::Failed(_) => {
                        let start =
                            ui.add_enabled(status.install_ok, egui::Button::new(format!("{} Start", icons::PLAY)));
                        if start
                            .on_hover_text("Start Bonsai now (~7.7 GB of VRAM: close ComfyUI first)")
                            .on_disabled_hover_text("Choose the Bonsai folder first (Bonsai workspace)")
                            .clicked()
                        {
                            acts.start_server = true;
                        }
                    }
                    ServerState::Stopping => {
                        ui.add_enabled(false, egui::Button::new(format!("{} Stop", icons::STOP)));
                    }
                    _ => {
                        let stop = ui
                            .button(format!("{} Stop", icons::STOP))
                            .on_hover_text("Stop Bonsai and free the GPU for ComfyUI (cancels running jobs)");
                        if stop.clicked() {
                            acts.stop_server = true;
                        }
                    }
                },
            );
            if let ServerState::Failed(message) = state {
                ui.label(RichText::new(message).small().color(Palette::ERR));
            }
            let (model, model_tip) = model_text(status);
            widgets::prop_row(ui, "Model", |ui| {
                ui.add(egui::Label::new(model).truncate()).on_hover_text(model_tip);
            });
            if let Some(gpu) = &status.gpu {
                widgets::prop_row(ui, "VRAM", |ui| {
                    let text = format!("{} / {}", widgets::fmt_mb(gpu.mem_used_mb), widgets::fmt_mb(gpu.mem_total_mb));
                    ui.label(text).on_hover_text(gpu.name.as_str());
                });
            }
            if let Some(secs) = status.auto_stop_in_secs {
                widgets::prop_row(ui, "Auto-stop", |ui| {
                    ui.label(RichText::new(format!("in {}", widgets::fmt_secs(secs))).color(Palette::TEXT_DIM))
                        .on_hover_text("Bonsai stops after the idle minutes set in the Bonsai workspace");
                });
            }
            ui.add_space(2.0);
            let mut auto = config.auto_start;
            let resp = ui
                .checkbox(&mut auto, "Start automatically when needed")
                .on_hover_text("Start Bonsai when a prompt is requested (it needs ~7.7 GB of VRAM)");
            if resp.changed() {
                config.auto_start = auto;
                acts.save_config = true;
            }
        });
    }

    fn generation(&mut self, ui: &mut Ui) {
        let params = &mut self.config.writer_params;
        let dirty = &mut self.ws.config_dirty;
        widgets::panel(ui, "write-generation", "Generation", true, |ui| {
            ui.label(RichText::new("Thinking").color(Palette::TEXT_DIM));
            let options = ThinkingMode::all().map(|m| (m, m.label()));
            if widgets::enum_buttons(ui, &mut params.thinking, &options) {
                *dirty = true;
            }
            let hint_color = if params.thinking == ThinkingMode::Off { Palette::TEXT_DIM } else { Palette::WARN };
            ui.label(RichText::new(params.thinking.hint()).small().color(hint_color));
            ui.add_space(4.0);
            widgets::prop_row(ui, "Temperature", |ui| {
                ui.spacing_mut().slider_width = (ui.available_width() - 54.0).max(60.0);
                let slider = egui::Slider::new(&mut params.temperature, 0.0..=1.5).step_by(0.05).fixed_decimals(2);
                if ui.add(slider).on_hover_text("0.4 is the tested value for prompt writing").changed() {
                    *dirty = true;
                }
            });
            widgets::prop_row(ui, "Max tokens", |ui| {
                let field = egui::DragValue::new(&mut params.max_tokens).range(64..=16_384).speed(16);
                let resp = ui
                    .add_sized([ui.available_width(), 20.0], field)
                    .on_hover_text("Most new tokens (reasoning + answer). A prompt needs ~600-900.");
                if resp.changed() {
                    *dirty = true;
                }
            });
            egui::CollapsingHeader::new("Advanced").id_salt("write-generation-advanced").default_open(false).show(
                ui,
                |ui| {
                    widgets::prop_row(ui, "Top-p", |ui| {
                        let field =
                            egui::DragValue::new(&mut params.top_p).range(0.0..=1.0).speed(0.01).fixed_decimals(2);
                        if ui.add_sized([ui.available_width(), 20.0], field).changed() {
                            *dirty = true;
                        }
                    });
                    widgets::prop_row(ui, "Top-k", |ui| {
                        let field = egui::DragValue::new(&mut params.top_k).range(0..=200).speed(0.2);
                        if ui.add_sized([ui.available_width(), 20.0], field).changed() {
                            *dirty = true;
                        }
                    });
                    widgets::prop_row(ui, "Min-p", |ui| {
                        let field =
                            egui::DragValue::new(&mut params.min_p).range(0.0..=1.0).speed(0.005).fixed_decimals(2);
                        if ui.add_sized([ui.available_width(), 20.0], field).changed() {
                            *dirty = true;
                        }
                    });
                    widgets::prop_row(ui, "Seed", |ui| {
                        let mut fixed = params.seed.is_some();
                        if ui
                            .checkbox(&mut fixed, "Fixed")
                            .on_hover_text("The same seed gives the same answer")
                            .changed()
                        {
                            params.seed = fixed.then_some(params.seed.unwrap_or(42));
                            *dirty = true;
                        }
                        match params.seed.as_mut() {
                            Some(seed) => {
                                let field = egui::DragValue::new(seed).range(0..=i64::from(u32::MAX)).speed(1.0);
                                if ui.add_sized([ui.available_width(), 20.0], field).changed() {
                                    *dirty = true;
                                }
                            }
                            None => {
                                ui.label(RichText::new("random").color(Palette::TEXT_DIM));
                            }
                        }
                    });
                    ui.add_space(2.0);
                    let tested = GenParams::prompt_writer();
                    let is_tested = params.thinking == tested.thinking
                        && params.temperature == tested.temperature
                        && params.top_p == tested.top_p
                        && params.top_k == tested.top_k
                        && params.min_p == tested.min_p
                        && params.max_tokens == tested.max_tokens
                        && params.seed == tested.seed;
                    let reset = ui
                        .add_enabled(!is_tested, egui::Button::new("Reset to tested defaults"))
                        .on_hover_text("Thinking off, temperature 0.4, top-p 0.95, top-k 20, min-p 0.05, 1500 tokens");
                    if reset.clicked() {
                        *params = GenParams { stream: params.stream, ..tested };
                        *dirty = true;
                    }
                },
            );
        });
    }

    fn check(&mut self, ui: &mut Ui) {
        let ws = &mut *self.ws;
        let acts = &mut *self.acts;
        let running = self.view.running;
        widgets::panel(ui, "write-check", "Check", true, |ui| {
            let Some(report) = ws.lint.as_ref().filter(|_| !running) else {
                let text = if running {
                    "The prompt is checked when Bonsai has finished."
                } else {
                    "No prompt yet. Write one, or paste a prompt into the Prompt area to check and fix it."
                };
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
                return;
            };
            let color = score_color(report);
            ui.horizontal(|ui| {
                widgets::score_ring(ui, report.score, color, 48.0).on_hover_text(report.summary());
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(2.0);
                    let verdict = if report.errors() > 0 {
                        "Fix the errors before rendering"
                    } else if report.warnings() > 0 {
                        "Usable - check the warnings"
                    } else {
                        "Ready for ComfyUI"
                    };
                    ui.label(RichText::new(verdict).font(theme::semibold(13.5)).color(color));
                    ui.horizontal(|ui| {
                        let errors = report.errors();
                        let warnings = report.warnings();
                        let infos = report.issues.len() - errors - warnings;
                        let faint = Palette::TEXT_FAINT;
                        let error_color = if errors > 0 { Palette::ERR } else { faint };
                        widgets::badge(ui, &plural(errors, "error", "errors"), error_color);
                        let warning_color = if warnings > 0 { Palette::WARN } else { faint };
                        widgets::badge(ui, &plural(warnings, "warning", "warnings"), warning_color);
                        if infos > 0 {
                            widgets::badge(ui, &plural(infos, "hint", "hints"), Palette::INFO);
                        }
                    });
                });
            });
            let ctx = ws.prompt_context();
            ui.label(RichText::new(context_line(&ctx)).small().color(Palette::TEXT_DIM))
                .on_hover_text("What the prompt is checked against");
            ui.add_space(2.0);
            widgets::thin_separator(ui);
            ui.add_space(2.0);
            if report.issues.is_empty() {
                icon_line(ui, icons::CHECK, Palette::OK, "No problems found.");
            }
            let mut issues: Vec<&LintIssue> = report.issues.iter().collect();
            issues.sort_by_key(|i| (i.severity, i.line.unwrap_or(usize::MAX)));
            let mut jump = None;
            for (i, issue) in issues.into_iter().enumerate() {
                if issue_row(ui, i, issue) {
                    jump = issue.line;
                }
            }
            if jump.is_some() {
                ws.jump_to_line = jump;
            }
            if let Some(fix) = writer::fix_from_report(report) {
                ui.add_space(4.0);
                let button = egui::Button::new(format!("{} Fix from check", icons::FIX));
                let resp = ui.add(button).on_hover_text(
                    "Fix the errors and warnings in the Fix workspace: the prompt becomes v1 there and the fix \
                     makes v2 (a cut-off prompt is written again whole)",
                );
                if resp.clicked() {
                    acts.open_fix = Some(Some(fix));
                }
            }
        });
    }

    /// The prompt's other forms: without the video, one single take per cut, and the set saved.
    fn forms(&mut self, ui: &mut Ui) {
        let ws = &mut *self.ws;
        let acts = &mut *self.acts;
        let parts = variants::parts(&ws.prompt).filter(|_| !self.view.running);
        let title = match &parts {
            Some(p) => format!("Prompt forms  ·  {} shots", p.shots.len()),
            None => "Prompt forms".to_string(),
        };
        widgets::panel(ui, "motion-forms", &title, true, |ui| {
            let Some(parts) = parts else {
                let text = "Once the prompt is written it also comes without the video and as one clip per cut.";
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                return;
            };
            let ctx = ws.prompt_context();
            let with_video = variants::uses_video(&ws.prompt);
            let about = if with_video {
                "The prompt above uses the video (motion transfer). The same shots also come:"
            } else {
                "The prompt above uses no video. Its shots also come as one clip each:"
            };
            ui.label(RichText::new(about).small().color(Palette::TEXT_DIM));
            ui.add_space(2.0);
            if with_video {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Without the video").strong());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let text = variants::without_video(&ws.prompt).unwrap_or_default();
                        let fctx = LintContext { video: None, ..ctx.clone() };
                        form_buttons(ui, "The prompt without the video", text, &fctx, ws, acts);
                    });
                });
                ui.label(
                    RichText::new("Picture-only r2v, same duration: the moves in order; cuts can land a little late.")
                        .small()
                        .color(Palette::TEXT_FAINT),
                );
                ui.add_space(4.0);
            }
            let clip_s = ws.forms.clip_seconds();
            ui.horizontal(|ui| {
                ui.label(RichText::new("One clip per cut").strong());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut chosen = clip_s;
                    egui::ComboBox::from_id_salt("motion-clip-s")
                        .width(64.0)
                        .selected_text(format!("{chosen} s"))
                        .show_ui(ui, |ui| {
                            for s in 3..=8 {
                                ui.selectable_value(&mut chosen, s, format!("{s} s"));
                            }
                        })
                        .response
                        .on_hover_text("The length of every clip (5 s fits a move and a hold)");
                    ws.forms.clip_s = chosen;
                    ui.label(RichText::new("each").small().color(Palette::TEXT_DIM));
                });
            });
            let clips = variants::single_takes(&ws.prompt, clip_s, &ctx.lora_triggers).unwrap_or_default();
            let cctx = LintContext { video: None, duration_s: Some(clip_s as f32), ..ctx.clone() };
            for (i, clip) in clips.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    let start = parts.shots.get(i).map_or(0.0, |s| s.start_s);
                    ui.label(format!("Cut {}", i + 1));
                    let from = format!("from {}", lengths::shot_timestamp(start));
                    ui.label(RichText::new(from).small().color(Palette::TEXT_FAINT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        form_buttons(ui, &format!("Cut {} ({clip_s} s)", i + 1), clip, &cctx, ws, acts);
                    });
                });
            }
            ui.label(
                RichText::new(
                    "Each a single take: the move once at natural speed, then a still hold. Render them with the \
                     same settings and join them in order.",
                )
                .small()
                .color(Palette::TEXT_FAINT),
            );
            ui.add_space(4.0);
            let save = egui::Button::new(format!("{} Save prompt set...", icons::SAVE)).min_size(egui::vec2(0.0, 26.0));
            let tip = "Write the prompt with the video, without it and one clip per cut into a new folder, with a \
                       README that says how to render each";
            if ui.add(save).on_hover_text(tip).clicked() {
                acts.save_set = true;
            }
        });
    }

    fn fix(&mut self, ui: &mut Ui) {
        let has_prompt = !self.ws.prompt.trim().is_empty();
        let running = self.view.running;
        let acts = &mut *self.acts;
        widgets::panel(ui, "write-fix", "Fix", true, |ui| {
            ui.label(
                RichText::new(
                    "Fixes have their own workspace: every fix becomes a version you can compare, fix further \
                     or go back to.",
                )
                .color(Palette::TEXT_DIM),
            );
            ui.add_space(4.0);
            let button = egui::Button::new(format!("{} Fix this prompt", icons::FIX)).min_size(egui::vec2(0.0, 26.0));
            let why = if running { "Wait until Bonsai has finished" } else { "Write or paste a prompt first" };
            let resp = ui
                .add_enabled(has_prompt && !running, button)
                .on_hover_text("Open the prompt in the Fix workspace as v1")
                .on_disabled_hover_text(why);
            if resp.clicked() {
                acts.open_fix = Some(None);
            }
        });
    }

    fn checklist(&mut self, ui: &mut Ui) {
        let ws = &mut *self.ws;
        let mode = ws.spec.mode;
        let items: Vec<(String, String)> = self
            .library
            .checklist_items()
            .into_iter()
            .filter(|(section, _)| section_mode(section).is_none_or(|m| m == mode))
            .collect();
        let done = items.iter().filter(|(s, i)| ws.ticks.contains(&tick_key(s, i))).count();
        let title = format!("Checklist  ·  {done}/{}", items.len());
        widgets::panel(ui, "write-checklist", &title, false, |ui| {
            if items.is_empty() {
                ui.label(RichText::new("The checklist in the Library is empty.").color(Palette::TEXT_DIM));
            }
            let mut section: Option<&str> = None;
            for (sec, item) in &items {
                if section != Some(sec.as_str()) {
                    if section.is_some() {
                        ui.add_space(4.0);
                    }
                    widgets::section_label(ui, &section_title(sec));
                    section = Some(sec.as_str());
                }
                let key = tick_key(sec, item);
                let mut ticked = ws.ticks.contains(&key);
                if ui.checkbox(&mut ticked, item.as_str()).changed() {
                    if ticked {
                        ws.ticks.insert(key);
                    } else {
                        ws.ticks.remove(&key);
                    }
                }
            }
            ui.add_space(4.0);
            let clear = ui
                .add_enabled(done > 0, egui::Button::new("Clear"))
                .on_hover_text("Untick everything (for the next prompt)");
            if clear.clicked() {
                ws.ticks.clear();
            }
        });
    }

    fn last_run(&mut self, ui: &mut Ui) {
        let ws = &*self.ws;
        let acts = &mut *self.acts;
        widgets::panel(ui, "write-last-run", "Last run", true, |ui| {
            let Some(run) = &ws.last_run else {
                ui.label(RichText::new("Nothing written yet.").color(Palette::TEXT_DIM));
                return;
            };
            match &run.source {
                RunSource::Opened(date) => {
                    ui.label(RichText::new(format!("Opened from History · {date}")).small().color(Palette::TEXT_DIM));
                }
                RunSource::Fixed => {
                    ui.label(RichText::new("Follow-up fix").small().color(Palette::TEXT_DIM));
                }
                RunSource::Written => {}
            }
            match &run.timings {
                Some(t) => {
                    widgets::prop_row(ui, "Prompt", |ui| {
                        ui.label(format!("{} new", thousands(u64::from(t.prompt_n))));
                        ui.label(
                            RichText::new(format!("· {} cached", thousands(u64::from(t.cache_n))))
                                .color(Palette::TEXT_DIM),
                        )
                        .on_hover_text("Tokens llama-server reused from its cache (same system prompt)");
                    });
                    widgets::prop_row(ui, "Generated", |ui| {
                        ui.label(format!("{} tokens", thousands(u64::from(t.predicted_n))));
                    });
                    widgets::prop_row(ui, "Speed", |ui| {
                        ui.label(format!("{:.1} tok/s", t.predicted_per_second));
                        ui.label(
                            RichText::new(format!("· prompt {:.0}/s", t.prompt_per_second)).color(Palette::TEXT_DIM),
                        )
                        .on_hover_text("Generation speed · prompt processing speed (tokens per second)");
                    });
                }
                None => {
                    ui.label(RichText::new("No token numbers for this run.").color(Palette::TEXT_DIM));
                }
            }
            if let Some(ms) = run.elapsed_ms {
                widgets::prop_row(ui, "Time", |ui| {
                    ui.label(format!("{:.1} s", ms as f64 / 1000.0));
                });
            }
            if !run.finish_reason.is_empty() {
                widgets::prop_row(ui, "Finish", |ui| {
                    if run.finish_reason == "length" {
                        ui.label(RichText::new("length").color(Palette::WARN))
                            .on_hover_text(format!("Bonsai hit the {} token limit: raise Max tokens", run.max_tokens));
                    } else {
                        ui.label(run.finish_reason.as_str());
                    }
                });
            }
            widgets::prop_row(ui, "History", |ui| match &run.history_id {
                Some(id) => {
                    // The button stays at the right edge; a long id is cut (full id in the tooltip).
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Open").on_hover_text("Show it in the History workspace").clicked() {
                            acts.open = Some(Workspace::History);
                        }
                        let label = RichText::new(id).monospace().size(11.0).color(Palette::TEXT_DIM);
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            ui.add(egui::Label::new(label).truncate()).on_hover_text(id.as_str());
                        });
                    });
                }
                None => {
                    ui.label(RichText::new("not saved").color(Palette::TEXT_DIM))
                        .on_hover_text("Saving history is off in Settings, or the answer was empty");
                }
            });
        });
    }
}

/// One lint issue: severity icon, message, `code · line N`. Returns true when clicked.
pub(super) fn issue_row(ui: &mut Ui, index: usize, issue: &LintIssue) -> bool {
    let color = widgets::severity_color(issue.severity);
    let background = ui.painter().add(egui::Shape::Noop);
    let inner = ui.horizontal_top(|ui| {
        ui.label(RichText::new(severity_icon(issue.severity)).color(color));
        ui.vertical(|ui| {
            ui.label(RichText::new(&issue.message).color(Palette::TEXT));
            let meta = match issue.line {
                Some(line) => format!("{} · line {line}", issue.code),
                None => issue.code.clone(),
            };
            ui.label(RichText::new(meta).small().color(Palette::TEXT_FAINT));
        });
    });
    let rect = inner.response.rect.expand2(egui::vec2(3.0, 1.0));
    let Some(line) = issue.line else {
        ui.add_space(2.0);
        return false;
    };
    let resp = ui.interact(rect, ui.id().with(("write-issue", index)), Sense::click());
    if resp.hovered() {
        ui.painter().set(background, egui::Shape::rect_filled(rect, CornerRadius::same(3), ROW_HOVER));
    }
    let clicked = resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!("Select line {line} in the prompt"))
        .clicked();
    ui.add_space(2.0);
    clicked
}

// ---------------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------------

/// Icon + wrapped text in one colour.
pub(super) fn icon_line(ui: &mut Ui, icon: &str, color: Color32, text: &str) {
    ui.horizontal_top(|ui| {
        ui.label(RichText::new(icon).color(color));
        ui.vertical(|ui| ui.label(RichText::new(text).color(color)));
    });
}

fn severity_icon(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => icons::CLOSE,
        Severity::Warning => icons::WARN,
        Severity::Info => icons::INFO,
    }
}

pub(super) fn score_color(report: &LintReport) -> Color32 {
    if report.errors() > 0 {
        Palette::ERR
    } else if report.score >= 90 {
        Palette::OK
    } else {
        Palette::WARN
    }
}

fn state_color(state: &ServerState) -> Color32 {
    match state {
        ServerState::Ready => Palette::OK,
        ServerState::Starting | ServerState::Loading | ServerState::Stopping => Palette::WARN,
        ServerState::Failed(_) => Palette::ERR,
        ServerState::Stopped => Palette::TEXT_FAINT,
    }
}

/// Short state label (the failure message is shown under it).
fn state_text(state: &ServerState) -> String {
    match state {
        ServerState::Failed(_) => "Failed".to_string(),
        other => other.label(),
    }
}

/// Loaded model (when Ready), else the model the launcher would load. Returns (text, tooltip).
fn model_text(status: &StatusSnapshot) -> (RichText, String) {
    if let Some(props) = &status.props {
        let tip = if props.model_ftype.is_empty() {
            props.model_path.clone()
        } else {
            format!("{}\n{}", props.model_path, props.model_ftype)
        };
        return (RichText::new(&props.model_name), tip);
    }
    match status.install.as_ref().and_then(|i| i.primary_model()) {
        Some(path) => {
            (RichText::new(file_name(path)).color(Palette::TEXT_DIM), format!("{}\n(not loaded)", path.display()))
        }
        None => (RichText::new("-").color(Palette::TEXT_DIM), "No model found".to_string()),
    }
}

/// `Ref N` (r2v) / `Picture N` (f2v).
fn ref_name(mode: Mode, index: usize) -> String {
    match mode {
        Mode::R2v => format!("Ref {}", index + 1),
        Mode::F2v => format!("Picture {}", index + 1),
    }
}

/// Placeholder of a reference description.
fn role_hint(mode: Mode, index: usize, role: RefRole) -> &'static str {
    if mode == Mode::F2v {
        return if index == 0 {
            "What the first frame shows exactly: who, clothes, pose, place, light, framing"
        } else {
            "What the last frame shows: pose, place, light, framing"
        };
    }
    match role {
        RefRole::Person => "The person: age, hair, face, figure, clothes",
        RefRole::SamePerson => "Which view of the same person: full body / side view, outfit",
        RefRole::Face => "The face to keep: age, eyes, lips, skin, makeup, expression",
        RefRole::Hair => "The hairstyle: colour, length, style",
        RefRole::Body => "The build: body type, proportions",
        RefRole::Pose => "The pose: body position, arms, legs, head, gaze",
        RefRole::Place => "The place: empty, its key features, light, time of day",
        RefRole::PersonAndPlace => "Who (look, clothes) and the place they are in",
        RefRole::Outfit => "The outfit or clothing item to put on someone",
        RefRole::Prop => "The object",
        RefRole::Style => "The look to copy: colours, light, grain",
        RefRole::FirstFrame => "What the first frame shows exactly: who, pose, where, framing",
        RefRole::LastFrame => "What the last frame shows",
        RefRole::Keyframe => "What this later shot shows",
        RefRole::Storyboard => "The shots and their framing",
        RefRole::VideoMotion | RefRole::VideoShot | RefRole::VideoCamera => "A shot of the reference video",
    }
}

/// `6 s → 6.58 s`.
fn duration_label(seconds: u32) -> String {
    format!("{seconds} s  →  {} s", lengths::format_real(seconds as f32))
}

fn cuts_label(cuts: u32) -> String {
    match cuts {
        0 => "one take".to_string(),
        1 => "1 cut".to_string(),
        n => format!("{n} cuts"),
    }
}

/// Typed cuts: a number, or "one take".
fn parse_cuts(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    if text.starts_with("one") || text.starts_with("no") {
        return Some(0.0);
    }
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<f64>().ok()
}

/// `r2v · 6 s (6.58 s) · 2 refs`.
pub(super) fn context_line(ctx: &LintContext) -> String {
    let mut parts = vec![ctx.mode.as_str().to_string()];
    if let Some(d) = ctx.duration_s.filter(|d| d.is_finite() && *d > 0.0) {
        let asked = if d.fract() == 0.0 { format!("{d:.0}") } else { format!("{d:.1}") };
        parts.push(format!("{asked} s ({} s)", lengths::format_real(d)));
    }
    match ctx.mode {
        Mode::R2v => {
            if let Some(n) = ctx.ref_count {
                parts.push(plural(n, "ref", "refs"));
            }
            if ctx.first_frame_pinned == Some(true) {
                parts.push("first-frame pin".to_string());
            }
        }
        Mode::F2v => match ctx.has_last_frame {
            Some(true) => parts.push("first + last frame".to_string()),
            Some(false) => parts.push("first frame only".to_string()),
            None => {}
        },
    }
    if !ctx.lora_triggers.is_empty() {
        parts.push(plural(ctx.lora_triggers.len(), "LoRA trigger", "LoRA triggers"));
    }
    parts.join(" · ")
}

/// Mode of a checklist section (`r2v prompt (...)` / `f2v prompt (...)`), `None` for shared ones.
fn section_mode(section: &str) -> Option<Mode> {
    let lower = section.trim().to_ascii_lowercase();
    if lower.starts_with("r2v") {
        Some(Mode::R2v)
    } else if lower.starts_with("f2v") {
        Some(Mode::F2v)
    } else {
        None
    }
}

/// Section name without the long `(workflow: ...)` part.
fn section_title(section: &str) -> String {
    let short = match section.find(" (") {
        Some(i) if i > 0 => &section[..i],
        _ => section,
    };
    if short.trim().is_empty() {
        "Checks".to_string()
    } else {
        short.trim().to_string()
    }
}

fn tick_key(section: &str, item: &str) -> String {
    format!("{section}\n{item}")
}

/// Char range of a 1-based line (for the editor cursor).
fn line_char_range(text: &str, line: usize) -> Option<(usize, usize)> {
    let mut start = 0;
    for (i, row) in text.split('\n').enumerate() {
        let len = row.chars().count();
        if i + 1 == line {
            return Some((start, start + len));
        }
        start += len + 1;
    }
    None
}

/// The selection between char offsets `a` and `b` (either order) covers all of `text`.
fn selects_all(a: usize, b: usize, text: &str) -> bool {
    a.min(b) == 0 && a.max(b) >= text.chars().count()
}

/// Text rows that fill `height` in the given style (at least 3).
fn rows_for(ui: &Ui, height: f32, style: &TextStyle) -> usize {
    let row = ui.text_style_height(style).max(1.0);
    (((height - 8.0) / row).floor() as usize).max(3)
}

fn word_count(text: &str) -> usize {
    text.split_whitespace().count()
}

/// `1 ref` / `2 refs`.
pub(super) fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// `3354` -> `3,354`.
pub(super) fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn capitalize(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shared_draft_with_a_video_is_split_once() {
        let dir = std::env::temp_dir().join(format!("bh3-split-draft-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut spec = default_spec(Mode::R2v, 11);
        spec.action = "she waves".into();
        spec.video = Some(bh3::video::RefVideo { path: Some("dance.mp4".into()), ..Default::default() });
        let sent = SentRequest {
            mode: Mode::R2v,
            text: "request".into(),
            spec: Some(spec.clone()),
            form_text: true,
            lint_ctx: LintContext::default(),
            fixes: Vec::new(),
        };
        let shared = Draft { spec, prompt: "motion prompt".into(), last_sent: Some(sent), ..Draft::default() };
        std::fs::write(dir.join(DRAFT_FILE), serde_json::to_string(&shared).unwrap()).unwrap();
        split_shared_draft(&dir);
        let write = read_draft(&dir.join(DRAFT_FILE)).unwrap();
        let motion = read_draft(&dir.join(MOTION_DRAFT_FILE)).unwrap();
        // Motion keeps all of it; Write keeps its form without the video and the video's prompt.
        assert_eq!(motion.prompt, "motion prompt");
        assert!(motion.spec.video.is_some());
        assert!(write.spec.video.is_none() && write.prompt.is_empty() && write.last_sent.is_none());
        assert_eq!(write.spec.action, "she waves");
        // Once: a later Write draft with a video (an old one) is left alone.
        std::fs::write(dir.join(DRAFT_FILE), serde_json::to_string(&shared).unwrap()).unwrap();
        split_shared_draft(&dir);
        assert!(read_draft(&dir.join(DRAFT_FILE)).unwrap().spec.video.is_some());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn line_ranges_count_chars() {
        let text = "a\nbé c\n\nd";
        assert_eq!(line_char_range(text, 1), Some((0, 1)));
        assert_eq!(line_char_range(text, 2), Some((2, 6)));
        assert_eq!(line_char_range(text, 4), Some((8, 9)));
        assert_eq!(line_char_range(text, 5), None);
    }

    #[test]
    fn mode_switch_keeps_r2v_roles() {
        let mut ws = WriteState { spec: default_spec(Mode::R2v, 6), ..WriteState::default() };
        ws.spec.refs.push(RefImage { role: RefRole::Place, ..RefImage::default() });
        ws.set_mode(Mode::F2v);
        assert_eq!(ws.spec.refs[0].role, RefRole::FirstFrame);
        assert_eq!(ws.spec.refs[1].role, RefRole::LastFrame);
        ws.set_mode(Mode::R2v);
        assert_eq!(ws.spec.refs[0].role, RefRole::Person);
        assert_eq!(ws.spec.refs[1].role, RefRole::Place);
        assert!(!ws.spec.first_frame_pinned);
    }

    #[test]
    fn f2v_entry_switched_to_r2v_pins_the_first_frame() {
        let mut ws = WriteState { spec: default_spec(Mode::F2v, 6), ..WriteState::default() };
        ws.spec.refs.push(RefImage { role: RefRole::LastFrame, ..RefImage::default() });
        ws.set_mode(Mode::R2v);
        assert_eq!(ws.spec.refs[0].role, RefRole::FirstFrame);
        assert_eq!(ws.spec.refs[1].role, RefRole::Keyframe);
        assert!(ws.spec.first_frame_pinned);
    }

    #[test]
    fn numbers_and_context() {
        assert_eq!(thousands(3354), "3,354");
        assert_eq!(thousands(12), "12");
        assert_eq!(thousands(1_234_567), "1,234,567");
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() };
        assert_eq!(context_line(&ctx), "r2v · 6 s (6.58 s) · 2 refs");
        assert_eq!(parse_cuts("one take"), Some(0.0));
        assert_eq!(parse_cuts("2 cuts"), Some(2.0));
    }

    #[test]
    fn loaded_entry_keeps_form_text_and_fix_chain() {
        let spec = RequestSpec { action: "she waves".into(), ..RequestSpec::default() };
        let mut entry =
            HistoryEntry::new(Mode::R2v, "Ref 1: x.\n\nFollow-up fix: Make it longer.", "subject_definitions:\n");
        entry.spec = Some(spec.clone());
        let mut ws = WriteState::default();
        ws.load_entry(&entry);
        assert_eq!(ws.text, "Ref 1: x.");
        assert!(!ws.edited);
        assert_eq!(ws.tab, RequestTab::Builder);
        assert_eq!(ws.parent_id.as_deref(), Some(entry.id.as_str()));
        assert_eq!(ws.last_sent.as_ref().map(|s| s.text.as_str()), Some("Ref 1: x."));
        assert!(ws.lint.is_some());
        ws.sync_text();
        assert_eq!(ws.text, spec.build_text());

        let plain = HistoryEntry::new(Mode::F2v, "Picture 1: a man.", "");
        ws.load_entry(&plain);
        assert!(ws.edited);
        assert_eq!(ws.tab, RequestTab::Text);
        assert_eq!(ws.spec.mode, Mode::F2v);
        assert!(ws.lint.is_none());
    }

    #[test]
    fn demo_prompt_lints_clean_for_its_form() {
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() };
        let report = lint::lint(DEMO_PROMPT, &ctx);
        assert_eq!(report.errors(), 0, "{:?}", report.issues);
    }

    /// A workspace with the default r2v form (6 s, 1 ref) and its text, as after `init`.
    fn fresh() -> WriteState {
        let mut ws = WriteState { spec: default_spec(Mode::R2v, 6), initialized: true, ..WriteState::default() };
        ws.sync_text();
        ws
    }

    #[test]
    fn pictures_are_described_without_overwriting_typed_text() {
        let pic = PathBuf::from("cafe.png");
        let card = |description: &str| RefImage {
            role: RefRole::Place,
            description: description.to_string(),
            image_path: Some(pic.clone()),
            ..RefImage::default()
        };
        // Auto describe: only a picture with an empty (or Bonsai's own) text, setting on, not sent itself.
        assert!(wants_auto_describe(&card(""), true));
        assert!(!wants_auto_describe(&card(""), false), "setting off");
        assert!(!wants_auto_describe(&card("my words"), true), "typed text");
        assert!(!wants_auto_describe(&RefImage { send_image: true, ..card("") }, true), "sent itself");
        assert!(!wants_auto_describe(&RefImage { image_path: None, ..card("") }, true), "no picture");
        let auto = RefImage { auto_description: Some("a cafe".into()), ..card("a cafe") };
        assert!(wants_auto_describe(&auto, true) && redescribe_on_role_change(&auto, true));
        let edited = RefImage { auto_description: Some("a cafe".into()), ..card("a cafe, edited") };
        assert!(!redescribe_on_role_change(&edited, true), "edited auto text is the user's");

        let mut ws = fresh();
        ws.spec.refs = vec![card(""), card("my own words"), RefImage { role: RefRole::Person, ..card("") }];
        assert_eq!(ws.take_description(&pic, RefRole::Place, "an empty cafe", ""), 1);
        assert_eq!(ws.spec.refs[0].description, "an empty cafe");
        assert!(ws.spec.refs[0].description_is_auto());
        assert_eq!(ws.spec.refs[1].description, "my own words", "typed text is kept");
        assert_eq!(ws.spec.refs[2].description, "", "another role is not touched");
        assert_eq!(
            ws.describe_notes.get(&(pic.clone(), RefRole::Place)),
            Some(&DescribeNote::Offer("an empty cafe".into())),
            "offered to the card with typed text"
        );
        ws.sync_text();
        assert!(ws.text.contains("Ref 1: an empty cafe (place)."), "{}", ws.text);
        // "Describe with Bonsai" on the typed card replaces the text it was asked for.
        assert_eq!(ws.take_description(&pic, RefRole::Place, "a bar", "my own words"), 2);
        assert_eq!(ws.spec.refs[1].description, "a bar");
        assert_eq!(ws.describe_notes.get(&(pic.clone(), RefRole::Place)), None);
        // A card being described blocks the Write button's request until the text is in.
        ws.describes.push(DescribeJob {
            id: 7,
            path: pic.clone(),
            role: RefRole::Person,
            replaces: String::new(),
            started: 0.0,
            phase: String::new(),
            cancel_requested: false,
        });
        assert_eq!(ws.describing_ref().as_deref(), Some("Ref 3"));
        assert_eq!(ws.describes[0].status_text(12.4), "Describing... 12s");
        ws.describes[0].phase = phase::QUEUED.to_string();
        assert!(ws.describes[0].status_text(3.0).starts_with("Waiting"));
    }

    #[test]
    fn dropped_pictures_fill_the_card_under_the_pointer_or_an_empty_one() {
        let pic = |name: &str| PathBuf::from(format!(r"C:\pics\{name}.jpg"));
        let mut refs = vec![
            RefImage { image_path: Some(pic("a")), ..RefImage::default() },
            RefImage { role: RefRole::Place, ..RefImage::default() },
        ];
        // Nothing dropped, nothing happens.
        assert!(drop_pictures(&mut refs, Mode::R2v, Vec::new(), None).is_none());
        // Over Ref 1: it replaces that picture; the second one becomes a new reference.
        let (event, replaced) = drop_pictures(&mut refs, Mode::R2v, vec![pic("b"), pic("c")], Some(0)).unwrap();
        assert_eq!(event, RefEvent::Picked { index: 0, more: vec![pic("c")] });
        assert_eq!((replaced, refs[0].image_path.clone()), (vec![pic("a")], Some(pic("b"))));
        // Pointer unknown: the first card without a picture, then a new card.
        let (event, replaced) = drop_pictures(&mut refs, Mode::R2v, vec![pic("d")], None).unwrap();
        assert_eq!((event, replaced.is_empty()), (RefEvent::Picked { index: 1, more: vec![] }, true));
        let (event, _) = drop_pictures(&mut refs, Mode::R2v, vec![pic("e")], None).unwrap();
        assert_eq!((event, refs.len()), (RefEvent::Picked { index: 2, more: vec![] }, 3));
        // f2v is full with two pictures.
        let mut f2v = vec![RefImage::default(), RefImage::default()];
        f2v.iter_mut().for_each(|r| r.image_path = Some(pic("x")));
        assert!(drop_pictures(&mut f2v, Mode::F2v, vec![pic("f")], None).is_none());
        assert!(util::is_image(&pic("g")) && !util::is_image(Path::new("notes.txt")));
    }

    #[test]
    fn picture_tip_follows_the_setting() {
        assert!(picture_tip(true).starts_with("Pick a picture: Bonsai describes it once"));
        assert!(picture_tip(false).contains("1,100 tokens"));
    }

    #[test]
    fn lora_cards_show_whether_they_are_saved() {
        let saved = Lora::new("Wind", vec!["hair blowing in the wind".into()], "subtle");
        let same = Lora { triggers: vec![" hair  blowing in the wind ".into(), String::new()], ..saved.clone() };
        assert_eq!(lora_state(&same, Some(&saved)).0, "saved");
        let changed = Lora { hint: "strong".into(), ..saved.clone() };
        assert_eq!(lora_state(&changed, Some(&saved)).0, "changed");
        assert_eq!(lora_state(&saved, None).0, "this request");
        assert_eq!(trigger_list(&saved), "\"hair blowing in the wind\"");
        assert_eq!(trigger_list(&Lora::default()), "no trigger words");

        let mut ws = fresh();
        ws.spec.loras = vec![saved];
        assert!(request_summary(&ws.spec).ends_with(" · 1 LoRA"), "{}", request_summary(&ws.spec));
        ws.sync_text();
        assert!(ws.text.contains("LoRA \"Wind\" trigger words"), "{}", ws.text);
        assert_eq!(ws.request_lint_context().lora_triggers, vec!["hair blowing in the wind"]);
        assert!(context_line(&ws.request_lint_context()).ends_with(" · 1 LoRA trigger"));
    }

    fn outcome(prompt: &str, ctx: &LintContext) -> WriteOutcome {
        WriteOutcome {
            prompt: prompt.to_string(),
            reasoning: String::new(),
            lint: lint::lint(prompt, ctx),
            result: bh3::client::ChatResult { finish_reason: "stop".into(), ..Default::default() },
            history_id: None,
            edits: None,
        }
    }

    fn running(job: WriteJob, sent: Option<SentRequest>, previous: PromptSnapshot) -> RunningJob {
        RunningJob { id: 1, job, sent, phase: String::new(), started: 0.0, cancel_requested: false, previous }
    }

    #[test]
    fn templates_and_typed_requests_are_checked_against_what_they_say() {
        let mut ws = fresh();
        let template = Template {
            id: "t".into(),
            title: "person + place photo".into(),
            mode: Mode::R2v,
            text: "Ref 1: a woman. Ref 2: a cafe (place).\n10 s, one take: she sits down.".into(),
        };
        ws.use_template(&template);
        let ctx = ws.request_lint_context();
        assert_eq!((ctx.duration_s, ctx.ref_count), (Some(10.0), Some(2)), "not the form's 6 s / 1 ref");

        // Typed from scratch: only what the text says (the form's 1 ref is not used).
        ws.rebuild_text();
        ws.text.clear();
        ws.edited = true;
        ws.text_from_form = false;
        ws.text = "she waves, 8 s".into();
        ws.tab = RequestTab::Text;
        let ctx = ws.request_lint_context();
        assert_eq!((ctx.duration_s, ctx.ref_count), (Some(8.0), None));

        // An edit of the form's own text: the text's facts, the rest from the form.
        let mut ws = fresh();
        ws.spec.refs.push(RefImage { role: RefRole::Place, description: "a cafe".into(), ..RefImage::default() });
        ws.spec.first_frame_pinned = true;
        ws.spec.refs[0].role = RefRole::FirstFrame;
        ws.sync_text();
        ws.text = ws.text.replace("6 s", "8 s");
        ws.edited = true;
        ws.tab = RequestTab::Text;
        let ctx = ws.request_lint_context();
        assert_eq!((ctx.duration_s, ctx.ref_count, ctx.first_frame_pinned), (Some(8.0), Some(2), Some(true)));
    }

    #[test]
    fn her_picture_brings_its_place_on_the_motion_page() {
        let her = RefImage { role: RefRole::Person, image_path: Some("her.jpg".into()), ..RefImage::default() };
        let mut spec = RequestSpec { refs: vec![her.clone()], ..RequestSpec::default() };
        assert_eq!(motion_without_place(&spec), Some(0), "a Person picture alone: no place");
        // Picked on the Motion page: Person + place before Bonsai describes it.
        give_place(&mut spec, &[RefEvent::Picked { index: 0, more: Vec::new() }]);
        assert_eq!(spec.refs[0].role, RefRole::PersonAndPlace);
        assert_eq!(motion_without_place(&spec), None);
        // With a place picture of its own, her picture stays Person.
        let cafe = RefImage { role: RefRole::Place, image_path: Some("cafe.jpg".into()), ..RefImage::default() };
        let mut two = RequestSpec { refs: vec![cafe, her], ..RequestSpec::default() };
        give_place(&mut two, &[RefEvent::Picked { index: 1, more: Vec::new() }]);
        assert_eq!(two.refs[1].role, RefRole::Person);
        assert_eq!(motion_without_place(&two), None);
    }

    #[test]
    fn her_shoes_are_asked_for_when_her_feet_are_not_in_her_picture() {
        let her = RefImage {
            role: RefRole::PersonAndPlace,
            image_path: Some("her.jpg".into()),
            description: "a 25-year-old woman ... a tight white midi skirt, feet not visible, small stud earrings"
                .into(),
            ..RefImage::default()
        };
        let mut spec = RequestSpec { refs: vec![her], ..RequestSpec::default() };
        assert!(motion_without_shoes(&spec));
        spec.notes = "White high heels.".into();
        assert!(!motion_without_shoes(&spec), "named in the notes");
        spec.notes.clear();
        spec.refs[0].description = "a 25-year-old woman ... white pointed-toe high heels".into();
        assert!(!motion_without_shoes(&spec), "her picture shows them");
    }

    #[test]
    fn motion_sends_only_its_own_parts() {
        let mut ws = fresh();
        ws.spec.action = "two people talk".into();
        ws.spec.dialogue.push(DialogueLine { speaker: "she".into(), words: "Hi".into() });
        ws.spec.notes = "soft light".into();
        ws.spec.loras.push(Lora::new("Wind", vec!["hair blowing in the wind".into()], ""));
        assert_eq!(motion_unused(&ws.spec), ["action", "dialogue"]);
        ws.motion = true;
        let sent = ws.form_to_send();
        assert!(sent.action.is_empty() && sent.dialogue.is_empty(), "Write-only fields stay home");
        assert_eq!((sent.notes.as_str(), sent.loras.len(), sent.mode), ("soft light", 1, Mode::R2v));
        let text = sent.build_text();
        assert!(!text.contains("two people talk") && !text.contains("Hi"), "{text}");
        ws.motion = false;
        assert!(ws.form_to_send().build_text().contains("two people talk"), "Write sends all of it");
    }

    #[test]
    fn the_video_is_the_motion_pages_own() {
        let mut ws = fresh();
        ws.spec.action = "she walks to the window".into();
        ws.spec.video = Some(vid::RefVideo {
            path: Some("dance.mp4".into()),
            length_s: Some(9.98),
            shots: vec![
                vid::VideoShot { start_s: 0.0, description: "she sways".into(), ..vid::VideoShot::default() },
                vid::VideoShot { start_s: 3.04, description: "she turns".into(), ..vid::VideoShot::default() },
            ],
            ..vid::RefVideo::default()
        });
        ws.sync_text();
        // Write neither sends nor checks against the video, and its text has none of it.
        assert!(ws.form_to_send().video.is_none());
        assert!(!ws.text.contains("Video 1") && ws.text.contains("she walks to the window"), "{}", ws.text);
        assert!(ws.request_lint_context().video.is_none());
        assert!(!request_summary(&ws.form_to_send()).contains("Video 1"));
        // The Motion page sends it.
        ws.motion = true;
        assert_eq!(ws.form_to_send().video.as_ref().map(|v| v.shots.len()), Some(2));
        assert_eq!(ws.request_lint_context().video.map(|v| v.shot_starts.len()), Some(2));
        // What ComfyUI must get for the prompt to fit.
        ws.spec.refs[0].image_path = Some("her.jpg".into());
        assert_eq!(
            comfy_settings(&ws.spec).as_deref(),
            Some(
                "duration 6 (real 6.58 s) · motion video dance.mp4 (9.98 s, 2 shots - or its 24 fps copy) · Picture 1 \
                 her.jpg"
            )
        );

        // A prompt written from a request with the video opens on the Motion page, others on Write.
        let mut entry = HistoryEntry::new(Mode::R2v, "request", "prompt");
        entry.spec = Some(motion_only(&ws.spec));
        let mut opened = fresh();
        opened.load_entry(&entry);
        assert_eq!(page_of(opened.last_sent.as_ref()), Workspace::Motion);
        entry.spec = Some(RequestSpec { video: None, ..ws.spec.clone() });
        opened.load_entry(&entry);
        assert_eq!(page_of(opened.last_sent.as_ref()), Workspace::Write);
    }

    #[test]
    fn write_sends_the_tab_on_screen() {
        let mut ws = fresh();
        ws.use_template(&bh3::library::Template {
            id: "two-people".into(),
            title: "Two people".into(),
            mode: Mode::R2v,
            text: "Ref 1: <person 1, look, clothes>. <10> s.".into(),
        });
        assert!(ws.sends_text(), "the template opens the Text tab");
        // Back on the Builder with a picture and a video: the form goes, not the old template.
        ws.tab = RequestTab::Builder;
        assert!(!ws.sends_text());
        assert_eq!(ws.request_lint_context(), ws.spec.lint_context());
        ws.tab = RequestTab::Text;
        assert!(!request::template_blanks(&ws.text).is_empty(), "Write stays off while blanks are left");
    }

    #[test]
    fn fixes_follow_the_prompt_on_screen() {
        let mut ws = fresh();
        let sent_ctx = ws.spec.lint_context();
        ws.last_sent = Some(SentRequest {
            mode: Mode::R2v,
            text: ws.text.clone(),
            spec: Some(ws.spec.clone()),
            form_text: true,
            lint_ctx: sent_ctx,
            fixes: vec!["Make it a 10 s f2v prompt".into()],
        });
        ws.parent_id = Some("20261028-1".into());
        ws.prompt = "subject_definitions:
"
        .into();
        // An earlier fix made it a 10 s f2v prompt: the Fix workspace gets those facts.
        ws.prompt_ctx = Some(LintContext { mode: Mode::F2v, duration_s: Some(10.0), ..LintContext::default() });
        let h = ws.handoff().expect("a prompt to fix");
        assert_eq!(
            (h.ctx.mode, h.ctx.duration_s, h.history_id.as_deref()),
            (Mode::F2v, Some(10.0), Some("20261028-1"))
        );
        let job = followup_job(
            h.sent.as_ref(),
            &h.prompt,
            h.ctx,
            h.history_id,
            "Make her laugh".into(),
            GenParams::prompt_writer(),
        );
        assert_eq!(job.mode, Mode::F2v);
        assert_eq!(job.lint_ctx.duration_s, Some(10.0));
        let followup = job.followup.as_ref().expect("a follow-up");
        assert_eq!(
            followup.previous_request,
            format!("{}{}Make it a 10 s f2v prompt", ws.text, bh3::history::FIX_MARKER)
        );
        assert_eq!(followup.parent_id.as_deref(), Some("20261028-1"));
        assert!(job.spec.is_some(), "the form goes to History");
        // The earlier fix goes along with the new one.
        let last = &writer::build_messages(&bh3::library::Library::builtin(), &job)[3].content;
        assert!(
            last.contains(
                "- Make it a 10 s f2v prompt

Now this fix:
Make her laugh"
            ),
            "{last}"
        );

        // Cleared and pasted over: no earlier request, no pictures, no parent.
        ws.clear_prompt();
        ws.prompt = "subject_definitions:
"
        .into();
        let h = ws.handoff().expect("a pasted prompt");
        assert!(h.sent.is_none() && h.history_id.is_none());
        assert_eq!(h.ctx, ws.spec.lint_context(), "checked like the Check panel checks it");
        let job = followup_job(None, &h.prompt, h.ctx, None, "Remove the music".into(), GenParams::prompt_writer());
        let followup = job.followup.as_ref().expect("a follow-up");
        assert!(followup.previous_request.is_empty() && followup.parent_id.is_none());
        assert!(job.spec.is_none() && job.images.is_empty());
        assert!(selects_all(9, 0, "123456789") && !selects_all(1, 9, "123456789"));

        // A pasted f2v prompt, cut off, while the form is r2v: checked and fixed as f2v, and the
        // check's fix asks for the whole prompt again.
        ws.spec.loras = vec![Lora::new("Wind", vec!["hair blowing".to_string()], "")];
        ws.prompt = "For the target video, at 0.00 seconds into the target video, <Picture 1> (from [Shot 1]) is                      fully referenced.

integrated_multimodal_description: [Shot 1] She turns toward the"
            .into();
        ws.relint();
        let ctx = ws.prompt_context();
        assert_eq!((ctx.mode, ctx.duration_s), (Mode::F2v, None));
        assert_eq!(ctx.lora_triggers, vec!["hair blowing".to_string()]);
        let report = ws.lint.as_ref().unwrap();
        assert!(report.issues.iter().any(|i| i.code == "prompt-cut-off"), "{:?}", report.issues);
        assert!(!report.issues.iter().any(|i| i.code == "wrong-mode"));
        let fix = writer::fix_from_report(report).unwrap();
        assert!(fix.starts_with("This prompt is incomplete. Write the whole prompt again"), "{fix}");
        let h = ws.handoff().unwrap();
        assert_eq!(followup_job(None, &h.prompt, h.ctx, None, fix, GenParams::prompt_writer()).mode, Mode::F2v);

        // A version from Fix comes back with its chain; what was on screen can come back.
        ws.initialized = true;
        let sent =
            SentRequest { text: "Ref 1: x.".into(), fixes: vec!["a".into(), "b".into()], ..SentRequest::default() };
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.0), ..LintContext::default() };
        ws.show_fixed(
            "subject_definitions:
fixed",
            ctx.clone(),
            Some(sent.clone()),
            Some("v3".into()),
        );
        assert_eq!(
            (ws.prompt.as_str(), ws.parent_id.as_deref()),
            (
                "subject_definitions:
fixed",
                Some("v3")
            )
        );
        assert_eq!((ws.prompt_ctx.as_ref(), ws.last_sent.as_ref()), (Some(&ctx), Some(&sent)));
        assert!(ws.undo.as_ref().is_some_and(|u| !u.whole));
        ws.apply_undo();
        assert!(ws.prompt.starts_with("For the target video"));
    }

    #[test]
    fn a_new_answer_over_an_edited_prompt_can_be_undone() {
        let mut ws = fresh();
        let ctx = ws.spec.lint_context();
        let job = WriteJob::from_text(Mode::R2v, "Ref 1: a woman.", GenParams::prompt_writer());
        let previous = PromptSnapshot { prompt: "my edited prompt".into(), edited: true, ..PromptSnapshot::default() };
        ws.finish(
            running(job.clone(), None, previous),
            &outcome(
                "subject_definitions:
new",
                &ctx,
            ),
        );
        assert_eq!(
            ws.prompt,
            "subject_definitions:
new"
        );
        assert!(ws.undo.as_ref().is_some_and(|u| !u.whole));
        ws.apply_undo();
        assert_eq!(ws.prompt, "my edited prompt");
        assert!(ws.prompt_edited);

        // An unedited prompt is replaced without an offer.
        let previous = PromptSnapshot { prompt: "written".into(), ..PromptSnapshot::default() };
        ws.finish(
            running(job, None, previous),
            &outcome(
                "subject_definitions:
newer",
                &ctx,
            ),
        );
        assert!(ws.undo.is_none());
    }

    #[test]
    fn open_in_write_can_be_undone() {
        let mut ws = fresh();
        let untouched = HistoryEntry::new(Mode::F2v, "Picture 1: a man.", "x");
        ws.load_entry(&untouched);
        assert!(ws.undo.is_none(), "nothing to keep");

        let mut ws = fresh();
        ws.spec.action = "she waves".into();
        ws.prompt = "my prompt".into();
        ws.prompt_edited = true;
        ws.load_entry(&untouched);
        assert_eq!(ws.spec.mode, Mode::F2v);
        assert!(ws.undo.as_ref().is_some_and(|u| u.whole && u.message.contains("from History")));
        ws.apply_undo();
        assert_eq!((ws.spec.mode, ws.spec.action.as_str(), ws.prompt.as_str()), (Mode::R2v, "she waves", "my prompt"));
        assert!(ws.last_sent.is_none() && ws.parent_id.is_none());
    }

    #[test]
    fn an_earlier_prompt_can_be_shown_and_undone() {
        let mut ws = fresh();
        ws.prompt = "on screen".into();
        let ctx = ws.spec.lint_context();
        let job = WriteJob::from_text(Mode::R2v, "a request", GenParams::prompt_writer());
        let sent = SentRequest { mode: Mode::R2v, text: "a request".into(), ..SentRequest::default() };
        let earlier =
            Earlier { job: running(job, Some(sent), PromptSnapshot::default()), outcome: outcome("earlier", &ctx) };
        ws.earlier = Some(Box::new(earlier));
        ws.show_earlier();
        assert_eq!(ws.prompt, "earlier");
        assert_eq!(ws.last_sent.as_ref().map(|s| s.text.as_str()), Some("a request"));
        ws.apply_undo();
        assert_eq!(ws.prompt, "on screen");
    }

    #[test]
    fn drafts_round_trip_and_bad_ones_are_kept_aside() {
        let mut ws = fresh();
        ws.spec.action = "she waves".into();
        ws.use_template(&Template { id: "t".into(), title: "t".into(), mode: Mode::R2v, text: "Ref 1: x.".into() });
        ws.prompt = "subject_definitions:\n".into();
        ws.prompt_ctx = Some(LintContext { mode: Mode::R2v, duration_s: Some(10.0), ..LintContext::default() });
        ws.last_sent = Some(SentRequest { mode: Mode::R2v, text: "Ref 1: x.".into(), ..SentRequest::default() });

        let dir = std::env::temp_dir().join(format!("bh3-draft-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(DRAFT_FILE);
        let json = serde_json::to_string_pretty(&ws.snapshot()).expect("json");
        write_draft(&path, &json).expect("write");
        assert!(!dir.join("draft.json.tmp").exists());

        let mut back = fresh();
        back.restore(read_draft(&path).expect("a draft"), true);
        assert_eq!(serde_json::to_string_pretty(&back.snapshot()).expect("json"), json);
        assert_eq!((back.tab, back.edited, back.text_from_form), (RequestTab::Text, true, false));
        assert!(back.lint.is_some(), "the restored prompt is checked");

        std::fs::write(&path, "{ not json").expect("write");
        assert!(read_draft(&path).is_none());
        assert!(dir.join("draft.json.bad").is_file() && !path.exists());
        assert!(read_draft(&path).is_none(), "no draft");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
