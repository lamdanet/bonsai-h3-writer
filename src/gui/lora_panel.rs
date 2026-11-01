//! The LoRAs card of Write and Motion: the LoRAs ComfyUI has, ticked to use.
//!
//! - The rows are the LoRA files in ComfyUI's folders ([`bh3::lora_scan`]), each with the saved
//!   LoRA that belongs to it (`loras.json`), plus saved LoRAs without a file found. Nobody types a
//!   name: ticking a row uses it.
//! - A row says what it has: trigger phrases (and, when ticked, which ones go into this prompt and
//!   where: [`uses_of`]), trigger words its file names, "needs no trigger words", or that it has
//!   none yet - then Edit asks for its description.
//! - Edit: the trigger phrases (one per line), the hint, "needs no trigger words", and the pasted
//!   description, read at once ([`bh3::lora_words::from_description`]) or by Bonsai
//!   ([`bh3::lora_words::ask_messages`]); found phrases are ticked and added. A trigger that can
//!   not go into a prompt word for word (a pasted template sentence) is offered to be split.
//! - The library is shared by both pages (`AppState::loras`); each page's form keeps its own copy
//!   of the LoRAs it uses (History keeps their triggers).

use std::collections::HashMap;
use std::path::PathBuf;

use bh3::config::AppConfig;
use bh3::gen::ChatMessage;
use bh3::lora::{self, Lora, LoraList};
use bh3::lora_scan::{self, FileFacts, LoraFile};
use bh3::lora_words;
use bh3::request::RequestSpec;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use eframe::egui::{self, Align, CornerRadius, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, Ui};

use super::app::{AppState, ToastKind};
use super::theme::{self, Palette};
use super::widgets::{self, icons};

/// The LoRAs ComfyUI has and the saved ones, shared by Write and Motion.
#[derive(Default)]
pub struct LoraLibrary {
    /// `loras.json`.
    pub saved: LoraList,
    /// Why `loras.json` could not be read (then nothing is saved over it).
    pub error: Option<String>,
    loaded: bool,
    /// ComfyUI's LoRA folders and files, and what each file says (found once, again on Rescan).
    dirs: Vec<PathBuf>,
    files: Vec<LoraFile>,
    facts: HashMap<PathBuf, FileFacts>,
    scanned: bool,
    /// Rows whose name holds this (when there are many).
    filter: String,
    editor: Option<Editor>,
    /// A saved LoRA whose Delete was clicked once.
    delete_armed: Option<String>,
}

/// A LoRA being edited.
struct Editor {
    key: String,
    draft: Lora,
    /// The trigger phrases, one per line.
    triggers: String,
    /// Phrases found in the description, ticked to add.
    found: Vec<(String, bool)>,
    asking: Option<JobId>,
    note: Option<(String, egui::Color32)>,
}

/// What the card asked for that needs the app.
#[derive(Debug, Clone)]
pub enum LoraEvent {
    Save(Lora),
    Delete(String),
    Rescan,
    /// Ask Bonsai for the triggers in this description (Bonsai is started when it is stopped).
    Ask {
        name: String,
        description: String,
    },
}

impl LoraLibrary {
    /// Read `loras.json` once.
    fn load(&mut self) -> Option<String> {
        if self.loaded {
            return None;
        }
        self.loaded = true;
        match LoraList::load_from(&lora::list_path()) {
            Ok(list) => {
                self.saved = list;
                None
            }
            Err(e) => {
                let err = format!("{e:#}");
                self.error = Some(err.clone());
                Some(format!("Saved LoRAs could not be read ({err}): fix or delete loras.json"))
            }
        }
    }

    /// Find ComfyUI's LoRA files (and read what each says).
    fn scan(&mut self, config: &AppConfig, hints: &[PathBuf]) {
        self.scanned = true;
        self.dirs = lora_scan::dirs_for(config, hints);
        self.files = lora_scan::list_files(&self.dirs);
        self.facts = self.files.iter().map(|f| (f.path.clone(), lora_scan::file_facts(&f.path))).collect();
    }

