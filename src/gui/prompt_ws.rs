//! Prompt workspace: pick a job, give the few things it needs, get the prompt ([`bh3::prompt_job`]).
//!
//! 1. **Job**: big buttons - Move her like the video (built), Give the video's woman her look, Remake
//!    the video, Her doing what I say (next).
//! 2. **Inputs**: the video the Watch page watched (or Watch it first), her picture (described once
//!    by Bonsai as person and place, editable) and which prompt: r2v with the video, r2v without
//!    it, f2v.
//! 3. **Plan**: each shot of the video rewritten for her by Bonsai, one request per shot, every
//!    movement and time kept; edit any, Redo a shot.
//! 4. **Prompt**: written section by section (r2v) or in one request (f2v), with Copy, the score
//!    and the check; r2v also without the video and as one clip per cut; what ComfyUI needs.
//!
//! The page's inputs and results are kept between starts ([`Draft`]).

use std::path::{Path, PathBuf};

use bh3::lint::LintReport;
use bh3::prompt_job::{self, Draft, Form, Job, Shot};
use bh3::request::RefRole;
use bh3::server::ServerState;
use bh3::service::{Command, Event, JobId, JobKind};
use bh3::variants;
use bh3::watch::{self, Saved};
use bh3::writer::WriteJob;
use eframe::egui::{self, Align, CornerRadius, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit, Ui};

use super::app::{AppState, ToastKind, Workspace};
use super::theme::{self, Palette};
use super::util;
use super::video_panel;
use super::widgets::{self, icons};

/// Width of the page's column (points).
const COLUMN_W: f32 = 860.0;
/// Length of a cut prompt (seconds), as on Motion.
const CLIP_S: u32 = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Step {
    #[default]
    Job,
    Inputs,
    Plan,
    Prompt,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum OutTab {
    #[default]
    Main,
    Pictures,
    Cuts,
}

#[derive(Default)]
pub struct PromptState {
    draft: Draft,
    loaded: bool,
    step: Step,
    /// The videos the Watch page has every shot of (looked up once, again on Refresh).
    videos: Option<Vec<Saved>>,
    /// Her picture being described.
    describe: Option<(JobId, f64)>,
    plan: Option<PlanRun>,
    /// The prompt being written (since, as which form).
    write: Option<(JobId, f64, Form)>,
    lint: Option<LintReport>,
    tab: OutTab,
    error: Option<String>,
    dirty_since: Option<f64>,
    env_checked: bool,
}

/// Bonsai writing her notes, one shot at a time.
struct PlanRun {
    /// Shots still to ask, in order.
    queue: Vec<usize>,
    ask: Option<(JobId, usize)>,
    live: String,
    started: f64,
    done: usize,
    total: usize,
}

impl PromptState {
    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        self.draft = Draft::load();
        // Watched since: its shots.
        if self.draft.shots.is_empty() {
            self.reload_shots();
        }
        self.step = match (&self.draft.job, self.draft.prompt.trim().is_empty(), self.has_notes()) {
            (None, ..) => Step::Job,
            (Some(_), false, _) => Step::Prompt,
            (Some(_), true, true) => Step::Plan,
            (Some(_), true, false) => Step::Inputs,
        };
    }

    fn has_notes(&self) -> bool {
        !self.draft.shots.is_empty() && self.draft.shots.iter().all(|s| !s.note.trim().is_empty())
    }

    fn touch(&mut self, now: f64) {
        self.dirty_since.get_or_insert(now);
    }

    fn save(&mut self) -> Result<(), String> {
        self.dirty_since = None;
        self.draft.save().map_err(|e| format!("Could not save the Prompt page: {e:#}"))
    }

    fn busy(&self) -> bool {
        self.plan.is_some() || self.write.is_some()
    }

    fn videos(&mut self) -> &[Saved] {
        self.videos.get_or_insert_with(watch::watched_videos)
    }

    /// Use `video`: its watched shots (none: it is to be watched first).
    fn set_video(&mut self, video: PathBuf) {
        if self.draft.video.as_ref() == Some(&video) && !self.draft.shots.is_empty() {
            return;
        }
        let saved = Saved::load(&watch::key_of(&video));
        self.draft.shots = prompt_job::shots_of(&saved);
        self.draft.video = Some(video);
        self.draft.prompt.clear();
        self.lint = None;
    }

    /// Re-read the Watch page's shots of the video (its notes kept where a shot is the same).
    fn reload_shots(&mut self) {
        let Some(video) = self.draft.video.clone() else { return };
        let fresh = prompt_job::shots_of(&Saved::load(&watch::key_of(&video)));
        let old = std::mem::take(&mut self.draft.shots);
        self.draft.shots = fresh
            .into_iter()
            .map(|mut s| {
                if let Some(o) = old.iter().find(|o| o.shot == s.shot && o.watched == s.watched) {
                    s.note = o.note.clone();
                    s.auto_note = o.auto_note.clone();
                }
                s
            })
            .collect();
        self.videos = None;
    }

    fn set_image(&mut self, image: PathBuf) {
        if self.draft.image.as_ref() != Some(&image) {
            self.draft.image = Some(image);
            if self.draft.her_may_auto() {
                self.draft.her.clear();
                self.draft.her_auto = None;
            }
        }
    }

    /// Why the inputs cannot be planned yet (`None`: they can).
    fn inputs_missing(&self) -> Option<String> {
        if self.draft.video.is_none() {
            return Some("Pick a video the Watch page has watched.".into());
        }
        if self.draft.shots.is_empty() {
            return Some("The Watch page has no text of this video yet: Watch it first.".into());
        }
        if prompt_job::span(&self.draft.shots).is_none() {
            return Some("The watched shots leave a gap: watch every shot from the first to the last.".into());
        }
        if let Some(why) = prompt_job::too_short(&self.draft.shots) {
            return Some(why);
        }
        if self.draft.image.is_none() {
            return Some("Pick her picture.".into());
        }
        if self.draft.her.trim().is_empty() {
            return Some("Her picture is not described yet.".into());
        }
        None
    }
}

