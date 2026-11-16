//! The Write page's state and its automatic settings, without the UI: the pictures and how
//! their roles are guessed ([`guess_roles`]), the cuts read from what happens ([`auto_cuts`]),
//! the request built from the page ([`request_spec`]), the one automatic fix ([`auto_fix`]), a
//! History entry opened here ([`page_of_entry`]) and `write.json` ([`read_page`],
//! [`write_page`]).

use std::path::{Path, PathBuf};

use bh3::describe::Look;
use bh3::gen::Mode;
use bh3::history::HistoryEntry;
use bh3::lengths;
use bh3::lint::{self, LintContext, LintReport};
use bh3::request::{CameraPreset, RefImage, RefRole, RequestSpec, StylePreset, MAX_R2V_REFS};
use bh3::writer;
use serde::{Deserialize, Serialize};

use crate::gui::prompt_common::{self as common, SentRequest};

/// The page in the config folder (see [`Page`]).
pub(super) const STATE_FILE: &str = "write.json";

/// The lengths offered (seconds asked for; H3 renders a little more).
pub(super) const LENGTHS: [u32; 3] = [6, 10, 15];

/// The roles offered on a picture's chip, with their short names.
pub(super) const ROLES: [(RefRole, &str); 8] = [
    (RefRole::PersonAndPlace, "Person + place"),
    (RefRole::Person, "Person"),
    (RefRole::SamePerson, "Same person"),
    (RefRole::Place, "Place"),
    (RefRole::Outfit, "Outfit"),
    (RefRole::Face, "Face"),
    (RefRole::Prop, "Prop"),
    (RefRole::Style, "Style"),
];

/// One picture of the request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Picture {
    pub(super) path: PathBuf,
    pub(super) role: RefRole,
    /// The user picked the role: it is kept when pictures come or go (else it is guessed again).
    pub(super) role_by_hand: bool,
    /// Bonsai's description of the picture, for the role `described_as`.
    pub(super) description: String,
    pub(super) described_as: Option<RefRole>,
}

impl Picture {
    pub(super) fn new(path: PathBuf) -> Self {
        Self { path, ..Self::default() }
    }

    /// It has a description for its role.
    pub(super) fn described(&self) -> bool {
        !self.description.trim().is_empty() && self.described_as == Some(self.role)
    }
}

/// The prompt on the page and what it came from.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Written {
    pub(super) prompt: String,
    pub(super) lint: Option<LintReport>,
    /// What the prompt is checked against.
    pub(super) ctx: Option<LintContext>,
    pub(super) history_id: Option<String>,
    /// The request it was written from (Fix sends it along with its fixes).
    pub(super) sent: Option<SentRequest>,
    /// e.g. that the check's errors were fixed once by themselves.
    pub(super) note: String,
}

/// What the page keeps in `write.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Page {
    pub(super) pictures: Vec<Picture>,
    pub(super) action: String,
    pub(super) duration_s: u32,
    pub(super) written: Written,
}

impl Default for Page {
    fn default() -> Self {
        Self { pictures: Vec::new(), action: String::new(), duration_s: LENGTHS[0], written: Written::default() }
    }
}

/// The role of picture `index` of `count` when the user has not picked one: the only picture
/// gives the person and the place; else the first the person, the second the place, the others
/// more photos of the same person.
pub(super) fn guess_role(index: usize, count: usize) -> RefRole {
    match index {
        0 if count == 1 => RefRole::PersonAndPlace,
        0 => RefRole::Person,
        1 => RefRole::Place,
        _ => RefRole::SamePerson,
    }
}

/// Guess again the roles the user has not picked by hand.
pub(super) fn guess_roles(pictures: &mut [Picture]) {
    let count = pictures.len();
    for (i, p) in pictures.iter_mut().enumerate().filter(|(_, p)| !p.role_by_hand) {
        p.role = guess_role(i, count);
    }
}

