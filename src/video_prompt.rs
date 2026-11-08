//! The prompt of a watched video ([`crate::watch`]): the video as it is, in as much detail as the
//! Watch page wrote - every movement and camera move of each ticked shot, at its time - or with
//! the person swapped for the one in a picture (only the parts picked: face and hair, body,
//! outfit) and the place kept, taken from the same picture or from another one.
//!
//! [`request`] builds the request in the lines the r2v writer reads: the pictures (`Ref N:`), the
//! video to recreate (`Video 1: ... recreate ...`, its retention line, one `Shot N` line per shot
//! with its cut time) and the length line. The writer writes it in one request; the form without
//! the video comes from [`crate::variants::without_video`].

use serde::{Deserialize, Serialize};

use crate::lengths;
use crate::video::VideoRole;
use crate::watch::{self, SavedShot};

/// Where the place comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlaceFrom {
    /// The video's place.
    #[default]
    Video,
    /// The swap picture's place.
    SamePicture,
    /// Another picture.
    OtherPicture,
}

/// What the prompt changes, and the prompt last written (kept per video in [`watch::Saved`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Setup {
    /// Swap the person for the one in `picture`, taking only the parts ticked.
    pub swap: bool,
    pub picture: Option<std::path::PathBuf>,
    /// The picture described (Bonsai's, then the user's) and Bonsai's text.
    pub person: String,
    pub person_auto: Option<String>,
    pub face_hair: bool,
    pub body: bool,
    pub outfit: bool,
    pub place: PlaceFrom,
    pub place_picture: Option<std::path::PathBuf>,
    pub place_text: String,
    pub place_auto: Option<String>,
    /// Write it with the video as a reference (`<Video 1>`); else the prompt alone.
    pub with_video: bool,
    /// The prompt as written (with the video; [`crate::variants::without_video`] gives the other).
    pub prompt: String,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            swap: false,
            picture: None,
            person: String::new(),
            person_auto: None,
            face_hair: true,
            body: true,
            outfit: true,
            place: PlaceFrom::Video,
            place_picture: None,
            place_text: String::new(),
            place_auto: None,
            with_video: true,
            prompt: String::new(),
        }
    }
}

impl Setup {
    /// The picture to describe for the swap with its role: the person, and the place too when it
    /// comes from the same picture.
    pub fn person_role(&self) -> crate::request::RefRole {
        match self.place {
            PlaceFrom::SamePicture => crate::request::RefRole::PersonAndPlace,
            _ => crate::request::RefRole::Person,
        }
    }

    /// The place's own picture is used.
    pub fn uses_place_picture(&self) -> bool {
        self.place == PlaceFrom::OtherPicture
    }

    /// Why it cannot be written yet (`None`: it can).
    pub fn missing(&self) -> Option<&'static str> {
        if self.swap {
            if self.picture.is_none() {
                return Some("Pick the picture of the subject to swap in.");
            }
            if !(self.face_hair || self.body || self.outfit) {
                return Some("Tick what to take from the picture.");
            }
            if self.person.trim().is_empty() {
                return Some("The picture is not described yet.");
            }
        }
        if self.place == PlaceFrom::SamePicture && !self.swap {
            return Some("The place from the same picture needs the swap picture.");
        }
        if self.uses_place_picture() {
            if self.place_picture.is_none() {
                return Some("Pick the picture of the place.");
            }
            if self.place_text.trim().is_empty() {
                return Some("The place picture is not described yet.");
            }
        }
        None
    }
}

/// The ticked shots make one clip: where it starts in the video and how long it is (`None` when
/// they leave a gap - the reference video would not match).
pub fn span(shots: &[SavedShot]) -> Option<(f32, f32)> {
    let (first, last) = (shots.first()?, shots.last()?);
    let gap = shots.windows(2).any(|w| (w[1].start_s - w[0].end_s).abs() > 0.06);
    (!gap).then_some((first.start_s, last.end_s - first.start_s))
}

/// The requested length for a clip of `length` seconds: the longest whose real H3 length fits,
/// at least 3 s (a shorter clip holds its last moment).
pub fn duration(length: f32) -> u32 {
    crate::video::suggested_duration(length)
}

/// The longest H3 prompt (seconds requested).
pub const MAX_DURATION: u32 = 30;

/// A clip of `length` seconds fits in one prompt.
pub fn fits(length: f32) -> bool {
    length <= lengths::real_seconds(MAX_DURATION as f32) + 0.05
}

/// Words per shot: as much of the Watch text as a prompt can hold.
pub fn words_per_shot(shots: usize) -> usize {
    (800 / shots.max(1)).clamp(90, 220) / 10 * 10
}

