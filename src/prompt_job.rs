//! The Prompt page's jobs: a prompt for H3 from what the Watch page saw in a video.
//!
//! - [`Job`]: what the prompt is for. **Move her like the video** (the motion of the video's woman
//!   done by the woman of a picture, in her own look, clothes and place) is the first one built.
//! - [`shots_of`]: the watched shots ([`watch::Saved::shots`]), each with the Motion and Camera of
//!   its Watch text ([`movement_of`]; the video woman's Look and the place are left out).
//! - The plan: one request per shot ([`adapt_messages`]) rewrites the shot's movement for her -
//!   every movement, time and camera move kept, the other woman's looks, clothes and place left
//!   out, what the movement does to the clothes said of her clothes. The notes are editable.
//! - [`r2v_spec`]: her picture (person and place) and the video as a motion reference whose shot
//!   lines are the notes; written section by section like the Motion page, its forms without the
//!   video and one clip per cut come from [`crate::variants`]. [`f2v_spec`]: her picture as the
//!   first frame and the notes, shot by shot, as the action (f2v takes no video).
//! - [`Draft`]: the page's inputs and results, kept between starts.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::gen::{ChatMessage, GenParams, Mode, ThinkingMode};
use crate::request::{RefImage, RefRole, RequestSpec};
use crate::video::{RefVideo, VideoRole, VideoShot};
use crate::watch::{self, Saved};

/// What the prompt is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    /// The video's motion, done by the woman of a picture.
    #[default]
    Move,
    /// The video's woman with parts of the look of a picture's woman.
    Swap,
    /// The video again, as it is.
    Remake,
    /// The woman of a picture doing what the user says.
    Own,
}

impl Job {
    pub fn all() -> [Job; 4] {
        [Job::Move, Job::Swap, Job::Remake, Job::Own]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Job::Move => "Move her like the video",
            Job::Swap => "Give the video's woman her look",
            Job::Remake => "Remake the video",
            Job::Own => "Her, doing what I say",
        }
    }

    /// What it takes.
    pub fn needs(&self) -> &'static str {
        match self {
            Job::Move | Job::Swap => "a watched video + her picture",
            Job::Remake => "a watched video",
            Job::Own => "her picture + your words",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Job::Move => {
                "The woman of your picture does everything the video's woman does, shot by shot, with the \
                          video's camera - in her own look, clothes and place."
            }
            Job::Swap => {
                "The video's woman, place and motion stay; the parts you pick (face, hair, body, outfit) \
                          come from your picture."
            }
            Job::Remake => "The video as it is: the same woman, place, motion and camera.",
            Job::Own => "Your picture and a few words of what she does; Bonsai works it out.",
        }
    }

    /// Built so far.
    pub fn ready(&self) -> bool {
        matches!(self, Job::Move)
    }
}

/// Which prompt to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// r2v with the video as the motion reference (`<Video 1>`); also gives the prompt without the
    /// video and one clip per cut.
    #[default]
    R2vVideo,
    /// r2v with the pictures only: the motion in words.
    R2vPictures,
    /// f2v: her picture is the first frame, the motion in words.
    F2v,
}

impl Form {
    pub fn all() -> [Form; 3] {
        [Form::R2vVideo, Form::R2vPictures, Form::F2v]
    }

    pub fn label(&self) -> &'static str {
        match self {
            Form::R2vVideo => "r2v with the video",
            Form::R2vPictures => "r2v without the video",
            Form::F2v => "f2v - her picture as the first frame",
        }
    }

    pub fn hint(&self) -> &'static str {
        match self {
            Form::R2vVideo => "Render with the motion transfer workflow: her picture and the video. Best timing.",
            Form::R2vPictures => "Render with her picture only: the moves are in words.",
            Form::F2v => "The clip starts on her picture as it is; the moves are in words (f2v takes no video).",
        }
    }

    /// Written by the r2v writer (the forms without the video come from its prompt).
    pub fn r2v(&self) -> bool {
        !matches!(self, Form::F2v)
    }
}

/// One watched shot and her note of it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    /// The shot of the video (from 1) and its times (the video's).
    pub shot: usize,
    pub start_s: f32,
    pub end_s: f32,
    /// The Motion and Camera of its Watch text.
    pub watched: String,
    /// What she does in it (Bonsai's, then the user's).
    pub note: String,
    /// Bonsai's note; while `note` still is it, a new plan may replace it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_note: Option<String>,
}

