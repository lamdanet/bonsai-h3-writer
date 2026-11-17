//! Persistent settings (`%APPDATA%\BonsaiH3Writer\config.json`).

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use serde::{Deserialize, Serialize};

use crate::gen::{GenParams, ThinkingMode};

/// Environment variable that overrides the config/data directory (tests, portable use).
pub const CONFIG_DIR_ENV: &str = "BH3_CONFIG_DIR";

/// One extra environment variable passed to the Bonsai launcher (e.g. `BONSAI_KV4=1`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
}

/// The app's own runtime: llama-server and model files that are started directly, without the
/// Bonsai-demo folder. The paths may point anywhere (files are used where they are, e.g. straight
/// into a Bonsai-demo folder) or into the app's storage (downloads and imports, see
/// [`crate::runtime`]). A model set here takes precedence over `bonsai_dir`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RuntimeConfig {
    /// llama-server.exe to start. Unset: the newest server build in the app's storage, else the
    /// one of `bonsai_dir`.
    pub server_exe: Option<PathBuf>,
    /// Model GGUF (set = the app's runtime is used instead of the Bonsai-demo launcher).
    pub model: Option<PathBuf>,
    /// Vision projector (`*mmproj*.gguf`); unset = no image input.
    pub mmproj: Option<PathBuf>,
    /// Storage for downloads and imports (`%LOCALAPPDATA%\BonsaiH3Writer\runtime` when unset).
    pub dir: Option<PathBuf>,
    /// Where models are stored (`<dir>\models` when unset), e.g. on another drive.
    pub models_dir: Option<PathBuf>,
    /// Hugging Face token for gated or private repos (else the `HF_TOKEN` environment variable).
    pub hf_token: Option<String>,
    /// Every model chosen so far (one per model file, in the order first chosen), so going back
    /// to one after the Bonsai-demo folder is one click ([`crate::runtime::model_choices`]).
    /// An entry stays while its file is missing (a drive may be unplugged); it is dropped when
    /// the app deletes the file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remembered: Vec<RememberedModel>,
    /// Another model for describing pictures (and video shots), with its vision projector:
    /// the app switches to it for a describe and back to the chosen model ([`model`](Self::model))
    /// for everything else. Unset: the chosen model describes too. In tests on the 8 GB laptop
    /// (2026-11-17) Qwen3.8 27B wrote the best prompts and Bonsai 27B PQ2 described as well as it
    /// at 6 times its speed; the two do not fit the GPU together.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub describe_with: Option<RememberedModel>,
    /// Another model for refining a prompt (a fix: the Fix page, the Write page's automatic fix);
    /// unset: the chosen model refines too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refine_with: Option<RememberedModel>,
}

/// What a model does in the app; each job is done by the model of its task
/// ([`RuntimeConfig::model_for`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTask {
    /// Writing a prompt (and chat): the chosen model ([`RuntimeConfig::model`]).
    Write,
    /// Describing pictures and video shots ([`RuntimeConfig::describe_with`]).
    Describe,
    /// Refining a prompt with a fix ([`RuntimeConfig::refine_with`]).
    Refine,
}

impl ModelTask {
    pub const ALL: [ModelTask; 3] = [ModelTask::Write, ModelTask::Describe, ModelTask::Refine];

    /// "Write prompts", "Describe pictures", "Refine prompts".
    pub fn label(self) -> &'static str {
        match self {
            ModelTask::Write => "Write prompts",
            ModelTask::Describe => "Describe pictures",
            ModelTask::Refine => "Refine prompts",
        }
    }

    /// `write`, `describe`, `refine` (the CLI's names).
    pub fn id(self) -> &'static str {
        match self {
            ModelTask::Write => "write",
            ModelTask::Describe => "describe",
            ModelTask::Refine => "refine",
        }
    }
}

/// A model chosen once: its GGUF and the vision projector it was used with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RememberedModel {
    pub model: PathBuf,
    #[serde(default)]
    pub mmproj: Option<PathBuf>,
}

impl RuntimeConfig {
    /// A model is chosen: Bonsai starts from these files, not from `bonsai_dir`'s launcher.
    pub fn is_active(&self) -> bool {
        self.model.as_ref().is_some_and(|m| !m.as_os_str().is_empty())
    }

