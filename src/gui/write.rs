//! Write workspace: pictures, what happens and a length - one button writes the H3 prompt.
//!
//! Inputs (left): the **pictures** (added by drop or click; each with a role guessed from its
//! place in the list until the user picks one, see [`model::guess_roles`], and Bonsai's description
//! under it once made), **what happens** (one text) and the **length** (6, 10 or 15 s).
//! Everything else is automatic: the tested generation settings ([`GenParams::prompt_writer`]),
//! r2v with the natural look, and the shots, cuts and camera left to Bonsai: what happens is
//! sent as written (`RequestSpec::cuts_auto`), and the shots it chose are shown with the result
//! ([`model::shots_text`]).
//!
//! **Write prompt** (Ctrl+Enter; Cancel or Esc stops it) does it all: it starts Bonsai when it
//! is off and does not start by itself, has Bonsai describe each picture that has no description
//! for its role yet (`JobKind::Describe`, cached), writes the prompt (streamed into the result,
//! saved to History), checks it, and when the check finds errors sends one follow-up fix made of
//! them ([`model::auto_fix`]) and shows the fixed prompt.
//!
//! Result (right): the prompt, its score and issues, Copy, Save .txt and Fix... (the Fix
//! workspace takes it with what it was written from). The page survives a restart (`write.json`
//! in the config folder; a broken file is kept as `write.json.bad`). The state and the automatic
//! settings without the UI are in [`model`].

use std::path::{Path, PathBuf};

use bh3::describe::{Described, DescriptionCache, Look};
use bh3::gen::{GenParams, Mode, ThinkingMode};
use bh3::history::HistoryEntry;
use bh3::lengths;
use bh3::lint::{self, LintContext, LintIssue, Severity};
use bh3::request::{RefRole, MAX_R2V_REFS};
use bh3::runtime::ModelName;
use bh3::service::{phase, Command, Event, JobId, JobKind};
use bh3::writer::{self, WriteJob, WriteOutcome};
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Margin, Modifiers, RichText,
    ScrollArea, Sense, Stroke, TextEdit, TextStyle, Ui,
};

use super::app::{AppState, ToastKind, Workspace};
use super::prompt_common::{self as common, BonsaiView, Handoff, SentRequest};
use super::theme::{self, Palette};
use super::util;
use super::widgets::{self, icons};

mod model;
pub(crate) use model::LENGTHS;

use model::{
    add_pictures, auto_fix, default_length, guess_roles, page_missing, page_of_entry, read_page, request_spec,
    role_name, shots_text, take_description, tidy, undescribed, write_page, Page, Picture, Written, ROLES, STATE_FILE,
};

/// Seconds between save checks; the file is written only when the page changed.
const SAVE_EVERY: f64 = 2.0;
/// Thumbnail size of a picture.
const THUMB: f32 = 76.0;
/// Below this width the result goes under the inputs.
const TWO_COLUMNS_MIN: f32 = 860.0;
/// Box around one picture.
const CARD_FILL: Color32 = Color32::from_rgb(19, 21, 26);
const CARD_LINE: Color32 = Color32::from_rgb(40, 44, 53);
/// The prompt shown with `BH3_DEMO=1` (a tested r2v answer).
const DEMO_PROMPT: &str = include_str!("../../tests/fixtures/good_r2v_romance_1.txt");

// ---------------------------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------------------------

/// Where a run of the main button is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Bonsai describes the pictures without a description (then the prompt is written).
    Describe,
    Write,
    /// The one follow-up fix of the check's errors.
    Fix,
}

/// A picture Bonsai is describing, with what it has written so far (shown under the picture like
/// the prompt streams while it is written).
#[derive(Clone, Debug)]
struct Describing {
    id: JobId,
    path: PathBuf,
    role: RefRole,
    /// The answers so far; each request of the describe (looks, pose, close-up) a paragraph.
    live: String,
    /// The job's phase ("Starting Bonsai...", "Processing prompt...").
    phase: String,
    /// `AppState::time` when it was asked for.
    started: f64,
    /// When the text of the current request began, and how long it is (for the speed).
    text_since: Option<(f64, usize)>,
}

impl Describing {
    fn new(id: JobId, path: PathBuf, role: RefRole, now: f64) -> Self {
        Self { id, path, role, live: String::new(), phase: String::new(), started: now, text_since: None }
    }

    /// Its phase and streamed text from the service.
    fn on_event(&mut self, ev: &Event, now: f64) {
        match ev {
            Event::JobPhase { phase, .. } => {
                // A new request of the same describe: its answer starts a new paragraph.
                if phase::same(phase::PROMPT, phase) && !self.live.trim().is_empty() {
                    self.live.push_str("\n\n");
                    self.text_since = None;
                }
                self.phase = phase.clone();
            }
            Event::JobDelta { content, .. } if !content.is_empty() => {
                if self.text_since.is_none() {
                    self.text_since = Some((now, self.live.len()));
                }
                self.live.push_str(content);
            }
            _ => {}
        }
    }

    /// About how many tokens a second the current request writes (four characters a token;
    /// `None` before a second of text).
    fn speed(&self, now: f64) -> Option<f64> {
        let (since, from) = self.text_since?;
        let secs = now - since;
        let chars = self.live[from.min(self.live.len())..].chars().count();
        (secs >= 1.0 && chars > 0).then(|| chars as f64 / 4.0 / secs)
    }
}

/// A run of the main button.
struct Run {
    stage: Stage,
    /// `AppState::time` when it started.
    started: f64,
    phase: String,
    describes: Vec<Describing>,
    /// The pictures were asked for once (a second round would ask again for nothing).
    described_once: bool,
    /// The write (or fix) job running, with its job.
    job: Option<(JobId, WriteJob)>,
    /// The request the prompt is written from.
    sent: Option<SentRequest>,
    /// The fix sent ([`Stage::Fix`]) and the first answer's errors and score.
    fix: Option<(String, usize, u8)>,
    cancel_requested: bool,
}

impl Run {
    fn ids(&self) -> Vec<JobId> {
        self.describes.iter().map(|d| d.id).chain(self.job.as_ref().map(|(id, _)| *id)).collect()
    }

    fn owns(&self, id: JobId) -> bool {
        self.ids().contains(&id)
    }

    /// The status line: what happens now and for how long.
    fn status_text(&self, now: f64) -> String {
        let secs = widgets::fmt_secs((now - self.started).max(0.0) as u64);
        let text = match self.stage {
            _ if phase::is_waiting(&self.phase) => self.phase.clone(),
            Stage::Describe => match self.describes.len() {
                0 => "Getting ready...".to_string(),
                n => format!("Describing {}...", common::plural(n, "picture", "pictures")),
            },
            Stage::Write => format!("Writing: {}", self.phase),
            Stage::Fix => format!("Fixing the check's errors: {}", self.phase),
        };
        format!("{text} {secs}")
    }
}