impl Shot {
    /// The note is empty or still Bonsai's.
    pub fn may_replan(&self) -> bool {
        let text = self.note.trim();
        text.is_empty() || self.auto_note.as_deref().is_some_and(|a| a.trim() == text)
    }
}

/// The watched shots of a video, in order.
pub fn shots_of(saved: &Saved) -> Vec<Shot> {
    let mut shots: Vec<Shot> = saved
        .shots
        .iter()
        .map(|s| Shot {
            shot: s.shot,
            start_s: s.start_s,
            end_s: s.end_s,
            watched: movement_of(&s.text),
            ..Shot::default()
        })
        .collect();
    shots.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
    shots
}

/// The Motion (or Character) and Camera sections of a Watch text, each as a paragraph; the whole
/// text when it has neither.
pub fn movement_of(text: &str) -> String {
    const KEEP: [&str; 3] = ["motion", "character", "camera"];
    const ALL: [&str; 6] = ["look", "motion", "character", "camera", "environment", "beats"];
    let mut out: Vec<String> = Vec::new();
    let mut keep = false;
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches(['*', '#', ' ']);
        let head = trimmed.split_once(':').map(|(h, _)| h.trim().trim_matches('*').to_ascii_lowercase());
        if let Some(h) = head.filter(|h| ALL.contains(&h.as_str())) {
            keep = KEEP.contains(&h.as_str());
            if keep {
                out.push(trimmed.replace("**", ""));
            }
            continue;
        }
        if keep && !trimmed.is_empty() {
            match out.last_mut() {
                Some(last) => {
                    last.push(' ');
                    last.push_str(trimmed);
                }
                None => out.push(trimmed.to_string()),
            }
        }
    }
    match out.is_empty() {
        true => text.trim().to_string(),
        false => out.join("\n"),
    }
}

/// Where the clip starts in the video (the first shot's start) and how long it is; `None` when
/// the shots leave a gap (the motion video would not match).
pub fn span(shots: &[Shot]) -> Option<(f32, f32)> {
    let first = shots.first()?;
    let last = shots.last()?;
    let gap = shots.windows(2).any(|w| (w[1].start_s - w[0].end_s).abs() > 0.06);
    (!gap).then_some((first.start_s, last.end_s - first.start_s))
}

/// The rules of a shot's note.
pub const ADAPT_SYSTEM: &str = "You rewrite one shot of a video for another woman, for someone who writes prompts \
for a video model. She does exactly what the woman in the video does - every movement, in the same order, at the \
same times, with the same camera - in her own look, her own clothes and her own place. You never add a movement \
and never leave one out.";

/// The request for the note of `shot` (`of` shots): her description, the shot's watched motion
/// with its times moved by `-offset` (the clip starts at the first shot), and the form to answer in.
pub fn adapt_messages(her: &str, shot: &Shot, index: usize, of: usize, offset: f32) -> Vec<ChatMessage> {
    let (a, b) = (shot.start_s - offset, shot.end_s - offset);
    let watched = watch::shift_times(&shot.watched, -offset);
    let text = format!(
        "The woman (from her picture): {}\n\nShot {} of {of} of the clip, {a:.2} to {b:.2} s. What the woman in the \
         video does in it and what the camera does, watched from the video:\n{}\n\nWrite this shot for the woman \
         above, in exactly this form:\n\n\
         Camera: one sentence - the framing at the start and at the end and every camera move, with its times.\n\
         Motion: one paragraph of everything she does, in order with times: each body part (head, arms, hands, \
         hips, legs, feet) - which way, how far, how fast - every weight shift, step, turn and leg crossing, and \
         what each movement does to her body, her hair and her own clothes.\n\n\
         Keep every movement, camera move and time of the text. Leave out the video woman's face, hair, body shape \
         and clothes, and the place: never name the ground, water, sky or anything around her. Where the text says \
         what a movement does to the video woman's clothes or hair, say it of the woman's own clothes and hair, as \
         they would move. Name body parts plainly. Times in seconds with two decimals, from {a:.2} to {b:.2} s. Plain \
         text, no markdown, nothing before \"Camera:\".",
        her.trim(),
        index + 1,
        watched.trim()
    );
    vec![ChatMessage::system(ADAPT_SYSTEM), ChatMessage::user(text)]
}

