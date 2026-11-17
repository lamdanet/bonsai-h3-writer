//! LoRAs workspace, on its own: the saved LoRAs with their trigger phrases and descriptions, edited
//! here, and the rules to paste into Bonsai's chat together with any prompt so it puts the trigger
//! phrases in without changing anything else.
//!
//! - Left: the saved LoRAs (`loras.json` - the same list the Nodes LoRA node picks from), ticked
//!   to go into the rules, and New.
//! - Centre: the LoRA being edited: name, trigger phrases (one per line), what each phrase is for,
//!   its description (its Civitai page). The phrases are read from the description at once
//!   ([`lora_words::from_description`]) or by Bonsai, through a question to paste into Chat
//!   ([`lora_words::ask_text`]) whose answer is pasted back ([`lora_words::parse_answer`]), or
//!   asked here with High thinking ([`lora_words::ask_params`]) and read in when it answers.
//! - Right: the rules ([`rules`]), for a prompt of any format: the ticked LoRAs with their phrases,
//!   what each is for and their descriptions; a phrase only where the prompt shows what it is for,
//!   one phrase of a LoRA at a time, nothing added just to use one, word for word, replace and do
//!   not append, everything else and the format kept. Copy, then paste the prompt below it.

use bh3::lora::{self, Lora};
use bh3::lora_words;
use bh3::runtime::ModelName;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use eframe::egui::{self, Margin, RichText, ScrollArea, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::lora_panel;
use super::theme::Palette;
use super::widgets::{self, icons};

/// The most characters of a LoRA's description in the rules.
const DESCRIPTION_CHARS: usize = 900;

#[derive(Default)]
pub struct LorasState {
    /// Names of the LoRAs in the rules.
    ticked: Vec<String>,
    /// All saved LoRAs were ticked once (the first time the page is shown).
    ticked_init: bool,
    editor: Option<Draft>,
    /// Delete was clicked once (a second click deletes).
    delete_armed: bool,
}

/// A LoRA being edited (or a new one).
#[derive(Default)]
struct Draft {
    /// The saved name it was opened with (`None`: new).
    original: Option<String>,
    name: String,
    /// One phrase per line.
    triggers: String,
    hint: String,
    description: String,
    needs_no_triggers: bool,
    /// Bonsai's answer to the copied question, pasted back.
    answer: String,
    /// What the last Read found ("2 new phrases", "none").
    note: Option<String>,
    /// Bonsai reads the description (High thinking): its job and `AppState::time` it started.
    asking: Option<(JobId, f64)>,
}

impl Draft {
    fn of(l: &Lora) -> Self {
        Self {
            original: Some(l.name.clone()),
            name: l.name.clone(),
            triggers: l.triggers.join("\n"),
            hint: l.hint.clone(),
            description: l.description.clone(),
            needs_no_triggers: l.needs_no_triggers,
            ..Self::default()
        }
    }

    fn phrases(&self) -> Vec<String> {
        self.triggers.lines().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).collect()
    }

    /// Add found phrases that are not there yet; returns how many were added.
    fn add_phrases(&mut self, found: Vec<String>) -> usize {
        let mut have = self.phrases();
        let before = have.len();
        lora::merge_triggers(&mut have, found);
        let added = have.len() - before;
        self.triggers = have.join("\n");
        added
    }
}

/// The usable triggers of a LoRA (no placeholders or choices left).
fn usable(lora: &Lora) -> Vec<String> {
    lora.clean_triggers().into_iter().filter(|t| lora_words::usable(t)).collect()
}

/// An example sentence for a trigger.
fn example(trigger: &str) -> String {
    if trigger.starts_with("causing") {
        format!("The woman sways her hips, {trigger}.")
    } else if trigger.starts_with("her ") || trigger.starts_with("Her ") {
        format!("As she sways, {trigger}.")
    } else {
        format!("As she sways, her {trigger}.")
    }
}

/// The description in one paragraph, at most [`DESCRIPTION_CHARS`].
fn short_description(text: &str) -> String {
    let d = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if d.chars().count() <= DESCRIPTION_CHARS {
        return d;
    }
    let cut: String = d.chars().take(DESCRIPTION_CHARS).collect();
    format!("{}…", cut.trim_end())
}