/// Writes the page when it changed, checked every `SAVE_EVERY` seconds and on exit.
#[derive(Default)]
struct Saver {
    /// `config_dir()\write.json`; `None` = not saved (demo, tests).
    path: Option<PathBuf>,
    /// JSON of the page on disk.
    saved: String,
    checked: f64,
    /// A failed save was reported (once).
    warned: bool,
}

#[derive(Default)]
pub struct WriteState {
    initialized: bool,
    page: Page,
    run: Option<Run>,
    /// Pictures Bonsai describes outside a run, on "Describe now" / "Describe again"
    /// ([`describe_picture`]). A run takes them over.
    background: Vec<Describing>,
    /// Why the pictures could not be described by themselves (until the next try).
    describe_note: Option<String>,
    /// The prompt streaming in during a run (the page keeps the one before until it ends).
    stream: String,
    /// Why the last run stopped, until the next one.
    error: Option<String>,
    /// Select this 1-based line in the prompt (a check issue was clicked).
    jump_to_line: Option<usize>,
    /// The text this page last put into `app.activity`.
    activity: Option<String>,
    saver: Saver,
    /// The name texts use for the model ([`AppState::model_name`], set every frame).
    model: ModelName,
}

/// Char range of a 1-based line (to select it in the prompt).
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

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string())
}

// ---------------------------------------------------------------------------------------------
// For the other workspaces
// ---------------------------------------------------------------------------------------------

/// Set up the page (at start): `write.json` of the last session, else an empty page; the demo
/// with `BH3_DEMO=1` (then nothing is read or saved).
pub fn init(app: &mut AppState) {
    let ws = &mut app.write;
    if ws.initialized {
        return;
    }
    ws.initialized = true;
    ws.page = Page { duration_s: default_length(app.config.default_duration), ..Page::default() };
    if widgets::demo_mode() {
        ws.page.action = "Walks to the window, then turns and smiles at the camera.".to_string();
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() };
        ws.page.written = Written {
            prompt: DEMO_PROMPT.trim().to_string(),
            lint: Some(lint::lint(DEMO_PROMPT.trim(), &ctx)),
            ctx: Some(ctx),
            ..Written::default()
        };
        return;
    }
    let path = bh3::config::config_dir().join(STATE_FILE);
    if let Some(page) = read_page(&path) {
        ws.page = tidy(page);
    }
    ws.saver.saved = serde_json::to_string_pretty(&ws.page).unwrap_or_default();
    ws.saver.path = Some(path);
}

/// Save the page when it changed (at most every `SAVE_EVERY` seconds; `now` forces a check, on
/// exit).
pub fn autosave(app: &mut AppState, now: bool) {
    let time = app.time;
    let ws = &mut app.write;
    let Some(path) = ws.saver.path.clone() else { return };
    if !now && time - ws.saver.checked < SAVE_EVERY {
        return;
    }
    ws.saver.checked = time;
    let json = match serde_json::to_string_pretty(&ws.page) {
        Ok(json) if json != ws.saver.saved => json,
        _ => return,
    };
    match write_page(&path, &json) {
        Ok(()) => ws.saver.saved = json,
        Err(e) if !ws.saver.warned => {
            ws.saver.warned = true;
            app.toast(ToastKind::Warn, format!("Could not save the Write page to {}: {e}", path.display()));
        }
        Err(_) => {}
    }
}

/// Open a History entry (or a Nodes result) here: its pictures, action, length and prompt.
pub(super) fn open_entry(app: &mut AppState, entry: &HistoryEntry) {
    init(app);
    if app.write.run.is_some() {
        app.toast(ToastKind::Warn, "Write is writing a prompt: wait for it or cancel it first");
        return;
    }
    app.write.page = page_of_entry(entry);
    app.write.error = None;
    app.write.jump_to_line = None;
    app.workspace = Workspace::Write;
}

/// The prompt on the page for the Fix workspace: the prompt, the facts it is checked against,
/// what it was written from and its History id. `None` without a prompt or while writing.
pub(super) fn handoff(app: &AppState) -> Option<Handoff> {
    let ws = &app.write;
    let w = &ws.page.written;
    if ws.run.is_some() || w.prompt.trim().is_empty() {
        return None;
    }
    Some(Handoff {
        prompt: w.prompt.clone(),
        ctx: w.ctx.clone().unwrap_or_else(|| request_spec(&ws.page).lint_context()),
        sent: w.sent.clone(),
        history_id: w.history_id.clone(),
    })
}

/// Show a version from the Fix workspace (its prompt, checked against `ctx`, written from
/// `sent`, History id `history_id`); `false` while the page is writing.
pub(super) fn show_fixed(
    app: &mut AppState,
    prompt: &str,
    ctx: LintContext,
    sent: Option<SentRequest>,
    history_id: Option<String>,
) -> bool {
    init(app);
    let ws = &mut app.write;
    if ws.run.is_some() {
        return false;
    }
    ws.page.written = Written {
        prompt: prompt.to_string(),
        lint: Some(lint::lint(prompt, &ctx)),
        ctx: Some(ctx),
        history_id,
        sent,
        note: String::new(),
    };
    ws.jump_to_line = None;
    true
}

/// The prompt on the page (Review and Camera take it).
pub(super) fn latest_prompt(app: &AppState) -> &str {
    &app.write.page.written.prompt
}

/// The real length of the clip of that prompt.
pub(super) fn prompt_length(app: &AppState) -> Option<f32> {
    let w = &app.write.page.written;
    let asked = w.ctx.as_ref().and_then(|c| c.duration_s).unwrap_or(app.write.page.duration_s as f32);
    (asked > 0.0).then(|| lengths::real_seconds(asked))
}

/// The pictures on the page.
pub(super) fn picture_paths(app: &AppState) -> Vec<PathBuf> {
    app.write.page.pictures.iter().map(|p| p.path.clone()).collect()
}

// ---------------------------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------------------------

/// Describe one picture now, outside a run, on a click only ("Describe now" / "Describe again"):
/// never just because a picture was added or got a role, so a wrongly chosen picture starts no
/// job (user, 2026-11-17). A picture not described yet is looked up in the cache first (the same
/// file and role described before: no Bonsai job, and a changed action never describes again);
/// "Describe again" asks Bonsai past the cache and its answer replaces the cached text. Starts
/// Bonsai when it does not start by itself. The main button takes running describes over.
/// The page's generation settings: the tested prompt-writing defaults with the thinking chosen
/// on the page (Settings > Prompt writing's thinking, shared with Watch, Nodes and bh3).
fn page_params(app: &AppState) -> GenParams {
    GenParams { thinking: app.config.writer_params.thinking, ..GenParams::prompt_writer() }
}

