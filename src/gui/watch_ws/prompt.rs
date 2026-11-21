//! The Watch page's prompt ([`bh3::video_prompt`]): the watched shots as an H3 prompt, as they
//! are or with parts of the subject from a picture (face & hair, body, clothes: each from the
//! video or the picture) and the place from the video, the picture or another one; with the video
//! as a reference or without it.
//!
//! - Left, steps 4 and 5: **Change** (optional: a picture, the parts table, the new video in a
//!   sentence, what Bonsai sees) and **Prompt** (with or without the video, Make the prompt).
//!   Bonsai describes only what is used, each part on its own, and only when asked (Let Bonsai
//!   look now, or Make the prompt).
//! - Middle, the Prompt tab: the prompt, Copy, the score, the check and what ComfyUI needs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bh3::gen::Mode;
use bh3::lint::LintReport;
use bh3::request::{self, RefRole};
use bh3::service::{Event, JobId, JobKind};
use bh3::subject_detail;
use bh3::variants;
use bh3::video_prompt::{self, Detail, PlaceFrom, Setup, Source, Text};
use bh3::watch::SavedShot;
use bh3::writer::WriteJob;
use eframe::egui::{self, CornerRadius, Margin, RichText, TextEdit, Ui};

use super::{Next, Tab, WatchState};
use crate::gui::app::{AppState, ToastKind};
use crate::gui::theme::{self, Palette};
use crate::gui::util;
use crate::gui::widgets::{self, icons};

/// The descriptions a correction was asked with ([key], text).
type Asked = Vec<(String, String)>;

/// What runs for the prompt (not saved).
#[derive(Default)]
pub(super) struct PromptJobs {
    /// Descriptions being asked for.
    describing: Vec<Describing>,
    /// Descriptions Bonsai could not give (key, image, why): not asked again by themselves.
    failed: Vec<(String, PathBuf, String)>,
    /// Ask once for the descriptions the prompt needs (Let Bonsai look now, or Make the prompt):
    /// choosing a picture or a part does not start Bonsai by itself.
    armed: bool,
    /// Make the prompt once every description is in.
    write_after: bool,
    pub(super) writing: Option<(JobId, f64)>,
    /// The key of the request being written ([`request_key`]).
    writing_from: String,
    lint: Option<LintReport>,
    pub(super) error: Option<String>,
    /// What is wrong in the descriptions, as typed.
    correction: String,
    /// The correction on its way: its job, since, and the descriptions it was asked with.
    correcting: Option<(JobId, f64, Asked)>,
    correct_error: Option<String>,
    /// The descriptions before each correction (Undo).
    undo: Vec<BTreeMap<String, Text>>,
}

struct Describing {
    id: JobId,
    since: f64,
    key: String,
    image: PathBuf,
}

/// Which picture a button is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Which {
    Picture,
    Place,
}

/// What the prompt part asks the page to do.
#[derive(Default)]
pub(super) struct PromptActs {
    pick: Option<Which>,
    /// Take the picture away.
    clear: Option<Which>,
    /// The character from the picture (`true`) or the video.
    character: Option<bool>,
    detail: Option<Detail>,
    /// Let the model correct the descriptions as typed.
    correct: bool,
    undo: bool,
    place: Option<PlaceFrom>,
    /// Ask Bonsai again for this description.
    again: Option<(Source, RefRole)>,
    /// Let Bonsai look at what is not described yet.
    look: bool,
    write: bool,
    stop: bool,
    edited: bool,
    /// The prompt was edited: check it again.
    relint: bool,
    copy: Option<String>,
}

impl PromptJobs {
    /// Writing or describing (the page repaints for the timers).
    pub fn busy(&self) -> bool {
        self.writing.is_some() || !self.describing.is_empty() || self.correcting.is_some()
    }
}

/// The image a description is of: the picture, the place's picture, or a still of the first
/// ticked shot (the video's parts kept).
fn image_of(st: &WatchState, source: Source) -> Option<PathBuf> {
    match source {
        Source::Picture => st.saved.prompt.picture.clone(),
        Source::PlacePicture => st.saved.prompt.place_picture.clone(),
        Source::Video => {
            let p = st.pieces.first()?;
            st.frames.as_ref().map(|f| f.frame((p.first + p.last) / 2))
        }
    }
}

/// The descriptions the prompt needs that are not there (or are of another image): key, image
/// and role.
fn undescribed(st: &WatchState) -> Vec<(String, PathBuf, RefRole)> {
    let setup = &st.saved.prompt;
    setup
        .needed()
        .into_iter()
        .filter_map(|(source, role)| {
            let image = image_of(st, source)?;
            let key = Setup::key(source, role);
            let have =
                setup.texts.get(&key).is_some_and(|t| t.from.as_ref() == Some(&image) && !t.text.trim().is_empty());
            (!have).then_some((key, image, role))
        })
        .collect()
}

/// Copy motion: descriptions the prompt needs are still missing (and none of them failed: a failed
/// one is not asked again by itself, and the plan goes on without it).
pub(super) fn looks_pending(st: &WatchState) -> bool {
    let missing = undescribed(st);
    !missing.is_empty() && !missing.iter().all(|(key, _, _)| st.prompt_jobs.failed.iter().any(|f| f.0 == *key))
}

