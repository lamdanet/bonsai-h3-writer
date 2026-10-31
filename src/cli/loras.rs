//! `bh3 loras ...`: the saved LoRAs and their trigger words (see [`crate::lora`]). `--lora NAME`
//! on `write` / `fix` / `lint` (MCP: `loras`) asks Bonsai for a LoRA's triggers word for word and
//! checks that the prompt holds them.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde::Serialize;

use super::{print_json, print_line, CliError, CliResult, Ctx, EXIT_OK};
use crate::lora::{self, Lora, LoraList};

#[derive(Debug, Subcommand)]
pub(super) enum LorasCmd {
    /// The saved LoRAs and their trigger words
    List,
    /// One saved LoRA and the request line it adds
    Show(NameArgs),
    /// Save a LoRA (replaces the saved one with the same name)
    Add(AddArgs),
    /// Delete a saved LoRA
    Remove(NameArgs),
    /// Print the path of loras.json
    Path,
    /// The LoRA files in ComfyUI's folders, the saved LoRA of each and the trigger words their
    /// files name
    Found,
    /// The trigger phrases in a LoRA's description (its Civitai page), read from a file or stdin
    Triggers(TriggersArgs),
}

#[derive(Debug, Args)]
pub(super) struct TriggersArgs {
    /// Text file with the description [default: stdin]
    #[arg(long, value_name = "PATH")]
    file: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(super) struct NameArgs {
    /// Name of the LoRA (any case)
    #[arg(value_name = "NAME")]
    name: String,
}

#[derive(Debug, Args)]
pub(super) struct AddArgs {
    /// Name of the LoRA, e.g. "Wind"
    #[arg(value_name = "NAME")]
    name: String,
    /// A trigger phrase the prompt must hold word for word, repeatable
    #[arg(long = "trigger", value_name = "TEXT", required = true)]
    triggers: Vec<String>,
    /// How to use it, for Bonsai (one sentence), e.g. "tie the movement to her footsteps"
    #[arg(long, value_name = "TEXT")]
    hint: Option<String>,
}

pub(super) fn cmd_loras(ctx: &Ctx, cmd: &LorasCmd) -> CliResult {
    match cmd {
        LorasCmd::List => loras_list(ctx),
        LorasCmd::Show(args) => loras_show(ctx, args),
        LorasCmd::Add(args) => loras_add(ctx, args),
        LorasCmd::Remove(args) => loras_remove(ctx, args),
        LorasCmd::Found => loras_found(ctx),
        LorasCmd::Triggers(args) => loras_triggers(ctx, args),
        LorasCmd::Path => {
            print_line(&lora::list_path().display().to_string());
            Ok(EXIT_OK)
        }
    }
}

/// The saved LoRAs; a broken loras.json is an error (so nothing overwrites it).
pub(super) fn load_saved() -> Result<LoraList, CliError> {
    let path = lora::list_path();
    LoraList::load_from(&path)
        .map_err(|e| CliError::fail(format!("{e:#} - fix the file or delete it ({})", path.display())))
}

/// The saved LoRAs called `names`; unknown names are a usage error.
pub(super) fn resolve(names: &[String]) -> Result<Vec<Lora>, CliError> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    load_saved()?.resolve(names).map_err(|unknown| {
        let quoted: Vec<String> = unknown.iter().map(|n| format!("'{n}'")).collect();
        CliError::usage(format!(
            "no saved LoRA {}: `bh3 loras list` shows them, `bh3 loras add <NAME> --trigger <TEXT>` saves one",
            quoted.join(", ")
        ))
    })
}

#[derive(Debug, Serialize)]
struct LoraJson<'a> {
    #[serde(flatten)]
    lora: &'a Lora,
    /// The line it adds to a request.
    request_line: Option<String>,
}

impl<'a> LoraJson<'a> {
    fn new(lora: &'a Lora) -> Self {
        Self { lora, request_line: lora::request_line(lora) }
    }
}

#[derive(Debug, Serialize)]
struct ListJson<'a> {
    path: PathBuf,
    loras: Vec<LoraJson<'a>>,
}

/// `Wind: "hair blowing in the wind"; "dress fluttering"` (+ the hint on the next line).
fn lora_text(l: &Lora) -> String {
    let triggers: Vec<String> = l.clean_triggers().iter().map(|t| format!("\"{t}\"")).collect();
    let triggers = if triggers.is_empty() { "(no trigger words)".to_string() } else { triggers.join("; ") };
    let mut text = format!("{}: {triggers}", l.label());
    if !l.hint.trim().is_empty() {
        text.push_str(&format!("\n    hint: {}", l.hint.trim()));
    }
    text
}

fn loras_list(ctx: &Ctx) -> CliResult {
    let list = load_saved()?;
    if ctx.json {
        print_json(&ListJson { path: lora::list_path(), loras: list.loras.iter().map(LoraJson::new).collect() })?;
        return Ok(EXIT_OK);
    }
    if list.loras.is_empty() {
        print_line("No saved LoRAs yet: bh3 loras add <NAME> --trigger \"<words>\" [--trigger ...] [--hint \"...\"]");
    } else {
        print_line(&list.loras.iter().map(lora_text).collect::<Vec<_>>().join("\n"));
    }
    Ok(EXIT_OK)
}