/// The `name:` sections of a Watch text (`Look`, `Motion`, `Camera`, `Environment`, `Beats`),
/// each as one paragraph, in order.
pub fn sections(text: &str) -> Vec<(String, String)> {
    const NAMES: [&str; 6] = ["look", "motion", "character", "camera", "environment", "beats"];
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches(['*', '#', ' ']).replace("**", "");
        let head = trimmed.split_once(':').map(|(h, rest)| (h.trim().to_ascii_lowercase(), rest.trim().to_string()));
        match head {
            Some((h, rest)) if NAMES.contains(&h.as_str()) => out.push((h, rest)),
            _ if trimmed.is_empty() => {}
            _ => {
                if let Some((_, body)) = out.last_mut() {
                    if !body.is_empty() {
                        body.push(' ');
                    }
                    body.push_str(&trimmed);
                }
            }
        }
    }
    out
}

/// The `name` section of a Watch text (`motion` also finds `character`).
pub fn section(text: &str, name: &str) -> Option<String> {
    sections(text)
        .into_iter()
        .find(|(h, _)| h == name || (name == "motion" && h == "character"))
        .map(|(_, b)| b)
        .filter(|b| !b.is_empty())
}

/// What is taken from the picture and what is kept from the video, as words.
fn parts(setup: &Setup) -> (Vec<&'static str>, Vec<&'static str>) {
    let all =
        [(setup.face_hair, "face and hair"), (setup.body, "body shape and proportions"), (setup.outfit, "outfit")];
    let take = all.iter().filter(|(t, _)| *t).map(|(_, n)| *n).collect();
    let keep = all.iter().filter(|(t, _)| !*t).map(|(_, n)| *n).collect();
    (take, keep)
}

