//! Model and runtime manager: run the model without the Bonsai-demo folder.
//!
//! - **Catalog** of the GGUFs this app knows ([`CATALOG`], sizes and sha256 from the Hugging Face
//!   file list; a model may have more parts, [`CatalogShard`], even from another repo), plus any
//!   Hugging Face repo / file ([`ModelSource`]; the other parts of a split `-00001-of-0000N` file
//!   come along) or a local `.gguf` that stays where it is (the config only stores its path).
//! - **Server builds**: mainline llama.cpp (Qwen4 needs ggml-org/llama.cpp#33626, which PrismML's
//!   fork does not have), release [`RELEASE_TAG`] from GitHub. [`choose_backend`] picks the build:
//!   `nvidia-smi` "CUDA Version: X.Y" >= 13.5 -> CUDA 13.5, >= 12.4 -> CUDA 12.4, else Vulkan when
//!   `vulkaninfo` exists, else CPU. A CUDA build is the release zip + the CUDA runtime zip,
//!   extracted into one folder; the Vulkan and CPU builds are one zip each.
//!   Only `llama-server.exe` and its DLLs are kept ([`keep_server_file`]).
//! - **Downloads** ([`download_file`]): resumable (`<file>.part` + HTTP `Range`), sha256 checked
//!   before the file is renamed into place, progress callback, cancel flag ([`Cancelled`] keeps
//!   the `.part`), clear errors for 404 / 401 / 403 / a full disk. Redirects are followed by hand
//!   so `Range` survives them and a token is never sent to another host.
//! - **Storage**: `%LOCALAPPDATA%\BonsaiH3Writer\runtime\` (or `runtime.dir`): `bin\<tag>-<backend>\`
//!   for server builds, `models\<owner>--<repo>\` for downloads and `models\local\` for imports
//!   (or `runtime.models_dir`, e.g. on another drive). [`scan_models`] lists what is there.
//! - **Import** from a Bonsai-demo folder ([`RuntimeTask::Import`]): copy (default) or move the
//!   server build, the model and its projector into the app's storage.
//! - [`run_task`] runs one of these jobs (CLI directly, the GUI on a service thread).
//! - [`missing_system_dlls`]: the server build needs the Visual C++ runtime (VCRUNTIME140,
//!   MSVCP140, VCOMP140); a fresh PC may lack it, so it is checked before a start.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{AppConfig, RememberedModel};

/// Release of mainline llama.cpp the server builds come from (2026-12-07, with Qwen4).
pub const RELEASE_TAG: &str = "b13056";
/// Download base of the release assets (`<base>/<tag>/<asset>`).
pub const RELEASE_DOWNLOAD_URL: &str = "https://github.com/ggml-org/llama.cpp/releases/download";
/// GitHub API of the releases (`<base>/<tag>` lists the assets with their sha256 digests).
pub const RELEASE_API_URL: &str = "https://api.github.com/repos/ggml-org/llama.cpp/releases/tags";
/// Hugging Face (`<base>/<repo>/resolve/main/<file>`, `<base>/api/models/<repo>/tree/main`).
pub const HF_BASE_URL: &str = "https://huggingface.co";
/// Environment variable with a Hugging Face token (used when the config has none).
pub const HF_TOKEN_ENV: &str = "HF_TOKEN";
/// Microsoft's Visual C++ 2015-2022 redistributable (x64), which the server build needs.
pub const VC_REDIST_URL: &str = "https://aka.ms/vs/17/release/vc_redist.x64.exe";
/// Marker written into each server build folder.
pub const BUILD_INFO_FILE: &str = "build.json";
/// The llama-server web UI defaults copied from a Bonsai-demo folder (MCP servers of the web UI).
pub const WEBUI_CONFIG_FILE: &str = "webui-config.json";
/// Folder under `models\` for files imported from a Bonsai-demo folder.
pub const LOCAL_MODELS_DIR: &str = "local";
/// ffmpeg for Bonsai's video input: gyan.dev's essentials build 9.0.2 (GitHub mirror, a fixed link;
/// sha256 from the release's asset list, the same file as gyan.dev's own).
pub const FFMPEG_ZIP_URL: &str =
    "https://github.com/GyanD/codexffmpeg/releases/download/9.0.2/ffmpeg-9.0.2-essentials_build.zip";
pub const FFMPEG_ZIP: CatalogFile = CatalogFile {
    name: "ffmpeg-9.0.2-essentials_build.zip",
    bytes: 114_768_076,
    sha256: "60f467265b1e312373dbcd92200c2618a74850f98d3d078e94296bb3fa2047ba",
};
/// The files of the ffmpeg zip that are kept (its `bin\` and the license).
const FFMPEG_KEEP: [&str; 3] = ["ffmpeg.exe", "ffprobe.exe", "LICENSE"];

const SERVER_EXE: &str = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
const USER_AGENT: &str = concat!("bonsai-h3-writer/", env!("CARGO_PKG_VERSION"));
/// Read / write buffer of downloads and copies.
const CHUNK: usize = 1024 * 1024;
/// A download needs this much free space on top of the file.
const DISK_RESERVE: u64 = 64 * 1024 * 1024;
/// Progress is reported at most this often (and on every new file).
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Speed is averaged over this window.
const RATE_WINDOW: Duration = Duration::from_secs(6);
/// Redirects followed by hand (GitHub and Hugging Face redirect once or twice to a CDN).
const MAX_REDIRECTS: usize = 8;
/// Tries of the Hugging Face file list (it sometimes times out).
const TREE_TRIES: usize = 3;

// ---------------------------------------------------------------------------------------------
// Catalog

/// One file of a catalog model.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CatalogFile {
    pub name: &'static str,
    pub bytes: u64,
    /// sha256 (hex) from the Hugging Face file list (the LFS oid).
    pub sha256: &'static str,
}

/// Another part of a split catalog model, saved next to the model file as `save_as` (llama.cpp
/// loads `-00002-of-00002.gguf` beside `-00001-of-00002.gguf` by itself).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CatalogShard {
    /// Its Hugging Face repo (may differ from the model's).
    pub repo: &'static str,
    /// The file in that repo.
    pub file: CatalogFile,
    /// File name next to the model.
    pub save_as: &'static str,
}

/// A model the app can download by id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CatalogModel {
    /// `qwen4-35b-uncensored`, ... (what `bh3 models download <id>` takes).
    pub id: &'static str,
    pub title: &'static str,
    /// Short name for the model switch (`Qwen4 35B A3B`).
    pub label: &'static str,
    /// One line on speed and memory for the model switch.
    pub brief: &'static str,
    /// Hugging Face repo (`owner/name`).
    pub repo: &'static str,
    pub model: CatalogFile,
    /// The other parts of a split model.
    pub shards: &'static [CatalogShard],
    /// Repo of the projector when it is not `repo`.
    pub mmproj_repo: Option<&'static str>,
    /// The vision projector that pairs with it.
    pub mmproj: Option<CatalogFile>,
    /// The recommended model (Download the model).
    pub default: bool,
    pub note: &'static str,
}

impl CatalogModel {
    /// Model + other parts + projector bytes.
    pub fn total_bytes(&self) -> u64 {
        self.model.bytes + self.shards.iter().map(|s| s.file.bytes).sum::<u64>() + self.mmproj.map_or(0, |m| m.bytes)
    }

    /// What to download for it.
    pub fn source(&self) -> ModelSource {
        ModelSource {
            repo: self.repo.to_string(),
            file: self.model.name.to_string(),
            mmproj: self.mmproj.map(|m| m.name.to_string()),
            mmproj_repo: self.mmproj.and(self.mmproj_repo).map(str::to_string),
            shards: self
                .shards
                .iter()
                .map(|s| ShardSource {
                    repo: s.repo.to_string(),
                    file: s.file.name.to_string(),
                    save_as: s.save_as.to_string(),
                })
                .collect(),
        }
    }
}

const REPO_QWEN4: &str = "tanarchy/Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF";
/// ISTA-DASLab's GSQ-RCO repo: the n-gram (per-layer embedding) table every GSQ-RCO build uses, and
/// the vision projector (tanarchy's repo has neither).
const REPO_QWEN4_NGRAM: &str = "ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF";
/// The BF16 n-gram table, the one ISTA-DASLab measured its builds with and tanarchy recommends. llama.cpp reads it from the disk as needed, so its size costs no
/// memory; only disk space.
const QWEN4_NGRAM_BF16: CatalogShard = CatalogShard {
    repo: REPO_QWEN4_NGRAM,
    file: CatalogFile {
        name: "ngram/Qwen4-35B-A3B-ngram-BF16.gguf",
        bytes: 40_960_917_696,
        sha256: "7acac59cc1bc60d702b85cb99bee81f9912a011b91e6051f836af5d45f70ad49",
    },
    save_as: "Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00002-of-00002.gguf",
};

/// The catalog id the model had before tanarchy's build replaced OS-Software's Heretic v2
/// (2026-12-09): still taken by `bh3 models download`.
const OLD_QWEN4_ID: &str = "qwen4-35b-heretic";

/// Qwen4 35B A3B Uncensored, tanarchy's edit of ISTA-DASLab's GSQ-RCO IQ3_XXS (54 of 911 tensors
/// changed: refusal directions projected out, re-rounded onto ISTA's grid; the 2026-12-08 version
/// with the multilingual fix). Sizes and sha256 from the Hugging Face file lists, 2026-12-09.
pub const CATALOG: [CatalogModel; 1] = [CatalogModel {
    id: "qwen4-35b-uncensored",
    title: "Qwen4 35B A3B Uncensored GSQ-RCO IQ3_XXS, tanarchy (recommended)",
    label: "Qwen4 35B A3B Uncensored",
    brief: "Experts split between the 8 GB GPU and RAM, the n-gram table read from the disk",
    repo: REPO_QWEN4,
    model: CatalogFile {
        name: "Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf",
        bytes: 15_537_914_144,
        sha256: "5f8f7c042ba06625c710f8562945a04e83de39103c0b16a5b46d7c769454dbe2",
    },
    shards: &[QWEN4_NGRAM_BF16],
    mmproj_repo: Some(REPO_QWEN4_NGRAM),
    mmproj: Some(CatalogFile {
        name: "mmproj-Qwen4-35B-A3B-BF16.gguf",
        bytes: 902_822_048,
        sha256: "93d26db1c905ea7fe0635cd85ff7622c477b94dc5d6fbe3f9926a14ad123d69a",
    }),
    default: true,
    note: "35B MoE, 3B active: 15.5 GB of weights split between the GPU and RAM, plus a 41 GB n-gram table \
           read from the disk (needs mainline llama.cpp)",
}];

/// The recommended model.
pub fn default_model() -> &'static CatalogModel {
    CATALOG.iter().find(|m| m.default).unwrap_or(&CATALOG[0])
}

/// Catalog entry by id (any case; the old `qwen4-35b-heretic` is the Qwen4 entry).
pub fn catalog_model(id: &str) -> Option<&'static CatalogModel> {
    let id = id.trim();
    if id.eq_ignore_ascii_case(OLD_QWEN4_ID) {
        return Some(default_model());
    }
    CATALOG.iter().find(|m| m.id.eq_ignore_ascii_case(id))
}

/// Catalog entry whose model file is `file_name` (any case).
pub fn catalog_by_file(file_name: &str) -> Option<&'static CatalogModel> {
    CATALOG.iter().find(|m| m.model.name.eq_ignore_ascii_case(file_name))
}

/// Known size and sha256 of a file in a catalog repo (a model, a part or a projector of it).
fn catalog_file(repo: &str, file: &str) -> Option<CatalogFile> {
    let is = |r: &str| r.eq_ignore_ascii_case(repo);
    CATALOG.iter().find_map(|m| {
        let model = is(m.repo).then_some(m.model);
        let mmproj = m.mmproj.filter(|_| is(m.mmproj_repo.unwrap_or(m.repo)));
        let shards = m.shards.iter().filter(|s| is(s.repo)).map(|s| s.file);
        model.into_iter().chain(mmproj).chain(shards).find(|f| f.name.eq_ignore_ascii_case(file))
    })
}

/// Another part of a model to download, saved next to the model file as `save_as`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShardSource {
    /// `owner/name`.
    pub repo: String,
    /// File in the repo (may contain `/`).
    pub file: String,
    /// File name next to the model.
    pub save_as: String,
}

/// `(part, count)` of a split GGUF name (`...-00001-of-00002.gguf` -> `(1, 2)`).
pub fn split_part(file_name: &str) -> Option<(u32, u32)> {
    let lower = file_name.to_ascii_lowercase();
    let stem = lower.strip_suffix(".gguf")?;
    let (head, count) = stem.rsplit_once("-of-")?;
    let part = head.rsplit('-').next()?;
    if part.len() != 5 || count.len() != 5 {
        return None;
    }
    let (part, count) = (part.parse::<u32>().ok()?, count.parse::<u32>().ok()?);
    (part >= 1 && part <= count).then_some((part, count))
}

/// The name of part `part` of the split file `file_name` (same case as `file_name`).
fn split_part_name(file_name: &str, part: u32) -> Option<String> {
    let (_, count) = split_part(file_name)?;
    let stem_len = file_name.len() - ".gguf".len();
    let head = &file_name[..stem_len - "00001-of-00002".len()];
    Some(format!("{head}{part:05}-of-{count:05}{}", &file_name[stem_len..]))
}

/// The other parts of the split model file `model` (`-00002-of-0000N` ... next to it).
pub fn other_split_parts(model: &Path) -> Vec<PathBuf> {
    let name = file_name(model);
    let Some((1, count)) = split_part(&name) else { return Vec::new() };
    (2..=count).filter_map(|part| split_part_name(&name, part)).map(|n| model.with_file_name(n)).collect()
}

/// A model on Hugging Face: repo, GGUF and optional vision projector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSource {
    /// `owner/name`.
    pub repo: String,
    /// File in the repo (may contain `/`).
    pub file: String,
    pub mmproj: Option<String>,
    /// Repo of `mmproj` when it is not `repo` (a catalog model whose repo has no projector).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mmproj_repo: Option<String>,
    /// Other parts from elsewhere (a catalog model); the other parts of a split file of `repo`
    /// are found by name at download time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shards: Vec<ShardSource>,
}

impl ModelSource {
    /// A catalog id (`qwen4-35b-uncensored`), `hf:owner/name/file.gguf`, `owner/name/file.gguf` or a
    /// `https://huggingface.co/owner/name/(resolve|blob)/main/file.gguf` link. `mmproj` (a file of
    /// the same repo) replaces the catalog's projector; `none` downloads none.
    pub fn parse(spec: &str, mmproj: Option<&str>) -> anyhow::Result<Self> {
        let spec = spec.trim();
        let mut source = if let Some(model) = catalog_model(spec) {
            model.source()
        } else {
            let rest = spec.strip_prefix("hf:").unwrap_or(spec);
            let rest = rest
                .strip_prefix("https://huggingface.co/")
                .or_else(|| rest.strip_prefix("http://huggingface.co/"))
                .or_else(|| rest.strip_prefix("huggingface.co/"))
                .unwrap_or(rest);
            let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
            if parts.len() < 3 {
                bail!(
                    "'{spec}' is neither a catalog id ({}) nor hf:<owner>/<repo>/<file.gguf>",
                    CATALOG.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")
                );
            }
            // A pasted link: owner/name/resolve/main/file or owner/name/blob/main/file.
            let file_parts =
                if parts.len() > 4 && matches!(parts[2], "resolve" | "blob") { &parts[4..] } else { &parts[2..] };
            let file = file_parts.join("/");
            let file = file.split(['?', '#']).next().unwrap_or(&file).to_string();
            if !file.to_ascii_lowercase().ends_with(".gguf") {
                bail!("'{file}' is not a .gguf file");
            }
            ModelSource {
                repo: format!("{}/{}", parts[0], parts[1]),
                file,
                mmproj: None,
                mmproj_repo: None,
                shards: Vec::new(),
            }
        };
        if let Some(mmproj) = mmproj.map(str::trim).filter(|m| !m.is_empty()) {
            source.mmproj = if mmproj.eq_ignore_ascii_case("none") { None } else { Some(mmproj.to_string()) };
            source.mmproj_repo = None;
        }
        if source.repo.split('/').count() != 2 || source.repo.contains("..") || source.file.contains("..") {
            bail!("'{}' is not a valid Hugging Face repo / file", spec);
        }
        Ok(source)
    }

    /// `hf:owner/name/file`.
    pub fn spec(&self) -> String {
        format!("hf:{}/{}", self.repo, self.file)
    }

    /// The catalog entry for this exact repo + file.
    pub fn catalog(&self) -> Option<&'static CatalogModel> {
        CATALOG
            .iter()
            .find(|m| m.repo.eq_ignore_ascii_case(&self.repo) && m.model.name.eq_ignore_ascii_case(&self.file))
    }

    /// Folder the files go to under `models_dir`.
    pub fn dest_dir(&self, models_dir: &Path) -> PathBuf {
        models_dir.join(repo_dir_name(&self.repo))
    }

    /// Model path after the download.
    pub fn model_path(&self, models_dir: &Path) -> PathBuf {
        self.dest_dir(models_dir).join(file_leaf(&self.file))
    }

    /// Projector path after the download.
    pub fn mmproj_path(&self, models_dir: &Path) -> Option<PathBuf> {
        self.mmproj.as_ref().map(|m| self.dest_dir(models_dir).join(file_leaf(m)))
    }
}

/// `owner/name` -> `owner--name` (one folder per repo, like the Hugging Face cache).
pub fn repo_dir_name(repo: &str) -> String {
    repo.trim().replace('/', "--").replace(['\\', ':'], "_")
}

/// `owner--name` -> `owner/name`.
fn repo_from_dir_name(name: &str) -> Option<String> {
    let (owner, repo) = name.split_once("--")?;
    (!owner.is_empty() && !repo.is_empty()).then(|| format!("{owner}/{repo}"))
}

/// Last path part of a repo file (`sub/x.gguf` -> `x.gguf`).
fn file_leaf(file: &str) -> &str {
    file.rsplit('/').next().unwrap_or(file)
}

// ---------------------------------------------------------------------------------------------
// Paths

/// `%LOCALAPPDATA%\BonsaiH3Writer\runtime`; with `BH3_CONFIG_DIR` set, `<config dir>\runtime`
/// (tests and portable use keep everything in one place).
pub fn default_runtime_dir() -> PathBuf {
    match std::env::var_os(crate::config::CONFIG_DIR_ENV) {
        Some(d) if !d.is_empty() => PathBuf::from(d).join("runtime"),
        _ => dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join(crate::APP_ID).join("runtime"),
    }
}

