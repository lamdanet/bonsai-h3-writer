//! `bh3 models ...` and `bh3 runtime ...`: the app's own model and server files, so Bonsai runs
//! without the Bonsai-demo folder (see [`crate::runtime`]).
//!
//! - Model files chosen with `models use <file.gguf>` stay where they are; only the path is saved
//!   (`runtime.model`, `runtime.mmproj`, `runtime.server_exe` in the config).
//! - Downloads print progress on stderr; the first Ctrl+C cancels and keeps the `.part` file, so
//!   the same command continues where it stopped (exit 130).

use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Instant;

use clap::{Args, Subcommand};
use serde::Serialize;

use super::{
    absolute, config, console, eprint_line, load_config_strict, print_json, print_line, CliError, CliResult, Ctx,
    InstallJson, ServerActionJson, Source, StartArgs, CANCEL, EXIT_OK,
};
use crate::config::AppConfig;
use crate::runtime::{
    self, Backend, BackendChoice, CatalogModel, ImportMode, InstalledBuild, InstalledModel, ModelChoice, ModelSource,
    RuntimeTask, TaskOutcome, TaskProgress,
};
use crate::server::{self, BonsaiInstall, ServerState};

#[derive(Debug, Subcommand)]
pub(super) enum ModelsCmd {
    /// Models on this PC (the app's models folder and the one in use) and the catalog
    List,
    /// Download a catalog model (see `bh3 models list`) or hf:<owner>/<repo>/<file.gguf>
    Download(DownloadArgs),
    /// Copy (or --move) the server build, model and projector of a Bonsai-demo folder into the app, then use them
    Import(ImportArgs),
    /// Use a model: an installed id, or any .gguf on this PC (used where it is - nothing is copied); `none` = back to bonsai_dir
    Use(UseArgs),
    /// Switch between Bonsai (the Bonsai-demo folder) and the models used before, restarting a running server; no NAME: list them
    #[command(after_help = SWITCH_EXAMPLES)]
    Switch(SwitchArgs),
    /// Delete a downloaded or imported model (only files in the app's models folder)
    Remove(RemoveArgs),
    /// The model of each task: describe pictures and refine prompts may use another model than writing; no TASK: list them
    #[command(after_help = TASK_EXAMPLES)]
    Task(TaskArgs),
}

const TASK_EXAMPLES: &str = "\
Examples:
  bh3 models task                         the model of each task
  bh3 models task describe \"D:\\models\\Bonsai-27B-PQ2_0.gguf\" --mmproj \"D:\\models\\mmproj-Q8_0.gguf\"
  bh3 models task describe bonsai         a model used before (a unique start of its name is enough)
  bh3 models task refine same             refine with the writing model again
  bh3 models task write qwen              the writing model (like `bh3 models switch qwen`)
The app switches the model server to a task's own model for that task's jobs (describing pictures and
video shots; a fix) and back to the writing model for writing and chat. Each switch loads the other model.";

#[derive(Debug, Args)]
pub(super) struct TaskArgs {
    /// write, describe or refine
    #[arg(value_name = "TASK")]
    task: Option<String>,
    /// A model used before (name or a unique start of it), a .gguf file, or `same` (the writing model)
    #[arg(value_name = "NAME|FILE.gguf|same")]
    model: Option<String>,
    /// Vision projector for a .gguf file [default: the one next to it]; describing needs one
    #[arg(long, value_name = "FILE")]
    mmproj: Option<PathBuf>,
}

#[derive(Debug, Args)]
pub(super) struct DownloadArgs {
    /// Catalog id (27b-ptq1, 27b-pq2, 9b-ptq1, 4b-ptq1, 2b-ptq1) or hf:<owner>/<repo>/<file.gguf>
    #[arg(value_name = "ID|hf:REPO/FILE")]
    spec: String,
    /// Vision projector file of the same repo [default: the catalog's; none for others]; `none` = no projector
    #[arg(long, value_name = "FILE")]
    mmproj: Option<String>,
    /// Use the model when the download is done
    #[arg(long = "use")]
    use_it: bool,
}

#[derive(Debug, Args)]
pub(super) struct ImportArgs {
    /// The Bonsai-demo folder (read: bin\<backend>\, models\..., scripts\webui-config.json)
    #[arg(value_name = "BONSAI_DEMO_DIR")]
    dir: PathBuf,
    /// Move the files instead of copying them (the Bonsai-demo folder can no longer start them)
    #[arg(long = "move")]
    move_files: bool,
    /// Only import; keep the current settings
    #[arg(long)]
    no_use: bool,
}