/// How the page's pictures are described: the default look with the page's thinking.
fn page_look(app: &AppState) -> Look {
    Look { thinking: app.config.writer_params.thinking, ..Look::default() }
}

fn describe_picture(app: &mut AppState, index: usize) {
    if app.write.run.is_some() {
        return;
    }
    let Some(p) = app.write.page.pictures.get(index) else { return };
    let (path, role, use_cache) = (p.path.clone(), p.role, !p.described());
    if app.write.background.iter().any(|d| d.path == path && d.role == role) {
        return;
    }
    if !path.is_file() {
        app.write.describe_note = Some(format!("The picture is not found: {}", path.display()));
        return;
    }
    if app.status.props.as_ref().is_some_and(|p| !p.vision) {
        app.write.describe_note =
            Some("This model cannot see pictures (no vision projector): load one that can".to_string());
        return;
    }
    if let Some(why) = common::bonsai_blocked(app) {
        app.write.describe_note = Some(format!("Not described yet: {why}"));
        return;
    }
    if common::needs_start(app) {
        app.send(Command::StartForJob);
    }
    app.write.describe_note = None;
    let kind = JobKind::Describe { image: path.clone(), role, use_cache, look: page_look(app) };
    let id = app.submit(kind);
    let now = app.time;
    app.write.background.push(Describing::new(id, path, role, now));
    update_activity(app);
}

/// A finished description into the pictures, with how fast it was made (the last request's speed
/// and the time of all its requests; none from the cache).
fn take_outcome(app: &mut AppState, d: &Describing, outcome: &Described) {
    if outcome.timings.is_some() {
        app.last_timings = outcome.timings.clone();
    }
    take_description(&mut app.write.page.pictures, &d.path, d.role, &outcome.description);
    let file = Path::new(&outcome.model).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let by = if file.is_empty() { String::new() } else { format!("{} · ", bh3::runtime::model_file_label(&file)) };
    let made = if outcome.cached {
        format!("{by}from the cache")
    } else {
        let secs = widgets::fmt_secs(outcome.elapsed_ms / 1000);
        match &outcome.timings {
            Some(t) => format!("{by}{:.1} tok/s · {secs}", t.predicted_per_second),
            None => format!("{by}{secs}"),
        }
    };
    for p in app.write.page.pictures.iter_mut().filter(|p| p.path == d.path && p.role == d.role) {
        p.made = Some(made.clone());
    }
}

/// Keep the user's edit of picture `index`'s description in the describe cache, so this file in
/// this role brings it back ("Describe now", the run) until "Describe again" asks the model anew.
fn keep_edit(app: &mut AppState, index: usize) {
    let Some(p) = app.write.page.pictures.get(index).filter(|p| p.described() && p.edited) else { return };
    let described = Described {
        path: p.path.clone(),
        role: p.role,
        description: p.description.trim().to_string(),
        model: EDITED_BY_HAND.to_string(),
        created: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        ..Described::default()
    };
    if let Err(e) = DescriptionCache::open().store(&described, page_look(app)) {
        app.write.describe_note = Some(format!("The edit is used, but could not be saved for next time: {e:#}"));
    }
}

/// The "model" of a description the user edited, in the describe cache.
const EDITED_BY_HAND: &str = "edited by hand";

/// An event of a picture described outside a run (true when it was one).
fn background_event(app: &mut AppState, id: JobId, ev: &Event) -> bool {
    let Some(pos) = app.write.background.iter().position(|d| d.id == id) else { return false };
    let now = app.time;
    match ev {
        Event::JobPhase { .. } | Event::JobDelta { .. } => app.write.background[pos].on_event(ev, now),
        Event::DescribeDone { outcome, .. } => {
            let d = app.write.background.remove(pos);
            take_outcome(app, &d, outcome);
        }
        Event::JobFailed { error, .. } => {
            let d = app.write.background.remove(pos);
            app.write.describe_note = Some(format!("Describing {} failed: {error}", file_name(&d.path)));
        }
        Event::JobCancelled(_) => {
            app.write.background.remove(pos);
        }
        _ => {}
    }
    update_activity(app);
    true
}

/// The main button: start Bonsai when it does not start by itself, then describe, write, check
/// and fix ([`advance`]). Pictures already being described are taken over and waited for.
fn start(app: &mut AppState) {
    if app.write.run.is_some() {
        return;
    }
    if let Some(text) = page_missing(&app.write.page) {
        app.toast(ToastKind::Warn, text);
        return;
    }
    if let Some(why) = common::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    if common::needs_start(app) {
        app.send(Command::StartForJob);
    }
    let ws = &mut app.write;
    ws.error = None;
    ws.describe_note = None;
    ws.stream.clear();
    ws.jump_to_line = None;
    let running = std::mem::take(&mut ws.background);
    ws.run = Some(Run {
        stage: Stage::Describe,
        started: app.time,
        phase: String::new(),
        describes: running,
        described_once: false,
        job: None,
        sent: None,
        fix: None,
        cancel_requested: false,
    });
    advance(app);
}

/// The next step of the run when nothing is running: describe the pictures that need it (once),
/// else write.
fn advance(app: &mut AppState) {
    let Some(run) = app.write.run.as_ref() else { return };
    if run.cancel_requested || run.job.is_some() || !run.describes.is_empty() || run.stage != Stage::Describe {
        return;
    }
    let todo = undescribed(&app.write.page.pictures);
    if !todo.is_empty() {
        if run.described_once {
            return stop(app, format!("{} gave no description for a picture: write again", app.model_name()));
        }
        if app.status.props.as_ref().is_some_and(|p| !p.vision) {
            let text = format!("{} cannot see pictures (no vision projector): load a model that can", app.model_name());
            return stop(app, text);
        }
        if let Some((path, _)) = todo.iter().find(|(path, _)| !path.is_file()) {
            return stop(app, format!("The picture is not found: {}", path.display()));
        }
        let look = page_look(app);
        let jobs: Vec<Describing> = todo
            .into_iter()
            .map(|(path, role)| {
                let kind = JobKind::Describe { image: path.clone(), role, use_cache: true, look };
                let now = app.time;
                Describing::new(app.submit(kind), path, role, now)
            })
            .collect();
        if let Some(run) = app.write.run.as_mut() {
            run.describes = jobs;
            run.described_once = true;
        }
        return;
    }
    let spec = request_spec(&app.write.page);
    let mut job = match WriteJob::from_spec(&spec, page_params(app)) {
        Ok(job) => job,
        Err(e) => return stop(app, format!("Could not read the pictures: {e:#}")),
    };
    job.save_history = app.config.save_history;
    // The form is written part by part (its own section writer), as the old Write did.
    job.sections = true;
    let sent = SentRequest::of_form(&spec, &job);
    let id = app.submit(JobKind::Write(job.clone()));
    if let Some(run) = app.write.run.as_mut() {
        run.stage = Stage::Write;
        run.phase = "Sending...".to_string();
        run.job = Some((id, job));
        run.sent = Some(sent);
    }
}