/// The runtime folder (`runtime.dir`, else [`default_runtime_dir`]).
pub fn runtime_dir(cfg: &AppConfig) -> PathBuf {
    cfg.runtime.dir.clone().filter(|d| !d.as_os_str().is_empty()).unwrap_or_else(default_runtime_dir)
}

/// Where models are stored (`runtime.models_dir`, else `<runtime>\models`).
pub fn models_dir(cfg: &AppConfig) -> PathBuf {
    cfg.runtime
        .models_dir
        .clone()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| runtime_dir(cfg).join("models"))
}

/// `<runtime>\bin`.
pub fn bin_dir(cfg: &AppConfig) -> PathBuf {
    runtime_dir(cfg).join("bin")
}

/// `<runtime>\bin\<tag>-<backend>`.
pub fn build_dir(cfg: &AppConfig, tag: &str, backend: Backend) -> PathBuf {
    bin_dir(cfg).join(format!("{tag}-{}", backend.id()))
}

/// `<runtime>\ffmpeg\bin`: ffmpeg + ffprobe that llama-server decodes video input with (it runs
/// them from its PATH, where the app puts this folder when it starts Bonsai).
pub fn ffmpeg_dir(cfg: &AppConfig) -> PathBuf {
    runtime_dir(cfg).join("ffmpeg").join("bin")
}

/// `dir` holds both ffmpeg and ffprobe (what llama-server's video input needs).
pub fn has_video_tools(dir: &Path) -> bool {
    let exe = |name: &str| dir.join(if cfg!(windows) { format!("{name}.exe") } else { name.to_string() });
    exe("ffmpeg").is_file() && exe("ffprobe").is_file()
}

/// [`ffmpeg_dir`] when it holds ffmpeg and ffprobe.
pub fn video_tools_dir(cfg: &AppConfig) -> Option<PathBuf> {
    Some(ffmpeg_dir(cfg)).filter(|d| has_video_tools(d))
}

/// `<runtime>\downloads` (zips while they download).
pub fn downloads_dir(cfg: &AppConfig) -> PathBuf {
    runtime_dir(cfg).join("downloads")
}

/// The Hugging Face token: `runtime.hf_token`, else `HF_TOKEN`.
pub fn hf_token(cfg: &AppConfig) -> Option<String> {
    cfg.runtime
        .hf_token
        .clone()
        .or_else(|| std::env::var(HF_TOKEN_ENV).ok())
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
}

/// Free bytes on the drive of `path` (the nearest existing folder). `None` when unknown.
pub fn free_space(path: &Path) -> Option<u64> {
    let existing = path.ancestors().find(|p| p.is_dir())?;
    disk_free(existing)
}

#[cfg(windows)]
fn disk_free(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(dir: *const u16, free: *mut u64, total: *mut u64, total_free: *mut u64) -> i32;
    }
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut free = 0u64;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the out pointers are valid or null.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn disk_free(_dir: &Path) -> Option<u64> {
    None
}

/// `5.5 GB` / `600 MB` (binary units, like Explorer).
pub fn fmt_bytes(bytes: u64) -> String {
    let mb = bytes as f64 / (1024.0 * 1024.0);
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else {
        format!("{mb:.0} MB")
    }
}

// ---------------------------------------------------------------------------------------------
// Server builds

/// Which llama-server build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Backend {
    #[serde(rename = "cuda-12.4")]
    Cuda124,
    #[serde(rename = "cuda-13.5")]
    Cuda135,
    #[serde(rename = "vulkan")]
    Vulkan,
    #[serde(rename = "cpu")]
    Cpu,
}

impl Backend {
    pub const ALL: [Backend; 4] = [Backend::Cuda135, Backend::Cuda124, Backend::Vulkan, Backend::Cpu];

    /// `cuda-12.4`, `cuda-13.5`, `vulkan`, `cpu`.
    pub fn id(self) -> &'static str {
        match self {
            Backend::Cuda124 => "cuda-12.4",
            Backend::Cuda135 => "cuda-13.5",
            Backend::Vulkan => "vulkan",
            Backend::Cpu => "cpu",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Backend::Cuda124 => "CUDA 12.4",
            Backend::Cuda135 => "CUDA 13.5",
            Backend::Vulkan => "Vulkan",
            Backend::Cpu => "CPU",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|b| b.id() == id || b.id().replace(['-', '.'], "") == id.replace(['-', '.'], ""))
    }

    /// Release assets, extracted into one folder in this order.
    pub fn assets(self, tag: &str) -> Vec<String> {
        match self {
            Backend::Cuda124 | Backend::Cuda135 => {
                let cuda = if self == Backend::Cuda124 { "12.4" } else { "13.5" };
                vec![
                    format!("llama-{tag}-bin-win-cuda-{cuda}-x64.zip"),
                    format!("cudart-llama-bin-win-cuda-{cuda}-x64.zip"),
                ]
            }
            Backend::Vulkan => vec![format!("llama-{tag}-bin-win-vulkan-x64.zip")],
            Backend::Cpu => vec![format!("llama-{tag}-bin-win-cpu-x64.zip")],
        }
    }

    /// Download size of [`RELEASE_TAG`]'s assets.
    pub fn download_bytes(self) -> u64 {
        self.assets(RELEASE_TAG).iter().map(|a| known_asset(a).map_or(0, |k| k.bytes)).sum()
    }

    /// A GPU build (CUDA / Vulkan).
    pub fn is_gpu(self) -> bool {
        self != Backend::Cpu
    }
}

impl std::fmt::Display for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.id())
    }
}

/// Sizes and sha256 digests of [`RELEASE_TAG`]'s Windows x64 assets (GitHub releases API,
/// 2026-12-08); other tags are looked up in the API at download time.
const KNOWN_ASSETS: [CatalogFile; 6] = [
    CatalogFile {
        name: "llama-b13056-bin-win-cuda-12.4-x64.zip",
        bytes: 376_890_746,
        sha256: "784b39ee721631fdb149415d634531bf5f4cfe79b454bfbfadb64027d4efeecc",
    },
    CatalogFile {
        name: "llama-b13056-bin-win-cuda-13.5-x64.zip",
        bytes: 235_317_502,
        sha256: "f9d68ac70fadcd7e03b9e2aad43d40c1137050e204683af09d655c94f102da23",
    },
    CatalogFile {
        name: "cudart-llama-bin-win-cuda-12.4-x64.zip",
        bytes: 391_443_627,
        sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6",
    },
    CatalogFile {
        name: "cudart-llama-bin-win-cuda-13.5-x64.zip",
        bytes: 426_314_199,
        sha256: "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba",
    },
    CatalogFile {
        name: "llama-b13056-bin-win-vulkan-x64.zip",
        bytes: 38_717_198,
        sha256: "c969971b327c8d7b64f28a7d685fda22a94edaeb67e2710d5ff70937adcb20c5",
    },
    CatalogFile {
        name: "llama-b13056-bin-win-cpu-x64.zip",
        bytes: 25_635_717,
        sha256: "9cbd45d376128061f586b3c84b964ea85161a956607d4d6297f94b2780451a09",
    },
];

fn known_asset(name: &str) -> Option<CatalogFile> {
    KNOWN_ASSETS.iter().find(|a| a.name == name).copied()
}

/// The build [`choose_backend`] picked and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackendChoice {
    pub backend: Backend,
    /// `CUDA Version` of the NVIDIA driver (`None`: no driver / nvidia-smi).
    pub cuda: Option<(u32, u32)>,
    pub reason: String,
}

/// `CUDA Version: 13.0` (or `CUDA UMD Version`) from `nvidia-smi`'s banner.
pub fn cuda_version(nvidia_smi: &str) -> Option<(u32, u32)> {
    let re = regex::Regex::new(r"CUDA(?:\s+UMD)?\s+Version:\s+(\d+)\.(\d+)").ok()?;
    let caps = re.captures(nvidia_smi)?;
    Some((caps[1].parse().ok()?, caps[2].parse().ok()?))
}

/// The build for this PC: CUDA >= 13.5 -> 13.5, >= 12.4 -> 12.4; else Vulkan when `vulkaninfo`
/// exists, else CPU. `nvidia_smi`: its output, `None` when it is missing.
pub fn choose_backend(nvidia_smi: Option<&str>, vulkan: bool) -> BackendChoice {
    let cuda = nvidia_smi.and_then(cuda_version);
    let fallback = if vulkan { Backend::Vulkan } else { Backend::Cpu };
    let fallback_note =
        if vulkan { "the Vulkan build is used" } else { "the CPU build is used (slow: an answer takes minutes)" };
    let (backend, reason) = match cuda {
        Some((major, minor)) if (major, minor) >= (13, 5) => {
            (Backend::Cuda135, format!("NVIDIA driver with CUDA {major}.{minor}: CUDA 13.5 build"))
        }
        Some((major, minor)) if (major, minor) >= (12, 4) => {
            (Backend::Cuda124, format!("NVIDIA driver with CUDA {major}.{minor}: CUDA 12.4 build"))
        }
        Some((major, minor)) => (
            fallback,
            format!(
                "The NVIDIA driver only supports CUDA {major}.{minor} (12.4 or newer is needed) - update the driver \
                 for the GPU build; until then {fallback_note}"
            ),
        ),
        None if nvidia_smi.is_some() => {
            (fallback, format!("nvidia-smi did not report a CUDA version - {fallback_note}"))
        }
        None => (
            fallback,
            format!(
                "No NVIDIA driver found (nvidia-smi is missing) - install the NVIDIA driver for the CUDA build; \
                 until then {fallback_note}"
            ),
        ),
    };
    BackendChoice { backend, cuda, reason }
}

/// [`choose_backend`] for this PC (runs `nvidia-smi`, looks for `vulkaninfo` on PATH).
pub fn detect_backend() -> BackendChoice {
    let smi = crate::gpu::nvidia_smi_candidates().into_iter().find_map(|exe| {
        let out = crate::server::run_hidden(&exe, std::iter::empty::<&str>(), Duration::from_secs(8)).ok()?;
        (out.success || !out.stdout.is_empty()).then_some(out.stdout)
    });
    choose_backend(smi.as_deref(), on_path(if cfg!(windows) { "vulkaninfo.exe" } else { "vulkaninfo" }))
}

/// A program file on PATH.
fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(name).is_file()))
}

/// Files of a release zip (or a Bonsai-demo `bin` folder) a server build needs: `llama-server.exe`
/// and the DLLs, without the other tools (`llama-cli.exe`, ...) and their `*-impl.dll`.
pub fn keep_server_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    if name == SERVER_EXE {
        return true;
    }
    if !name.ends_with(".dll") {
        return false;
    }
    !name.ends_with("-impl.dll") || name == "llama-server-impl.dll"
}

/// Extract the server files of a zip into `dest` (flat: folders in the zip are dropped).
/// Returns the file names written.
pub fn extract_server_zip(zip_path: &Path, dest: &Path) -> anyhow::Result<Vec<String>> {
    let file = File::open(zip_path).with_context(|| format!("opening {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file))
        .with_context(|| format!("{} is not a zip file", zip_path.display()))?;
    fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut written = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).with_context(|| format!("reading {}", zip_path.display()))?;
        if entry.is_dir() {
            continue;
        }
        // Only the bare file name counts, so an entry can never land outside `dest`.
        let Some(name) = entry.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        else {
            continue;
        };
        if !keep_server_file(&name) {
            continue;
        }
        let out_path = dest.join(&name);
        let mut out = File::create(&out_path).with_context(|| format!("writing {}", out_path.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| io_error(e, &out_path))?;
        written.push(name);
    }
    Ok(written)
}

/// `build.json` in a server build folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildInfo {
    pub tag: String,
    pub backend: String,
    /// Where it came from (asset names or the imported folder).
    #[serde(default)]
    pub source: Vec<String>,
}

/// A server build in `<runtime>\bin`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledBuild {
    pub dir: PathBuf,
    pub exe: PathBuf,
    pub tag: String,
    /// `cuda-13.5`, ... (from `build.json`, the demo's `.llama_release` or the folder name).
    pub backend: String,
}

/// Server builds under `<runtime>\bin` (folders with `llama-server.exe`), GPU builds first.
pub fn installed_builds(cfg: &AppConfig) -> Vec<InstalledBuild> {
    let Ok(entries) = fs::read_dir(bin_dir(cfg)) else { return Vec::new() };
    let mut builds: Vec<InstalledBuild> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|dir| dir.is_dir() && !file_name(dir).starts_with('.'))
        .filter_map(|dir| {
            let exe = dir.join(SERVER_EXE);
            if !exe.is_file() {
                return None;
            }
            let (tag, backend) = match read_build_info(&dir) {
                Some(info) => (info.tag, info.backend),
                None => split_build_dir_name(&file_name(&dir)),
            };
            Some(InstalledBuild { dir, exe, tag, backend })
        })
        .collect();
    let rank = |b: &InstalledBuild| {
        Backend::from_id(&b.backend).map_or(9, |k| Backend::ALL.iter().position(|x| *x == k).unwrap_or(9))
    };
    builds.sort_by_key(|b| (b.tag != RELEASE_TAG, rank(b), file_name(&b.dir)));
    builds
}

/// `<tag>-<backend>` folder name -> (tag, backend): `b13056-cuda-13.5` -> (`b13056`, `cuda-13.5`),
/// also an imported build of another release (`prism-b10787-73bfe6c-cuda-13.3`); `?` when the
/// backend is not recognised.
fn split_build_dir_name(name: &str) -> (String, String) {
    let lower = name.to_ascii_lowercase();
    for kind in ["-cuda-", "-vulkan", "-cpu", "-hip"] {
        if let Some(at) = lower.rfind(kind) {
            return (name[..at].to_string(), name[at + 1..].to_string());
        }
    }
    (name.to_string(), "?".to_string())
}

fn read_build_info(dir: &Path) -> Option<BuildInfo> {
    serde_json::from_str(&fs::read_to_string(dir.join(BUILD_INFO_FILE)).ok()?).ok()
}

/// `cuda`, `hip`, `vulkan` or `cpu` for a llama-server.exe: by its folder name (`bin\cuda`,
/// `bin\<tag>-cuda-13.5`), else by the backend DLLs next to it. `None` when unknown.
pub fn build_kind(exe: &Path) -> Option<&'static str> {
    let dir = exe.parent()?;
    let name = file_name(dir).to_ascii_lowercase();
    for kind in ["cuda", "hip", "vulkan", "cpu"] {
        if name == kind || name.contains(&format!("-{kind}")) {
            return Some(kind);
        }
    }
    for (dll, kind) in [("ggml-cuda.dll", "cuda"), ("ggml-hip.dll", "hip"), ("ggml-vulkan.dll", "vulkan")] {
        if dir.join(dll).is_file() {
            return Some(kind);
        }
    }
    dir.join("ggml-base.dll").is_file().then_some("cpu")
}

// ---------------------------------------------------------------------------------------------
// Installed models

/// A model GGUF found in the models folder (or configured elsewhere).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct InstalledModel {
    /// File name without `.gguf` (what `bh3 models use` / `remove` take, besides a catalog id).
    pub id: String,
    pub path: PathBuf,
    pub bytes: u64,
    /// The vision projector next to it.
    pub mmproj: Option<PathBuf>,
    pub mmproj_bytes: Option<u64>,
    /// Hugging Face repo (from the `owner--name` folder).
    pub repo: Option<String>,
    /// Catalog entry with the same file name.
    pub catalog_id: Option<&'static str>,
    /// Inside the app's models folder (only those can be deleted from the app).
    pub managed: bool,
}

/// A model GGUF (not a projector, drafter, KV bias, partial download or a later part of a split
/// model: `-00002-of-00002.gguf` belongs to `-00001-of-00002.gguf`).
pub fn is_model_file(path: &Path) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    name.ends_with(".gguf")
        && !["mmproj", "dspark", "dflash", "kv-bias"].iter().any(|w| name.contains(w))
        && !name.starts_with('.')
        && split_part(&name).is_none_or(|(part, _)| part == 1)
}

fn is_mmproj_file(path: &Path) -> bool {
    let name = file_name(path).to_ascii_lowercase();
    name.ends_with(".gguf") && name.contains("mmproj")
}

/// The vision projector for `model`: a `*mmproj*.gguf` in the same folder, the one sharing the
/// longest name prefix with the model (`Ternary-Bonsai-2-27B-...` pairs with
/// `Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf`).
pub fn pair_mmproj(model: &Path) -> Option<PathBuf> {
    let dir = model.parent()?;
    let model_name = file_name(model).to_ascii_lowercase();
    let mut found: Vec<PathBuf> =
        fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && is_mmproj_file(p)).collect();
    found.sort();
    found.into_iter().max_by_key(|p| {
        let name = file_name(p).to_ascii_lowercase();
        let common = model_name.chars().zip(name.chars()).take_while(|(a, b)| a == b).count();
        // Q8_0 before BF16 at the same prefix (smaller, what the demo uses).
        (common, name.contains("q8_0"))
    })
}

/// Model GGUFs under `dir` (two folder levels), sorted by path.
pub fn scan_models(dir: &Path) -> Vec<InstalledModel> {
    let mut paths = Vec::new();
    collect_files(dir, 0, 2, &mut paths);
    paths.retain(|p| is_model_file(p));
    paths.sort_by_cached_key(|p| p.to_string_lossy().to_lowercase());
    paths.into_iter().map(|p| describe_model(&p, Some(dir))).collect()
}

/// Facts about one model file (`models_dir`: the app's folder, for `managed` and `repo`).
pub fn describe_model(path: &Path, models_dir: Option<&Path>) -> InstalledModel {
    let name = file_name(path);
    let mmproj = pair_mmproj(path);
    let managed = models_dir.is_some_and(|d| is_inside(path, d));
    let repo = path.parent().filter(|_| managed).and_then(|p| repo_from_dir_name(&file_name(p)));
    InstalledModel {
        id: name.strip_suffix(".gguf").or_else(|| name.strip_suffix(".GGUF")).unwrap_or(&name).to_string(),
        // All parts of a split model.
        bytes: std::iter::once(path.to_path_buf())
            .chain(other_split_parts(path))
            .map(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
            .sum(),
        mmproj_bytes: mmproj.as_ref().and_then(|m| fs::metadata(m).ok()).map(|m| m.len()),
        mmproj,
        repo,
        catalog_id: catalog_by_file(&name).map(|m| m.id),
        managed,
        path: path.to_path_buf(),
    }
}

/// The model `key` names: a catalog id, an id / file name (any case) or a path.
pub fn find_model<'a>(models: &'a [InstalledModel], key: &str) -> Option<&'a InstalledModel> {
    let key = key.trim();
    let lower = key.to_ascii_lowercase();
    models
        .iter()
        .find(|m| m.catalog_id.is_some_and(|id| id.eq_ignore_ascii_case(key)))
        .or_else(|| models.iter().find(|m| m.id.to_ascii_lowercase() == lower))
        .or_else(|| models.iter().find(|m| file_name(&m.path).to_ascii_lowercase() == lower))
        .or_else(|| models.iter().find(|m| same_file(&m.path, Path::new(key))))
}

