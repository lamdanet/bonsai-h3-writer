//! New action workspace ([`bh3::new_action`]): a prompt that works and a new action in your own
//! words; one button writes the prompt again with only the action changed (no plan screen): a
//! short request for each shot's framing and camera, then the prompt written from those with the
//! new action (the old action is not shown to the model: it copied it).
//!
//! Left: the working prompt (pasted, or the last one from History) and the new action, Write the
//! new prompt / Stop. Right: the new prompt as it streams, then with its check, Copy, Use as the
//! working prompt (to change the action again).

use bh3::lint::LintReport;
use bh3::service::{Event, JobId, JobKind};
use eframe::egui::{self, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::prompt_common;
use super::text_menu;
use super::theme::{self, Palette};
use super::widgets::{self, icons};

#[derive(Default)]
pub struct ActionState {
    /// The prompt that works.
    prompt: String,
    action: String,
    /// The job writing, when it started and what it streamed.
    job: Option<(JobId, f64)>,
    phase: String,
    streamed: String,
    /// The prompt it was written from (its looks come back) and the new one.
    from: String,
    result: String,
    /// The first request runs: each shot's framing and camera alone.
    framing: bool,
    lint: Option<LintReport>,
    error: Option<String>,
}

#[derive(Default)]
struct Acts {
    write: bool,
    stop: bool,
    latest: bool,
    reuse: bool,
    copy: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    let now = app.time;
    let model = app.model_name();
    let st = &mut app.action;
    if st.job.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let mut acts = Acts::default();
    egui::SidePanel::left("action-left")
        .resizable(true)
        .default_width(460.0)
        .width_range(340.0..=720.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("action-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
                left(ui, st, model.mid(), now, &mut acts);
            });
        });
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12))).show(
        ctx,
        |ui| {
            ScrollArea::vertical().id_salt("action-right-scroll").auto_shrink([false, false]).show(ui, |ui| {
                right(ui, st, &model.to_string(), now, &mut acts);
            });
        },
    );
    apply(app, ctx, acts);
}

fn left(ui: &mut Ui, st: &mut ActionState, model: &str, now: f64, acts: &mut Acts) {
    ui.label(RichText::new("The prompt that works").font(theme::semibold(14.0)));
    ui.horizontal(|ui| {
        let text = "Paste it, or take the last one written.";
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        if ui.small_button(format!("{} Last from History", icons::HISTORY)).clicked() {
            acts.latest = true;
        }
    });
    let id = egui::Id::new("action-prompt");
    text_menu::replay(ui, id);
    let edit = TextEdit::multiline(&mut st.prompt)
        .id(id)
        .desired_rows(16)
        .desired_width(f32::INFINITY)
        .font(egui::FontId::monospace(12.0))
        .hint_text("subject_definitions: ...");
    let resp = ui.add(edit);
    text_menu::menu(&resp, &st.prompt);
    ui.add_space(8.0);
    ui.label(RichText::new("The new action").font(theme::semibold(14.0)));
    let text = format!(
        "What should happen instead, in your own words. {model} keeps who is in it, the looks, the place and the \
         style, and writes the action as you say it, even if the guide would not."
    );
    ui.add(egui::Label::new(RichText::new(text).small().color(Palette::TEXT_DIM)).wrap());
    let id = egui::Id::new("action-action");
    text_menu::replay(ui, id);
    let edit = TextEdit::multiline(&mut st.action)
        .id(id)
        .desired_rows(5)
        .desired_width(f32::INFINITY)
        .hint_text("e.g. the character turns around, kneels down and waves with both hands");
    let resp = ui.add(edit);
    text_menu::menu(&resp, &st.action);
    ui.add_space(6.0);
    match st.job {
        Some((_, since)) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let phase = if st.phase.is_empty() { "Writing..." } else { st.phase.as_str() };
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("{phase} {secs}")).color(Palette::TEXT_DIM));
                if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                    acts.stop = true;
                }
            });
        }
        None => {
            let ready = bh3::variants::parts(&st.prompt).is_some() && !st.action.trim().is_empty();
            if widgets::primary_button(ui, &format!("{} Write the new prompt", icons::WRITE), ready).clicked() {
                acts.write = true;
            }
            let hint = match () {
                _ if st.prompt.trim().is_empty() => "Paste the prompt first.",
                _ if bh3::variants::parts(&st.prompt).is_none() => {
                    "This is not a whole H3 prompt (its sections and [Shot N] lines)."
                }
                _ if st.action.trim().is_empty() => "Write the new action.",
                _ => "",
            };
            if !hint.is_empty() {
                ui.label(RichText::new(hint).small().color(Palette::TEXT_DIM));
            }
        }
    }
    if let Some(e) = &st.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