/// What the page does after drawing.
#[derive(Default)]
struct Acts {
    job: Option<Job>,
    step: Option<Step>,
    choose_video: bool,
    video: Option<PathBuf>,
    watch_it: bool,
    refresh: bool,
    choose_image: bool,
    image: Option<PathBuf>,
    describe: bool,
    plan_all: bool,
    redo: Option<usize>,
    write: bool,
    stop: bool,
    edited: bool,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    app.prompt.ensure_loaded();
    // `BH3_PROMPT_STEP=inputs|plan|prompt` (screenshots): open on that step once.
    if !app.prompt.env_checked {
        app.prompt.env_checked = true;
        if let Ok(step) = std::env::var("BH3_PROMPT_STEP") {
            app.prompt.step = match step.trim() {
                "inputs" => Step::Inputs,
                "plan" => Step::Plan,
                "prompt" => Step::Prompt,
                _ => Step::Job,
            };
            if app.prompt.step != Step::Job && app.prompt.draft.job.is_none() {
                app.prompt.draft.job = Some(Job::Move);
            }
        }
    }
    let mut acts = Acts::default();
    let (videos, images) =
        ctx.input(|i| (video_panel::dropped_video(&i.raw.dropped_files), util::dropped_images(&i.raw.dropped_files)));
    if app.prompt.step == Step::Inputs && !app.prompt.busy() {
        acts.video = videos;
        acts.image = images.into_iter().next();
    }
    drive_plan(app);
    let now = app.time;
    if app.prompt.busy() || app.prompt.describe.is_some() {
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
    }
    let bonsai = bonsai_line(app);
    egui::TopBottomPanel::top("prompt-steps")
        .frame(egui::Frame::new().fill(Palette::HEADER).inner_margin(Margin::symmetric(14, 8)))
        .show_separator_line(false)
        .show(ctx, |ui| steps_bar(ui, &app.prompt, &mut acts));
    egui::CentralPanel::default().frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(0))).show(
        ctx,
        |ui| {
            ScrollArea::vertical().id_salt("prompt-page").auto_shrink([false, false]).show(ui, |ui| {
                let w = ui.available_width();
                let pad = ((w - COLUMN_W) / 2.0).max(14.0);
                egui::Frame::new().inner_margin(Margin::symmetric(pad as i8, 14)).show(ui, |ui| {
                    ui.set_width(w - 2.0 * pad);
                    let st = &mut app.prompt;
                    match st.step {
                        Step::Job => job_step(ui, st, &mut acts),
                        Step::Inputs => inputs_step(ui, st, now, &bonsai, &mut acts),
                        Step::Plan => plan_step(ui, st, now, &bonsai, &mut acts),
                        Step::Prompt => prompt_step(ui, st, now, &mut acts),
                    }
                });
            });
        },
    );
    apply(app, ctx, acts);
    if app.prompt.dirty_since.is_some_and(|t| now - t > 1.0) {
        if let Err(e) = app.prompt.save() {
            app.toast(ToastKind::Error, e);
        }
    }
}

/// A line about Bonsai when it is not up (empty: it is).
fn bonsai_line(app: &AppState) -> String {
    match &app.status.state {
        ServerState::Ready => String::new(),
        ServerState::Stopped if app.config.auto_start => "Bonsai is off: it starts when you go on.".into(),
        ServerState::Stopped => "Bonsai is off: the button starts it.".into(),
        ServerState::Failed(e) => format!("Bonsai failed to start: {e}"),
        _ => "Bonsai is starting...".into(),
    }
}

