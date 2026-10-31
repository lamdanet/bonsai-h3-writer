//! Fix plans before it changes the prompt ([`bh3::fix_plan`]): a fix (typed, from the library,
//! Fix from check, Match the video ...) first asks Bonsai what it understood and where it would
//! change what. The centre shows the plan as cards, like Write's plan:
//!
//! - **What you meant**: Bonsai's reading, its other readings and the readings of earlier rounds
//!   (they stay, so one can always be picked again), and "In my words" to type your own.
//! - **Changes**: per place the words now (struck through) and the new words to edit, ticked.
//! - What stays, Bonsai's question, and a field to say what to change for **Plan again**.
//!
//! **Fix with this plan** writes the prompt again with the ticked changes as its edit list (the
//! second step of a two-step fix, whatever the fix setting) and every other word kept; **Fix as I
//! wrote it** skips the plan. Changing the LoRAs in the LoRAs card is not planned (it says exactly
//! what to do).

use bh3::fix_plan::{self, FixChange, FixPlan};
use bh3::gen::ChatMessage;

use super::*;

/// Readings kept to choose from (Bonsai's newest first).
const MAX_READINGS: usize = 5;
/// The plan's column is no wider than this (long lines are hard to read).
const COLUMN: f32 = 780.0;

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
    /// What the fix may mean: Bonsai's newest reading first, then its others and those of
    /// earlier rounds.
    readings: Vec<String>,
    /// The reading chosen: an index into `readings`, or `readings.len()` for `own`.
    reading: usize,
    /// The reading in the user's words.
    own: String,
    /// What the user wants changed in the plan (or the answer to its question).
    change: String,
    error: Option<String>,
    rounds: usize,
    /// The reading the changes were planned for.
    planned_for: String,
}

impl Planning {
    fn new(from: usize, fix: String, job: Option<(JobId, f64)>, messages: Vec<ChatMessage>) -> Self {
        Planning {
            from,
            fix,
            job,
            messages,
            answer: String::new(),
            plan: None,
            changes: Vec::new(),
            readings: Vec::new(),
            reading: 0,
            own: String::new(),
            change: String::new(),
            error: None,
            rounds: 0,
            planned_for: String::new(),
        }
    }

    pub(super) fn job_id(&self) -> Option<JobId> {
        self.job.map(|(id, _)| id)
    }

