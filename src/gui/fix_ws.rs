//! Fix workspace: a prompt and its fixes as versions.
//!
//! v1 is the prompt as it came in: from Write (its Fix... button), from History (the
//! entry and the fixes before it that are still saved) or pasted. Every fix makes a new version
//! from the selected one, so a version can be fixed further, compared with the others or taken
//! back to Write. The fixes of a version's line go along with a new fix (see
//! `writer::build_messages`), so a version that Bonsai writes again whole (after a fix came back
//! cut off) keeps them.
//!
//! Left: the timeline of versions (score, fix, time; the running fix at the end). Centre: the
//! selected version (the fix that made it, the prompt with its sections and tags coloured). Right:
//! its check with Fix from check, the fixes of the library, what Bonsai sees with a fix (the
//! request's pictures and one still per shot of its video, or ones added here: "Show Bonsai")
//! and a field for your own.
//!
//! A fix is planned first ([`planning`]): Bonsai says what it understood and where it would
//! change what, the user agrees, edits or plans again, and only then is the prompt changed.
//! "Fix now" skips the plan.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};

use bh3::config::{AppConfig, FixMethod};
use bh3::diff::{self, Change, Part};
use bh3::gen::{self, GenParams, ImageAttachment, ThinkingMode};
use bh3::history::HistoryEntry;
use bh3::lengths;
use bh3::library::Library;
use bh3::lint::{self, LintContext, LintIssue, LintReport};
use bh3::lora::{self, Lora, LoraList};
use bh3::request::{self, IMAGE_SECONDS, IMAGE_TOKENS};
use bh3::runtime::ModelName;
use bh3::service::{phase, Command, Event, JobId, JobKind};
use bh3::video::{self, VideoRole};
use bh3::writer::{self, Shown, WriteJob, WriteOutcome};
use eframe::egui::{
    self, text::LayoutJob, Align, Color32, CornerRadius, FontId, Key, KeyboardShortcut, Layout, Margin, Modifiers,
    RichText, ScrollArea, Sense, Stroke, TextEdit, TextFormat, Ui,
};

use super::app::{AppState, ToastKind, Workspace};
use super::prompt_common::{self, SentRequest};
use super::theme::{self, Palette};
use super::util;
use super::video_panel;
use super::widgets::{self, icons};
use super::write;

pub(crate) mod planning;
mod render;

/// The fix offered while the video is shown: every shot checked against its still.
const MATCH_VIDEO: &str = "Compare every [Shot N] with the frames of <Video 1> shot N above. Where the prompt says \
     something else, correct the shot size, the camera angle and height, the camera move, which way she faces, her \
     pose and her movement. Keep her looks and clothes from <Picture 1>, the cut times, the LoRA phrases and every \
     other word.";
/// The fix offered while her picture is shown: her definition checked against it.
const MATCH_PICTURE: &str = "Compare <Subject 1> with <Picture 1> above: correct her hair, face, figure and every \
     garment where the prompt says something else, everywhere she is described. Keep the shots as they are.";

/// Id of the field for your own fix (Ctrl+Enter there sends it).
const FIX_FIELD: &str = "fix-own-fix";
/// Diameter of the score rings in the timeline.
const RING: f32 = 36.0;

/// One version of the prompt.
#[derive(Clone, Debug)]
struct Version {
    prompt: String,
    /// The fix that made it (`None` for v1).
    fix: Option<String>,
    /// Index of the version it was made from (`None` for v1).
    parent: Option<usize>,
    /// What it is checked against (a fix can change the length or the kind).
    ctx: LintContext,
    lint: LintReport,
    history_id: Option<String>,
    /// When it was made (`14:32`), or the date of a History entry.
    time: String,
    /// Bonsai stopped at its token limit: the prompt may be cut off.
    at_limit: bool,
    /// Words removed and added against the version it was made from.
    delta: Option<(usize, usize)>,
    /// What a two-step fix listed to change before it wrote this version.
    edits: Option<String>,
}

impl Version {
    fn new(prompt: &str, ctx: LintContext, history_id: Option<String>) -> Self {
        let prompt = prompt.trim().to_string();
        let lint = lint::lint(&prompt, &ctx);
        let time = chrono::Local::now().format("%H:%M").to_string();
        Self { prompt, fix: None, parent: None, ctx, lint, history_id, time, at_limit: false, delta: None, edits: None }
    }

    /// This version made from `parent` (the version at that index, `of`) by `fix`.
    fn made_from(mut self, parent: usize, of: &Version, fix: Option<String>) -> Self {
        self.parent = Some(parent);
        self.fix = fix;
        self.delta = Some(diff::word_counts(&diff::word_diff(&of.prompt, &self.prompt)));
        self
    }
}

/// A fix Bonsai is writing.
struct FixJob {
    id: JobId,
    /// The version it fixes.
    from: usize,
    fix: String,
    job: WriteJob,
    /// The answer so far.
    streamed: String,
    /// Bonsai's thinking so far.
    reasoning: String,
    /// A two-step fix's list of what to change, once its second step runs.
    plan: Option<String>,
    /// The step of a two-step fix (1 or 2), `None` for a one-step fix.
    step: Option<u8>,
    phase: String,
    /// `AppState::time` when it was sent.
    started: f64,
    cancel_requested: bool,
    /// The step of an agreed plan it writes in (step, steps, title), when the plan has more.
    plan_step: Option<(usize, usize, String)>,
}

#[derive(Default)]
pub struct FixState {
    versions: Vec<Version>,
    /// The version shown (index into `versions`).
    selected: usize,
    /// The running fix is shown instead of a version.
    show_job: bool,
    /// What v1 was written from, with the fixes behind it (`None`: a pasted prompt).
    source: Option<SentRequest>,
    fix_text: String,
    focus_fix: bool,
    /// The paste field of the empty workspace.
    paste: String,
    job: Option<FixJob>,
    /// The sample versions of `BH3_DEMO=1` were put in.
    demo_loaded: bool,
    /// The centre shows the changes against another version instead of the prompt.
    show_changes: bool,
    /// The version the changes are against (`None`: the one it was made from).
    compare_with: Option<usize>,
    /// The last diff: (older, newer) and its parts.
    diff: Option<((usize, usize), Vec<Part>)>,
    /// The saved LoRAs (`loras.json`), read when the LoRAs card is first shown.
    saved_loras: Option<LoraList>,
    /// The saved LoRA picked in the LoRAs card's Add list.
    lora_pick: String,
    /// What Bonsai can see with a fix.
    show: ShowState,
    /// A fix being planned before it is made.
    planning: Option<planning::Planning>,
    /// The steps of the agreed plan still to write in, each on the version the one before made.
    plan_steps: VecDeque<planning::PlanStep>,
    /// A ComfyUI render of the prompt beside the video it copies ([`render`]).
    render: render::RenderCheck,
    /// The centre shows the render instead of the version.
    render_view: bool,
    /// The name texts use for the model ([`AppState::model_name`], set every frame).
    model: ModelName,
}

/// What can be shown to Bonsai with a fix: the pictures and the video of the request the prompt
/// came from, and ones added here. What is ticked goes with every fix ([`ShowState::shown`]).
#[derive(Default)]
struct ShowState {
    pictures: Vec<ShowPicture>,
    video: Option<ShowVideo>,
}

/// A picture that can be shown with a fix.
struct ShowPicture {
    path: PathBuf,
    /// What it is for Bonsai, e.g. `<Picture 1> (Person + place)`.
    label: String,
    /// About what it costs ([`gen::image_tokens`]).
    tokens: u32,
    on: bool,
}

/// The reference video, shown as one still per shot of the clip (its frames from the shot's
/// start, middle and end).
struct ShowVideo {
    path: PathBuf,
    role: VideoRole,
    /// The request's shot starts (`None`: ffmpeg finds the cuts).
    starts: Option<Vec<f32>>,
    /// The clip's real length: shots after it are not in the prompt.
    clip_s: f32,
    /// (start, end, still) of the clip's shots, once made.
    stills: Vec<(f32, f32, PathBuf)>,
    /// About what the stills cost together.
    tokens: u32,
    on: bool,
    /// The ffmpeg job that makes the stills (it reuses stills made before).
    scan: Option<JobId>,
    error: Option<String>,
}

impl ShowState {
    /// The pictures (those with a file) and the video of the request behind v1, none ticked.
    fn of(source: Option<&SentRequest>) -> Self {
        let Some(spec) = source.and_then(|s| s.spec.as_ref()) else {
            return Self::default();
        };
        let pictures = spec
            .refs
            .iter()
            .take(request::max_refs(spec.mode))
            .enumerate()
            .filter_map(|(i, r)| {
                Some(ShowPicture::new(r.image_path.clone()?, format!("<Picture {}> ({})", i + 1, r.role.label())))
            })
            .collect();
        let clip_s = clip_length(spec.duration_s);
        let video = spec.used_video().and_then(|v| {
            let starts = Some(v.starts()).filter(|s| !s.is_empty());
            Some(ShowVideo::new(v.path.clone()?, v.role, starts, clip_s))
        });
        Self { pictures, video }
    }

    /// The pictures and stills ticked, and about what they cost.
    fn ticked(&self) -> (usize, u32) {
        let pictures = self.pictures.iter().filter(|p| p.on);
        let video = self.video.as_ref().filter(|v| v.on);
        let count = pictures.clone().count() + video.map_or(0, |v| v.stills.len());
        (count, pictures.map(|p| p.tokens).sum::<u32>() + video.map_or(0, |v| v.tokens))
    }

    /// Why a fix cannot show the ticked video yet.
    fn waiting(&self) -> Option<String> {
        let v = self.video.as_ref().filter(|v| v.on)?;
        match (&v.error, v.scan) {
            (Some(e), _) => Some(format!("The video's stills could not be made ({e}): untick the video")),
            (None, Some(_)) => Some("Wait until ffmpeg has made the video's stills".to_string()),
            (None, None) if v.stills.is_empty() => Some("The video has no stills: untick it and tick it again".into()),
            _ => None,
        }
    }

    /// What is ticked, read for Bonsai: the pictures in order, then the video's shots. Pictures in
    /// `skip` (sent with the request already) are left out.
    fn shown(&self, skip: &[PathBuf]) -> Result<Vec<Shown>, String> {
        if let Some(why) = self.waiting() {
            return Err(why);
        }
        let read = |path: &Path| ImageAttachment::from_file(path).map_err(|e| format!("{e:#}"));
        let mut out = Vec::new();
        for p in self.pictures.iter().filter(|p| p.on && !skip.contains(&p.path)) {
            out.push(Shown { label: p.label.clone(), image: read(&p.path)? });
        }
        if let Some(v) = self.video.as_ref().filter(|v| v.on) {
            for (i, (start, end, still)) in v.stills.iter().enumerate() {
                out.push(Shown { label: video::still_label(v.role, i + 1, *start, *end), image: read(still)? });
            }
        }
        Ok(out)
    }
}

impl ShowPicture {
    fn new(path: PathBuf, label: String) -> Self {
        let tokens = gen::image_tokens(&path).unwrap_or(IMAGE_TOKENS as u32);
        Self { path, label, tokens, on: false }
    }
}

impl ShowVideo {
    fn new(path: PathBuf, role: VideoRole, starts: Option<Vec<f32>>, clip_s: f32) -> Self {
        Self { path, role, starts, clip_s, stills: Vec::new(), tokens: 0, on: false, scan: None, error: None }
    }
}

/// The real length of a clip of `duration_s` (unlimited for 0).
fn clip_length(duration_s: u32) -> f32 {
    match duration_s {
        0 => f32::INFINITY,
        d => lengths::real_seconds(d as f32),
    }
}

impl FixState {
    /// Start over with `prompt` as v1.
    fn start(&mut self, prompt: &str, ctx: LintContext, source: Option<SentRequest>, history_id: Option<String>) {
        self.versions = vec![Version::new(prompt, ctx, history_id)];
        self.selected = 0;
        self.show_job = false;
        self.compare_with = None;
        self.diff = None;
        self.show = ShowState::of(source.as_ref());
        self.source = source;
        self.fix_text.clear();
        self.plan_steps.clear();
    }

