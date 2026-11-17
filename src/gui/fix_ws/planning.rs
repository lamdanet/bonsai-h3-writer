//! Fix plans before it changes the prompt ([`bh3::fix_plan`]), unless "Plan first" is off in the
//! Your fix card: a fix (typed, from the library, Fix from check, a render's differences) asks
//! Bonsai for one plan: what it will do, then its steps in order, each with its changes (the words
//! now struck through, the new words to edit, a tick to leave one out). When parts of the fix go
//! against each other or the prompt, or something is unclear, Bonsai asks (and says which way it
//! planned meanwhile): **Answer and plan on** sends the answer and Bonsai goes on with the plan,
//! asking again only when something still conflicts; without a question, **Plan again** takes what
//! to change. **Fix with this plan** writes the steps in one by one: each step's ticked changes
//! only (the second step of a two-step fix, whatever the fix setting), every other word kept, as a
//! new version that the next step is made from (Bonsai makes one change better than four at once;
//! a step that fails or is cancelled stops the rest, the steps before it stay). Older plans of
//! options are still shown as options to pick. **Fix as I wrote it** skips the plan.
//! Changing the LoRAs in the LoRAs card is not planned (it says exactly what to do).

use bh3::fix_plan::{self, FixChange, FixOption, FixPlan};
use bh3::gen::ChatMessage;

use super::*;

/// Options kept to choose from (the newest round's first).
const MAX_OPTIONS: usize = 7;
/// The plan's column is no wider than this (long lines are hard to read).
const COLUMN: f32 = 780.0;

/// An option to pick, with its changes ticked (and their new words as edited).
struct Choice {
    option: FixOption,
    ticked: Vec<bool>,
    /// The round it came in (1, 2 ...).
    round: usize,
}

/// A fix being planned.
pub(crate) struct Planning {
    /// The version it fixes.
    pub(crate) from: usize,
    /// The fix as the user gave it.
    pub(crate) fix: String,
    /// The plan request running, and when it was sent.
    job: Option<(JobId, f64)>,
    messages: Vec<ChatMessage>,
    answer: String,
    plan: Option<FixPlan>,
    /// The options, the newest round's first.
    choices: Vec<Choice>,
    /// The option picked: an index into `choices`, or `choices.len()` for `own`.
    chosen: usize,
    /// What the user means, in their words.
    own: String,
    /// What to change in the plan (or the answer to its question).
    change: String,
    error: Option<String>,
    rounds: usize,
    /// Bonsai's thinking: streamed while it plans, then the last plan's.
    thinking: String,
    /// The plan's steps, each with its changes ticked (all of them are made).
    steps: Vec<Choice>,
    /// The ideas of the last plan, ticked to add them, with their changes ticked.
    ideas: Vec<(bool, Choice)>,
    /// The name texts use for the model (set every frame by the Fix page).
    pub(crate) model: ModelName,
}

impl Planning {
    pub(crate) fn new(from: usize, fix: String, job: Option<(JobId, f64)>, messages: Vec<ChatMessage>) -> Self {
        Planning {
            from,
            fix,
            job,
            messages,
            answer: String::new(),
            plan: None,
            choices: Vec::new(),
            chosen: 0,
            own: String::new(),
            change: String::new(),
            error: None,
            rounds: 0,
            thinking: String::new(),
            ideas: Vec::new(),
            steps: Vec::new(),
            model: ModelName::default(),
        }
    }

    pub(crate) fn job_id(&self) -> Option<JobId> {
        self.job.map(|(id, _)| id)
    }

    /// "In my words" is picked.
    fn own_chosen(&self) -> bool {
        self.chosen >= self.choices.len()
    }

    /// A plan in steps (or only a question), not options to pick from.
    fn steps_mode(&self) -> bool {
        !self.steps.is_empty() || self.plan.as_ref().is_some_and(|p| p.options.is_empty())
    }

    /// The ticked changes: of every step of a plan in steps, else of the picked option; then those
    /// of the ticked ideas.
    fn ticked(&self) -> Vec<FixChange> {
        let of = |c: &Choice| -> Vec<FixChange> {
            c.option.changes.iter().zip(&c.ticked).filter(|(_, on)| **on).map(|(ch, _)| ch.clone()).collect()
        };
        let mut out: Vec<FixChange> = match self.steps_mode() {
            true => self.steps.iter().flat_map(of).collect(),
            false => match self.choices.get(self.chosen) {
                Some(c) => of(c),
                None => return Vec::new(),
            },
        };
        for (_, idea) in self.ideas.iter().filter(|(on, _)| *on) {
            out.extend(of(idea));
        }
        out
    }