    /// The reading chosen.
    fn reading_text(&self) -> String {
        match self.readings.get(self.reading) {
            Some(r) => r.clone(),
            None => self.own.trim().to_string(),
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

    /// Another reading than the one the changes were planned for is chosen: the changes do not
    /// fit it, Plan this reading asks for its changes.
    fn other_reading(&self) -> bool {
        let chosen = self.reading_text();
        self.plan.is_some() && !chosen.trim().is_empty() && !same_text(&chosen, &self.planned_for)
    }

    /// A new plan: its readings first, then the earlier ones not said again; Bonsai's new reading
    /// (made with the user's choice) is chosen.
    fn take_plan(&mut self, plan: FixPlan, answer: &str) {
        let mut readings: Vec<String> =
            std::iter::once(plan.understood.clone()).chain(plan.others.iter().cloned()).collect();
        for old in std::mem::take(&mut self.readings) {
            if !readings.iter().any(|r| same_text(r, &old)) {
                readings.push(old);
            }
        }
        readings.retain(|r| !r.trim().is_empty());
        readings.truncate(MAX_READINGS);
        self.readings = readings;
        self.reading = 0;
        self.answer = answer.to_string();
        self.changes = plan.changes.iter().map(|c| (true, c.clone())).collect();
        self.planned_for = plan.understood.clone();
        self.plan = Some(plan);
        self.rounds += 1;
        self.change.clear();
    }
}

/// The same words, whatever the case, spaces and end mark.
fn same_text(a: &str, b: &str) -> bool {
    let norm =
        |s: &str| s.trim().trim_end_matches(['.', '!']).split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    norm(a) == norm(b)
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
    app.fix.planning = Some(Planning::new(from, fix, Some((id, app.time)), messages));
    app.fix.show_job = false;
}

/// The next round with what the user agreed and wants changed.
pub(super) fn again(app: &mut AppState) {
    if let Some(why) = write::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let Some(p) = app.fix.planning.as_mut().filter(|p| p.job.is_none()) else { return };
    let messages = if p.other_reading() {
        // Another meaning: its own changes, not the old ones.
        fix_plan::reread_messages(&p.messages, &p.answer, &p.reading_text(), &p.change)
    } else if p.plan.is_some() {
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
                Some(plan) => p.take_plan(plan, &result.content),
                None => p.error = Some("Bonsai's answer was not a plan: plan again, or fix as you wrote it".into()),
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

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

/// The plan in the centre.
pub(super) fn view(ui: &mut Ui, p: &mut Planning, now: f64, blocked: Option<&str>) -> Option<PlanAct> {
    let mut act = None;
    let title = match p.rounds {
        0 | 1 => format!("Plan  ·  fix of v{}", p.from + 1),
        n => format!("Plan  ·  fix of v{}  ·  round {n}", p.from + 1),
    };
    widgets::area_header(ui, &title, |ui| {
        if ui.small_button(icons::CLOSE).on_hover_text("Close the plan: the prompt stays as it is (Esc)").clicked() {
            act = Some(PlanAct::Cancel);
        }
        if let Some((_, started)) = p.job {
            let secs = widgets::fmt_secs((now - started).max(0.0) as u64);
            let what = if p.rounds == 0 { "Bonsai is reading your fix" } else { "Bonsai is thinking again" };
            ui.label(RichText::new(format!("{what}... {secs}")).color(Palette::TEXT_DIM));
            ui.add(egui::Spinner::new().size(14.0).color(theme::accent(ui.ctx())));
        }
    });
    ScrollArea::vertical().id_salt("fix-plan-scroll").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
            column(ui, |ui| {
                fix_quote(ui, &p.fix, Some(p.from));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Nothing is changed yet: check the plan, then fix.")
                        .small()
                        .color(Palette::TEXT_FAINT),
                );
                if let Some(error) = &p.error {
                    ui.add_space(6.0);
                    write::icon_line(ui, icons::WARN, Palette::ERR, error);
                }
                if p.plan.is_some() {
                    plan_body(ui, p);
                } else if p.job.is_some() {
                    ui.add_space(10.0);
                    callout(ui, Palette::INFO, |ui| {
                        ui.label(
                            RichText::new(
                                "Bonsai reads your fix with the prompt and works out what you mean and where the \
                                 prompt has to change.",
                            )
                            .color(Palette::TEXT_DIM),
                        );
                    });
                }
                ui.add_space(14.0);
                act = footer(ui, p, blocked).or(act.take());
            });
        });
    });
    act
}

/// A column of at most [`COLUMN`] points, centred.
fn column(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let inner = width.min(COLUMN);
    ui.horizontal_top(|ui| {
        ui.add_space(((width - inner) / 2.0).max(0.0));
        ui.vertical(|ui| {
            ui.set_width(inner);
            add(ui);
        });
    });
}

/// A tinted box.
fn callout(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui);
        });
}