fn right(ui: &mut Ui, st: &mut ActionState, model: &str, now: f64, acts: &mut Acts) {
    ui.label(RichText::new("The new prompt").font(theme::semibold(15.0)));
    if let Some((_, since)) = st.job {
        let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
        ui.label(RichText::new(format!("{model} is writing it... {secs}")).color(Palette::TEXT_DIM));
        if !st.streamed.is_empty() {
            let mut shown = st.streamed.clone();
            ui.add(TextEdit::multiline(&mut shown).desired_width(f32::INFINITY).desired_rows(24).interactive(false));
        }
        return;
    }
    if st.result.trim().is_empty() {
        let text = "Paste a prompt that works and say the new action (left): the new prompt comes here.";
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    }
    ui.horizontal(|ui| {
        if ui.button(format!("{} Copy", icons::COPY)).clicked() {
            acts.copy = true;
        }
        let tip = "Put it on the left, to give it another action";
        if ui.button(format!("{} Use as the working prompt", icons::UNDO)).on_hover_text(tip).clicked() {
            acts.reuse = true;
        }
        if let Some(r) = &st.lint {
            let color = if r.errors() > 0 {
                Palette::ERR
            } else if r.warnings() > 0 {
                Palette::WARN
            } else {
                Palette::OK
            };
            widgets::score_ring(ui, r.score, color, 26.0);
            ui.label(RichText::new(format!("{} words · {}", r.word_count, r.summary())).color(Palette::TEXT_DIM));
        }
    });
    ui.add_space(6.0);
    let accent = theme::accent(ui.ctx());
    let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
        let mut job = widgets::prompt_layout(s, egui::FontId::monospace(12.5), accent);
        job.wrap.max_width = wrap;
        ui.fonts(|f| f.layout_job(job))
    };
    let edit =
        TextEdit::multiline(&mut st.result).desired_width(f32::INFINITY).desired_rows(24).layouter(&mut layouter);
    ui.add(edit);
    if let Some(r) = st.lint.as_ref().filter(|r| !r.issues.is_empty()) {
        egui::CollapsingHeader::new(format!("The check ({} notes)", r.issues.len())).id_salt("action-check").show(
            ui,
            |ui| {
                for issue in &r.issues {
                    ui.label(
                        RichText::new(format!("• {}", issue.message)).color(widgets::severity_color(issue.severity)),
                    );
                }
            },
        );
    }
}

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Acts) {
    if acts.latest {
        match bh3::history::latest() {
            Some(entry) => app.action.prompt = entry.output,
            None => app.toast(ToastKind::Warn, "History has no prompt yet"),
        }
    }
    if acts.reuse {
        let st = &mut app.action;
        st.prompt = std::mem::take(&mut st.result);
        st.lint = None;
        st.action.clear();
    }
    if acts.copy {
        ctx.copy_text(app.action.result.clone());
        app.toast(ToastKind::Ok, "Copied");
    }
    if acts.stop {
        if let Some((id, _)) = app.action.job {
            app.cancel(id);
        }
    }
    if acts.write && app.action.job.is_none() {
        if let Some(why) = prompt_common::bonsai_blocked(app) {
            app.toast(ToastKind::Warn, why);
            return;
        }
        // First each shot's framing and camera alone: the old action never reaches the writing.
        let Some(messages) = bh3::new_action::camera_messages(&app.action.prompt) else { return };
        let id = app.submit(JobKind::Chat { messages, params: bh3::new_action::camera_params() });
        let st = &mut app.action;
        st.job = Some((id, app.time));
        st.from = st.prompt.clone();
        st.framing = true;
        st.phase = "Reading how each shot is filmed...".to_string();
        st.streamed.clear();
        st.error = None;
    }
}

/// The model's answers: the shots' framing and camera, then the new prompt.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.action;
    let Some((id, started)) = st.job else { return };
    match ev {
        Event::JobPhase { id: got, phase } if *got == id && !st.framing => st.phase = phase.clone(),
        Event::JobDelta { id: got, content, .. } if *got == id && !st.framing => st.streamed.push_str(content),
        Event::ChatDone { id: got, result } if *got == id && st.framing => {
            st.framing = false;
            let cameras = bh3::new_action::parse_cameras(&result.content);
            let Some(stubbed) = bh3::new_action::stub(&st.from, &cameras) else {
                st.job = None;
                st.error = Some("The prompt has no [Shot N] lines.".into());
                return;
            };
            let mut job = bh3::new_action::job(&stubbed, &st.action, None, app.config.fix_params());
            job.save_history = app.config.save_history;
            let id = app.submit(JobKind::Write(job));
            let st = &mut app.action;
            st.job = Some((id, started));
            st.phase = "Writing the new action...".to_string();
        }
        Event::WriteDone { id: got, outcome } if *got == id => {
            st.job = None;
            st.result = bh3::new_action::keep_looks(&st.from, &outcome.prompt);
            let ctx = bh3::lint::LintContext { mode: bh3::gen::Mode::R2v, ..Default::default() };
            st.lint = Some(bh3::lint::lint(&st.result, &ctx));
            let same = bh3::new_action::unchanged_shots(&st.from, &st.result);
            if !same.is_empty() {
                let names: Vec<String> = same.iter().map(|n| format!("[Shot {n}]")).collect();
                st.error = Some(format!(
                    "{} may still tell the old action (or none): check it, or Write again.",
                    names.join(" and ")
                ));
            }
        }
        Event::JobFailed { id: got, error } if *got == id => {
            st.job = None;
            st.framing = false;
            st.error = Some(format!("The prompt could not be written: {error}"));
        }
        Event::JobCancelled(got) if *got == id => {
            st.job = None;
            st.framing = false;
        }
        _ => {}
    }
}
