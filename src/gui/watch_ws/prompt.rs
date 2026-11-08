//! The Watch page's prompt ([`bh3::video_prompt`]): the watched shots as an H3 prompt, as they
//! are or with the person swapped for the one in a picture (the parts ticked) and the place from
//! the video, the same picture or another one; with the video as a reference or without it.
//!
//! - Left, under the watching: **Change** (optional) and **Prompt** (with or without the video,
//!   Make the prompt).
//! - Middle, the Prompt tab: the prompt, Copy, the score, the check and what ComfyUI needs.

use std::path::{Path, PathBuf};

use bh3::gen::Mode;
use bh3::lint::LintReport;
use bh3::request::{self, RefRole};
use bh3::service::{Event, JobId, JobKind};
use bh3::variants;
use bh3::video_prompt::{self, PlaceFrom};
use bh3::watch::SavedShot;
use bh3::writer::WriteJob;
use eframe::egui::{self, CornerRadius, Margin, RichText, TextEdit, Ui};

use super::{Next, Tab, WatchState};
use crate::gui::app::{AppState, ToastKind};
use crate::gui::theme::{self, Palette};
use crate::gui::util;
use crate::gui::widgets::{self, icons};

/// What runs for the prompt (not saved).
#[derive(Default)]
pub(super) struct PromptJobs {
    /// Pictures being described.
    describing: Vec<Describing>,
    /// A picture Bonsai could not describe, and why.
    describe_error: Option<(Which, String)>,
    writing: Option<(JobId, f64)>,
    lint: Option<LintReport>,
    error: Option<String>,
}

struct Describing {
    id: JobId,
    since: f64,
    which: Which,
    /// Asked for (Describe it again): the answer replaces an edited description too.
    force: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Which {
    Person,
    Place,
}

/// What the prompt part asks the page to do.
#[derive(Default)]
pub(super) struct PromptActs {
    pick: Option<Which>,
    /// Describe a picture: `true` asks Bonsai again (Describe it again), `false` takes the cache.
    describe: Option<(Which, bool)>,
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
        self.writing.is_some() || !self.describing.is_empty()
    }

    fn describing(&self, which: Which) -> Option<f64> {
        self.describing.iter().find(|d| d.which == which).map(|d| d.since)
    }
}

/// The ticked shots with their texts, when every one is written.
fn shots_of(st: &WatchState) -> Option<Vec<SavedShot>> {
    match st.next() {
        Next::Pieces(pieces) => Some(pieces.iter().map(SavedShot::from_piece).collect()),
        _ => None,
    }
}