    /// Use `model` with `mmproj` from the next start, and remember them.
    pub fn use_model(&mut self, model: PathBuf, mmproj: Option<PathBuf>) {
        self.remember(&model, mmproj.as_deref());
        self.model = Some(model);
        self.mmproj = mmproj;
    }

    /// Add `model` to [`remembered`](Self::remembered), or update the projector of its entry.
    pub fn remember(&mut self, model: &Path, mmproj: Option<&Path>) {
        if model.as_os_str().is_empty() {
            return;
        }
        let mmproj = mmproj.map(Path::to_path_buf);
        match self.remembered.iter_mut().find(|r| crate::runtime::same_file(&r.model, model)) {
            Some(entry) => entry.mmproj = mmproj,
            None => self.remembered.push(RememberedModel { model: model.to_path_buf(), mmproj }),
        }
    }

    /// Remember the model in use (a config written before models were remembered, or by hand).
    pub fn remember_active(&mut self) {
        if !self.is_active() {
            return;
        }
        let Some(model) = self.model.clone() else { return };
        if !self.remembered.iter().any(|r| crate::runtime::same_file(&r.model, &model)) {
            let mmproj = self.mmproj.clone();
            self.remember(&model, mmproj.as_deref());
        }
    }

    /// Forget `model` (its file was deleted).
    pub fn forget(&mut self, model: &Path) {
        self.remembered.retain(|r| !crate::runtime::same_file(&r.model, model));
        for slot in [&mut self.describe_with, &mut self.refine_with] {
            if slot.as_ref().is_some_and(|d| crate::runtime::same_file(&d.model, model)) {
                *slot = None;
            }
        }
    }

    /// The setting of `task`'s own model (`None` for [`ModelTask::Write`]: that is
    /// [`model`](Self::model)).
    pub fn task_slot(&mut self, task: ModelTask) -> Option<&mut Option<RememberedModel>> {
        match task {
            ModelTask::Write => None,
            ModelTask::Describe => Some(&mut self.describe_with),
            ModelTask::Refine => Some(&mut self.refine_with),
        }
    }

    /// The model `task` uses when it is another one than the chosen model; `None`: the chosen
    /// model does it (always for [`ModelTask::Write`]).
    pub fn model_for(&self, task: ModelTask) -> Option<&RememberedModel> {
        let other = match task {
            ModelTask::Write => return None,
            ModelTask::Describe => self.describe_with.as_ref(),
            ModelTask::Refine => self.refine_with.as_ref(),
        }
        .filter(|d| !d.model.as_os_str().is_empty())?;
        let same =
            self.is_active() && self.model.as_deref().is_some_and(|m| crate::runtime::same_file(m, &other.model));
        (!same).then_some(other)
    }
}