/// Delete a model of the app's models folder: the GGUF and the other parts of a split one, their
/// `.part` files, and its projector when no other model in that folder uses it. Files outside
/// `models_dir` are never deleted.
pub fn remove_model(model: &InstalledModel, models_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if !is_inside(&model.path, models_dir) {
        bail!(
            "{} is not in the app's models folder ({}): it is your own file, so it is not deleted",
            model.path.display(),
            models_dir.display()
        );
    }
    let mut removed = Vec::new();
    for file in std::iter::once(model.path.clone()).chain(other_split_parts(&model.path)) {
        remove_file_if_exists(&file, &mut removed)?;
        remove_file_if_exists(&part_path(&file), &mut removed)?;
    }
    if let Some(mmproj) = &model.mmproj {
        let shared = model
            .path
            .parent()
            .map(|dir| scan_models(dir).iter().any(|m| m.mmproj.as_deref().is_some_and(|p| same_file(p, mmproj))))
            .unwrap_or(false);
        if !shared && is_inside(mmproj, models_dir) {
            remove_file_if_exists(mmproj, &mut removed)?;
        }
    }
    if let Some(dir) = model.path.parent() {
        // An empty repo folder goes too.
        if is_inside(dir, models_dir) && fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none()) {
            let _ = fs::remove_dir(dir);
        }
    }
    Ok(removed)
}

fn remove_file_if_exists(path: &Path, removed: &mut Vec<PathBuf>) -> anyhow::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => {
            removed.push(path.to_path_buf());
            Ok(())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(in_use_error(e, path)),
    }
}

// ---------------------------------------------------------------------------------------------
// Model switch

/// Load time of a model that fits the GPU (Bonsai 27B from the Bonsai-demo folder took 10-22 s
/// on the 8 GB laptop).
const LOAD_SECS_GPU: u32 = 15;
/// Load time of a model with a [`tuned_launch`] (Qwen4 35B A3B).
const LOAD_SECS_TUNED: u32 = 25;

/// How a [`ModelChoice`] starts its model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ChoiceStart {
    /// The launcher of the Bonsai-demo folder (`bonsai_dir`, no `runtime.model`).
    Folder { dir: PathBuf },
    /// A remembered model GGUF, started directly (`runtime.model` / `runtime.mmproj`).
    Model { model: PathBuf, mmproj: Option<PathBuf> },
}

/// One entry of the model switch (top bar, Models area, `bh3 models switch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelChoice {
    /// Short name: "Bonsai" for the folder, the catalog label (`Qwen4 35B A3B`) or the file stem.
    pub label: String,
    /// One line on speed and memory.
    pub note: String,
    #[serde(flatten)]
    pub start: ChoiceStart,
    /// Catalog id of the model file (`qwen4-35b-uncensored`).
    pub catalog_id: Option<&'static str>,
    /// What the next start uses.
    pub active: bool,
    /// The files are there (a choice whose files are gone is only listed while it is active).
    pub usable: bool,
    /// About how many seconds it takes to load, when known.
    pub load_secs: Option<u32>,
}

impl ModelChoice {
    /// The Bonsai-demo folder start.
    pub fn is_folder(&self) -> bool {
        matches!(self.start, ChoiceStart::Folder { .. })
    }

    /// The model file (`None` for the folder).
    pub fn model(&self) -> Option<&Path> {
        match &self.start {
            ChoiceStart::Model { model, .. } => Some(model),
            ChoiceStart::Folder { .. } => None,
        }
    }

    /// The path it starts from, for a tooltip.
    pub fn path(&self) -> &Path {
        match &self.start {
            ChoiceStart::Folder { dir } => dir,
            ChoiceStart::Model { model, .. } => model,
        }
    }

    /// "it loads in about 35 s" (empty when unknown).
    pub fn load_text(&self) -> String {
        self.load_secs.map(|s| format!("it loads in about {s} s")).unwrap_or_default()
    }

    /// Lowercase names `bh3 models switch` matches: "bonsai" for the folder, the label, the
    /// catalog id, the file stem and the file name.
    fn keys(&self) -> Vec<String> {
        let mut keys = vec![self.label.to_lowercase()];
        if self.is_folder() {
            keys.push("bonsai".into());
        }
        keys.extend(self.catalog_id.map(str::to_lowercase));
        if let Some(model) = self.model() {
            let name = file_name(model).to_lowercase();
            keys.extend(name.strip_suffix(".gguf").map(str::to_string));
            keys.push(name);
        }
        keys
    }
}

/// What the model switch offers: "Bonsai" (the Bonsai-demo folder, when it is set and usable)
/// and every remembered model whose file is there ([`crate::config::RuntimeConfig::remembered`],
/// plus the model in use when it is not remembered). A choice whose files are gone is left out
/// unless it is the active one (then `usable` is false). Reads the disk (the folder's files).
pub fn model_choices(cfg: &AppConfig) -> Vec<ModelChoice> {
    let runtime_on = cfg.runtime.is_active();
    let mut out = Vec::new();
    if let Some(dir) = cfg.bonsai_dir.as_ref().filter(|d| !d.as_os_str().is_empty()) {
        let usable = crate::server::BonsaiInstall::detect(dir).is_ok_and(|i| i.is_usable());
        if usable || !runtime_on {
            out.push(ModelChoice {
                label: "Bonsai".into(),
                note: if usable {
                    "Bonsai-demo folder: fast, all on the GPU".into()
                } else {
                    format!("Bonsai-demo folder not usable: {}", dir.display())
                },
                start: ChoiceStart::Folder { dir: dir.clone() },
                catalog_id: None,
                active: !runtime_on,
                usable,
                load_secs: Some(LOAD_SECS_GPU),
            });
        }
    }
    let mut remembered = cfg.runtime.remembered.clone();
    if let Some(model) = cfg.runtime.model.as_ref().filter(|_| runtime_on) {
        if !remembered.iter().any(|r| same_file(&r.model, model)) {
            remembered.push(RememberedModel { model: model.clone(), mmproj: cfg.runtime.mmproj.clone() });
        }
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for entry in remembered {
        if seen.iter().any(|s| same_file(s, &entry.model)) {
            continue;
        }
        seen.push(entry.model.clone());
        let active = runtime_on && cfg.runtime.model.as_deref().is_some_and(|m| same_file(m, &entry.model));
        let usable = entry.model.is_file();
        if !usable && !active {
            continue;
        }
        // The active one starts with the projector in use.
        let mmproj = if active { cfg.runtime.mmproj.clone() } else { entry.mmproj };
        out.push(file_choice(entry.model, mmproj, active, usable));
    }
    // Two files with the same catalog label: the second is named by its file.
    for i in 1..out.len() {
        if out[..i].iter().any(|c| c.label.eq_ignore_ascii_case(&out[i].label)) {
            if let Some(stem) = out[i].model().map(file_name) {
                out[i].label = stem.strip_suffix(".gguf").unwrap_or(&stem).to_string();
            }
        }
    }
    out
}

fn file_choice(model: PathBuf, mmproj: Option<PathBuf>, active: bool, usable: bool) -> ModelChoice {
    let name = file_name(&model);
    let catalog = catalog_by_file(&name);
    let label = model_file_label(&name);
    let note = if !usable {
        format!("File not found: {}", model.display())
    } else if let Some(c) = catalog {
        c.brief.to_string()
    } else {
        let size = fs::metadata(&model).map(|m| fmt_bytes(m.len())).unwrap_or_default();
        let vision = if mmproj.is_some() { "with vision" } else { "no vision" };
        format!("{size} GGUF, {vision}")
    };
    let load_secs = if tuned_launch(&model).is_some() { Some(LOAD_SECS_TUNED) } else { catalog.map(|_| LOAD_SECS_GPU) };
    ModelChoice {
        label,
        note,
        start: ChoiceStart::Model { model, mmproj },
        catalog_id: catalog.map(|c| c.id),
        active,
        usable,
        load_secs,
    }
}

/// The choice `name` means (any case): "bonsai", a label, a catalog id, a file stem or name, a
/// path of a remembered model, else the one choice whose name starts with it ("bonsai 2.5").
pub fn find_choice<'a>(choices: &'a [ModelChoice], name: &str) -> Result<&'a ModelChoice, String> {
    let key = name.trim().to_lowercase();
    let names = || choices.iter().map(|c| c.label.as_str()).collect::<Vec<_>>().join(", ");
    if key.is_empty() {
        return Err(format!("name a model: {}", names()));
    }
    if let Some(c) = choices.iter().find(|c| c.keys().contains(&key)) {
        return Ok(c);
    }
    if let Some(c) = choices.iter().find(|c| c.model().is_some_and(|m| same_file(m, Path::new(name.trim())))) {
        return Ok(c);
    }
    let found: Vec<&ModelChoice> = choices.iter().filter(|c| c.keys().iter().any(|k| k.starts_with(&key))).collect();
    match found.as_slice() {
        [one] => Ok(one),
        [] if choices.is_empty() => Err(format!(
            "no model to switch to: set a Bonsai-demo folder (`bh3 install set <DIR>`) or use a model \
             (`bh3 models use <file.gguf>`) first, not '{}'",
            name.trim()
        )),
        [] => Err(format!("no model '{}' to switch to: {}", name.trim(), names())),
        many => Err(format!(
            "'{}' fits more than one model: {}",
            name.trim(),
            many.iter().map(|c| c.label.as_str()).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Make `choice` the one the next start uses (the config is not saved here). A remembered model
/// is used with its projector; the folder switches the app's runtime off.
pub fn apply_choice(cfg: &mut AppConfig, choice: &ModelChoice) {
    match &choice.start {
        ChoiceStart::Folder { dir } => {
            cfg.bonsai_dir = Some(dir.clone());
            cfg.runtime.model = None;
            cfg.runtime.mmproj = None;
        }
        ChoiceStart::Model { model, mmproj } => cfg.runtime.use_model(model.clone(), mmproj.clone()),
    }
}

/// The short name texts use for the model the app talks to: "Bonsai", "Qwen4 35B A3B Uncensored", a file
/// stem, or "The model" when none is known. `Display` gives the form that starts a sentence;
/// [`mid`](Self::mid) the one inside a sentence ("Start the model").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelName(Option<String>);

impl ModelName {
    /// What texts say when no model is chosen or known.
    pub const UNKNOWN: &'static str = "The model";

    /// A known name (empty: unknown).
    pub fn new(name: impl Into<String>) -> Self {
        let name = name.into();
        Self(Some(name).filter(|n| !n.trim().is_empty()))
    }

    /// The name inside a sentence: the name itself, or "the model".
    pub fn mid(&self) -> &str {
        self.0.as_deref().unwrap_or("the model")
    }

    /// The name, `None` when unknown.
    pub fn known(&self) -> Option<&str> {
        self.0.as_deref()
    }

    /// `template` with `{model}` filled in (at its start the sentence form, else [`mid`](Self::mid)).
    pub fn fill(&self, template: &str) -> String {
        match template.strip_prefix("{model}") {
            Some(rest) => format!("{self}{}", rest.replace("{model}", self.mid())),
            None => template.replace("{model}", self.mid()),
        }
    }
}

impl std::fmt::Display for ModelName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0.as_deref().unwrap_or(Self::UNKNOWN))
    }
}

/// The short name of a model file: its catalog label ("Qwen4 35B A3B Uncensored"), the label of the
/// catalog file it is another uncensored version of (both names without "-Uncensored",
/// "-Heretic", "-v2" match, and the file has such a tag), or its file stem.
pub fn model_file_label(file_name: &str) -> String {
    let bare = without_uncensored_tags(file_name);
    let remake = || {
        (bare.len() != file_name.len())
            .then(|| CATALOG.iter().find(|c| without_uncensored_tags(c.model.name).eq_ignore_ascii_case(&bare)))
            .flatten()
    };
    match catalog_by_file(file_name).or_else(remake) {
        Some(c) => c.label.to_string(),
        None => {
            file_name.strip_suffix(".gguf").or_else(|| file_name.strip_suffix(".GGUF")).unwrap_or(file_name).to_string()
        }
    }
}

/// `file_name` without the tags uncensored remakes add ("-Uncensored", "-Heretic", "-v2").
fn without_uncensored_tags(file_name: &str) -> String {
    let mut name = file_name.to_string();
    for tag in ["-Uncensored", "-Heretic", "-v2"] {
        while let Some(at) = name.to_ascii_lowercase().find(&tag.to_ascii_lowercase()) {
            name.replace_range(at..at + tag.len(), "");
        }
    }
    name
}

/// The name texts use for the model the app talks to (GUI, CLI and service). The running
/// server's model (`running`: its `/props` `model_path`) is the truth when the server is up: a
/// Bonsai model inside the Bonsai-demo folder while the folder is chosen is "Bonsai" (a file the
/// catalog does not know there too), any other is named by [`model_file_label`] (a non-Bonsai file
/// kept in that folder keeps its own name). Else the chosen one: the app's runtime model (`runtime.model`)
/// by its label, the Bonsai-demo folder as "Bonsai", none: [`ModelName::UNKNOWN`]. Reads only
/// the config (no disk), so it is cheap enough for every frame.
pub fn model_name(cfg: &AppConfig, running: Option<&str>) -> ModelName {
    let folder = cfg.bonsai_dir.as_deref().filter(|d| !d.as_os_str().is_empty());
    if let Some(path) = running.map(str::trim).filter(|p| !p.is_empty()) {
        let path = Path::new(path);
        let name = file_name(path);
        let folder_run = folder.is_some_and(|dir| !cfg.runtime.is_active() && is_inside(path, dir));
        match catalog_by_file(&name) {
            Some(c) if !(folder_run && c.label.starts_with("Bonsai")) => return ModelName::new(c.label),
            _ if folder_run => return ModelName::new("Bonsai"),
            _ if !name.is_empty() => return ModelName::new(model_file_label(&name)),
            _ => {}
        }
    }
    match cfg.runtime.model.as_deref().filter(|_| cfg.runtime.is_active()) {
        Some(model) => ModelName::new(model_file_label(&file_name(model))),
        None if folder.is_some() => ModelName::new("Bonsai"),
        None => ModelName::default(),
    }
}

// ---------------------------------------------------------------------------------------------
// Visual C++ runtime check

/// DLLs that `exe` and the DLLs next to it import, which are neither next to it nor in the
/// Windows system folder (`api-ms-win-*` API sets are part of Windows and skipped). On a fresh
/// PC that is typically the Visual C++ runtime: `VCRUNTIME140.dll`, `MSVCP140.dll`,
/// `VCOMP140.DLL`. Empty when everything is there or outside Windows.
pub fn missing_system_dlls(exe: &Path) -> Vec<String> {
    let Some(dir) = exe.parent() else { return Vec::new() };
    let system = system_dir();
    let mut files: Vec<PathBuf> = vec![exe.to_path_buf()];
    if let Ok(entries) = fs::read_dir(dir) {
        files.extend(
            entries.flatten().map(|e| e.path()).filter(|p| file_name(p).to_ascii_lowercase().ends_with(".dll")),
        );
    }
    let local: HashSet<String> = files.iter().map(|p| file_name(p).to_ascii_lowercase()).collect();
    let mut missing: Vec<String> = Vec::new();
    for file in &files {
        for import in pe_imports(file).unwrap_or_default() {
            let lower = import.to_ascii_lowercase();
            if lower.starts_with("api-ms-") || lower.starts_with("ext-ms-") || local.contains(&lower) {
                continue;
            }
            let present = system.as_ref().is_none_or(|s| s.join(&import).is_file());
            if !present && !missing.iter().any(|m| m.eq_ignore_ascii_case(&import)) {
                missing.push(import);
            }
        }
    }
    missing.sort_by_key(|m| m.to_ascii_lowercase());
    missing
}

/// The problem text for [`missing_system_dlls`] (`None` when nothing is missing).
pub fn missing_dlls_message(missing: &[String]) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let vc = missing.iter().any(|m| {
        let m = m.to_ascii_lowercase();
        m.starts_with("vcruntime") || m.starts_with("msvcp") || m.starts_with("vcomp") || m.starts_with("concrt")
    });
    let list = missing.join(", ");
    Some(if vc {
        format!(
            "llama-server needs the Microsoft Visual C++ runtime, which is not installed ({list} missing) - install \
             it from {VC_REDIST_URL} and start again"
        )
    } else {
        format!("llama-server needs DLLs that are not on this PC: {list}")
    })
}

#[cfg(windows)]
fn system_dir() -> Option<PathBuf> {
    let root = std::env::var_os("SystemRoot").or_else(|| std::env::var_os("windir"))?;
    Some(PathBuf::from(root).join("System32"))
}

#[cfg(not(windows))]
fn system_dir() -> Option<PathBuf> {
    None
}