    /// The next round's request (`prompt`: the version planned on, for a first round again):
    /// the user's own words, or the option picked with what to change.
    pub(crate) fn next_messages(&mut self, prompt: &str) -> Vec<ChatMessage> {
        let messages = if self.plan.is_none() {
            fix_plan::first_messages(prompt, &self.fix)
        } else if self.steps_mode() {
            // The answer to Bonsai's question, or what to change: it goes on with the plan.
            fix_plan::answer_messages(&self.messages, &self.answer, &self.change)
        } else if self.own_chosen() {
            fix_plan::reread_messages(&self.messages, &self.answer, &self.own, &self.change)
        } else {
            let picked = self
                .choices
                .get(self.chosen)
                .map_or(String::new(), |c| fix_plan::option_text(&c.option, &self.ticked()));
            fix_plan::revise_messages(&self.messages, &self.answer, &picked, &self.change)
        };
        self.messages = messages.clone();
        self.error = None;
        self.thinking.clear();
        messages
    }

    /// The plan request `id` was sent at `now`.
    pub(crate) fn set_job(&mut self, id: JobId, now: f64) {
        self.job = Some((id, now));
    }

    fn keep(&self) -> &str {
        self.plan.as_ref().map_or("", |p| p.keep.as_str())
    }

    /// The picked option's changes as the edit list the prompt is written with.
    pub(crate) fn edits(&self) -> String {
        fix_plan::edit_list(&self.ticked(), self.keep())
    }

    /// The plan as fixes to write in one by one, each on the version the one before made: every
    /// step with a ticked change, then every ticked idea. A plan of options (or a plan whose
    /// changes are all unticked) is one fix, the agreed one.
    pub(crate) fn step_fixes(&self) -> Vec<PlanStep> {
        let of = |c: &Choice| -> Vec<FixChange> {
            c.option.changes.iter().zip(&c.ticked).filter(|(_, on)| **on).map(|(ch, _)| ch.clone()).collect()
        };
        let mut parts: Vec<(&str, Vec<FixChange>)> = Vec::new();
        if self.steps_mode() {
            parts.extend(self.steps.iter().map(|s| (s.option.title.trim(), of(s))));
        }
        parts.extend(self.ideas.iter().filter(|(on, _)| *on).map(|(_, c)| (c.option.title.trim(), of(c))));
        parts.retain(|(_, changes)| !changes.is_empty());
        if !self.steps_mode() || parts.len() < 2 {
            return vec![PlanStep { fix: self.agreed(), edits: self.edits(), title: String::new() }];
        }
        let n = parts.len();
        parts
            .into_iter()
            .enumerate()
            .map(|(i, (title, changes))| {
                let title = if title.is_empty() { "The change".to_string() } else { title.to_string() };
                let head = format!("Step {} of {n} of the fix \"{}\": {title}", i + 1, self.fix.trim());
                PlanStep {
                    fix: fix_plan::agreed_fix(&head, "", &changes, self.keep()),
                    edits: fix_plan::edit_list(&changes, self.keep()),
                    title,
                }
            })
            .collect()
    }

    /// The fix with the option picked.
    pub(crate) fn agreed(&self) -> String {
        if self.steps_mode() {
            let steps: Vec<&str> = self.steps.iter().map(|s| s.option.title.trim()).collect();
            return fix_plan::agreed_fix(&self.fix, &steps.join("; "), &self.ticked(), self.keep());
        }
        let mut picked = self.choices.get(self.chosen).map_or(String::new(), |c| {
            format!("{} - {}", c.option.title.trim(), c.option.looks.trim()).trim_matches([' ', '-']).to_string()
        });
        let ideas: Vec<&str> = self.ideas.iter().filter(|(on, _)| *on).map(|(_, c)| c.option.title.trim()).collect();
        if !ideas.is_empty() {
            picked.push_str(&format!("; also: {}", ideas.join(", ")));
        }
        fix_plan::agreed_fix(&self.fix, &picked, &self.ticked(), self.keep())
    }