/// Descriptions are being asked for.
pub(super) fn looking(st: &WatchState) -> bool {
    !st.prompt_jobs.describing.is_empty()
}

/// Ask for the missing descriptions (on the next frame).
pub(super) fn ask_looks(st: &mut WatchState) {
    st.prompt_jobs.armed = true;
}

/// The ticked shots with their texts, when every one is written.
pub(super) fn shots_of(st: &WatchState) -> Option<Vec<SavedShot>> {
    let shots = watched(st)?;
    // Motion transfer: each shot as written again for the picture's character and place, when it is.
    match st.transfer && st.saved.copy.adapts() {
        true => Some(shots.iter().map(|s| st.saved.copy.transfer_shot(s).unwrap_or_else(|| s.clone())).collect()),
        false => Some(shots),
    }
}

/// The ticked shots as watched (their texts, every one written).
pub(super) fn watched(st: &WatchState) -> Option<Vec<SavedShot>> {
    match st.next() {
        // With the watching steps' own beats, poses and camera (not only the joined text).
        Next::Pieces(pieces) => Some(SavedShot::watched(&st.saved, &st.pieces, &pieces)),
        _ => None,
    }
}

/// Why the prompt cannot be made now (`None`: it can).
pub(super) fn why_not(st: &WatchState, shots: Option<&[SavedShot]>) -> Option<String> {
    let setup = &st.saved.prompt;
    let why = match shots {
        None if matches!(st.next(), Next::JoinShot { .. }) => "Finish watching first (step 3).".to_string(),
        None => "Watch every ticked shot first.".to_string(),
        Some(s) => match video_prompt::span(s) {
            None => "The ticked shots leave a gap: tick shots that follow each other.".to_string(),
            Some((_, length)) if !video_prompt::fits(length) => format!(
                "The ticked shots last {length:.1} s: a prompt holds at most {} s (real {} s). Tick fewer shots.",
                video_prompt::MAX_DURATION,
                bh3::lengths::format_real(video_prompt::MAX_DURATION as f32)
            ),
            // Descriptions still to come do not stop it: Make the prompt asks for them first.
            Some(_) => match setup.missing() {
                // "... has not described the pictures yet" is left to Make the prompt (it asks first).
                Some(m) if !m.contains("not described") => m.to_string(),
                _ if !st.prompt_jobs.failed.is_empty() => {
                    format!("{} could not look at a picture: see step 4.", st.model)
                }
                _ if st.run.is_some() || st.combine.is_some() => "Wait until the watching is done.".to_string(),
                _ => return None,
            },
        },
    };
    Some(why)
}

/// A request's key (what a prompt was written from).
fn request_key(request: &str) -> String {
    bh3::motion_text::from_key(&["request-v1", request])
}

/// The prompt was written from another request than the one the page makes now (the shots, the
/// picture, its descriptions or the text for the picture changed since).
pub(super) fn stale(st: &WatchState) -> bool {
    let setup = &st.saved.prompt;
    if setup.prompt.trim().is_empty() || setup.made_from.is_empty() || st.prompt_jobs.writing.is_some() {
        return false;
    }
    let now = shots_of(st).and_then(|s| video_prompt::request(&s, setup)).map(|r| request_key(&r));
    now.as_deref() != Some(setup.made_from.as_str())
}

/// The step that makes the prompt on this page.
pub(super) fn prompt_step(st: &WatchState) -> u8 {
    if st.transfer || st.copy {
        6
    } else {
        5
    }
}

/// Stop writing the prompt (and, on Motion transfer, writing the shots for the picture first).
pub(super) fn stop_writing(app: &mut AppState) {
    app.watch.prompt_jobs.write_after = false;
    if let Some((id, _)) = app.watch.prompt_jobs.writing.take() {
        app.cancel(id);
    }
}

/// The check of the prompt as it stands (after an edit, or reopened), against its request.
pub(super) fn relint(st: &mut WatchState) {
    let prompt = &st.saved.prompt.prompt;
    let request = shots_of(st).and_then(|s| video_prompt::request(&s, &st.saved.prompt));
    st.prompt_jobs.lint = match request {
        Some(text) if !prompt.trim().is_empty() => {
            Some(bh3::lint::lint(prompt, &request::context_from_text(Mode::R2v, &text)))
        }
        _ => None,
    };
}

/// Who and where, in a line (step 4 folded): the picture's subject and the place.
pub(super) fn who_where(st: &WatchState) -> String {
    let setup = &st.saved.prompt;
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    video_prompt::summary(
        setup,
        &name(setup.picture.as_deref()).unwrap_or_default(),
        &name(setup.place_picture.as_deref()).unwrap_or_default(),
    )
}