    /// The version with this prompt (the latest one first).
    fn find(&self, prompt: &str) -> Option<usize> {
        self.versions.iter().rposition(|v| v.prompt.trim() == prompt.trim())
    }

    /// The version the selected one is compared with: the chosen one, else the one it was made
    /// from (`None` for v1 without a choice).
    fn compared(&self) -> Option<usize> {
        self.compare_with
            .filter(|c| *c != self.selected && *c < self.versions.len())
            .or_else(|| self.versions.get(self.selected).and_then(|v| v.parent))
    }

    /// The changes from the compared version to the selected one (worked out once per pair).
    fn changes(&mut self) -> Option<&[Part]> {
        let pair = (self.compared()?, self.selected);
        if self.diff.as_ref().is_none_or(|(p, _)| *p != pair) {
            let parts = diff::word_diff(&self.versions[pair.0].prompt, &self.versions[pair.1].prompt);
            self.diff = Some((pair, parts));
        }
        self.diff.as_ref().map(|(_, parts)| parts.as_slice())
    }

    /// The versions of `index`'s line, v1 first.
    fn line_of(&self, index: usize) -> Vec<usize> {
        let mut line = Vec::new();
        let mut at = Some(index);
        while let Some(i) = at.filter(|i| *i < self.versions.len() && !line.contains(i)) {
            line.push(i);
            at = self.versions[i].parent;
        }
        line.reverse();
        line
    }

    /// The fixes behind version `index`, oldest first: those before v1, then the ones of its line.
    fn fixes_of(&self, index: usize) -> Vec<String> {
        let mut fixes = self.source.as_ref().map(|s| s.fixes.clone()).unwrap_or_default();
        fixes.extend(self.line_of(index).into_iter().filter_map(|i| self.versions[i].fix.clone()));
        fixes
    }

    /// What version `index` was written from: v1's request with the fixes behind `index`
    /// (`None` for a pasted prompt that no fix has touched).
    fn sent_of(&self, index: usize) -> Option<SentRequest> {
        let fixes = self.fixes_of(index);
        let mut sent = match &self.source {
            Some(source) => source.clone(),
            None if fixes.is_empty() => return None,
            None => SentRequest::pasted(self.versions[index].ctx.clone()),
        };
        sent.fixes = fixes;
        Some(sent)
    }

    /// The job that fixes version `index` with `fix`.
    fn job_for(&self, index: usize, fix: String, params: GenParams) -> WriteJob {
        let v = &self.versions[index];
        let sent = self.sent_of(index);
        prompt_common::followup_job(sent.as_ref(), &v.prompt, v.ctx.clone(), v.history_id.clone(), fix, params)
    }

    /// A finished fix: its answer becomes the newest version (selected). Returns the toasts.
    fn finish(&mut self, job: FixJob, outcome: &WriteOutcome) -> Vec<(ToastKind, String)> {
        self.show_job = false;
        let result = &outcome.result;
        let max_tokens = job.job.params.max_tokens;
        if result.cancelled {
            return vec![(ToastKind::Info, "Fix cancelled".to_string())];
        }
        if outcome.prompt.trim().is_empty() {
            let mut text = format!("{} answered without a prompt", self.model);
            if result.finish_reason == "length" {
                text.push_str(&format!(
                    " (it used all {max_tokens} tokens: raise Max tokens in Settings > Prompt writing > Fixes)"
                ));
            }
            return vec![(ToastKind::Warn, text)];
        }
        let at_limit = result.finish_reason == "length";
        let mut version = Version::new(&outcome.prompt, writer::lint_context_for(&job.job), None);
        version.lint = outcome.lint.clone();
        version.history_id = outcome.history_id.clone();
        version.at_limit = at_limit;
        version.edits = outcome.edits.clone();
        let version = version.made_from(job.from, &self.versions[job.from], Some(job.fix.clone()));
        self.versions.push(version);
        self.selected = self.versions.len() - 1;
        let kind = if outcome.lint.errors() > 0 { ToastKind::Warn } else { ToastKind::Ok };
        let mut toasts = vec![(kind, format!("v{} written - score {}", self.versions.len(), outcome.lint.score))];
        if at_limit {
            toasts.push((
                ToastKind::Warn,
                format!(
                    "{} stopped at the {max_tokens} token limit: the prompt may be cut off (raise Max tokens)",
                    self.model
                ),
            ));
        }
        toasts
    }
}

// ---------------------------------------------------------------------------------------------
// Ways in
// ---------------------------------------------------------------------------------------------

/// Write's Fix... button: the prompt on the page becomes v1 (or, when it is one of
/// the versions here, that version is selected), and `fix` is sent at once.
pub fn open_from_write(app: &mut AppState, fix: Option<String>) {
    let Some(h) = write::handoff(app) else {
        return;
    };
    app.workspace = Workspace::Fix;
    if app.fix.job.is_some() {
        app.toast(ToastKind::Warn, "A fix is still being written: wait for it or cancel it first");
        return;
    }
    match app.fix.find(&h.prompt) {
        Some(i) => {
            app.fix.selected = i;
            app.fix.show_job = false;
        }
        None => app.fix.start(&h.prompt, h.ctx, h.sent, h.history_id),
    }
    // A fix from Write is planned first, like one typed here.
    if let Some(fix) = fix {
        let from = app.fix.selected;
        if app.config.fix_plan_first {
            planning::start(app, from, fix);
        } else {
            start_fix(app, from, fix, None, None);
        }
    }
}

/// History's Open in Fix: `chain` (oldest first: the entry and the fixes before it that History
/// still has) becomes the versions, the last one selected.
pub fn open_entries(app: &mut AppState, chain: &[HistoryEntry]) {
    let Some(first) = chain.first() else {
        return;
    };
    app.workspace = Workspace::Fix;
    if app.fix.job.is_some() {
        app.toast(ToastKind::Warn, "A fix is still being written: wait for it or cancel it first");
        return;
    }
    let fs = &mut app.fix;
    fs.start(
        &first.output,
        writer::entry_lint_context(first),
        Some(SentRequest::of_entry(first)),
        Some(first.id.clone()),
    );
    fs.versions[0].time = first.short_date();
    for (i, entry) in chain.iter().enumerate().skip(1) {
        let mut v = Version::new(&entry.output, writer::entry_lint_context(entry), Some(entry.id.clone()));
        v.time = entry.short_date();
        let v = v.made_from(i - 1, &fs.versions[i - 1], entry.fix_text().map(str::to_string));
        fs.versions.push(v);
    }
    fs.selected = fs.versions.len() - 1;
}

/// A prompt from elsewhere (the Review workspace) becomes v1, checked as an r2v prompt, with `fix`
/// in the field to read and send.
pub fn open_prompt(app: &mut AppState, prompt: &str, fix: String) {
    app.workspace = Workspace::Fix;
    if app.fix.job.is_some() {
        app.toast(ToastKind::Warn, "A fix is still being written: wait for it or cancel it first");
        return;
    }
    let selected = app.fix.find(prompt);
    match selected {
        Some(i) => {
            app.fix.selected = i;
            app.fix.show_job = false;
        }
        None => app.fix.start(prompt, LintContext::default(), None, None),
    }
    app.fix.fix_text = fix;
    app.fix.focus_fix = true;
}

/// The pasted prompt becomes v1, checked as an r2v prompt.
fn start_pasted(app: &mut AppState) {
    let text = app.fix.paste.trim().to_string();
    if text.is_empty() {
        return;
    }
    app.fix.start(&text, LintContext::default(), None, None);
    app.fix.paste.clear();
}

// ---------------------------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------------------------

/// Send `fix` on version `from`.
/// Send `fix` on version `from`; `triggers`: the LoRA triggers the new version is checked for (a
/// LoRA added or taken out), else the version's own.
/// Make a new version from `from` by `fix`. `edits`: the agreed plan's changes, written in at
/// once (the prompt is written again with these edits only).
fn start_fix(app: &mut AppState, from: usize, fix: String, triggers: Option<Vec<String>>, edits: Option<String>) {
    let fix = fix.trim().to_string();
    if fix.is_empty() || app.fix.job.is_some() || from >= app.fix.versions.len() {
        return;
    }
    if let Some(why) = prompt_common::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let mut job = fix_job(&app.fix, &app.config, from, fix.clone());
    let planned = edits.filter(|e| !e.trim().is_empty());
    if let Some(edits) = &planned {
        // The plan worked the changes out: writing them in needs no thinking (with the fix's own
        // thinking it took minutes and ran the GPU at 89 °C).
        let apply = GenParams { thinking: ThinkingMode::Off, ..app.config.fix_params() };
        job = job.focused(apply);
        if let Some(focused) = job.focused.as_mut() {
            focused.edits = Some(edits.clone());
        }
    }
    job.save_history = app.config.save_history;
    if let Some(triggers) = triggers {
        job.lint_ctx.lora_triggers = triggers;
    }
    // What "Show Bonsai" has ticked goes along; a picture the request sends already is not sent twice.
    let sent: Vec<PathBuf> = job.images.iter().filter_map(|i| i.path.clone()).collect();
    match app.fix.show.shown(&sent) {
        Ok(shown) => job.shown = shown,
        Err(why) => {
            app.toast(ToastKind::Warn, why);
            return;
        }
    }
    if !job.shown.is_empty() && app.status.props.as_ref().is_some_and(|p| !p.vision) {
        let text = format!(
            "{} runs without its vision projector (mmproj) and cannot see pictures: untick them",
            app.model_name()
        );
        app.toast(ToastKind::Warn, text);
        return;
    }
    let shown = job.shown.len();
    let step = job.focused.is_some().then_some(if planned.is_some() { 2 } else { 1 });
    let id = app.submit(JobKind::Write(job.clone()));
    let started = app.time;
    let fs = &mut app.fix;
    if fs.fix_text.trim() == fix {
        fs.fix_text.clear();
    }
    fs.job = Some(FixJob {
        id,
        from,
        fix,
        job,
        streamed: String::new(),
        reasoning: String::new(),
        plan: planned,
        step,
        phase: match shown {
            0 => "Sending...".to_string(),
            1 => "Sending 1 picture...".to_string(),
            n => format!("Sending {n} pictures..."),
        },
        started,
        cancel_requested: false,
        plan_step: None,
    });
    fs.show_job = true;
}

/// Write in step `at` of `total` of an agreed plan on version `from`. False when it was not sent.
fn start_plan_step(app: &mut AppState, from: usize, step: planning::PlanStep, at: usize, total: usize) -> bool {
    start_fix(app, from, step.fix, None, Some(step.edits));
    match app.fix.job.as_mut() {
        Some(job) if total > 1 => job.plan_step = Some((at, total, step.title)),
        Some(_) => {}
        None => return false,
    }
    true
}

/// Write in an agreed plan: its first step now, the others one by one as each version is made.
fn start_plan(app: &mut AppState, from: usize, steps: Vec<planning::PlanStep>) -> bool {
    let mut steps: VecDeque<planning::PlanStep> = steps.into();
    let total = steps.len();
    let Some(first) = steps.pop_front() else { return false };
    if !start_plan_step(app, from, first, 1, total) {
        return false;
    }
    app.fix.plan_steps = steps;
    true
}

/// What follows a written step of a plan: the next step to write on the new version (`Ok`), or
/// why the plan stops (`Err`, with the toast). `made`: the step became a version, not cut off.
fn after_step(fs: &mut FixState, (at, total): (usize, usize), made: bool) -> Result<Option<usize>, String> {
    if fs.plan_steps.is_empty() {
        return Ok(None);
    }
    if made {
        return Ok(Some(fs.versions.len() - 1));
    }
    fs.plan_steps.clear();
    Err(format!("The plan stopped at step {at} of {total}: the steps after it are not written in (the ones before are versions)"))
}