    /// A new plan: its options first, then those of earlier rounds not offered again; its first
    /// option is picked.
    fn take_plan(&mut self, plan: FixPlan, answer: &str) {
        self.rounds += 1;
        let round = self.rounds;
        // One plan in steps (or only a question): it replaces the last one.
        if !plan.steps.is_empty() || plan.options.is_empty() {
            let choice = |o: &FixOption| Choice { option: o.clone(), ticked: vec![true; o.changes.len()], round };
            self.steps = plan.steps.iter().map(choice).collect();
            self.choices.clear();
            self.ideas = plan.ideas.iter().map(|o| (false, choice(o))).collect();
            self.chosen = 0;
            self.answer = answer.to_string();
            self.plan = Some(plan);
            self.change.clear();
            return;
        }
        self.steps.clear();
        let mut choices: Vec<Choice> = plan
            .options
            .iter()
            .map(|o| Choice { option: o.clone(), ticked: vec![true; o.changes.len()], round })
            .collect();
        for old in std::mem::take(&mut self.choices) {
            let again = choices.iter().any(|c| same_text(&c.option.title, &old.option.title));
            if !again {
                choices.push(old);
            }
        }
        choices.truncate(MAX_OPTIONS);
        self.choices = choices;
        // Ideas are offered, not chosen.
        self.ideas = plan
            .ideas
            .iter()
            .map(|o| (false, Choice { option: o.clone(), ticked: vec![true; o.changes.len()], round }))
            .collect();
        self.chosen = 0;
        self.answer = answer.to_string();
        self.plan = Some(plan);
        self.change.clear();
    }
}

/// One step of an agreed plan, written in on its own.
#[derive(Clone, Debug)]
pub(crate) struct PlanStep {
    /// The fix the version is made by (the step with its changes).
    pub(crate) fix: String,
    /// Its changes as the edit list the prompt is written with.
    pub(crate) edits: String,
    /// The step's title (empty for a plan written in at once).
    pub(crate) title: String,
}

/// The same words, whatever the case, spaces and end mark.
fn same_text(a: &str, b: &str) -> bool {
    let norm =
        |s: &str| s.trim().trim_end_matches(['.', '!']).split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    norm(a) == norm(b)
}

/// What the plan view asked for.
pub(crate) enum PlanAct {
    /// Make the fix with the option picked.
    Apply,
    /// Make the fix as written, without the plan.
    AsWritten,
    /// Ask Bonsai again (what to change, or the user's own words).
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
    if let Some(why) = prompt_common::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let messages = fix_plan::first_messages(&fs.versions[from].prompt, &fix);
    let id = app.submit(JobKind::Chat { messages: messages.clone(), params: fix_plan::params() });
    app.fix.planning = Some(Planning::new(from, fix, Some((id, app.time)), messages));
    app.fix.show_job = false;
}