fn steps_bar(ui: &mut Ui, st: &PromptState, acts: &mut Acts) {
    ui.horizontal(|ui| {
        let job = st.draft.job;
        let steps = [
            (Step::Job, "1  Job".to_string(), true),
            (Step::Inputs, "2  Video and her".to_string(), job.is_some()),
            (Step::Plan, "3  Plan".to_string(), job.is_some() && !st.draft.shots.is_empty() && st.has_any_note()),
            (Step::Prompt, "4  Prompt".to_string(), !st.draft.prompt.trim().is_empty() || st.write.is_some()),
        ];
        for (i, (step, label, enabled)) in steps.into_iter().enumerate() {
            if i > 0 {
                ui.label(RichText::new(icons::RIGHT).color(Palette::TEXT_FAINT));
            }
            let current = st.step == step;
            let color = match (current, enabled) {
                (true, _) => theme::accent(ui.ctx()),
                (false, true) => Palette::TEXT,
                (false, false) => Palette::TEXT_FAINT,
            };
            let text = RichText::new(label).font(theme::semibold(13.5)).color(color);
            let b = ui.add_enabled(enabled && !st.busy(), egui::Button::new(text).frame(current).fill(Palette::WIDGET));
            if b.clicked() {
                acts.step = Some(step);
            }
        }
        if let Some(job) = st.draft.job.filter(|_| st.step != Step::Job) {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(job.label()).color(Palette::TEXT_DIM));
            });
        }
    });
}

impl PromptState {
    fn has_any_note(&self) -> bool {
        self.draft.shots.iter().any(|s| !s.note.trim().is_empty()) || self.plan.is_some()
    }
}

fn job_step(ui: &mut Ui, st: &PromptState, acts: &mut Acts) {
    ui.label(RichText::new("What do you want to make?").font(theme::semibold(20.0)).color(Palette::TEXT));
    ui.add_space(12.0);
    let gap = 12.0;
    let w = ((ui.available_width() - gap) / 2.0).floor();
    for row in Job::all().chunks(2) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for job in row {
                job_card(ui, *job, w, st.draft.job == Some(*job), acts);
            }
        });
        ui.add_space(gap);
    }
}

fn job_card(ui: &mut Ui, job: Job, w: f32, current: bool, acts: &mut Acts) {
    let accent = theme::accent(ui.ctx());
    let stroke = if current { Stroke::new(2.0_f32, accent) } else { Stroke::new(1.0_f32, Palette::OUTLINE) };
    let shown = egui::Frame::new()
        .fill(if job.ready() { Palette::PANEL_BODY } else { Palette::SIDE })
        .stroke(stroke)
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(w - 32.0);
            ui.set_min_height(118.0);
            ui.vertical(|ui| {
                let title = if job.ready() { Palette::TEXT } else { Palette::TEXT_DIM };
                ui.label(RichText::new(job.label()).font(theme::semibold(16.5)).color(title));
                let needs = accent.gamma_multiply(if job.ready() { 1.0 } else { 0.6 });
                ui.label(RichText::new(job.needs()).color(needs));
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(job.hint()).color(Palette::TEXT_DIM)).wrap());
                if !job.ready() {
                    ui.add_space(2.0);
                    ui.label(RichText::new("Coming next").small().italics().color(Palette::TEXT_FAINT));
                }
            });
        });
    let r = shown.response.interact(egui::Sense::click());
    if job.ready() && r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
        acts.job = Some(job);
    }
}