/// All persistent settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Bonsai-demo folder (the one with `start_bonsai.bat`, `scripts\`, `bin\`, `models\`).
    pub bonsai_dir: Option<PathBuf>,
    /// llama-server address. The Bonsai launcher always uses port 8080.
    pub server_url: String,
    /// Start Bonsai automatically when a prompt or chat message needs it.
    pub auto_start: bool,
    /// Stop Bonsai after this many idle minutes if this app started it (0 = never).
    /// Frees the 8 GB GPU for ComfyUI.
    pub auto_stop_idle_minutes: u32,
    /// Stop Bonsai when the app closes, if the app started it.
    pub stop_on_exit: bool,
    /// Refuse to auto-start while other programs use more than this much VRAM (MB, 0 = never refuse).
    pub vram_busy_mb: u32,
    /// Context size passed as `BONSAI_CTX` (0 = launcher default).
    pub ctx_size: u32,
    /// `BONSAI_MMPROJ_CPU=1`: vision projector in system RAM (frees ~0.9 GB VRAM).
    pub mmproj_cpu: bool,
    /// Extra environment variables for the launcher.
    pub extra_env: Vec<EnvVar>,
    /// Seconds to wait for the model to load.
    pub start_timeout_secs: u32,
    /// The app's own runtime (model and server files started directly).
    pub runtime: RuntimeConfig,
    /// `BONSAI_NGL`: model layers on the GPU (`None` = all, 0 for the CPU build).
    pub gpu_layers: Option<u32>,
    /// `BONSAI_IMAGE_MAX_TOKENS`: image token cap (`None` = 1024 unless CUDA/HIP, 0 = no cap).
    pub image_max_tokens: Option<u32>,
    /// `BONSAI_KV4=1`: 4-bit (q4_0) KV cache, ~3.5x less context memory.
    pub kv_cache_4bit: bool,
    /// Extra llama-server arguments (`--threads 8 --alias "x"`), appended last.
    pub extra_args: String,
    /// Defaults for prompt writing.
    pub writer_params: GenParams,
    /// Thinking of a fix (a follow-up on a written prompt): reasoning first carries a change
    /// through the whole prompt (a man made into a boy also loses his beard). See
    /// [`AppConfig::fix_params`] and [`DEFAULT_FIX_THINKING`].
    pub fix_thinking: ThinkingMode,
    /// Most new tokens of a fix: reasoning and the prompt share it (per request of a two-step fix).
    pub fix_max_tokens: u32,
    /// How a fix is sent: one request, or two (find what to change, then fix) - see
    /// [`FixMethod`].
    pub fix_method: FixMethod,
    /// Thinking of both requests of a two-step fix.
    pub fix_steps_thinking: ThinkingMode,
    /// The Fix workspace shows options for a fix before it changes the prompt (off: it fixes at
    /// once, as `bh3 fix` does).
    pub fix_plan_first: bool,
    /// Defaults for free chat.
    pub chat_params: GenParams,
    /// Default clip length (seconds) in the request builder.
    pub default_duration: u32,
    /// Save every written prompt to the history folder.
    pub save_history: bool,
    /// Write workspace: when a picture is picked for a reference, Bonsai describes it once
    /// (`crate::describe`) into the empty description, so prompts are written from text.
    pub auto_describe: bool,
    /// Write a motion prompt from a reference video section by section (`crate::sections`): the
    /// subjects, then each shot alone, the rest written by the app. Off: one request.
    pub video_sections: bool,
    /// ffmpeg.exe that finds a reference video's shots ([`crate::video::find_ffmpeg`]); `None`:
    /// `BH3_FFMPEG`, the PATH or a usual install folder.
    pub ffmpeg_path: Option<PathBuf>,
    /// More folders with LoRA files, besides the ComfyUI folders found by themselves
    /// ([`crate::lora_scan::lora_dirs`]).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub lora_dirs: Vec<PathBuf>,
    /// Where the Convert page saves its copies (`None`: ComfyUI's input folder, found).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub convert_dir: Option<PathBuf>,
    /// The last page shown, opened again at start ("write", "motion", ...; empty: Motion).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_workspace: String,
    /// Show Bonsai's reasoning text when thinking is on.
    pub show_reasoning: bool,
    /// UI zoom factor.
    pub ui_scale: f32,
    /// Accent colour ([`DEFAULT_ACCENT`] by default).
    pub accent: [u8; 3],
    /// Use a monospace font for prompt text.
    pub monospace_prompts: bool,
    /// The look the settings were saved with (0: the Blender-style look before 0.2). A file of the
    /// old look still on its default accent gets the new default once (see [`AppConfig::load_from`]).
    #[serde(default)]
    pub ui_style: u32,
}

/// Thinking of fixes by default: low. Measured on the 8 GB laptop with "Change the man into a boy
/// of about ten": off took 26 s but kept the man's broad shoulders, deep voice and grey hair; low
/// took 64 s (~700 words of reasoning) and changed every section; high (xhigh) thought 4,000+
/// words for 5 minutes, was cut off at 8,000 tokens and still kept the grey hair.
pub const DEFAULT_FIX_THINKING: ThinkingMode = ThinkingMode::Low;
/// Most new tokens of a fix by default: room for the reasoning and a whole prompt.
pub const DEFAULT_FIX_MAX_TOKENS: u32 = 8000;
/// Thinking of a two-step fix by default: off. The numbered list of edits is the reasoning: with
/// "man into a boy" two steps without thinking took 47 s and changed every place (even "the lines
/// around his eyes"); with thinking low or high the first step thought until it ran out of 8,000
/// tokens and listed nothing, medium took 4.7 minutes.
pub const DEFAULT_FIX_STEPS_THINKING: ThinkingMode = ThinkingMode::Off;