/// The next round: the user's own words, or the option picked with what to change.
pub(super) fn again(app: &mut AppState) {
    if let Some(why) = prompt_common::bonsai_blocked(app) {
        app.toast(ToastKind::Warn, why);
        return;
    }
    let Some(p) = app.fix.planning.as_mut().filter(|p| p.job.is_none()) else { return };
    let prompt = app.fix.versions.get(p.from).map_or(String::new(), |v| v.prompt.clone());
    let messages = p.next_messages(&prompt);
    let id = app.submit(JobKind::Chat { messages, params: fix_plan::params() });
    let now = app.time;
    if let Some(p) = app.fix.planning.as_mut() {
        p.set_job(id, now);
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
    fs.planning.as_mut().is_some_and(|p| plan_event(p, ev))
}

/// The answer of `p`'s plan request (true when `ev` was that request's).
pub(crate) fn plan_event(p: &mut Planning, ev: &Event) -> bool {
    let Some(id) = p.job_id() else { return false };
    match ev {
        Event::ChatDone { id: done, result } if *done == id => {
            p.job = None;
            if !result.reasoning.trim().is_empty() {
                p.thinking = result.reasoning.trim().to_string();
            }
            match fix_plan::parse(&result.content) {
                Some(plan) => p.take_plan(plan, &result.content),
                None => {
                    p.error =
                        Some(format!("{}'s answer had no option to pick: plan again, or fix as you wrote it", p.model));
                }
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
        Event::JobDelta { id: j, reasoning, .. } if *j == id => {
            p.thinking.push_str(reasoning);
            true
        }
        Event::JobPhase { id: j, .. } if *j == id => true,
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------------------------

/// The plan in the centre.
pub(crate) fn view(ui: &mut Ui, p: &mut Planning, now: f64, blocked: Option<&str>) -> Option<PlanAct> {
    let mut act = None;
    let title = match p.rounds {
        0 | 1 => format!("Plan  ·  fix of v{}", p.from + 1),
        n => format!("Plan  ·  fix of v{}  ·  round {n}", p.from + 1),
    };
    widgets::area_header(ui, &title, |ui| {
        if ui.small_button(icons::CLOSE).on_hover_text("Close: the prompt stays as it is (Esc)").clicked() {
            act = Some(PlanAct::Cancel);
        }
        if let Some((_, started)) = p.job {
            let secs = widgets::fmt_secs((now - started).max(0.0) as u64);
            ui.label(RichText::new(format!("{} is planning... {secs}", p.model)).color(Palette::TEXT_DIM));
            ui.add(egui::Spinner::new().size(14.0).color(theme::accent(ui.ctx())));
        }
    });
    ScrollArea::vertical().id_salt("fix-plan-scroll").auto_shrink([false, false]).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
            column(ui, |ui| {
                fix_quote(ui, &p.fix, Some(p.from));
                if let Some(error) = &p.error {
                    ui.add_space(6.0);
                    prompt_common::icon_line(ui, icons::WARN, Palette::ERR, error);
                }
                if p.job.is_some() {
                    ui.add_space(10.0);
                    thinking_live(ui, &p.thinking, &p.model);
                } else if let Some(plan) = p.plan.clone() {
                    ui.add_space(10.0);
                    reading(ui, &p.fix, &plan, &p.thinking, &p.model);
                    if p.steps_mode() {
                        steps(ui, p);
                    } else {
                        options(ui, p);
                    }
                    ideas(ui, p);
                }
                ui.add_space(12.0);
                act = footer(ui, p, blocked).or(act.take());
            });
        });
    });
    act
}

/// While Bonsai plans: what it does, and the end of its thinking as it comes.
fn thinking_live(ui: &mut Ui, thinking: &str, model: &ModelName) {
    callout(ui, Palette::INFO, |ui| {
        ui.label(
            RichText::new(model.fill(
                "{model} reads the whole prompt, sees what the scene does now and plans the fix step by step, with \
                 the words it would change; it asks when something in the fix goes against something else.",
            ))
            .color(Palette::TEXT_DIM),
        );
        let text = thinking.trim();
        if !text.is_empty() {
            ui.add_space(6.0);
            // The last few lines: what it is thinking about now.
            let start = text.char_indices().rev().nth(700).map_or(0, |(i, _)| i);
            let tail = &text[start..];
            let shown = if start > 0 { format!("...{tail}") } else { tail.to_string() };
            ui.add(egui::Label::new(RichText::new(shown).small().italics().color(Palette::TEXT_FAINT)).wrap());
        }
    });
}

/// What Bonsai read: the fix spelled right, the scene now, what you most likely mean; its
/// thinking folded under it.
fn reading(ui: &mut Ui, fix: &str, plan: &FixPlan, thinking: &str, model: &ModelName) {
    callout(ui, Palette::INFO, |ui| {
        let row = |ui: &mut Ui, label: &str, text: &str| {
            if text.trim().is_empty() {
                return;
            }
            ui.horizontal_top(|ui| {
                ui.add_sized(
                    [92.0, 18.0],
                    egui::Label::new(RichText::new(label).small().strong().color(Palette::INFO)),
                );
                ui.add(egui::Label::new(RichText::new(text.trim()).color(Palette::TEXT)).wrap());
            });
            ui.add_space(2.0);
        };
        if !same_text(&plan.fix, fix) {
            row(ui, "Your fix", &plan.fix);
        }
        row(ui, "The scene now", &plan.scene);
        row(ui, "It will", &plan.understood);
        let thought = thinking.trim();
        if !thought.is_empty() {
            egui::CollapsingHeader::new(
                RichText::new(format!("How {} thought it through", model.mid())).small().color(Palette::TEXT_DIM),
            )
            .id_salt("fix-plan-thinking")
            .default_open(false)
            .show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(thought).small().color(Palette::TEXT_DIM)).wrap());
            });
        }
    });
}

/// Ideas that would make the clip better along with the fix, ticked to add them.
fn ideas(ui: &mut Ui, p: &mut Planning) {
    if p.ideas.is_empty() {
        return;
    }
    ui.add_space(8.0);
    widgets::section_label(ui, "Could be better too");
    ui.add_space(2.0);
    for (i, (on, idea)) in p.ideas.iter_mut().enumerate() {
        let mut flip = false;
        let (title, why) = (idea.option.title.clone(), idea.option.looks.clone());
        card(
            ui,
            *on,
            ("fix-idea", i),
            &mut flip,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&title).font(theme::semibold(14.0)).color(Palette::TEXT));
                    widgets::badge(ui, if *on { "Added" } else { "Click to add" }, Palette::TEXT_DIM);
                });
                if !why.is_empty() {
                    ui.add(egui::Label::new(RichText::new(&why).color(Palette::TEXT_DIM)).wrap());
                }
            },
            |ui| {
                if *on {
                    ui.add_space(6.0);
                    let several = idea.option.changes.len() > 1;
                    for (j, (change, tick)) in idea.option.changes.iter_mut().zip(idea.ticked.iter_mut()).enumerate() {
                        change_row(ui, (100 + i, j), change, tick, several);
                    }
                }
                false
            },
        );
        if flip {
            *on = !*on;
        }
    }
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