/// What the fix means, the question, the changes and what stays.
fn plan_body(ui: &mut Ui, p: &mut Planning) {
    let Some(plan) = p.plan.clone() else { return };
    ui.add_space(10.0);
    widgets::section_label(ui, "What you meant");
    ui.add_space(2.0);
    for i in 0..p.readings.len() {
        let badge = match i {
            0 => Some(("Bonsai's reading", Palette::INFO)),
            i if i <= plan.others.len() => Some(("Or", Palette::TEXT_DIM)),
            _ => Some(("Earlier", Palette::TEXT_FAINT)),
        };
        let text = p.readings[i].clone();
        if choice_card(ui, ("fix-reading", i), p.reading == i, badge, |ui| {
            ui.add(egui::Label::new(RichText::new(&text).color(Palette::TEXT)).wrap());
        }) {
            p.reading = i;
        }
    }
    let own = p.readings.len();
    let mut typed = false;
    let picked = choice_card(ui, ("fix-reading", own), p.reading == own, None, |ui| {
        ui.label(RichText::new("In my words").strong().color(Palette::TEXT));
        typed = ui
            .add(
                TextEdit::singleline(&mut p.own)
                    .id_salt("fix-plan-own")
                    .desired_width(f32::INFINITY)
                    .hint_text("e.g. Her hands shake side to side with her body, not only her fingers"),
            )
            .changed();
    });
    if picked || typed {
        p.reading = own;
    }
    if !plan.question.is_empty() {
        ui.add_space(6.0);
        callout(ui, Palette::INFO, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icons::INFO).color(Palette::INFO));
                ui.label(RichText::new(&plan.question).color(Palette::TEXT));
            });
            ui.label(
                RichText::new("Answer it in \"What to change\" below and plan again.")
                    .small()
                    .color(Palette::TEXT_FAINT),
            );
        });
    }
    ui.add_space(12.0);
    let ticked = p.changes.iter().filter(|(on, _)| *on).count();
    let head = match p.changes.len() {
        0 => "Changes  ·  none found".to_string(),
        n => format!("Changes  ·  {ticked} of {n} ticked"),
    };
    widgets::section_label(ui, &head);
    ui.add_space(2.0);
    if p.changes.is_empty() {
        ui.label(
            RichText::new("Bonsai found no place to change: say where in \"What to change\", or fix as you wrote it.")
                .color(Palette::TEXT_DIM),
        );
    }
    // The changes were planned for another reading than the chosen one: say so, dim them.
    let stale = p.other_reading();
    if stale {
        callout(ui, Palette::WARN, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icons::WARN).color(Palette::WARN));
                ui.label(
                    RichText::new("These changes are for Bonsai's reading, not the one you picked.")
                        .color(Palette::TEXT),
                );
            });
            ui.label(
                RichText::new("Plan this reading: Bonsai works out the changes for what you picked.")
                    .small()
                    .color(Palette::TEXT_DIM),
            );
        });
        ui.add_space(6.0);
    }
    ui.scope(|ui| {
        if stale {
            ui.multiply_opacity(0.4);
            ui.disable();
        }
        for (i, (on, change)) in p.changes.iter_mut().enumerate() {
            change_card(ui, i, on, change);
        }
    });
    if !plan.keep.is_empty() {
        ui.add_space(4.0);
        callout(ui, Palette::OK, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icons::CHECK).color(Palette::OK));
                ui.label(RichText::new(format!("Stays: {}", plan.keep)).color(Palette::TEXT));
            });
        });
    }
}

/// A card to choose (Write's plan style): accent when chosen. True when clicked.
fn choice_card(
    ui: &mut Ui,
    id: (&str, usize),
    selected: bool,
    badge: Option<(&str, Color32)>,
    add: impl FnOnce(&mut Ui),
) -> bool {
    let accent = theme::accent(ui.ctx());
    let fill = if selected { accent.gamma_multiply(0.16) } else { Palette::WIDGET.gamma_multiply(0.5) };
    let stroke = if selected { accent } else { Palette::OUTLINE };
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let mark = if selected { icons::CHECK } else { icons::CIRCLE };
                ui.label(RichText::new(mark).color(if selected { accent } else { Palette::TEXT_FAINT }));
                ui.vertical(|ui| {
                    if let Some((text, color)) = badge {
                        widgets::badge(ui, text, color);
                    }
                    add(ui);
                });
            });
        });
    let resp = ui.interact(shown.response.rect, ui.id().with(id), Sense::click());
    ui.add_space(4.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// One change: its place, the words now (struck through) and the new words, with a tick.
fn change_card(ui: &mut Ui, i: usize, on: &mut bool, change: &mut FixChange) {
    let accent = theme::accent(ui.ctx());
    egui::Frame::new()
        .fill(Palette::PANEL_BODY)
        .stroke(Stroke::new(1.0_f32, if *on { Palette::OUTLINE } else { Palette::OUTLINE.gamma_multiply(0.5) }))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.checkbox(on, "").on_hover_text("Make this change");
                let place = if change.place.is_empty() { format!("Change {}", i + 1) } else { change.place.clone() };
                widgets::badge(ui, &place, accent);
                if !*on {
                    ui.label(RichText::new("left out").small().italics().color(Palette::TEXT_FAINT));
                }
            });
            if !*on {
                ui.multiply_opacity(0.45);
            }
            let label_w = 46.0;
            if !change.now.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_top(|ui| {
                    ui.add_sized(
                        [label_w, 18.0],
                        egui::Label::new(RichText::new("Now").small().color(Palette::TEXT_FAINT)),
                    );
                    let now = RichText::new(&change.now).strikethrough().color(Palette::TEXT_DIM);
                    ui.add(egui::Label::new(now).wrap());
                });
            }
            ui.add_space(4.0);
            ui.horizontal_top(|ui| {
                ui.add_sized([label_w, 18.0], egui::Label::new(RichText::new("New").small().color(Palette::OK)));
                ui.add_enabled(
                    *on,
                    TextEdit::multiline(&mut change.will)
                        .id_salt(("fix-plan-will", i))
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
            });
        });
    ui.add_space(6.0);
}

