//! A motion prompt in the forms a render can use: as written, with the reference video
//! (`<Video 1>` gives the motion), **without the video** (pictures only: the same shots and cut
//! times, the video's sentences and retention line gone), and **one single take per cut** (every
//! shot as its own clip of the same length, to render one by one and join).
//!
//! Without the video H3 has only the words: a render did the six moves in order but its cuts
//! drifted 0.3-0.9 s late. One clip per cut keeps every move whole - each clip says to make the
//! move once at natural speed and then hold the last pose, a clean point to trim and join (the
//! joined clips matched the video's moves closest of the pictures-only ways).
//!
//! The forms come from the prompt text ([`parts`]), so a prompt written now, opened from History
//! or pasted works alike.

use std::sync::OnceLock;

use regex::Regex;

use crate::lengths;
use crate::sections;
use crate::video;

/// The parts of an r2v prompt.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parts {
    pub subjects: Vec<String>,
    pub summary: String,
    pub retention: Vec<String>,
    /// detailed_description lines before the first shot (the style sentence).
    pub style: Vec<String>,
    pub shots: Vec<Shot>,
    pub soundscape: String,
    pub music: String,
}

/// One `[Shot N]` of the detailed_description.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shot {
    pub number: usize,
    /// Where it starts (`At MM:SS.mmm`; 0 for the first).
    pub start_s: f32,
    /// The text after `[Shot N] `.
    pub text: String,
}

fn regex(cell: &'static OnceLock<Option<Regex>>, pattern: &str) -> Option<&'static Regex> {
    cell.get_or_init(|| Regex::new(pattern).ok()).as_ref()
}

/// The parts of an r2v prompt (`None` without a detailed_description with shots).
pub fn parts(prompt: &str) -> Option<Parts> {
    static HEAD: OnceLock<Option<Regex>> = OnceLock::new();
    static SHOT: OnceLock<Option<Regex>> = OnceLock::new();
    let head = regex(
        &HEAD,
        r"^(subject_definitions|summary|retention_analysis|detailed_description|overall_soundscape|non_diegetic_music):\s*(.*)$",
    )?;
    let shot_re = regex(&SHOT, r"^\[Shot (\d+)\]\s*(.*)$")?;
    let mut p = Parts::default();
    let mut section = "";
    for line in prompt.lines().map(str::trim).filter(|l| !l.is_empty()) {
        if let Some(c) = head.captures(line) {
            section = c.get(1).map_or("", |m| m.as_str());
            let rest = c.get(2).map_or("", |m| m.as_str()).trim().to_string();
            match section {
                "overall_soundscape" => p.soundscape = rest,
                "non_diegetic_music" => p.music = rest,
                "summary" if !rest.is_empty() => p.summary = rest,
                _ => {}
            }
            continue;
        }
        match section {
            "subject_definitions" => p.subjects.push(line.to_string()),
            "summary" => {
                p.summary = if p.summary.is_empty() { line.to_string() } else { format!("{} {line}", p.summary) }
            }
            "retention_analysis" => p.retention.push(line.to_string()),
            "detailed_description" => match shot_re.captures(line) {
                Some(c) => {
                    let text = c.get(2).map_or("", |m| m.as_str()).to_string();
                    let number = c.get(1).and_then(|m| m.as_str().parse().ok()).unwrap_or(p.shots.len() + 1);
                    p.shots.push(Shot { number, start_s: shot_start(&text), text });
                }
                None if p.shots.is_empty() => p.style.push(line.to_string()),
                // A line after a shot belongs to it.
                None => {
                    if let Some(last) = p.shots.last_mut() {
                        last.text = format!("{} {line}", last.text);
                    }
                }
            },
            "overall_soundscape" => p.soundscape = format!("{} {line}", p.soundscape).trim().to_string(),
            "non_diegetic_music" => p.music = format!("{} {line}", p.music).trim().to_string(),
            _ => {}
        }
    }
    (!p.shots.is_empty()).then_some(p)
}

/// Where a shot starts: its `At MM:SS.mmm` (0 without one).
fn shot_start(text: &str) -> f32 {
    static AT: OnceLock<Option<Regex>> = OnceLock::new();
    regex(&AT, r"^At (\d{1,2}:\d{2}(?:\.\d{1,3})?)")
        .and_then(|re| re.captures(text))
        .and_then(|c| lengths::parse_timestamp(c.get(1)?.as_str()))
        .unwrap_or(0.0)
}

impl Parts {
    /// The prompt again, in the app's layout.
    pub fn render(&self) -> String {
        let shots: Vec<String> = self.shots.iter().map(|s| format!("[Shot {}] {}", s.number, s.text)).collect();
        let mut description = self.style.clone();
        description.extend(shots);
        format!(
            "subject_definitions:\n{}\n\nsummary:\n{}\n\nretention_analysis:\n{}\n\ndetailed_description:\n{}\n\n\
             overall_soundscape: {}\n\nnon_diegetic_music: {}\n",
            self.subjects.join("\n"),
            self.summary,
            self.retention.join("\n"),
            description.join("\n"),
            self.soundscape,
            if self.music.trim().is_empty() { "N/A" } else { self.music.as_str() },
        )
    }

    /// The person, their noun and picture (`<Subject 1>`, "woman", `<Picture 1>` when the lines
    /// name none).
    fn cast(&self) -> sections::Cast {
        sections::cast(&self.subjects.join("\n")).unwrap_or(sections::Cast {
            person: "<Subject 1>".to_string(),
            noun: "woman".to_string(),
            picture: "<Picture 1>".to_string(),
            place: None,
            setting: None,
        })
    }
}

/// The prompt names a reference video.
pub fn uses_video(prompt: &str) -> bool {
    prompt.contains("<Video 1>")
}

/// `text` without its sentences that name `<Video 1>` (all of them when every one does).
fn drop_video_sentences(text: &str) -> String {
    let sentences = split_sentences(text);
    let kept: Vec<&str> = sentences.iter().copied().filter(|s| !s.contains("<Video 1>")).collect();
    kept.join(" ")
}

/// Sentences of `text` (split after ". ", "! ", "? "), each with its end mark.
fn split_sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let bytes = text.as_bytes();
    for i in 0..bytes.len().saturating_sub(1) {
        if matches!(bytes[i], b'.' | b'!' | b'?') && bytes[i + 1] == b' ' {
            out.push(text[start..=i].trim());
            start = i + 1;
        }
    }
    let rest = text[start..].trim();
    if !rest.is_empty() {
        out.push(rest);
    }
    out
}

