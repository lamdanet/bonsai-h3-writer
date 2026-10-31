//! LoRA files of ComfyUI: where they are and what their files say about trigger words.
//!
//! - [`lora_dirs`]: ComfyUI's LoRA folders: Comfy Desktop's model paths
//!   (`%APPDATA%\Comfy Desktop\instance-model-paths\*.yaml`, its installs' `models\loras`), the
//!   older desktop app's `extra_models_config.yaml`, `extra_model_paths.yaml` next to a ComfyUI, the
//!   `models\loras` above any known path (ffmpeg in ComfyUI's venv, a picture in its `input`
//!   folder), and the folders from the settings.
//! - [`list_files`]: the `.safetensors` files in them (also in subfolders), each once.
//! - [`file_facts`]: trigger words and text the file and the files next to it hold: the
//!   safetensors metadata (`modelspec.trigger_phrase`, a short `ss_tag_frequency`, notes) and
//!   Civitai sidecars (`.civitai.info`, LoRA Manager's `.metadata.json`, a webui `.json`, `.txt`).
//! - [`matches`]: a saved LoRA that belongs to a file ("Breastplay jiggle" and
//!   `breastplayjiggle_h3_v2`).

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// File endings of LoRAs ComfyUI loads.
const EXTENSIONS: [&str; 3] = ["safetensors", "ckpt", "pt"];
/// Larger safetensors headers are not read (a header is the tensor index plus metadata, well under).
const MAX_HEADER: u64 = 64 * 1024 * 1024;
/// Subfolder depth searched below a LoRA folder.
const MAX_DEPTH: usize = 3;

/// One LoRA file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoraFile {
    pub path: PathBuf,
    /// File name without its ending ("H3_slop_bounce"); ComfyUI shows it with the subfolder.
    pub stem: String,
    pub size: u64,
}

impl LoraFile {
    /// The file stem as a name: `_` and `-` as spaces ("H3 slop bounce").
    pub fn pretty_name(&self) -> String {
        pretty(&self.stem)
    }
}

/// `H3_slop_bounce` -> `H3 slop bounce`.
pub fn pretty(stem: &str) -> String {
    stem.replace(['_', '-'], " ").split_whitespace().collect::<Vec<_>>().join(" ")
}

/// ComfyUI's LoRA folders that exist: `extra` (the settings) first, then the ones found from
/// Comfy Desktop's files and from `hints` (paths inside a ComfyUI: its ffmpeg, a picture in its
/// input folder). Each once.
pub fn lora_dirs(extra: &[PathBuf], hints: &[PathBuf]) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = extra.to_vec();
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        found.extend(desktop_dirs(&appdata));
    }
    for hint in hints {
        for dir in hint.ancestors().take(8) {
            found.push(dir.join("models").join("loras"));
            found.push(dir.join("ComfyUI").join("models").join("loras"));
            found.extend(yaml_lora_dirs(&dir.join("extra_model_paths.yaml")));
        }
    }
    let mut out: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for dir in found {
        let key = dir.to_string_lossy().to_lowercase().replace('/', "\\").trim_end_matches('\\').to_string();
        if !seen.contains(&key) && dir.is_dir() {
            seen.push(key);
            out.push(dir);
        }
    }
    out
}

/// [`lora_dirs`] with the settings' folders and ffmpeg (often the one in ComfyUI's venv) and
/// `hints` (the pictures and videos in use, often in ComfyUI's input folder).
pub fn dirs_for(cfg: &crate::config::AppConfig, hints: &[PathBuf]) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = hints.to_vec();
    all.extend(cfg.ffmpeg_path.clone());
    lora_dirs(&cfg.lora_dirs, &all)
}

/// LoRA folders from the Comfy Desktop app (`<appdata>\Comfy Desktop`: model path files and its
/// installs) and the older ComfyUI desktop app (`<appdata>\ComfyUI\extra_models_config.yaml`).
fn desktop_dirs(appdata: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let desktop = appdata.join("Comfy Desktop");
    if let Ok(entries) = std::fs::read_dir(desktop.join("instance-model-paths")) {
        for e in entries.flatten() {
            out.extend(yaml_lora_dirs(&e.path()));
        }
    }
    if let Ok(text) = std::fs::read_to_string(desktop.join("installations.json")) {
        if let Ok(Value::Array(installs)) = serde_json::from_str::<Value>(&text) {
            for install in installs {
                if let Some(path) = install.get("installPath").and_then(Value::as_str) {
                    let root = PathBuf::from(path);
                    out.push(root.join("ComfyUI").join("models").join("loras"));
                    out.push(root.join("models").join("loras"));
                    out.extend(yaml_lora_dirs(&root.join("ComfyUI").join("extra_model_paths.yaml")));
                }
            }
        }
    }
    out.extend(yaml_lora_dirs(&appdata.join("ComfyUI").join("extra_models_config.yaml")));
    out
}

