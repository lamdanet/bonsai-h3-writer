//! Write's plan: before the prompt is written, Bonsai says what it understood, works the short
//! action out into options that fit the pictures and the length, and suggests cameras
//! ([`bh3::plan`]). The user picks an option (or edits it), asks for another round with what to
//! change - also when Bonsai misread the action - and then "Write with this" puts the chosen
//! action and camera into the form and writes the prompt.

use bh3::gen::ChatMessage;
use bh3::plan::{self, Plan};
use bh3::request::CameraPreset;

use super::*;

/// What the main button's run ends with.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(super) enum Goal {
    /// Write the prompt.
    #[default]
    Write,
    /// Ask Bonsai for a plan (a new one).
    Plan,
    /// Ask Bonsai to plan again with the user's choice and changes.
    Revise,
}

/// The plan on the Write page.
#[derive(Default)]
pub(super) struct PlanState {
    /// Bonsai is planning (its chat job) since this time.
    job: Option<(JobId, f64)>,
    /// The conversation so far (for the next round).
    messages: Vec<ChatMessage>,
    /// Bonsai's last answer.
    answer: String,
    plan: Option<Plan>,
    rounds: usize,
    /// The chosen options and their texts (editable).
    action: usize,
    camera: usize,
    action_text: String,
    camera_text: String,
    /// What to change in the next round.
    change: String,
    error: Option<String>,
    /// The plan is shown instead of the prompt.
    pub visible: bool,
    /// The form's action and camera before a plan was used (to go back to).
    before: Option<(String, CameraPreset, String)>,
}

