//! Fix plans before it changes the prompt ([`bh3::fix_plan`]): a fix (typed, from the library,
//! Fix from check, Match the video ...) first asks Bonsai what it understood and where it would
//! change what. The centre shows the plan: its reading of the fix (or another one), each change
//! with a tick and the new words to edit, what stays, a question; a field to say what to change
//! and Plan again. **Fix with this plan** writes the prompt again with the ticked changes as its
//! edit list (the second step of a two-step fix, whatever the fix setting) and every other word
//! kept; **Fix as I wrote it** skips the plan. Changing the LoRAs in the LoRAs card is not planned (it says exactly what
//! to do).

use bh3::fix_plan::{self, FixChange, FixPlan};
use bh3::gen::ChatMessage;

use super::*;

/// A fix being planned.
pub(super) struct Planning {
    /// The version it fixes.
    pub from: usize,
    /// The fix as the user gave it.
    pub fix: String,
    /// The plan request running, and when it was sent.
    job: Option<(JobId, f64)>,
    messages: Vec<ChatMessage>,
    answer: String,
    plan: Option<FixPlan>,
    /// Each change, ticked to make it, with the new words as edited.
    changes: Vec<(bool, FixChange)>,
    /// The reading of the fix: 0 Bonsai's, then its other readings.
    reading: usize,
    /// What the user wants changed in the plan (or the answer to its question).
    change: String,
    error: Option<String>,
    rounds: usize,
}

impl Planning {
    pub(super) fn job_id(&self) -> Option<JobId> {
        self.job.map(|(id, _)| id)
    }

    /// The reading chosen.
    fn reading_text(&self) -> String {
        let Some(plan) = &self.plan else { return String::new() };
        match self.reading {
            0 => plan.understood.clone(),
            n => plan.others.get(n - 1).cloned().unwrap_or_default(),
        }
    }

    fn ticked(&self) -> Vec<FixChange> {
        self.changes.iter().filter(|(on, _)| *on).map(|(_, c)| c.clone()).collect()
    }

    /// The agreed changes as the edit list the prompt is written with.
    pub(super) fn edits(&self) -> String {
        let keep = self.plan.as_ref().map_or("", |p| p.keep.as_str());
        fix_plan::edit_list(&self.ticked(), keep)
    }

    /// The fix with what was agreed.
    pub(super) fn agreed(&self) -> String {
        let keep = self.plan.as_ref().map_or("", |p| p.keep.as_str());
        fix_plan::agreed_fix(&self.fix, &self.reading_text(), &self.ticked(), keep)
    }
}

/// What the plan view asked for.
pub(super) enum PlanAct {
    /// Make the fix with the agreed plan.
    Apply,
    /// Make the fix as written, without the plan.
    AsWritten,
    /// Ask Bonsai again with the change.
    Again,
    Cancel,
}

/// Plan `fix` of version `from` (the first round).
pub(super) fn start(app: &mut AppState, from: usize, fix: String) {
    let fix = fix.trim().to_string();
    let fs = &app.fix;
    if fix.is_empty() || fs.job.is_some() || from >= fs.versions.len() {
        return;
    }
    if fs.planning.as_ref().is_some_and(|p| p.job.is_some()) {
        return;
    }
    if let Some(why) = write::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let messages = fix_plan::first_messages(&fs.versions[from].prompt, &fix);
    let id = app.submit(JobKind::Chat { messages: messages.clone(), params: fix_plan::params() });
    app.fix.planning = Some(Planning {
        from,
        fix,
        job: Some((id, app.time)),
        messages,
        answer: String::new(),
        plan: None,
        changes: Vec::new(),
        reading: 0,
        change: String::new(),
        error: None,
        rounds: 0,
    });
    app.fix.show_job = false;
}

/// The next round with what the user agreed and wants changed.
pub(super) fn again(app: &mut AppState) {
    if let Some(why) = write::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let Some(p) = app.fix.planning.as_mut().filter(|p| p.job.is_none()) else { return };
    let messages = if p.plan.is_some() {
        fix_plan::revise_messages(&p.messages, &p.answer, &p.agreed(), &p.change)
    } else {
        fix_plan::first_messages(app.fix.versions.get(p.from).map_or("", |v| v.prompt.as_str()), &p.fix)
    };
    p.messages = messages.clone();
    p.error = None;
    let id = app.submit(JobKind::Chat { messages, params: fix_plan::params() });
    let now = app.time;
    if let Some(p) = app.fix.planning.as_mut() {
        p.job = Some((id, now));
    }
}