/// The LoRA folders of a ComfyUI model paths file (`extra_model_paths.yaml` style): per block its
/// `base_path` joined with each line of its `loras` entry.
fn yaml_lora_dirs(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path).map(|t| parse_model_paths(&t)).unwrap_or_default()
}

/// See [`yaml_lora_dirs`]. Only what ComfyUI's files use: `key: value`, quoted or not, and `|`
/// blocks of one folder per line.
pub fn parse_model_paths(text: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut base: Option<PathBuf> = None;
    let mut loras: Vec<String> = Vec::new();
    let mut in_loras_block = false;
    let flush = |base: &Option<PathBuf>, loras: &mut Vec<String>, out: &mut Vec<PathBuf>| {
        for l in loras.drain(..) {
            let p = PathBuf::from(&l);
            out.push(match (p.is_absolute(), base) {
                (false, Some(b)) => b.join(l.trim_end_matches(['/', '\\'])),
                _ => PathBuf::from(l.trim_end_matches(['/', '\\'])),
            });
        }
    };
    for raw in text.lines() {
        let line = raw.split(" #").next().unwrap_or("");
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if indent == 0 {
            // A new block.
            flush(&base, &mut loras, &mut out);
            base = None;
            in_loras_block = false;
            continue;
        }
        let trimmed = line.trim();
        if in_loras_block {
            if trimmed.contains(':') && !trimmed.contains(":\\") && !trimmed.contains(":/") {
                in_loras_block = false;
            } else {
                loras.push(unquote(trimmed));
                continue;
            }
        }
        let Some((key, value)) = trimmed.split_once(": ").or_else(|| trimmed.strip_suffix(':').map(|k| (k, ""))) else {
            continue;
        };
        let key = unquote(key);
        let value = value.trim();
        match key.as_str() {
            "base_path" => base = Some(PathBuf::from(unquote(value))),
            "loras" if value.starts_with('|') || value.is_empty() => in_loras_block = true,
            "loras" => loras.push(unquote(value)),
            _ => {}
        }
    }
    flush(&base, &mut loras, &mut out);
    out
}

fn unquote(text: &str) -> String {
    text.trim().trim_matches(['\'', '"']).trim().to_string()
}

/// The LoRA files in `dirs` and their subfolders, sorted by name, each path once.
pub fn list_files(dirs: &[PathBuf]) -> Vec<LoraFile> {
    let mut out: Vec<LoraFile> = Vec::new();
    for dir in dirs {
        walk(dir, 0, &mut out);
    }
    out.sort_by_key(|f| f.stem.to_lowercase());
    out.dedup_by(|a, b| a.path == b.path);
    out
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<LoraFile>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            if depth < MAX_DEPTH {
                walk(&path, depth + 1, out);
            }
            continue;
        }
        let ext = path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
        if !EXTENSIONS.contains(&ext.as_str()) {
            continue;
        }
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
        let size = e.metadata().map(|m| m.len()).unwrap_or(0);
        out.push(LoraFile { path, stem, size });
    }
}

/// What a LoRA's file and the files next to it say.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileFacts {
    /// Trigger words named there (each once).
    pub triggers: Vec<String>,
    /// Text about it (Civitai description, usage notes), plain, to read or to ask Bonsai about.
    pub description: String,
    /// Where the triggers came from, e.g. "civitai.info" or "the file's metadata".
    pub source: String,
}