/// What to change, then the buttons.
fn footer(ui: &mut Ui, p: &mut Planning, blocked: Option<&str>) -> Option<PlanAct> {
    let mut act = None;
    let busy = p.job.is_some();
    if p.plan.is_some() || p.error.is_some() {
        widgets::section_label(ui, "What to change");
        ui.add_space(2.0);
        let hint = if p.plan.as_ref().is_some_and(|pl| !pl.question.is_empty()) {
            "Answer the question, or say what to change"
        } else {
            "e.g. Only in the last shot. / Bigger moves. / Keep the smile, add the laugh after it."
        };
        ui.add(
            TextEdit::multiline(&mut p.change)
                .id_salt("fix-plan-change")
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text(hint),
        );
        ui.add_space(8.0);
    }
    let why = if busy { Some("Wait for Bonsai's plan") } else { blocked };
    let ticked = p.changes.iter().filter(|(on, _)| *on).count();
    let stale = p.other_reading();
    ui.horizontal_wrapped(|ui| {
        if stale {
            // The picked reading has no changes yet: planning it is the next step.
            let plan_it = egui::Button::new(
                RichText::new(format!("{} Plan this reading", icons::RESTART))
                    .font(theme::semibold(13.5))
                    .color(Color32::WHITE),
            )
            .fill(theme::accent(ui.ctx()))
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 30.0));
            let plan_it = ui
                .add_enabled(why.is_none(), plan_it)
                .on_hover_text("Bonsai works out the changes for the reading you picked")
                .on_disabled_hover_text(why.unwrap_or_default());
            if plan_it.clicked() {
                act = Some(PlanAct::Again);
            }
            let raw = ui
                .add_enabled(why.is_none(), egui::Button::new("Fix as I wrote it").min_size(egui::vec2(0.0, 30.0)))
                .on_hover_text("Skip the plan: send the fix as you wrote it");
            if raw.clicked() {
                act = Some(PlanAct::AsWritten);
            }
            if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 30.0))).clicked() {
                act = Some(PlanAct::Cancel);
            }
            return;
        }
        let ready = why.is_none() && p.plan.is_some() && ticked > 0;
        let apply = egui::Button::new(
            RichText::new(format!("{} Fix with this plan", icons::FIX))
                .font(theme::semibold(13.5))
                .color(Color32::WHITE),
        )
        .fill(theme::accent(ui.ctx()))
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 30.0));
        let apply = ui
            .add_enabled(ready, apply)
            .on_hover_text(format!("Makes v{} with the ticked changes; every other word stays", p.from + 2))
            .on_disabled_hover_text(match why {
                Some(w) => w,
                None if p.plan.is_none() => "No plan yet",
                None => "Tick at least one change",
            });
        if apply.clicked() {
            act = Some(PlanAct::Apply);
        }
        let again = ui
            .add_enabled(
                why.is_none(),
                egui::Button::new(format!("{} Plan again", icons::RESTART)).min_size(egui::vec2(0.0, 30.0)),
            )
            .on_hover_text("Bonsai thinks again with your choice and what to change")
            .on_disabled_hover_text(why.unwrap_or_default());
        if again.clicked() {
            act = Some(PlanAct::Again);
        }
        let raw = ui
            .add_enabled(why.is_none(), egui::Button::new("Fix as I wrote it").min_size(egui::vec2(0.0, 30.0)))
            .on_hover_text("Skip the plan: send the fix as you wrote it")
            .on_disabled_hover_text(why.unwrap_or_default());
        if raw.clicked() {
            act = Some(PlanAct::AsWritten);
        }
        if ui.add(egui::Button::new("Cancel").min_size(egui::vec2(0.0, 30.0))).clicked() {
            act = Some(PlanAct::Cancel);
        }
    });
    act
}