    /// The saved LoRA of a file.
    fn saved_for(&self, file: &LoraFile) -> Option<&Lora> {
        self.saved.loras.iter().find(|l| lora_scan::matches(&l.name, &l.file, &file.stem))
    }
}

/// One row of the card.
struct Row {
    key: String,
    name: String,
    file: Option<String>,
    saved: Option<Lora>,
    /// What the file and its sidecars name.
    file_words: Vec<String>,
    file_source: String,
    description: String,
}

fn rows(lib: &LoraLibrary, used: &[Lora]) -> Vec<Row> {
    let mut out: Vec<Row> = lib
        .files
        .iter()
        .map(|f| {
            let saved = lib.saved_for(f).cloned();
            let facts = lib.facts.get(&f.path).cloned().unwrap_or_default();
            Row {
                key: format!("file:{}", f.stem.to_lowercase()),
                name: saved.as_ref().map_or_else(|| f.pretty_name(), |s| s.name.clone()),
                file: Some(f.stem.clone()),
                saved,
                file_words: facts.triggers,
                file_source: facts.source,
                description: facts.description,
            }
        })
        .collect();
    // Saved LoRAs whose file was not found, and LoRAs only in this form.
    for l in lib.saved.loras.iter().chain(used.iter()) {
        let known = out.iter().any(|r| r.saved.as_ref().is_some_and(|s| s.is_named(&l.name)) || same(r, l));
        if !known {
            out.push(Row {
                key: format!("name:{}", l.name.trim().to_lowercase()),
                name: l.label().to_string(),
                file: (!l.file.is_empty()).then(|| l.file.clone()),
                saved: lib.saved.find(&l.name).cloned(),
                file_words: Vec::new(),
                file_source: String::new(),
                description: String::new(),
            });
        }
    }
    out
}

/// A form's LoRA is this row's.
fn same(row: &Row, l: &Lora) -> bool {
    match &row.file {
        Some(stem) => lora_scan::matches(&l.name, &l.file, stem),
        None => row.name.eq_ignore_ascii_case(l.label()),
    }
}

/// The LoRA a row adds to a form: the saved one (with its file), else one made from what the
/// file names.
fn lora_of(row: &Row) -> Lora {
    let mut l = row.saved.clone().unwrap_or_else(|| Lora::new(row.name.clone(), row.file_words.clone(), ""));
    if let Some(file) = &row.file {
        l.file = file.clone();
    }
    if l.description.is_empty() {
        l.description = row.description.clone();
    }
    l
}

/// Every LoRA the card offers (ComfyUI's files with their saved triggers, and saved LoRAs without
/// a file), as a form would use it - for the Nodes LoRA node's picker.
pub fn choices(lib: &LoraLibrary) -> Vec<Lora> {
    rows(lib, &[]).iter().map(lora_of).collect()
}

/// A LoRA's state in one line: what it puts in (or that it needs nothing, or has no usable trigger).
pub fn state_line(l: &Lora) -> (String, egui::Color32) {
    let usable = l.clean_triggers().into_iter().filter(|t| lora_words::usable(t)).count();
    if l.needs_no_triggers {
        ("needs no trigger words".to_string(), Palette::TEXT_DIM)
    } else if usable > 0 {
        (plural_phrases(usable), Palette::TEXT_DIM)
    } else if !l.clean_triggers().is_empty() {
        ("its trigger is a whole description: Edit it on Write or Motion".to_string(), Palette::WARN)
    } else {
        ("no trigger words yet: paste its description (LoRAs card, Edit)".to_string(), Palette::WARN)
    }
}

/// What each LoRA of `form` puts into the prompt, in the order of `form.loras`: which triggers
/// and, with a reference video, in which shots.
pub fn uses_of(form: &RequestSpec) -> Vec<String> {
    let in_use = form.loras_in_use();
    let plan = form.lora_shot_plan();
    form.loras
        .iter()
        .map(|l| {
            if l.needs_no_triggers {
                return "needs no trigger words".to_string();
            }
            let Some(used) = in_use.iter().find(|u| u.is_named(&l.name) && u.file == l.file) else {
                return String::new();
            };
            let parts: Vec<String> = used
                .triggers
                .iter()
                .map(|t| {
                    let shots: Vec<String> =
                        plan.iter().enumerate().filter(|(_, p)| *p == t).map(|(i, _)| (i + 1).to_string()).collect();
                    match shots.len() {
                        0 => format!("\"{t}\""),
                        1 => format!("\"{t}\" in shot {}", shots[0]),
                        _ => format!("\"{t}\" in shots {}", shots.join(", ")),
                    }
                })
                .collect();
            format!("uses {}", parts.join("; "))
        })
        .collect()
}