/// End the run with an error (cancelling what still runs).
fn stop(app: &mut AppState, error: String) {
    if let Some(run) = app.write.run.take() {
        for id in run.ids() {
            app.cancel(id);
        }
    }
    app.write.stream.clear();
    app.toast(ToastKind::Error, error.clone());
    app.write.error = Some(error);
    update_activity(app);
}

/// End the run normally (the page keeps what it has).
fn end(app: &mut AppState, toast: Option<(ToastKind, String)>) {
    app.write.run = None;
    app.write.stream.clear();
    if let Some((kind, text)) = toast {
        app.toast(kind, text);
    }
    update_activity(app);
}

fn cancel(app: &mut AppState) {
    let Some(run) = app.write.run.as_mut().filter(|r| !r.cancel_requested) else { return };
    run.cancel_requested = true;
    run.phase = phase::CANCELLING.to_string();
    let ids = run.ids();
    if ids.is_empty() {
        return end(app, Some((ToastKind::Info, "Cancelled".to_string())));
    }
    for id in ids {
        app.cancel(id);
    }
}

/// A write or fix job finished.
fn finished(app: &mut AppState, outcome: &WriteOutcome) {
    let Some(run) = app.write.run.as_mut() else { return };
    let Some((_, job)) = run.job.take() else { return };
    let result = &outcome.result;
    if result.timings.is_some() {
        app.last_timings = result.timings.clone();
    }
    let max_tokens = job.params.max_tokens;
    if result.cancelled {
        return end(app, Some((ToastKind::Info, "Cancelled".to_string())));
    }
    let stage = run.stage;
    if outcome.prompt.trim().is_empty() {
        let mut text = match stage {
            Stage::Fix => "The automatic fix came back empty: the first prompt is kept".to_string(),
            _ => format!("{} answered without a prompt", app.model_name()),
        };
        if result.finish_reason == "length" {
            text.push_str(&format!(" (it used all {max_tokens} tokens)"));
        }
        return end(app, Some((ToastKind::Warn, text)));
    }
    let ctx = writer::lint_context_for(&job);
    let mut sent = run.sent.clone();
    let mut note = String::new();
    if let Some((fix, errors, score)) = run.fix.as_ref().filter(|_| stage == Stage::Fix) {
        if let Some(sent) = sent.as_mut() {
            sent.fixes.push(fix.clone());
        }
        note = format!(
            "Fixed once by itself: the first answer had {} (score {score}).",
            common::plural(*errors, "error", "errors")
        );
    }
    app.write.page.written = Written {
        prompt: outcome.prompt.clone(),
        lint: Some(outcome.lint.clone()),
        ctx: Some(ctx.clone()),
        history_id: outcome.history_id.clone(),
        sent,
        note,
    };
    app.write.stream.clear();
    let cut_off = (result.finish_reason == "length")
        .then(|| format!("{} stopped at the {max_tokens} token limit: the prompt may be cut off", app.model_name()));
    if let Some(fix) = auto_fix(&outcome.lint, stage == Stage::Fix) {
        let w = &app.write.page.written;
        let mut fix_job =
            common::followup_job(w.sent.as_ref(), &w.prompt, ctx, w.history_id.clone(), fix.clone(), page_params(app));
        fix_job.save_history = app.config.save_history;
        let id = app.submit(JobKind::Write(fix_job.clone()));
        if let Some(run) = app.write.run.as_mut() {
            run.stage = Stage::Fix;
            run.phase = "Sending...".to_string();
            run.job = Some((id, fix_job));
            run.fix = Some((fix, outcome.lint.errors(), outcome.lint.score));
        }
        if let Some(text) = cut_off {
            app.toast(ToastKind::Warn, text);
        }
        return;
    }
    let what = if stage == Stage::Fix { "Prompt written and fixed" } else { "Prompt written" };
    let kind = if outcome.lint.errors() > 0 { ToastKind::Warn } else { ToastKind::Ok };
    end(app, Some((kind, format!("{what} - score {}", outcome.lint.score))));
    if let Some(text) = cut_off {
        app.toast(ToastKind::Warn, text);
    }
}

/// Events of this page's jobs.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let id = match ev {
        Event::JobPhase { id, .. }
        | Event::JobDelta { id, .. }
        | Event::WriteDone { id, .. }
        | Event::DescribeDone { id, .. }
        | Event::JobFailed { id, .. }
        | Event::JobCancelled(id) => *id,
        _ => return,
    };
    if background_event(app, id, ev) {
        return;
    }
    let now = app.time;
    let Some(run) = app.write.run.as_mut().filter(|r| r.owns(id)) else { return };
    // A picture's describe streams under the picture, not into the prompt.
    let describe = run.describes.iter_mut().find(|d| d.id == id);
    match ev {
        Event::JobPhase { phase, .. } => {
            if let Some(d) = describe {
                d.on_event(ev, now);
            }
            if !run.cancel_requested {
                run.phase = phase.clone();
            }
        }
        Event::JobDelta { .. } if describe.is_some() => {
            if let Some(d) = describe {
                d.on_event(ev, now);
            }
        }
        Event::JobDelta { content, .. } => app.write.stream.push_str(content),
        Event::WriteDone { outcome, .. } => finished(app, outcome),
        Event::DescribeDone { outcome, .. } => {
            let Some(pos) = run.describes.iter().position(|d| d.id == id) else { return };
            let d = run.describes.remove(pos);
            let (cancelled, left) = (run.cancel_requested, run.ids().len());
            take_outcome(app, &d, outcome);
            match (cancelled, left) {
                (true, 0) => end(app, Some((ToastKind::Info, "Cancelled".to_string()))),
                (true, _) => {}
                (false, _) => advance(app),
            }
        }
        Event::JobFailed { error, .. } => {
            let what = if run.stage == Stage::Describe { "Describing a picture failed" } else { "Writing failed" };
            stop(app, format!("{what}: {error}"));
        }
        Event::JobCancelled(_) => {
            run.describes.retain(|d| d.id != id);
            if run.job.as_ref().is_some_and(|(j, _)| *j == id) {
                run.job = None;
            }
            if run.ids().is_empty() || !run.cancel_requested {
                // Ours, or the service's (Bonsai was stopped): the rest goes too.
                let rest = run.ids();
                for id in rest {
                    app.cancel(id);
                }
                end(app, Some((ToastKind::Info, "Cancelled".to_string())));
            }
        }
        _ => {}
    }
    update_activity(app);
}

