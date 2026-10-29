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