/// The cuts of a clip from what happens: none when the text asks for one take, else one fewer
/// than its steps (split at `;`, "then" and sentence ends), at most what the length suits.
pub(super) fn auto_cuts(action: &str, duration_s: u32) -> u32 {
    let lower = action.to_lowercase();
    let one_take = ["one take", "single take", "one continuous", "continuous", "single shot", "no cuts", "no cut"];
    if one_take.iter().any(|w| lower.contains(w)) {
        return 0;
    }
    let steps = lower
        .split(';')
        .flat_map(|part| part.split(" then "))
        .flat_map(split_sentences)
        .filter(|s| s.chars().any(char::is_alphanumeric))
        .count();
    (steps.saturating_sub(1) as u32).min(lengths::suggested_max_cuts(duration_s as f32))
}

/// Sentences of `text`: split after `.`, `!` or `?` followed by a space or the end (so `2.5 m`
/// stays one).
pub(super) fn split_sentences(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    for (k, &(i, c)) in chars.iter().enumerate() {
        let next_is_space = chars.get(k + 1).is_none_or(|(_, n)| n.is_whitespace());
        if matches!(c, '.' | '!' | '?') && next_is_space {
            out.push(&text[start..i]);
            start = i + c.len_utf8();
        }
    }
    out.push(&text[start..]);
    out
}

/// One of [`LENGTHS`] for a length from elsewhere: the first that is as long, else the longest.
pub(super) fn snap_length(seconds: u32) -> u32 {
    LENGTHS.iter().copied().find(|l| *l >= seconds).unwrap_or(LENGTHS[LENGTHS.len() - 1])
}

/// The request of the page: r2v, the pictures with their descriptions, the cuts from the text,
/// the natural look, the camera left to Bonsai, no first-frame pin.
pub(super) fn request_spec(page: &Page) -> RequestSpec {
    let refs = page
        .pictures
        .iter()
        .take(MAX_R2V_REFS)
        .map(|p| {
            let description = if p.described() { p.description.trim().to_string() } else { String::new() };
            RefImage {
                role: p.role,
                auto_description: (!description.is_empty()).then(|| description.clone()),
                description,
                image_path: Some(p.path.clone()),
                send_image: false,
                describe_look: Look::default(),
            }
        })
        .collect();
    RequestSpec {
        mode: Mode::R2v,
        refs,
        duration_s: page.duration_s,
        cuts: auto_cuts(&page.action, page.duration_s),
        action: page.action.trim().to_string(),
        style: StylePreset::Natural,
        camera: CameraPreset::Auto,
        first_frame_pinned: false,
        ..RequestSpec::default()
    }
}

/// What the page still needs before it can write (`None`: nothing).
pub(super) fn page_missing(page: &Page) -> Option<&'static str> {
    (page.action.trim().is_empty() && page.pictures.is_empty())
        .then_some("Add a picture or say what happens, then write the prompt")
}

/// The pictures with no description for their role, once per picture and role.
pub(super) fn undescribed(pictures: &[Picture]) -> Vec<(PathBuf, RefRole)> {
    let mut out: Vec<(PathBuf, RefRole)> = Vec::new();
    for p in pictures.iter().take(MAX_R2V_REFS).filter(|p| !p.described()) {
        if !out.iter().any(|(path, role)| *path == p.path && *role == p.role) {
            out.push((p.path.clone(), p.role));
        }
    }
    out
}

/// Put Bonsai's description of `path` for `role` under the pictures with that file and role.
pub(super) fn take_description(pictures: &mut [Picture], path: &Path, role: RefRole, text: &str) {
    for p in pictures.iter_mut().filter(|p| p.path == path && p.role == role) {
        p.description = text.trim().to_string();
        p.described_as = Some(role);
    }
}

/// The fix sent after a written prompt: the check's errors and warnings, only when it found
/// errors, and never after the fix itself (one automatic fix per prompt).
pub(super) fn auto_fix(report: &LintReport, after_fix: bool) -> Option<String> {
    if after_fix || report.errors() == 0 {
        return None;
    }
    writer::fix_from_report(report)
}

/// Add pictures at the end (a file already in the list is not added twice), at most
/// [`MAX_R2V_REFS`]. Returns how many were left out for want of room.
pub(super) fn add_pictures(pictures: &mut Vec<Picture>, paths: Vec<PathBuf>) -> usize {
    let mut left_out = 0;
    for path in paths {
        if pictures.iter().any(|p| p.path == path) {
            continue;
        }
        if pictures.len() >= MAX_R2V_REFS {
            left_out += 1;
            continue;
        }
        pictures.push(Picture::new(path));
    }
    guess_roles(pictures);
    left_out
}