/// Why the prompt cannot be made now (`None`: it can).
fn why_not(st: &WatchState, shots: Option<&[SavedShot]>) -> Option<String> {
    let setup = &st.saved.prompt;
    let why = match shots {
        None if matches!(st.next(), Next::JoinShot { .. }) => {
            "Combine first: a shot's pieces are not joined into its text yet.".to_string()
        }
        None => "Watch every ticked shot first.".to_string(),
        Some(s) => match video_prompt::span(s) {
            None => "The ticked shots leave a gap: tick shots that follow each other.".to_string(),
            Some((_, length)) if !video_prompt::fits(length) => format!(
                "The ticked shots last {length:.1} s: a prompt holds at most {} s (real {} s). Tick fewer shots.",
                video_prompt::MAX_DURATION,
                bh3::lengths::format_real(video_prompt::MAX_DURATION as f32)
            ),
            Some(_) => match setup.missing() {
                Some(m) => m.to_string(),
                None if !st.prompt_jobs.describing.is_empty() => "Wait until the picture is described.".to_string(),
                None if st.run.is_some() || st.combine.is_some() => "Wait until the watching is done.".to_string(),
                None => return None,
            },
        },
    };
    Some(why)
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

fn may_auto(text: &str, auto: Option<&str>) -> bool {
    let text = text.trim();
    text.is_empty() || auto.is_some_and(|a| a.trim() == text)
}

/// The Change and Prompt cards (left panel).
pub(super) fn left(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut PromptActs) {
    let shots = shots_of(st);
    let why = why_not(st, shots.as_deref());
    let (person_since, place_since) =
        (st.prompt_jobs.describing(Which::Person), st.prompt_jobs.describing(Which::Place));
    let failed = |which| st.prompt_jobs.describe_error.as_ref().filter(|e| e.0 == which).map(|e| e.1.clone());
    let (person_failed, place_failed) = (failed(Which::Person), failed(Which::Place));
    let writing = st.prompt_jobs.writing;
    let setup = &mut st.saved.prompt;
    widgets::panel(ui, "watch-change", "Change (optional)", true, |ui| {
        if ui.checkbox(&mut setup.swap, "Swap the subject for the one in a picture").changed() {
            acts.edited = true;
            if !setup.swap && setup.place == PlaceFrom::SamePicture {
                setup.place = PlaceFrom::Video;
            }
        }
        if setup.swap {
            let state = Describe { since: person_since, failed: person_failed.as_deref(), now };
            picture_row(ui, setup.picture.as_deref(), state, Which::Person, acts);
            if setup.picture.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Take from it:").color(Palette::TEXT_DIM));
                    let parts = [
                        (&mut setup.face_hair, "face & hair"),
                        (&mut setup.body, "body"),
                        (&mut setup.outfit, "outfit"),
                    ];
                    for (on, label) in parts {
                        if ui.checkbox(on, label).changed() {
                            acts.edited = true;
                        }
                    }
                });
                description(ui, "watch-person-text", &mut setup.person, setup.person_auto.as_deref(), acts);
            }
        }
        ui.add_space(4.0);
        let mut place = setup.place;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Place:").color(Palette::TEXT_DIM));
            let options = [
                (PlaceFrom::Video, "the video's", true),
                (PlaceFrom::SamePicture, "the same picture's", setup.swap),
                (PlaceFrom::OtherPicture, "another picture's", true),
            ];
            for (value, label, enabled) in options {
                if ui.add_enabled(enabled, egui::RadioButton::new(place == value, label)).clicked() {
                    place = value;
                }
            }
        });
        if place != setup.place {
            setup.place = place;
            acts.edited = true;
            // The swap picture is described with its place, or without it.
            if setup.swap && setup.picture.is_some() && may_auto(&setup.person, setup.person_auto.as_deref()) {
                acts.describe = Some((Which::Person, false));
            }
        }
        if setup.place == PlaceFrom::OtherPicture {
            let state = Describe { since: place_since, failed: place_failed.as_deref(), now };
            picture_row(ui, setup.place_picture.as_deref(), state, Which::Place, acts);
            if setup.place_picture.is_some() {
                description(ui, "watch-place-text", &mut setup.place_text, setup.place_auto.as_deref(), acts);
            }
        }
    });
    widgets::panel(ui, "watch-prompt", "Prompt", true, |ui| {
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
                    ui.label(
                        RichText::new(format!("Writing the prompt... {:.0} s", now - since)).color(Palette::TEXT_DIM),
                    );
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
        let line = match (&why, &shots) {
            (Some(w), _) => w.clone(),
            (None, Some(s)) => {
                let (_, length) = video_prompt::span(s).unwrap_or((0.0, 0.0));
                let d = video_prompt::duration(length);
                format!(
                    "{} shot{} · {length:.2} s → a {d} s prompt (real {} s)",
                    s.len(),
                    if s.len() == 1 { "" } else { "s" },
                    bh3::lengths::format_real(d as f32)
                )
            }
            (None, None) => String::new(),
        };
        ui.label(RichText::new(line).small().color(Palette::TEXT_DIM));
    });
}

/// Where a picture's description stands.
struct Describe<'a> {
    since: Option<f64>,
    failed: Option<&'a str>,
    now: f64,
}