/// The plan: each step with its changes (ticked: made), Bonsai's question with the answer field,
/// and what stays.
fn steps(ui: &mut Ui, p: &mut Planning) {
    let Some(plan) = p.plan.clone() else { return };
    if !plan.question.is_empty() {
        ui.add_space(10.0);
        callout(ui, Palette::WARN, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icons::INFO).color(Palette::WARN));
                ui.label(RichText::new(format!("{} asks", p.model)).strong().color(Palette::TEXT));
            });
            ui.add(egui::Label::new(RichText::new(&plan.question).color(Palette::TEXT)).wrap());
            ui.add_space(4.0);
            ui.add(
                TextEdit::multiline(&mut p.change)
                    .id_salt("fix-plan-answer")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text(format!("Your answer: {} goes on with the plan", p.model.mid())),
            );
        });
    }
    if !p.steps.is_empty() {
        ui.add_space(10.0);
        widgets::section_label(ui, "The plan");
        ui.add_space(2.0);
    }
    for (i, step) in p.steps.iter_mut().enumerate() {
        egui::Frame::new()
            .fill(Palette::WIDGET.gamma_multiply(0.5))
            .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.label(
                        RichText::new(format!("{}.", i + 1)).font(theme::semibold(14.0)).color(theme::accent(ui.ctx())),
                    );
                    let title = RichText::new(&step.option.title).font(theme::semibold(14.0)).color(Palette::TEXT);
                    ui.add(egui::Label::new(title).wrap());
                });
                ui.add_space(4.0);
                for (j, (change, on)) in step.option.changes.iter_mut().zip(step.ticked.iter_mut()).enumerate() {
                    change_row(ui, (200 + i, j), change, on, true);
                }
            });
        ui.add_space(6.0);
    }
    if !plan.keep.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icons::CHECK).small().color(Palette::OK));
            ui.label(RichText::new(format!("Stays: {}", plan.keep)).small().color(Palette::TEXT_DIM));
        });
    }
}

/// The options, In my words, the question and what stays.
fn options(ui: &mut Ui, p: &mut Planning) {
    let Some(plan) = p.plan.clone() else { return };
    ui.add_space(10.0);
    widgets::section_label(ui, "Pick one");
    ui.add_space(2.0);
    let rounds = p.rounds;
    for i in 0..p.choices.len() {
        let selected = p.chosen == i;
        let c = &mut p.choices[i];
        let badge = match (i, c.round == rounds) {
            (0, true) => Some(("Most likely", Palette::OK)),
            (_, false) => Some(("Earlier", Palette::TEXT_FAINT)),
            _ => None,
        };
        if option_card(ui, i, c, selected, badge) {
            p.chosen = i;
        }
    }
    // In my words: Bonsai plans it in a new round.
    let own = p.choices.len();
    let selected = p.chosen == own;
    let mut picked = false;
    card(
        ui,
        selected,
        ("fix-own", 0),
        &mut picked,
        |ui| {
            ui.label(RichText::new("None of these - in my words").strong().color(Palette::TEXT));
            let text = format!("{} makes options for what you write.", p.model);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        },
        |ui| {
            let edit = ui.add(
                TextEdit::singleline(&mut p.own)
                    .id_salt("fix-plan-own")
                    .desired_width(f32::INFINITY)
                    .hint_text("e.g. Her hands shake side to side at her hips, in time with her body"),
            );
            edit.changed() || edit.gained_focus()
        },
    );
    if picked {
        p.chosen = own;
    }
    if !plan.question.is_empty() {
        ui.add_space(4.0);
        callout(ui, Palette::INFO, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icons::INFO).color(Palette::INFO));
                ui.label(RichText::new(&plan.question).color(Palette::TEXT));
            });
        });
    }
    if !plan.keep.is_empty() {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(icons::CHECK).small().color(Palette::OK));
            ui.label(RichText::new(format!("Stays: {}", plan.keep)).small().color(Palette::TEXT_DIM));
        });
    }
}

/// A card to pick: `head` is always shown and picks it when clicked; `body` (with widgets of its
/// own) shows under it, and returns true when using it should pick the card.
fn card(
    ui: &mut Ui,
    selected: bool,
    id: (&str, usize),
    picked: &mut bool,
    head: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui) -> bool,
) {
    let accent = theme::accent(ui.ctx());
    let fill = if selected { accent.gamma_multiply(0.14) } else { Palette::WIDGET.gamma_multiply(0.5) };
    let stroke = if selected { accent } else { Palette::OUTLINE };
    let mut head_rect = egui::Rect::NOTHING;
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, stroke))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let shown = ui.horizontal_top(|ui| {
                let mark = if selected { icons::CHECK } else { icons::CIRCLE };
                ui.label(RichText::new(mark).color(if selected { accent } else { Palette::TEXT_FAINT }));
                ui.vertical(|ui| head(ui));
            });
            head_rect = shown.response.rect;
            if body(ui) {
                *picked = true;
            }
        });
    // The head (not the body's own widgets) picks the card.
    let resp = ui.interact(head_rect, ui.id().with(id), Sense::click());
    if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        *picked = true;
    }
    ui.add_space(6.0);
}

