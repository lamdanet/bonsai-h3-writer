//! Pieces the prompt pages share: what a prompt was written from ([`SentRequest`]) and how it is
//! handed to the Fix workspace ([`Handoff`]), the follow-up fix job ([`followup_job`]), whether
//! Bonsai can take a job ([`bonsai_blocked`], [`needs_start`]), and small widgets and number
//! formats (the check's issue rows, score colours, picture covers).

use bh3::gen::{GenParams, Mode};
use bh3::history::HistoryEntry;
use bh3::lengths;
use bh3::lint::{LintContext, LintIssue, LintReport, Severity};
use bh3::request::{RefRole, RequestSpec};
use bh3::server::ServerState;
use bh3::service::StatusSnapshot;
use bh3::writer::{self, FollowUp, WriteJob};
use eframe::egui::{self, Color32, CornerRadius, Rect, RichText, Sense, Ui};
use serde::{Deserialize, Serialize};

use super::app::{AppState, Workspace};
use super::theme::Palette;
use super::widgets::{self, icons};

/// Hover fill of clickable list rows (lint issues).
const ROW_HOVER: Color32 = Color32::from_rgb(36, 40, 49);

/// The request behind the current prompt (the earlier turn of a follow-up fix).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct SentRequest {
    pub(super) mode: Mode,
    pub(super) text: String,
    /// The form when it was sent (its pictures go along with fixes; Fix offers its pictures and
    /// video to show Bonsai).
    pub(super) spec: Option<RequestSpec>,
    /// `text` was built from `spec` (then the form is saved to History with the fixes).
    pub(super) form_text: bool,
    pub(super) lint_ctx: LintContext,
    /// The fixes that made the prompt from the answer to `text`, oldest first (a later fix sends
    /// them along, so a prompt written again keeps them). `text` is empty for a pasted prompt.
    pub(super) fixes: Vec<String>,
}

/// The prompt on the Write page, handed over to the Fix workspace.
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

    /// The request of a form (`job` built from `spec`).
    pub(super) fn of_form(spec: &RequestSpec, job: &WriteJob) -> Self {
        Self {
            mode: spec.mode,
            text: job.request.clone(),
            spec: Some(spec.clone()),
            form_text: true,
            lint_ctx: job.lint_ctx.clone(),
            fixes: Vec::new(),
        }
    }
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

// ---------------------------------------------------------------------------------------------
// Bonsai
// ---------------------------------------------------------------------------------------------

/// A line next to a page's main button.
pub(super) struct Hint {
    pub text: String,
    pub color: Color32,
    /// Workspace that solves it (an "Open" button).
    pub open: Option<Workspace>,
}

/// Whether Bonsai can take a job now and what to say about it.
pub(super) struct BonsaiView {
    /// Bonsai can take a job (running, starting, or auto-start can start it).
    pub can_run: bool,
    pub hint: Option<Hint>,
    /// Bonsai is stopped and does not start by itself: the main button starts it first.
    pub start_first: bool,
}

/// What the main buttons need to know about Bonsai (the service starts it by itself with
/// auto-start; else the user's click does, see [`needs_start`]).
pub(super) fn bonsai_view(app: &AppState) -> BonsaiView {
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
        // The button starts it (`start_first`).
        _ => (true, dim("Bonsai is off: the button starts it (~7.7 GB of graphics memory: close ComfyUI first)")),
    };
    let start_first = status.install_ok
        && !app.config.auto_start
        && known
        && matches!(status.state, ServerState::Stopped | ServerState::Failed(_));
    BonsaiView { can_run, hint, start_first }
}

/// Bonsai is off and does not start by itself: a button that runs a job starts it first (the
/// user's click, never by itself).
pub fn needs_start(app: &AppState) -> bool {
    bonsai_view(app).start_first
}

/// Why Bonsai cannot take a job now (`None`: it can, maybe after an auto-start).
pub fn bonsai_blocked(app: &AppState) -> Option<String> {
    let view = bonsai_view(app);
    (!view.can_run).then(|| view.hint.map_or_else(|| "Bonsai cannot take a job now".to_string(), |h| h.text))
}

// ---------------------------------------------------------------------------------------------
// Widgets
// ---------------------------------------------------------------------------------------------

/// One issue of a check: icon, message, code and line. Returns true when a row with a line was
/// clicked.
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

// ---------------------------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_context() {
        assert_eq!(plural(1, "ref", "refs"), "1 ref");
        assert_eq!(plural(3, "ref", "refs"), "3 refs");
        assert_eq!(thousands(3354), "3,354");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1_234_567), "1,234,567");
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(6.0), ref_count: Some(2), ..LintContext::default() };
        assert_eq!(context_line(&ctx), "r2v · 6 s (6.58 s) · 2 refs");
    }
}