/// Read the saved LoRAs once (the LoRAs workspace; the cards also scan ComfyUI's files).
pub fn load_saved(app: &mut AppState) {
    if let Some(err) = app.loras.load() {
        app.toast(ToastKind::Error, err);
    }
}

/// Read the saved LoRAs and ComfyUI's files the first time the card is shown.
pub fn prepare(app: &mut AppState, hints: &[PathBuf]) {
    if let Some(err) = app.loras.load() {
        app.toast(ToastKind::Error, err);
    }
    if !app.loras.scanned {
        let config = app.config.clone();
        app.loras.scan(&config, hints);
        // `BH3_LORA_EDIT=<part of a name>` (screenshots): open that LoRA's editor.
        if let Ok(name) = std::env::var("BH3_LORA_EDIT") {
            let all = rows(&app.loras, &[]);
            if let Some(row) = all.iter().find(|r| r.name.to_lowercase().contains(&name.to_lowercase())) {
                let current = lora_of(row);
                open_editor(&mut app.loras, row, &current);
            }
        }
    }
}

/// The card. `used` is the form's LoRAs (ticked rows), `uses` what each puts into the prompt
/// ([`uses_of`]), `id` keeps the two pages' cards apart.
pub fn card(
    ui: &mut Ui,
    lib: &mut LoraLibrary,
    used: &mut Vec<Lora>,
    uses: &[String],
    id: &str,
    events: &mut Vec<LoraEvent>,
) {
    let title = match used.len() {
        0 => "LoRAs".to_string(),
        n => format!("LoRAs  ·  {n} in use"),
    };
    widgets::panel(ui, &format!("{id}-loras"), &title, true, |ui| {
        let all = rows(lib, used);
        ui.horizontal(|ui| {
            let found = match (lib.files.len(), lib.dirs.len()) {
                (0, 0) => "No ComfyUI LoRA folder found".to_string(),
                (n, _) => format!("{} in ComfyUI", widgets_plural(n, "LoRA", "LoRAs")),
            };
            ui.label(RichText::new(found).small().color(Palette::TEXT_DIM))
                .on_hover_text(lib.dirs.iter().map(|d| d.display().to_string()).collect::<Vec<_>>().join("\n"));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, icons::RESTART, "Look for LoRA files again").clicked() {
                    events.push(LoraEvent::Rescan);
                }
                if all.len() > 8 {
                    ui.add(
                        TextEdit::singleline(&mut lib.filter)
                            .id_salt((id, "lora-filter"))
                            .desired_width(140.0)
                            .hint_text(format!("{} Find", icons::SEARCH)),
                    );
                }
            });
        });
        ui.add_space(2.0);
        let filter = lib.filter.trim().to_lowercase();
        let mut shown: Vec<&Row> = all
            .iter()
            .filter(|r| {
                filter.is_empty()
                    || r.name.to_lowercase().contains(&filter)
                    || r.file.as_ref().is_some_and(|f| f.to_lowercase().contains(&filter))
            })
            .collect();
        // The ones in use first.
        shown.sort_by_key(|r| !used.iter().any(|l| same(r, l)));
        // No scroll area of its own: the column scrolls (Find narrows a long list).
        for row in shown {
            row_ui(ui, lib, used, uses, row, id, events);
        }
        if all.is_empty() {
            ui.label(
                RichText::new(
                    "Put LoRA files in ComfyUI's models\\loras folder, or add a folder in Settings > Prompt writing.",
                )
                .small()
                .color(Palette::TEXT_DIM),
            );
        }
        ui.label(
            RichText::new(
                "Tick the LoRAs loaded in ComfyUI. Of their trigger phrases, only those that fit go into the prompt: \
                 one per shot, the one that fits the shot's movement.",
            )
            .small()
            .color(Palette::TEXT_FAINT),
        );
    });
}