#[derive(Debug, Args)]
pub(super) struct UseArgs {
    /// Model id from `bh3 models list`, a path to a .gguf (used where it is), or `none`
    #[arg(value_name = "ID|FILE.gguf|none")]
    model: String,
    /// Vision projector (*mmproj*.gguf) [default: the one next to the model]; `none` = no image input
    #[arg(long, value_name = "FILE|none")]
    mmproj: Option<String>,
    /// llama-server.exe to start [default: the server build in the app, else the one of bonsai_dir]
    #[arg(long, value_name = "EXE")]
    server: Option<PathBuf>,
}

const SWITCH_EXAMPLES: &str = "\
Examples:
  bh3 models switch               list the choices (* = in use) with speed and memory notes
  bh3 models switch qwen          Qwen3.8 27B Q4 (a unique start of a name is enough)
  bh3 models switch bonsai        back to the Bonsai-demo folder
  bh3 models switch qwen3.8-27b-q4 --wait
The choices are \"Bonsai\" (the Bonsai-demo folder, when it is set and usable) and every model chosen
before with `bh3 models use`, the app's Models area or the top bar (remembered in the config; one whose
file is gone is not offered). A running model server is restarted with the new model (like `bh3 restart`);
a stopped one uses it on its next start.";

#[derive(Debug, Args)]
pub(super) struct SwitchArgs {
    /// "bonsai", a name or catalog id from the list, a model file name, or a unique start of one ("qwen")
    #[arg(value_name = "NAME")]
    name: Option<String>,
    /// When the running model is restarted: wait until the new model is loaded (exit 3 when the start fails)
    #[arg(long)]
    wait: bool,
}

#[derive(Debug, Args)]
pub(super) struct RemoveArgs {
    /// Model id from `bh3 models list`
    #[arg(value_name = "ID")]
    id: String,
    /// Also when it is the model in use (the setting is cleared)
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Subcommand)]
pub(super) enum RuntimeCmd {
    /// The server build in use, the builds in the app, which build suits this PC, storage and free space
    Show,
    /// Download the llama-server build (PrismML's llama.cpp fork) and use it
    Download(RuntimeDownloadArgs),
    /// Download ffmpeg + ffprobe for the model's video input (the app puts them on the server's PATH)
    Ffmpeg(RuntimeFfmpegArgs),
}