/// Step 4, Change (optional): a picture, and for each part of the subject and the place where it
/// comes from - the video or the picture; the new video in a sentence; what Bonsai sees.
pub(super) fn change(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    let still = image_of(st, Source::Video);
    let setup = &st.saved.prompt;
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let picture_name = name(setup.picture.as_deref()).unwrap_or_default();
    picture_box(ui, setup.picture.as_deref(), Which::Picture, acts);
    ui.add_space(6.0);
    let has = setup.picture.is_some();
    // The table: a row for the character and one for the place, a column for the video, your
    // picture and another picture (the place only).
    ui.horizontal(|ui| {
        ui.add_space(LABEL_W);
        cell(ui, 96.0, |ui| column_head(ui, still.as_deref(), "The video"));
        cell(ui, 96.0, |ui| column_head(ui, setup.picture.as_deref(), "Your picture"));
        cell(ui, 96.0, |ui| column_head(ui, setup.place_picture.as_deref(), "Another picture"));
    });
    let pic_tip = if has { "From your picture" } else { "Choose a picture first" };
    // The character as one: face, hair, body and clothes together.
    let from_picture = setup.whole_from_picture();
    ui.horizontal(|ui| {
        row_label(ui, "Character");
        let r = cell(ui, 20.0, |ui| ui.radio(!from_picture && !setup.swaps(), "").on_hover_text("The video's"));
        if r.clicked() && setup.swaps() {
            acts.character = Some(false);
        }
        let r = cell(ui, 20.0, |ui| {
            let r = ui.add_enabled(has, egui::RadioButton::new(from_picture, ""));
            r.on_hover_text(pic_tip).on_disabled_hover_text(pic_tip)
        });
        if r.clicked() && !from_picture {
            acts.character = Some(true);
        }
    });
    ui.horizontal(|ui| {
        row_label(ui, "Place");
        let video_place = setup.place == PlaceFrom::Video;
        if cell(ui, 20.0, |ui| ui.radio(video_place, "").on_hover_text("The video's place")).clicked() {
            acts.place = Some(PlaceFrom::Video);
        }
        let r = cell(ui, 20.0, |ui| {
            let r = ui.add_enabled(has, egui::RadioButton::new(setup.place == PlaceFrom::SamePicture, ""));
            r.on_hover_text(pic_tip).on_disabled_hover_text(pic_tip)
        });
        if r.clicked() {
            acts.place = Some(PlaceFrom::SamePicture);
        }
        let other = setup.place == PlaceFrom::OtherPicture;
        let r = cell(ui, 20.0, |ui| ui.radio(other, "").on_hover_text("The place from another picture"));
        if r.clicked() && !other {
            acts.place = Some(PlaceFrom::OtherPicture);
        }
    });
    if setup.place == PlaceFrom::OtherPicture {
        picture_box(ui, setup.place_picture.as_deref(), Which::Place, acts);
    }
    if setup.swaps() {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            row_label(ui, "Detail");
            let mut detail = setup.detail;
            let options: Vec<(Detail, &str)> = Detail::ALL.iter().map(|d| (*d, d.label())).collect();
            if widgets::enum_buttons(ui, &mut detail, &options) {
                acts.detail = Some(detail);
            }
        });
        let hint = RichText::new(setup.detail.hint()).small().color(Palette::TEXT_DIM);
        ui.add(egui::Label::new(hint).wrap());
    }
    ui.add_space(6.0);
    let place_name = name(setup.place_picture.as_deref()).unwrap_or_default();
    let sentence = video_prompt::summary(setup, &picture_name, &place_name);
    egui::Frame::new()
        .fill(Palette::INPUT)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("The new video").small().color(Palette::TEXT_DIM));
            ui.add(egui::Label::new(RichText::new(sentence).strong()).wrap());
        });
    seen(ui, st, now, acts);
}

/// A picture: drop or choose it, or its thumbnail with Other picture and Remove.
fn picture_box(ui: &mut Ui, path: Option<&Path>, which: Which, acts: &mut PromptActs) {
    let Some(path) = path else {
        egui::Frame::new()
            .stroke(egui::Stroke::new(1.0_f32, Palette::OUTLINE))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                let text = match which {
                    Which::Picture => {
                        "Drop a picture here: who should be in the video, or the clothes or place to use."
                    }
                    Which::Place => "Drop the picture of the place here.",
                };
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
                if ui.button(format!("{} Choose a picture...", icons::IMAGE)).clicked() {
                    acts.pick = Some(which);
                }
            });
        return;
    };
    ui.horizontal(|ui| {
        // The table's column shows your picture; the place's picture is shown here.
        if which == Which::Place {
            let img = egui::Image::new(util::file_uri(path)).max_height(64.0).max_width(64.0);
            ui.add(img.corner_radius(CornerRadius::same(5)));
        }
        ui.vertical(|ui| {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            ui.add(egui::Label::new(RichText::new(name).small()).truncate());
            ui.horizontal(|ui| {
                if ui.button(format!("{} Other picture...", icons::IMAGE)).clicked() {
                    acts.pick = Some(which);
                }
                if ui.button(format!("{} Remove", icons::CLOSE)).clicked() {
                    acts.clear = Some(which);
                }
            });
        });
    });
}

/// Width of the parts table's row names and of a column (points).
const LABEL_W: f32 = 92.0;
const COLUMN_W: f32 = 96.0;

/// A row's name in the parts table.
fn row_label(ui: &mut Ui, text: &str) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(LABEL_W, 20.0), layout, |ui| {
        ui.set_min_width(LABEL_W);
        ui.label(text);
    });
}