/// The rules to paste into Bonsai's chat with a prompt of any format: the LoRAs, their phrases,
/// what each is for and their descriptions, then the rules, then where the prompt goes. `None`
/// without a LoRA that has a usable phrase.
pub fn rules(loras: &[Lora]) -> Option<String> {
    let used: Vec<(&Lora, Vec<String>)> = loras.iter().map(|l| (l, usable(l))).filter(|(_, t)| !t.is_empty()).collect();
    if used.is_empty() {
        return None;
    }
    let mut out = String::from(
        "Put the trigger phrases of these LoRAs into the prompt below, only where they fit, and change nothing else. \
         Answer with the whole prompt in its own format, nothing else.\n\n",
    );
    out.push_str("The LoRAs:\n");
    for (l, triggers) in &used {
        out.push_str(&format!("\n{}\n", l.label()));
        out.push_str("Trigger phrases (each for its own purpose):\n");
        for t in triggers {
            out.push_str(&format!("- \"{t}\"\n"));
        }
        if !l.hint.trim().is_empty() {
            out.push_str(&format!("What each phrase is for: {}\n", l.hint.trim()));
        }
        if !l.description.trim().is_empty() {
            out.push_str(&format!("Its description: {}\n", short_description(&l.description)));
        }
    }
    let first = used.first().and_then(|(_, t)| t.first()).map(|t| example(t)).unwrap_or_default();
    out.push_str("\nRules:\n");
    out.push_str(
        "1. Use a phrase only where the prompt already shows the movement or thing it is for. Where nothing fits, \
         leave that part as it is; when nothing in the prompt fits any phrase, give the prompt back unchanged.\n",
    );
    out.push_str(
        "2. The phrases of one LoRA are for different purposes and never go together: in one place use only the one \
         that fits there, never two of them side by side.\n",
    );
    out.push_str("3. Never add a movement, an action, a body part or anything else just to use a phrase.\n");
    out.push_str(
        "4. Write each phrase word for word, exactly as given - the same words, spelling, plural and case. Change the \
         words around it to fit, never the phrase.\n",
    );
    out.push_str(&format!(
        "5. Join a phrase to the movement it belongs to, in the same sentence, for example: \"{first}\"\n"
    ));
    out.push_str(
        "6. Where the prompt already says the same thing in other words, replace those words with the phrase; do not \
         add it beside them.\n",
    );
    out.push_str(
        "7. Keep everything else exactly as it is: every other word and sentence, the order, the line breaks, \
         headings, sections, labels, tags, times and the format of the prompt. Add no new lines, sections, sounds or \
         notes.\n\n",
    );
    out.push_str("The prompt:\n");
    Some(out)
}

// ---------------------------------------------------------------------------------------------
// Page
// ---------------------------------------------------------------------------------------------

/// What the page asked for this frame.
#[derive(Default)]
struct Acts {
    copy: Option<(String, String)>,
    open: Option<Lora>,
    new: bool,
    save: bool,
    delete: bool,
    /// Ask Bonsai about the description (High thinking).
    ask: bool,
    cancel_ask: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    lora_panel::load_saved(app);
    let saved: Vec<Lora> = app.loras.saved.loras.clone();
    if !app.loras_ws.ticked_init {
        app.loras_ws.ticked_init = true;
        app.loras_ws.ticked = saved.iter().map(|l| l.name.clone()).collect();
    }
    if app.loras_ws.editor.is_none() {
        if let Some(first) = saved.first() {
            app.loras_ws.editor = Some(Draft::of(first));
        }
    }
    let ticked: Vec<Lora> =
        saved.iter().filter(|l| app.loras_ws.ticked.iter().any(|n| l.is_named(n))).cloned().collect();
    let text = rules(&ticked);
    let now = app.time;
    let mut acts = Acts::default();
    let model = app.model_name();