/// How a fix is sent to Bonsai (`crate::writer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixMethod {
    /// One request after the conversation the prompt came from (request, prompt, fix), thinking
    /// [`AppConfig::fix_thinking`].
    OneStep,
    /// Two requests in fresh contexts, thinking [`AppConfig::fix_steps_thinking`]: Bonsai first
    /// lists every place the fix touches in the prompt alone, then writes it with that list. The
    /// default: the original request is not there to pull the answer back.
    #[default]
    TwoSteps,
}

impl FixMethod {
    pub fn label(&self) -> &'static str {
        match self {
            FixMethod::OneStep => "One step",
            FixMethod::TwoSteps => "Two steps",
        }
    }
}

/// The default accent colour (violet).
pub const DEFAULT_ACCENT: [u8; 3] = [139, 92, 246];
/// The default accent of the Blender-style look (orange).
const OLD_DEFAULT_ACCENT: [u8; 3] = [232, 125, 13];
/// The current [`AppConfig::ui_style`].
const UI_STYLE: u32 = 1;

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            bonsai_dir: None,
            server_url: "http://127.0.0.1:8080".to_string(),
            auto_start: true,
            auto_stop_idle_minutes: 10,
            stop_on_exit: true,
            vram_busy_mb: 1500,
            ctx_size: 0,
            mmproj_cpu: false,
            extra_env: Vec::new(),
            start_timeout_secs: 300,
            runtime: RuntimeConfig::default(),
            gpu_layers: None,
            image_max_tokens: None,
            kv_cache_4bit: false,
            extra_args: String::new(),
            writer_params: GenParams::prompt_writer(),
            fix_thinking: DEFAULT_FIX_THINKING,
            fix_max_tokens: DEFAULT_FIX_MAX_TOKENS,
            fix_method: FixMethod::TwoSteps,
            fix_steps_thinking: DEFAULT_FIX_STEPS_THINKING,
            fix_plan_first: true,
            chat_params: GenParams::chat(),
            default_duration: 6,
            save_history: true,
            auto_describe: true,
            video_sections: true,
            ffmpeg_path: None,
            lora_dirs: Vec::new(),
            convert_dir: None,
            last_workspace: String::new(),
            show_reasoning: true,
            ui_scale: 1.0,
            accent: DEFAULT_ACCENT,
            monospace_prompts: true,
            ui_style: UI_STYLE,
        }
    }
}