fn inputs_step(ui: &mut Ui, st: &mut PromptState, now: f64, bonsai: &str, acts: &mut Acts) {
    // Video.
    card(ui, "The video", |ui| {
        let current = st.draft.video.clone();
        let names: Vec<(PathBuf, String, usize)> =
            st.videos().iter().map(|s| (s.video.clone(), file_name(&s.video), s.shots.len())).collect();
        ui.horizontal(|ui| {
            let label = current.as_deref().map_or_else(|| "Pick a watched video".to_string(), file_name);
            egui::ComboBox::from_id_salt("prompt-video")
                .width(ui.available_width() - 190.0)
                .selected_text(label)
                .show_ui(ui, |ui| {
                    if names.is_empty() {
                        ui.label(RichText::new("The Watch page has watched no video yet.").color(Palette::TEXT_DIM));
                    }
                    for (path, name, n) in &names {
                        let text = format!("{name}  ·  {n} shot{}", if *n == 1 { "" } else { "s" });
                        if ui.selectable_label(current.as_ref() == Some(path), text).clicked() {
                            acts.video = Some(path.clone());
                        }
                    }
                });
            if ui.button(format!("{} Other video...", icons::FOLDER)).on_hover_text("Or drop a video here").clicked() {
                acts.choose_video = true;
            }
            if widgets::icon_button(ui, icons::RESTART, "Look again for the Watch page's texts").clicked() {
                acts.refresh = true;
            }
        });
        if current.is_some() {
            if st.draft.shots.is_empty() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} Not watched yet.", icons::WARN)).color(Palette::WARN));
                    if ui.button(format!("{} Watch it", icons::WATCH)).clicked() {
                        acts.watch_it = true;
                    }
                });
                ui.label(
                    RichText::new("The Watch page writes what happens in every shot; come back when it is done.")
                        .small()
                        .color(Palette::TEXT_DIM),
                );
            } else {
                let shots = &st.draft.shots;
                let (start, length) = prompt_job::span(shots).unwrap_or((0.0, 0.0));
                let d = bh3::video::suggested_duration(length);
                let clip = match prompt_job::too_short(shots) {
                    Some(_) => "too short for a clip".to_string(),
                    None => format!("a {d} s clip (real {} s)", bh3::lengths::format_real(d as f32)),
                };
                let text = format!(
                    "{} watched shot{} · {:.2} to {:.2} s → {clip}",
                    shots.len(),
                    if shots.len() == 1 { "" } else { "s" },
                    start,
                    start + length,
                );
                ui.label(RichText::new(text).color(Palette::TEXT_DIM));
            }
        }
    });
    ui.add_space(10.0);
    // Her picture.
    card(ui, "Her picture", |ui| {
        ui.horizontal_top(|ui| {
            match &st.draft.image {
                Some(path) => {
                    ui.add(
                        egui::Image::new(util::file_uri(path))
                            .max_height(170.0)
                            .max_width(170.0)
                            .corner_radius(CornerRadius::same(8)),
                    );
                }
                None => {
                    let (rect, r) = ui.allocate_exact_size(egui::vec2(130.0, 170.0), egui::Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::same(8), Palette::INPUT);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        format!("{}\nChoose or drop", icons::IMAGE),
                        theme::semibold(13.0),
                        Palette::TEXT_FAINT,
                    );
                    if r.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        acts.choose_image = true;
                    }
                }
            }
            ui.vertical(|ui| {
                if let Some(path) = &st.draft.image {
                    ui.label(RichText::new(file_name(path)).strong());
                }
                ui.horizontal(|ui| {
                    if ui.button(format!("{} Choose...", icons::FOLDER)).clicked() {
                        acts.choose_image = true;
                    }
                    if st.draft.image.is_some() && st.describe.is_none() {
                        let label = if st.draft.her.trim().is_empty() { "Describe" } else { "Describe again" };
                        if ui.button(format!("{} {label}", icons::RESTART)).clicked() {
                            acts.describe = true;
                        }
                    }
                });
                if let Some((_, since)) = st.describe {
                    ui.horizontal(|ui| {
                        ui.add(egui::Spinner::new().size(12.0));
                        ui.label(
                            RichText::new(format!("Bonsai is describing her and her place... {:.0} s", now - since))
                                .color(Palette::TEXT_DIM),
                        );
                    });
                } else if !st.draft.her.trim().is_empty() {
                    let mine = !st.draft.her_may_auto();
                    let note = if mine { "your words" } else { "written by Bonsai - edit freely" };
                    ui.label(RichText::new(format!("{} Described ({note})", icons::CHECK)).color(Palette::OK));
                }
                if st.draft.image.is_some() {
                    let edit = TextEdit::multiline(&mut st.draft.her)
                        .desired_rows(5)
                        .desired_width(f32::INFINITY)
                        .hint_text("Her look, her clothes and the place she is in.");
                    if ui.add(edit).changed() {
                        acts.edited = true;
                    }
                }
            });
        });
    });
    ui.add_space(10.0);
    // Which prompt.
    card(ui, "Which prompt", |ui| {
        let options: Vec<(Form, &str)> = Form::all().iter().map(|f| (*f, f.label())).collect();
        if widgets::enum_buttons(ui, &mut st.draft.form, &options) {
            acts.edited = true;
        }
        ui.label(RichText::new(st.draft.form.hint()).color(Palette::TEXT_DIM));
        if st.draft.form.r2v() {
            ui.label(
                RichText::new("The r2v prompt also comes without the video and as one clip per cut.")
                    .small()
                    .color(Palette::TEXT_FAINT),
            );
        }
    });
    ui.add_space(14.0);
    let missing = st.inputs_missing();
    let label = if st.has_notes() { "Plan again" } else { "Plan it" };
    if widgets::primary_button(ui, &format!("{} {label}", icons::ARROW_RIGHT), missing.is_none()).clicked() {
        acts.plan_all = true;
    }
    if st.has_notes() && missing.is_none() && ui.button("Keep the plan I have").clicked() {
        acts.step = Some(Step::Plan);
    }
    let line = missing.unwrap_or_else(|| {
        format!(
            "Bonsai rewrites each of the {} shots for her (about 30 s each), then you check it.",
            st.draft.shots.len()
        )
    });
    ui.label(RichText::new(line).color(Palette::TEXT_DIM));
    if !bonsai.is_empty() {
        ui.label(RichText::new(bonsai).small().color(Palette::TEXT_FAINT));
    }
}

