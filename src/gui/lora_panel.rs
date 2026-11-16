//! The LoRAs ComfyUI has and the saved ones ([`LoraLibrary`], `AppState::loras`), for the Nodes
//! LoRA node's picker and the LoRAs workspace.
//!
//! - The choices are the LoRA files in ComfyUI's folders ([`bh3::lora_scan`]), each with the
//!   saved LoRA that belongs to it (`loras.json`), plus saved LoRAs without a file found
//!   ([`choices`]).
//! - A LoRA's state in one line ([`state_line`]): what it puts in, that it needs nothing, or that
//!   it has no usable trigger yet (then the LoRAs workspace edits it).

use std::collections::HashMap;
use std::path::PathBuf;

use bh3::config::AppConfig;
use bh3::lora::{self, Lora, LoraList};
use bh3::lora_scan::{self, FileFacts, LoraFile};
use bh3::lora_words;
use eframe::egui;

use super::app::{AppState, ToastKind};
use super::theme::Palette;

/// The LoRAs ComfyUI has and the saved ones.
#[derive(Default)]
pub struct LoraLibrary {
    /// `loras.json`.
    pub saved: LoraList,
    /// Why `loras.json` could not be read (then nothing is saved over it).
    pub error: Option<String>,
    loaded: bool,
    /// ComfyUI's LoRA folders and files, and what each file says (found once).
    dirs: Vec<PathBuf>,
    files: Vec<LoraFile>,
    facts: HashMap<PathBuf, FileFacts>,
    scanned: bool,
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

/// One choice: a file with its saved LoRA, or a saved LoRA without a file.
struct Row {
    name: String,
    file: Option<String>,
    saved: Option<Lora>,
    /// What the file and its sidecars name.
    file_words: Vec<String>,
    description: String,
}

fn rows(lib: &LoraLibrary) -> Vec<Row> {
    let mut out: Vec<Row> = lib
        .files
        .iter()
        .map(|f| {
            let saved = lib.saved_for(f).cloned();
            let facts = lib.facts.get(&f.path).cloned().unwrap_or_default();
            Row {
                name: saved.as_ref().map_or_else(|| f.pretty_name(), |s| s.name.clone()),
                file: Some(f.stem.clone()),
                saved,
                file_words: facts.triggers,
                description: facts.description,
            }
        })
        .collect();
    // Saved LoRAs whose file was not found.
    for l in &lib.saved.loras {
        let known = out.iter().any(|r| r.saved.as_ref().is_some_and(|s| s.is_named(&l.name)) || same(r, l));
        if !known {
            out.push(Row {
                name: l.label().to_string(),
                file: (!l.file.is_empty()).then(|| l.file.clone()),
                saved: lib.saved.find(&l.name).cloned(),
                file_words: Vec::new(),
                description: String::new(),
            });
        }
    }
    out
}

/// A LoRA is this row's.
fn same(row: &Row, l: &Lora) -> bool {
    match &row.file {
        Some(stem) => lora_scan::matches(&l.name, &l.file, stem),
        None => row.name.eq_ignore_ascii_case(l.label()),
    }
}

/// The LoRA of a row: the saved one (with its file), else one made from what the file names.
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

/// Every LoRA there is to pick (ComfyUI's files with their saved triggers, and saved LoRAs without
/// a file) - for the Nodes LoRA node's picker.
pub fn choices(lib: &LoraLibrary) -> Vec<Lora> {
    rows(lib).iter().map(lora_of).collect()
}

/// A LoRA's state in one line: what it puts in (or that it needs nothing, or has no usable trigger).
pub fn state_line(l: &Lora) -> (String, egui::Color32) {
    let usable = l.clean_triggers().into_iter().filter(|t| lora_words::usable(t)).count();
    if l.needs_no_triggers {
        ("needs no trigger words".to_string(), Palette::TEXT_DIM)
    } else if usable > 0 {
        (plural_phrases(usable), Palette::TEXT_DIM)
    } else if !l.clean_triggers().is_empty() {
        ("its trigger is a whole description: edit it on the LoRAs page".to_string(), Palette::WARN)
    } else {
        ("no trigger words yet: add them on the LoRAs page".to_string(), Palette::WARN)
    }
}

/// Read the saved LoRAs once (the LoRAs workspace).
pub fn load_saved(app: &mut AppState) {
    if let Some(err) = app.loras.load() {
        app.toast(ToastKind::Error, err);
    }
}

/// Read the saved LoRAs and ComfyUI's files the first time a picker needs them.
pub fn prepare(app: &mut AppState, hints: &[PathBuf]) {
    load_saved(app);
    if !app.loras.scanned {
        let config = app.config.clone();
        app.loras.scan(&config, hints);
    }
}

fn plural_phrases(n: usize) -> String {
    match n {
        1 => "1 trigger phrase".to_string(),
        n => format!("{n} trigger phrases"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_loras_without_a_file_are_choices_too() {
        let mut lib = LoraLibrary::default();
        lib.saved.upsert(Lora::new("Breastplay", vec!["causing her breasts to jiggle".into()], ""));
        let all = choices(&lib);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].name, "Breastplay");
        assert_eq!(state_line(&all[0]).0, "1 trigger phrase");
    }
}