/// Sampling of a note: thinking off, a little warmth for smooth sentences.
pub fn adapt_params() -> GenParams {
    GenParams { thinking: ThinkingMode::Off, temperature: 0.3, max_tokens: 1200, ..GenParams::default() }
}

/// A note from Bonsai's answer: from its `Camera:` line on, without markdown.
pub fn clean_note(answer: &str) -> String {
    let text = crate::writer::after_think(answer).replace("**", "");
    let start = text.find("Camera:").or_else(|| text.find("Motion:")).unwrap_or(0);
    text[start..].trim().to_string()
}

/// A note on one line (a request's shot line is one line).
fn one_line(note: &str) -> String {
    note.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Her picture as the request's first reference: the person and her place.
fn her_ref(her: &str, image: Option<&Path>, role: RefRole) -> RefImage {
    RefImage {
        role,
        description: her.trim().to_string(),
        image_path: image.map(Path::to_path_buf),
        ..RefImage::default()
    }
}

/// The r2v request: her picture (person and place) and `video` as the motion reference whose shots
/// are the notes (times from the first shot); the length the clip allows.
pub fn r2v_spec(video: &Path, her: &str, image: Option<&Path>, shots: &[Shot]) -> Option<RequestSpec> {
    let (offset, length) = span(shots)?;
    let video = RefVideo {
        role: VideoRole::Motion,
        path: Some(video.to_path_buf()),
        length_s: Some(length),
        shots: shots
            .iter()
            .map(|s| VideoShot { start_s: s.start_s - offset, description: one_line(&s.note), auto_description: None })
            .collect(),
        ..RefVideo::default()
    };
    Some(RequestSpec {
        mode: Mode::R2v,
        refs: vec![her_ref(her, image, RefRole::PersonAndPlace)],
        duration_s: crate::video::suggested_duration(length),
        cuts: shots.len().saturating_sub(1) as u32,
        video: Some(video),
        ..RequestSpec::default()
    })
}

/// The f2v request: her picture as the first frame and the notes, shot by shot with their times,
/// as the action.
pub fn f2v_spec(her: &str, image: Option<&Path>, shots: &[Shot]) -> Option<RequestSpec> {
    let (offset, length) = span(shots)?;
    let action = shots
        .iter()
        .enumerate()
        .map(|(i, s)| {
            format!("Shot {} ({:.2} to {:.2} s): {}", i + 1, s.start_s - offset, s.end_s - offset, one_line(&s.note))
        })
        .collect::<Vec<_>>()
        .join(" ");
    Some(RequestSpec {
        mode: Mode::F2v,
        refs: vec![her_ref(her, image, RefRole::FirstFrame)],
        duration_s: crate::video::suggested_duration(length),
        cuts: shots.len().saturating_sub(1) as u32,
        action,
        ..RequestSpec::default()
    })
}

/// Why the shots cannot make a clip (`None`: they can).
pub fn too_short(shots: &[Shot]) -> Option<String> {
    let (_, length) = span(shots)?;
    let least = crate::lengths::real_seconds(3.0);
    (length < least).then(|| {
        format!("The watched shots last {length:.2} s; H3's shortest clip is {least:.2} s. Watch more of the video.")
    })
}

/// The page's inputs and results, kept between starts (`prompt_draft.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub job: Option<Job>,
    pub form: Form,
    pub video: Option<PathBuf>,
    pub image: Option<PathBuf>,
    /// Her description (Bonsai's, then the user's) and Bonsai's.
    pub her: String,
    pub her_auto: Option<String>,
    pub shots: Vec<Shot>,
    /// The prompt written and the form it was written as.
    pub prompt: String,
    pub prompt_form: Option<Form>,
}