fn plan_step(ui: &mut Ui, st: &mut PromptState, now: f64, bonsai: &str, acts: &mut Acts) {
    ui.label(RichText::new("What she does, shot by shot").font(theme::semibold(20.0)).color(Palette::TEXT));
    ui.label(
        RichText::new(
            "Each shot of the video, rewritten for her: every movement and time kept, the other woman's looks and place \
             left out. Change anything before the prompt is written.",
        )
        .color(Palette::TEXT_DIM),
    );
    ui.add_space(8.0);
    if let Some(run) = &st.plan {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(14.0));
            let at = run.ask.map_or(run.done, |(_, k)| k);
            let shot = st.draft.shots.get(at).map_or(0, |s| s.shot);
            ui.label(
                RichText::new(format!(
                    "Writing shot {shot} ({} of {}) · {:.0} s",
                    run.done + 1,
                    run.total,
                    now - run.started
                ))
                .color(Palette::TEXT),
            );
            if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        });
        if !bonsai.is_empty() {
            ui.label(RichText::new(bonsai).small().color(Palette::TEXT_FAINT));
        }
    }
    if let Some(e) = &st.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
    }
    let asking = st.plan.as_ref().and_then(|r| r.ask.map(|(_, k)| (k, r.live.clone())));
    let busy = st.busy();
    let n = st.draft.shots.len();
    for (k, shot) in st.draft.shots.iter_mut().enumerate() {
        ui.add_space(8.0);
        let live = asking.as_ref().filter(|(at, _)| *at == k).map(|(_, l)| l.as_str());
        shot_card(ui, k, n, shot, live, busy, acts);
    }
    ui.add_space(14.0);
    let ready = !busy && st.has_notes();
    let form = st.draft.form;
    if widgets::primary_button(ui, &format!("{} Write the {} prompt", icons::WRITE, short_form(form)), ready).clicked()
    {
        acts.write = true;
    }
    if !ready && !busy {
        ui.label(RichText::new("Every shot needs its text first.").color(Palette::TEXT_DIM));
    }
}

fn shot_card(ui: &mut Ui, k: usize, n: usize, shot: &mut Shot, live: Option<&str>, busy: bool, acts: &mut Acts) {
    widgets::card_frame().inner_margin(Margin::same(12)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let title = format!("Shot {} of {n}", k + 1);
            ui.label(RichText::new(title).font(theme::semibold(14.5)).color(Palette::TEXT));
            let times = format!("{:.2} - {:.2} s of the video (its shot {})", shot.start_s, shot.end_s, shot.shot);
            ui.label(RichText::new(times).color(Palette::TEXT_DIM));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let redo = ui.add_enabled(!busy, egui::Button::new(format!("{} Redo", icons::RESTART)));
                if redo.on_hover_text("Bonsai writes this shot again (your edits go)").clicked() {
                    acts.redo = Some(k);
                }
            });
        });
        match live {
            Some(text) => {
                let shown = if text.trim().is_empty() { "Bonsai is reading the shot..." } else { text };
                ui.label(RichText::new(shown).color(Palette::TEXT_DIM));
            }
            None => {
                let edit = TextEdit::multiline(&mut shot.note)
                    .desired_rows(4)
                    .desired_width(f32::INFINITY)
                    .hint_text("Not written yet.");
                if ui.add_enabled(!busy, edit).changed() {
                    acts.edited = true;
                }
            }
        }
        egui::CollapsingHeader::new(RichText::new("What the Watch page saw").small().color(Palette::TEXT_DIM))
            .id_salt(("prompt-watched", k))
            .show(ui, |ui| {
                ui.label(RichText::new(&shot.watched).small().color(Palette::TEXT_DIM));
            });
    });
}