    let st = &mut app.loras_ws;
    egui::SidePanel::left("loras-list")
        .resizable(true)
        .default_width(300.0)
        .width_range(240.0..=440.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(8)))
        .show(ctx, |ui| {
            ScrollArea::vertical().id_salt("loras-list-scroll").auto_shrink([false, false]).show(ui, |ui| {
                let editing = st.editor.as_ref().and_then(|d| d.original.clone());
                list(ui, &saved, &mut st.ticked, editing.as_deref(), &mut acts);
            });
        });
    egui::SidePanel::right("loras-rules")
        .resizable(true)
        .default_width(460.0)
        .width_range(320.0..=720.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(8)))
        .show(ctx, |ui| rules_panel(ui, text.as_deref(), &model, &mut acts));
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(12))).show(
        ctx,
        |ui| {
            ScrollArea::vertical().id_salt("loras-editor-scroll").auto_shrink([false, false]).show(ui, |ui| {
                match st.editor.as_mut() {
                    Some(d) => editor(ui, d, &mut st.delete_armed, &saved, now, &model, &mut acts),
                    None => {
                        ui.label(RichText::new("No saved LoRAs yet: click New LoRA.").color(Palette::TEXT_DIM));
                    }
                }
            });
        },
    );

    if let Some((text, note)) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, note);
    }
    if acts.cancel_ask || acts.open.is_some() || acts.new {
        // Another LoRA in the editor: its question would land in the wrong one.
        if let Some((job, _)) = app.loras_ws.editor.as_mut().and_then(|d| d.asking.take()) {
            app.cancel(job);
        }
    }
    if let Some(l) = acts.open {
        app.loras_ws.editor = Some(Draft::of(&l));
        app.loras_ws.delete_armed = false;
    }
    if acts.new {
        app.loras_ws.editor = Some(Draft::default());
        app.loras_ws.delete_armed = false;
    }
    if acts.ask {
        ask(app);
    }
    if acts.save {
        save(app);
    }
    if acts.delete {
        delete(app);
    }
}

fn list(ui: &mut Ui, saved: &[Lora], ticked: &mut Vec<String>, editing: Option<&str>, acts: &mut Acts) {
    ui.horizontal(|ui| {
        widgets::section_label(ui, "Your LoRAs");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.small_button(format!("{} New LoRA", icons::ADD)).clicked() {
                acts.new = true;
            }
        });
    });
    ui.label(RichText::new("Ticked ones go into the rules. Click a LoRA to edit it.").small().color(Palette::TEXT_DIM));
    ui.add_space(4.0);
    for l in saved {
        let mut on = ticked.iter().any(|n| l.is_named(n));
        let open = editing.is_some_and(|e| l.is_named(e));
        let frame = widgets::card_frame();
        let frame = if open { frame.stroke(egui::Stroke::new(1.0_f32, Palette::BLUE)) } else { frame };
        let shown = frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui.checkbox(&mut on, "").on_hover_text("Put it into the rules").changed() {
                    if on {
                        ticked.push(l.name.clone());
                    } else {
                        ticked.retain(|n| !l.is_named(n));
                    }
                }
                ui.label(RichText::new(l.label()).strong());
            });
            for t in l.clean_triggers() {
                let (text, color) = if lora_words::usable(&t) {
                    (format!("· \"{t}\""), Palette::TEXT)
                } else {
                    (format!("· {t}  (a template: left out)"), Palette::TEXT_FAINT)
                };
                ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
            }
            if l.triggers.is_empty() {
                let note = if l.needs_no_triggers { "Needs no trigger words" } else { "No trigger phrases yet" };
                ui.label(RichText::new(note).small().color(Palette::TEXT_DIM));
            }
            if !l.description.trim().is_empty() {
                let d = short_description(&l.description);
                let d: String = d.chars().take(140).collect();
                ui.add(egui::Label::new(RichText::new(d).small().italics().color(Palette::TEXT_DIM)).wrap());
            }
        });
        let click = ui.interact(shown.response.rect, ui.id().with(("lora-card", &l.name)), egui::Sense::click());
        if click.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
            acts.open = Some(l.clone());
        }
        ui.add_space(4.0);
    }
}