/// Stop planning (the request is cancelled when it runs).
pub(super) fn cancel(app: &mut AppState) {
    if let Some(id) = app.fix.planning.take().and_then(|p| p.job_id()) {
        app.cancel(id);
    }
}

/// The plan's answer arrived (true when `ev` was the plan request's).
pub(super) fn on_event(fs: &mut FixState, ev: &Event) -> bool {
    let Some(p) = fs.planning.as_mut() else { return false };
    let Some(id) = p.job_id() else { return false };
    match ev {
        Event::ChatDone { id: done, result } if *done == id => {
            p.job = None;
            match fix_plan::parse(&result.content) {
                Some(plan) => {
                    p.answer = result.content.clone();
                    p.changes = plan.changes.iter().map(|c| (true, c.clone())).collect();
                    p.reading = 0;
                    p.plan = Some(plan);
                    p.rounds += 1;
                    p.change.clear();
                }
                None => p.error = Some("Bonsai's answer was not a plan: ask again, or fix as you wrote it".into()),
            }
            true
        }
        Event::JobFailed { id: failed, error } if *failed == id => {
            p.job = None;
            p.error = Some(error.clone());
            true
        }
        Event::JobCancelled(cancelled) if *cancelled == id => {
            p.job = None;
            true
        }
        Event::JobPhase { id: j, .. } | Event::JobDelta { id: j, .. } if *j == id => true,
        _ => false,
    }
}

/// The plan in the centre.
pub(super) fn view(ui: &mut Ui, p: &mut Planning, now: f64, blocked: Option<&str>) -> Option<PlanAct> {
    let mut act = None;
    let title = format!("Plan of the fix of v{}", p.from + 1);
    widgets::area_header(ui, &title, |ui| {
        if let Some((_, started)) = p.job {
            let secs = widgets::fmt_secs((now - started).max(0.0) as u64);
            let what = if p.rounds == 0 { "Bonsai is reading your fix..." } else { "Bonsai is thinking again..." };
            ui.label(RichText::new(format!("{what} {secs}")).color(Palette::TEXT_DIM));
            ui.add(egui::Spinner::new().size(14.0));
        } else if p.rounds > 1 {
            ui.label(RichText::new(format!("round {}", p.rounds)).color(Palette::TEXT_FAINT));
        }
    });
    ScrollArea::vertical().id_salt("fix-plan-scroll").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
            fix_quote(ui, &p.fix, Some(p.from));
            ui.add_space(8.0);
            ui.label(
                RichText::new(
                    "Nothing is changed yet. Check what Bonsai understood and what it would change; untick or edit \
                     a change, pick another reading or say what to change, then fix.",
                )
                .small()
                .color(Palette::TEXT_DIM),
            );
            ui.add_space(6.0);
            if let Some(error) = &p.error {
                write::icon_line(ui, icons::WARN, Palette::ERR, error);
                ui.add_space(6.0);
            }
            if let Some(plan) = p.plan.clone() {
                plan_body(ui, p, &plan);
            } else if p.job.is_some() {
                ui.label(RichText::new("Waiting for Bonsai's plan...").color(Palette::TEXT_DIM));
            }
            ui.add_space(10.0);
            ui.label(RichText::new("Change the plan").font(theme::semibold(13.0)).color(Palette::TEXT));
            let hint = if p.plan.as_ref().is_some_and(|pl| !pl.question.is_empty()) {
                "Answer the question, or say what to change"
            } else {
                "e.g. Only in the last shot. / Keep the smile, add the laugh after it."
            };
            ui.add(
                TextEdit::multiline(&mut p.change)
                    .id_salt("fix-plan-change")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text(hint),
            );
            ui.add_space(6.0);
            let idle = p.job.is_none();
            let why = if !idle { Some("Wait for Bonsai's plan") } else { blocked };
            ui.horizontal_wrapped(|ui| {
                let ticked = p.changes.iter().filter(|(on, _)| *on).count();
                let ready = why.is_none() && p.plan.is_some() && ticked > 0;
                let apply = widgets::primary_button(ui, &format!("{} Fix with this plan", icons::FIX), ready)
                    .on_hover_text(format!("Makes v{} with the ticked changes and nothing else", p.from + 2))
                    .on_disabled_hover_text(match why {
                        Some(w) => w,
                        None if p.plan.is_none() => "No plan yet",
                        None => "Tick at least one change",
                    });
                if apply.clicked() {
                    act = Some(PlanAct::Apply);
                }
                let again = ui
                    .add_enabled(why.is_none(), egui::Button::new(format!("{} Plan again", icons::RESTART)))
                    .on_hover_text("Bonsai thinks again with your changes")
                    .on_disabled_hover_text(why.unwrap_or_default());
                if again.clicked() {
                    act = Some(PlanAct::Again);
                }
                let raw = ui
                    .add_enabled(why.is_none(), egui::Button::new("Fix as I wrote it"))
                    .on_hover_text("Skip the plan: send the fix as you wrote it")
                    .on_disabled_hover_text(why.unwrap_or_default());
                if raw.clicked() {
                    act = Some(PlanAct::AsWritten);
                }
                if ui.button("Cancel").on_hover_text("Close the plan; the prompt stays as it is").clicked() {
                    act = Some(PlanAct::Cancel);
                }
            });
        });
    });
    act
}