fn list(words: &[&str]) -> String {
    match words {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches('.').to_string()
}

/// The request for the ticked `shots` of `video_name` (in order, without gaps) with `setup`'s
/// changes. Times are the clip's: from the first shot's start.
pub fn request(shots: &[SavedShot], setup: &Setup) -> Option<String> {
    let (offset, length) = span(shots)?;
    let mut lines: Vec<String> = Vec::new();
    let mut next_ref = 1;
    let (take, keep) = parts(setup);
    let swap_all = setup.swap && keep.is_empty();
    let person_ref = setup.swap.then(|| {
        let n = next_ref;
        next_ref += 1;
        n
    });
    if let Some(n) = person_ref {
        let role = match setup.place {
            PlaceFrom::SamePicture => "person + place",
            _ => "person",
        };
        let mut line = format!("Ref {n}: {} ({role}).", one_line(&setup.person));
        line.push_str(&format!(" From Ref {n} take only the person's {}", list(&take)));
        if setup.place == PlaceFrom::SamePicture {
            line.push_str(" and the place");
        }
        line.push('.');
        if !keep.is_empty() {
            let verb = if keep.len() == 1 { "stays" } else { "stay" };
            line.push_str(&format!(" The person's {} {verb} as in Video 1.", list(&keep)));
        }
        lines.push(line);
    }
    let place_ref = setup.uses_place_picture().then(|| {
        let n = next_ref;
        next_ref += 1;
        n
    });
    if let Some(n) = place_ref {
        lines.push(format!("Ref {n}: {} (place). Use the place from Ref {n}.", one_line(&setup.place_text)));
    }
    let _ = next_ref;
    // The person of the video (the first Look the shots give).
    let look = shots.iter().find_map(|s| section(&s.text, "look")).map(|l| one_line(&l)).unwrap_or_default();
    let place_from_video = setup.place == PlaceFrom::Video;
    let mut video =
        String::from("Video 1: the video to recreate shot for shot - the same cuts, camera moves, movement and timing");
    video.push_str(if place_from_video { ", and the same place" } else { "" });
    video.push('.');
    match person_ref {
        None if !look.is_empty() => video.push_str(&format!(" The person, as in Video 1: {look}.")),
        None => {}
        Some(n) if swap_all => video.push_str(&format!(
            " The person in Video 1 is replaced by the person from Ref {n}: describe only Ref {n}'s person and never \
             the look, hair or clothes of the person in Video 1; where a shot line names them, use Ref {n}'s instead."
        )),
        Some(n) => {
            video.push_str(&format!(
                " The person is the one from Ref {n} with the {} of the person in Video 1",
                list(&keep)
            ));
            if !look.is_empty() {
                video.push_str(&format!(" (the person in Video 1: {look})"));
            }
            video.push_str(&format!(
                ". Where a shot line names the {} of the person in Video 1, use Ref {n}'s instead.",
                list(&take)
            ));
        }
    }
    if !place_from_video {
        let from = place_ref.or(person_ref).unwrap_or(1);
        video.push_str(&format!(
            " The place comes from Ref {from}, never from Video 1: leave out any ground, grass, water or sky a shot \
             line names."
        ));
    }
    lines.push(video);
    lines.push(format!("Write in retention_analysis: \"{}\"", VideoRole::Recreate.retention_line()));
    let words = words_per_shot(shots.len());
    lines.push(format!(
        "Video 1 shots (one [Shot N] for each, opening at its cut time; about {words} words per shot, with every \
         movement, its direction, size and speed, and every camera move the shot line gives, at its times):"
    ));
    for (i, shot) in shots.iter().enumerate() {
        let head = match i {
            0 => "Shot 1".to_string(),
            _ => format!("Shot {} (cut at {})", i + 1, lengths::shot_timestamp(shot.start_s - offset)),
        };
        let mut parts: Vec<String> = Vec::new();
        for (name, label) in [("camera", "Camera"), ("motion", "Motion")] {
            if let Some(body) = section(&shot.text, name) {
                parts.push(format!("{label}: {}", one_line(&watch::shift_times(&body, -offset))));
            }
        }
        if place_from_video {
            if let Some(body) = section(&shot.text, "environment") {
                parts.push(format!("Place: {}", one_line(&watch::shift_times(&body, -offset))));
            }
        }
        if parts.is_empty() {
            // No Camera or Motion: the shot's other sections, still without the video's look (and
            // its place when the place is not the video's); a text without sections as it is.
            let rest: Vec<String> = sections(&shot.text)
                .into_iter()
                .filter(|(h, b)| !b.is_empty() && h != "look" && (place_from_video || h != "environment"))
                .map(|(_, b)| b)
                .collect();
            let text = if sections(&shot.text).is_empty() { shot.text.clone() } else { rest.join(" ") };
            if !text.trim().is_empty() {
                parts.push(one_line(&watch::shift_times(&text, -offset)));
            }
        }
        lines.push(format!("{head}: {}.", parts.join(". ")));
    }
    let d = duration(length);
    let take = match shots.len() {
        1 => "one take as in Video 1".to_string(),
        2 => "1 cut as in Video 1".to_string(),
        n => format!("{} cuts as in Video 1", n - 1),
    };
    let hold = match lengths::real_seconds(d as f32) > length + 0.05 {
        true => format!(" The video's part lasts {length:.2} s: the last moment holds to the end."),
        false => String::new(),
    };
    lines.push(format!(
        "{d} s (real length {} s), {take}. Style: natural live-action look, true to Video 1's light and colours.{hold}",
        lengths::format_real(d as f32)
    ));
    Some(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOT2: &str =
        "Look: Subject 1 is a young woman with two high pigtails and a pink bikini.\n\nMotion: From 3.04 \
                         to 3.34 s she stands with her hands behind her head.\nShe steps forward at 3.40 s.\n\nCamera: \
                         The camera pulls back from 3.04 s to 4.57 s.\n\nEnvironment: A lake behind her.\n\nBeats:\n\
                         3.04-3.34 s: stands";

    fn shots() -> Vec<SavedShot> {
        vec![
            SavedShot { shot: 2, start_s: 3.04, end_s: 4.61, text: SHOT2.into() },
            SavedShot { shot: 3, start_s: 4.61, end_s: 8.0, text: "Motion: she turns at 5.00 s.".into() },
        ]
    }

    #[test]
    fn a_watch_text_splits_into_its_sections() {
        let s = sections(SHOT2);
        assert_eq!(
            s.iter().map(|(h, _)| h.as_str()).collect::<Vec<_>>(),
            ["look", "motion", "camera", "environment", "beats"]
        );
        assert_eq!(
            section(SHOT2, "motion").as_deref(),
            Some("From 3.04 to 3.34 s she stands with her hands behind her head. She steps forward at 3.40 s.")
        );
        assert_eq!(section("Character: sways", "motion").as_deref(), Some("sways"));
        assert_eq!(section(SHOT2, "beats").as_deref(), Some("3.04-3.34 s: stands"));
    }

    #[test]
    fn the_video_as_it_is() {
        let text = request(&shots(), &Setup::default()).unwrap();
        assert!(!text.contains("Ref 1"), "{text}");
        assert!(
            text.starts_with(
                "Video 1: the video to recreate shot for shot - the same cuts, camera moves, \
                                  movement and timing, and the same place. The person, as in Video 1: Subject 1 is a \
                                  young woman"
            ),
            "{text}"
        );
        assert!(
            text.contains("Shot 1: Camera: The camera pulls back from 0.00 s to 1.53 s. Motion: From 0.00 to 0.30 s")
        );
        assert!(text.contains("Place: A lake behind her."));
        assert!(text.contains("Shot 2 (cut at 00:01.570): Motion: she turns at 1.96 s."), "{text}");
        assert!(text.contains("about 220 words per shot"));
        assert!(
            text.ends_with(
                "4 s (real length 4.46 s), 1 cut as in Video 1. Style: natural live-action look, true to \
                                Video 1's light and colours."
            ),
            "{text}"
        );
        // The writer reads it as a video to recreate with its cuts.
        let facts = crate::video::facts_from_request(&text).unwrap();
        assert_eq!(facts.role, VideoRole::Recreate);
        assert_eq!(facts.shot_starts.len(), 2);
    }

    #[test]
    fn a_swap_takes_only_the_parts_ticked() {
        let setup = Setup {
            swap: true,
            picture: Some("her.jpg".into()),
            person: "A woman with a red bob in a green dress.".into(),
            outfit: false,
            ..Setup::default()
        };
        let text = request(&shots(), &setup).unwrap();
        assert!(text.starts_with("Ref 1: A woman with a red bob in a green dress (person). From Ref 1 take only the \
                                  person's face and hair and body shape and proportions. The person's outfit stays as in \
                                  Video 1."), "{text}");
        assert!(text.contains(
            "The person is the one from Ref 1 with the outfit of the person in Video 1 (the person in \
                               Video 1: Subject 1 is a young woman"
        ));
        assert!(text.contains("Place: A lake"), "the place stays the video's");

        // Everything and the place from the same picture.
        let all = Setup { outfit: true, place: PlaceFrom::SamePicture, ..setup.clone() };
        let text = request(&shots(), &all).unwrap();
        assert!(
            text.contains(
                "(person + place). From Ref 1 take only the person's face and hair, body shape and \
                               proportions and outfit and the place."
            ),
            "{text}"
        );
        assert!(text.contains("is replaced by the person from Ref 1") && !text.contains("Subject 1 is a young woman"));
        assert!(text.contains("The place comes from Ref 1, never from Video 1") && !text.contains("Place: A lake"));

        // The place from another picture.
        let other = Setup {
            place: PlaceFrom::OtherPicture,
            place_picture: Some("p.jpg".into()),
            place_text: "A beach at dusk.".into(),
            ..all
        };
        let text = request(&shots(), &other).unwrap();
        assert!(text.contains("Ref 2: A beach at dusk (place). Use the place from Ref 2."));
        assert!(text.contains("The place comes from Ref 2"));
        assert_eq!(other.missing(), None);
        assert_eq!(
            Setup { place_text: String::new(), ..other }.missing(),
            Some("The place picture is not described yet.")
        );
    }

    #[test]
    fn a_short_part_holds_its_last_moment() {
        let one = &shots()[..1];
        let text = request(one, &Setup::default()).unwrap();
        assert!(text.contains("3 s (real length 3.04 s), one take as in Video 1."));
        assert!(text.contains("The video's part lasts 1.57 s: the last moment holds to the end."));
        assert!(span(&[shots()[0].clone(), SavedShot { start_s: 9.0, end_s: 10.0, ..shots()[1].clone() }]).is_none());
        assert!(fits(30.6) && !fits(31.0), "30 s is really 30.67 s");
    }

    #[test]
    fn a_shot_without_camera_or_motion_leaves_out_the_swapped_look_and_place() {
        let text = "Look: a woman in a red coat.\n\nBeats: 0.00-1.00 s: waves.\n\nEnvironment: a lake.";
        let one = [SavedShot { shot: 1, start_s: 0.0, end_s: 3.5, text: text.into() }];
        let setup = Setup {
            swap: true,
            picture: Some("p.jpg".into()),
            person: "A man in a blue suit.".into(),
            place: PlaceFrom::SamePicture,
            ..Setup::default()
        };
        let out = request(&one, &setup).unwrap();
        let shot = out.lines().find(|l| l.starts_with("Shot 1:")).unwrap();
        assert_eq!(shot, "Shot 1: 0.00-1.00 s: waves.");
        let plain = [SavedShot { text: "She waves at 1.00 s.".into(), ..one[0].clone() }];
        assert!(request(&plain, &Setup::default()).unwrap().contains("Shot 1: She waves at 1.00 s."));
    }
}