fn editor(
    ui: &mut Ui,
    d: &mut Draft,
    delete_armed: &mut bool,
    saved: &[Lora],
    now: f64,
    model: &ModelName,
    acts: &mut Acts,
) {
    ui.set_max_width(ui.available_width().min(760.0));
    let title = match &d.original {
        Some(name) => format!("Edit \"{name}\""),
        None => "New LoRA".to_string(),
    };
    ui.label(RichText::new(title).size(16.0).strong());
    ui.label(
        RichText::new("Saved in loras.json: the Nodes LoRA node, bh3 --lora and MCP use the same list.")
            .small()
            .color(Palette::TEXT_DIM),
    );
    ui.add_space(8.0);
    widgets::prop_row(ui, "Name", |ui| {
        ui.add(TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY).hint_text("e.g. Breastplay jiggle"))
    });
    ui.add_space(6.0);
    widgets::section_label(ui, "Trigger phrases - one per line, word for word");
    ui.add(
        TextEdit::multiline(&mut d.triggers)
            .desired_rows(4)
            .desired_width(f32::INFINITY)
            .hint_text("causing her breasts to jiggle side to side\ncausing her breasts to bounce up and down"),
    );
    let unusable: Vec<String> = d.phrases().into_iter().filter(|t| !lora_words::usable(t)).collect();
    if !unusable.is_empty() {
        let text = format!(
            "{} {} has a placeholder or a choice (< >, /): it stays out of the rules - write each choice on its own line.",
            icons::WARN,
            unusable.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join(", ")
        );
        ui.add(egui::Label::new(RichText::new(text).small().color(Palette::WARN)).wrap());
    }
    ui.checkbox(&mut d.needs_no_triggers, "Needs no trigger words (a speed or quality LoRA)");
    ui.add_space(6.0);
    widgets::section_label(ui, "What each phrase is for");
    ui.add(
        TextEdit::multiline(&mut d.hint)
            .desired_rows(2)
            .desired_width(f32::INFINITY)
            .hint_text("\"jiggle side to side\" for sways and turns, \"bounce up and down\" for steps and arm raises"),
    );
    ui.add_space(6.0);
    widgets::section_label(ui, "Description (its Civitai page)");
    ui.add(
        TextEdit::multiline(&mut d.description)
            .desired_rows(7)
            .desired_width(f32::INFINITY)
            .hint_text("Paste the LoRA's description: its phrases can be read from it"),
    );
    ui.horizontal_wrapped(|ui| {
        let has = !d.description.trim().is_empty();
        let read = ui.add_enabled(has, egui::Button::new(format!("{} Read the phrases", icons::SEARCH))).on_hover_text(
            format!("Find the trigger phrases in the description now (without {}) and add the new ones", model.mid()),
        );
        if read.clicked() {
            let found = lora_words::from_description(&d.description);
            let added = d.add_phrases(found);
            d.note = Some(if added == 0 { "No new phrase found.".into() } else { format!("{added} phrase(s) added.") });
        }
        let asking = d.asking.is_some();
        let ask = ui
            .add_enabled(
                has && !asking,
                egui::Button::new(format!("{} Ask {} (High thinking)", icons::THINK, model.mid())),
            )
            .on_hover_text(model.fill(
                "{model} reads the description with High thinking: which phrases trigger the LoRA and what each is \
                 for. 1-3 minutes, the GPU runs hot; only phrases from the text are kept.",
            ));
        if ask.clicked() {
            acts.ask = true;
        }
        let copy = ui
            .add_enabled(has, egui::Button::new(format!("{} Copy a question for {}", icons::COPY, model.mid())))
            .on_hover_text(
                "For Chat instead: paste it there (set Thinking to High in Chat's Generation panel), then paste its \
                 answer below",
            );
        if copy.clicked() {
            let text = lora_words::ask_text(&d.name, &d.description);
            let note = model.fill("Copied: paste it into Chat, then its answer under {model}'s answer.");
            acts.copy = Some((text, note));
        }
        if let Some(note) = &d.note {
            ui.label(RichText::new(note).small().color(Palette::TEXT_DIM));
        }
    });
    if let Some((_, started)) = d.asking {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0));
            let secs = widgets::fmt_secs((now - started).max(0.0) as u64);
            ui.label(
                RichText::new(format!("{model} is thinking it through... {secs}")).small().color(Palette::TEXT_DIM),
            );
            if ui.small_button("Cancel").clicked() {
                acts.cancel_ask = true;
            }
        });
    }
    ui.add_space(4.0);
    ui.label(RichText::new(format!("{model}'s answer")).small().color(Palette::TEXT_DIM));
    ui.add(
        TextEdit::multiline(&mut d.answer)
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            .hint_text("TRIGGER: ...\nHINT: ..."),
    );
    let read_answer = ui
        .add_enabled(!d.answer.trim().is_empty(), egui::Button::new("Read the answer"))
        .on_hover_text("Adds its phrases (only ones whose words are in the description) and its hint");
    if read_answer.clicked() {
        let (found, hint) = lora_words::parse_answer(&d.answer, &d.description);
        let added = d.add_phrases(found);
        if !hint.is_empty() && d.hint.trim().is_empty() {
            d.hint = hint;
        }
        d.note =
            Some(if added == 0 { "No new phrase in the answer.".into() } else { format!("{added} phrase(s) added.") });
    }
    ui.add_space(10.0);
    let name = d.name.trim();
    let taken = saved.iter().any(|l| l.is_named(name) && !d.original.as_deref().is_some_and(|o| l.is_named(o)));
    ui.horizontal(|ui| {
        let can = !name.is_empty() && !taken;
        let save = ui
            .allocate_ui(egui::vec2(160.0, 34.0), |ui| {
                widgets::primary_button(ui, &format!("{} Save", icons::SAVE), can)
            })
            .inner
            .on_disabled_hover_text(if taken { "Another LoRA has this name" } else { "Give it a name" });
        if save.clicked() {
            acts.save = true;
        }
        if d.original.is_some() {
            let label = if *delete_armed { "Click again to delete" } else { "Delete" };
            let color = if *delete_armed { Palette::ERR } else { Palette::TEXT_DIM };
            if ui.button(RichText::new(format!("{} {label}", icons::TRASH)).color(color)).clicked() {
                if *delete_armed {
                    acts.delete = true;
                } else {
                    *delete_armed = true;
                }
            }
        }
    });
    if taken {
        ui.label(RichText::new("Another LoRA already has this name.").small().color(Palette::WARN));
    }
}