impl Draft {
    pub fn path() -> PathBuf {
        crate::config::config_dir().join("prompt_draft.json")
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, serde_json::to_string_pretty(self)?)?;
        Ok(())
    }

    /// Her description is empty or still Bonsai's.
    pub fn her_may_auto(&self) -> bool {
        let text = self.her.trim();
        text.is_empty() || self.her_auto.as_deref().is_some_and(|a| a.trim() == text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WATCHED: &str = "Look: Subject 1 is a young woman with high pigtails.\n\nMotion: From 3.04 to 3.34 s she \
                           stands with her hands behind her head.\nShe steps forward at 3.40 s.\n\nCamera: The camera \
                           pulls back from 3.04 s to 4.57 s.\n\nEnvironment: A lake.\n\nBeats:\n3.04-3.34 s: stands";

    fn shot(n: usize, a: f32, b: f32) -> Shot {
        Shot {
            shot: n,
            start_s: a,
            end_s: b,
            watched: "Motion: x".into(),
            note: format!("Camera: c{n}.\nMotion: m{n}."),
            ..Shot::default()
        }
    }

    #[test]
    fn the_movement_leaves_the_look_and_the_place_out() {
        let m = movement_of(WATCHED);
        assert_eq!(
            m,
            "Motion: From 3.04 to 3.34 s she stands with her hands behind her head. She steps forward at 3.40 s.\n\
             Camera: The camera pulls back from 3.04 s to 4.57 s."
        );
        assert_eq!(movement_of("She sways."), "She sways.");
        let saved = Saved {
            shots: vec![
                watch::SavedShot { shot: 3, start_s: 4.61, end_s: 6.0, text: "Motion: b".into() },
                watch::SavedShot { shot: 2, start_s: 3.04, end_s: 4.61, text: WATCHED.into() },
            ],
            ..Saved::default()
        };
        let shots = shots_of(&saved);
        assert_eq!((shots[0].shot, shots[1].shot), (2, 3), "in time order");
        assert!(shots[0].watched.starts_with("Motion: From 3.04"));
    }

    #[test]
    fn a_note_is_asked_with_the_clips_times() {
        let mut s = shot(2, 3.04, 4.61);
        s.watched = movement_of(WATCHED);
        let m = adapt_messages("A woman in a red dress in a garden.", &s, 0, 2, 3.04);
        let ask = &m[1].content;
        assert!(ask.starts_with("The woman (from her picture): A woman in a red dress in a garden."));
        assert!(ask.contains("Shot 1 of 2 of the clip, 0.00 to 1.57 s."));
        assert!(ask.contains("Motion: From 0.00 to 0.30 s she stands") && ask.contains("from 0.00 s to 1.53 s"));
        assert!(ask.contains("never name the ground"));
        assert_eq!(clean_note("Sure!\n**Camera:** holds.\nMotion: sways."), "Camera: holds.\nMotion: sways.");
    }

    #[test]
    fn the_requests_carry_her_picture_the_video_and_the_notes() {
        let shots = vec![shot(1, 0.0, 3.04), shot(2, 3.04, 4.61), shot(3, 4.61, 11.75)];
        let spec = r2v_spec(Path::new("v.mp4"), "Her.", Some(Path::new("her.jpg")), &shots).unwrap();
        assert_eq!((spec.mode, spec.duration_s, spec.cuts), (Mode::R2v, 11, 2));
        assert_eq!(spec.refs[0].role, RefRole::PersonAndPlace);
        let text = spec.build_text();
        assert!(text.contains("Video 1: motion reference"), "{text}");
        assert!(text.contains("Shot 2 (cut at 00:03.040): Camera: c2. Motion: m2."), "{text}");

        // The clip starts at the first watched shot.
        let later = vec![shot(2, 3.04, 4.61), shot(3, 4.61, 8.0)];
        let spec = r2v_spec(Path::new("v.mp4"), "Her.", None, &later).unwrap();
        assert_eq!(spec.video.as_ref().unwrap().shots[1].start_s, 4.61 - 3.04);
        assert_eq!(spec.duration_s, 4);

        let f2v = f2v_spec("Her.", None, &later).unwrap();
        assert_eq!((f2v.mode, f2v.refs[0].role, f2v.cuts), (Mode::F2v, RefRole::FirstFrame, 1));
        assert!(f2v.action.starts_with("Shot 1 (0.00 to 1.57 s): Camera: c2. Motion: m2. Shot 2 (1.57 to 4.96 s)"));

        // A gap between the shots: no clip.
        assert!(span(&[shot(1, 0.0, 3.0), shot(3, 5.0, 8.0)]).is_none());
        assert!(too_short(&[shot(2, 3.04, 4.61)]).is_some());
        assert!(too_short(&later).is_none());
    }
}