/// [`FileFacts`] of the LoRA at `path`: sidecar files first (Civitai's words are the real ones),
/// then the safetensors metadata.
pub fn file_facts(path: &Path) -> FileFacts {
    let mut facts = FileFacts::default();
    let base = path.with_extension("");
    let side = |ending: &str| PathBuf::from(format!("{}{ending}", base.display()));
    if let Some(json) = read_json(&side(".civitai.info")) {
        take_words(&mut facts, json.get("trainedWords"), "its .civitai.info file");
        push_text(&mut facts, json.pointer("/model/description"));
        push_text(&mut facts, json.get("description"));
    }
    if let Some(json) = read_json(&side(".metadata.json")) {
        take_words(&mut facts, json.pointer("/civitai/trainedWords"), "its .metadata.json file");
        push_text(&mut facts, json.get("modelDescription"));
        push_text(&mut facts, json.get("notes"));
    }
    if let Some(json) = read_json(&side(".json")) {
        if let Some(words) = json.get("activation text").and_then(Value::as_str) {
            take_list(&mut facts, words, "its .json file");
        }
        push_text(&mut facts, json.get("description"));
        push_text(&mut facts, json.get("notes"));
    }
    if let Ok(text) = std::fs::read_to_string(side(".txt")) {
        push_plain(&mut facts, &text);
    }
    if path.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("safetensors")) {
        let meta = safetensors_metadata(path);
        for key in [
            "modelspec.trigger_phrase",
            "modelspec.trigger_word",
            "trigger_phrase",
            "trigger_words",
            "ss_trigger_words",
        ] {
            if let Some(words) = meta.get(key) {
                take_list(&mut facts, words, "the file's metadata");
            }
        }
        if let Some(tags) = meta.get("ss_tag_frequency").and_then(|t| few_tags(t)) {
            for tag in tags {
                take_list(&mut facts, &tag, "the file's training tags");
            }
        }
        // Not the trainers' notes ("Epoch 1 training via Civitai Spine Controller").
        for key in ["modelspec.description", "ss_usage_hint"] {
            if let Some(text) = meta.get(key).filter(|t| !t.trim().is_empty() && t.trim() != "None") {
                push_plain(&mut facts, text);
            }
        }
    }
    facts
}

fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn take_words(facts: &mut FileFacts, words: Option<&Value>, source: &str) {
    let Some(Value::Array(words)) = words else { return };
    for w in words.iter().filter_map(Value::as_str) {
        take_list(facts, w, source);
    }
}

/// Trigger words separated by commas (Civitai keeps each chip whole; a webui text is a list).
fn take_list(facts: &mut FileFacts, words: &str, source: &str) {
    let mut added = false;
    for w in split_words(words) {
        if !facts.triggers.iter().any(|t| t.eq_ignore_ascii_case(&w)) {
            facts.triggers.push(w);
            added = true;
        }
    }
    if added && facts.source.is_empty() {
        facts.source = source.to_string();
    }
}

/// A trigger list: one phrase when its comma pieces are single lower-case words of one phrase
/// ("breasts bounce, shake, jiggle and sway"), else the pieces.
fn split_words(text: &str) -> Vec<String> {
    let found = crate::lora_words::from_description(&format!("Trigger words: {text}"));
    if found.is_empty() {
        let t = crate::lora::clean_trigger(text);
        return if t.is_empty() { Vec::new() } else { vec![t] };
    }
    found
}

fn push_text(facts: &mut FileFacts, value: Option<&Value>) {
    if let Some(text) = value.and_then(Value::as_str) {
        push_plain(facts, &plain_text(text));
    }
}

fn push_plain(facts: &mut FileFacts, text: &str) {
    let text = text.trim();
    if text.is_empty() || facts.description.contains(text) {
        return;
    }
    if !facts.description.is_empty() {
        facts.description.push_str("\n\n");
    }
    facts.description.push_str(text);
}