fn find(list: &LoraList, name: &str) -> Result<Lora, CliError> {
    list.find(name)
        .cloned()
        .ok_or_else(|| CliError::usage(format!("no saved LoRA '{}' - see `bh3 loras list`", name.trim())))
}

fn loras_show(ctx: &Ctx, args: &NameArgs) -> CliResult {
    let l = find(&load_saved()?, &args.name)?;
    if ctx.json {
        print_json(&LoraJson::new(&l))?;
    } else {
        let line = lora::request_line(&l).unwrap_or_else(|| "(none: it has no trigger words)".into());
        print_line(&format!("{}\nRequest line: {line}", lora_text(&l)));
    }
    Ok(EXIT_OK)
}

fn loras_add(ctx: &Ctx, args: &AddArgs) -> CliResult {
    let name = args.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(CliError::usage("the LoRA needs a name"));
    }
    let l = Lora::new(name, args.triggers.clone(), args.hint.clone().unwrap_or_default().trim());
    let l = Lora { triggers: l.clean_triggers(), ..l };
    if l.triggers.is_empty() {
        return Err(CliError::usage("--trigger is empty: give the words that trigger the LoRA"));
    }
    let mut list = load_saved()?;
    let replaced = list.upsert(l.clone());
    list.save().map_err(CliError::from)?;
    if ctx.json {
        print_json(&serde_json::json!({ "lora": LoraJson::new(&l), "replaced": replaced }))?;
    } else {
        let what = if replaced { "Updated" } else { "Saved" };
        print_line(&format!("{what} {}", lora_text(&l)));
    }
    Ok(EXIT_OK)
}

fn loras_remove(ctx: &Ctx, args: &NameArgs) -> CliResult {
    let mut list = load_saved()?;
    let removed = list
        .remove(&args.name)
        .ok_or_else(|| CliError::usage(format!("no saved LoRA '{}' - see `bh3 loras list`", args.name.trim())))?;
    list.save().map_err(CliError::from)?;
    if ctx.json {
        print_json(&serde_json::json!({ "removed": removed }))?;
    } else {
        print_line(&format!("Deleted the LoRA {}", removed.label()));
    }
    Ok(EXIT_OK)
}

#[derive(Debug, Serialize)]
struct FoundJson {
    path: PathBuf,
    /// The saved LoRA that belongs to the file.
    saved: Option<String>,
    triggers: Vec<String>,
    /// Trigger words the file or its sidecar files name.
    file_triggers: Vec<String>,
    file_triggers_from: String,
}

fn loras_found(ctx: &Ctx) -> CliResult {
    let cfg = crate::config::AppConfig::load();
    let dirs = crate::lora_scan::dirs_for(&cfg, &[]);
    let saved = LoraList::load();
    let mut rows = Vec::new();
    for f in crate::lora_scan::list_files(&dirs) {
        let own = saved.loras.iter().find(|l| crate::lora_scan::matches(&l.name, &l.file, &f.stem));
        let facts = crate::lora_scan::file_facts(&f.path);
        rows.push(FoundJson {
            path: f.path.clone(),
            saved: own.map(|l| l.name.clone()),
            triggers: own.map(Lora::clean_triggers).unwrap_or_default(),
            file_triggers: facts.triggers,
            file_triggers_from: facts.source,
        });
    }
    if ctx.json {
        print_json(&serde_json::json!({ "folders": dirs, "loras": rows }))?;
        return Ok(EXIT_OK);
    }
    if dirs.is_empty() {
        print_line("No ComfyUI LoRA folder found: add one with lora_dirs in the settings file");
        return Ok(EXIT_OK);
    }
    let mut lines: Vec<String> = dirs.iter().map(|d| format!("Folder: {}", d.display())).collect();
    for r in &rows {
        let name = r.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let state = match (&r.saved, r.triggers.is_empty(), r.file_triggers.is_empty()) {
            (Some(s), false, _) => format!("saved as {s}: {}", quoted(&r.triggers)),
            (_, _, false) => format!("found in {}: {}", r.file_triggers_from, quoted(&r.file_triggers)),
            _ => "no trigger words yet: paste its description (bh3 loras triggers)".to_string(),
        };
        lines.push(format!(
            "{name}
    {state}"
        ));
    }
    print_line(&lines.join(
        "
",
    ));
    Ok(EXIT_OK)
}

fn quoted(triggers: &[String]) -> String {
    triggers.iter().map(|t| format!("\"{t}\"")).collect::<Vec<_>>().join("; ")
}

fn loras_triggers(ctx: &Ctx, args: &TriggersArgs) -> CliResult {
    let text = match &args.file {
        Some(path) => std::fs::read_to_string(path)
            .map_err(|e| CliError::usage(format!("cannot read {}: {e}", path.display())))?,
        None => {
            let mut text = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)
                .map_err(|e| CliError::fail(format!("cannot read stdin: {e}")))?;
            text
        }
    };
    let found = crate::lora_words::from_description(&text);
    if ctx.json {
        print_json(&serde_json::json!({ "triggers": found }))?;
    } else if found.is_empty() {
        print_line("No trigger words found in the text");
    } else {
        print_line(&found.join(
            "
",
        ));
    }
    Ok(EXIT_OK)
}