/// Names of the DLLs a PE file (exe / dll) imports. Reads only the headers and the import table.
pub fn pe_imports(path: &Path) -> io::Result<Vec<String>> {
    let mut file = File::open(path)?;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "not a PE file");
    let mut read_at = |offset: u64, len: usize| -> io::Result<Vec<u8>> {
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len];
        let n = file.read(&mut buf)?;
        buf.truncate(n);
        Ok(buf)
    };
    let u16_at = |b: &[u8], o: usize| b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]));
    let u32_at = |b: &[u8], o: usize| b.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]));

    let head = read_at(0, 4096)?;
    if head.get(0..2) != Some(b"MZ") {
        return Err(invalid());
    }
    let pe = u32_at(&head, 0x3c).ok_or_else(invalid)? as usize;
    let hdr = read_at(pe as u64, 1024)?;
    if hdr.get(0..4) != Some(b"PE\0\0") {
        return Err(invalid());
    }
    let sections = u16_at(&hdr, 6).ok_or_else(invalid)? as usize;
    let opt_size = u16_at(&hdr, 20).ok_or_else(invalid)? as usize;
    let opt = 24;
    let magic = u16_at(&hdr, opt).ok_or_else(invalid)?;
    let data_dirs = opt + if magic == 0x20b { 112 } else { 96 };
    let import_rva = u32_at(&hdr, data_dirs + 8).ok_or_else(invalid)?;
    if import_rva == 0 {
        return Ok(Vec::new());
    }
    let table = read_at((pe + opt + opt_size) as u64, sections * 40)?;
    let mut secs = Vec::new();
    for i in 0..sections {
        let o = i * 40;
        let (Some(vsize), Some(va), Some(rsize), Some(raw)) =
            (u32_at(&table, o + 8), u32_at(&table, o + 12), u32_at(&table, o + 16), u32_at(&table, o + 20))
        else {
            break;
        };
        secs.push((va, vsize.max(rsize), raw));
    }
    let to_offset = |rva: u32| {
        secs.iter().find(|(va, size, _)| rva >= *va && rva < va + size).map(|(va, _, raw)| u64::from(rva - va + raw))
    };
    let mut names = Vec::new();
    let mut desc = to_offset(import_rva).ok_or_else(invalid)?;
    for _ in 0..512 {
        let d = read_at(desc, 20)?;
        let name_rva = u32_at(&d, 12).ok_or_else(invalid)?;
        if name_rva == 0 {
            break;
        }
        if let Some(off) = to_offset(name_rva) {
            let raw = read_at(off, 260)?;
            let end = raw.iter().position(|b| *b == 0).unwrap_or(raw.len());
            names.push(String::from_utf8_lossy(&raw[..end]).into_owned());
        }
        desc += 20;
    }
    Ok(names)
}

// ---------------------------------------------------------------------------------------------
// Downloads

/// Error of a download / task that was cancelled (find it with `err.downcast_ref::<Cancelled>()`).
/// A partial download stays as `<file>.part` and resumes next time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cancelled;

impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("cancelled - the partial download is kept and continues next time")
    }
}

impl std::error::Error for Cancelled {}

/// One file to download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub url: String,
    pub dest: PathBuf,
    /// Expected size (checked, and used for the free-space check and progress).
    pub size: Option<u64>,
    /// Expected sha256 (hex). The file is only installed when it matches.
    pub sha256: Option<String>,
    /// Bearer token, sent only to the host of `url`.
    pub token: Option<String>,
}

/// `<dest>.part`.
pub fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.as_os_str().to_owned();
    name.push(".part");
    PathBuf::from(name)
}

/// HTTP agent for downloads (proxy from the environment, redirects followed by hand).
pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .redirects(0)
        .user_agent(USER_AGENT)
        .try_proxy_from_env(true)
        .build()
}

/// Download `d.url` to `d.dest`, resuming `<dest>.part`. `progress(done, total)` is called after
/// every chunk. The file is renamed into place only when complete and (with `d.sha256`) its
/// checksum matches; a mismatch deletes the `.part`. Cancel returns [`Cancelled`] and keeps it.
pub fn download_file(
    agent: &ureq::Agent,
    d: &Download,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> anyhow::Result<()> {
    let part = part_path(&d.dest);
    if let Some(dir) = d.dest.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
    if d.size.is_some_and(|size| have > size) {
        fs::remove_file(&part).map_err(|e| io_error(e, &part))?;
        have = 0;
    }
    if let Some(size) = d.size {
        check_free_space(&d.dest, size.saturating_sub(have))?;
    }
    let mut hasher = Sha256::new();
    if have > 0 && d.sha256.is_some() {
        // The bytes already there count for the checksum.
        hash_file_into(&part, &mut hasher, cancel, &mut |n| progress(n, d.size))?;
    }

    let mut total = d.size;
    if d.size != Some(have) || have == 0 {
        let mut attempt = 0;
        let response = loop {
            attempt += 1;
            match get_following_redirects(agent, &d.url, d.token.as_deref(), have) {
                Ok(resp) => break resp,
                // The part is complete or broken: start over once.
                Err(GetError::RangeNotSatisfiable) if have > 0 && attempt == 1 => {
                    fs::remove_file(&part).map_err(|e| io_error(e, &part))?;
                    have = 0;
                    hasher = Sha256::new();
                }
                Err(GetError::RangeNotSatisfiable) => bail!("the server refused the download range for {}", d.url),
                Err(GetError::Other(e)) => return Err(e),
            }
        };
        let resumed = response.status() == 206;
        if have > 0 && !resumed {
            // The server sends the whole file again.
            have = 0;
            hasher = Sha256::new();
        }
        if total.is_none() {
            total = if resumed {
                response.header("Content-Range").and_then(|r| r.rsplit('/').next()).and_then(|t| t.trim().parse().ok())
            } else {
                response.header("Content-Length").and_then(|l| l.trim().parse().ok())
            };
        }
        let mut file = if have > 0 {
            OpenOptions::new().append(true).open(&part).map_err(|e| io_error(e, &part))?
        } else {
            File::create(&part).map_err(|e| io_error(e, &part))?
        };
        let mut reader = response.into_reader();
        let mut buf = vec![0u8; CHUNK];
        loop {
            if cancel.load(Ordering::Relaxed) {
                let _ = file.flush();
                return Err(Cancelled.into());
            }
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => {
                    let _ = file.flush();
                    bail!(
                        "the download of {} broke off after {} ({e}) - start it again to continue",
                        file_leaf(&d.url),
                        fmt_bytes(have)
                    );
                }
            };
            file.write_all(&buf[..n]).map_err(|e| io_error(e, &part))?;
            hasher.update(&buf[..n]);
            have += n as u64;
            progress(have, total);
        }
        file.sync_all().map_err(|e| io_error(e, &part))?;
    }
    if let Some(total) = total {
        if have != total {
            bail!(
                "the download of {} ended early ({} of {}) - start it again to continue",
                file_leaf(&d.url),
                fmt_bytes(have),
                fmt_bytes(total)
            );
        }
    }
    if let Some(want) = &d.sha256 {
        let got = hex(&hasher.finalize());
        if !got.eq_ignore_ascii_case(want.trim()) {
            let _ = fs::remove_file(&part);
            bail!(
                "checksum mismatch for {}: expected sha256 {want}, got {got} - the download was damaged and was \
                 deleted; download it again",
                file_name(&d.dest)
            );
        }
    }
    fs::rename(&part, &d.dest).map_err(|e| in_use_error(e, &d.dest))?;
    Ok(())
}

enum GetError {
    RangeNotSatisfiable,
    Other(anyhow::Error),
}

/// GET with `Range: bytes=<from>-` (when `from > 0`), following redirects by hand so the range
/// is kept and the token stays with its host.
fn get_following_redirects(
    agent: &ureq::Agent,
    url: &str,
    token: Option<&str>,
    from: u64,
) -> Result<ureq::Response, GetError> {
    let token_host = host_of(url);
    let mut current = url.to_string();
    for _ in 0..=MAX_REDIRECTS {
        let mut req = agent.get(&current);
        if from > 0 {
            req = req.set("Range", &format!("bytes={from}-"));
        }
        if let Some(token) = token.filter(|_| host_of(&current) == token_host) {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        match req.call() {
            Ok(resp) if (300..400).contains(&resp.status()) => {
                let Some(location) = resp.header("Location").map(str::to_string) else {
                    return Err(GetError::Other(anyhow::anyhow!("redirect without a location from {current}")));
                };
                current = join_url(&current, &location);
            }
            Ok(resp) => return Ok(resp),
            Err(ureq::Error::Status(416, _)) => return Err(GetError::RangeNotSatisfiable),
            Err(ureq::Error::Status(code, _)) => {
                return Err(GetError::Other(anyhow::anyhow!(status_message(code, url))))
            }
            Err(ureq::Error::Transport(t)) => {
                return Err(GetError::Other(anyhow::anyhow!(
                    "could not reach {}: {t} - check the internet connection",
                    host_of(&current)
                )))
            }
        }
    }
    Err(GetError::Other(anyhow::anyhow!("too many redirects for {url}")))
}

/// What an HTTP error status means for the user.
pub fn status_message(code: u16, url: &str) -> String {
    match code {
        401 | 403 => format!(
            "access denied ({code}) for {url}: the repo may be gated or private - accept its terms on huggingface.co \
             and set a Hugging Face token (Settings > Model server, `bh3 config set runtime.hf_token <TOKEN>` or \
             HF_TOKEN)"
        ),
        404 => format!("not found (404): {url} - check the repo and the file name"),
        429 => format!("too many requests (429) for {url} - wait a minute and try again"),
        500..=599 => format!("the server had an error ({code}) for {url} - try again later"),
        _ => format!("the download failed with HTTP {code}: {url}"),
    }
}

/// `scheme://host[:port]` of a URL (lowercase).
fn host_of(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    format!("{scheme}://{host}").to_ascii_lowercase()
}

/// A redirect `Location` against the URL that sent it.
fn join_url(base: &str, location: &str) -> String {
    if location.contains("://") {
        location.to_string()
    } else if location.starts_with("//") {
        let scheme = base.split_once("://").map_or("https", |(s, _)| s);
        format!("{scheme}:{location}")
    } else if location.starts_with('/') {
        format!("{}{location}", host_of_original_case(base))
    } else {
        let dir = base.rsplit_once('/').map_or(base, |(d, _)| d);
        format!("{dir}/{location}")
    }
}

fn host_of_original_case(url: &str) -> String {
    let (scheme, rest) = url.split_once("://").unwrap_or(("http", url));
    format!("{scheme}://{}", rest.split(['/', '?', '#']).next().unwrap_or(rest))
}

/// Error when the drive of `dest` has less than `need` (plus a reserve) free.
pub fn check_free_space(dest: &Path, need: u64) -> anyhow::Result<()> {
    if let Some(free) = free_space(dest) {
        if free < need.saturating_add(DISK_RESERVE) {
            bail!(
                "not enough disk space for {}: {} needed, {} free on that drive - free some space or choose another \
                 models folder (Settings > Model server)",
                file_name(dest),
                fmt_bytes(need),
                fmt_bytes(free)
            );
        }
    }
    Ok(())
}

/// An I/O error with the path, and a clear message for a full disk.
fn io_error(e: io::Error, path: &Path) -> anyhow::Error {
    if is_disk_full(&e) {
        anyhow::anyhow!("the disk is full while writing {} - free some space or choose another folder", path.display())
    } else {
        anyhow::anyhow!("{}: {e}", path.display())
    }
}

/// Like [`io_error`], naming a file Bonsai may hold open.
fn in_use_error(e: io::Error, path: &Path) -> anyhow::Error {
    if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(32) {
        anyhow::anyhow!("{} is in use (is the model running from it?) - stop the model first: {e}", path.display())
    } else {
        io_error(e, path)
    }
}

fn is_disk_full(e: &io::Error) -> bool {
    // ERROR_HANDLE_DISK_FULL (39), ERROR_DISK_FULL (112), ENOSPC (28).
    e.kind() == io::ErrorKind::StorageFull
        || matches!(e.raw_os_error(), Some(39) | Some(112))
        || (!cfg!(windows) && e.raw_os_error() == Some(28))
}

fn hash_file_into(
    path: &Path,
    hasher: &mut Sha256,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
) -> anyhow::Result<()> {
    let mut file = File::open(path).map_err(|e| io_error(e, path))?;
    let mut buf = vec![0u8; CHUNK * 4];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let n = file.read(&mut buf).map_err(|e| io_error(e, path))?;
        if n == 0 {
            return Ok(());
        }
        hasher.update(&buf[..n]);
        done += n as u64;
        progress(done);
    }
}

/// sha256 of a file (hex).
pub fn sha256_file(path: &Path, cancel: &AtomicBool) -> anyhow::Result<String> {
    let mut hasher = Sha256::new();
    hash_file_into(path, &mut hasher, cancel, &mut |_| {})?;
    Ok(hex(&hasher.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A file in a Hugging Face repo or a GitHub release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub path: String,
    pub size: Option<u64>,
    pub sha256: Option<String>,
}

/// The files of a Hugging Face tree listing (`/api/models/<repo>/tree/main?recursive=true`);
/// `lfs.oid` is the sha256.
pub fn parse_hf_tree(json: &str) -> anyhow::Result<Vec<RemoteFile>> {
    let value: serde_json::Value = serde_json::from_str(json).context("the Hugging Face file list is not JSON")?;
    let items = value.as_array().context("the Hugging Face file list is not a list")?;
    Ok(items
        .iter()
        .filter(|i| i.get("type").and_then(|t| t.as_str()) == Some("file"))
        .filter_map(|i| {
            Some(RemoteFile {
                path: i.get("path")?.as_str()?.to_string(),
                size: i.get("size").and_then(|s| s.as_u64()),
                sha256: i.pointer("/lfs/oid").and_then(|s| s.as_str()).map(str::to_string),
            })
        })
        .collect())
}

/// The assets of a GitHub release (`assets[].name/size/digest`, digest `sha256:<hex>`).
pub fn parse_release_assets(json: &str) -> anyhow::Result<Vec<RemoteFile>> {
    let value: serde_json::Value = serde_json::from_str(json).context("the GitHub release is not JSON")?;
    let assets = value.get("assets").and_then(|a| a.as_array()).context("the GitHub release lists no assets")?;
    Ok(assets
        .iter()
        .filter_map(|a| {
            Some(RemoteFile {
                path: a.get("name")?.as_str()?.to_string(),
                size: a.get("size").and_then(|s| s.as_u64()),
                sha256: a
                    .get("digest")
                    .and_then(|d| d.as_str())
                    .and_then(|d| d.strip_prefix("sha256:"))
                    .map(str::to_string),
            })
        })
        .collect())
}

/// GET a small JSON document, `tries` times (the Hugging Face API sometimes times out).
fn get_json_text(url: &str, token: Option<&str>, tries: usize) -> anyhow::Result<String> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .user_agent(USER_AGENT)
        .try_proxy_from_env(true)
        .build();
    let mut last = None;
    for attempt in 0..tries.max(1) {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(2 * attempt as u64));
        }
        let mut req = agent.get(url).set("Accept", "application/json");
        if let Some(token) = token {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        match req.call() {
            Ok(resp) => return resp.into_string().with_context(|| format!("reading {url}")),
            Err(ureq::Error::Status(code, _)) if code != 429 && code < 500 => bail!(status_message(code, url)),
            Err(e) => last = Some(e.to_string()),
        }
    }
    bail!("could not load {url}: {}", last.unwrap_or_default())
}

// ---------------------------------------------------------------------------------------------
// Tasks

/// Copy or move files out of a Bonsai-demo folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ImportMode {
    #[default]
    Copy,
    Move,
}

/// A download or import job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RuntimeTask {
    /// A model (and its vision projector) from Hugging Face into the models folder.
    DownloadModel(ModelSource),
    /// The llama-server build for a backend from GitHub into `<runtime>\bin`.
    DownloadServer(Backend),
    /// The server build, model and projector of a Bonsai-demo folder into the app's storage.
    Import { dir: PathBuf, mode: ImportMode },
    /// ffmpeg + ffprobe into [`ffmpeg_dir`] (Bonsai's video input).
    DownloadFfmpeg,
}

impl RuntimeTask {
    /// Short description (`Download Some-Model-Q4_K_M.gguf`).
    pub fn title(&self) -> String {
        match self {
            RuntimeTask::DownloadModel(src) => format!("Download {}", file_leaf(&src.file)),
            RuntimeTask::DownloadServer(backend) => format!("Download the {} server build", backend.label()),
            RuntimeTask::Import { dir, mode: ImportMode::Copy } => format!("Copy from {}", dir.display()),
            RuntimeTask::Import { dir, mode: ImportMode::Move } => format!("Move from {}", dir.display()),
            RuntimeTask::DownloadFfmpeg => "Download ffmpeg (video input)".to_string(),
        }
    }

    /// Files and folders the task writes (or, when moving, takes away): Bonsai must not start
    /// from them while it runs.
    pub fn targets(&self, cfg: &AppConfig) -> Vec<PathBuf> {
        let models = models_dir(cfg);
        match self {
            RuntimeTask::DownloadModel(src) => {
                let model = src.model_path(&models);
                let shards: Vec<PathBuf> = src.shards.iter().map(|s| model.with_file_name(&s.save_as)).collect();
                let siblings = other_split_parts(&model);
                std::iter::once(model).chain(shards).chain(siblings).chain(src.mmproj_path(&models)).collect()
            }
            RuntimeTask::DownloadServer(backend) => vec![build_dir(cfg, RELEASE_TAG, *backend)],
            RuntimeTask::Import { dir, mode } => match plan_import(dir, cfg) {
                Ok(plan) => plan
                    .items
                    .iter()
                    .flat_map(|item| {
                        let src = (*mode == ImportMode::Move).then(|| item.src.clone());
                        std::iter::once(item.dest.clone()).chain(src)
                    })
                    .collect(),
                Err(_) => Vec::new(),
            },
            // Not Bonsai's files: the folder is only read when Bonsai starts.
            RuntimeTask::DownloadFfmpeg => vec![ffmpeg_dir(cfg)],
        }
    }
}

/// True when Bonsai's files (`files`: server exe, model, projector) are among `targets` or in a
/// target folder.
pub fn touches(targets: &[PathBuf], files: &[&Path]) -> bool {
    files.iter().any(|f| targets.iter().any(|t| same_file(f, t) || is_inside(f, t)))
}

/// Progress of a task.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TaskProgress {
    /// What happens now (`Downloading`, `Checking`, `Extracting`, `Copying`, `Moving`).
    pub phase: String,
    /// The file being worked on.
    pub file: String,
    /// 1-based file number and the number of files.
    pub file_index: usize,
    pub files: usize,
    /// Bytes done of all files / all bytes (0 = unknown).
    pub done: u64,
    pub total: u64,
    /// Average speed over the last seconds (bytes/s).
    pub bytes_per_sec: f64,
    pub eta_secs: Option<u64>,
}

impl TaskProgress {
    /// 0..=1 (0 while the total is unknown).
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).clamp(0.0, 1.0) as f32
        }
    }

    /// `2.4 GB of 5.5 GB · 38 MB/s · 1m 20s left`.
    pub fn line(&self) -> String {
        let mut parts = vec![if self.total > 0 {
            format!("{} of {}", fmt_bytes(self.done), fmt_bytes(self.total))
        } else {
            fmt_bytes(self.done)
        }];
        if self.bytes_per_sec > 0.0 {
            parts.push(format!("{:.1} MB/s", self.bytes_per_sec / (1024.0 * 1024.0)));
        }
        if let Some(eta) = self.eta_secs {
            parts.push(format!("{} left", fmt_duration(eta)));
        }
        parts.join(" · ")
    }
}