/// Status bar text while the run goes on (elapsed time included), cleared when it ends. The app
/// calls it every frame, so it keeps counting on other workspaces. A run that only waits behind
/// another job leaves that one's text in place.
pub fn update_activity(app: &mut AppState) {
    let now = app.time;
    let ws = &mut app.write;
    let ours = app.activity.is_none() || app.activity == ws.activity;
    let text = match &ws.run {
        Some(run) if ours || run.phase != phase::QUEUED => Some(format!("Write: {}", run.status_text(now))),
        Some(_) => return,
        None if !ws.background.is_empty() && ours => {
            Some(format!("Write: describing {}...", common::plural(ws.background.len(), "picture", "pictures")))
        }
        None => None,
    };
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

fn save_txt(app: &mut AppState) {
    let prompt = app.write.page.written.prompt.clone();
    if prompt.trim().is_empty() {
        return;
    }
    let name = format!("{}.txt", util::slug(&request_spec(&app.write.page).title(), 48));
    let Some(path) = util::pick_save_txt("Save the prompt", &name) else { return };
    match util::write_text_for_windows(&path, &prompt) {
        Ok(()) => app.toast(ToastKind::Ok, format!("Saved {}", file_name(&path))),
        Err(e) => app.toast(ToastKind::Error, format!("Could not save {}: {e:#}", path.display())),
    }
}

// ---------------------------------------------------------------------------------------------
// The page
// ---------------------------------------------------------------------------------------------

/// What the user asked for this frame (applied after the page is drawn).
#[derive(Default)]
struct Actions {
    write: bool,
    cancel: bool,
    pick: bool,
    dropped: Vec<PathBuf>,
    remove: Option<usize>,
    roles_changed: bool,
    /// "Describe again": this picture, past the cache.
    redescribe: Option<usize>,
    /// The user finished editing this picture's description (it is saved to the cache).
    edited: Option<usize>,
    copy: bool,
    save_txt: bool,
    open_fix: bool,
    open: Option<Workspace>,
    /// The thinking switch was changed (saved to the config).
    thinking_changed: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    init(app);
    app.write.model = app.model_name();
    let mut acts = Actions::default();
    if !app.show_setup {
        read_keys(app, ctx, &mut acts);
    }
    let bonsai = common::bonsai_view(app);
    let (monospace, now) = (app.config.monospace_prompts, app.time);
    let thinking = &mut app.config.writer_params.thinking;
    let ws = &mut app.write;
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(14))).show(
        ctx,
        |ui| {
            acts.dropped = ui.input(|i| util::dropped_images(&i.raw.dropped_files));
            if ui.available_width() >= TWO_COLUMNS_MIN {
                ui.columns(2, |cols| {
                    ScrollArea::vertical()
                        .id_salt("write-inputs")
                        .auto_shrink([false, false])
                        .show(&mut cols[0], |ui| inputs(ui, ws, thinking, &bonsai, now, &mut acts));
                    ScrollArea::vertical()
                        .id_salt("write-result")
                        .auto_shrink([false, false])
                        .show(&mut cols[1], |ui| result(ui, ws, monospace, &mut acts));
                });
            } else {
                ScrollArea::vertical().id_salt("write-narrow").auto_shrink([false, false]).show(ui, |ui| {
                    inputs(ui, ws, thinking, &bonsai, now, &mut acts);
                    ui.add_space(10.0);
                    result(ui, ws, monospace, &mut acts);
                });
            }
        },
    );
    apply(app, ctx, acts);
}

/// Ctrl+Enter writes, Esc cancels (unless it closes a popup or leaves a text field).
fn read_keys(app: &AppState, ctx: &egui::Context, acts: &mut Actions) {
    let esc_cancels = app.write.run.is_some() && app.esc_free;
    ctx.input_mut(|i| {
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter)) {
            acts.write = true;
        }
        if esc_cancels && i.consume_key(Modifiers::NONE, Key::Escape) {
            acts.cancel = true;
        }
    });
}

fn apply(app: &mut AppState, ctx: &egui::Context, mut acts: Actions) {
    let running = app.write.run.is_some();
    if acts.cancel {
        cancel(app);
    }
    if acts.thinking_changed {
        app.save_config();
    }
    if acts.pick && !running {
        acts.dropped.extend(util::pick_images("Add pictures"));
    }
    let added = !acts.dropped.is_empty() && !running;
    if added {
        let left_out = add_pictures(&mut app.write.page.pictures, std::mem::take(&mut acts.dropped));
        if left_out > 0 {
            let text = format!("H3 takes at most {MAX_R2V_REFS} pictures: {left_out} left out");
            app.toast(ToastKind::Warn, text);
        }
    }
    if let Some(i) = acts.remove.filter(|i| !running && *i < app.write.page.pictures.len()) {
        let removed = app.write.page.pictures.remove(i);
        ctx.forget_image(&util::file_uri(&removed.path));
        acts.roles_changed = true;
    }
    if acts.roles_changed {
        guess_roles(&mut app.write.page.pictures);
    }
    if (added || acts.roles_changed) && !running {
        // Describes for a picture that is gone or has another role now are not needed. Nothing is
        // described by itself: a wrongly chosen picture must not start a job (user, 2026-11-17).
        let pictures = &app.write.page.pictures;
        let stale: Vec<JobId> = app
            .write
            .background
            .iter()
            .filter(|d| !pictures.iter().any(|p| p.path == d.path && p.role == d.role))
            .map(|d| d.id)
            .collect();
        for id in stale {
            app.cancel(id);
        }
    }
    if let Some(i) = acts.edited {
        keep_edit(app, i);
    }
    if let Some(i) = acts.redescribe.filter(|_| !running) {
        describe_picture(app, i);
    }
    if acts.write && !running {
        start(app);
    }
    if acts.copy && !app.write.page.written.prompt.trim().is_empty() {
        ctx.copy_text(app.write.page.written.prompt.clone());
        app.toast(ToastKind::Info, "Prompt copied to the clipboard");
    }
    if acts.save_txt && !running {
        save_txt(app);
    }
    if acts.open_fix && !running {
        super::fix_ws::open_from_write(app, None);
    }
    if let Some(ws) = acts.open {
        app.workspace = ws;
    }
    update_activity(app);
}

// --- Inputs ----------------------------------------------------------------------------------