/// Ask ffmpeg for the stills of the video to show: the request's shots (stills made before are
/// reused), or the cuts it finds in a video added here.
fn scan_shown_video(app: &mut AppState) {
    if widgets::demo_mode() {
        return;
    }
    let id = app.new_job_id();
    let Some(v) = app.fix.show.video.as_mut().filter(|v| v.scan.is_none()) else {
        return;
    };
    v.scan = Some(id);
    v.error = None;
    let (path, starts) = (v.path.clone(), v.starts.clone());
    app.send(Command::ScanVideo { id, video: path, starts, threshold: video::DEFAULT_THRESHOLD });
}

/// The stills of the video to show are made (or could not be). True when the event was that.
fn shown_video_event(fs: &mut FixState, ev: &Event) -> bool {
    let Some(v) = fs.show.video.as_mut() else {
        return false;
    };
    match ev {
        Event::VideoScanned { id, scan } if v.scan == Some(*id) => {
            v.scan = None;
            v.stills = video::stills_within(scan, v.clip_s);
            v.tokens = v.stills.iter().map(|(_, _, s)| gen::image_tokens(s).unwrap_or(IMAGE_TOKENS as u32)).sum();
            v.starts.get_or_insert_with(|| scan.starts.clone());
            true
        }
        Event::VideoScanFailed { id, error } if v.scan == Some(*id) => {
            v.scan = None;
            v.error = Some(error.clone());
            true
        }
        _ => false,
    }
}

/// The job for `fix` on version `from`, sent the way the settings say (`fix_method`).
fn fix_job(fs: &FixState, config: &AppConfig, from: usize, fix: String) -> WriteJob {
    let params = config.fix_params();
    let job = fs.job_for(from, fix, params.clone());
    match config.fix_method {
        FixMethod::TwoSteps => job.focused(params),
        FixMethod::OneStep => job,
    }
}

fn cancel_fix(app: &mut AppState) {
    let id = match app.fix.job.as_mut() {
        Some(job) if !job.cancel_requested => {
            job.cancel_requested = true;
            job.phase = phase::CANCELLING.to_string();
            job.id
        }
        _ => return,
    };
    app.cancel(id);
}

pub fn on_event(app: &mut AppState, ev: &Event) {
    if render::on_event(app, ev) {
        return;
    }
    if shown_video_event(&mut app.fix, ev) || planning::on_event(&mut app.fix, ev) {
        return;
    }
    let Some(current) = app.fix.job.as_ref().map(|j| j.id) else {
        return;
    };
    let fs = &mut app.fix;
    let mut toasts = Vec::new();
    let mut next = None;
    match ev {
        Event::JobPhase { id, phase } if *id == current => {
            if let Some(job) = fs.job.as_mut().filter(|j| !j.cancel_requested) {
                if phase == phase::APPLY_EDITS {
                    // Step 1's answer is the plan; step 2 streams the prompt.
                    job.plan = Some(std::mem::take(&mut job.streamed).trim().to_string());
                    job.reasoning.clear();
                    job.step = Some(2);
                }
                job.phase = phase.clone();
            }
        }
        Event::JobDelta { id, content, reasoning } if *id == current => {
            if let Some(job) = fs.job.as_mut() {
                job.streamed.push_str(content);
                job.reasoning.push_str(reasoning);
            }
        }
        Event::WriteDone { id, outcome } if *id == current => {
            if let Some(job) = fs.job.take() {
                let before = fs.versions.len();
                let step = job.plan_step.as_ref().map(|(at, total, _)| (*at, *total));
                toasts = fs.finish(job, outcome);
                if let Some((at, total)) = step {
                    let made = fs.versions.len() > before && fs.versions.last().is_some_and(|v| !v.at_limit);
                    match after_step(fs, (at, total), made) {
                        Ok(Some(from)) => next = Some((from, at + 1, total)),
                        Ok(None) if made && at == total => {
                            toasts.push((ToastKind::Ok, format!("All {total} steps of the plan are written in")));
                        }
                        Ok(None) => {}
                        Err(why) => toasts.push((ToastKind::Warn, why)),
                    }
                }
            }
            if outcome.result.timings.is_some() {
                app.last_timings = outcome.result.timings.clone();
            }
        }
        Event::JobFailed { id, error } if *id == current => {
            let step = fs.job.take().and_then(|j| j.plan_step).map(|(at, total, _)| (at, total));
            fs.show_job = false;
            toasts.push((ToastKind::Error, error.clone()));
            if let Some(Err(why)) = step.map(|s| after_step(fs, s, false)) {
                toasts.push((ToastKind::Warn, why));
            }
        }
        Event::JobCancelled(id) if *id == current => {
            let step = fs.job.take().and_then(|j| j.plan_step).map(|(at, total, _)| (at, total));
            fs.show_job = false;
            toasts.push((ToastKind::Info, "Fix cancelled".to_string()));
            if let Some(Err(why)) = step.map(|s| after_step(fs, s, false)) {
                toasts.push((ToastKind::Warn, why));
            }
        }
        _ => {}
    }
    for (kind, text) in toasts {
        app.toast(kind, text);
    }
    // The plan's next step, on the version the last one made.
    if let Some((from, at, total)) = next {
        let sent = app.fix.plan_steps.pop_front().is_some_and(|step| start_plan_step(app, from, step, at, total));
        if !sent {
            app.fix.plan_steps.clear();
            app.toast(ToastKind::Warn, format!("The plan stopped before step {at} of {total}"));
        }
    }
}

// ---------------------------------------------------------------------------------------------
// UI
// ---------------------------------------------------------------------------------------------

/// What the user asked for this frame (applied after the panels are drawn).
#[derive(Default)]
struct Actions {
    select: Option<usize>,
    show_job: bool,
    /// Plan this fix of this version.
    send: Option<(usize, String)>,
    /// What the plan view asked for.
    plan: Option<planning::PlanAct>,
    cancel: bool,
    take_from_write: bool,
    start_pasted: bool,
    use_in_write: Option<usize>,
    copy: Option<usize>,
    start_over: bool,
    /// The thinking settings of fixes changed.
    save_config: bool,
    go: Option<Workspace>,
    /// A fix that adds these LoRAs to this version and takes those out.
    lora_change: Option<(usize, Vec<Lora>, Vec<Lora>)>,
    /// Make the stills of the video to show.
    scan_video: bool,
    /// The render check's acts.
    render: render::Acts,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let model = app.model_name();
    app.fix.render.model = model.clone();
    if let Some(p) = app.fix.planning.as_mut() {
        p.model = model.clone();
    }
    app.fix.model = model;
    if widgets::demo_mode() && !app.fix.demo_loaded {
        load_demo(&mut app.fix);
        planning::demo(&mut app.fix);
    }
    render::frame(app, ctx);
    let dropped = ctx.input(|i| video_panel::dropped_video(&i.raw.dropped_files));
    if let Some(path) = dropped.filter(|_| !app.fix.render.busy()) {
        let empty = app.fix.versions.is_empty();
        render::open(app, path, empty, ctx);
        app.fix.render_view = true;
    }
    let mut acts = Actions::default();
    read_shortcuts(app, ctx, &mut acts);
    if app.fix.render_view && app.fix.render.is_open() {
        render::read_keys(ctx, &app.fix.render, &mut acts.render);
    }
    if app.fix.versions.is_empty() {
        let from_write = write::handoff(app).is_some();
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(24)))
            .show(ctx, |ui| welcome(ui, &mut app.fix, from_write, &mut acts));
        apply(app, ctx, acts);
        return;
    }
    let blocked = prompt_common::bonsai_blocked(app);
    let now = app.time;
    egui::SidePanel::left("fix-timeline")
        .resizable(true)
        .default_width(300.0)
        .width_range(240.0..=440.0)
        .frame(side_frame())
        .show(ctx, |ui| timeline(ui, &app.fix, now, &mut acts));
    egui::SidePanel::right("fix-tools")
        .resizable(true)
        .default_width(350.0)
        .width_range(280.0..=520.0)
        .frame(side_frame())
        .show(ctx, |ui| {
            let c = &mut app.config;
            let settings = FixSettings {
                method: &mut c.fix_method,
                thinking: &mut c.fix_thinking,
                steps_thinking: &mut c.fix_steps_thinking,
                max_tokens: &mut c.fix_max_tokens,
                plan_first: &mut c.fix_plan_first,
            };
            let bonsai = app.status.props.as_ref().map(|p| (p.vision, p.n_ctx));
            tools(ui, &mut app.fix, &app.library, settings, blocked.as_deref(), (bonsai, now), &mut acts)
        });
    let monospace = app.config.monospace_prompts;
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION))
        .show(ctx, |ui| centre(ui, &mut app.fix, monospace, now, blocked.as_deref(), &mut acts));
    if app.fix.job.is_some() || app.fix.planning.as_ref().is_some_and(|p| p.job_id().is_some()) {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    apply(app, ctx, acts);
}

/// `BH3_DEMO=1` (screenshots): a prompt that came back cut off after a fix, and the fix that
/// completed it.
fn load_demo(fs: &mut FixState) {
    const PROMPT: &str = include_str!("../../tests/fixtures/good_r2v_romance_1.txt");
    fs.demo_loaded = true;
    let ctx =
        LintContext { mode: bh3::gen::Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() };
    fs.start(PROMPT, ctx.clone(), None, Some("demo-1".into()));
    fs.versions[0].time = "14:02".into();
    let cut = PROMPT.find("detailed_description").map_or(PROMPT, |i| &PROMPT[..i + 120]);
    let fix = "Change her outfit to a red silk dress and mark her partially_preserved.";
    let mut v2 = Version::new(cut, ctx.clone(), Some("demo-2".into())).made_from(0, &fs.versions[0], Some(fix.into()));
    v2.time = "14:05".into();
    v2.at_limit = true;
    let fixed = PROMPT.replace("white linen sundress", "red silk dress");
    let mut v3 = Version::new(&fixed, ctx, Some("demo-3".into())).made_from(1, &v2, writer::fix_from_report(&v2.lint));
    v3.time = "14:06".into();
    v3.edits = Some(
        "1. summary: \"wearing a white linen sundress\" -> \"wearing a red silk dress\"\n\
         2. retention_analysis: \"her swimwear ... is replaced by a white linen sundress\" -> \"... by a red silk dress\""
            .into(),
    );
    fs.versions.extend([v2, v3]);
    fs.selected = 2;
    fs.fix_text = "Make her laugh at the end.".into();
    fs.show_changes = std::env::var("BH3_FIX_CHANGES").is_ok_and(|v| v == "1");
    fs.compare_with = fs.show_changes.then_some(0);
}

fn side_frame() -> egui::Frame {
    egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10))
}