/// A cell of the parts table, `h` high: its content centred in the column.
fn cell<R>(ui: &mut Ui, h: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let layout = egui::Layout::top_down(egui::Align::Center);
    ui.allocate_ui_with_layout(egui::vec2(COLUMN_W, h), layout, |ui| {
        ui.set_min_size(egui::vec2(COLUMN_W, h));
        add(ui)
    })
    .inner
}

/// A column's head in the parts table: its picture and name.
fn column_head(ui: &mut Ui, image: Option<&Path>, title: &str) {
    let size = egui::vec2(COLUMN_W, 72.0);
    match image {
        Some(p) => {
            let img = egui::Image::new(util::file_uri(p)).maintain_aspect_ratio(true);
            ui.add_sized(size, img.corner_radius(CornerRadius::same(4)));
        }
        None => {
            ui.add_sized(size, egui::Label::new(RichText::new("no picture").small().color(Palette::TEXT_FAINT)));
        }
    }
    ui.label(RichText::new(title).small().color(Palette::TEXT_DIM));
}

/// A description's name on the page: "clothes in your picture".
fn what(source: Source, role: RefRole) -> String {
    let thing = match role {
        RefRole::Face => "face",
        RefRole::Hair => "hair",
        RefRole::Body => "body",
        RefRole::Outfit => "clothes",
        RefRole::Place => "place",
        RefRole::Who => "who it is",
        _ => "look",
    };
    if role == RefRole::Who {
        return format!("who is in {}", source.label());
    }
    format!("the {thing} in {}", source.label())
}

/// What Bonsai sees: each description the prompt needs - not looked at yet (Let Bonsai look
/// now), being asked for, failed, or folded and editable with Ask again.
fn seen(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    let needed = st.saved.prompt.needed();
    if needed.is_empty() {
        return;
    }
    let todo: Vec<String> = undescribed(st).into_iter().map(|(key, _, _)| key).collect();
    let jobs = &st.prompt_jobs;
    let waiting: Vec<String> = needed
        .iter()
        .filter(|(s, r)| {
            let key = Setup::key(*s, *r);
            todo.contains(&key) && !jobs.describing.iter().any(|d| d.key == key)
        })
        .map(|(s, r)| what(*s, *r))
        .collect();
    if !waiting.is_empty() && jobs.describing.is_empty() && !jobs.write_after {
        ui.add_space(4.0);
        let text = format!("{} has not looked at {} yet.", st.model, waiting.join(", "));
        ui.add(egui::Label::new(RichText::new(text).small().color(Palette::TEXT_DIM)).wrap());
        ui.horizontal(|ui| {
            let r = ui.button(format!("{} Let {} look now", icons::IMAGE, st.model.mid()));
            let tip = format!("To check or edit what {} sees before the prompt", st.model.mid());
            if r.on_hover_text(tip).clicked() {
                acts.look = true;
            }
            let hint = "or just Make the prompt: it looks first";
            ui.label(RichText::new(hint).small().color(Palette::TEXT_FAINT));
        });
    }
    for d in &jobs.describing {
        let label = needed.iter().find(|(s, r)| Setup::key(*s, *r) == d.key).map(|(s, r)| what(*s, *r));
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(11.0));
            let text = format!("{} is looking at {}... {:.0} s", st.model, label.unwrap_or_default(), now - d.since);
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        });
    }
    for (key, _, e) in &jobs.failed {
        let label = needed.iter().find(|(s, r)| Setup::key(*s, *r) == *key).map(|(s, r)| what(*s, *r));
        let text = format!("{} {} could not look at {}: {e}", icons::WARN, st.model, label.unwrap_or_default());
        ui.add(egui::Label::new(RichText::new(text).small().color(Palette::ERR)).wrap());
    }
    let header =
        RichText::new(format!("What {} sees (edit if wrong)", st.model.mid())).small().color(Palette::TEXT_DIM);
    let again = format!("Ask {} again", st.model.mid());
    egui::CollapsingHeader::new(header).id_salt("watch-seen").show(ui, |ui| {
        let setup = &mut st.saved.prompt;
        for (source, role) in needed {
            let key = Setup::key(source, role);
            ui.horizontal(|ui| {
                let mut title = what(source, role);
                if let Some(first) = title.get(..1) {
                    title = first.to_uppercase() + &title[1..];
                }
                ui.label(RichText::new(title).small().strong());
                if widgets::icon_button(ui, icons::RESTART, &again).clicked() {
                    acts.again = Some((source, role));
                }
            });
            let stale = todo.contains(&key);
            let entry = setup.texts.entry(key).or_default();
            if entry.text.trim().is_empty() || stale {
                ui.label(RichText::new("Not looked at yet.").small().color(Palette::TEXT_FAINT));
                continue;
            }
            let rows = if role == RefRole::Who { 1 } else { 3 };
            let edit = TextEdit::multiline(&mut entry.text).desired_rows(rows).desired_width(f32::INFINITY);
            if ui.add(edit).changed() {
                acts.edited = true;
            }
        }
    });
    correct_box(ui, st, now, acts);
}