/// HTML (Civitai descriptions) as plain text: paragraphs and line breaks as new lines, tags off,
/// the usual entities decoded.
pub fn plain_text(html: &str) -> String {
    let mut text = html.to_string();
    for (from, to) in
        [("<br>", "\n"), ("<br/>", "\n"), ("<br />", "\n"), ("</p>", "\n"), ("</li>", "\n"), ("<li>", "- ")]
    {
        text = text.replace(from, to);
    }
    let mut out = String::with_capacity(text.len());
    let mut in_tag = false;
    for c in text.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    out.lines().map(str::trim_end).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// The `__metadata__` strings of a safetensors file (empty when it has none or is unreadable).
pub fn safetensors_metadata(path: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Ok(mut file) = File::open(path) else { return out };
    let mut len = [0u8; 8];
    if file.read_exact(&mut len).is_err() {
        return out;
    }
    let n = u64::from_le_bytes(len);
    if n == 0 || n > MAX_HEADER {
        return out;
    }
    let mut header = vec![0u8; n as usize];
    if file.read_exact(&mut header).is_err() {
        return out;
    }
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(&header) else { return out };
    if let Some(Value::Object(meta)) = map.get("__metadata__") {
        for (k, v) in meta {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            out.insert(k.clone(), text);
        }
    }
    out
}

/// The tags of a short `ss_tag_frequency` (a trigger-word dataset, at most 5 distinct tags; long
/// lists are captions, not triggers).
fn few_tags(json: &str) -> Option<Vec<String>> {
    let Ok(Value::Object(dirs)) = serde_json::from_str::<Value>(json) else { return None };
    let mut tags: Vec<String> = Vec::new();
    for tags_of in dirs.values() {
        if let Value::Object(t) = tags_of {
            for tag in t.keys() {
                let tag = tag.trim();
                if !tag.is_empty() && !tags.iter().any(|x| x == tag) {
                    tags.push(tag.to_string());
                }
            }
        }
    }
    (!tags.is_empty() && tags.len() <= 5).then_some(tags)
}

/// Letters and digits only, lower case.
fn squash(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A saved LoRA called `name` belongs to the file `stem`: its file is `stem`, or the squashed
/// name is in the squashed stem ("Slop bounce" -> `H3_slop_bounce`, "Breastplay jiggle" ->
/// `breastplayjiggle_h3_v2`). Names under 4 letters only match exactly.
pub fn matches(name: &str, file: &str, stem: &str) -> bool {
    if !file.trim().is_empty() {
        return file.trim().eq_ignore_ascii_case(stem);
    }
    let (n, s) = (squash(name), squash(stem));
    if n.len() < 4 {
        return n == s;
    }
    s.contains(&n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comfy_desktop_model_paths_are_read() {
        let yaml = "# Generated by Comfy Desktop\ncomfy.desktop_0:\n  base_path: 'D:\\Comfy\\models'\n  is_default: true\n  \
                    'checkpoints': 'checkpoints/'\n  'loras': 'loras/'\n  'controlnet': |-\n    controlnet/\n    t2i_adapter/\n\
                    other:\n  base_path: E:/AI\n  loras: |\n    models/loras\n    D:\\More\\loras\n  vae: vae/\n";
        assert_eq!(
            parse_model_paths(yaml),
            vec![
                PathBuf::from("D:\\Comfy\\models").join("loras"),
                PathBuf::from("E:/AI").join("models/loras"),
                PathBuf::from("D:\\More\\loras"),
            ]
        );
    }

    #[test]
    fn saved_names_find_their_files() {
        assert!(matches("Slop bounce", "", "H3_slop_bounce"));
        assert!(matches("Breastplay jiggle", "", "breastplayjiggle_h3_v2"));
        assert!(!matches("Slop twerk", "", "H3_slop_bounce"));
        assert!(matches("anything", "H3_slop_bounce", "H3_slop_bounce"));
        assert!(!matches("Slop bounce", "other", "H3_slop_bounce"));
        assert_eq!(pretty("H3_Slop_Twerk-v2"), "H3 Slop Twerk v2");
    }

    #[test]
    fn civitai_html_becomes_plain_text() {
        let html = "<p>Trigger: <strong>BBWBOUNCE</strong></p><ul><li>use 0.8</li></ul>&quot;hi&quot; &amp; bye";
        assert_eq!(plain_text(html), "Trigger: BBWBOUNCE\n- use 0.8\n\"hi\" & bye");
    }

    #[test]
    fn files_and_sidecars_give_triggers() {
        let dir = std::env::temp_dir().join(format!("bh3-lora-scan-{}", std::process::id()));
        let sub = dir.join("motion");
        std::fs::create_dir_all(&sub).unwrap();
        // A safetensors file with metadata: 8-byte length, then the JSON header.
        let header = serde_json::json!({
            "__metadata__": {"ss_tag_frequency": "{\"1_BBWBOUNCE\": {\"BBWBOUNCE\": 1}}", "ss_usage_hint": "Use at 0.8", "notes": "Epoch 1"}
        })
        .to_string();
        let mut bytes = (header.len() as u64).to_le_bytes().to_vec();
        bytes.extend(header.as_bytes());
        std::fs::write(sub.join("H3_bbw.safetensors"), &bytes).unwrap();
        std::fs::write(
            dir.join("jiggle.civitai.info"),
            r#"{"trainedWords": ["causing her breasts to jiggle side to side"], "description": "<p>Sway shots.</p>"}"#,
        )
        .unwrap();
        std::fs::write(dir.join("jiggle.safetensors"), [0u8; 8]).unwrap();
        std::fs::write(dir.join("readme.md"), "x").unwrap();

        let files = list_files(std::slice::from_ref(&dir));
        let stems: Vec<&str> = files.iter().map(|f| f.stem.as_str()).collect();
        assert_eq!(stems, vec!["H3_bbw", "jiggle"]);
        let bbw = file_facts(&files[0].path);
        assert_eq!(bbw.triggers, vec!["BBWBOUNCE"]);
        assert_eq!(bbw.source, "the file's training tags");
        assert_eq!(bbw.description, "Use at 0.8");
        let jiggle = file_facts(&files[1].path);
        assert_eq!(jiggle.triggers, vec!["causing her breasts to jiggle side to side"]);
        assert_eq!(jiggle.description, "Sway shots.");
        std::fs::remove_dir_all(&dir).ok();
    }
}