/// Ctrl+Enter in the fix field sends the fix; Esc cancels a running fix (when it does not close
/// a popup or leave a text field).
fn read_shortcuts(app: &AppState, ctx: &egui::Context, acts: &mut Actions) {
    let fs = &app.fix;
    let fix_focused = ctx.memory(|m| m.has_focus(egui::Id::new(FIX_FIELD)));
    let esc_cancels = fs.job.is_some() && app.esc_free;
    let esc_closes_plan = fs.job.is_none() && fs.planning.is_some() && app.esc_free;
    ctx.input_mut(|i| {
        if fix_focused && i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter)) {
            acts.send = Some((fs.selected, fs.fix_text.clone()));
        }
        if esc_cancels && i.consume_key(Modifiers::NONE, Key::Escape) {
            acts.cancel = true;
        } else if esc_closes_plan && i.consume_key(Modifiers::NONE, Key::Escape) {
            acts.plan = Some(planning::PlanAct::Cancel);
        }
    });
}

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Actions) {
    render::apply(app, ctx, &acts.render);
    if let Some(show) = acts.render.view {
        app.fix.render_view = show;
    }
    if acts.render.start_from_prompt {
        let (prompt, lint_ctx) = (app.fix.render.prompt().to_string(), app.fix.render.lint_ctx());
        app.fix.start(&prompt, lint_ctx, None, None);
        render::offer_pictures(&mut app.fix);
    }
    if acts.render.use_as_fix {
        let fix = app.fix.render.fix();
        if !fix.is_empty() {
            app.fix.fix_text = fix;
            app.fix.focus_fix = true;
            app.fix.render_view = false;
            app.toast(ToastKind::Info, "The ticked ones are in Your fix: add to them, then Plan this fix");
        }
    }
    if acts.send.is_some() {
        app.fix.render_view = false;
    }
    if acts.cancel {
        cancel_fix(app);
    }
    if let Some(i) = acts.select.filter(|i| *i < app.fix.versions.len()) {
        app.fix.selected = i;
        app.fix.show_job = false;
    }
    if acts.show_job && app.fix.job.is_some() {
        app.fix.show_job = true;
    }
    if acts.take_from_write {
        open_from_write(app, None);
    }
    if acts.start_pasted {
        start_pasted(app);
    }
    if acts.scan_video {
        scan_shown_video(app);
    }
    // With "Plan first" a fix is planned first; "Fix as I wrote it" skips the plan.
    if let Some((from, fix)) = acts.send {
        if app.config.fix_plan_first {
            planning::start(app, from, fix);
        } else {
            start_fix(app, from, fix, None, None);
        }
    }
    match acts.plan {
        Some(planning::PlanAct::Apply | planning::PlanAct::AsWritten) => {
            let raw = matches!(acts.plan, Some(planning::PlanAct::AsWritten));
            if let Some(p) = app.fix.planning.take() {
                if app.fix.fix_text.trim() == p.fix.trim() {
                    app.fix.fix_text.clear();
                }
                if raw {
                    start_fix(app, p.from, p.fix.clone(), None, None);
                } else {
                    // The plan is written in step by step, each step on the version the one before made.
                    start_plan(app, p.from, p.step_fixes());
                }
                if app.fix.job.is_none() {
                    // Not sent (Bonsai is busy or off): the plan stays.
                    app.fix.planning = Some(p);
                }
            }
        }
        Some(planning::PlanAct::Again) => planning::again(app),
        Some(planning::PlanAct::Cancel) => planning::cancel(app),
        None => {}
    }
    if let Some((from, add, remove)) = acts.lora_change.filter(|(from, ..)| *from < app.fix.versions.len()) {
        let triggers = lora::changed_triggers(&app.fix.versions[from].ctx.lora_triggers, &add, &remove);
        let fix = lora::change_lines(&add, &remove, &triggers).join("\n");
        start_fix(app, from, fix, Some(triggers), None);
    }
    if let Some(v) = acts.copy.and_then(|i| app.fix.versions.get(i)) {
        ctx.copy_text(v.prompt.clone());
        app.toast(ToastKind::Info, format!("v{} copied to the clipboard", acts.copy.unwrap_or(0) + 1));
    }
    if let Some(i) = acts.use_in_write.filter(|i| *i < app.fix.versions.len()) {
        let v = &app.fix.versions[i];
        let (prompt, ctx, history_id) = (v.prompt.clone(), v.ctx.clone(), v.history_id.clone());
        let sent = app.fix.sent_of(i);
        if write::show_fixed(app, &prompt, ctx, sent, history_id) {
            app.workspace = Workspace::Write;
            app.toast(ToastKind::Info, format!("v{} is in Write", i + 1));
        } else {
            app.toast(ToastKind::Warn, "Write is writing a prompt: wait until it has finished");
        }
    }
    if acts.start_over && app.fix.job.is_none() {
        app.fix = FixState { paste: std::mem::take(&mut app.fix.paste), ..FixState::default() };
    }
    if let Some(ws) = acts.go {
        app.workspace = ws;
    }
    if acts.save_config {
        app.save_config();
    }
}

/// The empty workspace: where a prompt to fix comes from.
fn welcome(ui: &mut Ui, fs: &mut FixState, from_write: bool, acts: &mut Actions) {
    let page = Workspace::Write.label();
    ui.vertical_centered(|ui| {
        ui.set_max_width(620.0);
        ui.add_space((ui.available_height() * 0.12).min(90.0));
        let accent = theme::accent(ui.ctx());
        ui.label(RichText::new(icons::FIX).font(theme::icon_fill(44.0)).color(accent));
        ui.add_space(6.0);
        ui.label(RichText::new("Fix a prompt").font(theme::semibold(22.0)).color(Palette::TEXT));
        ui.label(
            RichText::new(
                "Every fix becomes a new version. Compare the versions, fix any of them further, or take one \
                 back to its page - the fixes before it go along, so nothing gets lost.",
            )
            .color(Palette::TEXT_DIM),
        );
        ui.add_space(20.0);
        widgets::card_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.label(RichText::new(format!("From {page}")).font(theme::semibold(14.0)).color(Palette::TEXT));
                ui.label(
                    RichText::new(format!(
                        "The prompt on the {page} page, with the request and pictures it came from."
                    ))
                    .color(Palette::TEXT_DIM),
                );
                ui.add_space(6.0);
                let button = egui::Button::new(format!("{} Take the prompt from {page}", icons::WRITE))
                    .min_size(egui::vec2(0.0, 28.0));
                let resp = ui
                    .add_enabled(from_write, button)
                    .on_disabled_hover_text(format!("{page} has no prompt (or is still writing it)"));
                if resp.clicked() {
                    acts.take_from_write = true;
                }
            });
        });
        ui.add_space(10.0);
        widgets::card_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                let title = RichText::new("From a ComfyUI render").font(theme::semibold(14.0)).color(Palette::TEXT);
                ui.label(title);
                let text = fs.model.fill(
                    "A render of a prompt: its prompt becomes v1 and is checked for what renders go wrong \
                     on, and {model} watches the render beside the video it copies and lists what differs - \
                     they become a fix. Or drop the render here.",
                );
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
                ui.add_space(6.0);
                let button =
                    egui::Button::new(format!("{} Choose a render...", icons::REVIEW)).min_size(egui::vec2(0.0, 28.0));
                if ui.add(button).clicked() {
                    acts.render.choose_render = true;
                }
            });
        });
        ui.add_space(10.0);
        widgets::card_frame().inner_margin(Margin::same(16)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                ui.label(RichText::new("Paste a prompt").font(theme::semibold(14.0)).color(Palette::TEXT));
                ui.label(RichText::new("Also a cut-off one: it is checked as an r2v prompt.").color(Palette::TEXT_DIM));
                ui.add_space(6.0);
                ui.add(
                    TextEdit::multiline(&mut fs.paste)
                        .id_salt("fix-paste")
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(6)
                        .desired_width(f32::INFINITY)
                        .hint_text("subject_definitions: ..."),
                );
                ui.add_space(4.0);
                let has = !fs.paste.trim().is_empty();
                let button = egui::Button::new(format!("{} Start from this prompt", icons::ARROW_RIGHT))
                    .min_size(egui::vec2(0.0, 28.0));
                if ui.add_enabled(has, button).clicked() {
                    acts.start_pasted = true;
                }
            });
        });
        ui.add_space(10.0);
        let history = ui.add(
            egui::Label::new(
                RichText::new(format!("{} Or open a prompt from History (Open in Fix)", icons::HISTORY))
                    .color(Palette::TEXT_FAINT),
            )
            .sense(Sense::click()),
        );
        if history.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            acts.go = Some(Workspace::History);
        }
    });
}

/// The versions as a timeline: a line through a dot per version, a card per version, the running
/// fix at the end.
fn timeline(ui: &mut Ui, fs: &FixState, now: f64, acts: &mut Actions) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Versions").font(theme::semibold(14.0)).color(Palette::TEXT));
        ui.label(RichText::new(fs.versions.len().to_string()).color(Palette::TEXT_FAINT));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let resp = ui
                .add_enabled(fs.job.is_none(), egui::Button::new(format!("{} Start over", icons::UNDO)).small())
                .on_hover_text("Close these versions and start with another prompt (they stay in History)");
            if resp.clicked() {
                acts.start_over = true;
            }
        });
    });
    ui.add_space(6.0);
    let accent = theme::accent(ui.ctx());
    ScrollArea::vertical().id_salt("fix-timeline-scroll").auto_shrink([false, false]).show(ui, |ui| {
        let gutter = 18.0;
        let mut dots: Vec<(egui::Pos2, Color32, bool)> = Vec::new();
        for (i, v) in fs.versions.iter().enumerate() {
            let selected = i == fs.selected && !fs.show_job;
            let rect = indented(ui, gutter, |ui| version_card(ui, i, v, selected, accent, acts));
            let color = if selected { accent } else { score_tint(&v.lint) };
            dots.push((egui::pos2(rect.left() - gutter + 7.0, rect.top() + 24.0), color, selected));
            ui.add_space(6.0);
        }
        if let Some(job) = &fs.job {
            let rect = indented(ui, gutter, |ui| job_card(ui, fs.versions.len(), job, fs.show_job, now, accent, acts));
            dots.push((egui::pos2(rect.left() - gutter + 7.0, rect.top() + 24.0), accent, fs.show_job));
        }
        let painter = ui.painter();
        if let (Some(first), Some(last)) = (dots.first(), dots.last()) {
            painter.vline(first.0.x, first.0.y..=last.0.y, Stroke::new(2.0_f32, Palette::OUTLINE));
        }
        for (pos, color, selected) in dots {
            painter.circle_filled(pos, if selected { 6.0 } else { 4.5 }, color);
            if selected {
                painter.circle_stroke(pos, 9.0, Stroke::new(1.5_f32, color.gamma_multiply(0.5)));
            }
        }
    });
}

/// `add` laid out `gutter` points in from the left; returns the rect it took.
fn indented(ui: &mut Ui, gutter: f32, add: impl FnOnce(&mut Ui)) -> egui::Rect {
    ui.horizontal(|ui| {
        ui.add_space(gutter);
        ui.vertical(|ui| {
            add(ui);
            ui.min_rect()
        })
        .inner
    })
    .inner
}

/// A version in the timeline: its score ring, `vN`, the time, the fix that made it.
fn version_card(ui: &mut Ui, index: usize, v: &Version, selected: bool, accent: Color32, acts: &mut Actions) {
    let id = ui.id().with(("fix-version", index));
    let hovered = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let (fill, stroke) = if selected {
        (accent.gamma_multiply(0.12), Stroke::new(1.5_f32, accent.gamma_multiply(0.8)))
    } else if hovered {
        (Palette::PANEL_HEADER, Stroke::new(1.0_f32, Palette::OUTLINE))
    } else {
        (Palette::PANEL_BODY, Stroke::new(1.0_f32, Palette::OUTLINE))
    };
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                widgets::score_ring(ui, v.lint.score, score_tint(&v.lint), RING);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("v{}", index + 1)).font(theme::semibold(14.0)).color(Palette::TEXT),
                        );
                        if let Some(parent) = v.parent.filter(|p| *p + 1 != index) {
                            ui.label(RichText::new(format!("from v{}", parent + 1)).small().color(Palette::TEXT_FAINT));
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(&v.time).small().color(Palette::TEXT_FAINT));
                        });
                    });
                    let (text, color) = match &v.fix {
                        Some(fix) => (shorten(fix, 110), Palette::TEXT_DIM),
                        None => ("The prompt as it came in".to_string(), Palette::TEXT_FAINT),
                    };
                    ui.add(egui::Label::new(RichText::new(text).color(color)).wrap().selectable(false));
                    if let Some((removed, added)) = v.delta {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(format!("+{added}")).small().color(Palette::OK));
                            ui.label(RichText::new(format!("−{removed}")).small().color(Palette::ERR));
                            ui.label(RichText::new("words").small().color(Palette::TEXT_FAINT));
                        })
                        .response
                        .on_hover_text("Words added and removed by this fix");
                    }
                    if v.at_limit {
                        ui.label(
                            RichText::new(format!("{} stopped at the token limit", icons::WARN))
                                .small()
                                .color(Palette::WARN),
                        );
                    }
                });
            });
        });
    let resp = ui.interact(shown.response.rect, id.with("click"), Sense::click());
    ui.ctx().data_mut(|d| d.insert_temp(id, resp.hovered()));
    let tip = v.fix.as_deref().unwrap_or("v1: the prompt as it came in");
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        acts.select = Some(index);
    }
}