/// The page of a History entry: its pictures (with their roles and descriptions), action and
/// length from its form when it has one, and its prompt. A role that is not the one this page
/// would guess counts as picked by hand, so it is kept.
pub(super) fn page_of_entry(entry: &HistoryEntry) -> Page {
    let spec = entry.spec.as_ref();
    let mut pictures: Vec<Picture> = spec
        .map(|s| {
            s.refs
                .iter()
                .filter_map(|r| {
                    let path = r.image_path.clone()?;
                    // A frame role needs the first-frame pin, which this page has not: it is guessed.
                    let keep = r.role.allowed_in(Mode::R2v) && r.role != RefRole::FirstFrame;
                    let description = if keep { r.description.trim().to_string() } else { String::new() };
                    let described_as = (!description.is_empty()).then_some(r.role);
                    Some(Picture { path, role: r.role, role_by_hand: keep, description, described_as })
                })
                .take(MAX_R2V_REFS)
                .collect()
        })
        .unwrap_or_default();
    let count = pictures.len();
    for (i, p) in pictures.iter_mut().enumerate().filter(|(_, p)| p.role_by_hand) {
        p.role_by_hand = p.role != guess_role(i, count);
    }
    guess_roles(&mut pictures);
    let seconds = spec.map(|s| s.duration_s).filter(|d| *d > 0).or(entry.duration_s).unwrap_or(LENGTHS[0]);
    let ctx = writer::entry_lint_context(entry);
    let prompt = entry.output.clone();
    Page {
        pictures,
        action: spec.map(|s| s.action.trim().to_string()).unwrap_or_default(),
        duration_s: snap_length(seconds),
        written: Written {
            lint: (!prompt.trim().is_empty()).then(|| lint::lint(&prompt, &ctx)),
            prompt,
            ctx: Some(ctx),
            history_id: Some(entry.id.clone()).filter(|id| !id.is_empty()),
            sent: Some(SentRequest::of_entry(entry)),
            note: String::new(),
        },
    }
}

/// The page in `path`: `None` when there is none, or when it is not one (then it is kept as
/// `write.json.bad`).
pub(super) fn read_page(path: &Path) -> Option<Page> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<Page>(&bytes) {
        Ok(page) => Some(page),
        Err(e) => {
            let bad = path.with_extension("json.bad");
            eprintln!("write page {}: {e} (kept as {})", path.display(), bad.display());
            if let Err(e) = std::fs::rename(path, &bad) {
                eprintln!("write page: could not rename it: {e}");
            }
            None
        }
    }
}

/// Write the page through a temporary file, so a crash never leaves half a file.
pub(super) fn write_page(path: &Path, json: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A page read from disk: lengths and roles as this page has them, the prompt checked again
/// (the checks may have changed since).
pub(super) fn tidy(mut page: Page) -> Page {
    page.duration_s = snap_length(page.duration_s);
    page.pictures.truncate(MAX_R2V_REFS);
    guess_roles(&mut page.pictures);
    let w = &mut page.written;
    if let Some(ctx) = w.ctx.as_ref().filter(|_| !w.prompt.trim().is_empty()) {
        w.lint = Some(lint::lint(&w.prompt, ctx));
    }
    page
}

/// The default length: the settings' when it is one of [`LENGTHS`].
pub(super) fn default_length(configured: u32) -> u32 {
    if LENGTHS.contains(&configured) {
        configured
    } else {
        LENGTHS[0]
    }
}

pub(super) fn role_name(role: RefRole) -> &'static str {
    ROLES.iter().find(|(r, _)| *r == role).map_or_else(|| role.label(), |(_, name)| name)
}