fn inputs(
    ui: &mut Ui,
    ws: &mut WriteState,
    thinking: &mut ThinkingMode,
    bonsai: &BonsaiView,
    now: f64,
    acts: &mut Actions,
) {
    let running = ws.run.is_some();
    ui.add_enabled_ui(!running, |ui| {
        pictures_panel(ui, ws, now, acts);
        let page = &mut ws.page;
        let model = &ws.model;
        widgets::panel(ui, "write-what", "What happens", true, |ui| {
            ui.add(
                TextEdit::multiline(&mut page.action)
                    .id_salt("write-what-text")
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text(format!(
                        "What happens, in your own words - e.g. \"She walks to the window, turns and smiles.\" \
                         Name shots or camera moves if you want them; otherwise {} chooses.",
                        model.mid()
                    )),
            );
        });
        widgets::panel(ui, "write-length", "Length", true, |ui| {
            let labels: Vec<(u32, String)> = LENGTHS.iter().map(|s| (*s, format!("{s} s"))).collect();
            let options: Vec<(u32, &str)> = labels.iter().map(|(s, l)| (*s, l.as_str())).collect();
            ui.horizontal(|ui| {
                ui.set_max_width(300.0);
                widgets::enum_buttons(ui, &mut page.duration_s, &options);
            });
            let seconds = page.duration_s as f32;
            let text = format!(
                "H3 renders {} s ({} frames at 24 fps); the prompt uses that length",
                lengths::format_real(seconds),
                lengths::frames_for_seconds(seconds)
            );
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        });
        widgets::panel(ui, "write-thinking", "Thinking", true, |ui| {
            let before = *thinking;
            ui.horizontal(|ui| {
                ui.set_max_width(300.0);
                widgets::enum_buttons(ui, thinking, &[(ThinkingMode::High, "High"), (ThinkingMode::Off, "Off")]);
            });
            acts.thinking_changed = *thinking != before;
            let text = match *thinking {
                ThinkingMode::High => format!(
                    "{} reasons before it writes (xhigh): the best prompts, 5-18 minutes each. Pictures are \
                     described with it too",
                    model.mid()
                ),
                ThinkingMode::Off => format!("{} writes at once: much faster, less careful", model.mid()),
                other => format!("Thinking {} (set in Settings > Prompt writing)", other.as_str()),
            };
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        });
    });
    main_button(ui, ws, bonsai, now, acts);
}

fn pictures_panel(ui: &mut Ui, ws: &mut WriteState, now: f64, acts: &mut Actions) {
    let count = ws.page.pictures.len();
    let title = match count {
        0 => "Pictures".to_string(),
        n => format!("Pictures  ·  {n}/{MAX_R2V_REFS}"),
    };
    let describing: Vec<&Describing> =
        ws.run.iter().flat_map(|r| r.describes.iter()).chain(ws.background.iter()).collect();
    let note = ws.describe_note.clone();
    let model = ws.model.clone();
    widgets::panel(ui, "write-pictures", &title, true, |ui| {
        for (i, p) in ws.page.pictures.iter_mut().enumerate() {
            let busy = describing.iter().find(|d| d.path == p.path && d.role == p.role).copied();
            picture_card(ui, i, p, busy, &model, now, acts);
            ui.add_space(6.0);
        }
        if let Some(note) = &note {
            ui.label(RichText::new(format!("{} {note}", icons::WARN)).small().color(Palette::WARN));
            ui.add_space(4.0);
        }
        add_tile(ui, count < MAX_R2V_REFS, &model, acts);
    });
}

/// One picture: thumbnail, name, role chip, remove; Bonsai's description under it.
fn picture_card(
    ui: &mut Ui,
    index: usize,
    p: &mut Picture,
    describing: Option<&Describing>,
    model: &ModelName,
    now: f64,
    acts: &mut Actions,
) {
    egui::Frame::new()
        .fill(CARD_FILL)
        .stroke(Stroke::new(1.0_f32, CARD_LINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                thumbnail(ui, &p.path);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let name = RichText::new(format!("Picture {}", index + 1)).font(theme::semibold(13.0));
                        ui.label(name.color(Palette::TEXT));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::icon_button(ui, icons::TRASH, "Remove this picture").clicked() {
                                acts.remove = Some(index);
                            }
                        });
                    });
                    if role_chip(ui, index, p) {
                        acts.roles_changed = true;
                    }
                    let name = RichText::new(file_name(&p.path)).small().color(Palette::TEXT_FAINT);
                    ui.add(egui::Label::new(name).truncate()).on_hover_text(p.path.display().to_string());
                });
            });
            description_row(ui, index, p, describing, model, now, acts);
        });
}

fn thumbnail(ui: &mut Ui, path: &Path) {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(THUMB, THUMB), Sense::hover());
    let radius = CornerRadius::same(6);
    ui.painter().rect_filled(rect, radius, Palette::INPUT);
    if path.is_file() {
        common::paint_cover(ui, &util::file_uri(path), rect, radius);
        resp.on_hover_text(path.display().to_string());
    } else {
        let painter = ui.painter();
        painter.text(rect.center(), Align2::CENTER_CENTER, icons::WARN, FontId::proportional(22.0), Palette::WARN);
        resp.on_hover_text(format!("File not found:\n{}", path.display()));
    }
}

/// The role dropdown (true when the user changed it). "Guess for me" hands it back to the guess.
fn role_chip(ui: &mut Ui, index: usize, p: &mut Picture) -> bool {
    let mut changed = false;
    let mut text = format!("{} {}", common::role_icon(p.role), role_name(p.role));
    if !p.role_by_hand {
        text.push_str("  (guessed)");
    }
    egui::ComboBox::from_id_salt(("write-role", index))
        .width(170.0)
        .selected_text(RichText::new(text).small())
        .show_ui(ui, |ui| {
            if ui.selectable_label(!p.role_by_hand, "Guess for me").clicked() {
                p.role_by_hand = false;
                changed = true;
            }
            for (role, name) in ROLES {
                let label = format!("{} {name}", common::role_icon(role));
                if ui.selectable_label(p.role_by_hand && p.role == role, label).on_hover_text(role.label()).clicked() {
                    p.role = role;
                    p.role_by_hand = true;
                    changed = true;
                }
            }
        })
        .response
        .on_hover_text("What this picture gives the video");
    changed
}