#[derive(Debug, Args)]
pub(super) struct RuntimeFfmpegArgs {
    /// Download again even when they are there
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
pub(super) struct RuntimeDownloadArgs {
    /// Build: cuda-13.3, cuda-12.4, vulkan or cpu [default: picked from nvidia-smi]
    #[arg(long, value_name = "BACKEND", value_parser = parse_backend)]
    backend: Option<Backend>,
    /// Only download; keep the current settings
    #[arg(long)]
    no_use: bool,
}

fn parse_backend(text: &str) -> Result<Backend, String> {
    Backend::from_id(text).ok_or_else(|| format!("use cuda-13.3, cuda-12.4, vulkan or cpu (not '{text}')"))
}

// ---------------------------------------------------------------------------------------------

pub(super) fn cmd_models(ctx: &Ctx, cmd: &ModelsCmd) -> CliResult {
    match cmd {
        ModelsCmd::List => models_list(ctx),
        ModelsCmd::Download(args) => models_download(ctx, args),
        ModelsCmd::Import(args) => models_import(ctx, args),
        ModelsCmd::Use(args) => models_use(ctx, args),
        ModelsCmd::Switch(args) => models_switch(ctx, args),
        ModelsCmd::Remove(args) => models_remove(ctx, args),
        ModelsCmd::Task(args) => models_task(ctx, args),
    }
}

/// One task's model for `models task`.
#[derive(Debug, Serialize)]
struct ModelTaskJson {
    task: config::ModelTask,
    /// Short name of the model ("Bonsai 2 27B PQ2"); for write the chosen model.
    label: String,
    /// The task's own model file (`None`: the writing model does it).
    model: Option<PathBuf>,
    mmproj: Option<PathBuf>,
}

fn task_report(cfg: &config::AppConfig) -> Vec<ModelTaskJson> {
    let write = runtime::model_name(cfg, None).to_string();
    config::ModelTask::ALL
        .into_iter()
        .map(|task| match cfg.runtime.model_for(task) {
            Some(own) => ModelTaskJson {
                task,
                label: runtime::model_file_label(
                    &own.model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                ),
                model: Some(own.model.clone()),
                mmproj: own.mmproj.clone(),
            },
            None if task == config::ModelTask::Write => ModelTaskJson {
                task,
                label: write.clone(),
                model: cfg.runtime.model.clone().filter(|_| cfg.runtime.is_active()),
                mmproj: cfg.runtime.mmproj.clone().filter(|_| cfg.runtime.is_active()),
            },
            None => ModelTaskJson { task, label: format!("{write} (same as write)"), model: None, mmproj: None },
        })
        .collect()
}

fn print_tasks(ctx: &Ctx, cfg: &config::AppConfig) -> CliResult {
    let report = task_report(cfg);
    if ctx.json {
        print_json(&report)?;
    } else {
        let lines: Vec<String> = report.iter().map(|t| format!("{:<18} {}", t.task.label(), t.label)).collect();
        print_line(&lines.join("\n"));
    }
    Ok(EXIT_OK)
}

fn models_task(ctx: &Ctx, args: &TaskArgs) -> CliResult {
    let Some(task_name) = args.task.as_deref() else { return print_tasks(ctx, ctx.config()) };
    let task = config::ModelTask::ALL
        .into_iter()
        .find(|t| t.id().eq_ignore_ascii_case(task_name.trim()))
        .ok_or_else(|| CliError::usage(format!("TASK is write, describe or refine (not '{task_name}')")))?;
    let Some(name) = args.model.as_deref().map(str::trim) else { return print_tasks(ctx, ctx.config()) };
    if task == config::ModelTask::Write {
        return models_switch(ctx, &SwitchArgs { name: Some(name.to_string()), wait: false });
    }
    let mut cfg = load_config_strict()?;
    let chosen = if name.eq_ignore_ascii_case("same") {
        None
    } else {
        let models = runtime::task_models(&cfg);
        let (model, mmproj) = match runtime::find_task_model(&models, name) {
            Some(found) => (found.model.clone(), found.mmproj.clone()),
            None => {
                let path = absolute(Path::new(name));
                if !path.is_file() || !path.to_string_lossy().to_ascii_lowercase().ends_with(".gguf") {
                    return Err(CliError::usage(format!(
                        "'{name}' is neither a model used before (`bh3 models switch`) nor an existing .gguf file"
                    )));
                }
                let found = runtime::describe_model(&path, Some(&runtime::models_dir(&cfg)));
                (found.path, found.mmproj)
            }
        };
        let mmproj = match &args.mmproj {
            Some(m) if !m.is_file() => return Err(CliError::usage(format!("{} does not exist", m.display()))),
            Some(m) => Some(absolute(m)),
            None => mmproj,
        };
        if task == config::ModelTask::Describe && mmproj.is_none() {
            return Err(CliError::usage(format!(
                "{} has no vision projector next to it: describing needs one (--mmproj <file>)",
                model.display()
            )));
        }
        cfg.runtime.remember(&model, mmproj.as_deref());
        Some(config::RememberedModel { model, mmproj })
    };
    if let Some(slot) = cfg.runtime.task_slot(task) {
        *slot = chosen;
    }
    cfg.save_to(&config::config_path()).map_err(CliError::from)?;
    if !ctx.json {
        print_line("Saved; the app uses it from the next job of that task (restart the app if it runs).");
    }
    print_tasks(ctx, &cfg)
}

pub(super) fn cmd_runtime(ctx: &Ctx, cmd: &RuntimeCmd) -> CliResult {
    match cmd {
        RuntimeCmd::Show => runtime_show(ctx),
        RuntimeCmd::Download(args) => runtime_download(ctx, args),
        RuntimeCmd::Ffmpeg(args) => runtime_ffmpeg(ctx, args),
    }
}

#[derive(Debug, Serialize)]
struct ModelJson {
    #[serde(flatten)]
    model: InstalledModel,
    active: bool,
}

#[derive(Debug, Serialize)]
struct CatalogJson {
    #[serde(flatten)]
    model: &'static CatalogModel,
    installed: bool,
    total_bytes: u64,
}

#[derive(Debug, Serialize)]
struct ListJson {
    models_dir: PathBuf,
    free_bytes: Option<u64>,
    /// The model in use (`runtime.model`), also one outside the models folder.
    active_model: Option<PathBuf>,
    active_mmproj: Option<PathBuf>,
    installed: Vec<ModelJson>,
    catalog: Vec<CatalogJson>,
}

/// Models in the app's folder, plus the one in use when it lives elsewhere.
fn known_models(cfg: &AppConfig) -> Vec<InstalledModel> {
    let dir = runtime::models_dir(cfg);
    let mut models = runtime::scan_models(&dir);
    if let Some(active) = cfg.runtime.model.as_ref().filter(|m| m.is_file()) {
        if !models.iter().any(|m| runtime::same_file(&m.path, active)) {
            models.push(runtime::describe_model(active, Some(&dir)));
        }
    }
    models
}

fn is_active(cfg: &AppConfig, path: &Path) -> bool {
    cfg.runtime.model.as_deref().is_some_and(|m| runtime::same_file(m, path))
}

fn models_list(ctx: &Ctx) -> CliResult {
    let cfg = ctx.config();
    let dir = runtime::models_dir(cfg);
    let installed: Vec<ModelJson> =
        known_models(cfg).into_iter().map(|m| ModelJson { active: is_active(cfg, &m.path), model: m }).collect();
    let catalog = runtime::CATALOG
        .iter()
        .map(|m| CatalogJson {
            installed: installed.iter().any(|i| i.model.catalog_id == Some(m.id) && i.model.managed),
            total_bytes: m.total_bytes(),
            model: m,
        })
        .collect();
    let report = ListJson {
        free_bytes: runtime::free_space(&dir),
        models_dir: dir,
        active_model: cfg.runtime.model.clone(),
        active_mmproj: cfg.runtime.mmproj.clone(),
        installed,
        catalog,
    };
    if ctx.json {
        print_json(&report)?;
        return Ok(EXIT_OK);
    }
    let mut lines = vec![format!(
        "Models folder: {}{}",
        report.models_dir.display(),
        report.free_bytes.map(|f| format!(" ({} free)", runtime::fmt_bytes(f))).unwrap_or_default()
    )];
    if report.installed.is_empty() {
        lines.push("  no models yet: `bh3 models download 27b-ptq1` or `bh3 models use <file.gguf>`".into());
    }
    for m in &report.installed {
        let mark = if m.active { "*" } else { " " };
        let vision = match &m.model.mmproj {
            Some(p) => format!("+ {}", file_name(p)),
            None => "no projector".to_string(),
        };
        let place = if m.model.managed { String::new() } else { format!(" [in place: {}]", m.model.path.display()) };
        lines.push(format!("{mark} {:<52} {:>8}  {vision}{place}", m.model.id, runtime::fmt_bytes(m.model.bytes)));
    }
    lines.push(String::new());
    lines.push("Catalog (bh3 models download <ID>):".into());
    for c in &report.catalog {
        let state = if c.installed { "installed" } else { "" };
        lines.push(format!(
            "  {:<10} {:<36} {:>8}  {state}",
            c.model.id,
            c.model.title,
            runtime::fmt_bytes(c.total_bytes)
        ));
    }
    lines.push("Any other: bh3 models download hf:<owner>/<repo>/<file.gguf> [--mmproj <file>]".into());
    print_line(&lines.join("\n"));
    Ok(EXIT_OK)
}

/// Prints task progress on stderr: one updated line on a terminal, else a line every few seconds.
struct ProgressPrinter {
    quiet: bool,
    terminal: bool,
    last: Option<Instant>,
    last_file: String,
    width: usize,
}

impl ProgressPrinter {
    fn new(quiet: bool) -> Self {
        Self { quiet, terminal: std::io::stderr().is_terminal(), last: None, last_file: String::new(), width: 0 }
    }