/// A picture's thumbnail, Choose and its describe state.
fn picture_row(ui: &mut Ui, path: Option<&Path>, state: Describe, which: Which, acts: &mut PromptActs) {
    let (describing, now) = (state.since, state.now);
    ui.horizontal(|ui| {
        if let Some(p) = path {
            let img = egui::Image::new(util::file_uri(p)).max_height(64.0).max_width(64.0);
            ui.add(img.corner_radius(CornerRadius::same(5)));
        }
        ui.vertical(|ui| {
            if let Some(p) = path {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                ui.add(egui::Label::new(RichText::new(name).small()).truncate());
            }
            ui.horizontal(|ui| {
                let label = if path.is_some() { "Other picture..." } else { "Choose picture..." };
                if ui.button(format!("{} {label}", icons::IMAGE)).clicked() {
                    acts.pick = Some(which);
                }
                let again = path.is_some() && describing.is_none();
                if again && widgets::icon_button(ui, icons::RESTART, "Describe it again").clicked() {
                    acts.describe = Some((which, true));
                }
            });
            if let Some(since) = describing {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new().size(11.0));
                    let text = format!("Bonsai is describing it... {:.0} s", now - since);
                    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
                });
            } else if let Some(e) = state.failed {
                let text = format!("{} Not described: {e}", icons::WARN);
                ui.add(egui::Label::new(RichText::new(text).small().color(Palette::ERR)).wrap());
            }
        });
    });
}

/// A picture's description: folded, editable.
fn description(ui: &mut Ui, id: &str, text: &mut String, auto: Option<&str>, acts: &mut PromptActs) {
    if text.trim().is_empty() {
        return;
    }
    let title = if may_auto(text, auto) { "Description (Bonsai's - edit freely)" } else { "Description (yours)" };
    egui::CollapsingHeader::new(RichText::new(title).small().color(Palette::TEXT_DIM)).id_salt(id).show(ui, |ui| {
        let edit = TextEdit::multiline(text).desired_rows(5).desired_width(f32::INFINITY);
        if ui.add(edit).changed() {
            acts.edited = true;
        }
    });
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
    let lint = st.prompt_jobs.lint.clone();
    let setup = &mut st.saved.prompt;
    if setup.prompt.trim().is_empty() {
        let text = "No prompt yet: tick the shots, watch them, pick what to change (left) and Make the prompt.";
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    }
    let without = (!setup.with_video).then(|| variants::without_video(&setup.prompt)).flatten();
    comfy_line(ui, setup, shots.as_deref(), src.as_deref(), video_len);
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
    let mut parts = vec![format!("r2v · duration {d} s (real {} s)", bh3::lengths::format_real(d as f32))];
    let mut n = 1;
    if setup.swap {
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
    if let Some(which) = acts.pick {
        let setup = &app.watch.saved.prompt;
        let current = match which {
            Which::Person => setup.picture.clone(),
            Which::Place => setup.place_picture.clone(),
        };
        let start = current.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let title = match which {
            Which::Person => "The subject to swap in",
            Which::Place => "The place",
        };
        if let Some(path) = util::pick_file(title, "Pictures", &util::IMAGE_EXTENSIONS, start.as_deref()) {
            set_picture(app, which, path);
        }
    }
    if let Some((which, again)) = acts.describe {
        describe(app, which, !again);
    }
    if acts.edited {
        app.watch.dirty_since = Some(now);
    }
    if acts.relint {
        relint(&mut app.watch);
    }
    if acts.stop {
        if let Some((id, _)) = app.watch.prompt_jobs.writing.take() {
            app.cancel(id);
        }
    }
    if acts.write {
        write(app);
    }
    if let Some(text) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, "Copied");
    }
}

/// A picture dropped on the page goes to the swap, or to the place when the place is another
/// picture's and the swap is off or has its picture already.
pub(super) fn dropped_picture(app: &mut AppState, path: PathBuf) {
    let setup = &app.watch.saved.prompt;
    let place_wanted = setup.place == PlaceFrom::OtherPicture
        && (!setup.swap || (setup.picture.is_some() && setup.place_picture.is_none()));
    let which = if place_wanted { Which::Place } else { Which::Person };
    if which == Which::Person && !setup.swap {
        app.watch.saved.prompt.swap = true;
    }
    set_picture(app, which, path);
}