/// `52s`, `4m 05s`, `1h 02m`.
pub fn fmt_duration(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// What a finished task produced.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct TaskOutcome {
    pub server_exe: Option<PathBuf>,
    pub model: Option<PathBuf>,
    pub mmproj: Option<PathBuf>,
    /// Notes for the user (e.g. "checksum not verified").
    pub notes: Vec<String>,
    /// One line for a toast / the CLI.
    pub message: String,
}

/// Speed over a sliding window.
#[derive(Debug, Default)]
pub struct RateMeter {
    samples: std::collections::VecDeque<(Instant, u64)>,
}

impl RateMeter {
    /// Add a sample (`done` bytes at `now`); returns bytes/s over the window.
    pub fn sample(&mut self, now: Instant, done: u64) -> f64 {
        self.samples.push_back((now, done));
        while self.samples.len() > 2 && self.samples.front().is_some_and(|(t, _)| now.duration_since(*t) > RATE_WINDOW)
        {
            self.samples.pop_front();
        }
        let Some(&(t0, d0)) = self.samples.front() else { return 0.0 };
        let secs = now.duration_since(t0).as_secs_f64();
        if secs < 0.5 || done < d0 {
            return 0.0;
        }
        (done - d0) as f64 / secs
    }

    /// Forget the samples (a new phase: hashing is not download speed).
    pub fn reset(&mut self) {
        self.samples.clear();
    }
}

/// Where downloads go and come from (the real services by default; tests use a local server).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub hf: String,
    pub release_download: String,
    pub release_api: String,
    /// The ffmpeg zip ([`FFMPEG_ZIP_URL`]).
    pub ffmpeg_zip: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            hf: HF_BASE_URL.to_string(),
            release_download: RELEASE_DOWNLOAD_URL.to_string(),
            release_api: RELEASE_API_URL.to_string(),
            ffmpeg_zip: FFMPEG_ZIP_URL.to_string(),
        }
    }
}

/// Reports progress of a task (throttled) with speed and ETA.
struct Reporter<'a> {
    callback: &'a mut dyn FnMut(&TaskProgress),
    state: TaskProgress,
    /// Bytes of the files before the current one.
    base: u64,
    meter: RateMeter,
    last: Option<Instant>,
}

impl<'a> Reporter<'a> {
    fn new(callback: &'a mut dyn FnMut(&TaskProgress), files: usize, total: u64) -> Self {
        let state = TaskProgress { files, total, ..TaskProgress::default() };
        Self { callback, state, base: 0, meter: RateMeter::default(), last: None }
    }

    /// A new file (or phase); always reported.
    fn begin(&mut self, phase: &str, file: &str, index: usize) {
        self.state.phase = phase.to_string();
        self.state.file = file.to_string();
        self.state.file_index = index;
        self.base = self.state.done;
        self.meter.reset();
        self.last = None;
        self.update(0);
    }

    /// `done` bytes of the current file.
    fn update(&mut self, done: u64) {
        let now = Instant::now();
        self.state.done = self.base + done;
        if self.state.done > self.state.total && self.state.total > 0 {
            self.state.total = self.state.done;
        }
        let rate = self.meter.sample(now, self.state.done);
        if self.last.is_some_and(|t| now.duration_since(t) < PROGRESS_EVERY) {
            return;
        }
        self.last = Some(now);
        self.state.bytes_per_sec = rate;
        self.state.eta_secs = (rate > 1.0 && self.state.total > 0)
            .then(|| (self.state.total.saturating_sub(self.state.done) as f64 / rate).ceil() as u64);
        (self.callback)(&self.state);
    }

    /// The current file is done: count it whole (a resumed part was counted from its size).
    fn end(&mut self, bytes: u64) {
        self.base += bytes;
        self.state.done = self.base;
        self.last = None;
        self.update(0);
    }
}

/// Run a task with the real endpoints. See [`run_task_with`].
pub fn run_task(
    task: &RuntimeTask,
    cfg: &AppConfig,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    run_task_with(task, cfg, &Endpoints::default(), cancel, progress)
}

/// Run a task: downloads resume their `.part` files; a cancel returns [`Cancelled`].
pub fn run_task_with(
    task: &RuntimeTask,
    cfg: &AppConfig,
    endpoints: &Endpoints,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    match task {
        RuntimeTask::DownloadModel(src) => download_model(src, cfg, endpoints, cancel, progress),
        RuntimeTask::DownloadServer(backend) => download_server(*backend, cfg, endpoints, cancel, progress),
        RuntimeTask::Import { dir, mode } => import(dir, *mode, cfg, cancel, progress),
        RuntimeTask::DownloadFfmpeg => download_ffmpeg(cfg, &endpoints.ffmpeg_zip, cancel, progress),
    }
}

fn download_ffmpeg(
    cfg: &AppConfig,
    url: &str,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    let spec = Download {
        url: url.to_string(),
        dest: downloads_dir(cfg).join(FFMPEG_ZIP.name),
        size: Some(FFMPEG_ZIP.bytes),
        sha256: Some(FFMPEG_ZIP.sha256.to_string()),
        token: None,
    };
    check_free_space(&spec.dest, (FFMPEG_ZIP.bytes * 3).saturating_sub(part_len(&spec.dest)))?;
    let mut reporter = Reporter::new(progress, 1, FFMPEG_ZIP.bytes);
    reporter.begin("Downloading", FFMPEG_ZIP.name, 1);
    let complete = fs::metadata(&spec.dest).is_ok_and(|m| m.len() == FFMPEG_ZIP.bytes);
    if !complete {
        download_file(&agent(), &spec, cancel, &mut |done, _| reporter.update(done))?;
    }
    reporter.end(FFMPEG_ZIP.bytes);
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled.into());
    }
    reporter.begin("Extracting", FFMPEG_ZIP.name, 1);
    let dir = ffmpeg_dir(cfg);
    let staging = dir.with_extension("new");
    let _ = fs::remove_dir_all(&staging);
    extract_ffmpeg_zip(&spec.dest, &staging)?;
    if !has_video_tools(&staging) {
        let _ = fs::remove_dir_all(&staging);
        bail!("the downloaded ffmpeg zip has no ffmpeg.exe and ffprobe.exe");
    }
    replace_dir(&staging, &dir)?;
    let _ = fs::remove_file(&spec.dest);
    Ok(TaskOutcome {
        message: format!(
            "ffmpeg is ready for the model's video input ({}); a running model uses it after a restart",
            dir.display()
        ),
        server_exe: None,
        model: None,
        mmproj: None,
        notes: Vec::new(),
    })
}

/// Extract ffmpeg.exe, ffprobe.exe and LICENSE of gyan.dev's zip (they sit in a version folder)
/// into `dest`, flat.
pub fn extract_ffmpeg_zip(zip_path: &Path, dest: &Path) -> anyhow::Result<Vec<String>> {
    let file = File::open(zip_path).with_context(|| format!("opening {}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(io::BufReader::new(file))
        .with_context(|| format!("{} is not a zip file", zip_path.display()))?;
    fs::create_dir_all(dest).with_context(|| format!("creating {}", dest.display()))?;
    let mut written = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).with_context(|| format!("reading {}", zip_path.display()))?;
        if entry.is_dir() {
            continue;
        }
        let Some(name) = entry.enclosed_name().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        else {
            continue;
        };
        if !FFMPEG_KEEP.iter().any(|k| k.eq_ignore_ascii_case(&name)) || written.contains(&name) {
            continue;
        }
        let out_path = dest.join(&name);
        let mut out = File::create(&out_path).with_context(|| format!("writing {}", out_path.display()))?;
        io::copy(&mut entry, &mut out).map_err(|e| io_error(e, &out_path))?;
        written.push(name);
    }
    Ok(written)
}

fn download_model(
    src: &ModelSource,
    cfg: &AppConfig,
    endpoints: &Endpoints,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    let models = models_dir(cfg);
    let token = hf_token(cfg);
    // (repo, file, destination): the model, its other parts (the catalog's, else the split file's
    // `-0000K-of-0000N` siblings in its repo), then its projector (from its own repo when set).
    let model_path = src.model_path(&models);
    let siblings: Vec<String> = if src.shards.is_empty() {
        let dir = Path::new(&src.file).parent().map(|d| d.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        other_split_parts(Path::new(file_leaf(&src.file)))
            .iter()
            .map(|p| if dir.is_empty() { file_name(p) } else { format!("{dir}/{}", file_name(p)) })
            .collect()
    } else {
        Vec::new()
    };
    let mut wanted: Vec<(&str, &str, PathBuf)> = vec![(src.repo.as_str(), src.file.as_str(), model_path.clone())];
    for shard in &src.shards {
        wanted.push((shard.repo.as_str(), shard.file.as_str(), model_path.with_file_name(&shard.save_as)));
    }
    for sibling in &siblings {
        wanted.push((src.repo.as_str(), sibling.as_str(), model_path.with_file_name(file_leaf(sibling))));
    }
    if let (Some(mmproj), Some(dest)) = (&src.mmproj, src.mmproj_path(&models)) {
        wanted.push((src.mmproj_repo.as_deref().unwrap_or(&src.repo), mmproj.as_str(), dest));
    }
    let mut notes = Vec::new();
    // Sizes and checksums: the catalog, else the repo's file list.
    let known: Vec<Option<CatalogFile>> = wanted.iter().map(|(repo, file, _)| catalog_file(repo, file)).collect();
    // File lists per repo (only repos with a file the catalog does not know).
    let mut listed: Vec<(&str, Vec<RemoteFile>)> = Vec::new();
    for (i, (repo, file, _)) in wanted.iter().enumerate() {
        if known[i].is_some() {
            continue;
        }
        if !listed.iter().any(|(r, _)| r == repo) {
            let url = format!("{}/api/models/{}/tree/main?recursive=true", endpoints.hf, repo);
            match get_json_text(&url, token.as_deref(), TREE_TRIES).and_then(|t| parse_hf_tree(&t)) {
                Ok(files) => listed.push((repo, files)),
                Err(e) => {
                    notes.push(format!("The file list of {repo} did not load ({e:#}): checksums are not verified"));
                    listed.push((repo, Vec::new()));
                }
            }
        }
        let files = listed.iter().find(|(r, _)| r == repo).map(|(_, f)| f.as_slice()).unwrap_or_default();
        if !files.is_empty() && !files.iter().any(|f| f.path.eq_ignore_ascii_case(file)) {
            bail!("{repo} has no file {file} - check the name (`bh3 models download` takes hf:<owner>/<repo>/<file>)");
        }
    }
    let specs: Vec<Download> = wanted
        .iter()
        .enumerate()
        .map(|(i, (repo, file, dest))| {
            let listed = listed
                .iter()
                .filter(|(r, _)| r == repo)
                .flat_map(|(_, files)| files)
                .find(|f| f.path.eq_ignore_ascii_case(file));
            Download {
                url: format!("{}/{}/resolve/main/{}", endpoints.hf, repo, file),
                dest: dest.clone(),
                size: known[i].map(|k| k.bytes).or_else(|| listed.and_then(|f| f.size)),
                sha256: known[i].map(|k| k.sha256.to_string()).or_else(|| listed.and_then(|f| f.sha256.clone())),
                token: token.clone(),
            }
        })
        .collect();
    let total: u64 = specs.iter().filter(|s| !s.dest.is_file()).filter_map(|s| s.size).sum();
    check_free_space(&models.join("x"), total.saturating_sub(specs.iter().map(|s| part_len(&s.dest)).sum()))?;
    let agent = agent();
    let mut reporter = Reporter::new(progress, specs.len(), total);
    for (i, spec) in specs.iter().enumerate() {
        let name = file_name(&spec.dest);
        if spec.dest.is_file() && spec.size.is_none_or(|s| fs::metadata(&spec.dest).is_ok_and(|m| m.len() == s)) {
            notes.push(format!("{name} was already downloaded"));
            continue;
        }
        if spec.sha256.is_none() && !notes.iter().any(|n| n.contains("not verified")) {
            notes.push(format!("{name}: no checksum known, the file is not verified"));
        }
        reporter.begin("Downloading", &name, i + 1);
        download_file(&agent, spec, cancel, &mut |done, _| reporter.update(done))?;
        reporter.end(spec.size.unwrap_or_else(|| fs::metadata(&spec.dest).map(|m| m.len()).unwrap_or(0)));
    }
    let model = src.model_path(&models);
    let mmproj = src.mmproj_path(&models);
    Ok(TaskOutcome {
        message: format!(
            "{} is ready ({})",
            file_name(&model),
            model.parent().map(|p| p.display().to_string()).unwrap_or_default()
        ),
        server_exe: None,
        model: Some(model),
        mmproj,
        notes,
    })
}

fn part_len(dest: &Path) -> u64 {
    fs::metadata(part_path(dest)).map(|m| m.len()).unwrap_or(0)
}

fn download_server(
    backend: Backend,
    cfg: &AppConfig,
    endpoints: &Endpoints,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    let tag = RELEASE_TAG;
    let assets = backend.assets(tag);
    let mut notes = Vec::new();
    let mut infos: Vec<Option<CatalogFile>> = assets.iter().map(|a| known_asset(a)).collect();
    let mut listed = Vec::new();
    if infos.iter().any(Option::is_none) {
        match get_json_text(&format!("{}/{tag}", endpoints.release_api), None, 2).and_then(|t| parse_release_assets(&t))
        {
            Ok(files) => listed = files,
            Err(e) => notes.push(format!("The release's asset list did not load ({e:#}): checksums are not verified")),
        }
        for (i, info) in infos.iter_mut().enumerate() {
            if info.is_none() && !listed.is_empty() && !listed.iter().any(|f| f.path == assets[i]) {
                bail!("the release {tag} has no {}", assets[i]);
            }
        }
    }
    let downloads = downloads_dir(cfg);
    let specs: Vec<Download> = assets
        .iter()
        .enumerate()
        .map(|(i, asset)| {
            let listed = listed.iter().find(|f| f.path == *asset);
            Download {
                url: format!("{}/{tag}/{asset}", endpoints.release_download),
                dest: downloads.join(asset),
                size: infos[i].map(|k| k.bytes).or_else(|| listed.and_then(|f| f.size)),
                sha256: infos[i].map(|k| k.sha256.to_string()).or_else(|| listed.and_then(|f| f.sha256.clone())),
                token: None,
            }
        })
        .collect();
    let total: u64 = specs.iter().filter_map(|s| s.size).sum();
    // The zips and the extracted files (about as big) at once.
    check_free_space(&downloads.join("x"), (total * 2).saturating_sub(specs.iter().map(|s| part_len(&s.dest)).sum()))?;
    let agent = agent();
    let mut reporter = Reporter::new(progress, specs.len(), total);
    for (i, spec) in specs.iter().enumerate() {
        reporter.begin("Downloading", &file_name(&spec.dest), i + 1);
        let complete =
            spec.dest.is_file() && spec.size.is_some_and(|s| fs::metadata(&spec.dest).is_ok_and(|m| m.len() == s));
        if !complete {
            download_file(&agent, spec, cancel, &mut |done, _| reporter.update(done))?;
        }
        reporter.end(spec.size.unwrap_or_else(|| fs::metadata(&spec.dest).map(|m| m.len()).unwrap_or(0)));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Cancelled.into());
    }
    let final_dir = build_dir(cfg, tag, backend);
    let staging = bin_dir(cfg).join(format!(".{tag}-{}.new", backend.id()));
    let _ = fs::remove_dir_all(&staging);
    for (i, spec) in specs.iter().enumerate() {
        reporter.begin("Extracting", &file_name(&spec.dest), i + 1);
        extract_server_zip(&spec.dest, &staging)?;
    }
    if !staging.join(SERVER_EXE).is_file() {
        let _ = fs::remove_dir_all(&staging);
        bail!("the downloaded build has no {SERVER_EXE}");
    }
    let info = BuildInfo { tag: tag.to_string(), backend: backend.id().to_string(), source: assets.clone() };
    write_build_info(&staging, &info)?;
    replace_dir(&staging, &final_dir)?;
    for spec in &specs {
        let _ = fs::remove_file(&spec.dest);
    }
    let exe = final_dir.join(SERVER_EXE);
    if let Some(message) = missing_dlls_message(&missing_system_dlls(&exe)) {
        notes.push(message);
    }
    Ok(TaskOutcome {
        message: format!("The {} server build is ready ({})", backend.label(), final_dir.display()),
        server_exe: Some(exe),
        model: None,
        mmproj: None,
        notes,
    })
}

fn write_build_info(dir: &Path, info: &BuildInfo) -> anyhow::Result<()> {
    let path = dir.join(BUILD_INFO_FILE);
    fs::write(&path, serde_json::to_string_pretty(info)?).map_err(|e| io_error(e, &path))
}

/// Put `staging` where `dest` is (an old `dest` is removed first; fails while Bonsai runs from it).
fn replace_dir(staging: &Path, dest: &Path) -> anyhow::Result<()> {
    if dest.exists() {
        let old = dest.with_extension("old");
        let _ = fs::remove_dir_all(&old);
        fs::rename(dest, &old).map_err(|e| in_use_error(e, dest))?;
        let _ = fs::remove_dir_all(&old);
    }
    fs::rename(staging, dest).map_err(|e| io_error(e, dest))
}

/// What an import copies or moves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportPlan {
    pub items: Vec<ImportItem>,
    /// The server build's folder in the app (`bin\<tag>-<backend>`), when the folder has one.
    pub server_dir: Option<PathBuf>,
    pub model: Option<PathBuf>,
    pub mmproj: Option<PathBuf>,
    pub bytes: u64,
}

/// One file of an import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ImportItem {
    pub src: PathBuf,
    pub dest: PathBuf,
    pub bytes: u64,
}