/// What Bonsai understood, the other readings, the changes and what stays.
fn plan_body(ui: &mut Ui, p: &mut Planning, plan: &FixPlan) {
    ui.label(RichText::new("Bonsai understood").font(theme::semibold(13.0)).color(Palette::TEXT));
    if plan.others.is_empty() {
        ui.add(egui::Label::new(RichText::new(&plan.understood).color(Palette::TEXT)).wrap());
    } else {
        let readings = std::iter::once(&plan.understood).chain(plan.others.iter());
        for (i, text) in readings.enumerate() {
            let label = if i == 0 { text.clone() } else { format!("Or: {text}") };
            ui.radio_value(&mut p.reading, i, label);
        }
    }
    if !plan.question.is_empty() {
        ui.add_space(4.0);
        write::icon_line(ui, icons::INFO, Palette::INFO, &plan.question);
    }
    ui.add_space(8.0);
    let n = p.changes.len();
    let head = match n {
        0 => "No change found: say what to change, or fix as you wrote it".to_string(),
        1 => "The change".to_string(),
        n => format!("The {n} changes"),
    };
    ui.label(RichText::new(head).font(theme::semibold(13.0)).color(Palette::TEXT));
    for (i, (on, change)) in p.changes.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(Palette::PANEL_BODY)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.checkbox(on, "");
                    let place =
                        if change.place.is_empty() { format!("Change {}", i + 1) } else { change.place.clone() };
                    ui.label(RichText::new(place).strong().color(Palette::TEXT));
                });
                ui.add_enabled_ui(*on, |ui| {
                    if !change.now.is_empty() {
                        let now = RichText::new(format!("now: {}", change.now)).small().strikethrough();
                        ui.add(egui::Label::new(now.color(Palette::ERR.gamma_multiply(0.85))).wrap());
                    }
                    ui.add(
                        TextEdit::multiline(&mut change.will)
                            .id_salt(("fix-plan-will", i))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY),
                    );
                });
            });
        ui.add_space(4.0);
    }
    if !plan.keep.is_empty() {
        ui.add_space(4.0);
        write::icon_line(ui, icons::CHECK, Palette::OK, &format!("Stays: {}", plan.keep));
    }
}

/// `BH3_FIX_PLAN_DEMO=1` (screenshots): a plan as Bonsai gives it.
pub(super) fn demo(fs: &mut FixState) {
    if fs.planning.is_some() || std::env::var("BH3_FIX_PLAN_DEMO").is_err() || fs.versions.is_empty() {
        return;
    }
    let answer = "UNDERSTOOD: She should laugh at the end of the clip instead of only smiling.
CHANGE: [Shot 3] | she smiles softly at the camera | she laughs, head tipped back, then smiles at the camera
CHANGE: summary | ends on her smile | ends on her laugh
KEEP: Her looks, the place, the camera and the other shots.
OTHER: She laughs through the whole clip.
QUESTION: Should the laugh be loud and open, or a quiet giggle?";
    let plan = fix_plan::parse(answer);
    fs.planning = Some(Planning {
        from: fs.selected,
        fix: "make her laugh at the end".to_string(),
        job: None,
        messages: Vec::new(),
        answer: answer.to_string(),
        changes: plan.as_ref().map(|pl| pl.changes.iter().map(|c| (true, c.clone())).collect()).unwrap_or_default(),
        plan,
        reading: 0,
        change: String::new(),
        error: None,
        rounds: 1,
    });
}
