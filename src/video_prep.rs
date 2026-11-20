//! Make a ComfyUI input copy of a video for the MiniMax H3 workflows: 24 fps (the rate H3 reads
//! reference video at), a small size (decoding a full-size clip inside ComfyUI costs several GB of
//! RAM), optionally one part of it (a shot as the motion reference), with its sound.
//!
//! The app's take on `prep_video_24fps.py` (PyAV) with ffmpeg: `fps=24` keeps the frame showing at
//! each 1/24 s tick, the picture is scaled to the size (cropped to fill it, padded, or stretched as
//! the script did), x264 at CRF 14 / slow, AAC sound. [`args`] builds the command (tested), [`run`]
//! runs it with progress and Cancel, [`default_name`] names the copy like the earlier ones:
//! `motionref - <name> (24fps 512x768).mp4`.

use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{bail, Context};

/// H3 reads reference video at 24 fps.
pub const H3_FPS: u32 = 24;
/// x264 quality of the copy (lower = better; 14 is near lossless, as the earlier copies).
pub const DEFAULT_CRF: u32 = 14;

/// How the picture fills the new size when its shape differs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Fit {
    /// Scaled to cover the size, the overhang cut off evenly (nothing is squeezed).
    #[default]
    Crop,
    /// Scaled to fit inside, black bars fill the rest.
    Pad,
    /// Scaled to the size exactly (squeezed when the shape differs - what the old script did).
    Stretch,
}

impl Fit {
    pub fn label(self) -> &'static str {
        match self {
            Fit::Crop => "Crop to fill",
            Fit::Pad => "Black bars",
            Fit::Stretch => "Stretch",
        }
    }
}

/// What to make.
#[derive(Debug, Clone, PartialEq)]
pub struct Prep {
    pub src: PathBuf,
    pub dst: PathBuf,
    /// Seconds into the video where the copy starts.
    pub start_s: f32,
    /// Where it ends (`None`: the end of the video).
    pub end_s: Option<f32>,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub fit: Fit,
    pub audio: bool,
    pub crf: u32,
}

impl Prep {
    /// The length of the copy (`length_s`: the whole video).
    pub fn length(&self, length_s: f32) -> f32 {
        (self.end_s.unwrap_or(length_s).min(length_s) - self.start_s).max(0.0)
    }
}

/// The video filter: frame rate, then the size by `fit`, square pixels.
pub fn filter(p: &Prep) -> String {
    let (w, h) = (p.width, p.height);
    let size = match p.fit {
        Fit::Crop => format!("scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos,crop={w}:{h}"),
        Fit::Pad => format!(
            "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2:black"
        ),
        Fit::Stretch => format!("scale={w}:{h}:flags=lanczos"),
    };
    format!("fps={},{size},setsar=1", p.fps)
}

/// The ffmpeg arguments (progress as `key=value` lines on stdout).
pub fn args(p: &Prep) -> Vec<OsString> {
    let mut a: Vec<OsString> =
        ["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-progress", "pipe:1", "-nostats"]
            .iter()
            .map(OsString::from)
            .collect();
    if p.start_s > 0.0 {
        a.push("-ss".into());
        a.push(format!("{:.3}", p.start_s).into());
    }
    a.push("-i".into());
    a.push(p.src.clone().into_os_string());
    if let Some(end) = p.end_s {
        a.push("-t".into());
        a.push(format!("{:.3}", (end - p.start_s).max(0.04)).into());
    }
    for s in ["-map", "0:v:0", "-vf"] {
        a.push(s.into());
    }
    a.push(filter(p).into());
    for s in ["-c:v", "libx264", "-preset", "slow", "-pix_fmt", "yuv420p", "-crf"] {
        a.push(s.into());
    }
    a.push(p.crf.to_string().into());
    if p.audio {
        for s in ["-map", "0:a:0?", "-c:a", "aac", "-b:a", "192k"] {
            a.push(s.into());
        }
    } else {
        a.push("-an".into());
    }
    for s in ["-movflags", "+faststart"] {
        a.push(s.into());
    }
    a.push(p.dst.clone().into_os_string());
    a
}