/// Ask Bonsai for the phrases of the editor's description, with High thinking (Bonsai is started
/// when it is stopped and auto-start is off).
fn ask(app: &mut AppState) {
    let Some(d) = app.loras_ws.editor.as_ref() else { return };
    if d.asking.is_some() || d.description.trim().is_empty() {
        return;
    }
    let messages = lora_words::ask_messages(&d.name, &d.description);
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
    let job = app.submit(JobKind::Chat { messages, params: lora_words::ask_params() });
    let now = app.time;
    if let Some(d) = app.loras_ws.editor.as_mut() {
        d.asking = Some((job, now));
        d.note = None;
    }
}

/// Bonsai's answer about a description: into the answer box, its phrases and hint read in.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let model = app.model_name();
    let Some(d) = app.loras_ws.editor.as_mut() else { return };
    let Some((job, _)) = d.asking else { return };
    match ev {
        Event::ChatDone { id, result } if *id == job => {
            d.asking = None;
            if lora_words::ran_out(&result.content, &result.finish_reason) {
                d.note = Some(format!("{model}'s thinking used every token before it answered: ask again."));
                return;
            }
            d.answer = result.content.trim().to_string();
            let (found, hint) = lora_words::parse_answer(&d.answer, &d.description);
            let added = d.add_phrases(found);
            if !hint.is_empty() && d.hint.trim().is_empty() {
                d.hint = hint;
            }
            d.note = Some(match added {
                0 => format!("{model} found no new phrase."),
                n => format!("{model} found {n} new phrase(s): check them, then Save."),
            });
        }
        Event::JobFailed { id, error } if *id == job => {
            d.asking = None;
            d.note = Some(format!("{model} could not answer: {error}"));
        }
        Event::JobCancelled(id) if *id == job => d.asking = None,
        _ => {}
    }
}

/// Save the editor's LoRA into `loras.json` (a renamed one replaces its old name).
fn save(app: &mut AppState) {
    if let Some(err) = &app.loras.error {
        let text = format!("loras.json could not be read, so nothing is saved over it: {err}");
        app.toast(ToastKind::Error, text);
        return;
    }
    let Some(d) = app.loras_ws.editor.as_ref() else { return };
    let name = d.name.trim().to_string();
    let mut list = app.loras.saved.clone();
    let mut l = d.original.as_deref().and_then(|o| list.find(o)).cloned().unwrap_or_default();
    if let Some(old) = &d.original {
        if !old.eq_ignore_ascii_case(&name) {
            list.remove(old);
        }
    }
    l.name = name.clone();
    l.triggers = Vec::new();
    lora::merge_triggers(&mut l.triggers, d.phrases());
    l.hint = d.hint.trim().to_string();
    l.description = d.description.trim().to_string();
    l.needs_no_triggers = d.needs_no_triggers;
    list.upsert(l);
    match list.save() {
        Ok(()) => {
            app.loras.saved = list;
            let st = &mut app.loras_ws;
            if let Some(old) = st.editor.as_ref().and_then(|d| d.original.clone()) {
                st.ticked.retain(|n| !n.eq_ignore_ascii_case(&old));
            }
            if !st.ticked.iter().any(|n| n.eq_ignore_ascii_case(&name)) {
                st.ticked.push(name.clone());
            }
            if let Some(d) = st.editor.as_mut() {
                d.original = Some(name.clone());
                d.name.clone_from(&name);
            }
            app.toast(ToastKind::Ok, format!("Saved the LoRA \"{name}\"."));
        }
        Err(e) => app.toast(ToastKind::Error, format!("Could not save loras.json: {e:#}")),
    }
}