/// The summary without the video: the "someone else" sentence and "that follow the cuts, camera
/// and movement of <Video 1>" go, and so does any other sentence about the video.
fn summary_without_video(summary: &str) -> String {
    static FOLLOW: OnceLock<Option<Regex>> = OnceLock::new();
    let mut s = summary.replace(video::EXCLUDED, "");
    if let Some(re) = regex(&FOLLOW, r"\s*,?\s*(?:that|which)\s+follows?\s+[^.]*?<Video 1>") {
        s = re.replace_all(&s, "").into_owned();
    }
    let s = drop_video_sentences(&s.split_whitespace().collect::<Vec<_>>().join(" "));
    match s.trim() {
        "" | "[reference generation]" => {
            "[reference generation] The target video shows the person from the pictures.".to_string()
        }
        t if t.starts_with('[') => t.to_string(),
        t => format!("[reference generation] {t}"),
    }
}

/// The prompt without the reference video, for a render with only the pictures: the same
/// subjects, shots and cut times; the video's summary sentences and retention line go. `None`
/// for a prompt without shots.
pub fn without_video(prompt: &str) -> Option<String> {
    let mut p = parts(prompt)?;
    p.summary = summary_without_video(&p.summary);
    p.retention.retain(|l| !l.trim_start().starts_with("<Video"));
    // subject_definitions: <Video 1>'s own line goes, and a subject "in <Video 1>" is defined by
    // its words alone.
    static FROM: OnceLock<Option<Regex>> = OnceLock::new();
    static WHOSE: OnceLock<Option<Regex>> = OnceLock::new();
    p.subjects.retain(|l| !l.trim_start().starts_with("<Video"));
    // "... come from <Picture 1> and whose body movement comes from <Video 1>, with ...": the
    // clause goes whole (else "whose body movement comes" was left).
    if let Some(re) = regex(&WHOSE, r",?\s+and\s+whose\s+[^,.<]*?\s+(?:comes?|is|are)\s+(?:taken\s+)?from\s+<Video 1>")
    {
        for line in &mut p.subjects {
            *line = re.replace_all(line, "").into_owned();
        }
    }
    if let Some(re) = regex(&FROM, r"\s+(?:in|from|of)\s+<Video 1>") {
        for line in &mut p.subjects {
            *line = re.replace_all(line, "").into_owned();
        }
    }
    for shot in &mut p.shots {
        if shot.text.contains("<Video 1>") {
            shot.text = drop_video_sentences(&shot.text);
        }
    }
    Some(p.render())
}