/// A describe in progress, like the prompt while it is written: what the model does now (starting,
/// reading the picture, writing), for how long and about how fast, then the text as it
/// comes (the last lines of it).
fn live_describe(ui: &mut Ui, d: &Describing, model: &ModelName, now: f64) {
    let secs = widgets::fmt_secs((now - d.started).max(0.0) as u64);
    let step = if d.phase.trim().is_empty() { "Waiting...".to_string() } else { d.phase.clone() };
    let speed = d.speed(now).map(|s| format!("  ·  ~{s:.0} tok/s")).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.add(egui::Spinner::new().size(12.0));
        let text = format!("{}  {step}  {secs}{speed}", model.fill("{model} is describing it:"));
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM))
            .on_hover_text("The speed is estimated from the text so far; the exact one shows when it is done");
    });
    let text = d.live.trim();
    if !text.is_empty() {
        // The end of what it wrote, so the newest words stay in view.
        let tail: String = {
            let chars: Vec<char> = text.chars().collect();
            let from = chars.len().saturating_sub(LIVE_TAIL_CHARS);
            let mut tail: String = chars[from..].iter().collect();
            if from > 0 {
                tail.insert_str(0, "... ");
            }
            tail
        };
        egui::Frame::new()
            .fill(Palette::INPUT)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::same(6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(tail).small().color(Palette::TEXT_DIM));
            });
    }
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
}

/// How much of a describe's text the picture shows while it is written.
const LIVE_TAIL_CHARS: usize = 700;

/// The description (folded; open, it can be edited), "Describe again", or what happens to a
/// picture not described.
fn description_row(
    ui: &mut Ui,
    index: usize,
    p: &mut Picture,
    describing: Option<&Describing>,
    model: &ModelName,
    now: f64,
    acts: &mut Actions,
) {
    let dim = |text: &str| RichText::new(text).small().color(Palette::TEXT_FAINT);
    if let Some(d) = describing {
        live_describe(ui, d, model, now);
    } else if p.described() {
        let id = ui.make_persistent_id(("write-description", index));
        let title = match (&p.made, p.edited) {
            (_, true) => "Description (edited)".to_string(),
            (Some(made), false) => format!("Description · {made}"),
            (None, false) => format!("{}'s description", model),
        };
        let edited = p.edited;
        egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, false)
            .show_header(ui, |ui| {
                ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let tip = if edited {
                        "Ask {model} for a new description of this picture: it replaces your edit"
                    } else {
                        "Ask {model} for a new description of this picture (the saved one is kept for this file and \
                         role until then; after switching models, this gives the new model's)"
                    };
                    let again =
                        ui.small_button(format!("{} Describe again", icons::RESTART)).on_hover_text(model.fill(tip));
                    if again.clicked() {
                        acts.redescribe = Some(index);
                    }
                });
            })
            .body(|ui| {
                let edit = ui.add(
                    TextEdit::multiline(&mut p.description)
                        .id_salt(("write-description-text", index))
                        .desired_rows(4)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Small),
                );
                if edit.changed() {
                    p.edited = true;
                }
                if edit.lost_focus() && p.edited {
                    acts.edited = Some(index);
                }
                ui.label(dim(&model.fill(
                    "Correct anything {model} got wrong: the prompt is written from this text, and your edit comes \
                     back for this picture in this role",
                )));
            });
    } else {
        ui.horizontal(|ui| {
            let text = match p.described_as {
                Some(old) if !p.description.trim().is_empty() => {
                    format!("Described as {}: not yet for its new role", role_name(old))
                }
                _ => "Not described yet".to_string(),
            };
            ui.label(dim(&text));
            let tip = model.fill(
                "{model} describes it now - instantly when this file was described for this role before \
                 (Write prompt also describes it first)",
            );
            if ui.small_button("Describe now").on_hover_text(tip).clicked() {
                acts.redescribe = Some(index);
            }
        });
    }
}

/// "Add pictures" (click to pick; pictures dropped anywhere on the page land here too).
fn add_tile(ui: &mut Ui, room: bool, model: &ModelName, acts: &mut Actions) {
    let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), Sense::click());
    let accent = theme::accent(ui.ctx());
    let hot = room && (resp.hovered() || hovering);
    let color = if hot { accent } else { Palette::TEXT_DIM };
    ui.painter().rect_filled(rect, CornerRadius::same(8), Palette::INPUT);
    let stroke = if hot { Stroke::new(1.5_f32, accent) } else { Stroke::new(1.0_f32, Palette::OUTLINE) };
    ui.painter().rect_stroke(rect, CornerRadius::same(8), stroke, egui::StrokeKind::Inside);
    let text = if room {
        format!("{}  Add pictures  ·  or drop them here", icons::ADD)
    } else {
        format!("H3 takes at most {MAX_R2V_REFS} pictures")
    };
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(13.0), color);
    let tip =
        model.fill("A person, a place, an outfit... {model} describes each picture once; the role says what it gives");
    if room && resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        acts.pick = true;
    }
}

/// The main button (Cancel while running) and the status line under it.
fn main_button(ui: &mut Ui, ws: &WriteState, bonsai: &BonsaiView, now: f64, acts: &mut Actions) {
    ui.add_space(2.0);
    match &ws.run {
        Some(run) => {
            let cancel = egui::Button::new(format!("{} Cancel", icons::STOP))
                .min_size(egui::vec2(ui.available_width(), 34.0))
                .corner_radius(CornerRadius::same(9));
            if ui.add_enabled(!run.cancel_requested, cancel).on_hover_text("Stop (Esc)").clicked() {
                acts.cancel = true;
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(14.0));
                ui.label(RichText::new(run.status_text(now)).color(Palette::TEXT_DIM));
            });
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        None => {
            let missing = page_missing(&ws.page);
            let enabled = missing.is_none() && bonsai.can_run;
            let resp = widgets::primary_button(ui, &format!("{}  Write prompt", icons::WRITE), enabled);
            if resp.on_hover_text("Describe the pictures, write the prompt, check it (Ctrl+Enter)").clicked() {
                acts.write = true;
            }
            ui.add_space(4.0);
            if let Some(error) = &ws.error {
                common::icon_line(ui, icons::WARN, Palette::WARN, error);
            } else if let Some(text) = missing {
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            } else if let Some(hint) = &bonsai.hint {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&hint.text).small().color(hint.color));
                    if let Some(page) = hint.open {
                        if ui.small_button(format!("Open {}", page.label())).clicked() {
                            acts.open = Some(page);
                        }
                    }
                });
            }
        }
    }
}

// --- Result ----------------------------------------------------------------------------------