fn widgets_plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn row_ui(
    ui: &mut Ui,
    lib: &mut LoraLibrary,
    used: &mut Vec<Lora>,
    uses: &[String],
    row: &Row,
    id: &str,
    events: &mut Vec<LoraEvent>,
) {
    let index = used.iter().position(|l| same(row, l));
    let current = index.map(|i| used[i].clone()).unwrap_or_else(|| lora_of(row));
    let usable = current.clean_triggers().into_iter().filter(|t| lora_words::usable(t)).count();
    let unusable = lora_words::unusable(&current);
    let editing = lib.editor.as_ref().is_some_and(|e| e.key == row.key);
    ui.horizontal(|ui| {
        let mut on = index.is_some();
        if ui.checkbox(&mut on, "").on_hover_text("Use it in this prompt (load it in ComfyUI too)").changed() {
            match (on, index) {
                (true, None) => {
                    used.push(lora_of(row));
                    if usable == 0 && !current.needs_no_triggers {
                        open_editor(lib, row, &current);
                    }
                }
                (false, Some(i)) => {
                    used.remove(i);
                }
                _ => {}
            }
        }
        let name = ui.add(egui::Label::new(RichText::new(&row.name).strong()).truncate());
        if let Some(file) = &row.file {
            name.on_hover_text(format!("{file}.safetensors"));
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let label = if editing { "Close" } else { "Edit" };
            if ui.small_button(label).on_hover_text("Its trigger phrases, hint and description").clicked() {
                if editing {
                    lib.editor = None;
                } else {
                    open_editor(lib, row, &current);
                }
            }
        });
    });
    // What it has / puts in.
    let (text, color) = if current.needs_no_triggers {
        ("needs no trigger words".to_string(), Palette::TEXT_DIM)
    } else if let Some(i) = index.filter(|_| usable > 0) {
        let summary = uses.get(i).cloned().unwrap_or_default();
        let text = if summary.is_empty() { format!("{usable} trigger phrases") } else { summary };
        (text, Palette::OK)
    } else if usable > 0 {
        let source = if row.saved.is_none() && !row.file_source.is_empty() {
            format!(" (from {})", row.file_source)
        } else {
            String::new()
        };
        (format!("{}{source}", plural_phrases(usable)), Palette::TEXT_DIM)
    } else if !unusable.is_empty() {
        ("its trigger is a whole description: Edit to split it into phrases".to_string(), Palette::WARN)
    } else {
        ("no trigger words yet: Edit and paste its description".to_string(), Palette::WARN)
    };
    ui.horizontal(|ui| {
        ui.add_space(26.0);
        ui.add(egui::Label::new(RichText::new(text).small().color(color)).wrap());
    });
    if !unusable.is_empty() && usable > 0 {
        ui.horizontal(|ui| {
            ui.add_space(26.0);
            let text = format!(
                "{} can not go in word for word: Edit to split it",
                plural(unusable.len(), "trigger", "triggers")
            );
            ui.label(RichText::new(text).small().color(Palette::WARN));
        });
    }
    if editing {
        editor_ui(ui, lib, used, index, id, events);
    }
    ui.add_space(3.0);
}