/// Correct it: what is wrong in the descriptions, in the user's words - the model rewrites them
/// at once (still editable; Undo puts them back).
fn correct_box(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    let asked = subject_detail::correctable(&st.saved.prompt);
    let jobs = &mut st.prompt_jobs;
    if asked.is_empty() && jobs.undo.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Something wrong? Say what, or what to change:").small().color(Palette::TEXT_DIM));
    if st.saved.prompt.low() {
        let text = "With Low only who it is (and the place) can be corrected: to change the body or the clothes, \
                    pick Normal or Detailed.";
        ui.add(egui::Label::new(RichText::new(text).small().color(Palette::TEXT_FAINT)).wrap());
    }
    let jobs = &mut st.prompt_jobs;
    let hint = "e.g. a man, not a woman · curvy: big chest, wide hips, not slim · make the outfit a red dress";
    let edit = TextEdit::multiline(&mut jobs.correction).hint_text(hint).desired_rows(2).desired_width(f32::INFINITY);
    ui.add_enabled(jobs.correcting.is_none(), edit);
    ui.horizontal(|ui| {
        match jobs.correcting {
            Some((_, since, _)) => {
                ui.add(egui::Spinner::new().size(12.0));
                let text = format!("{} is correcting... {:.0} s", st.model, now - since);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            }
            None => {
                let can = !jobs.correction.trim().is_empty() && !asked.is_empty();
                let b = ui.add_enabled(can, egui::Button::new(format!("{} Correct it", icons::WRITE)));
                let tip = format!("{} rewrites the descriptions above with this, now", st.model.mid());
                if b.on_hover_text(tip).clicked() {
                    acts.correct = true;
                }
            }
        }
        if !jobs.undo.is_empty() && jobs.correcting.is_none() {
            let b = ui.button(format!("{} Undo", icons::UNDO));
            if b.on_hover_text("The descriptions as they were before the last correction").clicked() {
                acts.undo = true;
            }
        }
    });
    if let Some(e) = &jobs.correct_error {
        ui.add(egui::Label::new(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR)).wrap());
    }
}

/// Step 5, Prompt: with the video or without it, Make the prompt.
pub(super) fn make(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    let shots = shots_of(st);
    let why = why_not(st, shots.as_deref());
    let writing = st.prompt_jobs.writing;
    let setup = &mut st.saved.prompt;
    let mut with = setup.with_video;
    let options = [(true, "with the video as reference"), (false, "without the video")];
    if widgets::enum_buttons(ui, &mut with, &options) {
        setup.with_video = with;
        acts.edited = true;
    }
    match writing {
        Some((_, since)) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new(format!("Writing the prompt... {:.0} s", now - since)).color(Palette::TEXT_DIM));
                if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                    acts.stop = true;
                }
            });
        }
        None => {
            let label = if setup.prompt.trim().is_empty() { "Make the prompt" } else { "Make the prompt again" };
            if widgets::primary_button(ui, &format!("{} {label}", icons::WRITE), why.is_none()).clicked() {
                acts.write = true;
            }
        }
    }
    let waiting = st.prompt_jobs.write_after;
    let line = match (&why, &shots) {
        (Some(w), _) => w.clone(),
        (None, _) if waiting => format!("{} looks at the pictures first, then writes the prompt.", st.model),
        (None, Some(s)) => {
            let (_, length) = video_prompt::span(s).unwrap_or((0.0, 0.0));
            let d = video_prompt::duration(length);
            format!(
                "{} shot{} · {length:.2} s → a {} s prompt (real {} s)",
                s.len(),
                if s.len() == 1 { "" } else { "s" },
                video_prompt::duration_text(d),
                bh3::lengths::format_real(d)
            )
        }
        (None, None) => String::new(),
    };
    ui.label(RichText::new(line).small().color(Palette::TEXT_DIM));
}