fn prompt_step(ui: &mut Ui, st: &mut PromptState, now: f64, acts: &mut Acts) {
    if let Some((_, since, form)) = st.write {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0));
            ui.label(
                RichText::new(format!("Writing the {} prompt... {:.0} s", short_form(form), now - since))
                    .font(theme::semibold(15.0)),
            );
            if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        });
        ui.label(
            RichText::new("r2v is written part by part: her subject line, then every shot, then the rest.")
                .small()
                .color(Palette::TEXT_DIM),
        );
        return;
    }
    if let Some(e) = &st.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
    }
    let form = st.draft.prompt_form.unwrap_or(st.draft.form);
    let prompt = st.draft.prompt.clone();
    if prompt.trim().is_empty() {
        ui.label(RichText::new("No prompt yet.").color(Palette::TEXT_DIM));
        return;
    }
    // The forms of an r2v prompt with the video.
    let with_video = form == Form::R2vVideo || (form.r2v() && variants::uses_video(&prompt));
    let without = with_video.then(|| variants::without_video(&prompt)).flatten();
    let cuts = with_video.then(|| variants::single_takes(&prompt, CLIP_S, &[])).flatten().unwrap_or_default();
    let mut tabs: Vec<(OutTab, String)> = vec![(OutTab::Main, short_form(form).to_string())];
    if with_video {
        tabs[0].1 = "r2v with the video".into();
        if without.is_some() {
            tabs.push((OutTab::Pictures, "r2v without the video".into()));
        }
        if !cuts.is_empty() {
            tabs.push((OutTab::Cuts, format!("{} cut prompts", cuts.len())));
        }
        // Asked for without the video: show that one first.
        if form == Form::R2vPictures && st.tab == OutTab::Main && without.is_some() {
            st.tab = OutTab::Pictures;
        }
    }
    if !tabs.iter().any(|(t, _)| *t == st.tab) {
        st.tab = OutTab::Main;
    }
    ui.horizontal(|ui| {
        let options: Vec<(OutTab, &str)> = tabs.iter().map(|(t, s)| (*t, s.as_str())).collect();
        widgets::enum_buttons(ui, &mut st.tab, &options);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button(format!("{} Write again", icons::RESTART)).clicked() {
                acts.write = true;
            }
            if ui.button(format!("{} Back to the plan", icons::LEFT)).clicked() {
                acts.step = Some(Step::Plan);
            }
        });
    });
    ui.add_space(8.0);
    comfy_line(ui, st, form, st.tab);
    ui.add_space(8.0);
    match st.tab {
        OutTab::Main => {
            ui.horizontal(|ui| {
                if widgets::copy_button(ui, &st.draft.prompt, "Copy") {
                    acts.edited = false;
                }
                if let Some(report) = &st.lint {
                    let color = if report.errors() > 0 {
                        Palette::ERR
                    } else if report.warnings() > 0 {
                        Palette::WARN
                    } else {
                        Palette::OK
                    };
                    widgets::score_ring(ui, report.score, color, 26.0);
                    let text = format!(
                        "{} words · {} error{}, {} warning{}",
                        report.word_count,
                        report.errors(),
                        if report.errors() == 1 { "" } else { "s" },
                        report.warnings(),
                        if report.warnings() == 1 { "" } else { "s" }
                    );
                    ui.label(RichText::new(text).color(Palette::TEXT_DIM));
                }
            });
            prompt_box(ui, &mut st.draft.prompt, "prompt-main", acts);
            if let Some(report) = st.lint.as_ref().filter(|r| !r.issues.is_empty()) {
                egui::CollapsingHeader::new(format!("The check ({} notes)", report.issues.len()))
                    .id_salt("prompt-check")
                    .show(ui, |ui| {
                        for issue in &report.issues {
                            let color = widgets::severity_color(issue.severity);
                            ui.label(RichText::new(format!("• {}", issue.message)).color(color));
                        }
                    });
            }
        }
        OutTab::Pictures => {
            let mut text = without.unwrap_or_default();
            widgets::copy_button(ui, &text, "Copy");
            prompt_box(ui, &mut text, "prompt-pictures", &mut Acts::default());
        }
        OutTab::Cuts => {
            for (i, cut) in cuts.iter().enumerate() {
                ui.horizontal(|ui| {
                    widgets::copy_button(ui, cut, &format!("Copy cut {}", i + 1));
                    let head = cut.lines().find(|l| l.contains("shot ")).unwrap_or("").trim();
                    ui.add(egui::Label::new(RichText::new(head).small().color(Palette::TEXT_DIM)).truncate());
                });
            }
            ui.label(
                RichText::new(format!(
                    "Each cut is a single take of {CLIP_S} s with her picture only: render them one by one and join."
                ))
                .small()
                .color(Palette::TEXT_FAINT),
            );
        }
    }
}

fn prompt_box(ui: &mut Ui, text: &mut String, id: &str, acts: &mut Acts) {
    let accent = theme::accent(ui.ctx());
    let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
        let mut job = widgets::prompt_layout(s, egui::FontId::monospace(12.5), accent);
        job.wrap.max_width = wrap;
        ui.fonts(|f| f.layout_job(job))
    };
    let edit = TextEdit::multiline(text)
        .id_salt(id)
        .desired_width(f32::INFINITY)
        .desired_rows(24)
        .font(egui::TextStyle::Monospace)
        .layouter(&mut layouter);
    if ui.add(edit).changed() {
        acts.edited = true;
    }
}

/// What ComfyUI needs for the prompt shown.
fn comfy_line(ui: &mut Ui, st: &PromptState, form: Form, tab: OutTab) {
    let Some((start, length)) = prompt_job::span(&st.draft.shots) else { return };
    let d = bh3::video::suggested_duration(length);
    let real = bh3::lengths::format_real(d as f32);
    let her = st.draft.image.as_deref().map_or_else(|| "her picture".into(), file_name);
    let video = st.draft.video.as_deref().map_or_else(|| "the video".into(), file_name);
    let mut parts = vec![];
    match (form, tab) {
        (Form::F2v, _) => parts.push(format!("f2v · duration {d} s (real {real} s) · first frame: {her}")),
        (_, OutTab::Cuts) => parts.push(format!("r2v · {CLIP_S} s per cut · Picture 1: {her} · no video")),
        (_, OutTab::Pictures) => {
            parts.push(format!("r2v · duration {d} s (real {real} s) · Picture 1: {her} · no video"))
        }
        _ => {
            parts.push(format!(
                "r2v motion transfer · duration {d} s (real {real} s) · Picture 1: {her} · Video 1: {video}"
            ));
            let end = start + bh3::lengths::real_seconds(d as f32);
            if start > 0.05 {
                parts.push(format!("Cut the video to {start:.2} - {end:.2} s first (Convert page)."));
            }
        }
    }
    egui::Frame::new()
        .fill(Palette::INPUT)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("In ComfyUI: {}", parts.join(" "))).color(Palette::TEXT_DIM));
        });
}

