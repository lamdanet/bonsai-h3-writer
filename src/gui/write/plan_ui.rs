//! Write's plan: before the prompt is written, Bonsai says what it understood, works the short
//! action out into options that fit the pictures, suggests cameras - each drawn as what it frames,
//! like the Camera workspace's view - and the clip's length and cuts ([`bh3::plan`]). The user picks
//! (or edits) each, asks for another round with what to change - also when Bonsai misread the
//! action - and then "Write with this" puts the chosen action, camera, length and cuts into the
//! form and writes the prompt.

use bh3::gen::ChatMessage;
use bh3::plan::{self, Chosen, Plan};
use bh3::request::CameraPreset;

use super::super::camera_ws::{draw_camera_view, shot_camera};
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
    /// The chosen length (seconds) and cuts (0: one take).
    seconds: u32,
    cuts: u32,
    /// What to change in the next round.
    change: String,
    error: Option<String>,
    /// The plan is shown instead of the prompt.
    pub visible: bool,
    /// The form's action, camera, length and cuts before a plan was used (to go back to).
    before: Option<Before>,
}

/// The form's parts a plan replaces.
struct Before {
    action: String,
    camera: CameraPreset,
    camera_custom: String,
    seconds: u32,
    cuts: u32,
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
        (true, true) => {
            let chosen = Chosen { action: &p.action_text, camera: &p.camera_text, seconds: p.seconds, cuts: p.cuts };
            plan::revise_messages(&p.messages, &p.answer, chosen, &p.change)
        }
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
    let (form_seconds, form_cuts) = (ws.spec.duration_s, ws.spec.cuts);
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
                    let plan = p.plan.as_ref();
                    p.seconds = plan.and_then(|pl| pl.duration).unwrap_or(form_seconds);
                    p.cuts = plan.and_then(|pl| pl.cuts).unwrap_or(form_cuts);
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
        p.before = Some(Before {
            action: ws.spec.action.clone(),
            camera: ws.spec.camera,
            camera_custom: ws.spec.camera_custom.clone(),
            seconds: ws.spec.duration_s,
            cuts: ws.spec.cuts,
        });
    }
    ws.spec.action = p.action_text.trim().to_string();
    if p.seconds > 0 {
        ws.spec.duration_s = p.seconds;
        ws.spec.cuts = p.cuts.min(lengths::suggested_max_cuts(p.seconds as f32));
    }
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
    if let Some(b) = ws.plan.before.take() {
        ws.spec.action = b.action;
        ws.spec.camera = b.camera;
        ws.spec.camera_custom = b.camera_custom;
        ws.spec.duration_s = b.seconds;
        ws.spec.cuts = b.cuts;
    }
}

/// The plan view (in place of the prompt).
pub(super) fn view(ui: &mut Ui, ws: &mut WriteState, now: f64, acts: &mut Actions) {
    let (form_seconds, form_cuts) = (ws.spec.duration_s, ws.spec.cuts);
    let p = &mut ws.plan;
    let mut close = false;
    let mut back = false;
    let mut area = ScrollArea::vertical().id_salt("write-plan").auto_shrink([false, false]);
    if let Some(offset) = super::motion_page::scroll_env() {
        area = area.vertical_scroll_offset(offset);
    }
    area.show(ui, |ui| {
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
            if camera_option(ui, i, p.camera == i, c) {
                p.choose_camera(i);
            }
        }
        ui.label(RichText::new("The chosen camera - edit it freely:").small().color(Palette::TEXT_DIM));
        ui.horizontal_top(|ui| {
            camera_preview(ui, &p.camera_text, egui::vec2(60.0, 90.0), theme::accent(ui.ctx()));
            ui.add(
                TextEdit::multiline(&mut p.camera_text)
                    .id_salt("plan-camera-text")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
        });
        ui.add_space(8.0);
        widgets::section_label(ui, "Length and cuts");
        length_row(ui, &plan, &mut p.seconds, &mut p.cuts, form_seconds, form_cuts);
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

/// What a camera written in words frames, drawn like the Camera workspace's camera view (a
/// figure through a 2:3 frame); a moving camera loops its move every 3 s.
fn camera_preview(ui: &mut Ui, words: &str, size: egui::Vec2, color: Color32) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let spec = bh3::camera::spec_of(words);
    let moves = spec.movement.is_some_and(|m| m != bh3::camera::Move::Static);
    let u = if moves {
        ui.ctx().request_repaint();
        ((ui.input(|i| i.time) % 3.0) / 3.0) as f32
    } else {
        0.5
    };
    draw_camera_view(ui, rect, shot_camera(&spec, u), color);
    resp.on_hover_text(format!("Read from the words: {}", spec.summary()));
}

/// A camera option: its view beside its title (Recommended for the first), words and why.
fn camera_option(ui: &mut Ui, i: usize, selected: bool, c: &plan::Choice) -> bool {
    let accent = theme::accent(ui.ctx());
    let fill = if selected { accent.gamma_multiply(0.16) } else { Palette::WIDGET.gamma_multiply(0.5) };
    let stroke = if selected { accent } else { Palette::OUTLINE };
    let shown = egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                camera_preview(ui, &c.text, egui::vec2(54.0, 81.0), if selected { accent } else { Palette::OUTLINE });
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        let mark = if selected { icons::CHECK } else { icons::CIRCLE };
                        ui.label(RichText::new(format!("{mark}  {}", c.title)).strong().color(Palette::TEXT));
                        if i == 0 {
                            widgets::badge(ui, "Recommended", Palette::OK);
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(&c.text).color(Palette::TEXT_DIM)).wrap());
                    let read = bh3::camera::spec_of(&c.text).summary();
                    let line = if c.why.is_empty() { read } else { format!("{read} · {}", c.why) };
                    ui.label(RichText::new(line).small().italics().color(Palette::TEXT_FAINT));
                });
            });
        });
    let resp = ui.interact(shown.response.rect, ui.id().with(("plan-camera", i)), Sense::click());
    ui.add_space(4.0);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// The length (the workflow's lengths) and the cuts, Bonsai's suggestion marked, the form's