fn set_picture(app: &mut AppState, which: Which, path: PathBuf) {
    let setup = &mut app.watch.saved.prompt;
    let (slot, text, auto) = match which {
        Which::Person => (&mut setup.picture, &mut setup.person, &mut setup.person_auto),
        Which::Place => (&mut setup.place_picture, &mut setup.place_text, &mut setup.place_auto),
    };
    if slot.as_ref() == Some(&path) {
        return;
    }
    *slot = Some(path);
    // The old description (Bonsai's or edited) is of the old picture.
    text.clear();
    *auto = None;
    app.watch.dirty_since = Some(app.time);
    describe(app, which, true);
}

/// Bonsai describes a picture (from its cache when it has; `use_cache` false asks again, and its
/// answer replaces an edited description).
fn describe(app: &mut AppState, which: Which, use_cache: bool) {
    let setup = &app.watch.saved.prompt;
    let (image, role) = match which {
        Which::Person => (setup.picture.clone(), setup.person_role()),
        Which::Place => (setup.place_picture.clone(), RefRole::Place),
    };
    let Some(image) = image else { return };
    super::wake_bonsai(app);
    let replaced: Vec<JobId> =
        app.watch.prompt_jobs.describing.iter().filter(|d| d.which == which).map(|d| d.id).collect();
    for id in replaced {
        app.cancel(id);
    }
    let id = app.submit(JobKind::Describe { image, role, use_cache, look: Default::default() });
    let jobs = &mut app.watch.prompt_jobs;
    jobs.describing.retain(|d| d.which != which);
    jobs.describing.push(Describing { id, since: app.time, which, force: !use_cache });
    jobs.describe_error = jobs.describe_error.take().filter(|e| e.0 != which);
}

fn write(app: &mut AppState) {
    let st = &mut app.watch;
    if st.prompt_jobs.writing.is_some() || !st.prompt_jobs.describing.is_empty() {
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
    st.prompt_jobs.error = None;
    st.tab = Tab::Prompt;
}

/// A job's result. What Bonsai gives is saved at once: it may come while another page is shown.
pub(super) fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.watch;
    let jobs = &mut st.prompt_jobs;
    let mut save = false;
    match ev {
        Event::DescribeDone { id, outcome } => {
            let Some(at) = jobs.describing.iter().position(|d| d.id == *id) else { return };
            let done = jobs.describing.remove(at);
            let setup = &mut st.saved.prompt;
            let (slot, text, auto) = match done.which {
                Which::Person => (&setup.picture, &mut setup.person, &mut setup.person_auto),
                Which::Place => (&setup.place_picture, &mut setup.place_text, &mut setup.place_auto),
            };
            if slot.as_deref() == Some(outcome.path.as_path()) && (done.force || may_auto(text, auto.as_deref())) {
                *text = outcome.description.clone();
                *auto = Some(outcome.description.clone());
                save = true;
            }
        }
        Event::WriteDone { id, outcome } if jobs.writing.is_some_and(|w| w.0 == *id) => {
            jobs.writing = None;
            jobs.lint = Some(outcome.lint.clone());
            st.saved.prompt.prompt = outcome.prompt.clone();
            save = true;
        }
        Event::JobFailed { id, error } => {
            if jobs.writing.is_some_and(|w| w.0 == *id) {
                jobs.writing = None;
                jobs.error = Some(format!("The prompt could not be written: {error}"));
            } else if let Some(at) = jobs.describing.iter().position(|d| d.id == *id) {
                let failed = jobs.describing.remove(at);
                jobs.describe_error = Some((failed.which, error.clone()));
            }
        }
        Event::JobCancelled(id) => {
            if jobs.writing.is_some_and(|w| w.0 == *id) {
                jobs.writing = None;
            }
            jobs.describing.retain(|d| d.id != *id);
        }
        _ => {}
    }
    if save {
        if let Err(e) = st.save() {
            app.toast(ToastKind::Error, e);
        }
    }
}