/// What [`RuntimeTask::Import`] would do with the Bonsai-demo folder `dir` (read-only): its
/// llama-server build (`bin\<backend>`, release from `.llama_release`), the model the launcher
/// would pick and its projector, and `scripts\webui-config.json`.
pub fn plan_import(dir: &Path, cfg: &AppConfig) -> anyhow::Result<ImportPlan> {
    let install = crate::server::BonsaiInstall::detect(dir)?;
    let mut items = Vec::new();
    let mut server_dir = None;
    if let Some(exe) = &install.server_exe {
        let src_dir = exe.parent().context("llama-server.exe has no folder")?;
        let stamp = fs::read_to_string(src_dir.join(".llama_release")).unwrap_or_default();
        let mut words = stamp.split_whitespace();
        let tag = words.next().unwrap_or("imported").to_string();
        let kind = build_kind(exe).unwrap_or("local");
        let backend = words.next().map(str::to_string).unwrap_or_else(|| kind.to_string());
        let dest_dir = bin_dir(cfg).join(format!("{tag}-{backend}").replace(['\\', '/', ':'], "_"));
        let mut files: Vec<PathBuf> = fs::read_dir(src_dir)
            .with_context(|| format!("reading {}", src_dir.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && keep_server_file(&file_name(p)))
            .collect();
        files.sort();
        for src in files {
            let dest = dest_dir.join(file_name(&src));
            items.push(ImportItem { bytes: file_len(&src), src, dest });
        }
        server_dir = Some(dest_dir);
    }
    let models = models_dir(cfg);
    let place = |file: &Path| -> PathBuf {
        let name = file_name(file);
        let sub = catalog_by_file(&name)
            .map(|m| repo_dir_name(m.repo))
            .or_else(|| {
                CATALOG
                    .iter()
                    .find(|m| m.mmproj.is_some_and(|p| p.name.eq_ignore_ascii_case(&name)))
                    .filter(|_| install.primary_model().is_some_and(|pm| catalog_by_file(&file_name(pm)).is_some()))
                    .map(|m| repo_dir_name(m.repo))
            })
            .unwrap_or_else(|| LOCAL_MODELS_DIR.to_string());
        models.join(sub).join(name)
    };
    let model = install.primary_model().cloned();
    let mut model_dest = None;
    let mut mmproj_dest = None;
    if let Some(src) = &model {
        let dest = place(src);
        items.push(ImportItem { bytes: file_len(src), src: src.clone(), dest: dest.clone() });
        model_dest = Some(dest);
    }
    if let Some(src) = &install.mmproj {
        let dest = model_dest.as_ref().and_then(|m| m.parent()).map_or_else(|| place(src), |d| d.join(file_name(src)));
        items.push(ImportItem { bytes: file_len(src), src: src.clone(), dest: dest.clone() });
        mmproj_dest = Some(dest);
    }
    let webui = install.root.join("scripts").join(WEBUI_CONFIG_FILE);
    if webui.is_file() {
        items.push(ImportItem { bytes: file_len(&webui), src: webui, dest: runtime_dir(cfg).join(WEBUI_CONFIG_FILE) });
    }
    if model.is_none() && server_dir.is_none() {
        bail!("{} has neither a llama-server build nor a model to import", install.root.display());
    }
    let bytes = items.iter().map(|i| i.bytes).sum();
    Ok(ImportPlan { items, server_dir, model: model_dest, mmproj: mmproj_dest, bytes })
}

fn import(
    dir: &Path,
    mode: ImportMode,
    cfg: &AppConfig,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(&TaskProgress),
) -> anyhow::Result<TaskOutcome> {
    let plan = plan_import(dir, cfg)?;
    let todo: Vec<&ImportItem> =
        plan.items.iter().filter(|i| !(i.dest.is_file() && file_len(&i.dest) == i.bytes)).collect();
    let copy_bytes: u64 = todo.iter().map(|i| i.bytes).sum();
    let mut reporter = Reporter::new(progress, todo.len(), copy_bytes);
    // Moved by rename (undone on failure) / copied (sources deleted at the end when moving).
    let mut renamed: Vec<&ImportItem> = Vec::new();
    let mut copied: Vec<&ImportItem> = Vec::new();
    let result = (|| -> anyhow::Result<()> {
        for (i, item) in todo.iter().enumerate() {
            if let Some(parent) = item.dest.parent() {
                fs::create_dir_all(parent).map_err(|e| io_error(e, parent))?;
            }
            let name = file_name(&item.src);
            if mode == ImportMode::Move && fs::rename(&item.src, &item.dest).is_ok() {
                reporter.begin("Moving", &name, i + 1);
                renamed.push(item);
                reporter.end(item.bytes);
                continue;
            }
            check_free_space(&item.dest, item.bytes)?;
            reporter.begin(if mode == ImportMode::Move { "Moving" } else { "Copying" }, &name, i + 1);
            copy_file(&item.src, &item.dest, cancel, &mut |done| reporter.update(done))?;
            copied.push(item);
            reporter.end(item.bytes);
        }
        Ok(())
    })();
    if let Err(e) = result {
        for item in renamed.iter().rev() {
            let _ = fs::rename(&item.dest, &item.src);
        }
        return Err(e);
    }
    let mut notes = Vec::new();
    if let Some(server_dir) = &plan.server_dir {
        if !server_dir.join(BUILD_INFO_FILE).is_file() {
            let (tag, backend) = split_build_dir_name(&file_name(server_dir));
            let info = BuildInfo { tag, backend, source: vec![format!("imported from {}", dir.display())] };
            write_build_info(server_dir, &info)?;
        }
    }
    if mode == ImportMode::Move {
        for item in &copied {
            if let Err(e) = fs::remove_file(&item.src) {
                notes.push(format!("copied, but {} could not be removed: {e}", item.src.display()));
            }
        }
    }
    let skipped = plan.items.len() - todo.len();
    if skipped > 0 {
        notes.push(format!("{skipped} file(s) were already in the app and were left as they are"));
    }
    let verb = if mode == ImportMode::Move { "Moved" } else { "Copied" };
    Ok(TaskOutcome {
        message: format!(
            "{verb} {} from {} into the app ({})",
            fmt_bytes(copy_bytes),
            dir.display(),
            runtime_dir(cfg).display()
        ),
        server_exe: plan.server_dir.map(|d| d.join(SERVER_EXE)),
        model: plan.model,
        mmproj: plan.mmproj,
        notes,
    })
}

/// Copy `src` to `dest` through `<dest>.part` (cancel deletes the part: a copy restarts quickly).
fn copy_file(src: &Path, dest: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(u64)) -> anyhow::Result<()> {
    let part = part_path(dest);
    let result = (|| -> anyhow::Result<()> {
        let mut input = File::open(src).map_err(|e| io_error(e, src))?;
        let mut output = File::create(&part).map_err(|e| io_error(e, &part))?;
        let mut buf = vec![0u8; CHUNK * 4];
        let mut done = 0u64;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(Cancelled.into());
            }
            let n = input.read(&mut buf).map_err(|e| io_error(e, src))?;
            if n == 0 {
                break;
            }
            output.write_all(&buf[..n]).map_err(|e| io_error(e, &part))?;
            done += n as u64;
            progress(done);
        }
        output.sync_all().map_err(|e| io_error(e, &part))?;
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(e);
    }
    fs::rename(&part, dest).map_err(|e| in_use_error(e, dest))
}

// ---------------------------------------------------------------------------------------------
// Launch flags

/// Server default sampling (the app sends its own per request): the Qwen4 model card's values,
/// with unsloth's `min_p 0.01` for the small quants (they sometimes loop without it).
pub fn default_sampling() -> Vec<&'static str> {
    vec!["--temp", "1.0", "--top-p", "0.95", "--top-k", "20", "--min-p", "0.01"]
}

/// Tested settings for a model that does not fit the 8 GB GPU ([`tuned_launch`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LaunchProfile {
    /// What the profile is for, for the server log.
    pub name: &'static str,
    /// `--n-cpu-moe`: the routed experts of the first N layers stay in RAM (the rest of the model,
    /// attention and shared experts, is on the GPU with `-ngl 99`).
    pub cpu_moe_layers: u32,
    /// `-t`: CPU threads for the experts in RAM.
    pub threads: u32,
    /// `-c`.
    pub ctx: u32,
    /// `--cache-type-k` / `--cache-type-v` (`q8_0` halves the KV memory of a long context).
    pub kv_cache: &'static str,
    /// `-np`: one slot, so the whole context and KV memory serve one request.
    pub parallel: u32,
    /// `-ub` / `-b`.
    pub ubatch: u32,
    pub batch: u32,
    /// `--image-max-tokens`: room for a picture described at full detail
    /// ([`crate::gen::DESCRIBE_MAX_TOKENS`]). No `--image-min-tokens`: it would apply to every
    /// video frame too; the app enlarges small pictures for a description instead.
    pub image_max_tokens: u32,
    /// `--no-mmproj-offload`: the vision projector runs on the CPU, leaving the GPU to the model.
    pub mmproj_cpu: bool,
    /// Measured memory by context: (context, VRAM MB, llama-server's RAM MB), smallest first.
    pub measured: &'static [(u32, u32, u32)],
}

/// Qwen4 35B A3B GSQ-RCO IQ3_XXS on the RTX 4060 Laptop 8 GB / 16 GB RAM (2026-12-08): 15.5 GB of
/// weights, the 41 GB n-gram table read from the disk (llama.cpp's `--lazy-mode auto`). Only 10 of
/// its 41 layers keep a KV cache (2 KV heads); every layer's experts stay in RAM. Measured with
/// the KV cache in Q8_0 (VRAM / llama-server's RAM): 32K 3.9 / 5.4 GB, 128K 5.7 / 7.2 GB, 256K
/// 7.9 / 10.4 GB - at 256K only 0.3 GB of RAM was left and Windows swapped (4.7 tok/s instead of
/// 12), and `--n-cpu-moe 30` spilled 3.7 GB into shared GPU memory. At 128K, six layers' experts
/// on the GPU (`--n-cpu-moe 35`) gave 15.5 tok/s against 14 but took 1.6 GB more RAM. 128K by
/// default (the user's choice); Settings > Context size picks another ([`LaunchProfile::sized`]).
/// 12-15 tok/s generated warm, 75 tok/s prompt, ~20 s load.
const QWEN4_35B_A3B: LaunchProfile = LaunchProfile {
    name: "Qwen4 35B A3B (tuned for 8 GB VRAM)",
    cpu_moe_layers: 41,
    threads: 8,
    ctx: 131_072,
    kv_cache: "q8_0",
    parallel: 1,
    ubatch: 1024,
    batch: 2048,
    image_max_tokens: crate::gen::DESCRIBE_MAX_TOKENS,
    mmproj_cpu: false,
    measured: &[(32_768, 3_900, 5_400), (131_072, 5_700, 7_200), (262_144, 7_900, 10_400)],
};

impl LaunchProfile {
    /// This profile with the context the user chose (Settings > Context size, `BONSAI_CTX`);
    /// `None` or 0 keeps the profile's own.
    pub fn sized(self, ctx: Option<u32>) -> LaunchProfile {
        LaunchProfile { ctx: ctx.filter(|&n| n > 0).unwrap_or(self.ctx), ..self }
    }

    /// VRAM and RAM (MB) at this profile's context: [`LaunchProfile::measured`], straight lines
    /// between the measured contexts (and on past the ends); `None` without measurements.
    pub fn memory_mb(&self) -> Option<(u32, u32)> {
        let points = self.measured;
        if points.is_empty() {
            return None;
        }
        if points.len() == 1 {
            return Some((points[0].1, points[0].2));
        }
        let x = f64::from(self.ctx);
        let i = points.windows(2).position(|w| x <= f64::from(w[1].0)).unwrap_or(points.len() - 2);
        let (a, b) = (points[i], points[i + 1]);
        let at = |ya: u32, yb: u32| {
            let slope = (f64::from(yb) - f64::from(ya)) / (f64::from(b.0) - f64::from(a.0));
            (f64::from(ya) + slope * (x - f64::from(a.0))).max(0.0).round() as u32
        };
        Some((at(a.1, b.1), at(a.2, b.2)))
    }
}

/// The tuned launch for `model` (by file name): Qwen4 35B A3B; `None` for other models.
pub fn tuned_launch(model: &Path) -> Option<LaunchProfile> {
    let name = file_name(model).to_ascii_lowercase();
    name.contains("qwen4-35b-a3b").then_some(QWEN4_35B_A3B)
}

/// Split extra server arguments like a command line: spaces separate, double quotes group.
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Small helpers

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn collect_files(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            if depth < max_depth {
                collect_files(&path, depth + 1, max_depth, out);
            }
        } else if path.is_file() {
            out.push(path);
        }
    }
}