pub(super) fn cuts_text(cuts: u32) -> String {
    match cuts {
        0 => "one take".to_string(),
        n => common::plural(n as usize, "cut", "cuts"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bh3::lint::{LintIssue, Severity};

    fn picture(path: &str) -> Picture {
        Picture::new(PathBuf::from(path))
    }

    #[test]
    fn cuts_follow_the_steps_of_the_text() {
        assert_eq!(auto_cuts("", 6), 0);
        assert_eq!(auto_cuts("She smiles.", 6), 0);
        assert_eq!(auto_cuts("She walks to the window, then turns and smiles.", 6), 1);
        assert_eq!(auto_cuts("She sits; she drinks; she laughs", 10), 2);
        assert_eq!(auto_cuts("He runs. He jumps! He lands? He bows.", 10), 3);
        // Clamped to what the length suits.
        assert_eq!(auto_cuts("A. B. C. D. E. F. G.", 6), lengths::suggested_max_cuts(6.0));
        // One take wins, whatever the steps.
        assert_eq!(auto_cuts("One take: she walks in, then sits down.", 10), 0);
        assert_eq!(auto_cuts("A continuous shot. She dances. She bows.", 10), 0);
        assert_eq!(auto_cuts("Single shot; he turns", 6), 0);
        // A decimal point is no sentence end.
        assert_eq!(auto_cuts("She walks 2.5 m to the door.", 6), 0);
    }

    #[test]
    fn roles_are_guessed_until_picked_by_hand() {
        let mut pictures = vec![picture("a.png")];
        guess_roles(&mut pictures);
        assert_eq!(pictures[0].role, RefRole::PersonAndPlace);

        assert_eq!(add_pictures(&mut pictures, vec!["b.png".into(), "c.png".into(), "a.png".into()]), 0);
        let roles: Vec<RefRole> = pictures.iter().map(|p| p.role).collect();
        assert_eq!(roles, [RefRole::Person, RefRole::Place, RefRole::SamePerson], "a.png is not added twice");

        // A role picked by hand stays when pictures come and go.
        pictures[1].role = RefRole::Outfit;
        pictures[1].role_by_hand = true;
        pictures.remove(0);
        guess_roles(&mut pictures);
        let roles: Vec<RefRole> = pictures.iter().map(|p| p.role).collect();
        assert_eq!(roles, [RefRole::Outfit, RefRole::Place]);

        // At most nine pictures.
        let more: Vec<PathBuf> = (0..10).map(|i| PathBuf::from(format!("m{i}.png"))).collect();
        assert_eq!(add_pictures(&mut pictures, more), 3);
        assert_eq!(pictures.len(), MAX_R2V_REFS);
    }

    #[test]
    fn the_request_is_built_from_the_page() {
        let mut page = Page { action: "  She waves, then she leaves.  ".into(), duration_s: 10, ..Page::default() };
        add_pictures(&mut page.pictures, vec!["her.png".into(), "beach.png".into()]);
        take_description(&mut page.pictures, Path::new("her.png"), RefRole::Person, " a woman in a red coat ");
        // The beach was described for another role: it is described again, not sent.
        page.pictures[1].description = "a sandy beach".into();
        page.pictures[1].described_as = Some(RefRole::Person);
        assert_eq!(undescribed(&page.pictures), vec![(PathBuf::from("beach.png"), RefRole::Place)]);

        let spec = request_spec(&page);
        assert_eq!((spec.mode, spec.duration_s, spec.cuts), (Mode::R2v, 10, 1));
        assert_eq!(spec.action, "She waves, then she leaves.");
        assert_eq!(
            (spec.style, spec.camera, spec.first_frame_pinned),
            (StylePreset::Natural, CameraPreset::Auto, false)
        );
        assert!(spec.loras.is_empty() && spec.video.is_none() && spec.place.is_empty());
        assert_eq!(spec.refs.len(), 2);
        assert_eq!((spec.refs[0].role, spec.refs[0].description.as_str()), (RefRole::Person, "a woman in a red coat"));
        assert!(spec.refs[0].description_is_auto() && !spec.refs[0].send_image);
        assert_eq!((spec.refs[1].role, spec.refs[1].description.as_str()), (RefRole::Place, ""));
        assert!(spec.build_text().contains("a woman in a red coat"));

        assert!(page_missing(&Page::default()).is_some());
        assert!(page_missing(&page).is_none());
    }

    fn report(errors: usize) -> LintReport {
        let issue =
            |severity| LintIssue { severity, code: "x".into(), message: "Something is wrong".into(), line: None };
        let mut issues = vec![issue(Severity::Warning)];
        issues.extend((0..errors).map(|_| issue(Severity::Error)));
        LintReport {
            mode: Mode::R2v,
            ok: errors == 0,
            score: 90,
            word_count: 400,
            description_words: 350,
            shots: Vec::new(),
            issues,
        }
    }

    #[test]
    fn one_automatic_fix_only_when_the_check_has_errors() {
        assert!(auto_fix(&report(0), false).is_none(), "warnings alone are not fixed by themselves");
        let fix = auto_fix(&report(2), false).expect("a fix");
        assert!(fix.contains("Something is wrong"));
        assert!(auto_fix(&report(2), true).is_none(), "never a second fix");
    }

    #[test]
    fn the_page_round_trips_and_a_bad_file_is_kept_aside() {
        let mut page = Page { action: "she waves".into(), duration_s: 15, ..Page::default() };
        add_pictures(&mut page.pictures, vec!["her.png".into()]);
        take_description(&mut page.pictures, Path::new("her.png"), RefRole::PersonAndPlace, "a woman on a pier");
        page.pictures[0].role_by_hand = true;
        let ctx = LintContext { mode: Mode::R2v, duration_s: Some(15.0), ..LintContext::default() };
        page.written = Written {
            prompt: "subject_definitions:\n".into(),
            lint: Some(lint::lint("subject_definitions:\n", &ctx)),
            ctx: Some(ctx),
            history_id: Some("20261116-101500".into()),
            sent: Some(SentRequest { mode: Mode::R2v, text: "Ref 1: x.".into(), ..SentRequest::default() }),
            note: String::new(),
        };

        let dir = std::env::temp_dir().join(format!("bh3-write-page-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join(STATE_FILE);
        let json = serde_json::to_string_pretty(&page).expect("json");
        write_page(&path, &json).expect("write");
        assert!(!dir.join("write.json.tmp").exists());
        let back = read_page(&path).expect("a page");
        assert_eq!(back, page);
        assert_eq!(tidy(back), page, "nothing to tidy");

        std::fs::write(&path, "{ not json").expect("write");
        assert!(read_page(&path).is_none());
        assert!(dir.join("write.json.bad").is_file() && !path.exists());
        assert!(read_page(&path).is_none(), "no page");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_entry_opens_with_its_pictures_action_length_and_prompt() {
        let spec = RequestSpec {
            refs: vec![
                RefImage { role: RefRole::Person, image_path: Some("her.png".into()), ..RefImage::default() },
                RefImage {
                    role: RefRole::Outfit,
                    description: "a red dress".into(),
                    image_path: Some("dress.png".into()),
                    ..RefImage::default()
                },
                RefImage { role: RefRole::Place, description: "words only".into(), ..RefImage::default() },
            ],
            duration_s: 8,
            action: "She twirls.".into(),
            ..RequestSpec::default()
        };
        let mut entry = HistoryEntry::new(Mode::R2v, &spec.build_text(), "subject_definitions:\n");
        entry.id = "20261116-101500".into();
        entry.spec = Some(spec);
        let page = page_of_entry(&entry);
        assert_eq!((page.action.as_str(), page.duration_s), ("She twirls.", 10));
        assert_eq!(page.pictures.len(), 2, "a picture given only in words has nothing to show");
        assert_eq!((page.pictures[0].role, page.pictures[0].role_by_hand), (RefRole::Person, false));
        assert_eq!((page.pictures[1].role, page.pictures[1].role_by_hand), (RefRole::Outfit, true));
        assert!(page.pictures[1].described() && !page.pictures[0].described());
        assert_eq!(page.written.prompt, "subject_definitions:\n");
        assert_eq!(page.written.history_id.as_deref(), Some("20261116-101500"));
        assert!(page.written.lint.is_some() && page.written.sent.is_some());
        assert_eq!(snap_length(3), 6);
        assert_eq!(snap_length(20), 15);
        assert_eq!(default_length(10), 10);
        assert_eq!(default_length(8), 6);
    }
}