fn delete(app: &mut AppState) {
    let Some(old) = app.loras_ws.editor.as_ref().and_then(|d| d.original.clone()) else { return };
    if app.loras.error.is_some() {
        return;
    }
    let mut list = app.loras.saved.clone();
    list.remove(&old);
    match list.save() {
        Ok(()) => {
            app.loras.saved = list;
            app.loras_ws.ticked.retain(|n| !n.eq_ignore_ascii_case(&old));
            app.loras_ws.editor = None;
            app.loras_ws.delete_armed = false;
            app.toast(ToastKind::Info, format!("Deleted the LoRA \"{old}\"."));
        }
        Err(e) => app.toast(ToastKind::Error, format!("Could not save loras.json: {e:#}")),
    }
}

/// The rules and their Copy button.
fn rules_panel(ui: &mut Ui, text: Option<&str>, model: &ModelName, acts: &mut Acts) {
    widgets::section_label(ui, "Rules for the chat");
    // The button is as wide as the panel: nothing beside it (a label there grew the panel each frame).
    let resp = widgets::primary_button(ui, &format!("{} Copy the rules", icons::COPY), text.is_some())
        .on_hover_text(model.fill("Paste them into the chat with {model}, then your prompt right below, and send"))
        .on_disabled_hover_text("Tick a LoRA that has trigger phrases");
    if resp.clicked() {
        if let Some(t) = text {
            acts.copy = Some((t.to_string(), "Copied: paste into the chat, then your prompt below it.".to_string()));
        }
    }
    ui.label(
        RichText::new("Works with a prompt of any format: paste the rules, then your prompt below \"The prompt:\".")
            .small()
            .color(Palette::TEXT_DIM),
    );
    ui.add_space(4.0);
    match text {
        Some(t) => {
            ScrollArea::vertical().id_salt("loras-rules-scroll").auto_shrink([false, false]).show(ui, |ui| {
                // No frame with a margin around it: in a resizable panel that grew the panel every frame.
                let text = RichText::new(t).monospace().size(12.0).color(Palette::TEXT);
                ui.add(egui::Label::new(text).selectable(true).wrap());
            });
        }
        None => {
            let why = "Tick a LoRA that has trigger phrases (one without a placeholder like <insert action here>).";
            ui.label(RichText::new(why).color(Palette::TEXT_DIM));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loras() -> Vec<Lora> {
        let mut slop = Lora::new(
            "Slop bounce",
            vec![
                "breasts bounce, shake, jiggle and sway".into(),
                "The woman <insert action here>, causing her breasts to jiggle side to side/bounce up and down".into(),
            ],
            "",
        );
        slop.description = "Trigger words:\n  breasts bounce, shake, jiggle and sway.   Works best on dances.".into();
        vec![
            Lora::new(
                "Breastplay jiggle",
                vec![
                    "causing her breasts to jiggle side to side".into(),
                    "causing her breasts to bounce up and down".into(),
                ],
                "Sways and turns: jiggle; steps and arm raises: bounce.",
            ),
            slop,
            Lora::new("Speed", Vec::new(), ""),
        ]
    }

    #[test]
    fn the_rules_list_the_loras_and_keep_the_prompt_as_it_is() {
        let r = rules(&loras()).expect("rules");
        assert!(r.contains("Breastplay jiggle\nTrigger phrases (each for its own purpose):\n- \"causing her breasts to jiggle side to side\"\n- \"causing her breasts to bounce up and down\""), "{r}");
        assert!(r.contains("What each phrase is for: Sways and turns"));
        assert!(
            r.contains("Its description: Trigger words: breasts bounce, shake, jiggle and sway. Works best on dances."),
            "{r}"
        );
        assert!(!r.contains("<insert action here>"), "templates are left out");
        assert!(!r.contains("Speed"), "a LoRA without phrases is left out");
        assert!(r.contains("only where the prompt already shows the movement or thing it is for"));
        assert!(r.contains("never go together"));
        assert!(r.contains("Never add a movement"));
        assert!(r.contains("the format of the prompt"));
        assert!(r.trim_end().ends_with("The prompt:"));
        assert!(!r.contains("MiniMax") && !r.contains("[Shot"), "no prompt format is assumed");
        assert!(rules(&[]).is_none());
    }

    #[test]
    fn found_phrases_are_added_once() {
        let mut d = Draft { triggers: "her hips sway\n".into(), ..Draft::default() };
        assert_eq!(d.add_phrases(vec!["her hips sway".into(), "she twerks".into()]), 1);
        assert_eq!(d.phrases(), vec!["her hips sway".to_string(), "she twerks".to_string()]);
    }
}