/// About how long the move of a single take of `seconds` takes (the rest is the hold): 5 s ->
/// "about three seconds".
fn move_words(seconds: u32) -> &'static str {
    match seconds {
        0..=3 => "about two seconds",
        4 => "about two and a half seconds",
        5 => "about three seconds",
        6 => "about three and a half seconds",
        7 => "about four seconds",
        _ => "about five seconds",
    }
}

/// A shot's text as a single take: no cut time, "the camera cuts to a" -> "A", "in one
/// continuous take" in its first sentence, the person introduced by name at the first "She" or
/// "The woman", and a last sentence that the move is made once and then held.
fn single_take_shot(text: &str, seconds: u32, cast: &sections::Cast, missing: &[String]) -> String {
    static AT: OnceLock<Option<Regex>> = OnceLock::new();
    static CUTS: OnceLock<Option<Regex>> = OnceLock::new();
    static FIRST: OnceLock<Option<Regex>> = OnceLock::new();
    let mut body = text.trim().to_string();
    if let Some(re) = regex(&AT, r"^At \d{1,2}:\d{2}(?:\.\d{1,3})?,?\s*") {
        body = re.replace(&body, "").into_owned();
    }
    if let Some(re) = regex(&CUTS, r"^(?:then\s+)?the camera cuts (?:back )?to\s+") {
        body = re.replace(&body, "").into_owned();
    }
    body = upper_first(&body);
    // "..., then pulls back to a wide shot" had "the camera cuts to" as its subject.
    static MOVE: OnceLock<Option<Regex>> = OnceLock::new();
    if let Some(re) = regex(&MOVE, r"\bthen (pulls|pushes|pans|tracks|tilts|moves|zooms|cranes|arcs|orbits|dollies)\b")
    {
        body = re.replace_all(&body, "then the camera $1").into_owned();
    }
    // "in one continuous take" ends the first sentence (the framing).
    if !body.contains("continuous take") {
        if let Some(end) = body.find(". ") {
            body = format!("{}, in one continuous take{}", &body[..end], &body[end..]);
        }
    }
    // The clip names the person at its first mention.
    if !body.contains(&cast.person) {
        if let Some(re) = regex(&FIRST, r"\b(?:She|He|The woman|The man)\b") {
            let named = format!("{}, the {} from {},", cast.person, cast.noun, cast.picture);
            body = re.replace(&body, named.as_str()).into_owned();
        }
    }
    let she = match cast.noun.as_str() {
        "man" | "boy" => "He",
        _ => "She",
    };
    let her = match cast.noun.as_str() {
        "man" | "boy" => "his",
        _ => "her",
    };
    let end = if body.ends_with(['.', '!', '?']) { "" } else { "." };
    let mut text = format!(
        "{body}{end} {she} makes this movement once, at natural speed, over {}, then holds the last pose still to \
         the end of the take without starting a new movement.",
        move_words(seconds)
    );
    // The LoRA phrases the shot lacks go with the settling of the hold.
    for phrase in missing {
        if phrase.starts_with("causing") {
            text.push_str(&format!(
                " As {} comes to rest, the last movement carries through {her} body, {phrase}.",
                she.to_lowercase()
            ));
        } else if phrase.starts_with(her) {
            text.push_str(&format!(" As {her} body settles, {phrase}."));
        } else {
            text.push_str(&format!(" As {her} body settles, {her} {phrase}."));
        }
    }
    text
}

fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The summary of a single take: the "shows ..." sentence with its shots made "one continuous
/// take of N seconds".
fn summary_single_take(summary: &str, seconds: u32) -> String {
    static SHOTS: OnceLock<Option<Regex>> = OnceLock::new();
    let s = summary_without_video(summary);
    let take = format!("in one continuous take of {seconds} seconds");
    match regex(&SHOTS, r"in (?:\d+|one|two|three|four|five|six|seven|eight|nine|ten) (?:quick )?shots?\b") {
        Some(re) if re.is_match(&s) => re.replace(&s, take.as_str()).into_owned(),
        _ => {
            let s = s.trim_end().trim_end_matches('.');
            format!("{s}, {take}.")
        }
    }
}

/// One single-take prompt per shot, each `seconds` long, to render one by one and join: the
/// same subjects; the summary as one continuous take; the retention lines for `[Shot 1]` and
/// without the video; the shot's own framing and movement, made once at natural speed and then
/// held; the LoRA `triggers` the shot lacks are added to the hold (each clip is checked for all
/// of them). `None` for a prompt without shots.
pub fn single_takes(prompt: &str, seconds: u32, triggers: &[String]) -> Option<Vec<String>> {
    static APPEARS: OnceLock<Option<Regex>> = OnceLock::new();
    let p = parts(prompt)?;
    let cast = p.cast();
    let retention: Vec<String> = p
        .retention
        .iter()
        .filter(|l| !l.trim_start().starts_with("<Video"))
        .map(|l| match regex(&APPEARS, r"\(appears in [^)]*\)") {
            Some(re) => re.replace(l, "(appears in [Shot 1])").into_owned(),
            None => l.clone(),
        })
        .collect();
    let summary = summary_single_take(&p.summary, seconds);
    Some(
        p.shots
            .iter()
            .map(|shot| {
                let missing: Vec<String> =
                    triggers.iter().filter(|t| !shot.text.contains(t.as_str())).cloned().collect();
                let text = single_take_shot(&shot.text, seconds, &cast, &missing);
                Parts {
                    summary: summary.clone(),
                    retention: retention.clone(),
                    shots: vec![Shot { number: 1, start_s: 0.0, text }],
                    ..p.clone()
                }
                .render()
            })
            .collect(),
    )
}

/// What a saved prompt set holds, for its README.
#[derive(Debug, Clone, Default)]
pub struct SetFacts {
    pub title: String,
    pub pictures: Vec<String>,
    pub video: Option<String>,
    pub duration_s: u32,
    pub clip_s: u32,
    pub loras: Vec<String>,
}

/// The README of a saved prompt set: what each file is for and how to render it.
pub fn readme(facts: &SetFacts, shots: &[Shot]) -> String {
    let cuts: Vec<String> = shots.iter().map(|s| format!("{:.3}", s.start_s)).collect();
    let pictures = if facts.pictures.is_empty() { "-".to_string() } else { facts.pictures.join(", ") };
    let loras = if facts.loras.is_empty() { "none".to_string() } else { facts.loras.join(", ") };
    format!(
        "{title}\n{line}\n\nPictures:      {pictures}\nMotion video:  {video}\nShot starts:   {cuts} s\nLoRAs:         \
         {loras}\n\n\
         1 - with video.txt\n    For the motion transfer workflow: Picture 1 and the motion video, duration {d} (the video's\n    \
         shots inside it). The body motion and the cut timing come from the video - the closest match.\n\n\
         2 - without video.txt\n    For a picture-only r2v workflow, duration {d}: the same shots and cut times in words. H3\n    \
         makes the moves in order, but the cuts can land a little late.\n\n\
         3 - one clip per cut\\cut N - {c} s.txt\n    One single take per shot, duration {c} each: the move once at natural speed, then a still\n    \
         hold. Render them one by one with the same settings and join them in order with hard cuts;\n    \
         trim each clip from just before its move to the start of the hold.\n",
        title = facts.title,
        line = "=".repeat(facts.title.chars().count().max(10)),
        video = facts.video.as_deref().unwrap_or("-"),
        cuts = cuts.join(", "),
        d = facts.duration_s,
        c = facts.clip_s,
    )
}