fn plural_phrases(n: usize) -> String {
    plural(n, "trigger phrase", "trigger phrases")
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn open_editor(lib: &mut LoraLibrary, row: &Row, current: &Lora) {
    let mut draft = current.clone();
    if draft.description.trim().is_empty() {
        draft.description = row.description.clone();
    }
    lib.editor = Some(Editor {
        key: row.key.clone(),
        triggers: draft.clean_triggers().join("\n"),
        draft,
        found: Vec::new(),
        asking: None,
        note: None,
    });
}

fn editor_ui(
    ui: &mut Ui,
    lib: &mut LoraLibrary,
    used: &mut [Lora],
    index: Option<usize>,
    id: &str,
    events: &mut Vec<LoraEvent>,
) {
    let Some(ed) = lib.editor.as_mut() else { return };
    egui::Frame::new()
        .fill(Palette::INPUT.gamma_multiply(0.5))
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::prop_row(ui, "Name", |ui| {
                ui.add(TextEdit::singleline(&mut ed.draft.name).id_salt((id, "lora-name")).desired_width(f32::INFINITY));
            });
            ui.checkbox(&mut ed.draft.needs_no_triggers, "Needs no trigger words (a speed or quality LoRA)");
            if !ed.draft.needs_no_triggers {
                ui.label(RichText::new("Trigger phrases, one per line, exactly as the LoRA expects them").small().color(Palette::TEXT_DIM));
                ui.add(
                    TextEdit::multiline(&mut ed.triggers)
                        .id_salt((id, "lora-triggers"))
                        .desired_rows(3)
                        .desired_width(f32::INFINITY)
                        .hint_text("causing her breasts to bounce up and down"),
                );
                let bad: Vec<String> = ed.triggers.lines().map(lora::clean_trigger).filter(|t| !t.is_empty() && !lora_words::usable(t)).collect();
                if !bad.is_empty() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} {} can not go into a prompt word for word (a placeholder, a/b choices or a whole paragraph).",
                                icons::WARN,
                                plural(bad.len(), "line", "lines")
                            ))
                            .small()
                            .color(Palette::WARN),
                        );
                        if ui.small_button("Split into phrases").on_hover_text("Read the phrases out of it").clicked() {
                            let mut lines: Vec<String> =
                                ed.triggers.lines().map(lora::clean_trigger).filter(|t| !t.is_empty() && lora_words::usable(t)).collect();
                            for b in &bad {
                                for p in lora_words::from_description(b) {
                                    if !lines.contains(&p) {
                                        lines.push(p);
                                    }
                                }
                            }
                            ed.triggers = lines.join("\n");
                        }
                    });
                }
                ui.label(RichText::new("Hint for Bonsai (optional): which phrase suits which movement").small().color(Palette::TEXT_DIM));
                ui.add(
                    TextEdit::singleline(&mut ed.draft.hint)
                        .id_salt((id, "lora-hint"))
                        .desired_width(f32::INFINITY)
                        .hint_text("jiggle for sways and turns, bounce for steps"),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Its description - paste the whole Civitai page or README; the trigger phrases are read out of it")
                        .small()
                        .color(Palette::TEXT_DIM),
                );
                ScrollArea::vertical().id_salt((id, "lora-desc-scroll")).max_height(110.0).show(ui, |ui| {
                    ui.add(
                        TextEdit::multiline(&mut ed.draft.description)
                            .id_salt((id, "lora-desc"))
                            .desired_rows(3)
                            .desired_width(f32::INFINITY)
                            .hint_text("Trigger words: ...  /  The woman <action>, causing her ..."),
                    );
                });
                ui.horizontal(|ui| {
                    let has_text = !ed.draft.description.trim().is_empty();
                    let find = ui.add_enabled(has_text, egui::Button::new(format!("{} Find triggers", icons::SEARCH)));
                    if find.on_hover_text("Read the trigger phrases out of the description (at once)").clicked() {
                        let have: Vec<String> = ed.triggers.lines().map(lora::clean_trigger).collect();
                        let found: Vec<(String, bool)> = lora_words::from_description(&ed.draft.description)
                            .into_iter()
                            .filter(|p| !have.contains(p))
                            .map(|p| (p, true))
                            .collect();
                        ed.note = Some(match found.len() {
                            0 => ("No new trigger phrases found: try Ask Bonsai".to_string(), Palette::TEXT_DIM),
                            n => (format!("Found {}: untick the ones you do not want, then Add", plural(n, "phrase", "phrases")), Palette::OK),
                        });
                        ed.found = found;
                    }
                    let ask = ui.add_enabled(has_text && ed.asking.is_none(), egui::Button::new(format!("{} Ask Bonsai", icons::THINK)));
                    if ask
                        .on_hover_text("Bonsai reads the description with High thinking and lists its trigger phrases (1-3 min, the GPU runs hot; only phrases from the text are kept)")
                        .clicked()
                    {
                        events.push(LoraEvent::Ask { name: ed.draft.name.clone(), description: ed.draft.description.clone() });
                    }
                    if ed.asking.is_some() {
                        ui.add(egui::Spinner::new().size(14.0).color(theme::accent(ui.ctx())));
                        ui.label(RichText::new("Bonsai is reading it...").small().color(Palette::TEXT_DIM));
                    }
                });
                if let Some((note, color)) = &ed.note {
                    ui.label(RichText::new(note).small().color(*color));
                }
                if !ed.found.is_empty() {
                    for (phrase, on) in ed.found.iter_mut() {
                        ui.checkbox(on, RichText::new(phrase.as_str()).color(Palette::TEXT));
                    }
                    if ui.button(format!("{} Add the ticked phrases", icons::ADD)).clicked() {
                        let mut lines: Vec<String> = ed.triggers.lines().map(lora::clean_trigger).filter(|t| !t.is_empty()).collect();
                        for (p, on) in ed.found.drain(..) {
                            if on && !lines.contains(&p) {
                                lines.push(p);
                            }
                        }
                        ed.triggers = lines.join("\n");
                        ed.note = None;
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let save = egui::Button::new(RichText::new(format!("{} Save", icons::SAVE)).strong());
                if ui.add(save).on_hover_text("Save it to your LoRAs (also used by bh3 --lora and MCP)").clicked() {
                    let mut l = ed.draft.clone();
                    l.triggers = ed.triggers.lines().map(lora::clean_trigger).filter(|t| !t.is_empty()).collect();
                    if let Some(i) = index {
                        used[i] = l.clone();
                    }
                    events.push(LoraEvent::Save(l));
                }
            });
        });
    if let Some(ed) = lib.editor.as_ref() {
        let name = ed.draft.name.clone();
        if lib.saved.find(&name).is_some() {
            ui.horizontal(|ui| {
                if lib.delete_armed.as_deref() == Some(name.as_str()) {
                    if ui.small_button(RichText::new("Delete it").color(Palette::ERR)).clicked() {
                        events.push(LoraEvent::Delete(name.clone()));
                        lib.delete_armed = None;
                    }
                    if ui.small_button("Keep").clicked() {
                        lib.delete_armed = None;
                    }
                } else if ui.small_button(format!("{} Delete the saved LoRA", icons::TRASH)).clicked() {
                    lib.delete_armed = Some(name);
                }
            });
        }
    }
}