/// The running fix in the timeline: `vN`, a spinner with the phase and time, the fix, Cancel.
fn job_card(ui: &mut Ui, n: usize, job: &FixJob, selected: bool, now: f64, accent: Color32, acts: &mut Actions) {
    let stroke =
        Stroke::new(if selected { 1.5_f32 } else { 1.0 }, accent.gamma_multiply(if selected { 0.8 } else { 0.45 }));
    let shown = egui::Frame::new()
        .fill(accent.gamma_multiply(0.08))
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(18.0).color(accent));
                ui.label(RichText::new(format!("v{}", n + 1)).font(theme::semibold(14.0)).color(Palette::TEXT));
                ui.label(RichText::new(format!("from v{}", job.from + 1)).small().color(Palette::TEXT_FAINT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let cancel = ui
                        .add_enabled(!job.cancel_requested, egui::Button::new(icons::CLOSE).small())
                        .on_hover_text("Cancel the fix (Esc)");
                    if cancel.clicked() {
                        acts.cancel = true;
                    }
                });
            });
            let secs = widgets::fmt_secs((now - job.started).max(0.0) as u64);
            let step = match (&job.plan_step, job.step) {
                (Some((at, total, _)), _) => format!("Plan step {at} of {total} · "),
                (None, Some(n)) => format!("Step {n} of 2 · "),
                (None, None) => String::new(),
            };
            let phase = job
                .phase
                .strip_prefix("Step 1 of 2: ")
                .or_else(|| job.phase.strip_prefix("Step 2 of 2: "))
                .unwrap_or(&job.phase);
            ui.label(RichText::new(format!("{step}{phase} {secs}")).small().color(accent));
            ui.add(egui::Label::new(RichText::new(shorten(&job.fix, 110)).color(Palette::TEXT_DIM)).wrap());
        });
    let resp = ui.interact(shown.response.rect, ui.id().with("fix-job-card"), Sense::click());
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.show_job = true;
    }
}

/// The selected version (or the running fix): header with actions, the fix that made it, the
/// prompt.
fn centre(ui: &mut Ui, fs: &mut FixState, monospace: bool, now: f64, blocked: Option<&str>, acts: &mut Actions) {
    if let Some(job) = fs.job.as_ref().filter(|_| fs.show_job) {
        let mut title = format!("v{} - fixing v{}", fs.versions.len() + 1, job.from + 1);
        if let Some((at, total, name)) = &job.plan_step {
            title.push_str(&format!(" · plan step {at} of {total}: {}", shorten(name, 60)));
        }
        widgets::area_header(ui, &title, |ui| {
            let secs = widgets::fmt_secs((now - job.started).max(0.0) as u64);
            ui.label(RichText::new(format!("{} {secs}", job.phase)).color(Palette::TEXT_DIM));
            ui.add(egui::Spinner::new().size(14.0));
        });
        egui::Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
            fix_quote(ui, &job.fix, Some(job.from));
            ui.add_space(8.0);
            if let Some(plan) = &job.plan {
                plan_view(ui, plan, true, &fs.model);
                ui.add_space(6.0);
            }
            if job.streamed.trim().is_empty() && !job.reasoning.trim().is_empty() {
                thinking_view(ui, &job.reasoning);
            } else if job.step == Some(1) {
                ui.label(
                    RichText::new("Step 1 of 2: what to change").font(theme::semibold(13.0)).color(Palette::TEXT_DIM),
                );
                let waiting = format!("Waiting for {}'s list...", fs.model.mid());
                let text = if job.streamed.trim().is_empty() { &waiting } else { &job.streamed };
                prompt_view(ui, "fix-plan-streamed", text, false);
            } else {
                let waiting = format!("Waiting for {}'s answer...", fs.model.mid());
                let text = if job.streamed.trim().is_empty() { &waiting } else { &job.streamed };
                prompt_view(ui, "fix-streamed", text, monospace);
            }
        });
        return;
    }
    if fs.render_view && fs.render.is_open() {
        render::centre(ui, &mut fs.render, now, &mut acts.render);
        return;
    }
    // The plan of a fix of this version (another version shows that version).
    if let Some(p) = fs.planning.as_mut().filter(|p| p.from == fs.selected) {
        acts.plan = planning::view(ui, p, now, blocked);
        return;
    }
    let Some(v) = fs.versions.get(fs.selected).cloned() else {
        return;
    };
    let index = fs.selected;
    let count = fs.versions.len();
    let mut show_changes = fs.show_changes;
    widgets::area_header(ui, &format!("v{}", index + 1), |ui| {
        let to_write = ui
            .add(egui::Button::new(format!("{} Use in Write", icons::WRITE)))
            .on_hover_text("Show this version in Write, with the request and fixes behind it (Undo there brings back what it replaces)");
        if to_write.clicked() {
            acts.use_in_write = Some(index);
        }
        if ui.button(format!("{} Copy", icons::COPY)).on_hover_text("Copy this version to the clipboard").clicked() {
            acts.copy = Some(index);
        }
        let words = v.prompt.split_whitespace().count();
        ui.label(RichText::new(format!("{words} words")).color(Palette::TEXT_FAINT));
        widgets::badge(ui, &format!("score {}", v.lint.score), score_tint(&v.lint));
        if v.history_id.is_some() {
            ui.label(RichText::new(icons::HISTORY).color(Palette::TEXT_FAINT)).on_hover_text("Saved in History");
        }
        if count > 1 {
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_width(170.0);
                widgets::enum_buttons(ui, &mut show_changes, &[(false, "Prompt"), (true, "Changes")]);
            });
        }
    });
    fs.show_changes = show_changes && count > 1;
    egui::Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
        match &v.fix {
            Some(fix) => {
                fix_quote(ui, fix, v.parent);
                if let Some(edits) = &v.edits {
                    ui.add_space(6.0);
                    plan_view(ui, edits, false, &fs.model);
                }
            }
            None => {
                ui.label(RichText::new("v1 - the prompt as it came in").color(Palette::TEXT_FAINT));
            }
        }
        ui.add_space(8.0);
        if fs.show_changes {
            changes_view(ui, fs, monospace);
        } else {
            prompt_view(ui, ("fix-prompt", index), &v.prompt, monospace);
        }
    });
}

/// The changes from the compared version to the selected one: removed words struck through in
/// red, added ones in green, with the version to compare with on top.
fn changes_view(ui: &mut Ui, fs: &mut FixState, monospace: bool) {
    let selected = fs.selected;
    let compared = fs.compared();
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Changes in v{} against", selected + 1)).color(Palette::TEXT_DIM));
        let text = compared.map_or("choose a version".to_string(), |c| format!("v{}", c + 1));
        egui::ComboBox::from_id_salt("fix-compare").selected_text(text).width(90.0).show_ui(ui, |ui| {
            for i in (0..fs.versions.len()).filter(|i| *i != selected) {
                let made_from = fs.versions[selected].parent == Some(i);
                let label = if made_from { format!("v{} (made from)", i + 1) } else { format!("v{}", i + 1) };
                if ui.selectable_label(compared == Some(i), label).clicked() {
                    fs.compare_with = Some(i);
                }
            }
        });
        if let Some((removed, added)) = fs.changes().map(diff::word_counts) {
            ui.label(RichText::new(format!("+{added}")).color(Palette::OK));
            ui.label(RichText::new(format!("−{removed} words")).color(Palette::ERR));
        }
    });
    ui.add_space(6.0);
    let font = if monospace { theme::mono(13.0) } else { FontId::proportional(13.5) };
    let Some(parts) = fs.changes() else {
        ui.label(
            RichText::new("v1 was not made from another version: choose one to compare with.")
                .color(Palette::TEXT_FAINT),
        );
        return;
    };
    let job = changes_layout(parts, font);
    egui::Frame::new()
        .fill(Palette::INPUT)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ScrollArea::vertical().id_salt("fix-changes-scroll").auto_shrink([false, false]).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(job).wrap());
            });
        });
}

/// The layout of a diff: unchanged text plain, removed text red and struck through, added text
/// green, both on a faint background.
fn changes_layout(parts: &[Part], font: FontId) -> LayoutJob {
    let plain = TextFormat { font_id: font, color: Palette::TEXT_DIM, ..Default::default() };
    let mut job = LayoutJob::default();
    for part in parts {
        let format = match part.change {
            Change::Same => plain.clone(),
            Change::Removed => TextFormat {
                color: Palette::ERR,
                background: Palette::ERR.gamma_multiply(0.14),
                strikethrough: Stroke::new(1.0_f32, Palette::ERR),
                ..plain.clone()
            },
            Change::Added => {
                TextFormat { color: Palette::OK, background: Palette::OK.gamma_multiply(0.14), ..plain.clone() }
            }
        };
        job.append(&part.text, 0.0, format);
    }
    job
}

/// Bonsai's thinking while it has not started the prompt: how much, and the text (dim, the end
/// kept in view).
fn thinking_view(ui: &mut Ui, reasoning: &str) {
    let words = reasoning.split_whitespace().count();
    ui.horizontal(|ui| {
        ui.label(RichText::new(icons::THINK).color(theme::accent(ui.ctx())));
        ui.label(RichText::new(format!("Thinking it through... {words} words")).color(Palette::TEXT_DIM));
    });
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(Palette::INPUT)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ScrollArea::vertical()
                .id_salt("fix-thinking-scroll")
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(RichText::new(reasoning.trim()).italics().color(Palette::TEXT_FAINT)).wrap(),
                    );
                });
        });
}

/// A two-step fix's list of what to change, folded unless `open`.
fn plan_view(ui: &mut Ui, plan: &str, open: bool, model: &ModelName) {
    let count = plan.lines().filter(|l| !l.trim().is_empty()).count();
    egui::CollapsingHeader::new(
        RichText::new(format!("What {} changed ({count} places)", model.mid())).color(Palette::TEXT_DIM),
    )
    .id_salt(("fix-plan", open))
    .default_open(open)
    .show(ui, |ui| {
        capped(ui, ("fix-plan-scroll", open), 0.25, |ui| {
            for line in plan.lines().filter(|l| !l.trim().is_empty()) {
                ui.add(egui::Label::new(RichText::new(line.trim()).small().color(Palette::TEXT)).wrap());
            }
        });
    });
}

/// Text above the prompt that can run long (a fix, a plan step, Bonsai's list of changes): at
/// most `share` of the window high and scrolled past that, so the prompt under it keeps its room.
fn capped(ui: &mut Ui, id_salt: impl std::hash::Hash, share: f32, add: impl FnOnce(&mut Ui)) {
    let max_h = (ui.ctx().screen_rect().height() * share).clamp(60.0, 260.0);
    ScrollArea::vertical().id_salt(id_salt).max_height(max_h).auto_shrink([false, true]).show(ui, |ui| {
        ui.set_width(ui.available_width());
        add(ui);
    });
}

/// The fix that made a version, as a quote with its version of origin.
fn fix_quote(ui: &mut Ui, fix: &str, from: Option<usize>) {
    let accent = theme::accent(ui.ctx());
    let shown = egui::Frame::new()
        .fill(Palette::PANEL_BODY)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin { left: 14, right: 12, top: 8, bottom: 8 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = match from {
                Some(from) => format!("{} Fix of v{}", icons::FIX, from + 1),
                None => format!("{} Fix", icons::FIX),
            };
            ui.label(RichText::new(head).font(theme::semibold(12.0)).color(accent));
            capped(ui, ("fix-quote-scroll", from), 0.2, |ui| {
                ui.add(egui::Label::new(RichText::new(fix.trim()).color(Palette::TEXT)).wrap());
            });
        });
    let r = shown.response.rect;
    ui.painter().rect_filled(
        egui::Rect::from_min_size(r.min, egui::vec2(3.0, r.height())),
        CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 },
        accent,
    );
}

