//! ComfyUI's own API, only for what this app needs: whether it is rendering, and freeing the
//! GPU memory its models hold when it is not (so the model of this app can load on an 8 GB card).
//!
//! `GET /queue` -> `{"queue_running": [...], "queue_pending": [...]}`; `POST /free` with
//! `{"unload_models": true, "free_memory": true}` unloads every model and empties the CUDA cache
//! (ComfyUI does it on its worker within about a second; models load again on the next render).

use std::time::{Duration, Instant};

use serde_json::Value;

/// ComfyUI's address (ComfyUI Desktop and the portable build both use port 8188).
pub const DEFAULT_URL: &str = "http://127.0.0.1:8188";

/// What ComfyUI is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comfy {
    /// Not running (or not answering on the address).
    Off,
    /// Running, nothing rendering or queued.
    Idle,
    /// Rendering, or jobs waiting.
    Busy { running: usize, pending: usize },
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(800)).timeout(Duration::from_secs(4)).build()
}

/// The queue's state from `GET /queue`'s answer.
pub fn parse_queue(v: &Value) -> Option<Comfy> {
    let count = |k: &str| v.get(k).and_then(Value::as_array).map(Vec::len);
    let (running, pending) = (count("queue_running")?, count("queue_pending")?);
    Some(match running + pending {
        0 => Comfy::Idle,
        _ => Comfy::Busy { running, pending },
    })
}

/// What ComfyUI at `url` is doing.
pub fn state(url: &str) -> Comfy {
    let url = format!("{}/queue", url.trim_end_matches('/'));
    match agent().get(&url).call().ok().and_then(|r| r.into_json::<Value>().ok()) {
        Some(v) => parse_queue(&v).unwrap_or(Comfy::Off),
        None => Comfy::Off,
    }
}

/// Ask ComfyUI to unload its models and free the GPU memory.
pub fn free(url: &str) -> anyhow::Result<()> {
    let url = format!("{}/free", url.trim_end_matches('/'));
    agent().post(&url).send_json(serde_json::json!({"unload_models": true, "free_memory": true}))?;
    Ok(())
}

/// What [`free_if_idle`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Freed {
    /// ComfyUI does not run.
    NotRunning,
    /// It renders: nothing was freed.
    Busy { running: usize, pending: usize },
    /// Freed: VRAM used by other programs before and after (MB, when nvidia-smi tells).
    Freed { before: Option<u32>, after: Option<u32> },
    /// The request failed.
    Failed(String),
}

impl Freed {
    /// For the log and the status line.
    pub fn message(&self) -> String {
        match self {
            Freed::NotRunning => "ComfyUI is not running".to_string(),
            Freed::Busy { running, pending } => {
                format!("ComfyUI is rendering ({running} running, {pending} waiting) - its VRAM was left alone")
            }
            Freed::Freed { before: Some(b), after: Some(a) } => {
                format!("ComfyUI was idle: freed its VRAM (other programs {b} MB -> {a} MB)")
            }
            Freed::Freed { .. } => "ComfyUI was idle: freed its VRAM".to_string(),
            Freed::Failed(e) => format!("Could not free ComfyUI's VRAM: {e}"),
        }
    }
}

/// VRAM other programs use (MB), when nvidia-smi answers.
fn others_mb() -> Option<u32> {
    crate::gpu::query().map(|info| crate::gpu::vram_used_by_others(&info))
}

/// When ComfyUI at `url` renders nothing, free its VRAM and wait (up to `wait`) for the memory to
/// come back, so a model started next finds it.
pub fn free_if_idle(url: &str, wait: Duration) -> Freed {
    match state(url) {
        Comfy::Off => return Freed::NotRunning,
        Comfy::Busy { running, pending } => return Freed::Busy { running, pending },
        Comfy::Idle => {}
    }
    let before = others_mb();
    if let Err(e) = free(url) {
        return Freed::Failed(format!("{e:#}"));
    }
    // ComfyUI unloads on its worker loop (about a second); stop waiting once the used memory
    // stops falling, or nvidia-smi cannot tell.
    let started = Instant::now();
    let mut last = before;
    let mut steady = 0;
    while started.elapsed() < wait && before.is_some() {
        std::thread::sleep(Duration::from_millis(300));
        let now = others_mb();
        match (now, last) {
            (Some(n), Some(l)) if n + 50 < l => steady = 0,
            _ => steady += 1,
        }
        last = now.or(last);
        // Give the unload a moment to begin before taking "no change" for done.
        if steady >= 4 && started.elapsed() > Duration::from_millis(1500) {
            break;
        }
    }
    Freed::Freed { before, after: others_mb().or(last) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_is_read() {
        let idle = serde_json::json!({"queue_running": [], "queue_pending": []});
        assert_eq!(parse_queue(&idle), Some(Comfy::Idle));
        let busy = serde_json::json!({"queue_running": [[1, "a"]], "queue_pending": [[2, "b"], [3, "c"]]});
        assert_eq!(parse_queue(&busy), Some(Comfy::Busy { running: 1, pending: 2 }));
        assert_eq!(parse_queue(&serde_json::json!({"error": "x"})), None);
    }

    #[test]
    fn nothing_answering_is_off() {
        // A port nothing listens on.
        assert_eq!(state("http://127.0.0.1:9"), Comfy::Off);
        assert_eq!(free_if_idle("http://127.0.0.1:9", Duration::from_millis(10)), Freed::NotRunning);
    }
}