impl PlanState {
    pub fn has_plan(&self) -> bool {
        self.plan.is_some()
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub fn job_id(&self) -> Option<JobId> {
        self.job.map(|(id, _)| id)
    }

    /// A plan to write from is shown (the main button writes with it).
    pub fn ready(&self) -> bool {
        self.visible && self.plan.is_some() && self.job.is_none() && !self.action_text.trim().is_empty()
    }

    fn choose_action(&mut self, i: usize) {
        if let Some(c) = self.plan.as_ref().and_then(|p| p.actions.get(i)) {
            self.action = i;
            self.action_text = c.text.clone();
        }
    }

    fn choose_camera(&mut self, i: usize) {
        if let Some(c) = self.plan.as_ref().and_then(|p| p.cameras.get(i)) {
            self.camera = i;
            self.camera_text = c.text.clone();
        }
    }
}

/// Ask Bonsai for a plan, or (`revise`) for the next round.
pub(super) fn ask(app: &mut AppState, revise: bool) {
    let ws = &mut app.write;
    let request = if ws.sends_text() { ws.text.clone() } else { ws.form_to_send().build_text() };
    let p = &mut ws.plan;
    let messages = match (revise, p.plan.is_some()) {
        (true, true) => plan::revise_messages(&p.messages, &p.answer, &p.action_text, &p.camera_text, &p.change),
        _ => {
            p.rounds = 0;
            plan::first_messages(&request)
        }
    };
    p.messages = messages.clone();
    p.error = None;
    p.visible = true;
    let id = app.submit(JobKind::Chat { messages, params: plan::params() });
    let now = app.time;
    app.write.plan.job = Some((id, now));
}

/// Bonsai's plan arrived (true when `ev` was the plan's).
pub(super) fn on_event(ws: &mut WriteState, ev: &Event) -> bool {
    let Some(id) = ws.plan.job_id() else { return false };
    let p = &mut ws.plan;
    match ev {
        Event::ChatDone { id: done, result } if *done == id => {
            p.job = None;
            match plan::parse(&result.content) {
                Some(plan) => {
                    p.answer = result.content.clone();
                    p.plan = Some(plan);
                    p.rounds += 1;
                    p.change.clear();
                    p.choose_action(0);
                    p.choose_camera(0);
                }
                None => p.error = Some("Bonsai's answer was not a plan: ask again".to_string()),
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

/// Put the chosen action and camera into the form (the old ones can come back).
pub(super) fn use_plan(ws: &mut WriteState) {
    let p = &mut ws.plan;
    if p.before.is_none() {
        p.before = Some((ws.spec.action.clone(), ws.spec.camera, ws.spec.camera_custom.clone()));
    }
    ws.spec.action = p.action_text.trim().to_string();
    if !p.camera_text.trim().is_empty() {
        ws.spec.camera = CameraPreset::Custom;
        ws.spec.camera_custom = p.camera_text.trim().to_string();
    }
    p.visible = false;
    // The form is sent (own wording would leave the plan out).
    ws.tab = RequestTab::Builder;
}

/// The form's action and camera from before the plan.
fn back_to_mine(ws: &mut WriteState) {
    if let Some((action, camera, custom)) = ws.plan.before.take() {
        ws.spec.action = action;
        ws.spec.camera = camera;
        ws.spec.camera_custom = custom;
    }
}

/// The plan view (in place of the prompt).
pub(super) fn view(ui: &mut Ui, ws: &mut WriteState, now: f64, acts: &mut Actions) {
    let p = &mut ws.plan;
    let mut close = false;
    let mut back = false;
    ScrollArea::vertical().id_salt("write-plan").auto_shrink([false, false]).show(ui, |ui| {
        ui.horizontal(|ui| {
            let title = match p.rounds {
                0 | 1 => "Plan".to_string(),
                n => format!("Plan  ·  round {n}"),
            };
            ui.label(RichText::new(title).font(theme::semibold(15.0)).color(Palette::TEXT));
            if let Some((_, since)) = p.job {
                ui.add(egui::Spinner::new().size(14.0).color(theme::accent(ui.ctx())));
                let secs = (now - since).max(0.0) as u64;
                ui.label(RichText::new(format!("Bonsai is thinking it through... {secs} s")).color(Palette::TEXT_DIM));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.small_button(icons::CLOSE).on_hover_text("Hide the plan (it stays for later)").clicked() {
                    close = true;
                }
            });
        });
        if let Some(error) = &p.error {
            icon_line(ui, icons::WARN, Palette::ERR, error);
        }
        let Some(plan) = p.plan.clone() else {
            if p.job.is_some() {
                ui.label(
                    RichText::new(
                        "Bonsai reads your action with the pictures and the length, works it out into options and \
                         picks a camera.",
                    )
                    .color(Palette::TEXT_DIM),
                );
            }
            return;
        };
        ui.add_space(4.0);
        // What Bonsai understood - the place to catch a misread action.
        egui::Frame::new()
            .fill(Palette::INFO.gamma_multiply(0.10))
            .stroke(Stroke::new(1.0_f32, Palette::INFO.gamma_multiply(0.35)))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Bonsai understood").small().color(Palette::TEXT_DIM));
                ui.label(RichText::new(&plan.understood).color(Palette::TEXT));
                ui.label(
                    RichText::new("Not what you meant? Say so in \"What to change\" below and plan again.")
                        .small()
                        .color(Palette::TEXT_FAINT),
                );
            });
        if !plan.question.is_empty() {
            ui.add_space(4.0);
            icon_line(ui, icons::INFO, Palette::WARN, &format!("Bonsai asks: {}", plan.question));
        }
        ui.add_space(8.0);
        widgets::section_label(ui, "What she does");
        for (i, c) in plan.actions.iter().enumerate() {
            if option(ui, ("plan-action", i), p.action == i, i == 0, c) {
                p.choose_action(i);
            }
        }
        ui.label(RichText::new("The chosen action - edit it freely:").small().color(Palette::TEXT_DIM));
        ui.add(
            TextEdit::multiline(&mut p.action_text)
                .id_salt("plan-action-text")
                .desired_rows(3)
                .desired_width(f32::INFINITY),
        );
        ui.add_space(8.0);
        widgets::section_label(ui, "Camera");
        for (i, c) in plan.cameras.iter().enumerate() {
            if option(ui, ("plan-camera", i), p.camera == i, i == 0, c) {
                p.choose_camera(i);
            }
        }
        ui.add(TextEdit::singleline(&mut p.camera_text).id_salt("plan-camera-text").desired_width(f32::INFINITY));
        ui.add_space(10.0);
        widgets::section_label(ui, "What to change");
        ui.add(
            TextEdit::multiline(&mut p.change)
                .id_salt("plan-change")
                .desired_rows(2)
                .desired_width(f32::INFINITY)
                .hint_text("e.g. slower, she turns around at the end, I meant she dances not shakes, closer camera"),
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            let busy = p.job.is_some();
            let write = egui::Button::new(RichText::new(format!("{} Write with this", icons::CHECK)).strong());
            let tip = "Put this action and camera into the form and write the prompt";
            if ui.add_enabled(!busy && !p.action_text.trim().is_empty(), write).on_hover_text(tip).clicked() {
                acts.use_plan = true;
            }
            let revise = ui
                .add_enabled(!busy, egui::Button::new(format!("{} Plan again", icons::RESTART)))
                .on_hover_text("Bonsai thinks again from your choice and what to change");
            if revise.clicked() {
                acts.revise_plan = true;
            }
            if p.before.is_some()
                && ui
                    .small_button("Back to my words")
                    .on_hover_text("The form's action and camera from before the plan")
                    .clicked()
            {
                back = true;
            }
        });
    });
    if close {
        p.visible = false;
    }
    if back {
        back_to_mine(ws);
    }
}

/// One option as a selectable card: its title (Recommended for the first), its text and why.
fn option(ui: &mut Ui, id: (&str, usize), selected: bool, best: bool, c: &plan::Choice) -> bool {
    let fill =
        if selected { theme::accent(ui.ctx()).gamma_multiply(0.16) } else { Palette::WIDGET.gamma_multiply(0.5) };
    let stroke = if selected { theme::accent(ui.ctx()) } else { Palette::OUTLINE };
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let mark = if selected { icons::CHECK } else { icons::CIRCLE };
                ui.label(RichText::new(format!("{mark}  {}", c.title)).strong().color(Palette::TEXT));
                if best {
                    widgets::badge(ui, "Recommended", Palette::OK);
                }
            });
            ui.add(egui::Label::new(RichText::new(&c.text).color(Palette::TEXT_DIM)).wrap());
            if !c.why.is_empty() {
                ui.label(RichText::new(&c.why).small().italics().color(Palette::TEXT_FAINT));
            }
        });
    let resp = ui.interact(shown.response.rect, ui.id().with(id), Sense::click());
    ui.add_space(4.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// `BH3_PLAN_DEMO=1` (screenshots): a sample plan on the Write page.
pub(super) fn demo(ws: &mut WriteState) {
    if std::env::var("BH3_PLAN_DEMO").as_deref() != Ok("1") {
        return;
    }
    let answer = "UNDERSTOOD: She shakes her whole body playfully where she stands, for about six seconds.\n\
        ACTION: Playful shimmy | She starts with a loose shoulder roll, then shakes her whole body from side to side, \
        her hips joining in as the shake builds, and ends by settling her weight and smiling at the camera.\n\
        ACTION: Slow sway into a shake | She sways her hips slowly, the sway grows into a quick shimmy of her shoulders \
        and chest, then she stops and brushes her hair back.\n\
        ACTION: Little bounce | She bounces lightly on her toes with her arms loose, shaking her shoulders, then \
        straightens and holds a pose with one hand on her hip.\n\
        CAMERA: Thighs-up, eye level, steady | A medium shot from the thighs up at eye level, the camera holding \
        still. | Shows the whole shake and her face.\n\
        CAMERA: Slow push-in | Starts full body and slowly pushes in to the waist. | Builds with the shake.\n\
        CAMERA: Three-quarter, slightly low | A three-quarter view from a little below eye level, steady. | Fuller \
        figure, more drama.\n\
        QUESTION: Should she stay leaning forward as in the photo, or stand up straight?";
    let p = &mut ws.plan;
    p.answer = answer.to_string();
    p.plan = plan::parse(answer);
    p.rounds = 1;
    p.visible = true;
    p.choose_action(0);
    p.choose_camera(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_arrives_is_chosen_and_goes_into_the_form() {
        let mut ws = WriteState { spec: default_spec(Mode::R2v, 6), initialized: true, ..WriteState::default() };
        ws.spec.action = "she shaking her body".into();
        ws.plan.job = Some((7, 0.0));
        ws.plan.visible = true;
        let content = "UNDERSTOOD: She shakes her body.
ACTION: Shimmy | She rolls her shoulders, then shimmies.
                       ACTION: Sway | She sways.
CAMERA: Medium | Thighs-up, eye level, steady. | Shows it all.";
        let result = bh3::client::ChatResult { content: content.into(), ..Default::default() };
        assert!(on_event(&mut ws, &Event::ChatDone { id: 7, result: Box::new(result) }));
        assert!(ws.plan.ready());
        assert_eq!(ws.plan.action_text, "She rolls her shoulders, then shimmies.");
        ws.plan.choose_action(1);
        assert_eq!(ws.plan.action_text, "She sways.");
        ws.tab = RequestTab::Text;
        use_plan(&mut ws);
        assert_eq!(ws.spec.action, "She sways.");
        assert_eq!(
            (ws.spec.camera, ws.spec.camera_custom.as_str()),
            (CameraPreset::Custom, "Thighs-up, eye level, steady.")
        );
        assert_eq!(ws.tab, RequestTab::Builder, "the form with the plan is sent");
        assert!(!ws.plan.visible);
        back_to_mine(&mut ws);
        assert_eq!(ws.spec.action, "she shaking her body");
        // Another job's events are not the plan's; an unreadable answer is said so.
        assert!(!on_event(&mut ws, &Event::JobCancelled(9)));
        ws.plan.job = Some((8, 0.0));
        let bad = bh3::client::ChatResult { content: "Sure!".into(), ..Default::default() };
        assert!(on_event(&mut ws, &Event::ChatDone { id: 8, result: Box::new(bad) }));
        assert!(ws.plan.error.is_some());
    }
}