/// One option: its name, what you will see, and - when picked - its changes.
fn option_card(ui: &mut Ui, i: usize, c: &mut Choice, selected: bool, badge: Option<(&str, Color32)>) -> bool {
    let mut picked = false;
    let (title, looks) = (c.option.title.clone(), c.option.looks.clone());
    card(
        ui,
        selected,
        ("fix-option", i),
        &mut picked,
        |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&title).font(theme::semibold(14.0)).color(Palette::TEXT));
                if let Some((text, color)) = badge {
                    widgets::badge(ui, text, color);
                }
            });
            if !looks.is_empty() {
                ui.add(egui::Label::new(RichText::new(&looks).color(Palette::TEXT_DIM)).wrap());
            }
        },
        |ui| {
            if selected {
                ui.add_space(6.0);
                let several = c.option.changes.len() > 1;
                for (j, (change, on)) in c.option.changes.iter_mut().zip(c.ticked.iter_mut()).enumerate() {
                    change_row(ui, (i, j), change, on, several);
                }
            }
            false
        },
    );
    picked
}

/// One change of the picked option: the place, the words now struck through, the new words.
fn change_row(ui: &mut Ui, id: (usize, usize), change: &mut FixChange, on: &mut bool, tick: bool) {
    egui::Frame::new()
        .fill(Palette::PANEL_BODY)
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if tick {
                    ui.checkbox(on, "").on_hover_text("Make this change");
                }
                let place = if change.place.is_empty() { "Change".to_string() } else { change.place.clone() };
                widgets::badge(ui, &place, theme::accent(ui.ctx()));
                if !*on {
                    ui.label(RichText::new("left out").small().italics().color(Palette::TEXT_FAINT));
                }
            });
            if !*on {
                ui.multiply_opacity(0.45);
            }
            let label_w = 40.0;
            if !change.now.is_empty() {
                ui.add_space(2.0);
                ui.horizontal_top(|ui| {
                    ui.add_sized(
                        [label_w, 16.0],
                        egui::Label::new(RichText::new("Now").small().color(Palette::TEXT_FAINT)),
                    );
                    let now = RichText::new(&change.now).small().strikethrough().color(Palette::TEXT_DIM);
                    ui.add(egui::Label::new(now).wrap());
                });
            }
            ui.add_space(2.0);
            ui.horizontal_top(|ui| {
                ui.add_sized([label_w, 16.0], egui::Label::new(RichText::new("New").small().color(Palette::OK)));
                ui.add_enabled(
                    *on,
                    TextEdit::multiline(&mut change.will)
                        .id_salt(("fix-plan-will", id))
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
            });
        });
    ui.add_space(4.0);
}