fn card(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui)) {
    widgets::card_frame().inner_margin(Margin::same(14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(title).font(theme::semibold(15.5)).color(Palette::TEXT));
        ui.add_space(6.0);
        add(ui);
    });
}

fn short_form(form: Form) -> &'static str {
    match form {
        Form::R2vVideo => "r2v",
        Form::R2vPictures => "r2v",
        Form::F2v => "f2v",
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned())
}

fn apply(app: &mut AppState, ctx: &egui::Context, acts: Acts) {
    let now = app.time;
    if let Some(job) = acts.job {
        app.prompt.draft.job = Some(job);
        app.prompt.step = Step::Inputs;
        app.prompt.touch(now);
    }
    if let Some(step) = acts.step {
        app.prompt.step = step;
    }
    if acts.refresh {
        app.prompt.videos = None;
        app.prompt.reload_shots();
    }
    if acts.choose_video {
        if let Some(path) = video_panel::pick_video(app.prompt.draft.video.as_deref()) {
            app.prompt.set_video(path);
            app.prompt.touch(now);
        }
    }
    if let Some(path) = acts.video {
        app.prompt.set_video(path);
        app.prompt.touch(now);
    }
    if acts.watch_it {
        if let Some(video) = app.prompt.draft.video.clone() {
            super::watch_ws::open_video(app, video, ctx);
            app.workspace = Workspace::Watch;
        }
    }
    if acts.choose_image {
        let start = app.prompt.draft.image.as_deref().and_then(Path::parent).map(Path::to_path_buf);
        let filter = &util::IMAGE_EXTENSIONS;
        if let Some(path) = util::pick_file("Her picture", "Pictures", filter, start.as_deref()) {
            acts_image(app, path);
        }
    }
    if let Some(path) = acts.image {
        acts_image(app, path);
    }
    if acts.describe {
        start_describe(app, false);
    }
    if acts.edited {
        app.prompt.touch(now);
    }
    if acts.stop {
        stop(app);
    }
    if acts.plan_all {
        start_plan(app, None);
    }
    if let Some(k) = acts.redo {
        start_plan(app, Some(k));
    }
    if acts.write {
        start_write(app);
    }
}

fn acts_image(app: &mut AppState, path: PathBuf) {
    app.prompt.set_image(path);
    app.prompt.touch(app.time);
    if app.prompt.draft.her.trim().is_empty() {
        start_describe(app, true);
    }
}