/// marked "yours".
fn length_row(ui: &mut Ui, plan: &Plan, seconds: &mut u32, cuts: &mut u32, form_seconds: u32, form_cuts: u32) {
    let pick = |ui: &mut Ui, selected: bool, text: String, suggested: bool, yours: bool| -> bool {
        let mut label = text;
        if yours && !suggested {
            label.push_str(" (yours)");
        }
        let resp = ui.selectable_label(
            selected,
            RichText::new(label).color(if suggested { Palette::OK } else { Palette::TEXT }),
        );
        let tip = match (suggested, yours) {
            (true, true) => "Recommended - and what the form has",
            (true, false) => "Recommended",
            (false, true) => "What the form has now",
            _ => "",
        };
        if tip.is_empty() {
            resp.clicked()
        } else {
            resp.on_hover_text(tip).clicked()
        }
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Length").color(Palette::TEXT_DIM));
        // The workflow's lengths, and the form's own when it is another (11 s from a video).
        let mut all: Vec<u32> = lengths::DURATIONS.to_vec();
        if form_seconds > 0 && !all.contains(&form_seconds) {
            all.push(form_seconds);
            all.sort_unstable();
        }
        for d in all {
            let text = format!("{d} s");
            if pick(ui, *seconds == d, text, plan.duration == Some(d), form_seconds == d) {
                *seconds = d;
                *cuts = (*cuts).min(lengths::suggested_max_cuts(d as f32));
            }
        }
    });
    if let Some(d) = plan.duration {
        let why = if plan.duration_why.is_empty() { String::new() } else { format!(": {}", plan.duration_why) };
        ui.label(
            RichText::new(format!("Bonsai suggests {d} s (H3 renders {} s){why}", lengths::format_real(d as f32)))
                .small()
                .color(Palette::TEXT_FAINT),
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Cuts").color(Palette::TEXT_DIM));
        let most = lengths::suggested_max_cuts(*seconds as f32);
        for c in 0..=most {
            let text = match c {
                0 => "one take".to_string(),
                1 => "1 cut".to_string(),
                n => format!("{n} cuts"),
            };
            if pick(ui, *cuts == c, text, plan.cuts == Some(c), form_cuts == c) {
                *cuts = c;
            }
        }
    });
    if let Some(c) = plan.cuts {
        let take = if c == 0 { "one continuous take".to_string() } else { plural(c as usize, "cut", "cuts") };
        let why = if plan.cuts_why.is_empty() { String::new() } else { format!(": {}", plan.cuts_why) };
        ui.label(RichText::new(format!("Bonsai suggests {take}{why}")).small().color(Palette::TEXT_FAINT));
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
        DURATION: 6 | a shimmy builds and settles in about six seconds.\n\
        CUTS: 0 | one move, best in one continuous take.\n\
        QUESTION: Should she stay leaning forward as in the photo, or stand up straight?";
    let p = &mut ws.plan;
    p.answer = answer.to_string();
    p.plan = plan::parse(answer);
    p.rounds = 1;
    p.visible = true;
    p.choose_action(0);
    p.choose_camera(0);
    p.seconds = 6;
    p.cuts = 0;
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
        assert_eq!((ws.plan.seconds, ws.plan.cuts), (6, 0), "no suggestion: the form's length and cuts");
        ws.plan.seconds = 8;
        ws.plan.cuts = 1;
        ws.tab = RequestTab::Text;
        use_plan(&mut ws);
        assert_eq!(ws.spec.action, "She sways.");
        assert_eq!(
            (ws.spec.camera, ws.spec.camera_custom.as_str()),
            (CameraPreset::Custom, "Thighs-up, eye level, steady.")
        );
        assert_eq!(ws.tab, RequestTab::Builder, "the form with the plan is sent");
        assert_eq!((ws.spec.duration_s, ws.spec.cuts), (8, 1));
        assert!(!ws.plan.visible);
        back_to_mine(&mut ws);
        assert_eq!(ws.spec.action, "she shaking her body");
        assert_eq!((ws.spec.duration_s, ws.spec.cuts), (6, 0));
        // Another job's events are not the plan's; an unreadable answer is said so.
        assert!(!on_event(&mut ws, &Event::JobCancelled(9)));
        ws.plan.job = Some((8, 0.0));
        let bad = bh3::client::ChatResult { content: "Sure!".into(), ..Default::default() };
        assert!(on_event(&mut ws, &Event::ChatDone { id: 8, result: Box::new(bad) }));
        assert!(ws.plan.error.is_some());
    }
}