/// The files of a prompt set (relative to its folder): "1 - with video.txt" (when the prompt
/// names a video), "2 - without video.txt", "3 - one clip per cut\cut N - S s.txt", README.txt.
pub fn set_files(prompt: &str, facts: &SetFacts, triggers: &[String]) -> Option<Vec<(String, String)>> {
    let p = parts(prompt)?;
    let mut files = Vec::new();
    if uses_video(prompt) {
        files.push(("1 - with video.txt".to_string(), prompt.trim().to_string() + "\n"));
    }
    files.push(("2 - without video.txt".to_string(), without_video(prompt)?));
    for (i, clip) in single_takes(prompt, facts.clip_s, triggers)?.into_iter().enumerate() {
        files.push((format!("3 - one clip per cut/cut {} - {} s.txt", i + 1, facts.clip_s), clip));
    }
    files.push(("README.txt".to_string(), readme(facts, &p.shots)));
    Some(files)
}

/// Write a prompt set into the new folder `dir` (Windows line endings, so Notepad shows them);
/// returns the files written. A folder that holds files already is refused.
pub fn save_set(
    dir: &std::path::Path,
    prompt: &str,
    facts: &SetFacts,
    triggers: &[String],
) -> anyhow::Result<Vec<std::path::PathBuf>> {
    use anyhow::Context;
    let files = set_files(prompt, facts, triggers).context("the prompt has no [Shot N] to make clips from")?;
    if dir.read_dir().is_ok_and(|mut d| d.next().is_some()) {
        anyhow::bail!("{} holds files already: choose a new folder", dir.display());
    }
    let mut written = Vec::new();
    for (name, text) in files {
        let path = dir.join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gen::Mode;
    use crate::lint::{self, LintContext, Severity};

    const MOTION: &str = include_str!("../tests/fixtures/good_r2v_motion_app_5shots.txt");

    fn triggers() -> Vec<String> {
        [
            "causing her breasts to jiggle side to side",
            "causing her breasts to bounce up and down",
            "breasts bounce, shake, jiggle and sway",
        ]
        .map(String::from)
        .to_vec()
    }

    fn errors(prompt: &str, duration: f32) -> Vec<String> {
        let ctx = LintContext {
            mode: Mode::R2v,
            duration_s: Some(duration),
            ref_count: Some(1),
            lora_triggers: triggers(),
            ..LintContext::default()
        };
        lint::lint(prompt, &ctx)
            .issues
            .into_iter()
            .filter(|i| i.severity == Severity::Error)
            .map(|i| format!("{}: {}", i.code, i.message))
            .collect()
    }

    #[test]
    fn a_prompt_is_read_into_its_parts_and_back() {
        let p = parts(MOTION).expect("parts");
        assert_eq!(p.shots.len(), 5);
        assert_eq!(p.shots.iter().map(|s| s.start_s).collect::<Vec<_>>(), [0.0, 3.036, 4.605, 6.373, 8.041]);
        assert!(p.style[0].starts_with("The target video is a clip"));
        assert_eq!(p.retention.len(), 2);
        assert_eq!(p.music, "N/A");
        let again = parts(&p.render()).expect("parts again");
        assert_eq!(again, p, "render and parse agree");
        assert!(parts("summary:\nno shots").is_none());
    }

    #[test]
    fn without_the_video_the_shots_stay_and_the_video_goes() {
        let text = without_video(MOTION).expect("form");
        assert!(!uses_video(&text), "{text}");
        assert!(text.contains("[reference generation] The target video shows <Subject 1>, dressed in her"), "{text}");
        assert!(!text.contains("someone else") && !text.contains("weak_reference"));
        let p = parts(&text).expect("parts");
        assert_eq!(p.shots.len(), 5);
        assert_eq!(p.shots[4].start_s, 8.041);
        assert_eq!(errors(&text, 9.0), Vec::<String>::new());
        assert!(uses_video(MOTION));

        // <Video 1>'s line in subject_definitions goes; a subject from it keeps its words.
        let cited = MOTION.replacen(
            "subject_definitions:\n<Subject 1> is the woman in <Picture 1>,",
            "subject_definitions:\n<Subject 1> is the woman in <Video 1>,",
            1,
        );
        let cited = cited.replacen(
            "\n\nsummary:",
            "\n<Video 1> is the reference for the target video's cuts, camera moves, movement and timing.\n\nsummary:",
            1,
        );
        assert!(cited.contains("<Video 1> is the reference") && cited.contains("woman in <Video 1>,"));
        let text = without_video(&cited).expect("form");
        assert!(!uses_video(&text), "{text}");
        assert!(text.contains("<Subject 1> is the woman, a 25-year-old"), "{text}");
    }

    #[test]
    fn every_cut_becomes_a_single_take_of_the_same_length() {
        let clips = single_takes(MOTION, 5, &triggers()).expect("clips");
        assert_eq!(clips.len(), 5);
        for (i, clip) in clips.iter().enumerate() {
            let p = parts(clip).expect("parts");
            assert_eq!(p.shots.len(), 1, "cut {}", i + 1);
            let shot = &p.shots[0].text;
            assert!(!shot.starts_with("At ") && !shot.contains("cuts to"), "cut {}: {shot}", i + 1);
            assert!(shot.contains("in one continuous take"), "cut {}: {shot}", i + 1);
            assert!(shot.contains("<Subject 1>, the woman from <Picture 1>"), "cut {}: {shot}", i + 1);
            assert!(shot.contains("over about three seconds, then holds the last pose still"), "{shot}");
            assert!(p.summary.contains("in one continuous take of 5 seconds"), "{}", p.summary);
            assert!(p.retention.iter().all(|l| l.contains("(appears in [Shot 1])")), "{:?}", p.retention);
            assert!(!uses_video(clip));
            assert_eq!(errors(clip, 5.0), Vec::<String>::new(), "cut {}", i + 1);
        }
        // Cut 2 starts "At 00:03.036, the camera cuts to a medium shot" -> "A medium shot", and its
        // move keeps its subject: "then the camera pulls back".
        let cut2 = &parts(&clips[1]).unwrap().shots[0].text;
        assert!(cut2.starts_with("A medium shot"), "{cut2}");
        assert!(
            cut2.contains("eye level, then the camera pulls back to a wide full-body shot, in one continuous take.")
        );
        assert!(cut2.contains("<Subject 1>, the woman from <Picture 1>, is on the outdoor paved walkway"), "{cut2}");
        assert!(single_takes(MOTION, 6, &[]).unwrap()[0].contains("over about three and a half seconds"));
    }

    #[test]
    fn the_readme_says_what_each_file_is_for() {
        let p = parts(MOTION).unwrap();
        let facts = SetFacts {
            title: "kosato white top".into(),
            pictures: vec!["her.jpg".into()],
            video: Some("dance.mp4".into()),
            duration_s: 9,
            clip_s: 5,
            loras: vec!["Slop bounce".into()],
        };
        let text = readme(&facts, &p.shots);
        assert!(text.contains("Shot starts:   0.000, 3.036, 4.605, 6.373, 8.041 s"), "{text}");
        assert!(text.contains("3 - one clip per cut\\cut N - 5 s.txt"));
        assert!(text.contains("duration 9"));

        // The set: with, without, five clips and the README, into a new folder only.
        let dir = std::env::temp_dir().join(format!("bh3-prompt-set-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let written = save_set(&dir, MOTION, &facts, &triggers()).expect("saved");
        let names: Vec<String> =
            written.iter().map(|p| p.strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/")).collect();
        assert_eq!(names[..2], ["1 - with video.txt", "2 - without video.txt"]);
        assert_eq!(names[2], "3 - one clip per cut/cut 1 - 5 s.txt");
        assert_eq!((names.len(), names[7].as_str()), (8, "README.txt"));
        assert!(std::fs::read_to_string(&written[1]).unwrap().contains("\r\nsummary:\r\n"));
        assert!(save_set(&dir, MOTION, &facts, &[]).is_err(), "not over files");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