/// Handle what the cards asked for.
pub fn apply(app: &mut AppState, events: Vec<LoraEvent>, hints: &[PathBuf]) {
    for event in events {
        match event {
            LoraEvent::Rescan => {
                let config = app.config.clone();
                app.loras.scan(&config, hints);
                let n = app.loras.files.len();
                app.toast(ToastKind::Info, format!("Found {} in ComfyUI's folders", plural(n, "LoRA", "LoRAs")));
            }
            LoraEvent::Save(l) => save(app, l),
            LoraEvent::Delete(name) => {
                let mut list = app.loras.saved.clone();
                if let Some(removed) = list.remove(&name) {
                    match list.save() {
                        Ok(()) => {
                            app.loras.saved = list;
                            app.loras.editor = None;
                            app.toast(ToastKind::Info, format!("Deleted the saved LoRA \"{}\"", removed.label()));
                        }
                        Err(e) => app.toast(ToastKind::Error, format!("Could not delete the LoRA: {e:#}")),
                    }
                }
            }
            LoraEvent::Ask { name, description } => {
                let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
                if stopped && !app.config.auto_start && app.status.install_ok {
                    app.send(Command::StartServer);
                }
                let params = lora_words::ask_params();
                let messages: Vec<ChatMessage> = lora_words::ask_messages(&name, &description);
                let id = app.submit(JobKind::Chat { messages, params });
                if let Some(ed) = app.loras.editor.as_mut() {
                    ed.asking = Some(id);
                    ed.note = None;
                }
            }
        }
    }
}