/// The Prompt tab (middle).
pub(super) fn tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    if let Some((_, since)) = st.prompt_jobs.writing {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0));
            ui.label(RichText::new(format!("Writing the prompt... {:.0} s", now - since)).font(theme::semibold(15.0)));
        });
        return;
    }
    if let Some(e) = &st.prompt_jobs.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
    }
    let shots = shots_of(st);
    let src = st.src.clone();
    let video_len = st.frames.as_ref().map(|f| f.length_s);
    let transfer = st.transfer;
    let lint = st.prompt_jobs.lint.clone();
    let setup = &mut st.saved.prompt;
    if setup.prompt.trim().is_empty() {
        let text =
            format!("No prompt yet: Make the prompt (step {}, left) once the shots are watched.", prompt_step(st));
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    }
    if stale(st) {
        let text = format!(
            "{} This prompt is from before the last change (shots, picture or text). Make the prompt again (step {}).",
            icons::WARN,
            prompt_step(st)
        );
        ui.add(egui::Label::new(RichText::new(text).color(Palette::WARN)).wrap());
    }
    let setup = &mut st.saved.prompt;
    let without = (!setup.with_video).then(|| variants::without_video(&setup.prompt)).flatten();
    // Motion transfer shows its own (with the input video it makes).
    if !transfer {
        comfy_line(ui, setup, shots.as_deref(), src.as_deref(), video_len);
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let shown = without.as_deref().unwrap_or(&setup.prompt);
        if ui.button(format!("{} Copy", icons::COPY)).clicked() {
            acts.copy = Some(shown.to_string());
        }
        if let Some(report) = lint.as_ref().filter(|_| setup.with_video) {
            let color = if report.errors() > 0 {
                Palette::ERR
            } else if report.warnings() > 0 {
                Palette::WARN
            } else {
                Palette::OK
            };
            widgets::score_ring(ui, report.score, color, 26.0);
            let text = format!("{} words · {}", report.word_count, report.summary());
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        }
        if !setup.with_video {
            let text = "Without the video: the same shots, no <Video 1>. To edit it, edit the prompt with the video.";
            ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        }
    });
    let accent = theme::accent(ui.ctx());
    let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
        let mut job = widgets::prompt_layout(s, egui::FontId::monospace(12.5), accent);
        job.wrap.max_width = wrap;
        ui.fonts(|f| f.layout_job(job))
    };
    match without {
        Some(mut text) => {
            let edit =
                TextEdit::multiline(&mut text).desired_width(f32::INFINITY).desired_rows(24).layouter(&mut layouter);
            ui.add(edit.interactive(false));
        }
        None => {
            let edit = TextEdit::multiline(&mut setup.prompt)
                .desired_width(f32::INFINITY)
                .desired_rows(24)
                .layouter(&mut layouter);
            if ui.add(edit).changed() {
                acts.edited = true;
                acts.relint = true;
            }
        }
    }
    if let Some(report) = lint.as_ref().filter(|r| !r.issues.is_empty() && setup.with_video) {
        egui::CollapsingHeader::new(format!("The check ({} notes)", report.issues.len())).id_salt("watch-check").show(
            ui,
            |ui| {
                for issue in &report.issues {
                    ui.label(
                        RichText::new(format!("• {}", issue.message)).color(widgets::severity_color(issue.severity)),
                    );
                }
            },
        );
    }
}

/// What ComfyUI needs for the prompt shown.
fn comfy_line(
    ui: &mut Ui,
    setup: &video_prompt::Setup,
    shots: Option<&[SavedShot]>,
    video: Option<&Path>,
    video_len: Option<f32>,
) {
    let Some((start, length)) = shots.and_then(video_prompt::span) else { return };
    let d = video_prompt::duration(length);
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let mut parts =
        vec![format!("r2v · duration {} s (real {} s)", video_prompt::duration_text(d), bh3::lengths::format_real(d))];
    let mut n = 1;
    if setup.swaps() || setup.place_from_picture() {
        if let Some(p) = name(setup.picture.as_deref()) {
            parts.push(format!("Picture {n}: {p}"));
            n += 1;
        }
    }
    if setup.place == PlaceFrom::OtherPicture {
        if let Some(p) = name(setup.place_picture.as_deref()) {
            parts.push(format!("Picture {n}: {p}"));
        }
    }
    if setup.with_video {
        parts.push(format!("Video 1: {}", name(video).unwrap_or_default()));
        let end = start + length;
        if start > 0.05 || video_len.unwrap_or(end) > end + 0.05 {
            parts.push(format!("(cut the video to {start:.2} - {end:.2} s first, on the Convert page)"));
        }
    } else {
        parts.push("no video".into());
    }
    egui::Frame::new()
        .fill(Palette::INPUT)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("In ComfyUI: {}", parts.join(" · "))).color(Palette::TEXT_DIM));
        });
}

/// Do what the prompt part asked.
pub(super) fn apply(app: &mut AppState, ctx: &egui::Context, acts: PromptActs) {
    let now = app.time;
    let changed = acts.pick.is_some()
        || acts.clear.is_some()
        || acts.character.is_some()
        || acts.detail.is_some()
        || acts.place.is_some();
    if let Some(which) = acts.pick {
        let setup = &app.watch.saved.prompt;
        let current = match which {
            Which::Picture => setup.picture.clone(),
            Which::Place => setup.place_picture.clone(),
        };
        let start = current.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let title = match which {
            Which::Picture => "Who should be in the video (or the clothes or place to use)",
            Which::Place => "The place",
        };
        if let Some(path) = util::pick_file(title, "Pictures", &util::IMAGE_EXTENSIONS, start.as_deref()) {
            set_picture(app, which, Some(path));
        }
    }
    if let Some(which) = acts.clear {
        set_picture(app, which, None);
    }
    let setup = &mut app.watch.saved.prompt;
    if let Some(on) = acts.character {
        setup.set_character(on);
    }
    if let Some(detail) = acts.detail {
        setup.detail = detail;
    }
    if let Some(place) = acts.place {
        setup.place = place;
    }
    if changed {
        app.watch.dirty_since = Some(now);
    }
    if acts.look {
        // A look that failed is tried again too.
        app.watch.prompt_jobs.failed.clear();
        app.watch.prompt_jobs.armed = true;
    }
    if let Some((source, role)) = acts.again {
        if let Some(image) = image_of(&app.watch, source) {
            ask(app, Setup::key(source, role), image, role, false);
        }
    }
    if acts.edited {
        app.watch.dirty_since = Some(now);
    }
    if acts.relint {
        relint(&mut app.watch);
    }
    if acts.stop {
        stop_writing(app);
    }
    if acts.write {
        write(app);
    }
    if acts.correct {
        correct(app);
    }
    if acts.undo {
        let st = &mut app.watch;
        if let Some(texts) = st.prompt_jobs.undo.pop() {
            st.saved.prompt.texts = texts;
            st.prompt_jobs.correct_error = None;
            st.dirty_since = Some(now);
        }
    }
    if let Some(text) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, "Copied");
    }
}