    fn show(&mut self, p: &TaskProgress) {
        if self.quiet {
            return;
        }
        let new_file = p.file != self.last_file;
        let every = if self.terminal { 0.25 } else { 5.0 };
        if !new_file && self.last.is_some_and(|t| t.elapsed().as_secs_f64() < every) {
            return;
        }
        self.last = Some(Instant::now());
        let percent = if p.total > 0 { format!("{:>3.0}% ", p.fraction() * 100.0) } else { String::new() };
        let files = if p.files > 1 { format!(" ({}/{})", p.file_index, p.files) } else { String::new() };
        let line = format!("{} {}{files}: {percent}{}", p.phase, p.file, p.line());
        if self.terminal {
            if new_file && self.width > 0 {
                eprintln!();
            }
            let pad = self.width.saturating_sub(line.chars().count());
            eprint!("\r{line}{}", " ".repeat(pad));
            self.width = line.chars().count();
        } else {
            eprint_line(&line);
        }
        self.last_file = p.file.clone();
    }

    fn finish(&mut self) {
        if self.terminal && self.width > 0 {
            eprintln!();
            self.width = 0;
        }
    }
}

/// Run a task in the foreground with progress on stderr; Ctrl+C cancels (exit 130).
fn run_with_progress(ctx: &Ctx, task: &RuntimeTask, cfg: &AppConfig) -> Result<TaskOutcome, CliError> {
    console::install();
    ctx.note(format!("{}...", task.title()));
    let mut printer = ProgressPrinter::new(ctx.quiet);
    let result = runtime::run_task(task, cfg, &CANCEL, &mut |p| printer.show(p));
    printer.finish();
    match result {
        Ok(outcome) => {
            for note in &outcome.notes {
                ctx.warn(note);
            }
            Ok(outcome)
        }
        Err(e) if e.downcast_ref::<runtime::Cancelled>().is_some() || super::cancelled() => Err(CliError::cancelled(
            "cancelled (Ctrl+C): a partial download is kept - run the same command again to continue",
        )),
        Err(e) => Err(CliError::fail(format!("{e:#}"))),
    }
}

#[derive(Debug, Serialize)]
struct TaskJson {
    task: String,
    #[serde(flatten)]
    outcome: TaskOutcome,
    /// The settings now use the result.
    used: bool,
    install: Option<InstallJson>,
}

/// Save the config and describe the install it gives.
fn save_and_describe(cfg: &AppConfig) -> Result<BonsaiInstall, CliError> {
    cfg.save_to(&config::config_path()).map_err(CliError::from)?;
    Ok(BonsaiInstall::from_runtime(cfg))
}

fn print_task(ctx: &Ctx, report: &TaskJson, install: Option<&BonsaiInstall>) -> CliResult {
    if ctx.json {
        print_json(report)?;
    } else {
        let mut text = report.outcome.message.clone();
        if let Some(install) = install {
            text.push_str(&format!("\n{}", install.summary()));
        }
        print_line(&text);
    }
    if let Some(install) = install {
        for problem in install.problems() {
            ctx.warn(problem);
        }
    }
    Ok(EXIT_OK)
}

fn models_download(ctx: &Ctx, args: &DownloadArgs) -> CliResult {
    let source =
        ModelSource::parse(&args.spec, args.mmproj.as_deref()).map_err(|e| CliError::usage(format!("{e:#}")))?;
    let mut cfg = load_config_strict()?;
    let task = RuntimeTask::DownloadModel(source);
    let outcome = run_with_progress(ctx, &task, &cfg)?;
    let mut install = None;
    if args.use_it {
        if let Some(model) = outcome.model.clone() {
            cfg.runtime.use_model(model, outcome.mmproj.clone());
        }
        install = Some(save_and_describe(&cfg)?);
    } else if let Some(model) = &outcome.model {
        ctx.note(format!("Use it with `bh3 models use \"{}\"`.", model.display()));
    }
    let report = TaskJson {
        task: task.title(),
        used: install.is_some(),
        install: install.as_ref().map(|i| InstallJson::of(i, Some(Source::Runtime))),
        outcome,
    };
    print_task(ctx, &report, install.as_ref())
}

fn models_import(ctx: &Ctx, args: &ImportArgs) -> CliResult {
    let dir = absolute(&args.dir);
    let mut cfg = load_config_strict()?;
    let mode = if args.move_files { ImportMode::Move } else { ImportMode::Copy };
    let plan = runtime::plan_import(&dir, &cfg).map_err(CliError::from)?;
    ctx.note(format!("{} file(s), {} in all.", plan.items.len(), runtime::fmt_bytes(plan.bytes)));
    let task = RuntimeTask::Import { dir, mode };
    let outcome = run_with_progress(ctx, &task, &cfg)?;
    let mut install = None;
    if !args.no_use {
        if outcome.server_exe.is_some() {
            cfg.runtime.server_exe = outcome.server_exe.clone();
        }
        if let Some(model) = outcome.model.clone() {
            cfg.runtime.use_model(model, outcome.mmproj.clone());
        }
        install = Some(save_and_describe(&cfg)?);
    }
    let report = TaskJson {
        task: task.title(),
        used: install.is_some(),
        install: install.as_ref().map(|i| InstallJson::of(i, Some(Source::Runtime))),
        outcome,
    };
    print_task(ctx, &report, install.as_ref())
}

#[derive(Debug, Serialize)]
struct UseJson {
    model: Option<PathBuf>,
    mmproj: Option<PathBuf>,
    server_exe: Option<PathBuf>,
    /// The Bonsai-demo folder is used again (`models use none`).
    bonsai_dir: Option<PathBuf>,
    install: Option<InstallJson>,
}

fn models_use(ctx: &Ctx, args: &UseArgs) -> CliResult {
    let mut cfg = load_config_strict()?;
    if let Some(server) = &args.server {
        let exe = absolute(server);
        if !exe.is_file() {
            return Err(CliError::usage(format!("{} does not exist", exe.display())));
        }
        cfg.runtime.server_exe = Some(exe);
    }
    if args.model.trim().eq_ignore_ascii_case("none") {
        cfg.runtime.model = None;
        cfg.runtime.mmproj = None;
        cfg.save_to(&config::config_path()).map_err(CliError::from)?;
        let report =
            UseJson { model: None, mmproj: None, server_exe: None, bonsai_dir: cfg.bonsai_dir.clone(), install: None };
        if ctx.json {
            print_json(&report)?;
        } else {
            print_line(&match &cfg.bonsai_dir {
                Some(dir) => format!("The app runtime is off: Bonsai starts from {} again.", dir.display()),
                None => "The app runtime is off (no Bonsai-demo folder is set either).".to_string(),
            });
        }
        return Ok(EXIT_OK);
    }
    let models = known_models(&cfg);
    let model = match runtime::find_model(&models, &args.model) {
        Some(m) => m.clone(),
        None => {
            let path = absolute(Path::new(args.model.trim()));
            if !path.is_file() {
                return Err(CliError::usage(format!(
                    "'{}' is neither a model of `bh3 models list` nor an existing .gguf file",
                    args.model
                )));
            }
            if !path.to_string_lossy().to_ascii_lowercase().ends_with(".gguf") {
                return Err(CliError::usage(format!("{} is not a .gguf file", path.display())));
            }
            runtime::describe_model(&path, Some(&runtime::models_dir(&cfg)))
        }
    };
    let mmproj = match args.mmproj.as_deref().map(str::trim) {
        Some(m) if m.eq_ignore_ascii_case("none") => None,
        Some(m) => {
            let path = absolute(Path::new(m));
            if !path.is_file() {
                return Err(CliError::usage(format!("{} does not exist", path.display())));
            }
            Some(path)
        }
        None => model.mmproj.clone(),
    };
    if mmproj.is_none() {
        ctx.warn(
            "no vision projector (*mmproj*.gguf) next to the model: image input is off (add one with --mmproj <file>)",
        );
    }
    cfg.runtime.use_model(model.path.clone(), mmproj.clone());
    let install = save_and_describe(&cfg)?;
    if install.server_exe.is_none() {
        let choice = runtime::detect_backend();
        ctx.warn(format!(
            "no llama-server build yet: `bh3 runtime download` gets the {} build ({}); {}",
            choice.backend.label(),
            runtime::fmt_bytes(choice.backend.download_bytes()),
            choice.reason
        ));
    }
    let report = UseJson {
        model: Some(model.path.clone()),
        mmproj,
        server_exe: install.server_exe.clone(),
        bonsai_dir: None,
        install: Some(InstallJson::of(&install, Some(Source::Runtime))),
    };
    if ctx.json {
        print_json(&report)?;
    } else {
        let note = if model.managed { "" } else { "\n(The files stay where they are; only their paths are saved.)" };
        print_line(&format!("{}{note}\nApplies on the next start of the model server.", install.summary()));
    }
    Ok(EXIT_OK)
}

#[derive(Debug, Serialize)]
struct SwitchListJson {
    /// Label of the choice in use (`None` when nothing is set).
    active: Option<String>,
    choices: Vec<ModelChoice>,
}

#[derive(Debug, Serialize)]
struct SwitchJson {
    /// The chosen entry (as it is now: `active` is true).
    choice: ModelChoice,
    /// The setting changed (false: it was already in use).
    changed: bool,
    /// The model server was running and was restarted with it.
    restarted: bool,
    /// The restart (`None` when the server was not restarted).
    server: Option<ServerActionJson>,
    install: Option<InstallJson>,
    message: String,
}

fn models_switch(ctx: &Ctx, args: &SwitchArgs) -> CliResult {
    let Some(name) = args.name.as_deref() else {
        return switch_list(ctx);
    };
    let mut cfg = load_config_strict()?;
    let choices = runtime::model_choices(&cfg);
    let choice = runtime::find_choice(&choices, name).map_err(CliError::usage)?.clone();
    if !choice.usable {
        return Err(CliError::fail(format!("{} cannot be started: {}", choice.label, choice.note)));
    }
    let changed = !choice.active;
    if changed {
        runtime::apply_choice(&mut cfg, &choice);
        cfg.save_to(&config::config_path()).map_err(CliError::from)?;
    }
    let install = server::install_from_config(&cfg);
    let problems = install.as_ref().map(BonsaiInstall::problems).unwrap_or_default();
    let mut probe = ctx.manager(None);
    let state = probe.refresh().clone();
    let running = state.is_ready() || state == ServerState::Loading || !probe.server_pids().is_empty();
    let what = format!("{} ({})", choice.label, choice.note);
    let mut server = None;
    let message = if !changed {
        format!("{what} is already in use.")
    } else if running && problems.is_empty() {
        let restart = StartArgs { wait: args.wait, timeout: None, force: false };
        let action = super::start_server(&ctx.reloaded(), &restart, true)?;
        let load =
            if args.wait || choice.load_secs.is_none() { String::new() } else { format!(" ({})", choice.load_text()) };
        let message = format!("Switched to {what}.\n{}{load}", action.message);
        server = Some(action);
        message
    } else if running {
        format!(
            "Switched to {what}, but it cannot start yet ({}); the server keeps running the model it has.",
            problems.join("; ")
        )
    } else {
        format!("Switched to {what}: it is used on the next start of the model server.")
    };
    if !running {
        for problem in &problems {
            ctx.warn(problem);
        }
    }
    let source = if choice.is_folder() { Source::Config } else { Source::Runtime };
    let report = SwitchJson {
        choice: ModelChoice { active: true, ..choice },
        changed,
        restarted: server.is_some(),
        server,
        install: install.as_ref().map(|i| InstallJson::of(i, Some(source))),
        message,
    };
    if ctx.json {
        print_json(&report)?;
    } else {
        print_line(&report.message);
    }
    Ok(EXIT_OK)
}

fn switch_list(ctx: &Ctx) -> CliResult {
    let choices = runtime::model_choices(ctx.config());
    let report = SwitchListJson { active: choices.iter().find(|c| c.active).map(|c| c.label.clone()), choices };
    if ctx.json {
        print_json(&report)?;
        return Ok(EXIT_OK);
    }
    if report.choices.is_empty() {
        print_line(
            "No models to switch between yet: set the Bonsai-demo folder (`bh3 install set <DIR>`) or use a model \
             (`bh3 models use <ID|FILE.gguf>`); every model used is remembered here.",
        );
        return Ok(EXIT_OK);
    }
    let width = report.choices.iter().map(|c| c.label.chars().count()).max().unwrap_or(0);
    let mut lines = Vec::new();
    for c in &report.choices {
        let mark = if c.active { "*" } else { " " };
        let id = c.catalog_id.map(|id| format!(" [{id}]")).unwrap_or_default();
        lines.push(format!("{mark} {:<width$}  {}{id}", c.label, c.note));
    }
    lines.push(String::new());
    lines
        .push("Switch with `bh3 models switch <NAME>` (\"bonsai\", a name, an id or its start, e.g. \"qwen\").".into());
    print_line(&lines.join("\n"));
    Ok(EXIT_OK)
}

fn models_remove(ctx: &Ctx, args: &RemoveArgs) -> CliResult {
    let mut cfg = load_config_strict()?;
    let dir = runtime::models_dir(&cfg);
    let models = runtime::scan_models(&dir);
    let Some(model) = runtime::find_model(&models, &args.id) else {
        return Err(CliError::usage(format!(
            "no model '{}' in the app's models folder ({}) - see `bh3 models list`",
            args.id,
            dir.display()
        )));
    };
    let active = is_active(&cfg, &model.path);
    if active && !args.force {
        return Err(CliError::fail(format!(
            "{} is the model in use - choose another one first (`bh3 models use <ID>`), or pass --force",
            model.id
        )));
    }
    let removed = runtime::remove_model(model, &dir).map_err(CliError::from)?;
    let remembered = cfg.runtime.remembered.len();
    cfg.runtime.forget(&model.path);
    if active {
        cfg.runtime.model = None;
        cfg.runtime.mmproj = None;
    }
    if active || cfg.runtime.remembered.len() != remembered {
        cfg.save_to(&config::config_path()).map_err(CliError::from)?;
    }
    if active {
        ctx.warn("it was the model in use: no model is set now (`bh3 models use <ID>`)");
    }
    if ctx.json {
        print_json(&serde_json::json!({ "removed": removed, "was_active": active }))?;
    } else {
        print_line(&removed.iter().map(|p| format!("Deleted {}", p.display())).collect::<Vec<_>>().join("\n"));
    }
    Ok(EXIT_OK)
}

#[derive(Debug, Serialize)]
struct RuntimeJson {
    release_tag: &'static str,
    runtime_dir: PathBuf,
    models_dir: PathBuf,
    free_bytes: Option<u64>,
    /// The build for this PC.
    recommended: BackendChoice,
    recommended_bytes: u64,
    /// The app runtime is in use (a model is set).
    active: bool,
    server_exe: Option<PathBuf>,
    backend: Option<&'static str>,
    model: Option<PathBuf>,
    mmproj: Option<PathBuf>,
    builds: Vec<InstalledBuild>,
    /// ffmpeg + ffprobe for the model's video input (`bh3 runtime ffmpeg`), when there.
    video_tools: Option<PathBuf>,
    problems: Vec<String>,
    warnings: Vec<String>,
}

fn runtime_show(ctx: &Ctx) -> CliResult {
    let cfg = ctx.config();
    let install = BonsaiInstall::from_runtime(cfg);
    let choice = runtime::detect_backend();
    let report = RuntimeJson {
        release_tag: runtime::RELEASE_TAG,
        runtime_dir: runtime::runtime_dir(cfg),
        models_dir: runtime::models_dir(cfg),
        free_bytes: runtime::free_space(&runtime::runtime_dir(cfg)),
        recommended_bytes: choice.backend.download_bytes(),
        recommended: choice,
        active: cfg.runtime.is_active(),
        backend: install.backend(),
        server_exe: install.server_exe.clone(),
        model: install.models.first().cloned(),
        mmproj: install.mmproj.clone(),
        builds: runtime::installed_builds(cfg),
        video_tools: runtime::video_tools_dir(cfg),
        problems: install.problems(),
        warnings: install.warnings(),
    };
    if ctx.json {
        print_json(&report)?;
        return Ok(EXIT_OK);
    }
    let mut lines = vec![install.summary()];
    if !report.active {
        lines.push(match &cfg.bonsai_dir {
            Some(dir) => format!("(Not in use: no model is set, so Bonsai starts from {})", dir.display()),
            None => "(Not in use yet: `bh3 models use <file.gguf>` chooses a model)".to_string(),
        });
    }
    lines.push(format!(
        "Storage: {} ({} free); models in {}",
        report.runtime_dir.display(),
        report.free_bytes.map_or("?".to_string(), runtime::fmt_bytes),
        report.models_dir.display()
    ));
    lines.push(format!(
        "For this PC: the {} build, {} - {}",
        report.recommended.backend.label(),
        runtime::fmt_bytes(report.recommended_bytes),
        report.recommended.reason
    ));
    if report.builds.is_empty() {
        lines
            .push(format!("Server builds in the app: none (`bh3 runtime download`, release {})", runtime::RELEASE_TAG));
    } else {
        lines.push("Server builds in the app:".into());
        lines.extend(report.builds.iter().map(|b| format!("  {} {} - {}", b.tag, b.backend, b.dir.display())));
    }
    lines.push(match &report.video_tools {
        Some(dir) => format!("Video input: ffmpeg + ffprobe in {}", dir.display()),
        None => "Video input: no ffmpeg + ffprobe for the model (`bh3 runtime ffmpeg`)".to_string(),
    });
    print_line(&lines.join("\n"));
    Ok(EXIT_OK)
}

fn runtime_download(ctx: &Ctx, args: &RuntimeDownloadArgs) -> CliResult {
    let mut cfg = load_config_strict()?;
    let backend = match args.backend {
        Some(b) => b,
        None => {
            let choice = runtime::detect_backend();
            ctx.note(format!("{} ({})", choice.reason, runtime::fmt_bytes(choice.backend.download_bytes())));
            choice.backend
        }
    };
    let task = RuntimeTask::DownloadServer(backend);
    let outcome = run_with_progress(ctx, &task, &cfg)?;
    let mut install = None;
    if !args.no_use {
        cfg.runtime.server_exe = outcome.server_exe.clone();
        install = Some(save_and_describe(&cfg)?);
        if !cfg.runtime.is_active() {
            ctx.note("Choose the model with `bh3 models use <file.gguf>` (or `bh3 models download 27b-ptq1 --use`).");
        }
    }
    let report = TaskJson {
        task: task.title(),
        used: install.is_some(),
        install: install.as_ref().map(|i| InstallJson::of(i, Some(Source::Runtime))),
        outcome,
    };
    print_task(ctx, &report, install.as_ref().filter(|_| cfg.runtime.is_active()))
}

fn runtime_ffmpeg(ctx: &Ctx, args: &RuntimeFfmpegArgs) -> CliResult {
    let cfg = load_config_strict()?;
    let task = RuntimeTask::DownloadFfmpeg;
    let outcome = match runtime::video_tools_dir(&cfg) {
        Some(dir) if !args.force => TaskOutcome {
            message: format!("ffmpeg + ffprobe are already there ({}); --force downloads them again", dir.display()),
            ..TaskOutcome::default()
        },
        _ => run_with_progress(ctx, &task, &cfg)?,
    };
    let report = TaskJson { task: task.title(), used: false, install: None, outcome };
    print_task(ctx, &report, None)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