/// The buttons of a plan in steps: answer Bonsai's question (or say what to change) and plan on,
/// fix with this plan, fix as written, cancel.
fn steps_footer(ui: &mut Ui, p: &mut Planning, blocked: Option<&str>) -> Option<PlanAct> {
    let mut act = None;
    let busy = p.job.is_some();
    let wait = format!("Wait for {}'s plan", p.model.mid());
    let why = if busy { Some(wait.as_str()) } else { blocked };
    let asks = p.plan.as_ref().is_some_and(|pl| !pl.question.is_empty());
    if p.plan.is_some() {
        if !asks {
            ui.add(
                TextEdit::singleline(&mut p.change)
                    .id_salt("fix-plan-change")
                    .desired_width(f32::INFINITY)
                    .hint_text("Change the plan? e.g. bigger moves, only at the end"),
            );
            ui.add_space(4.0);
        }
        let label = if asks { "Answer and plan on" } else { "Plan again" };
        let ready = why.is_none() && !p.change.trim().is_empty();
        let again = ui
            .add_enabled(ready, egui::Button::new(format!("{} {label}", icons::RESTART)))
            .on_hover_text(format!(
                "{} goes on with the plan with what you wrote, and asks again if something still conflicts",
                p.model
            ))
            .on_disabled_hover_text(why.unwrap_or("Write your answer (or what to change) first"));
        if again.clicked() {
            act = Some(PlanAct::Again);
        }
        ui.add_space(10.0);
    }
    let ticked = p.ticked().len();
    ui.horizontal_wrapped(|ui| {
        let label = format!("{} Fix with this plan", icons::FIX);
        let primary = egui::Button::new(RichText::new(label).font(theme::semibold(13.5)).color(Color32::WHITE))
            .fill(theme::accent(ui.ctx()))
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 30.0));
        let tip = if asks {
            p.model.fill(
                "Makes the plan's changes as {model} planned them meanwhile, without answering: one step at a time, \
                 each step a new version made from the one before; every other word stays",
            )
        } else {
            "Makes the plan's ticked changes one step at a time, each step a new version made from the one before; \
             every other word stays"
                .to_string()
        };
        let no_change = format!("No change in the plan yet: answer {}'s question", p.model.mid());
        let resp = ui
            .add_enabled(why.is_none() && ticked > 0, primary)
            .on_hover_text(tip)
            .on_disabled_hover_text(why.unwrap_or(&no_change));
        if resp.clicked() {
            act = Some(PlanAct::Apply);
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

/// "Not quite?" and the buttons.
fn footer(ui: &mut Ui, p: &mut Planning, blocked: Option<&str>) -> Option<PlanAct> {
    if p.plan.is_none() || p.steps_mode() {
        return steps_footer(ui, p, blocked);
    }
    let mut act = None;
    let busy = p.job.is_some();
    let wait = format!("Wait for {}'s options", p.model.mid());
    let why = if busy { Some(wait.as_str()) } else { blocked };
    let own = p.own_chosen() && p.plan.is_some();
    if p.plan.is_some() && !own {
        // Change the picked option a little and get new options.
        ui.horizontal(|ui| {
            let hint = if p.plan.as_ref().is_some_and(|pl| !pl.question.is_empty()) {
                "Not quite? Answer the question or say what to change"
            } else {
                "Not quite? e.g. bigger moves, only at the end"
            };
            let button_w = 120.0;
            ui.add(
                TextEdit::singleline(&mut p.change)
                    .id_salt("fix-plan-change")
                    .desired_width((ui.available_width() - button_w).max(120.0))
                    .hint_text(hint),
            );
            let again = ui
                .add_enabled(why.is_none(), egui::Button::new(format!("{} Plan again", icons::RESTART)))
                .on_hover_text(format!("{} makes new options from the one you picked and what you wrote", p.model))
                .on_disabled_hover_text(why.unwrap_or_default());
            if again.clicked() {
                act = Some(PlanAct::Again);
            }
        });
        ui.add_space(10.0);
    }
    let ticked = p.ticked().len();
    ui.horizontal_wrapped(|ui| {
        let (label, ready, tip) = if own {
            (
                format!("{} Make options for my words", icons::RESTART),
                why.is_none() && !p.own.trim().is_empty(),
                format!("{} makes options for what you wrote", p.model),
            )
        } else {
            (
                format!("{} Fix with this", icons::FIX),
                why.is_none() && ticked > 0,
                "Writes in the picked option's changes; every other word stays".to_string(),
            )
        };
        let primary = egui::Button::new(RichText::new(label).font(theme::semibold(13.5)).color(Color32::WHITE))
            .fill(theme::accent(ui.ctx()))
            .stroke(Stroke::NONE)
            .min_size(egui::vec2(0.0, 30.0));
        let resp = ui.add_enabled(ready, primary).on_hover_text(tip).on_disabled_hover_text(match why {
            Some(w) => w,
            None if own => "Write what you mean first",
            None => "Pick an option",
        });
        if resp.clicked() {
            act = Some(if own { PlanAct::Again } else { PlanAct::Apply });
        }
        let raw = ui
            .add_enabled(why.is_none(), egui::Button::new("Fix as I wrote it").min_size(egui::vec2(0.0, 30.0)))
            .on_hover_text("Skip the options: send the fix as you wrote it")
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

/// `BH3_FIX_PLAN_DEMO=1` (screenshots): options as Bonsai gives them.
pub(super) fn demo(fs: &mut FixState) {
    if fs.planning.is_some() || std::env::var("BH3_FIX_PLAN_DEMO").is_err() || fs.versions.is_empty() {
        return;
    }
    let answer = "FIX: make her hands move with the shake
SCENE: She stands still and shakes her torso, hips and hair, faster and faster, then freezes in a lean to the left; only her arms do nothing - they hang and swing loosely at her sides.
MEANING: Her hands should join the shake so her whole body moves as one rhythm, instead of hanging while everything else moves.
OPTION: Hands shake at her hips | Her hands stay low at her hips and shake side to side with her body - the \
smallest change.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands held loosely at hip height and shaking side \
to side in quick small beats with her torso, her forearms swinging with each shake and her elbows bent
OPTION: Hands pump at her chest | Her hands rise in front of her chest and pump up and down with each shake - \
bigger and more visible.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her hands rising in front of her chest, elbows out, \
pumping up and down in time with each shake of her torso
CHANGE: summary | shaking her torso, hips, and hair | shaking her torso, hips, hair and hands
OPTION: Arms swing wide | Her arms swing out wide to the sides and back with the shake - the whole arm moves, not \
only the hands.
CHANGE: [Shot 1] | her arms swinging loosely at her sides | her arms swinging out wide to both sides and back in \
time with the shake, her hands loose at the ends
IDEA: Hands freeze with her | The sudden stop reads stronger when her hands stop at the same beat as her body.
CHANGE: [Shot 1] | her body freezing in a slight lean to the left | her body and hands freezing at once in a slight lean to the left, her hands stopping at her hips
IDEA: Name the hands in the summary | H3 gives a movement more weight when the summary says it.
CHANGE: summary | shaking her torso, hips, and hair | shaking her torso, hips, hair and hands
KEEP: Her looks, the place, the camera and the soundscape.";
    let thinking = "The user wrote a short fix: hands should move with the shake. In the prompt she shakes her torso, hips and hair and the shake builds, but her arms only swing loosely at her sides - that is the line to replace, else the old words fight the new ones. The hands should follow the same side-to-side rhythm...";
    let mut p = Planning::new(fs.selected, "make her hands move with the shake".to_string(), None, Vec::new());
    if let Some(plan) = fix_plan::parse(answer) {
        p.take_plan(plan, answer);
    }
    p.thinking = thinking.to_string();
    fs.planning = Some(p);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(titles: &[&str]) -> FixPlan {
        let mut text = String::from("UNDERSTOOD: hands move\n");
        for t in titles {
            text.push_str(&format!("OPTION: {t} | looks\nCHANGE: [Shot 1] | a | {t} words\n"));
        }
        fix_plan::parse(&text).unwrap()
    }

    #[test]
    fn options_of_earlier_rounds_stay_with_their_changes() {
        let mut p = Planning::new(0, "make her hands move".into(), None, Vec::new());
        p.take_plan(plan(&["At the hips", "At the chest", "Wide"]), "");
        assert_eq!(p.choices.len(), 3);
        p.chosen = 2;
        assert_eq!(p.ticked()[0].will, "Wide words");
        // The next round offers one option again: it is not listed twice; the others stay.
        p.take_plan(plan(&["Wide", "Clapping"]), "");
        let titles: Vec<&str> = p.choices.iter().map(|c| c.option.title.as_str()).collect();
        assert_eq!(titles, vec!["Wide", "Clapping", "At the hips", "At the chest"]);
        assert_eq!(p.chosen, 0);
        // An earlier option still has its own changes.
        p.chosen = 3;
        assert_eq!(p.ticked()[0].will, "At the chest words");
        assert!(p.agreed().contains("At the chest"));
        // In my words.
        p.chosen = p.choices.len();
        assert!(p.own_chosen() && p.ticked().is_empty());
    }

    #[test]
    fn a_plan_in_steps_is_written_in_one_step_at_a_time() {
        let answer = "MEANING: She turns, then her hand goes to her hip.
STEP: Turn her toward the camera
CHANGE: [Shot 1] | she faces the camera | she turns from side-on to face the camera
STEP: Her hand to her hip
CHANGE: [Shot 1] | her hand to the bikini | her left hand to her left hip
CHANGE: summary | touching the bikini | a hand on the hip
STEP: Nothing ticked
CHANGE: [Shot 1] | x | y
KEEP: Her look.";
        let mut p = Planning::new(0, "make it like the video".into(), None, Vec::new());
        p.take_plan(fix_plan::parse(answer).unwrap(), answer);
        p.steps[2].ticked = vec![false];
        let steps = p.step_fixes();
        // A step with nothing ticked is left out; each step has only its own changes.
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[1].title, "Her hand to her hip");
        assert!(steps[0].fix.starts_with("Step 1 of 2 of the fix \"make it like the video\": Turn her"));
        assert!(steps[0].edits.contains("turns from side-on") && !steps[0].edits.contains("left hip"));
        assert_eq!(steps[1].edits.lines().count(), 3, "{}", steps[1].edits);
        assert!(steps[1].edits.ends_with("Keep as it is: Her look."));
        // One step left: the plan is written in at once, as the agreed fix.
        p.steps[1].ticked = vec![false, false];
        let one = p.step_fixes();
        assert_eq!(one.len(), 1);
        assert!(one[0].title.is_empty() && one[0].fix.starts_with("make it like the video"));
        // A plan of options is one fix too.
        let mut o = Planning::new(0, "hands".into(), None, Vec::new());
        o.take_plan(plan(&["At the hips", "Wide"]), "");
        assert_eq!(o.step_fixes().len(), 1);
    }
}