fn result(ui: &mut Ui, ws: &mut WriteState, monospace: bool, acts: &mut Actions) {
    let running = ws.run.as_ref();
    let w = &ws.page.written;
    // While a run writes, its stream; the first answer stays while its fix starts.
    let shown: &str = match running {
        Some(run) if ws.stream.is_empty() && run.stage == Stage::Fix => &w.prompt,
        Some(_) => &ws.stream,
        None => &w.prompt,
    };
    let has_prompt = !shown.trim().is_empty();
    let idle = running.is_none();
    widgets::card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new("Prompt").font(theme::semibold(14.0)).color(Palette::TEXT));
            match (&w.lint, running) {
                (_, Some(_)) => {
                    ui.add(egui::Spinner::new().size(12.0));
                }
                (Some(report), None) if has_prompt => {
                    widgets::badge(ui, &format!("score {}", report.score), common::score_color(report))
                        .on_hover_text(report.summary());
                    let words = common::thousands(report.word_count as u64);
                    ui.label(RichText::new(format!("{words} words")).small().color(Palette::TEXT_DIM));
                    if let Some(shots) = shots_text(report) {
                        ui.label(RichText::new(format!("· {shots}")).small().color(Palette::TEXT_DIM))
                            .on_hover_text(format!("The shots {} chose for what happens", ws.model.mid()));
                    }
                }
                _ => {}
            }
        });
        ui.add_space(6.0);
        if !has_prompt && idle {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                let text = "The prompt appears here: add pictures, say what happens, press Write prompt.";
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
            });
            ui.add_space(30.0);
            return;
        }
        let jump = ws.jump_to_line.take().filter(|_| idle);
        prompt_view(ui, shown, monospace, running.is_some(), jump, &ws.model);
        ui.add_space(6.0);
        ui.add_enabled_ui(idle && has_prompt, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button(format!("{} Copy", icons::COPY)).on_hover_text("Copy the prompt").clicked() {
                    acts.copy = true;
                }
                let save = ui.button(format!("{} Save .txt", icons::SAVE));
                if save.on_hover_text("Save the prompt as a .txt file for ComfyUI").clicked() {
                    acts.save_txt = true;
                }
                let fix = ui.button(format!("{} Fix...", icons::FIX));
                if fix.on_hover_text("Fix it in the Fix workspace: every fix becomes a version").clicked() {
                    acts.open_fix = true;
                }
                if let Some(id) = &w.history_id {
                    let text = RichText::new(format!("{} History {id}", icons::HISTORY)).small();
                    ui.label(text.color(Palette::TEXT_FAINT)).on_hover_text("Saved in History under this id");
                }
            });
        });
    });
    if idle {
        if let Some(line) = check_panel(ui, w) {
            ws.jump_to_line = Some(line);
        }
    }
}

/// The prompt, read-only and selectable (sections and tags coloured); `jump` selects a line.
fn prompt_view(ui: &mut Ui, text: &str, monospace: bool, running: bool, jump: Option<usize>, model: &ModelName) {
    let id = egui::Id::new("write-prompt-view");
    if let Some((start, end)) = jump.and_then(|line| line_char_range(text, line)) {
        let mut state = TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
        state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(start),
            egui::text::CCursor::new(end),
        )));
        state.store(ui.ctx(), id);
        ui.memory_mut(|m| m.request_focus(id));
    }
    let style = if monospace { TextStyle::Monospace } else { TextStyle::Body };
    let font = ui.style().text_styles.get(&style).cloned().unwrap_or_default();
    let accent = theme::accent(ui.ctx());
    let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
        let mut job = widgets::prompt_layout(text, font.clone(), accent);
        job.wrap.max_width = wrap_width;
        ui.fonts(|f| f.layout_job(job))
    };
    let height = (ui.available_height() - 260.0).clamp(240.0, 900.0);
    ScrollArea::vertical()
        .id_salt("write-prompt-scroll")
        .max_height(height)
        .auto_shrink([false, true])
        .stick_to_bottom(running)
        .show(ui, |ui| {
            let mut shown = text;
            TextEdit::multiline(&mut shown)
                .id(id)
                .font(style)
                .layouter(&mut layouter)
                .desired_rows(12)
                .desired_width(f32::INFINITY)
                .background_color(Palette::INPUT)
                .hint_text(model.fill("Waiting for {model}..."))
                .show(ui);
        });
}

/// The check: the note of an automatic fix, then the issues (worst first). Returns the line of
/// a clicked issue.
fn check_panel(ui: &mut Ui, w: &Written) -> Option<usize> {
    let report = w.lint.as_ref().filter(|_| !w.prompt.trim().is_empty())?;
    let (errors, warnings) = (report.errors(), report.warnings());
    let title = format!(
        "Check  ·  score {}  ·  {}, {}",
        report.score,
        common::plural(errors, "error", "errors"),
        common::plural(warnings, "warning", "warnings")
    );
    let mut jump = None;
    ui.add_space(8.0);
    widgets::panel(ui, "write-check", &title, true, |ui| {
        if !w.note.is_empty() {
            common::icon_line(ui, icons::INFO, Palette::TEXT_DIM, &w.note);
        }
        if let Some(ctx) = &w.ctx {
            ui.label(RichText::new(common::context_line(ctx)).small().color(Palette::TEXT_FAINT));
        }
        if report.issues.is_empty() {
            common::icon_line(ui, icons::CHECK, Palette::OK, "No problems found.");
        }
        let mut issues: Vec<&LintIssue> = report.issues.iter().collect();
        issues.sort_by_key(|i| (i.severity, i.line.unwrap_or(usize::MAX)));
        for (i, issue) in issues.into_iter().enumerate() {
            if common::issue_row(ui, i, issue) {
                jump = issue.line;
            }
        }
        if errors > 0 {
            let text = "Errors left: Fix... takes the prompt to the Fix workspace";
            common::icon_line(ui, icons::FIX, widgets::severity_color(Severity::Error), text);
        }
    });
    jump
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A describe's text streams in; each request of it is a paragraph; the speed is estimated from
    /// the text of the current request.
    #[test]
    fn a_describe_streams_like_a_prompt() {
        let mut d = Describing::new(7, PathBuf::from("her.png"), RefRole::PersonAndPlace, 10.0);
        let phase_ev = |p: &str| Event::JobPhase { id: 7, phase: p.to_string() };
        let delta = |c: &str| Event::JobDelta { id: 7, reasoning: String::new(), content: c.to_string() };
        d.on_event(&phase_ev("Starting Bonsai..."), 10.5);
        assert!(d.phase.starts_with("Starting") && d.live.is_empty());
        d.on_event(&phase_ev(phase::PROMPT), 30.0);
        d.on_event(&phase_ev(phase::WRITING), 40.0);
        assert_eq!(d.speed(40.0), None, "no text yet");
        d.on_event(&delta("a 25-year-old woman "), 40.0);
        d.on_event(&delta("with long black hair"), 42.0);
        let speed = d.speed(42.0).expect("speed");
        assert!((speed - 40.0 / 4.0 / 2.0).abs() < 0.01, "{speed}");
        // The pose question: a new paragraph, the speed counts from its own text.
        d.on_event(&phase_ev(phase::PROMPT), 43.0);
        assert_eq!(d.speed(44.0), None);
        d.on_event(&delta("BODY: standing"), 44.0);
        assert_eq!(d.live, "a 25-year-old woman with long black hair\n\nBODY: standing");
        assert_eq!(d.phase, phase::PROMPT);
    }
}