/// `BH3_FIX_PLAN_DEMO=1` (screenshots): a plan as Bonsai gives it, in its second round.
pub(super) fn demo(fs: &mut FixState) {
    if fs.planning.is_some() || std::env::var("BH3_FIX_PLAN_DEMO").is_err() || fs.versions.is_empty() {
        return;
    }
    let first = "UNDERSTOOD: Her hands should move more.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her fingers splaying and curling
OTHER: Her hands move with the shake, side to side.";
    let second = "UNDERSTOOD: Her hands and forearms shake side to side in time with her torso, not only her fingers.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands held loosely at hip height and shaking side \
to side in quick small beats with her torso, her forearms swinging with each shake and her elbows bent, the hands \
staying in the shake's rhythm as it builds and stopping with it at the end
CHANGE: [Shot 1] | her body freezing in a slight lean to the left | her body freezing in a slight lean to the left, \
her hands stopping at her hips
KEEP: Her looks, the place, the camera, the summary and the soundscape.
QUESTION: Should her hands stay at hip height, or rise to her chest as the shake builds?";
    let mut p = Planning::new(fs.selected, "make her hands move with the shake".to_string(), None, Vec::new());
    if let Some(plan) = fix_plan::parse(first) {
        p.take_plan(plan, first);
    }
    if let Some(plan) = fix_plan::parse(second) {
        p.take_plan(plan, second);
    }
    // `BH3_FIX_PLAN_DEMO=other`: another reading picked (the changes are for Bonsai's).
    if std::env::var("BH3_FIX_PLAN_DEMO").as_deref() == Ok("other") {
        p.reading = 1;
    }
    fs.planning = Some(p);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_of_earlier_rounds_stay_to_choose() {
        let mut p = Planning::new(0, "make her hands move".into(), None, Vec::new());
        let first =
            fix_plan::parse("UNDERSTOOD: Her hands move more.\nCHANGE: [Shot 1] | a | b\nOTHER: Her hands shake.")
                .unwrap();
        p.take_plan(first, "");
        assert_eq!(p.readings, vec!["Her hands move more.".to_string(), "Her hands shake.".to_string()]);
        p.reading = 1;
        // Bonsai's new reading says the chosen one again: it is not listed twice; the first stays.
        let second = fix_plan::parse("UNDERSTOOD: Her hands shake\nCHANGE: [Shot 1] | a | c").unwrap();
        p.take_plan(second, "");
        assert_eq!(p.readings, vec!["Her hands shake".to_string(), "Her hands move more.".to_string()]);
        assert_eq!(p.reading, 0);
        // In my words.
        p.reading = p.readings.len();
        p.own = "Her hands sway side to side".into();
        assert_eq!(p.reading_text(), "Her hands sway side to side");
        // The changes were planned for "Her hands shake": another reading makes them stale.
        assert!(p.other_reading());
        p.reading = 0;
        assert!(!p.other_reading());
        p.reading = 1;
        assert!(p.other_reading(), "an earlier reading has no changes of its own");
    }
}