/// A prompt, read-only and selectable, with its section names and tags coloured.
fn prompt_view(ui: &mut Ui, id_salt: impl std::hash::Hash, text: &str, monospace: bool) {
    let font = if monospace { theme::mono(13.0) } else { FontId::proportional(13.5) };
    let accent = theme::accent(ui.ctx());
    egui::Frame::new()
        .fill(Palette::INPUT)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ScrollArea::vertical().id_salt(("fix-prompt-scroll", &id_salt)).auto_shrink([false, false]).show(
                ui,
                |ui| {
                    let mut layouter = |ui: &Ui, text: &str, wrap_width: f32| {
                        let mut job = widgets::prompt_layout(text, font.clone(), accent);
                        job.wrap.max_width = wrap_width;
                        ui.fonts(|f| f.layout_job(job))
                    };
                    let mut shown = text;
                    ui.add(
                        TextEdit::multiline(&mut shown)
                            .id_salt(("fix-prompt-text", &id_salt))
                            .frame(false)
                            .desired_width(f32::INFINITY)
                            .layouter(&mut layouter),
                    );
                },
            );
        });
}

/// The right panel: the selected version's check, the library's fixes, your own fix.
/// The settings of fixes shown in the Your fix card (`AppConfig::fix_thinking` / `fix_max_tokens`).
struct FixSettings<'a> {
    method: &'a mut FixMethod,
    /// Thinking of a one-step fix.
    thinking: &'a mut ThinkingMode,
    /// Thinking of a two-step fix.
    steps_thinking: &'a mut ThinkingMode,
    max_tokens: &'a mut u32,
    /// Show options for a fix before it changes the prompt.
    plan_first: &'a mut bool,
}

/// `bonsai`: whether the running Bonsai sees pictures, and its context size.
fn tools(
    ui: &mut Ui,
    fs: &mut FixState,
    library: &Library,
    settings: FixSettings<'_>,
    blocked: Option<&str>,
    (bonsai, now): (Option<(bool, u32)>, f64),
    acts: &mut Actions,
) {
    let index = fs.selected.min(fs.versions.len().saturating_sub(1));
    let Some(v) = fs.versions.get(index).cloned() else {
        return;
    };
    let running = fs.job.is_some();
    let model = fs.model.clone();
    ScrollArea::vertical().id_salt("fix-tools-scroll").auto_shrink([false, false]).show(ui, |ui| {
        let viewing = fs.render_view;
        widgets::panel(ui, "fix-render", "From a render", true, |ui| {
            render::card(ui, &mut fs.render, &v.prompt, viewing, now, &mut acts.render);
        });
        widgets::panel(ui, "fix-check", &format!("Check of v{}", index + 1), true, |ui| {
            check_card(ui, index, &v, running, &model, acts);
        });
        let why = if running { Some("Wait until the fix that runs has finished") } else { blocked };
        let saved = fs.saved_loras.get_or_insert_with(LoraList::load);
        widgets::panel(ui, "fix-loras", &format!("LoRAs of v{}", index + 1), true, |ui| {
            lora_card(ui, (index, &v), saved, &mut fs.lora_pick, why, &model, acts);
        });
        widgets::panel(ui, "fix-fixes", "Fixes", true, |ui| {
            ui.label(RichText::new("Click one to put it into the field below.").small().color(Palette::TEXT_FAINT));
            fix_chips(ui, &library.fixes_for(v.ctx.mode), fs);
        });
        let title = match fs.show.ticked().0 {
            0 => format!("Show {}", model.mid()),
            n => format!("Show {}  ·  {}", model.mid(), prompt_common::plural(n, "picture", "pictures")),
        };
        // What a fix sends besides the pictures: the instructions and the prompt (twice for one
        // step: the conversation has the system prompt and the request too), and the answer.
        let words = v.prompt.split_whitespace().count() as u32;
        let base = match *settings.method {
            FixMethod::OneStep => 4_000 + words * 3,
            FixMethod::TwoSteps => 600 + words * 3 / 2,
        } + *settings.max_tokens;
        widgets::panel(ui, "fix-show", &title, true, |ui| show_card(ui, fs, &v.ctx, bonsai, base, acts));
        let waiting = fs.show.waiting();
        widgets::panel(ui, "fix-own", "Your fix", true, |ui| {
            let field = ui.add(
                TextEdit::multiline(&mut fs.fix_text)
                    .id(egui::Id::new(FIX_FIELD))
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("e.g. Make her laugh at the end."),
            );
            if fs.focus_fix {
                field.request_focus();
                fs.focus_fix = false;
            }
            let has_fix = !fs.fix_text.trim().is_empty();
            let planning = fs.planning.as_ref().is_some_and(|p| p.job_id().is_some());
            let planning_text = format!("{} is planning a fix", model);
            let why = if running {
                Some("Wait until the fix that runs has finished")
            } else if planning {
                Some(planning_text.as_str())
            } else if !has_fix {
                Some("Pick a fix above or type your own")
            } else if waiting.is_some() {
                waiting.as_deref()
            } else {
                blocked
            };
            ui.add_space(4.0);
            let plan_first = *settings.plan_first;
            thinking_settings(ui, settings, &model, acts);
            ui.add_space(4.0);
            let (label, tip) = if plan_first {
                (
                    format!("{} Plan this fix", icons::FIX),
                    model.fill(
                        "{model} plans it step by step with the words it changes, and asks when something \
                         conflicts (Ctrl+Enter in the field)",
                    ),
                )
            } else {
                (
                    format!("{} Fix v{}", icons::FIX, index + 1),
                    "Makes a new version at once (Ctrl+Enter in the field)".to_string(),
                )
            };
            let send = widgets::primary_button(ui, &label, why.is_none())
                .on_hover_text(tip)
                .on_disabled_hover_text(why.unwrap_or_default());
            if send.clicked() {
                acts.send = Some((index, fs.fix_text.clone()));
            }
            let earlier = fs.fixes_of(index).len();
            let note = match earlier {
                0 => "The new version is written from this one.".to_string(),
                1 => "The fix before this version goes along, so the new version keeps it.".to_string(),
                n => format!("The {n} fixes before this version go along, so the new version keeps them."),
            };
            ui.label(RichText::new(note).small().color(Palette::TEXT_FAINT));
            if let Some(why) = blocked.filter(|_| !running) {
                ui.label(RichText::new(why).small().color(Palette::WARN));
            }
        });
    });
}

/// What Bonsai sees with a fix: the request's pictures and its video (one still per shot), and
/// ones added here; what is ticked goes with every fix. `ctx`: the version's facts (the clip
/// length for a video added here); `base`: about the tokens a fix needs besides the pictures.
fn show_card(
    ui: &mut Ui,
    fs: &mut FixState,
    ctx: &LintContext,
    bonsai: Option<(bool, u32)>,
    base: u32,
    acts: &mut Actions,
) {
    if bonsai.is_some_and(|(vision, _)| !vision) {
        let text =
            format!("{} {} runs without its vision projector (mmproj): it cannot see pictures.", icons::WARN, fs.model);
        ui.label(RichText::new(text).small().color(Palette::WARN));
    }
    ui.label(
        RichText::new(format!("Tick what {} should look at: it goes with every fix while ticked.", fs.model.mid()))
            .small()
            .color(Palette::TEXT_FAINT),
    );
    let model = fs.model.clone();
    let show = &mut fs.show;
    for p in &mut show.pictures {
        ui.horizontal(|ui| {
            ui.checkbox(&mut p.on, "");
            ui.add(
                egui::Image::new(util::file_uri(&p.path))
                    .fit_to_exact_size(egui::vec2(32.0, 40.0))
                    .corner_radius(CornerRadius::same(2)),
            )
            .on_hover_text(p.path.display().to_string());
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(&p.label).strong()).truncate());
                ui.add(egui::Label::new(RichText::new(file_name(&p.path)).small().color(Palette::TEXT_DIM)).truncate());
            });
        });
    }
    if let Some(v) = show.video.as_mut() {
        ui.horizontal(|ui| {
            let ticked = ui.checkbox(&mut v.on, "").changed() && v.on;
            if ticked && v.stills.is_empty() && v.scan.is_none() {
                v.error = None;
                acts.scan_video = true;
            }
            ui.label(RichText::new(egui_phosphor::regular::FILM_SLATE).size(18.0).color(theme::accent(ui.ctx())));
            ui.vertical(|ui| {
                let shots = match v.stills.len() {
                    0 => String::new(),
                    n => format!("  ·  {}", prompt_common::plural(n, "shot", "shots")),
                };
                ui.add(
                    egui::Label::new(RichText::new(format!("<Video 1>, a still per shot{shots}")).strong()).truncate(),
                );
                ui.add(egui::Label::new(RichText::new(file_name(&v.path)).small().color(Palette::TEXT_DIM)).truncate())
                    .on_hover_text(v.path.display().to_string());
            });
        });
        if v.on {
            if v.scan.is_some() {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(12.0).color(theme::accent(ui.ctx())));
                    ui.label(RichText::new("ffmpeg is making the stills...").small());
                });
            } else if let Some(error) = &v.error {
                ui.label(RichText::new(format!("{} {error}", icons::WARN)).small().color(Palette::ERR));
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (i, (start, end, still)) in v.stills.iter().enumerate() {
                        let tip = format!(
                            "Shot {} · {} to {}: its start, middle and end",
                            i + 1,
                            lengths::shot_timestamp(*start),
                            lengths::shot_timestamp(*end)
                        );
                        ui.add(
                            egui::Image::new(util::file_uri(still))
                                .max_height(34.0)
                                .max_width(90.0)
                                .corner_radius(CornerRadius::same(2)),
                        )
                        .on_hover_text(tip);
                    }
                });
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        let tip = format!("Show {} another picture with the fixes (say in the fix what it is)", model.mid());
        if ui.small_button(format!("{} Picture...", icons::ADD)).on_hover_text(tip).clicked() {
            for path in util::pick_images(&format!("Pictures to show {} with the fixes", model.mid())) {
                if !show.pictures.iter().any(|p| p.path == path) {
                    let label = format!("A picture added for this fix ({})", file_name(&path));
                    show.pictures.push(ShowPicture { on: true, ..ShowPicture::new(path, label) });
                }
            }
        }
        let tip = match show.video {
            Some(_) => "Show another video instead: ffmpeg finds its cuts, one still per shot".to_string(),
            None => format!("Show {} a video: ffmpeg finds its cuts, one still per shot", model.mid()),
        };
        if ui.small_button(format!("{} Video...", icons::ADD)).on_hover_text(tip).clicked() {
            if let Some(path) = video_panel::pick_video(show.video.as_ref().map(|v| v.path.as_path())) {
                let clip_s = ctx.duration_s.map_or(f32::INFINITY, lengths::real_seconds);
                show.video = Some(ShowVideo { on: true, ..ShowVideo::new(path, VideoRole::Motion, None, clip_s) });
                acts.scan_video = true;
            }
        }
    });
    let (count, tokens) = show.ticked();
    if count > 0 {
        let secs = tokens as usize * IMAGE_SECONDS / IMAGE_TOKENS;
        let mut text = format!(
            "{} with each fix: about {} tokens and {} more.",
            prompt_common::plural(count, "picture", "pictures"),
            prompt_common::thousands(u64::from(tokens)),
            widgets::fmt_secs(secs as u64)
        );
        let n_ctx = bonsai.map_or(0, |(_, n)| n);
        let fits = n_ctx == 0 || tokens + base <= n_ctx;
        if !fits {
            text.push_str(&format!(
                " With this Max tokens a fix may not fit {}'s context ({} tokens): tick fewer or lower Max tokens.",
                model.mid(),
                prompt_common::thousands(u64::from(n_ctx))
            ));
        }
        ui.label(RichText::new(text).small().color(if fits { Palette::TEXT_FAINT } else { Palette::WARN }));
    }
    let video_on = show.video.as_ref().is_some_and(|v| v.on);
    let picture_on = show.pictures.iter().any(|p| p.on);
    if video_on || picture_on {
        ui.horizontal_wrapped(|ui| {
            for (on, label, fix) in
                [(video_on, "Match the video", MATCH_VIDEO), (picture_on, "Match her picture", MATCH_PICTURE)]
            {
                if on && ui.button(label).on_hover_text(format!("Put this fix into the field:\n{fix}")).clicked() {
                    fs.fix_text = fix.to_string();
                    fs.focus_fix = true;
                }
            }
        });
    }
}