/// Seconds as a name part: `3.04` -> "3.04", `4` -> "4".
fn secs(s: f32) -> String {
    let text = format!("{s:.2}");
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// The copy's file name: `motionref - <name>[ <start>-<end>s] (24fps 512x768).mp4`.
pub fn default_name(p: &Prep, length_s: f32) -> String {
    let stem = p.src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "video".into());
    let stem = stem.strip_prefix("motionref - ").unwrap_or(&stem).trim().to_string();
    // A copy made from a copy: its "(24fps 512x768)" goes, the new one is added below.
    static SIZE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let size = SIZE.get_or_init(|| regex::Regex::new(r"\s*\(\d+fps \d+x\d+\)\s*$").expect("size suffix"));
    let stem = size.replace(&stem, "").trim().to_string();
    let end = p.end_s.unwrap_or(length_s);
    let part = if p.start_s > 0.0 || end < length_s - 0.01 {
        format!(" {}-{}s", secs(p.start_s), secs(end))
    } else {
        String::new()
    };
    format!("motionref - {stem}{part} ({}fps {}x{}).mp4", p.fps, p.width, p.height)
}

/// ComfyUI's input folder, from the LoRA folders the app finds (`<base>\models\loras` ->
/// `<base>\input`), else `None`.
pub fn comfy_input_dir(lora_dirs: &[PathBuf]) -> Option<PathBuf> {
    lora_dirs.iter().find_map(|d| {
        let base = d.parent()?.parent()?;
        Some(base.join("input")).filter(|i| i.is_dir())
    })
}

/// Seconds done from a `-progress` line (`out_time_us=3041667` or `out_time_ms=...`, both in
/// microseconds), else `None`.
pub fn progress_secs(line: &str) -> Option<f32> {
    let (key, value) = line.trim().split_once('=')?;
    if key == "out_time_us" || key == "out_time_ms" {
        value.trim().parse::<f64>().ok().map(|us| (us / 1_000_000.0) as f32)
    } else {
        None
    }
}

/// `a` and `b` are the same file (however the paths are spelled), or the same path.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => a == b,
    }
}