/// Comparison key (separators unified, lowercase on Windows).
fn path_key(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    let s = s.trim_end_matches('\\').trim_start_matches(r"\\?\");
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// The same path (any case on Windows).
pub fn same_file(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// `path` lies inside the folder `dir`.
pub fn is_inside(path: &Path, dir: &Path) -> bool {
    let (p, d) = (path_key(path), path_key(dir));
    !d.is_empty() && p.len() > d.len() && p.starts_with(&d) && p[d.len()..].starts_with('\\')
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bh3-runtime-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_bytes(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 31 + i / 7) % 251) as u8).collect()
    }

    /// One route of the mock server.
    #[derive(Clone)]
    struct Route {
        status: u16,
        body: Vec<u8>,
        /// Answer `Range` with 206.
        ranges: bool,
        /// Close the connection after this many body bytes (a broken download).
        cut_after: Option<usize>,
        /// 302 to this path.
        redirect: Option<String>,
    }

    impl Route {
        fn file(body: Vec<u8>) -> Self {
            Self { status: 200, body, ranges: true, cut_after: None, redirect: None }
        }
    }

    /// (path, Range header, Authorization header) of one request.
    type Seen = Arc<Mutex<Vec<(String, Option<String>, Option<String>)>>>;

    /// A tiny HTTP/1.1 server on a free loopback port (never the user's 8080).
    struct MockServer {
        port: u16,
        routes: Arc<Mutex<HashMap<String, Route>>>,
        /// (path, Range header, Authorization header) of every request.
        seen: Seen,
    }

    impl MockServer {
        fn start() -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let routes: Arc<Mutex<HashMap<String, Route>>> = Arc::default();
            let seen: Seen = Arc::default();
            let (r, s) = (routes.clone(), seen.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let (r, s) = (r.clone(), s.clone());
                    std::thread::spawn(move || {
                        let mut buf = Vec::new();
                        let mut byte = [0u8; 1];
                        while !buf.ends_with(b"\r\n\r\n") {
                            match stream.read(&mut byte) {
                                Ok(1) => buf.push(byte[0]),
                                _ => return,
                            }
                        }
                        let text = String::from_utf8_lossy(&buf).to_string();
                        let path = text.split_whitespace().nth(1).unwrap_or("/").to_string();
                        let header = |name: &str| {
                            text.lines().find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim().eq_ignore_ascii_case(name).then(|| v.trim().to_string())
                            })
                        };
                        let range = header("Range");
                        s.lock().unwrap().push((path.clone(), range.clone(), header("Authorization")));
                        let route = r.lock().unwrap().get(&path).cloned();
                        let Some(route) = route else {
                            let _ = stream
                                .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            return;
                        };
                        if let Some(to) = route.redirect {
                            let reply = format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            let _ = stream.write_all(reply.as_bytes());
                            return;
                        }
                        if route.status != 200 {
                            let reply = format!(
                                "HTTP/1.1 {} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                                route.status
                            );
                            let _ = stream.write_all(reply.as_bytes());
                            return;
                        }
                        let from = range.filter(|_| route.ranges).and_then(|r| {
                            r.strip_prefix("bytes=").and_then(|r| r.trim_end_matches('-').parse::<usize>().ok())
                        });
                        let len = route.body.len();
                        let (head, body) = match from {
                            Some(from) if from >= len => {
                                let _ = stream.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                                return;
                            }
                            Some(from) => (
                                format!(
                                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{len}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                    len - 1,
                                    len - from
                                ),
                                &route.body[from..],
                            ),
                            None => (format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"), &route.body[..]),
                        };
                        let _ = stream.write_all(head.as_bytes());
                        let body = match route.cut_after {
                            Some(n) => &body[..n.min(body.len())],
                            None => body,
                        };
                        let _ = stream.write_all(body);
                    });
                }
            });
            Self { port, routes, seen }
        }

        fn url(&self, path: &str) -> String {
            format!("http://127.0.0.1:{}{path}", self.port)
        }

        fn route(&self, path: &str, route: Route) {
            self.routes.lock().unwrap().insert(path.to_string(), route);
        }
    }

    fn sha_of(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    /// A catalog model is named by its label (an uncensored remake of a catalog file too); others
    /// by their file stem.
    #[test]
    fn uncensored_remakes_get_the_catalog_label() {
        let q4 = "Qwen4-35B-A3B-Uncensored-Heretic-v2-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf";
        assert_eq!(model_file_label(q4), "Qwen4 35B A3B Uncensored");
        assert_eq!(model_file_label(&q4.to_ascii_lowercase()), "Qwen4 35B A3B Uncensored", "any case");
        assert_eq!(
            model_file_label("Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"),
            "Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002",
            "ISTA-DASLab's stock file is not the catalog's"
        );
        assert_eq!(
            model_file_label("Ternary-Bonsai-2.5-27B-Uncensored-PTQ1_0.gguf"),
            "Ternary-Bonsai-2.5-27B-Uncensored-PTQ1_0"
        );
        assert_eq!(model_file_label("other-model.gguf"), "other-model");
        assert_eq!(split_build_dir_name("b13056-cuda-13.5"), ("b13056".to_string(), "cuda-13.5".to_string()));
        assert_eq!(split_build_dir_name("prism-b10787-73bfe6c-cuda-13.3").1, "cuda-13.3");
        assert_eq!(split_build_dir_name("b13056-vulkan").1, "vulkan");
        assert_eq!(split_build_dir_name("mine").1, "?");
    }

    #[test]
    fn download_resumes_with_range_and_checks_sha() {
        let server = MockServer::start();
        let body = sample_bytes(3 * CHUNK + 12345);
        let dir = temp_dir("resume");
        let dest = dir.join("model.gguf");
        let d = Download {
            url: server.url("/start"),
            dest: dest.clone(),
            size: Some(body.len() as u64),
            sha256: Some(sha_of(&body)),
            token: Some("secret".into()),
        };
        // A redirect to the file; the first answer breaks off after 1.5 MB.
        server.route("/start", Route { redirect: Some("/file".into()), ..Route::file(Vec::new()) });
        server.route("/file", Route { cut_after: Some(CHUNK + CHUNK / 2), ..Route::file(body.clone()) });
        let cancel = AtomicBool::new(false);
        let err = download_file(&agent(), &d, &cancel, &mut |_, _| {}).unwrap_err().to_string();
        assert!(err.contains("start it again to continue") || err.contains("broke off"), "{err}");
        let part = part_path(&dest);
        assert_eq!(fs::metadata(&part).unwrap().len(), (CHUNK + CHUNK / 2) as u64, "the part is kept");
        assert!(!dest.exists());

        // Resume: the rest comes with 206.
        server.route("/file", Route::file(body.clone()));
        let mut last = (0, None);
        download_file(&agent(), &d, &cancel, &mut |done, total| last = (done, total)).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        assert!(!part.exists());
        assert_eq!(last, (body.len() as u64, Some(body.len() as u64)));
        let seen = server.seen.lock().unwrap().clone();
        let resumed = seen.iter().rfind(|(p, _, _)| p == "/file").unwrap();
        assert_eq!(resumed.1.as_deref(), Some(format!("bytes={}-", CHUNK + CHUNK / 2).as_str()), "{seen:?}");
        // The redirect kept the host, so the token went along; the range survived the redirect.
        assert!(seen.iter().all(|(_, _, auth)| auth.as_deref() == Some("Bearer secret")), "{seen:?}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn download_with_wrong_sha_is_not_installed() {
        let server = MockServer::start();
        let body = sample_bytes(200_000);
        server.route("/f", Route::file(body.clone()));
        let dir = temp_dir("sha");
        let dest = dir.join("x.gguf");
        let d = Download {
            url: server.url("/f"),
            dest: dest.clone(),
            size: None,
            sha256: Some("00".repeat(32)),
            token: None,
        };
        let err = download_file(&agent(), &d, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err().to_string();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(!dest.exists() && !part_path(&dest).exists(), "neither the file nor the part stays");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn download_errors_are_clear() {
        let server = MockServer::start();
        server.route("/gated", Route { status: 401, ..Route::file(Vec::new()) });
        let dir = temp_dir("errors");
        let get = |path: &str| {
            let d = Download { url: server.url(path), dest: dir.join("x.gguf"), size: None, sha256: None, token: None };
            download_file(&agent(), &d, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err().to_string()
        };
        let missing = get("/nope");
        assert!(missing.contains("not found (404)"), "{missing}");
        let gated = get("/gated");
        assert!(gated.contains("access denied (401)") && gated.contains("token"), "{gated}");
        // Nothing listens on this port.
        let port = TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
        let d = Download {
            url: format!("http://127.0.0.1:{port}/x"),
            dest: dir.join("y.gguf"),
            size: None,
            sha256: None,
            token: None,
        };
        let down = download_file(&agent(), &d, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err().to_string();
        assert!(down.contains("could not reach"), "{down}");
        // Far more than any disk has free.
        let huge = Download { size: Some(u64::MAX / 4), ..d };
        if free_space(&dir).is_some() {
            let full = download_file(&agent(), &huge, &AtomicBool::new(false), &mut |_, _| {}).unwrap_err().to_string();
            assert!(full.contains("not enough disk space"), "{full}");
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn download_cancel_keeps_the_part_and_a_rerun_finishes() {
        let server = MockServer::start();
        let body = sample_bytes(4 * CHUNK);
        server.route("/f", Route::file(body.clone()));
        let dir = temp_dir("cancel");
        let dest = dir.join("m.gguf");
        let d = Download {
            url: server.url("/f"),
            dest: dest.clone(),
            size: Some(body.len() as u64),
            sha256: Some(sha_of(&body)),
            token: None,
        };
        let cancel = AtomicBool::new(false);
        let err = download_file(&agent(), &d, &cancel, &mut |done, _| {
            if done >= CHUNK as u64 {
                cancel.store(true, Ordering::SeqCst);
            }
        })
        .unwrap_err();
        assert!(err.downcast_ref::<Cancelled>().is_some(), "{err:#}");
        let kept = fs::metadata(part_path(&dest)).unwrap().len();
        assert!(kept > 0 && kept < body.len() as u64, "{kept}");
        assert!(!dest.exists());
        download_file(&agent(), &d, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), body);
        // A server without range support sends everything again: still the right file.
        let dest2 = dir.join("n.gguf");
        fs::write(part_path(&dest2), &body[..1000]).unwrap();
        server.route("/g", Route { ranges: false, ..Route::file(body.clone()) });
        let d2 = Download { url: server.url("/g"), dest: dest2.clone(), ..d };
        download_file(&agent(), &d2, &AtomicBool::new(false), &mut |_, _| {}).unwrap();
        assert_eq!(fs::read(&dest2).unwrap(), body);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn model_task_downloads_through_the_tree_api() {
        let server = MockServer::start();
        let model = sample_bytes(300_000);
        let mmproj = sample_bytes(50_000);
        let tree = serde_json::json!([
            {"type": "file", "path": "Custom-27B-PTQ1_0.gguf", "size": model.len(), "lfs": {"oid": sha_of(&model)}},
            {"type": "file", "path": "Custom-27B-mmproj-Q8_0.gguf", "size": mmproj.len(), "lfs": {"oid": sha_of(&mmproj)}},
            {"type": "directory", "path": "assets"},
        ]);
        server.route("/api/models/someone/custom/tree/main?recursive=true", Route::file(tree.to_string().into_bytes()));
        server.route("/someone/custom/resolve/main/Custom-27B-PTQ1_0.gguf", Route::file(model.clone()));
        server.route("/someone/custom/resolve/main/Custom-27B-mmproj-Q8_0.gguf", Route::file(mmproj.clone()));
        let dir = temp_dir("task");
        let cfg = AppConfig {
            runtime: crate::config::RuntimeConfig { dir: Some(dir.clone()), ..Default::default() },
            ..AppConfig::default()
        };
        let src = ModelSource::parse("hf:someone/custom/Custom-27B-PTQ1_0.gguf", Some("Custom-27B-mmproj-Q8_0.gguf"))
            .unwrap();
        let endpoints = Endpoints { hf: server.url(""), ..Endpoints::default() };
        let mut seen = Vec::new();
        let task = RuntimeTask::DownloadModel(src.clone());
        let outcome =
            run_task_with(&task, &cfg, &endpoints, &AtomicBool::new(false), &mut |p| seen.push(p.clone())).unwrap();
        let want = dir.join("models").join("someone--custom").join("Custom-27B-PTQ1_0.gguf");
        assert_eq!(outcome.model.as_deref(), Some(want.as_path()));
        assert_eq!(fs::read(&want).unwrap(), model);
        assert!(outcome.notes.is_empty(), "{:?}", outcome.notes);
        let last = seen.last().unwrap();
        assert_eq!(
            (last.done, last.total, last.files),
            ((model.len() + mmproj.len()) as u64, (model.len() + mmproj.len()) as u64, 2)
        );
        assert!(task.targets(&cfg).contains(&want));
        // Scanned back: one model with its projector, inside the app's folder.
        let found = scan_models(&models_dir(&cfg));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].repo.as_deref(), Some("someone/custom"));
        assert!(found[0].managed && found[0].mmproj.is_some());
        // A file the repo does not have.
        let wrong = ModelSource::parse("hf:someone/custom/Nope.gguf", Some("none")).unwrap();
        let err =
            run_task_with(&RuntimeTask::DownloadModel(wrong), &cfg, &endpoints, &AtomicBool::new(false), &mut |_| {})
                .unwrap_err()
                .to_string();
        assert!(err.contains("has no file Nope.gguf"), "{err}");
        let _ = fs::remove_dir_all(dir);
    }

    fn write_zip(path: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn ffmpeg_zip_keeps_ffmpeg_ffprobe_and_license() {
        let dir = temp_dir("ffmpeg-zip");
        let zip_path = dir.join(FFMPEG_ZIP.name);
        write_zip(
            &zip_path,
            &[
                ("ffmpeg-9.0.2-essentials_build/bin/ffmpeg.exe", b"ffmpeg"),
                ("ffmpeg-9.0.2-essentials_build/bin/ffprobe.exe", b"ffprobe"),
                ("ffmpeg-9.0.2-essentials_build/bin/ffplay.exe", b"ffplay"),
                ("ffmpeg-9.0.2-essentials_build/LICENSE", b"license"),
                ("ffmpeg-9.0.2-essentials_build/doc/ffmpeg.html", b"doc"),
            ],
        );
        let out = dir.join("bin");
        let mut written = extract_ffmpeg_zip(&zip_path, &out).unwrap();
        written.sort();
        assert_eq!(written, vec!["LICENSE", "ffmpeg.exe", "ffprobe.exe"]);
        assert_eq!(fs::read(out.join("ffprobe.exe")).unwrap(), b"ffprobe");
        assert_eq!(has_video_tools(&out), cfg!(windows));
        assert!(!has_video_tools(&dir));
    }

    #[test]
    fn zip_extraction_keeps_only_the_server() {
        let dir = temp_dir("zip");
        let zip_path = dir.join("build.zip");
        write_zip(
            &zip_path,
            &[
                ("llama-server.exe", b"exe"),
                ("llama-server-impl.dll", b"impl"),
                ("ggml-cuda.dll", b"cuda"),
                ("llama-cli.exe", b"cli"),
                ("llama-bench-impl.dll", b"bench"),
                ("LICENSE", b"text"),
                ("sub/../../evil.dll", b"x"),
                ("nested/ggml-base.dll", b"base"),
            ],
        );
        let out = dir.join("out");
        let mut written = extract_server_zip(&zip_path, &out).unwrap();
        written.sort();
        assert_eq!(written, vec!["ggml-base.dll", "ggml-cuda.dll", "llama-server-impl.dll", "llama-server.exe"]);
        assert!(!out.join("llama-cli.exe").exists() && !dir.join("evil.dll").exists());
        assert_eq!(fs::read(out.join("ggml-base.dll")).unwrap(), b"base");
        assert_eq!(build_kind(&out.join("llama-server.exe")), Some("cuda"));
        assert!(keep_server_file("LLAMA-SERVER.EXE") && keep_server_file("cudart64_13.dll"));
        assert!(!keep_server_file("llama-perplexity-impl.dll") && !keep_server_file("ggml-rpc-server.exe"));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn backend_from_nvidia_smi() {
        let banner = |v: &str| {
            format!(
                "+-----------------------------------------------------------------------------+\n\
                 | NVIDIA-SMI 581.57                 Driver Version: 581.57         CUDA Version: {v}     |\n"
            )
        };
        assert_eq!(cuda_version(&banner("13.0")), Some((13, 0)));
        assert_eq!(choose_backend(Some(&banner("13.5")), false).backend, Backend::Cuda135);
        assert_eq!(choose_backend(Some(&banner("14.0")), false).backend, Backend::Cuda135);
        assert_eq!(choose_backend(Some(&banner("13.4")), false).backend, Backend::Cuda124);
        assert_eq!(choose_backend(Some(&banner("13.0")), false).backend, Backend::Cuda124);
        assert_eq!(choose_backend(Some(&banner("12.4")), true).backend, Backend::Cuda124);
        let old = choose_backend(Some(&banner("12.2")), true);
        assert_eq!(old.backend, Backend::Vulkan);
        assert!(old.reason.contains("update the driver"), "{}", old.reason);
        assert_eq!(choose_backend(Some(&banner("11.8")), false).backend, Backend::Cpu);
        let umd = "| NVIDIA-SMI 621.24   KMD Version: 621.24   CUDA UMD Version: 13.5 |";
        assert_eq!(choose_backend(Some(umd), false).backend, Backend::Cuda135);
        let none = choose_backend(None, false);
        assert_eq!(none.backend, Backend::Cpu);
        assert!(none.reason.contains("No NVIDIA driver"), "{}", none.reason);
        assert_eq!(choose_backend(None, true).backend, Backend::Vulkan);
        assert_eq!(choose_backend(Some("garbage"), false).backend, Backend::Cpu);
        assert_eq!(Backend::from_id("CUDA-13.5"), Some(Backend::Cuda135));
        assert_eq!(Backend::from_id("cuda-13.3"), None, "PrismML's old build is not one of these");
        assert_eq!(Backend::from_id("cuda124"), Some(Backend::Cuda124));
        assert_eq!(Backend::from_id("rocm"), None);
        assert_eq!(
            Backend::Cuda135.assets(RELEASE_TAG),
            vec![
                "llama-b13056-bin-win-cuda-13.5-x64.zip".to_string(),
                "cudart-llama-bin-win-cuda-13.5-x64.zip".to_string()
            ]
        );
        assert_eq!(Backend::Vulkan.assets("t"), vec!["llama-t-bin-win-vulkan-x64.zip".to_string()], "one zip");
        for backend in Backend::ALL {
            assert!(backend.assets(RELEASE_TAG).iter().all(|a| known_asset(a).is_some()), "{backend}");
        }
        assert_eq!(Backend::Cuda135.download_bytes(), 235_317_502 + 426_314_199);
    }

    #[test]
    fn catalog_and_sources() {
        let ids: HashSet<&str> = CATALOG.iter().map(|m| m.id).collect();
        assert_eq!(ids.len(), CATALOG.len(), "unique ids");
        assert_eq!(default_model().id, "qwen4-35b-uncensored");
        assert_eq!(catalog_model("Qwen4-35B-Heretic").map(|m| m.id), Some("qwen4-35b-uncensored"), "the old id");
        for m in CATALOG {
            for f in std::iter::once(m.model).chain(m.mmproj).chain(m.shards.iter().map(|s| s.file)) {
                assert_eq!(f.sha256.len(), 64, "{}", f.name);
                assert!(f.name.ends_with(".gguf"));
            }
        }
        let src = ModelSource::parse("Qwen4-35B-Heretic", None).unwrap();
        assert_eq!(src.repo, REPO_QWEN4);
        assert_eq!(
            (src.mmproj.as_deref(), src.mmproj_repo.as_deref()),
            (Some("mmproj-Qwen4-35B-A3B-BF16.gguf"), Some(REPO_QWEN4_NGRAM))
        );
        assert!(src.catalog().is_some());
        // The n-gram table comes from ISTA-DASLab's repo, saved as the model's second part.
        assert_eq!(src.shards.len(), 1);
        assert_eq!(src.shards[0].repo, REPO_QWEN4_NGRAM);
        assert_eq!(split_part(&src.shards[0].save_as), Some((2, 2)));
        assert_eq!(
            other_split_parts(&src.model_path(Path::new("M"))),
            vec![src.model_path(Path::new("M")).with_file_name(&src.shards[0].save_as)]
        );
        assert_eq!(catalog_file(REPO_QWEN4_NGRAM, QWEN4_NGRAM_BF16.file.name), Some(QWEN4_NGRAM_BF16.file));
        assert_eq!(catalog_file(REPO_QWEN4, QWEN4_NGRAM_BF16.file.name), None, "not in the model's repo");
        assert_eq!(default_model().total_bytes(), 15_537_914_144 + 40_960_917_696 + 902_822_048);
        let own = ModelSource::parse("qwen4-35b-uncensored", Some("x-mmproj.gguf")).unwrap();
        assert_eq!((own.mmproj.as_deref(), own.mmproj_repo), (Some("x-mmproj.gguf"), None), "a projector of the repo");
        let custom =
            ModelSource::parse("hf:someone/Some-Model-GGUF/Some-Model-Q4_K_M.gguf", Some("mmproj-F16.gguf")).unwrap();
        assert_eq!(custom.repo, "someone/Some-Model-GGUF");
        assert!(custom.catalog().is_none() && custom.shards.is_empty());
        let link =
            ModelSource::parse("https://huggingface.co/a/b/resolve/main/sub/M.gguf?download=true", None).unwrap();
        assert_eq!((link.repo.as_str(), link.file.as_str()), ("a/b", "sub/M.gguf"));
        assert_eq!(link.model_path(Path::new("M")), Path::new("M").join("a--b").join("M.gguf"));
        assert!(ModelSource::parse("no-such-id", None).is_err());
        assert!(ModelSource::parse("hf:a/b/readme.md", None).is_err());
        assert_eq!(ModelSource::parse("qwen4-35b-uncensored", Some("none")).unwrap().mmproj, None);
        assert_eq!(repo_from_dir_name("tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF").as_deref(), Some(REPO_QWEN4));
        // Split names.
        assert_eq!(split_part("M-Q4_K_M-00001-of-00003.gguf"), Some((1, 3)));
        assert_eq!(split_part("M-00004-of-00003.gguf"), None);
        assert_eq!(split_part("M-Q4_K_M.gguf"), None);
        assert_eq!(
            other_split_parts(Path::new("d/M-00001-of-00003.gguf")),
            vec![PathBuf::from("d/M-00002-of-00003.gguf"), PathBuf::from("d/M-00003-of-00003.gguf")]
        );
        assert!(other_split_parts(Path::new("d/M-00002-of-00003.gguf")).is_empty(), "only the first part has others");
        let tree = r#"[{"type":"file","path":"a.gguf","size":5,"lfs":{"oid":"abc"}},{"type":"file","path":"README.md","size":2},{"type":"directory","path":"x"}]"#;
        let files = parse_hf_tree(tree).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].sha256.as_deref(), Some("abc"));
        assert_eq!(files[1].sha256, None);
        let release =
            r#"{"assets":[{"name":"a.zip","size":3,"digest":"sha256:ff"},{"name":"b.zip","size":4,"digest":null}]}"#;
        let assets = parse_release_assets(release).unwrap();
        assert_eq!(assets[0].sha256.as_deref(), Some("ff"));
        assert_eq!(assets[1].sha256, None);
    }

    #[test]
    fn models_scan_pair_and_remove() {
        let dir = temp_dir("scan");
        let models = dir.join("models");
        let repo = models.join("tanarchy--Qwen4-35B-A3B-Uncensored-GSQ-RCO-GGUF");
        fs::create_dir_all(&repo).unwrap();
        let q4 = "Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf";
        fs::write(repo.join(q4), b"m").unwrap();
        fs::write(repo.join(q4.replace("00001-of", "00002-of")), b"table").unwrap();
        fs::write(repo.join("Qwen4-35B-A3B-Q2_0.gguf"), b"mm").unwrap();
        fs::write(repo.join("Qwen4-35B-A3B-mmproj-Q8_0.gguf"), b"p").unwrap();
        fs::write(repo.join("Qwen4-35B-A3B-mmproj-BF16.gguf"), b"pp").unwrap();
        fs::write(repo.join("other.gguf.part"), b"x").unwrap();
        let local = models.join(LOCAL_MODELS_DIR);
        fs::create_dir_all(&local).unwrap();
        fs::write(local.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf"), b"h").unwrap();
        fs::write(local.join("Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf"), b"p").unwrap();
        let found = scan_models(&models);
        assert_eq!(found.len(), 3, "the n-gram part is not a model of its own: {found:?}");
        let heretic = find_model(&found, "ternary-bonsai-2-27b-uncensored-heretic-ptq1_0").unwrap();
        assert_eq!(heretic.mmproj.as_deref(), Some(local.join("Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf").as_path()));
        assert_eq!(heretic.repo, None);
        let ptq = find_model(&found, "qwen4-35b-uncensored").unwrap();
        assert_eq!(ptq.repo.as_deref(), Some(REPO_QWEN4));
        assert_eq!(ptq.bytes, 6, "both parts counted");
        assert!(ptq.mmproj.as_ref().is_some_and(|p| file_name(p).contains("Q8_0")), "Q8_0 preferred");
        assert!(find_model(&found, "Qwen4-35B-A3B-Q2_0.gguf").is_some());

        // The projector stays while another model of the folder uses it; both parts go.
        let removed = remove_model(ptq, &models).unwrap();
        assert_eq!(removed.len(), 2, "{removed:?}");
        let q2 = scan_models(&models).into_iter().find(|m| m.id.ends_with("-Q2_0")).unwrap();
        let removed = remove_model(&q2, &models).unwrap();
        assert_eq!(removed.len(), 2, "model + projector: {removed:?}");
        // Never a file outside the models folder.
        let outside = describe_model(&local.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf"), Some(&repo));
        assert!(!outside.managed);
        assert!(remove_model(&outside, &repo).unwrap_err().to_string().contains("not deleted"));
        assert!(local.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn import_copies_from_a_demo_folder() {
        let dir = temp_dir("import");
        let demo = dir.join("Bonsai-demo");
        let bin = demo.join("bin").join("cuda");
        let model_dir = demo.join("models").join("bonsai2-gguf").join("27B");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&model_dir).unwrap();
        fs::create_dir_all(demo.join("scripts")).unwrap();
        fs::write(demo.join("scripts").join("start_llama_server.ps1"), b"#").unwrap();
        fs::write(demo.join("scripts").join(WEBUI_CONFIG_FILE), b"{}").unwrap();
        for name in
            ["llama-server.exe", "llama-server-impl.dll", "ggml-cuda.dll", "llama-cli.exe", "llama-cli-impl.dll"]
        {
            fs::write(bin.join(name), name.as_bytes()).unwrap();
        }
        fs::write(bin.join(".llama_release"), b"prism-b10787-73bfe6c cuda-13.3").unwrap();
        fs::write(model_dir.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf"), sample_bytes(5000)).unwrap();
        fs::write(model_dir.join("Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf"), sample_bytes(700)).unwrap();
        let cfg = AppConfig {
            runtime: crate::config::RuntimeConfig { dir: Some(dir.join("rt")), ..Default::default() },
            ..AppConfig::default()
        };
        let plan = plan_import(&demo, &cfg).unwrap();
        assert_eq!(plan.items.len(), 3 + 2 + 1, "{:?}", plan.items);
        let task = RuntimeTask::Import { dir: demo.clone(), mode: ImportMode::Copy };
        let outcome = run_task(&task, &cfg, &AtomicBool::new(false), &mut |_| {}).unwrap();
        let exe = outcome.server_exe.clone().unwrap();
        assert!(
            exe.is_file() && exe.ends_with("bin/prism-b10787-73bfe6c-cuda-13.3/llama-server.exe"),
            "{}",
            exe.display()
        );
        assert!(!exe.with_file_name("llama-cli.exe").exists());
        let model = outcome.model.clone().unwrap();
        assert!(model.starts_with(dir.join("rt").join("models").join(LOCAL_MODELS_DIR)) && model.is_file());
        assert!(outcome.mmproj.as_ref().is_some_and(|p| p.is_file()));
        assert!(dir.join("rt").join(WEBUI_CONFIG_FILE).is_file());
        assert!(
            model_dir.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf").is_file(),
            "copy keeps the source"
        );
        let builds = installed_builds(&cfg);
        assert_eq!(builds.len(), 1);
        assert_eq!((builds[0].tag.as_str(), builds[0].backend.as_str()), ("prism-b10787-73bfe6c", "cuda-13.3"));
        // Again: nothing to copy.
        let again = run_task(&task, &cfg, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(again.notes.iter().any(|n| n.contains("already in the app")), "{:?}", again.notes);
        // Move: the sources go away.
        let cfg2 = AppConfig {
            runtime: crate::config::RuntimeConfig { dir: Some(dir.join("rt2")), ..Default::default() },
            ..AppConfig::default()
        };
        let moved = RuntimeTask::Import { dir: demo.clone(), mode: ImportMode::Move };
        assert!(touches(&moved.targets(&cfg2), &[model_dir.join("Ternary-Bonsai-2-27B-mmproj-Q8_0.gguf").as_path()]));
        run_task(&moved, &cfg2, &AtomicBool::new(false), &mut |_| {}).unwrap();
        assert!(!model_dir.join("Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf").exists());
        assert!(!bin.join("llama-server.exe").exists() && bin.join("llama-cli.exe").exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn helpers() {
        assert_eq!(
            split_args(r#"--flash-attn on  -t 8 --alias "my model" """#),
            vec!["--flash-attn", "on", "-t", "8", "--alias", "my model", ""]
        );
        assert!(split_args("   ").is_empty());
        assert_eq!(default_sampling().last(), Some(&"0.01"));
        let q4 = tuned_launch(Path::new("Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"));
        assert!(q4.is_some_and(|p| p.cpu_moe_layers > 0 && p.parallel == 1));
        assert!(tuned_launch(Path::new("Some-Model-Q4_K_M.gguf")).is_none());
        assert_eq!(join_url("https://a.b/x/y?q", "/z"), "https://a.b/z");
        assert_eq!(join_url("https://a.b/x/y", "z"), "https://a.b/x/z");
        assert_eq!(join_url("https://a.b/x", "https://c.d/e"), "https://c.d/e");
        assert_eq!(host_of("https://HF.co/x"), "https://hf.co");
        assert!(is_inside(Path::new(r"C:\a\b\c.gguf"), Path::new(r"C:\a")) || !cfg!(windows));
        assert!(!is_inside(Path::new(r"C:\ab\c"), Path::new(r"C:\a")));
        assert!(touches(&[PathBuf::from("/x/bin/b1")], &[Path::new("/x/bin/b1/llama-server.exe")]));
        assert!(!touches(&[PathBuf::from("/x/bin/b1")], &[Path::new("/x/bin/b2/llama-server.exe")]));
        assert_eq!(fmt_bytes(5_946_648_928), "5.5 GB");
        assert_eq!(fmt_duration(65), "1m 05s");
        let p = TaskProgress {
            done: 1024 * 1024 * 1024,
            total: 2 * 1024 * 1024 * 1024,
            bytes_per_sec: 10.0 * 1048576.0,
            eta_secs: Some(100),
            ..Default::default()
        };
        assert_eq!(p.line(), "1.0 GB of 2.0 GB · 10.0 MB/s · 1m 40s left");
        assert!((p.fraction() - 0.5).abs() < 1e-6);
        let msg = missing_dlls_message(&["VCRUNTIME140.dll".into(), "MSVCP140.dll".into()]).unwrap();
        assert!(msg.contains("Visual C++") && msg.contains(VC_REDIST_URL), "{msg}");
        assert_eq!(missing_dlls_message(&[]), None);
    }

    /// The test binary itself is a PE file on Windows: its imports include KERNEL32.
    #[cfg(windows)]
    #[test]
    fn reads_pe_imports() {
        let exe = std::env::current_exe().unwrap();
        let imports = pe_imports(&exe).unwrap();
        assert!(imports.iter().any(|i| i.eq_ignore_ascii_case("kernel32.dll")), "{imports:?}");
        assert!(pe_imports(Path::new("Cargo.toml")).is_err());
        // Everything a Rust test binary imports is on Windows.
        let dir = temp_dir("pe");
        let copy = dir.join("t.exe");
        fs::copy(&exe, &copy).unwrap();
        assert!(missing_system_dlls(&copy).is_empty(), "{:?}", missing_system_dlls(&copy));
        let _ = fs::remove_dir_all(dir);
    }

    /// Real network (small files only): the 18 MB CPU build. `cargo test --lib runtime:: -- --ignored`
    #[test]
    #[ignore]
    fn live_cpu_build() {
        let dir = temp_dir("live-build");
        let cfg = AppConfig {
            runtime: crate::config::RuntimeConfig { dir: Some(dir.clone()), ..Default::default() },
            ..AppConfig::default()
        };
        let outcome = run_task(&RuntimeTask::DownloadServer(Backend::Cpu), &cfg, &AtomicBool::new(false), &mut |p| {
            eprintln!("{} {} {}", p.phase, p.file, p.line())
        });
        let _ = fs::remove_dir_all(&dir);
        let outcome = outcome.unwrap();
        eprintln!("{}", outcome.message);
    }

    /// Real network: a small non-LFS file of the 27B repo through resolve/main (redirects).
    #[test]
    #[ignore]
    fn live_hf_readme() {
        let dir = temp_dir("live-hf");
        let readme = Download {
            url: format!("{HF_BASE_URL}/{REPO_QWEN4}/resolve/main/README.md"),
            dest: dir.join("README.md"),
            size: None,
            sha256: None,
            token: None,
        };
        let result = download_file(&agent(), &readme, &AtomicBool::new(false), &mut |_, _| {});
        let len = fs::metadata(dir.join("README.md")).map(|m| m.len()).unwrap_or(0);
        let _ = fs::remove_dir_all(&dir);
        result.unwrap();
        assert!(len > 1000, "{len}");
    }

    fn touch(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"x").unwrap();
        path.to_path_buf()
    }

    /// Qwen4 starts at 128K unless another context is chosen; its memory comes from the
    /// measurements, in between them on a straight line.
    #[test]
    fn a_tuned_launch_takes_the_chosen_context() {
        let p = tuned_launch(Path::new("Qwen4-35B-A3B-X-00001-of-00002.gguf")).expect("profile");
        assert_eq!((p.ctx, p.sized(None).ctx, p.sized(Some(0)).ctx), (131_072, 131_072, 131_072));
        assert_eq!(p.sized(Some(262_144)).ctx, 262_144);
        assert_eq!(p.sized(Some(262_144)).cpu_moe_layers, p.cpu_moe_layers, "experts stay in RAM");
        assert_eq!(p.memory_mb(), Some((5_700, 7_200)));
        assert_eq!(p.sized(Some(262_144)).memory_mb(), Some((7_900, 10_400)));
        assert_eq!(p.sized(Some(65_536)).memory_mb(), Some((4_500, 6_000)));
        assert_eq!(p.sized(Some(16_384)).memory_mb(), Some((3_600, 5_100)), "past the smallest measurement");
        let none = LaunchProfile { measured: &[], ..p };
        assert_eq!(none.memory_mb(), None);
    }

    /// The switch offers the usable Bonsai-demo folder and the remembered models whose files are
    /// there, with short labels and notes; names match by label, id, file or a unique prefix;
    /// applying a choice keeps the others remembered.
    #[test]
    fn model_choices_and_switch_names() {
        let dir = temp_dir("choices");
        let folder = dir.join("Bonsai-demo");
        for part in
            ["scripts/start_llama_server.ps1", "bin/cuda/llama-server.exe", "models/bonsai2-gguf/27B/m-PTQ1_0.gguf"]
        {
            touch(&folder.join(part));
        }
        let q4 = touch(&dir.join("q").join("Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf"));
        let q4_mmproj = touch(&dir.join("q").join("mmproj-Qwen4-35B-A3B-BF16.gguf"));
        let custom = touch(&dir.join("o").join("Bonsai-Custom.gguf"));
        let gone = dir.join("gone").join("Gone.gguf");
        let mut cfg = AppConfig { bonsai_dir: Some(folder.clone()), ..AppConfig::default() };
        cfg.runtime.use_model(q4.clone(), Some(q4_mmproj.clone()));
        cfg.runtime.remember(&custom, None);
        cfg.runtime.remember(&gone, None);

        let choices = model_choices(&cfg);
        let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Bonsai", "Qwen4 35B A3B Uncensored", "Bonsai-Custom"], "a missing file is left out");
        assert_eq!(choices.iter().map(|c| c.active).collect::<Vec<_>>(), [false, true, false]);
        assert!(choices.iter().all(|c| c.usable));
        let (bonsai, q, other) = (&choices[0], &choices[1], &choices[2]);
        assert!(bonsai.is_folder() && bonsai.note.contains("fast"), "{}", bonsai.note);
        assert_eq!(q.catalog_id, Some("qwen4-35b-uncensored"));
        assert!(q.note.contains("8 GB GPU"), "{}", q.note);
        assert_eq!(q.load_text(), "it loads in about 25 s", "the tuned launch's load time");
        assert_eq!(q.start, ChoiceStart::Model { model: q4.clone(), mmproj: Some(q4_mmproj.clone()) });
        assert!(other.note.contains("no vision") && other.load_secs.is_none(), "{}", other.note);

        let name = |n: &str| find_choice(&choices, n).map(|c| c.label.clone());
        assert_eq!(name("BONSAI").unwrap(), "Bonsai", "the folder before the prefix of Bonsai-Custom");
        assert_eq!(name("qwen").unwrap(), "Qwen4 35B A3B Uncensored");
        assert_eq!(name("qwen4-35b-uncensored").unwrap(), "Qwen4 35B A3B Uncensored");
        assert_eq!(name(" qwen4 35b a3b ").unwrap(), "Qwen4 35B A3B Uncensored");
        assert_eq!(
            name("Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf").unwrap(),
            "Qwen4 35B A3B Uncensored"
        );
        assert_eq!(name("bonsai-c").unwrap(), "Bonsai-Custom");
        assert_eq!(name(custom.to_str().unwrap()).unwrap(), "Bonsai-Custom");
        let unknown = name("llama").unwrap_err();
        assert!(unknown.contains("Bonsai, Qwen4 35B A3B Uncensored, Bonsai-Custom"), "{unknown}");
        let many = name("bo").unwrap_err();
        assert!(many.contains("more than one") && many.contains("Bonsai-Custom"), "{many}");
        assert!(name("").is_err());
        assert!(find_choice(&[], "bonsai").unwrap_err().contains("bh3 models use"));

        // To the folder and back: the runtime goes off, the model keeps its projector.
        apply_choice(&mut cfg, bonsai);
        assert!(!cfg.runtime.is_active() && cfg.runtime.mmproj.is_none());
        let back = model_choices(&cfg);
        assert_eq!(back.iter().map(|c| c.active).collect::<Vec<_>>(), [true, false, false]);
        apply_choice(&mut cfg, &back[1]);
        assert_eq!((cfg.runtime.model.as_ref(), cfg.runtime.mmproj.as_ref()), (Some(&q4), Some(&q4_mmproj)));
        assert_eq!(cfg.runtime.remembered.len(), 3, "nothing added twice: {:?}", cfg.runtime.remembered);

        // A folder that is not usable is only listed while it is in use.
        cfg.bonsai_dir = Some(dir.join("no-folder"));
        let labels: Vec<String> = model_choices(&cfg).into_iter().map(|c| c.label).collect();
        assert_eq!(labels, ["Qwen4 35B A3B Uncensored", "Bonsai-Custom"]);
        cfg.runtime.model = None;
        let folder_only = model_choices(&cfg);
        assert!(folder_only[0].is_folder() && folder_only[0].active && !folder_only[0].usable);
        // The model in use whose file is gone stays listed (not usable); one never remembered too.
        cfg.runtime.model = Some(gone.clone());
        let listed = model_choices(&cfg);
        let missing = listed.iter().find(|c| c.label == "Gone").expect("the active one is listed");
        assert!(missing.active && !missing.usable && missing.note.starts_with("File not found"), "{missing:?}");
        cfg.runtime.remembered.clear();
        cfg.runtime.model = Some(custom.clone());
        let labels: Vec<String> = model_choices(&cfg).into_iter().map(|c| c.label).collect();
        assert_eq!(labels, ["Bonsai-Custom"]);
        let _ = fs::remove_dir_all(&dir);
    }

    /// Texts name the running model (Bonsai inside the chosen folder, else its label or stem),
    /// else the chosen one, else "The model"; `mid` and `fill` give the in-sentence form.
    #[test]
    fn model_name_for_texts() {
        let folder = PathBuf::from(r"D:\Bonsai-demo");
        let q4 = PathBuf::from(r"D:\m\Qwen4-35B-A3B-Uncensored-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf");
        let none = AppConfig::default();
        assert_eq!(model_name(&none, None).to_string(), "The model");
        assert_eq!(model_name(&none, None).mid(), "the model");
        assert_eq!(
            model_name(&none, None).fill("{model} is ready - start {model}"),
            "The model is ready - start the model"
        );
        assert_eq!(model_name(&none, Some("/x/Other-7B.gguf")).to_string(), "Other-7B");

        let mut cfg = AppConfig { bonsai_dir: Some(folder.clone()), ..AppConfig::default() };
        assert_eq!(model_name(&cfg, None).to_string(), "Bonsai");
        let in_folder = r"D:\Bonsai-demo\models\bonsai2-gguf\27B\Ternary-Bonsai-2-27B-PTQ1_0.gguf";
        assert_eq!(model_name(&cfg, Some(in_folder)).to_string(), "Bonsai");
        assert_eq!(
            model_name(&cfg, Some(q4.to_str().unwrap())).to_string(),
            "Qwen4 35B A3B Uncensored",
            "the server is the truth"
        );
        let q4_in_folder = folder.join("models").join(q4.file_name().unwrap());
        assert_eq!(
            model_name(&cfg, q4_in_folder.to_str()).to_string(),
            "Qwen4 35B A3B Uncensored",
            "a catalog model keeps its name"
        );
        let other_model_in_folder = folder.join("models").join("Other-7B-Q4_K_M.gguf");
        assert_eq!(model_name(&cfg, other_model_in_folder.to_str()).to_string(), "Bonsai", "the folder's model");
        let other_in_folder = folder.join("models").join("Bonsai-8B-Q1_0.gguf");
        assert_eq!(model_name(&cfg, other_in_folder.to_str()).to_string(), "Bonsai", "the folder's own model");

        cfg.runtime.use_model(q4.clone(), None);
        let name = model_name(&cfg, None);
        assert_eq!(
            (name.to_string(), name.mid()),
            ("Qwen4 35B A3B Uncensored".to_string(), "Qwen4 35B A3B Uncensored")
        );
        assert_eq!(name.fill("Starting {model}..."), "Starting Qwen4 35B A3B Uncensored...");
        assert_eq!(
            model_name(&cfg, Some(in_folder)).to_string(),
            "Ternary-Bonsai-2-27B-PTQ1_0",
            "the folder is not chosen"
        );
        assert_eq!(model_name(&cfg, Some("")).to_string(), "Qwen4 35B A3B Uncensored");
    }
}