/// The file name of `path`.
fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// The LoRAs whose triggers the version is checked for, each with Remove, and the saved LoRAs to
/// Add: either sends a fix ([`lora::change_lines`]) and the new version is checked for the new set.
fn lora_card(
    ui: &mut Ui,
    (index, v): (usize, &Version),
    saved: &LoraList,
    pick: &mut String,
    why: Option<&str>,
    model: &ModelName,
    acts: &mut Actions,
) {
    let (named, rest) = lora::split_by_saved(&v.ctx.lora_triggers, saved);
    let mut used: Vec<Lora> = named;
    used.extend(rest.into_iter().map(|t| Lora::new("", vec![t], "")));
    if used.is_empty() {
        ui.label(RichText::new("No LoRA triggers are checked in this version.").small().color(Palette::TEXT_DIM));
    }
    for l in &used {
        ui.horizontal(|ui| {
            let triggers = l.clean_triggers();
            let name = if l.name.trim().is_empty() { "Trigger".to_string() } else { l.name.trim().to_string() };
            let resp = ui.add(egui::Label::new(RichText::new(&name).strong()).truncate());
            resp.on_hover_text(triggers.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join("\n"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let remove = ui.add_enabled(why.is_none(), egui::Button::new("Remove").small());
                let tip = format!(
                    "{model} rewrites only the sentences with {name}'s trigger words, the others stay word for word; \
                     v{} is no longer checked for them",
                    index + 2
                );
                if remove.on_hover_text(tip).on_disabled_hover_text(why.unwrap_or_default()).clicked() {
                    acts.lora_change = Some((index, Vec::new(), vec![l.clone()]));
                }
                let count = match triggers.len() {
                    1 => "1 trigger".to_string(),
                    n => format!("{n} triggers"),
                };
                ui.label(RichText::new(count).small().color(Palette::TEXT_DIM));
            });
        });
    }
    let offered: Vec<&Lora> = saved
        .loras
        .iter()
        .filter(|l| !l.clean_triggers().is_empty() && !used.iter().any(|u| u.is_named(&l.name)))
        .collect();
    if offered.is_empty() {
        let text = if saved.loras.is_empty() { "Save LoRAs on the LoRAs page to add them here." } else { "" };
        if !text.is_empty() {
            ui.label(RichText::new(text).small().color(Palette::TEXT_FAINT));
        }
        return;
    }
    if !offered.iter().any(|l| l.is_named(pick)) {
        *pick = offered[0].name.clone();
    }
    ui.horizontal(|ui| {
        egui::ComboBox::from_id_salt("fix-lora-pick")
            .width(ui.available_width() - 70.0)
            .selected_text(pick.as_str())
            .show_ui(ui, |ui| {
                for l in &offered {
                    ui.selectable_value(pick, l.name.clone(), &l.name);
                }
            });
        let add = ui.add_enabled(why.is_none(), egui::Button::new(format!("{} Add", icons::ADD)));
        let tip = model.fill(
            "{model} puts its trigger words into the shots, tied to their movement; the new version is checked for \
             them",
        );
        if add.on_hover_text(tip).on_disabled_hover_text(why.unwrap_or_default()).clicked() {
            if let Some(l) = offered.iter().find(|l| l.is_named(pick)) {
                acts.lora_change = Some((index, vec![(*l).clone()], Vec::new()));
            }
        }
    });
}

/// How a fix is sent, how much Bonsai thinks for it, and its token budget.
fn thinking_settings(ui: &mut Ui, settings: FixSettings<'_>, model: &ModelName, acts: &mut Actions) {
    let options = ui.checkbox(settings.plan_first, "Plan first").on_hover_text(model.fill(
        "{model} plans the fix step by step, with the words it changes, and asks when something conflicts, before \
         anything changes",
    ));
    if options.changed() {
        acts.save_config = true;
    }
    let methods = [FixMethod::TwoSteps, FixMethod::OneStep].map(|m| (m, m.label()));
    if widgets::enum_buttons(ui, settings.method, &methods) {
        acts.save_config = true;
    }
    let (about, thinking) = match settings.method {
        FixMethod::TwoSteps => (
            model.fill(
                "{model} first lists every place the fix touches - in the prompt alone, without the request it \
                 came from - then writes the prompt with that list.",
            ),
            settings.steps_thinking,
        ),
        FixMethod::OneStep => {
            ("One request after the conversation the prompt came from.".to_string(), settings.thinking)
        }
    };
    ui.label(RichText::new(about).small().color(Palette::TEXT_FAINT));
    ui.add_space(2.0);
    ui.label(RichText::new("Thinking").color(Palette::TEXT_DIM));
    let options = ThinkingMode::all().map(|m| (m, m.label()));
    if widgets::enum_buttons(ui, thinking, &options) {
        acts.save_config = true;
    }
    let (hint, color) = thinking_hint(*settings.method, *thinking);
    ui.label(RichText::new(hint).small().color(color));
    widgets::prop_row(ui, "Max tokens", |ui| {
        let field = egui::DragValue::new(&mut *settings.max_tokens).range(1000..=32_000).speed(50);
        let resp = ui
            .add_sized([ui.available_width(), 22.0], field)
            .on_hover_text("Thinking and the answer share this budget, per request (a prompt needs ~600-900 tokens)");
        if resp.changed() {
            acts.save_config = true;
        }
    });
}

/// What a thinking level does for a fix sent with `method` (Off, Low and Medium measured with
/// "man into a boy" on Bonsai 27B; High is the default since 2026-12-08, with 32,768 tokens).
fn thinking_hint(method: FixMethod, thinking: ThinkingMode) -> (&'static str, Color32) {
    match (method, thinking) {
        (_, ThinkingMode::High) => ("The default: thinks it through (xhigh), several minutes.", Palette::TEXT_FAINT),
        (FixMethod::TwoSteps, ThinkingMode::Off) => {
            ("Fast: about 50 s, every place changed in the test.", Palette::TEXT_FAINT)
        }
        (FixMethod::TwoSteps, ThinkingMode::Medium) => ("About 5 minutes; worked in the test.", Palette::TEXT_FAINT),
        (FixMethod::TwoSteps, ThinkingMode::Low) => {
            ("Ran out of tokens thinking in a test, before it listed anything.", Palette::WARN)
        }
        (FixMethod::OneStep, ThinkingMode::Off) => {
            ("Fastest (~25 s), but may change only the words the fix names.", Palette::WARN)
        }
        (FixMethod::OneStep, ThinkingMode::Low) => {
            ("Thinks the fix through first: about a minute.", Palette::TEXT_FAINT)
        }
        (FixMethod::OneStep, ThinkingMode::Medium) => ("Thinks longer: slower than Low.", Palette::TEXT_FAINT),
    }
}

/// Score ring, verdict, counts, what it is checked against, the issues and Fix from check.
fn check_card(ui: &mut Ui, index: usize, v: &Version, running: bool, model: &ModelName, acts: &mut Actions) {
    let report = &v.lint;
    let color = score_tint(report);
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
            ui.label(RichText::new(prompt_common::context_line(&v.ctx)).small().color(Palette::TEXT_DIM))
                .on_hover_text("What the prompt is checked against");
        });
    });
    ui.add_space(4.0);
    if report.issues.is_empty() {
        prompt_common::icon_line(ui, icons::CHECK, Palette::OK, "No problems found.");
    }
    let mut issues: Vec<&LintIssue> = report.issues.iter().collect();
    issues.sort_by_key(|i| (i.severity, i.line.unwrap_or(usize::MAX)));
    for (i, issue) in issues.into_iter().enumerate() {
        prompt_common::issue_row(ui, i, issue);
    }
    if let Some(fix) = writer::fix_from_report(report) {
        ui.add_space(4.0);
        let button = egui::Button::new(format!("{} Fix from check", icons::FIX)).min_size(egui::vec2(0.0, 26.0));
        let resp = ui
            .add_enabled(!running, button)
            .on_hover_text(format!(
                "Plan a fix of these problems with {}, then make a new version from v{} (a cut-off prompt is \
                 written again whole)",
                model.mid(),
                index + 1
            ))
            .on_disabled_hover_text("Wait until the fix that runs has finished");
        if resp.clicked() {
            acts.send = Some((index, fix));
        }
    }
}

/// The library's fixes as chips in two columns (labels cut to fit; the tooltip has it all).
fn fix_chips(ui: &mut Ui, fixes: &[String], fs: &mut FixState) {
    const COLUMNS: usize = 2;
    const GAP: f32 = 4.0;
    let chip_w = ((ui.available_width() - GAP * (COLUMNS - 1) as f32) / COLUMNS as f32).floor();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(GAP, GAP);
        for row in fixes.chunks(COLUMNS) {
            ui.horizontal(|ui| {
                for fix in row {
                    let label = RichText::new(short_fix_label(fix)).size(12.0);
                    let resp = ui.add_sized([chip_w, 24.0], egui::Button::new(label).truncate());
                    let resp = resp.on_hover_ui(|ui| {
                        ui.set_max_width(320.0);
                        ui.label(fix.as_str());
                        ui.label(
                            RichText::new("Click to put it into the field, fill in the <...> parts, then Fix.")
                                .small()
                                .color(Palette::TEXT_DIM),
                        );
                    });
                    if resp.clicked() {
                        fs.fix_text = fix.clone();
                        fs.focus_fix = true;
                    }
                }
            });
        }
    });
}

/// Colour of a version's score (red with errors, green from 90, else yellow).
fn score_tint(report: &LintReport) -> Color32 {
    prompt_common::score_color(report)
}

/// `text` on one line, cut at about `max` characters.
fn shorten(text: &str, max: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max {
        return line;
    }
    let cut: String = line.chars().take(max).collect();
    format!("{}…", cut.trim_end())
}

/// Chip label of a fix: its first clause (the part before `: ` / ` (` / `. `). The button cuts
/// it to its width; the tooltip shows the whole fix.
fn short_fix_label(fix: &str) -> String {
    let mut head = fix.trim();
    for separator in [": ", " (", ". "] {
        if let Some(i) = head.find(separator) {
            if i >= 8 {
                head = &head[..i];
            }
        }
    }
    // `<...>` placeholders read better as one ellipsis character when the label is cut.
    head.trim_end_matches(['.', ':', ' ']).replace("<...>", "<…>")
}

#[cfg(test)]
mod tests {
    use super::*;
    use bh3::gen::Mode;

    const PROMPT: &str = include_str!("../../tests/fixtures/good_r2v_romance_1.txt");

    fn ctx() -> LintContext {
        LintContext { mode: Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() }
    }

    /// A version made from `parent` by `fix`.
    fn fixed(fs: &mut FixState, parent: usize, fix: &str) {
        let v = Version::new(PROMPT, ctx(), Some(format!("h{}", fs.versions.len() + 1)));
        let v = v.made_from(parent, &fs.versions[parent], Some(fix.to_string()));
        fs.versions.push(v);
    }