/// `%APPDATA%\BonsaiH3Writer` (or `$BH3_CONFIG_DIR`). Created on first use.
pub fn config_dir() -> PathBuf {
    let dir = match std::env::var_os(CONFIG_DIR_ENV) {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => dirs::config_dir().unwrap_or_else(std::env::temp_dir).join(crate::APP_ID),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Path of `config.json`.
pub fn config_path() -> PathBuf {
    config_dir().join("config.json")
}

impl AppConfig {
    /// Generation settings of a fix (of the first request of a two-step fix): the prompt writer's,
    /// with the thinking of the fix method and the fix's token budget.
    pub fn fix_params(&self) -> GenParams {
        self.fix_params_for(self.fix_method)
    }

    /// [`fix_params`](Self::fix_params) for `method`.
    pub fn fix_params_for(&self, method: FixMethod) -> GenParams {
        let thinking = match method {
            FixMethod::OneStep => self.fix_thinking,
            FixMethod::TwoSteps => self.fix_steps_thinking,
        };
        GenParams { thinking, max_tokens: self.fix_max_tokens, ..self.writer_params.clone() }
    }

    /// Load the config; a missing or unreadable file gives the defaults.
    pub fn load() -> Self {
        Self::load_from(&config_path()).unwrap_or_default()
    }

    /// Load from a specific file.
    pub fn load_from(path: &Path) -> anyhow::Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let mut config: Self = serde_json::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        if config.ui_style < UI_STYLE {
            // Settings of the Blender-style look: its default orange becomes the new default
            // (a colour the user picked stays).
            if config.accent == OLD_DEFAULT_ACCENT {
                config.accent = DEFAULT_ACCENT;
            }
            config.ui_style = UI_STYLE;
        }
        config.runtime.remember_active();
        Ok(config)
    }

    /// Like [`load`](Self::load), plus a warning to show when `config.json` exists but cannot be
    /// read: the defaults are used, and the file is first copied to `config.json.bad-<time>` so
    /// the next save cannot lose it. A missing file gives the defaults without a warning.
    pub fn load_with_warning() -> (Self, Option<String>) {
        Self::load_with_warning_from(&config_path())
    }

    /// [`load_with_warning`](Self::load_with_warning) for a specific file.
    pub fn load_with_warning_from(path: &Path) -> (Self, Option<String>) {
        let err = match Self::load_from(path) {
            Ok(cfg) => return (cfg, None),
            Err(_) if !path.exists() => return (Self::default(), None),
            Err(e) => e,
        };
        let mut backup = path.as_os_str().to_owned();
        backup.push(format!(".bad-{}", chrono::Local::now().format("%Y%m%d-%H%M%S")));
        let backup = PathBuf::from(backup);
        let kept = match std::fs::copy(path, &backup) {
            Ok(_) => format!("The old file was kept as {}.", backup.display()),
            Err(copy_err) => format!("It could not be copied ({copy_err}), so the next save replaces it."),
        };
        (Self::default(), Some(format!("Settings could not be loaded ({err:#}); using the defaults. {kept}")))
    }

    /// Save atomically (write a temp file, then rename).
    pub fn save(&self) -> anyhow::Result<()> {
        self.save_to(&config_path())
    }

    /// Save to a specific file. The temp file is flushed to disk before the rename, so a power
    /// cut leaves the old file or the new one, not an empty one.
    pub fn save_to(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self)?;
        let mut file = File::create(&tmp).with_context(|| format!("writing {}", tmp.display()))?;
        file.write_all(text.as_bytes())
            .and_then(|()| file.sync_all())
            .with_context(|| format!("writing {}", tmp.display()))?;
        drop(file);
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    /// Server URL without a trailing slash.
    pub fn base_url(&self) -> String {
        self.server_url.trim().trim_end_matches('/').to_string()
    }

    /// [`extra_args`](Self::extra_args) split like a command line.
    pub fn extra_server_args(&self) -> Vec<String> {
        crate::runtime::split_args(&self.extra_args)
    }

    /// Environment pairs for the launcher from the settings.
    pub fn launcher_env(&self) -> Vec<(String, String)> {
        let mut env = Vec::new();
        if self.ctx_size > 0 {
            env.push(("BONSAI_CTX".to_string(), self.ctx_size.to_string()));
        }
        if self.mmproj_cpu {
            env.push(("BONSAI_MMPROJ_CPU".to_string(), "1".to_string()));
        }
        // The launcher's own names, so both the launcher script and a direct start read them.
        if let Some(ngl) = self.gpu_layers {
            env.push(("BONSAI_NGL".to_string(), ngl.to_string()));
        }
        if self.kv_cache_4bit {
            env.push(("BONSAI_KV4".to_string(), "1".to_string()));
        }
        if let Some(cap) = self.image_max_tokens {
            env.push(("BONSAI_IMAGE_MAX_TOKENS".to_string(), cap.to_string()));
        }
        env.extend(
            self.extra_env
                .iter()
                // Windows cannot hold a name with '=' or spaces: such a row is left out.
                .filter(|e| {
                    let key = e.key.trim();
                    !key.is_empty() && !key.contains('=') && !key.chars().any(char::is_whitespace)
                })
                .map(|e| (e.key.trim().to_string(), e.value.clone())),
        );
        env
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults_for_missing_fields() {
        let dir = std::env::temp_dir().join(format!("bh3-cfg-test-{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg =
            AppConfig { bonsai_dir: Some(PathBuf::from(r"D:\Bonsai-demo")), ctx_size: 8192, ..AppConfig::default() };
        cfg.save_to(&path).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap(), cfg);
        std::fs::write(&path, r#"{"auto_start": false}"#).unwrap();
        let partial = AppConfig::load_from(&path).unwrap();
        assert!(!partial.auto_start);
        assert_eq!(partial.server_url, "http://127.0.0.1:8080");
        assert!(!dir.join("config.json.tmp").exists(), "temp file renamed");
        // A config of a version with the f2v mode (`last_mode`, gone with it) keeps its settings.
        std::fs::write(&path, r#"{"auto_start": false, "ctx_size": 8192, "last_mode": "f2v"}"#).unwrap();
        let (old, warning) = AppConfig::load_with_warning_from(&path);
        assert_eq!((old.auto_start, old.ctx_size, warning), (false, 8192, None));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_config_is_kept_and_reported() {
        let dir = std::env::temp_dir().join(format!("bh3-cfg-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("config.json");
        // Missing: defaults, no warning, no backup.
        assert_eq!(AppConfig::load_with_warning_from(&path), (AppConfig::default(), None));
        let cfg = AppConfig { ctx_size: 4096, ..AppConfig::default() };
        cfg.save_to(&path).unwrap();
        assert_eq!(AppConfig::load_with_warning_from(&path), (cfg, None));

        let broken = "{\"ctx_size\": 4096,, }";
        std::fs::write(&path, broken).unwrap();
        let (loaded, warning) = AppConfig::load_with_warning_from(&path);
        assert_eq!(loaded, AppConfig::default());
        let warning = warning.expect("a warning");
        assert!(warning.contains("using the defaults") && warning.contains("config.json.bad-"), "{warning}");
        let backups: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("config.json.bad-")))
            .collect();
        assert_eq!(backups.len(), 1, "{backups:?}");
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), broken);
        // A save afterwards replaces config.json; the copy stays.
        AppConfig::default().save_to(&path).unwrap();
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), broken);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_task_may_have_its_own_model() {
        let qwen = PathBuf::from(r"D:\m\qwen.gguf");
        let pq2 =
            RememberedModel { model: PathBuf::from(r"D:\m\pq2.gguf"), mmproj: Some(PathBuf::from(r"D:\m\mm.gguf")) };
        let mut rt = RuntimeConfig { model: Some(qwen.clone()), ..RuntimeConfig::default() };
        assert!(ModelTask::ALL.iter().all(|t| rt.model_for(*t).is_none()), "by default the chosen model does all");
        *rt.task_slot(ModelTask::Describe).expect("slot") = Some(pq2.clone());
        assert_eq!(rt.model_for(ModelTask::Describe), Some(&pq2));
        assert_eq!((rt.model_for(ModelTask::Write), rt.model_for(ModelTask::Refine)), (None, None));
        assert!(rt.task_slot(ModelTask::Write).is_none(), "writing is the chosen model");
        // The same file as the chosen model is no model of its own (no switching).
        *rt.task_slot(ModelTask::Refine).expect("slot") = Some(RememberedModel { model: qwen, mmproj: None });
        assert_eq!(rt.model_for(ModelTask::Refine), None);
        // A deleted file is no longer a task's model.
        rt.forget(&pq2.model);
        assert_eq!(rt.describe_with, None);
        assert_eq!(ModelTask::ALL.map(ModelTask::id), ["write", "describe", "refine"]);
    }

    #[test]
    fn runtime_settings_round_trip_and_old_files_load() {
        let dir = std::env::temp_dir().join(format!("bh3-cfg-rt-{}", std::process::id()));
        let path = dir.join("config.json");
        let cfg = AppConfig {
            runtime: RuntimeConfig {
                server_exe: Some(PathBuf::from(r"C:\rt\bin\b\llama-server.exe")),
                model: Some(PathBuf::from(r"E:\models\M-PTQ1_0.gguf")),
                mmproj: None,
                dir: None,
                models_dir: Some(PathBuf::from(r"E:\models")),
                hf_token: Some("hf_x".into()),
                remembered: vec![RememberedModel { model: PathBuf::from(r"E:\models\M-PTQ1_0.gguf"), mmproj: None }],
                describe_with: Some(RememberedModel {
                    model: PathBuf::from(r"E:\models\M-PQ2_0.gguf"),
                    mmproj: Some(PathBuf::from(r"E:\models\mmproj.gguf")),
                }),
                refine_with: None,
            },
            gpu_layers: Some(40),
            image_max_tokens: Some(0),
            kv_cache_4bit: true,
            extra_args: "--threads 8".into(),
            ..AppConfig::default()
        };
        cfg.save_to(&path).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap(), cfg);
        assert!(cfg.runtime.is_active());
        // A config of version 0.1.0 has none of these fields.
        std::fs::write(&path, r#"{"bonsai_dir": "D:\\Bonsai-demo", "ctx_size": 16384}"#).unwrap();
        let old = AppConfig::load_from(&path).unwrap();
        assert_eq!(old.runtime, RuntimeConfig::default());
        assert_eq!((old.accent, old.ui_style), (DEFAULT_ACCENT, UI_STYLE));
        // Fixes of an old config go in two steps without thinking; one step thinks low.
        assert_eq!(old.fix_method, FixMethod::TwoSteps);
        let fix = old.fix_params();
        assert_eq!((fix.thinking, fix.max_tokens), (DEFAULT_FIX_STEPS_THINKING, DEFAULT_FIX_MAX_TOKENS));
        assert_eq!(fix.temperature, old.writer_params.temperature);
        assert_eq!(old.fix_params_for(FixMethod::OneStep).thinking, DEFAULT_FIX_THINKING);
        // The old look's default orange becomes the new default once; a picked colour stays.
        std::fs::write(&path, r#"{"accent": [232, 125, 13]}"#).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap().accent, DEFAULT_ACCENT);
        std::fs::write(&path, r#"{"accent": [92, 170, 76]}"#).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap().accent, [92, 170, 76]);
        std::fs::write(&path, r#"{"accent": [232, 125, 13], "ui_style": 1}"#).unwrap();
        assert_eq!(AppConfig::load_from(&path).unwrap().accent, OLD_DEFAULT_ACCENT, "picked again after the switch");
        assert!(!old.runtime.is_active() && old.gpu_layers.is_none() && old.extra_args.is_empty());
        assert_eq!(cfg.extra_server_args(), vec!["--threads".to_string(), "8".to_string()]);
        assert_eq!(
            cfg.launcher_env(),
            vec![
                ("BONSAI_NGL".to_string(), "40".to_string()),
                ("BONSAI_KV4".to_string(), "1".to_string()),
                ("BONSAI_IMAGE_MAX_TOKENS".to_string(), "0".to_string()),
            ]
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The model in use of a config written before models were remembered is remembered on load;
    /// a model chosen again updates its entry (no duplicate, any case); a deleted one is forgotten.
    #[test]
    fn models_are_remembered() {
        let dir = std::env::temp_dir().join(format!("bh3-cfg-remember-{}", std::process::id()));
        let path = dir.join("config.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            &path,
            r#"{"bonsai_dir": "D:\\Bonsai-demo", "runtime": {"model": "D:\\m\\Q.gguf", "mmproj": "D:\\m\\mmproj.gguf"}}"#,
        )
        .unwrap();
        let mut cfg = AppConfig::load_from(&path).unwrap();
        let qwen =
            RememberedModel { model: PathBuf::from(r"D:\m\Q.gguf"), mmproj: Some(PathBuf::from(r"D:\m\mmproj.gguf")) };
        assert_eq!(cfg.runtime.remembered, vec![qwen.clone()]);
        // Back to the folder: the model stays remembered, also through a save.
        cfg.runtime.model = None;
        cfg.runtime.mmproj = None;
        cfg.save_to(&path).unwrap();
        let mut cfg = AppConfig::load_from(&path).unwrap();
        assert_eq!(cfg.runtime.remembered, vec![qwen.clone()]);
        cfg.runtime.use_model(PathBuf::from(r"E:\b\B.gguf"), None);
        cfg.runtime.use_model(PathBuf::from(r"d:\M\q.GGUF"), None);
        assert_eq!(cfg.runtime.remembered.len(), 2, "{:?}", cfg.runtime.remembered);
        assert_eq!(cfg.runtime.remembered[0].mmproj, None, "the projector of the last use");
        assert_eq!(cfg.runtime.model.as_deref(), Some(Path::new(r"d:\M\q.GGUF")));
        cfg.runtime.forget(Path::new(r"E:\b\B.gguf"));
        assert_eq!(cfg.runtime.remembered.len(), 1);
        // An old file without the list loads with an empty one.
        std::fs::write(&path, r#"{"runtime": {"hf_token": "x"}}"#).unwrap();
        assert!(AppConfig::load_from(&path).unwrap().runtime.remembered.is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn launcher_env_from_settings() {
        let cfg = AppConfig {
            ctx_size: 16384,
            mmproj_cpu: true,
            extra_env: vec![EnvVar { key: "BONSAI_KV4".into(), value: "1".into() }, EnvVar::default()],
            ..AppConfig::default()
        };
        assert_eq!(
            cfg.launcher_env(),
            vec![
                ("BONSAI_CTX".to_string(), "16384".to_string()),
                ("BONSAI_MMPROJ_CPU".to_string(), "1".to_string()),
                ("BONSAI_KV4".to_string(), "1".to_string()),
            ]
        );
    }
}