/// A picture dropped on the page is the picture, or the place's when the place is another
/// picture's and that one is still missing.
pub(super) fn dropped_picture(app: &mut AppState, path: PathBuf) {
    let setup = &app.watch.saved.prompt;
    let place = setup.place == PlaceFrom::OtherPicture && setup.place_picture.is_none() && setup.picture.is_some();
    set_picture(app, if place { Which::Place } else { Which::Picture }, Some(path));
}

/// A new picture (or none). Bonsai looks at it only when asked (Let Bonsai look now, Make the
/// prompt).
fn set_picture(app: &mut AppState, which: Which, path: Option<PathBuf>) {
    let st = &mut app.watch;
    let setup = &mut st.saved.prompt;
    match which {
        Which::Picture => {
            setup.picture = path;
            if setup.picture.is_none() && setup.place == PlaceFrom::SamePicture {
                setup.place = PlaceFrom::Video;
            }
        }
        Which::Place => setup.place_picture = path,
    }
    st.dirty_since = Some(app.time);
}

/// Ask Bonsai to describe `image` as `role` for `key` (from its cache when it has; `use_cache`
/// false asks again); one on its way for the same key is cancelled.
fn ask(app: &mut AppState, key: String, image: PathBuf, role: RefRole, use_cache: bool) {
    super::wake_bonsai(app);
    let old: Vec<JobId> = app.watch.prompt_jobs.describing.iter().filter(|d| d.key == key).map(|d| d.id).collect();
    for id in old {
        app.cancel(id);
    }
    let id = app.submit(JobKind::Describe { image: image.clone(), role, use_cache, look: Default::default() });
    let jobs = &mut app.watch.prompt_jobs;
    jobs.describing.retain(|d| d.key != key);
    jobs.failed.retain(|f| f.0 != key);
    jobs.describing.push(Describing { id, since: app.time, key, image });
}

/// Ask once for the descriptions the prompt needs (when asked to look), and make the prompt when
/// it waited for them.
pub(super) fn drive(app: &mut AppState) {
    if app.watch.frames.is_none() {
        return;
    }
    if std::mem::take(&mut app.watch.prompt_jobs.armed) {
        let st = &app.watch;
        let jobs = &st.prompt_jobs;
        let todo: Vec<(String, PathBuf, RefRole)> = undescribed(st)
            .into_iter()
            .filter(|(key, image, _)| {
                let asked = jobs.describing.iter().any(|d| d.key == *key && d.image == *image);
                !asked && !jobs.failed.iter().any(|f| f.0 == *key && f.1 == *image)
            })
            .collect();
        for (key, image, role) in todo {
            ask(app, key, image, role, true);
        }
    }
    let jobs = &app.watch.prompt_jobs;
    if jobs.write_after && jobs.describing.is_empty() {
        app.watch.prompt_jobs.write_after = false;
        if undescribed(&app.watch).is_empty() {
            write(app);
        }
    }
}

/// Ask the model to correct the descriptions as typed.
fn correct(app: &mut AppState) {
    let st = &app.watch;
    let asked = subject_detail::correctable(&st.saved.prompt);
    let correction = st.prompt_jobs.correction.trim().to_string();
    if asked.is_empty() || correction.is_empty() || st.prompt_jobs.correcting.is_some() {
        return;
    }
    super::wake_bonsai(app);
    let messages = subject_detail::correct_messages(&asked, &correction);
    let id = app.submit(JobKind::Chat { messages, params: subject_detail::correct_params() });
    let jobs = &mut app.watch.prompt_jobs;
    jobs.correcting = Some((id, app.time, asked));
    jobs.correct_error = None;
}

/// Make the prompt (the descriptions it needs first).
pub(super) fn write(app: &mut AppState) {
    let st = &mut app.watch;
    if st.prompt_jobs.writing.is_some() {
        return;
    }
    if !undescribed(st).is_empty() {
        st.prompt_jobs.armed = true;
        st.prompt_jobs.write_after = true;
        return;
    }
    let Some(shots) = shots_of(st) else { return };
    let Some(text) = video_prompt::request(&shots, &st.saved.prompt) else {
        st.prompt_jobs.error = Some("The ticked shots do not make one clip.".into());
        return;
    };
    let mut job = WriteJob::from_text(Mode::R2v, &text, app.config.writer_params.clone());
    job.lint_ctx = request::context_from_text(Mode::R2v, &text);
    let mut job = job.with_video_room();
    job.save_history = app.config.save_history;
    super::wake_bonsai(app);
    let id = app.submit(JobKind::Write(job));
    let st = &mut app.watch;
    st.prompt_jobs.writing = Some((id, app.time));
    st.prompt_jobs.writing_from = request_key(&text);
    st.prompt_jobs.error = None;
    st.tab = Tab::Prompt;
}