/// Bonsai starts when it is off and does not start by itself (the user's click).
fn wake_bonsai(app: &AppState) {
    let stopped = matches!(app.status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !app.config.auto_start && app.status.install_ok {
        app.send(Command::StartServer);
    }
}

fn start_describe(app: &mut AppState, use_cache: bool) {
    let Some(image) = app.prompt.draft.image.clone() else { return };
    if app.prompt.describe.is_some() {
        return;
    }
    wake_bonsai(app);
    let id =
        app.submit(JobKind::Describe { image, role: RefRole::PersonAndPlace, use_cache, look: Default::default() });
    app.prompt.describe = Some((id, app.time));
}

/// Plan every shot (Bonsai's notes replaced, the user's kept unless `only` names the shot).
fn start_plan(app: &mut AppState, only: Option<usize>) {
    let st = &mut app.prompt;
    if st.busy() {
        return;
    }
    let queue: Vec<usize> = match only {
        Some(k) => vec![k],
        None => (0..st.draft.shots.len()).collect(),
    };
    if queue.is_empty() {
        return;
    }
    for &k in &queue {
        if let Some(s) = st.draft.shots.get_mut(k) {
            if only.is_some() || s.may_replan() {
                s.note.clear();
                s.auto_note = None;
            }
        }
    }
    let queue: Vec<usize> = queue.into_iter().filter(|&k| st.draft.shots[k].note.trim().is_empty()).collect();
    st.error = None;
    st.step = Step::Plan;
    st.draft.prompt.clear();
    st.lint = None;
    let total = queue.len();
    st.plan = Some(PlanRun { queue, ask: None, live: String::new(), started: app.time, done: 0, total });
    wake_bonsai(app);
}

/// Send the next shot's request when none is on its way (or finish).
fn drive_plan(app: &mut AppState) {
    let st = &mut app.prompt;
    let Some(run) = st.plan.as_mut() else { return };
    if run.ask.is_some() {
        return;
    }
    let Some(k) = (!run.queue.is_empty()).then(|| run.queue.remove(0)) else {
        st.plan = None;
        st.touch(app.time);
        return;
    };
    let offset = prompt_job::span(&st.draft.shots).map_or(0.0, |(start, _)| start);
    let n = st.draft.shots.len();
    let messages = prompt_job::adapt_messages(&st.draft.her, &st.draft.shots[k], k, n, offset);
    let id = app.submit(JobKind::Chat { messages, params: prompt_job::adapt_params() });
    if let Some(run) = app.prompt.plan.as_mut() {
        run.ask = Some((id, k));
        run.live.clear();
    }
}

fn start_write(app: &mut AppState) {
    let st = &mut app.prompt;
    if st.busy() {
        return;
    }
    let (Some(video), Some(image)) = (st.draft.video.clone(), st.draft.image.clone()) else { return };
    let form = st.draft.form;
    let spec = match form {
        Form::F2v => prompt_job::f2v_spec(&st.draft.her, Some(&image), &st.draft.shots),
        _ => prompt_job::r2v_spec(&video, &st.draft.her, Some(&image), &st.draft.shots),
    };
    let Some(spec) = spec else {
        st.error = Some("The shots do not make one clip.".into());
        return;
    };
    let mut job = match WriteJob::from_spec(&spec, app.config.writer_params.clone()) {
        Ok(job) => job,
        Err(e) => {
            st.error = Some(format!("{e:#}"));
            return;
        }
    };
    job.sections = true;
    job.save_history = app.config.save_history;
    wake_bonsai(app);
    let id = app.submit(JobKind::Write(job));
    let st = &mut app.prompt;
    st.error = None;
    st.write = Some((id, app.time, form));
    st.step = Step::Prompt;
    st.tab = OutTab::Main;
}

fn stop(app: &mut AppState) {
    let st = &mut app.prompt;
    let id = st.plan.as_ref().and_then(|r| r.ask.map(|(id, _)| id)).or(st.write.map(|(id, ..)| id));
    st.plan = None;
    st.write = None;
    if let Some(id) = id {
        app.cancel(id);
    }
}

pub fn on_event(app: &mut AppState, ev: &Event) {
    let now = app.time;
    let st = &mut app.prompt;
    if let Some((describe_id, _)) = st.describe {
        match ev {
            Event::DescribeDone { id, outcome } if *id == describe_id => {
                st.describe = None;
                if st.draft.her_may_auto() && st.draft.image.as_deref() == Some(outcome.path.as_path()) {
                    st.draft.her = outcome.description.clone();
                    st.draft.her_auto = Some(outcome.description.clone());
                    st.touch(now);
                }
                return;
            }
            Event::JobFailed { id, error } if *id == describe_id => {
                st.describe = None;
                st.error = Some(format!("Bonsai could not describe her picture: {error}"));
                return;
            }
            Event::JobCancelled(id) if *id == describe_id => {
                st.describe = None;
                return;
            }
            _ => {}
        }
    }
    if let Some((ask_id, k)) = st.plan.as_ref().and_then(|r| r.ask) {
        match ev {
            Event::JobDelta { id, content, .. } if *id == ask_id => {
                if let Some(run) = st.plan.as_mut() {
                    run.live.push_str(content);
                }
            }
            Event::ChatDone { id, result } if *id == ask_id => {
                let note = prompt_job::clean_note(&result.content);
                if let Some(run) = st.plan.as_mut() {
                    run.ask = None;
                    run.done += 1;
                }
                if note.is_empty() {
                    st.plan = None;
                    st.error = Some(format!("Bonsai gave no text for shot {}: Redo it.", k + 1));
                } else if let Some(s) = st.draft.shots.get_mut(k) {
                    s.note = note.clone();
                    s.auto_note = Some(note);
                }
                if result.finish_reason == "length" {
                    st.error = Some(format!("Shot {}'s text hit the token limit and may end mid-sentence.", k + 1));
                }
                st.touch(now);
            }
            Event::JobFailed { id, error } if *id == ask_id => {
                st.plan = None;
                st.error = Some(format!("Bonsai could not answer: {error}"));
            }
            Event::JobCancelled(id) if *id == ask_id => st.plan = None,
            _ => {}
        }
    }
    if let Some((write_id, _, form)) = st.write {
        match ev {
            Event::WriteDone { id, outcome } if *id == write_id => {
                st.write = None;
                st.draft.prompt = outcome.prompt.clone();
                st.draft.prompt_form = Some(form);
                st.lint = Some(outcome.lint.clone());
                st.touch(now);
            }
            Event::JobFailed { id, error } if *id == write_id => {
                st.write = None;
                st.error = Some(format!("The prompt could not be written: {error}"));
            }
            Event::JobCancelled(id) if *id == write_id => st.write = None,
            _ => {}
        }
    }
}