    #[test]
    fn fix_labels_are_short() {
        assert_eq!(
            short_fix_label("This is a single take: use only [Shot 1] and no times inside it."),
            "This is a single take"
        );
        assert_eq!(short_fix_label("Remove the music (non_diegetic_music: N/A)."), "Remove the music");
        assert_eq!(
            short_fix_label("Change her outfit to <...> and mark her partially_preserved."),
            "Change her outfit to <…> and mark her partially_preserved"
        );
        assert_eq!(short_fix_label("Give it a film look: 35mm, soft grain."), "Give it a film look");
        assert_eq!(shorten("a  b\nc", 10), "a b c");
        assert_eq!(shorten("abcdefghij klm", 10), "abcdefghij…");
    }

    #[test]
    fn a_plan_goes_on_from_the_version_its_last_step_made() {
        let mut fs = FixState::default();
        fs.start(PROMPT, ctx(), None, None);
        fixed(&mut fs, 0, "step 1");
        let step = |t: &str| planning::PlanStep { fix: t.into(), edits: "- x".into(), title: t.into() };
        fs.plan_steps = VecDeque::from([step("step 2"), step("step 3")]);
        // Step 1 became v2: step 2 is made from it.
        assert_eq!(after_step(&mut fs, (1, 3), true), Ok(Some(1)));
        // The last step: nothing follows.
        fs.plan_steps.clear();
        assert_eq!(after_step(&mut fs, (3, 3), true), Ok(None));
        // A step that failed (or was cut off) stops the rest.
        fs.plan_steps = VecDeque::from([step("step 3")]);
        let stopped = after_step(&mut fs, (2, 3), false).unwrap_err();
        assert!(stopped.starts_with("The plan stopped at step 2 of 3"), "{stopped}");
        assert!(fs.plan_steps.is_empty());
        // Starting over drops what is left of a plan.
        fs.plan_steps = VecDeque::from([step("step 3")]);
        fs.start(PROMPT, ctx(), None, None);
        assert!(fs.plan_steps.is_empty());
    }

    #[test]
    fn a_fix_carries_the_fixes_of_its_line() {
        let mut fs = FixState::default();
        let entry = HistoryEntry::new(Mode::R2v, &format!("Ref 1: a woman.{}before", bh3::history::FIX_MARKER), PROMPT);
        let source = SentRequest::of_entry(&entry);
        fs.start(PROMPT, ctx(), Some(source), Some("h1".into()));
        fixed(&mut fs, 0, "red dress"); // v2
        fixed(&mut fs, 1, "complete it"); // v3
        fixed(&mut fs, 0, "film look"); // v4, a branch from v1
        assert_eq!(fs.fixes_of(2), vec!["before", "red dress", "complete it"]);
        assert_eq!(fs.fixes_of(3), vec!["before", "film look"], "a branch skips the other line");
        assert_eq!(fs.line_of(2), vec![0, 1, 2]);

        // v3 fixed again: the request and the whole line go along, the parent is v3's entry.
        let job = fs.job_for(2, "smile".into(), GenParams::prompt_writer());
        let f = job.followup.as_ref().unwrap();
        let marker = bh3::history::FIX_MARKER;
        assert_eq!(f.previous_request, format!("Ref 1: a woman.{marker}before{marker}red dress{marker}complete it"));
        assert_eq!((f.fix.as_str(), f.parent_id.as_deref()), ("smile", Some("h3")));
        let last = &writer::build_messages(&Library::builtin(), &job)[3].content;
        assert!(last.contains("- red dress\n- complete it\n\nNow this fix:\nsmile"), "{last}");

        // A finished fix becomes the newest version, made from v3, selected.
        let outcome = WriteOutcome {
            prompt: PROMPT.to_string(),
            reasoning: String::new(),
            lint: lint::lint(PROMPT, &ctx()),
            result: bh3::client::ChatResult { finish_reason: "stop".into(), ..Default::default() },
            history_id: Some("h5".into()),
            edits: None,
        };
        let running = FixJob {
            id: 7,
            from: 2,
            fix: "smile".into(),
            job,
            streamed: String::new(),
            reasoning: String::new(),
            plan: None,
            step: None,
            phase: String::new(),
            started: 0.0,
            cancel_requested: false,
            plan_step: None,
        };
        let toasts = fs.finish(running, &outcome);
        assert!(toasts[0].1.starts_with("v5 written"), "{toasts:?}");
        assert_eq!((fs.selected, fs.versions[4].parent, fs.versions[4].fix.as_deref()), (4, Some(2), Some("smile")));
        assert_eq!(fs.sent_of(4).unwrap().fixes, vec!["before", "red dress", "complete it", "smile"]);
    }

    #[test]
    fn changes_are_against_the_parent_or_the_chosen_version() {
        let mut fs = FixState::default();
        fs.start("summary: she wears a white dress.", ctx(), None, None);
        let red = Version::new("summary: she wears a red dress and smiles.", ctx(), None);
        fs.versions.push(red.made_from(0, &fs.versions[0], Some("red dress".into())));
        let film = Version::new("summary: she wears a red dress, film look.", ctx(), None);
        fs.versions.push(film.made_from(1, &fs.versions[1], Some("film look".into())));
        assert_eq!(fs.versions[1].delta, Some((2, 4)), "white dress. -> red dress and smiles.");

        // v1 has nothing to compare with until one is chosen.
        assert!(fs.changes().is_none());
        fs.selected = 2;
        assert_eq!(fs.compared(), Some(1));
        let (removed, added) = diff::word_counts(fs.changes().unwrap());
        assert_eq!((removed, added), (3, 3), "dress and smiles. -> dress, film look.");
        fs.compare_with = Some(0);
        assert_eq!(fs.compared(), Some(0));
        assert_eq!(fs.diff.as_ref().map(|(pair, _)| *pair), Some((1, 2)), "worked out again only when asked");
        assert!(fs.changes().is_some());
        assert_eq!(fs.diff.as_ref().map(|(pair, _)| *pair), Some((0, 2)));
        // Comparing with itself falls back to the parent.
        fs.compare_with = Some(2);
        assert_eq!(fs.compared(), Some(1));
    }

    #[test]
    fn fixes_go_the_way_the_settings_say() {
        let mut fs = FixState::default();
        fs.start(PROMPT, ctx(), None, None);
        let mut config = AppConfig::default();
        // Two steps by default, thinking high (xhigh) for both.
        let job = fix_job(&fs, &config, 0, "Make him a boy.".into());
        let focused = job.focused.as_ref().expect("two steps");
        assert_eq!((job.params.thinking, focused.apply_params.thinking), (ThinkingMode::High, ThinkingMode::High));
        assert!(job.needs_edits());
        // One step thinks high too, with room for it.
        config.fix_method = FixMethod::OneStep;
        let job = fix_job(&fs, &config, 0, "Make him a boy.".into());
        assert!(job.focused.is_none());
        assert_eq!((job.params.thinking, job.params.max_tokens), (ThinkingMode::High, 32_768));
        assert_eq!(thinking_hint(FixMethod::TwoSteps, ThinkingMode::Low).1, Palette::WARN);
        assert_eq!(thinking_hint(FixMethod::OneStep, ThinkingMode::High).1, Palette::TEXT_FAINT);
    }

    #[test]
    fn a_fix_shows_bonsai_the_pictures_and_video_shots_ticked() {
        use bh3::request::{RefImage, RefRole, RequestSpec};
        let dir = std::env::temp_dir().join(format!("bh3-fix-show-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = |name: &str, w: u32, h: u32| {
            let path = dir.join(name);
            image::RgbImage::from_pixel(w, h, image::Rgb([90, 90, 90])).save(&path).expect("save");
            path
        };
        let her = file("her.jpg", 640, 960);
        let stills = [file("s1.jpg", 1024, 512), file("s2.jpg", 1024, 512), file("s3.jpg", 1024, 512)];
        let spec = RequestSpec {
            refs: vec![
                RefImage { role: RefRole::PersonAndPlace, image_path: Some(her.clone()), ..RefImage::default() },
                RefImage { role: RefRole::Outfit, description: "a red dress".into(), ..RefImage::default() },
            ],
            duration_s: 6,
            video: Some(video::RefVideo {
                path: Some(dir.join("dance.mp4")),
                shots: [0.0, 3.036, 7.5].map(|s| video::VideoShot { start_s: s, ..Default::default() }).to_vec(),
                ..video::RefVideo::default()
            }),
            ..RequestSpec::default()
        };
        let mut fs = FixState::default();
        let source = SentRequest { spec: Some(spec), ..SentRequest::default() };
        fs.start(PROMPT, ctx(), Some(source), None);

        // Offered: the pictures with a file, and the video; nothing is ticked.
        assert_eq!(fs.show.pictures.len(), 1);
        assert_eq!(
            (fs.show.pictures[0].label.as_str(), fs.show.pictures[0].tokens),
            ("<Picture 1> (Person + place)", 600)
        );
        assert_eq!(fs.show.ticked(), (0, 0));
        assert_eq!(fs.show.shown(&[]).map(|s| s.len()), Ok(0));

        // The video ticked waits for its stills; then the 6 s clip (real 6.58 s) shows two shots.
        let v = fs.show.video.as_mut().expect("video");
        assert_eq!(v.starts.as_deref(), Some(&[0.0, 3.036, 7.5][..]));
        v.on = true;
        v.scan = Some(9);
        assert!(fs.show.waiting().is_some_and(|w| w.contains("ffmpeg")));
        assert!(fs.show.shown(&[]).is_err());
        let scan = video::VideoScan {
            starts: vec![0.0, 3.036, 7.5],
            strips: stills.to_vec(),
            info: video::VideoInfo { length_s: 9.98, ..Default::default() },
            ..Default::default()
        };
        assert!(!shown_video_event(&mut fs, &Event::VideoScanned { id: 8, scan: Box::new(scan.clone()) }), "not ours");
        assert!(shown_video_event(&mut fs, &Event::VideoScanned { id: 9, scan: Box::new(scan) }));
        fs.show.pictures[0].on = true;
        assert_eq!(fs.show.ticked(), (3, 600 + 2 * 512));
        let shown = fs.show.shown(&[]).expect("shown");
        let labels: Vec<&str> = shown.iter().map(|s| s.label.as_str()).collect();
        assert_eq!(labels[0], "<Picture 1> (Person + place)");
        assert!(
            labels[1].starts_with("<Video 1> shot 1 (00:00.000 to 00:03.036)") && labels[1].contains("someone else")
        );
        assert!(labels[2].starts_with("<Video 1> shot 2 (00:03.036 to 00:07.500)"), "{}", labels[2]);
        // A picture the request sends already is not sent twice.
        assert_eq!(fs.show.shown(&[her]).map(|s| s.len()), Ok(2));

        // A failed scan says why, and a fix waits until the video is unticked.
        let v = fs.show.video.as_mut().expect("video");
        v.scan = Some(10);
        assert!(shown_video_event(&mut fs, &Event::VideoScanFailed { id: 10, error: "no ffmpeg".into() }));
        assert!(fs.show.waiting().is_some_and(|w| w.contains("no ffmpeg")));
        fs.show.video.as_mut().expect("video").on = false;
        assert_eq!(fs.show.shown(&[]).map(|s| s.len()), Ok(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pasted_prompt_has_no_request_until_a_fix() {
        let mut fs = FixState::default();
        fs.start(PROMPT, ctx(), None, None);
        assert!(fs.sent_of(0).is_none());
        let job = fs.job_for(0, "red dress".into(), GenParams::prompt_writer());
        assert!(job.followup.as_ref().unwrap().previous_request.is_empty());
        fixed(&mut fs, 0, "red dress");
        let sent = fs.sent_of(1).unwrap();
        assert_eq!(sent.fixes, vec!["red dress".to_string()]);
        assert_eq!(fs.job_for(1, "x".into(), GenParams::prompt_writer()).mode, Mode::R2v);
        assert_eq!(fs.find(&format!("  {PROMPT}\n")), Some(1), "the latest version with that prompt");
    }
}