/// A job's result. What Bonsai gives is saved at once: it may come while another page is shown.
pub(super) fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.watch;
    let jobs = &mut st.prompt_jobs;
    let mut save = false;
    let mut written: Option<(String, Option<String>)> = None;
    let mut history_error: Option<String> = None;
    match ev {
        Event::DescribeDone { id, outcome } => {
            let Some(at) = jobs.describing.iter().position(|d| d.id == *id) else { return };
            let done = jobs.describing.remove(at);
            let text = outcome.description.clone();
            let entry = Text { text: text.clone(), auto: Some(text), from: Some(done.image) };
            st.saved.prompt.texts.insert(done.key, entry);
            save = true;
        }
        Event::WriteDone { id, outcome } if jobs.writing.is_some_and(|w| w.0 == *id) => {
            jobs.writing = None;
            jobs.lint = Some(outcome.lint.clone());
            st.saved.prompt.made_from = std::mem::take(&mut jobs.writing_from);
            written = Some((outcome.prompt.clone(), outcome.history_id.clone()));
            save = true;
        }
        Event::ChatDone { id, result } if jobs.correcting.as_ref().is_some_and(|c| c.0 == *id) => {
            let Some((_, _, asked)) = jobs.correcting.take() else { return };
            let got = subject_detail::parse_corrected(&result.content, &asked);
            if got.is_empty() {
                jobs.correct_error =
                    Some(format!("{} gave no corrected text: try again, or edit it by hand.", st.model));
            } else {
                jobs.undo.push(st.saved.prompt.texts.clone());
                // Only where the description is still the one asked about (a new picture, or an edit
                // made meanwhile, is kept).
                let mut skipped = 0;
                for (key, text) in got {
                    let before = asked.iter().find(|(k, _)| *k == key).map(|(_, t)| t.as_str());
                    match st.saved.prompt.texts.get_mut(&key) {
                        Some(entry) if Some(entry.text.trim()) == before => entry.text = text,
                        _ => skipped += 1,
                    }
                }
                if skipped > 0 {
                    jobs.correct_error =
                        Some("Some descriptions changed while it was correcting: those were left as they are.".into());
                }
                jobs.correction.clear();
                save = true;
            }
        }
        Event::JobFailed { id, error } if jobs.correcting.as_ref().is_some_and(|c| c.0 == *id) => {
            jobs.correcting = None;
            jobs.correct_error = Some(format!("Could not correct: {error}"));
        }
        Event::JobFailed { id, error } => {
            if jobs.writing.is_some_and(|w| w.0 == *id) {
                jobs.writing = None;
                jobs.error = Some(format!("The prompt could not be written: {error}"));
            } else if let Some(at) = jobs.describing.iter().position(|d| d.id == *id) {
                let failed = jobs.describing.remove(at);
                jobs.failed.push((failed.key, failed.image, error.clone()));
                jobs.write_after = false;
            }
        }
        Event::JobCancelled(id) => {
            if jobs.writing.is_some_and(|w| w.0 == *id) {
                jobs.writing = None;
            }
            jobs.describing.retain(|d| d.id != *id);
            if jobs.correcting.as_ref().is_some_and(|c| c.0 == *id) {
                jobs.correcting = None;
            }
        }
        _ => {}
    }
    if let Some((prompt, history_id)) = written {
        // Each [Shot N] as the watching steps wrote it: Bonsai's own rewrite of the notes swapped
        // arms, sides and front and back, and dropped the end pose.
        let paragraphs =
            shots_of(st).and_then(|shots| video_prompt::shot_paragraphs(&shots, &st.saved.prompt, &prompt));
        let shots = match paragraphs {
            Some(p) => video_prompt::put_shots(&prompt, &p),
            None => prompt.clone(),
        };
        // The outfit in <Subject 1>'s line when Bonsai left it out (the shots name no clothes:
        // the render came out naked).
        st.saved.prompt.prompt = video_prompt::keep_outfit(&shots, &st.saved.prompt);
        relint(st);
        // History keeps the prompt as it is here (a fix opened from History starts from it).
        let changed = st.saved.prompt.prompt != prompt;
        if let Some(mut entry) = history_id.filter(|_| changed).and_then(|id| bh3::history::load(&id).ok()) {
            entry.output = st.saved.prompt.prompt.clone();
            if let Some(report) = &st.prompt_jobs.lint {
                entry.lint_score = Some(report.score);
                entry.lint_errors = report.issues.iter().filter(|i| i.severity == bh3::lint::Severity::Error).count();
            }
            if let Err(e) = bh3::history::save(&entry) {
                history_error = Some(format!("Could not update History: {e:#}"));
            }
        }
    }
    if save {
        if let Err(e) = st.save() {
            app.toast(ToastKind::Error, e);
        }
    }
    if let Some(e) = history_error {
        app.toast(ToastKind::Error, e);
    }
}