/// Save a LoRA to `loras.json` (replacing the saved one with its name) and update the copies in
/// both pages' forms.
fn save(app: &mut AppState, mut l: Lora) {
    l.name = l.name.split_whitespace().collect::<Vec<_>>().join(" ");
    l.triggers = l.clean_triggers();
    if l.name.is_empty() {
        app.toast(ToastKind::Warn, "Give the LoRA a name before saving it");
        return;
    }
    if l.triggers.is_empty() && !l.needs_no_triggers {
        app.toast(
            ToastKind::Warn,
            format!("Add the trigger phrases of \"{}\" (or tick \"needs no trigger words\")", l.name),
        );
        return;
    }
    if let Some(err) = &app.loras.error {
        let text = format!("Saved LoRAs could not be read ({err}): fix or delete loras.json first");
        app.toast(ToastKind::Error, text);
        return;
    }
    let mut list = app.loras.saved.clone();
    // The saved entry of the same file goes, whatever its old name.
    if !l.file.is_empty() {
        let old: Vec<String> = list
            .loras
            .iter()
            .filter(|s| !s.is_named(&l.name) && lora_scan::matches(&s.name, &s.file, &l.file))
            .map(|s| s.name.clone())
            .collect();
        for name in old {
            list.remove(&name);
        }
    }
    let replaced = list.upsert(l.clone());
    match list.save() {
        Ok(()) => {
            app.loras.saved = list;
            app.loras.editor = None;
            for spec in [app.write.spec_mut(), app.motion.spec_mut()] {
                for used in spec.loras.iter_mut() {
                    let same_file = !l.file.is_empty() && used.file == l.file;
                    if same_file || used.is_named(&l.name) {
                        *used = l.clone();
                    }
                }
            }
            let what = if replaced { "Updated" } else { "Saved" };
            app.toast(ToastKind::Info, format!("{what} the LoRA \"{}\"", l.name));
        }
        Err(e) => app.toast(ToastKind::Error, format!("Could not save the LoRA: {e:#}")),
    }
}

/// Bonsai's answer to Ask Bonsai.
pub fn on_event(app: &mut AppState, ev: &Event) {
    let Some(ed) = app.loras.editor.as_mut() else { return };
    let Some(asking) = ed.asking else { return };
    match ev {
        Event::ChatDone { id, result } if *id == asking => {
            ed.asking = None;
            if lora_words::ran_out(&result.content, &result.finish_reason) {
                let text = "Bonsai's thinking used every token before it answered: try again".to_string();
                ed.note = Some((text, Palette::WARN));
                return;
            }
            let (triggers, hint) = lora_words::parse_answer(&result.content, &ed.draft.description);
            let have: Vec<String> = ed.triggers.lines().map(lora::clean_trigger).collect();
            let new: Vec<(String, bool)> =
                triggers.into_iter().filter(|t| !have.contains(t)).map(|t| (t, true)).collect();
            if ed.draft.hint.trim().is_empty() && !hint.is_empty() {
                ed.draft.hint = hint;
            }
            ed.note = Some(match new.len() {
                0 => ("Bonsai found no new trigger phrases in the description".to_string(), Palette::TEXT_DIM),
                n => (
                    format!(
                        "Bonsai found {}: untick the ones you do not want, then Add",
                        plural(n, "phrase", "phrases")
                    ),
                    Palette::OK,
                ),
            });
            for f in new {
                if !ed.found.iter().any(|(p, _)| *p == f.0) {
                    ed.found.push(f);
                }
            }
        }
        Event::JobFailed { id, error } if *id == asking => {
            ed.asking = None;
            ed.note = Some((format!("Bonsai could not answer: {error}"), Palette::ERR));
        }
        Event::JobCancelled(id) if *id == asking => {
            ed.asking = None;
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_say_which_trigger_goes_where() {
        let jiggle = "causing her breasts to jiggle side to side";
        let bounce = "causing her breasts to bounce up and down";
        let mut form = RequestSpec {
            loras: vec![Lora::new("Breastplay", vec![jiggle.into(), bounce.into()], "")],
            action: "she jumps up and down".into(),
            ..RequestSpec::default()
        };
        assert_eq!(uses_of(&form), vec![format!("uses \"{bounce}\"")]);
        form.loras[0].needs_no_triggers = true;
        assert_eq!(uses_of(&form), vec!["needs no trigger words".to_string()]);
    }
}