/// Run ffmpeg for `p`, calling `progress` with the seconds done; `cancel` stops it (the half-made
/// file is removed).
pub fn run(ffmpeg: &Path, p: &Prep, cancel: &AtomicBool, mut progress: impl FnMut(f32)) -> anyhow::Result<()> {
    if !p.src.is_file() {
        bail!("the video {} does not exist", p.src.display());
    }
    if same_file(&p.src, &p.dst) {
        bail!("the copy would replace the original: choose another name");
    }
    if let Some(dir) = p.dst.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    let mut cmd = std::process::Command::new(ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(crate::server::CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .args(args(p))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("starting ffmpeg ({})", ffmpeg.display()))?;
    let stderr = child.stderr.take();
    let errors = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut e) = stderr {
            let _ = std::io::Read::read_to_string(&mut e, &mut text);
        }
        text
    });
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                break;
            }
            if let Some(s) = progress_secs(&line) {
                progress(s);
            }
        }
    }
    let status = child.wait().context("waiting for ffmpeg")?;
    let log = errors.join().unwrap_or_default();
    if cancel.load(Ordering::SeqCst) {
        let _ = std::fs::remove_file(&p.dst);
        bail!("cancelled");
    }
    if !status.success() || !p.dst.is_file() {
        let _ = std::fs::remove_file(&p.dst);
        let last = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no message");
        bail!("ffmpeg could not make the copy: {last}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prep() -> Prep {
        Prep {
            src: PathBuf::from(r"D:\clips\kosato 26Jz6 01 - Trim.mp4"),
            dst: PathBuf::from(r"D:\ComfyUI\input\out.mp4"),
            start_s: 0.0,
            end_s: None,
            width: 512,
            height: 768,
            fps: H3_FPS,
            fit: Fit::Crop,
            audio: true,
            crf: DEFAULT_CRF,
        }
    }

    fn text(a: &[OsString]) -> String {
        a.iter().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn the_whole_video_at_24_fps_cropped_with_sound() {
        let a = text(&args(&prep()));
        assert!(!a.contains("-ss") && !a.contains(" -t "), "{a}");
        assert!(a.contains(
            "-vf fps=24,scale=512:768:force_original_aspect_ratio=increase:flags=lanczos,crop=512:768,setsar=1"
        ));
        assert!(a.contains("-c:v libx264 -preset slow -pix_fmt yuv420p -crf 14"));
        assert!(a.contains("-map 0:a:0? -c:a aac"), "{a}");
        assert!(a.ends_with(r"D:\ComfyUI\input\out.mp4"));
    }

    #[test]
    fn a_part_without_sound_padded_or_stretched() {
        let p = Prep { start_s: 3.041667, end_s: Some(4.625), audio: false, fit: Fit::Pad, ..prep() };
        let a = text(&args(&p));
        assert!(a.contains("-ss 3.042 -i"), "{a}");
        assert!(a.contains("-t 1.583"), "{a}");
        assert!(a.contains("pad=512:768:(ow-iw)/2:(oh-ih)/2:black"));
        assert!(a.contains("-an") && !a.contains("aac"));
        let s = filter(&Prep { fit: Fit::Stretch, ..prep() });
        assert_eq!(s, "fps=24,scale=512:768:flags=lanczos,setsar=1");
    }

    #[test]
    fn names_follow_the_earlier_copies() {
        assert_eq!(default_name(&prep(), 11.73), "motionref - kosato 26Jz6 01 - Trim (24fps 512x768).mp4");
        let shot = Prep { start_s: 3.04, end_s: Some(4.63), ..prep() };
        assert_eq!(default_name(&shot, 11.73), "motionref - kosato 26Jz6 01 - Trim 3.04-4.63s (24fps 512x768).mp4");
        let again = Prep { src: PathBuf::from("motionref - dance.mp4"), width: 768, height: 512, ..prep() };
        assert_eq!(default_name(&again, 5.0), "motionref - dance (24fps 768x512).mp4");
        // A copy of a copy keeps one size suffix.
        let copy = Prep { src: PathBuf::from("motionref - dance 1-2s (24fps 512x768).mp4"), ..prep() };
        assert_eq!(default_name(&copy, 5.0), "motionref - dance 1-2s (24fps 512x768).mp4");
        assert!((shot.length(11.73) - 1.59).abs() < 0.01);
        assert!((prep().length(11.73) - 11.73).abs() < 0.01);
    }

    #[test]
    fn progress_lines_give_seconds() {
        assert_eq!(progress_secs("out_time_us=3041667"), Some(3.041667));
        assert_eq!(progress_secs("out_time_ms=1000000"), Some(1.0));
        assert_eq!(progress_secs("frame=73"), None);
        assert_eq!(progress_secs("out_time_us=N/A"), None);
    }

    /// A real copy: `BH3_PREP_SRC`, `BH3_PREP_DST` (and ffmpeg as the app finds it).
    #[test]
    #[ignore]
    fn live_convert() {
        let src = PathBuf::from(std::env::var("BH3_PREP_SRC").expect("BH3_PREP_SRC"));
        let dst = PathBuf::from(std::env::var("BH3_PREP_DST").expect("BH3_PREP_DST"));
        let ffmpeg = crate::video::find_ffmpeg(None).expect("ffmpeg");
        let p = Prep { src, dst: dst.clone(), start_s: 4.625, end_s: Some(6.375), ..prep() };
        let mut last = 0.0;
        run(&ffmpeg, &p, &AtomicBool::new(false), |s| last = s).expect("run");
        let info = crate::video::probe(&ffmpeg, &dst).expect("probe");
        println!("{info:?} progress {last}");
        assert_eq!((info.width, info.height), (512, 768));
        assert!((info.fps - 24.0).abs() < 0.01 && (info.length_s - 1.75).abs() < 0.1, "{info:?}");
    }

    #[test]
    fn the_input_folder_is_next_to_models() {
        let root = std::env::temp_dir().join(format!("bh3-prep-{}", std::process::id()));
        let loras = root.join("models").join("loras");
        std::fs::create_dir_all(&loras).unwrap();
        assert_eq!(comfy_input_dir(std::slice::from_ref(&loras)), None);
        std::fs::create_dir_all(root.join("input")).unwrap();
        assert_eq!(comfy_input_dir(&[loras]), Some(root.join("input")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
