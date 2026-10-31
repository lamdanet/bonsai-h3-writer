//! The layout of the Motion and Write pages (each on its own `WriteState`).
//!
//! - Top: the steps and one button that does what is missing - starts Bonsai when asked,
//!   describes the pictures (and the video's shots) that have no text yet - and then writes
//!   ([`run_pipeline`]). Write also has its mode, Templates and Writing settings there.
//! - Left: the inputs. Motion: her picture, the video and its shots, LoRAs, notes. Write: the form
//!   (what happens first, then the pictures, look, dialogue, LoRAs, notes) or its own wording.
//! - Right: Motion shows the prompt as tabs - with the video, without it, one clip per shot - each
//!   with its score and Copy, and what ComfyUI needs; Write shows its prompt. Below: the check
//!   (Write: also the checklist).

use std::hash::{Hash, Hasher};

use super::*;

/// The output tabs.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub(super) enum MotionTab {
    #[default]
    WithVideo,
    WithoutVideo,
    Clips,
}

/// One single-take clip of a shot ([`variants::single_takes`]).
pub(super) struct Clip {
    pub start_s: f32,
    pub end_s: f32,
    pub text: String,
    pub report: LintReport,
}

/// The prompt's other forms, made once per prompt and clip length (not on every frame).
pub(super) struct FormsCache {
    key: u64,
    pub without: Option<(String, LintReport)>,
    pub clips: Vec<Clip>,
}

/// Shoes offered when her picture shows no feet (written into the notes).
const SHOES: [&str; 4] = ["white high heels", "black high heels", "white sneakers", "barefoot"];

/// The whole page (the central area of the window).
#[allow(clippy::too_many_arguments)]
pub(super) fn page(
    ui: &mut Ui,
    ws: &mut WriteState,
    loras: &mut LoraLibrary,
    config: &mut AppConfig,
    library: &Library,
    status: &StatusSnapshot,
    view: &View,
    acts: &mut Actions,
) {
    let id = if ws.motion { "motion" } else { "write" };
    egui::TopBottomPanel::top(format!("{id}-steps"))
        .frame(egui::Frame::new().fill(Palette::HEADER).inner_margin(Margin::symmetric(12, 8)))
        .show_separator_line(false)
        .show_inside(ui, |ui| top_bar(ui, ws, config, library, status, view, acts));
    // Two columns split by a handle; each is clipped, so wide content can not push the other.
    let full = ui.available_rect_before_wrap();
    let split = if ws.forms.split > 0.0 { ws.forms.split } else { FormsView::DEFAULT_SPLIT }.clamp(0.30, 0.60);
    // Never negative or wider than the page (the first frame after a start has no window size yet).
    let left_w = (full.width() * split).round().max(320.0).min(full.width() - 360.0).max(0.0);
    let left = Rect::from_min_max(full.min, egui::pos2(full.min.x + left_w, full.max.y));
    let handle = Rect::from_min_max(egui::pos2(left.max.x, full.min.y), egui::pos2(left.max.x + 5.0, full.max.y));
    let right = Rect::from_min_max(egui::pos2(handle.max.x, full.min.y), full.max);
    ui.painter().rect_filled(left, CornerRadius::ZERO, Palette::REGION);
    ui.painter().rect_filled(right, CornerRadius::ZERO, Palette::REGION);
    let mut lui = ui.new_child(egui::UiBuilder::new().id_salt((id, "inputs")).max_rect(left));
    lui.set_clip_rect(left.intersect(ui.clip_rect()));
    match ws.motion {
        true => inputs(&mut lui, ws, loras, view.now, acts),
        false => write_inputs(&mut lui, ws, loras, view.now, acts),
    }
    let drag = ui.interact(handle, ui.id().with((id, "split")), Sense::drag());
    let line = if drag.hovered() || drag.dragged() { theme::accent(ui.ctx()) } else { Palette::GAP };
    ui.painter().rect_filled(handle.shrink2(egui::vec2(1.5, 0.0)), CornerRadius::ZERO, line);
    if drag.dragged() {
        ws.forms.split = ((left_w + drag.drag_delta().x) / full.width()).clamp(0.30, 0.60);
    }
    drag.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
    let mut rui = ui.new_child(egui::UiBuilder::new().id_salt((id, "outputs")).max_rect(right));
    rui.set_clip_rect(right.intersect(ui.clip_rect()));
    match ws.motion {
        true => outputs(&mut rui, ws, config, view, acts),
        false => write_outputs(&mut rui, ws, config, library, view, acts),
    }
    ui.allocate_rect(full, Sense::hover());
}

// ---------------------------------------------------------------------------------------------
// Steps and the main button
// ---------------------------------------------------------------------------------------------

/// What the main button would do.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Run {
    /// Bonsai is stopped and does not start by itself: start it, then the rest.
    StartAndWrite,
    /// Pictures or shots have no text yet: describe them, then write.
    DescribeAndWrite,
    Write,
    WriteAgain,
}

fn run_kind(ws: &WriteState, config: &AppConfig, status: &StatusSnapshot) -> Run {
    let stopped = matches!(status.state, ServerState::Stopped | ServerState::Failed(_));
    if stopped && !config.auto_start && status.install_ok {
        Run::StartAndWrite
    } else if !missing_texts(ws).is_empty() {
        Run::DescribeAndWrite
    } else if !ws.prompt.trim().is_empty() {
        Run::WriteAgain
    } else {
        Run::Write
    }
}

/// What the page still needs before it can write (`None`: nothing).
pub(super) fn page_missing(ws: &WriteState) -> Option<String> {
    if ws.motion {
        return motion_missing(&ws.spec).map(str::to_string);
    }
    if ws.sends_text() {
        let blanks = request::template_blanks(&ws.text);
        if ws.text.trim().is_empty() {
            return Some("Type your request, or go back to the form".to_string());
        }
        if !blanks.is_empty() {
            return Some(request::blanks_message(&blanks));
        }
        return None;
    }
    let pictures = ws.spec.refs.iter().any(|r| r.image_path.is_some() || !r.description.trim().is_empty());
    (ws.spec.action.trim().is_empty() && !pictures)
        .then(|| "Say what happens (left), and add a picture of each person if you have one".to_string())
}

/// What has no text yet: the pictures and the shots inside the clip.
fn missing_texts(ws: &WriteState) -> Vec<&'static str> {
    let mut out = Vec::new();
    if ws.spec.refs.iter().any(|r| r.image_path.is_some() && !r.send_image && r.description.trim().is_empty()) {
        out.push("the pictures");
    }
    if shot_counts(ws).1 > shot_counts(ws).0 {
        out.push("the shots");
    }
    out
}

/// (shots with text, shots) of the video inside the clip's length.
fn shot_counts(ws: &WriteState) -> (usize, usize) {
    // The video the page sends (Write sends none, even with one left in an old draft).
    if !ws.motion {
        return (0, 0);
    }
    let Some(v) = ws.spec.video.as_ref().filter(|v| v.path.is_some()) else { return (0, 0) };
    let real = lengths::real_seconds(ws.spec.duration_s.max(1) as f32);
    let shots = v.shots_within(real);
    (shots.iter().filter(|s| !s.description.trim().is_empty()).count(), shots.len())
}

fn top_bar(
    ui: &mut Ui,
    ws: &mut WriteState,
    config: &mut AppConfig,
    library: &Library,
    status: &StatusSnapshot,
    view: &View,
    acts: &mut Actions,
) {
    let missing = page_missing(ws);
    let missing = missing.as_deref();
    let busy = ws.job.is_some() || ws.write_when_ready || ws.plan.busy();
    let run = run_kind(ws, config, status);
    // Write's tools take room: in a narrow window its steps get a row of their own.
    let own_row = !ws.motion && ui.available_width() < 1380.0;
    ui.horizontal(|ui| {
        let button_w = 236.0;
        let tools_w = if ws.motion { 110.0 } else { 440.0 };
        let chips_w = (ui.available_width() - button_w - tools_w - 12.0).max(120.0);
        if !own_row {
            ui.allocate_ui_with_layout(egui::vec2(chips_w, 30.0), Layout::left_to_right(Align::Center), |ui| {
                ui.horizontal_wrapped(|ui| match ws.motion {
                    true => step_chips(ui, ws, view),
                    false => write_chips(ui, ws, view),
                });
            });
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.allocate_ui(egui::vec2(button_w, 34.0), |ui| {
                if busy {
                    let cancel =
                        egui::Button::new(format!("{} Cancel (Esc)", icons::STOP)).min_size(egui::vec2(button_w, 34.0));
                    let cancelling = ws.job.as_ref().is_some_and(|j| j.cancel_requested);
                    if ui
                        .add_enabled(!cancelling, cancel)
                        .on_hover_text("Stop: nothing more is described or written")
                        .clicked()
                    {
                        acts.cancel = true;
                        acts.stop_pipeline = true;
                    }
                } else {
                    // Both pages plan first; with a plan shown the button writes from it.
                    let plans = !ws.plan.ready();
                    let label = match (run, plans) {
                        (Run::StartAndWrite, true) => "Start Bonsai and plan",
                        (Run::StartAndWrite, false) => "Start Bonsai and write",
                        (Run::DescribeAndWrite, true) => "Describe and plan",
                        (_, true) => "Plan the clip",
                        (_, false) => "Write with this plan",
                    };
                    let enabled = missing.is_none() && (view.can_run || run == Run::StartAndWrite);
                    let tip = match run {
                        Run::StartAndWrite => {
                            "Start Bonsai (~7.7 GB of graphics memory: close ComfyUI first), describe what has no text \
                             yet, then write the prompt with the video, without it and one clip per shot (Ctrl+Enter)"
                        }
                        Run::DescribeAndWrite => {
                            "Bonsai describes what has no text yet (~18 s a picture, ~35 s a shot), then writes the \
                             prompt (Ctrl+Enter)"
                        }
                        _ if plans && ws.motion => {
                            "Bonsai first goes through the shots: what it understood, each shot's camera and what she \
                             does in her own place and clothes, what will not fit; you change them, then it writes \
                             (Ctrl+Enter)"
                        }
                        _ if plans => {
                            "Bonsai first says what it understood, works your action out into options and suggests a \
                             camera; you choose or change them, then it writes (Ctrl+Enter)"
                        }
                        _ => "Write the H3 prompt with this plan's action and camera (Ctrl+Enter)",
                    };
                    let why = missing.map_or_else(
                        || view.hint.as_ref().map_or_else(String::new, |h| h.text.clone()),
                        str::to_string,
                    );
                    if widgets::primary_button(ui, label, enabled)
                        .on_hover_text(tip)
                        .on_disabled_hover_text(why)
                        .clicked()
                    {
                        acts.start_pipeline = true;
                    }
                }
            });
            ui.add_space(4.0);
            let now = ui.add_enabled(!busy && missing.is_none(), egui::Button::new("Write now"));
            if now.on_hover_text("Skip the plan: write the prompt as it is").clicked() {
                acts.write_now = true;
            }
            if !ws.motion {
                ui.add_space(6.0);
                write_tools(ui, ws, config, library, acts);
            }
        });
    });
    if own_row {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| write_chips(ui, ws, view));
    }
    // What is going on, or what is missing, in one line.
    // With Bonsai stopped, what the GPU holds is other programs' (per-process numbers are often
    // missing on Windows).
    let stopped = matches!(status.state, ServerState::Stopped | ServerState::Failed(_));
    let others_mb = if stopped { status.gpu.as_ref().map_or(0, |g| g.mem_used_mb) } else { 0 };
    let gpu_busy = others_mb > config.vram_busy_mb;
    let line = if gpu_busy && !busy {
        Some((
            format!(
                "{} Other programs (ComfyUI?) hold {} of graphics memory: close ComfyUI before writing, Bonsai needs ~7.7 GB",
                icons::WARN,
                widgets::fmt_mb(others_mb)
            ),
            Palette::WARN,
        ))
    } else if ws.write_when_ready && ws.job.is_none() {
        Some((pipeline_status(ws, view.now), Palette::TEXT_DIM))
    } else if ws.plan.busy() {
        Some((
            "Bonsai is planning the clip: what it understood, options for the action and the camera".to_string(),
            Palette::TEXT_DIM,
        ))
    } else if let Some(job) = &ws.job {
        Some((job.status_text(view.now), Palette::TEXT_DIM))
    } else if let Some(text) = missing {
        Some((text.to_string(), Palette::TEXT_DIM))
    } else if let Some(undo) = &ws.undo {
        Some((undo.message.clone(), Palette::INFO))
    } else {
        view.hint
            .as_ref()
            .filter(|h| h.color != Palette::WARN || run != Run::StartAndWrite)
            .map(|h| (h.text.clone(), h.color))
    };
    if let Some((text, color)) = line {
        ui.horizontal(|ui| {
            if busy {
                ui.add(egui::Spinner::new().size(13.0).color(theme::accent(ui.ctx())));
            }
            if let Some(target) = view.hint.as_ref().and_then(|h| h.open).filter(|_| !busy) {
                if ui.small_button("Open").on_hover_text(format!("Go to {}", target.label())).clicked() {
                    acts.open = Some(target);
                }
            }
            ui.add(egui::Label::new(RichText::new(text).small().color(color)).truncate());
            if ws.undo.is_some() && !busy {
                if ui.small_button("Undo").clicked() {
                    acts.undo = true;
                }
                if ui.small_button(icons::CLOSE).on_hover_text("Hide").clicked() {
                    acts.dismiss_undo = true;
                }
            }
        });
    }
}

/// The four steps as chips: done (tick), running (spinner text) or to do.
fn step_chips(ui: &mut Ui, ws: &WriteState, view: &View) {
    ui.spacing_mut().item_spacing.x = 6.0;
    let picture = ws.spec.refs.iter().any(|r| r.image_path.is_some() || !r.description.trim().is_empty());
    let picture_text = ws.spec.refs.iter().any(|r| !r.description.trim().is_empty() || r.send_image);
    let describing_picture = ws.describing_ref().is_some();
    let no_place = motion_without_place(&ws.spec).is_some();
    let video = ws.spec.video.as_ref().filter(|v| v.path.is_some());
    let scanning = ws.video_work.scan.as_ref().is_some_and(|s| !s.stills_only);
    let (described, shots) = shot_counts(ws);
    let describing_shots = ws.video_work.live().count();
    let steps: [(String, Step); 5] = [
        (
            match (picture, describing_picture, no_place) {
                (false, ..) => "Her picture".to_string(),
                (_, true, _) => "Her picture: describing".to_string(),
                (_, _, true) => "Her picture: no place".to_string(),
                _ => "Her picture".to_string(),
            },
            match (picture, describing_picture, picture_text && !no_place) {
                (false, ..) => Step::Todo,
                (_, true, _) => Step::Running,
                (_, _, true) => Step::Done,
                _ => Step::Warn,
            },
        ),
        (
            match (video, scanning) {
                (None, _) => "Video".to_string(),
                (_, true) => "Video: finding shots".to_string(),
                (Some(_), false) => format!("Video · {}", plural(shots, "shot", "shots")),
            },
            match (video, scanning) {
                (None, _) => Step::Todo,
                (_, true) => Step::Running,
                _ => Step::Done,
            },
        ),
        (
            format!("Shot texts {described}/{shots}"),
            match (shots, describing_shots) {
                (0, _) => Step::Todo,
                (_, n) if n > 0 => Step::Running,
                _ if described == shots => Step::Done,
                _ => Step::Todo,
            },
        ),
        (
            if ws.plan.ready() { "Plan: check".to_string() } else { "Plan".to_string() },
            match (ws.plan.busy(), ws.plan.ready()) {
                (true, _) => Step::Running,
                (_, true) => Step::Warn,
                _ if ws.lint.is_some() || ws.job.is_some() => Step::Done,
                _ => Step::Todo,
            },
        ),
        (
            match (&ws.job, &ws.lint) {
                (Some(job), _) => format!("Prompt: {}", job.status_text(view.now).to_lowercase()),
                (None, Some(report)) => format!("Prompt · score {}", report.score),
                _ => "Prompt".to_string(),
            },
            match (&ws.job, &ws.lint) {
                (Some(_), _) => Step::Running,
                (None, Some(report)) if report.errors() == 0 => Step::Done,
                (None, Some(_)) => Step::Warn,
                _ => Step::Todo,
            },
        ),
    ];
    for (i, (text, step)) in steps.into_iter().enumerate() {
        if i > 0 {
            ui.label(RichText::new(icons::RIGHT).small().color(Palette::TEXT_FAINT));
        }
        let (icon, color) = match step {
            Step::Done => (icons::CHECK, Palette::OK),
            Step::Running => (icons::RESTART, theme::accent(ui.ctx())),
            Step::Warn => (icons::WARN, Palette::WARN),
            Step::Todo => (icons::CIRCLE, Palette::TEXT_DIM),
        };
        egui::Frame::new()
            .fill(Palette::WIDGET.gamma_multiply(0.6))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| ui.add(egui::Label::new(RichText::new(format!("{icon}  {text}")).color(color)).extend()));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Done,
    Running,
    Warn,
    Todo,
}

/// What the main button's run is waiting for.
fn pipeline_status(ws: &WriteState, now: f64) -> String {
    if let Some(name) = ws.describing_ref() {
        let then = if ws.motion { "then the shots, then it writes" } else { "then it writes" };
        return format!("Bonsai is describing the picture of {name}, {then}");
    }
    let n = ws.video_work.live().count();
    if n > 0 {
        let (done, all) = shot_counts(ws);
        let left = all.saturating_sub(done);
        let secs = left as u64 * 35;
        return format!(
            "Describing the shots: {done}/{all} done, about {} left, then it writes",
            widgets::fmt_secs(secs)
        );
    }
    let _ = now;
    "Waiting for Bonsai...".to_string()
}

/// The main button: clear old failures, start Bonsai when the button said so, and let
/// [`run_pipeline`] describe what is missing and write.
pub(super) fn start(app: &mut AppState) {
    let run = run_kind(&app.write, &app.config, &app.status);
    let ws = &mut app.write;
    ws.describe_notes.retain(|_, n| !matches!(n, DescribeNote::Failed(_)));
    ws.video_work.error = None;
    ws.write_when_ready = true;
    ws.pipeline_described = false;
    if run == Run::StartAndWrite {
        app.send(Command::StartServer);
    }
    run_pipeline(app);
}

/// Each frame while the main button's run is on: describe her picture, then the shots without
/// text (once), then write. A failed describe stops it with a message.
pub(super) fn run_pipeline(app: &mut AppState) {
    let ws = &app.write;
    if !ws.write_when_ready || ws.job.is_some() {
        return;
    }
    let failed = ws.describe_notes.values().find_map(|n| match n {
        DescribeNote::Failed(e) => Some(e.clone()),
        DescribeNote::Offer(_) => None,
    });
    if let Some(error) = failed.or_else(|| ws.video_work.error.clone()) {
        app.write.write_when_ready = false;
        app.toast(ToastKind::Error, format!("Stopped before writing: {error}"));
        return;
    }
    if ws.describing_ref().is_some() || ws.video_work.busy() {
        return;
    }
    let undescribed =
        ws.spec.refs.iter().position(|r| r.image_path.is_some() && !r.send_image && r.description.trim().is_empty());
    if let Some(index) = undescribed {
        start_describe(app, index, false);
        return;
    }
    let (described, shots) = shot_counts(ws);
    if described < shots {
        if ws.pipeline_described {
            app.write.write_when_ready = false;
            app.toast(ToastKind::Warn, "Some shots still have no text: describe them or type what happens");
            return;
        }
        app.write.pipeline_described = true;
        video_panel::describe_all(app, VideoSlot::Write, false, false);
        return;
    }
    app.write.write_when_ready = false;
    match app.write.goal {
        Goal::Write => submit(app),
        Goal::Plan => plan_ui::ask(app, false),
        Goal::Revise => plan_ui::ask(app, true),
    }
}

// ---------------------------------------------------------------------------------------------
// Inputs
// ---------------------------------------------------------------------------------------------

fn inputs(ui: &mut Ui, ws: &mut WriteState, loras: &mut LoraLibrary, now: f64, acts: &mut Actions) {
    let mut area = ScrollArea::vertical().id_salt("motion-inputs-scroll").auto_shrink([false, false]);
    if let Some(offset) = scroll_env() {
        area = area.vertical_scroll_offset(offset);
    }
    area.show(ui, |ui| {
        ui.add_space(6.0);
        let dv = DescribeView { now, jobs: &ws.describes, notes: &ws.describe_notes };
        let events = references_panel(ui, &mut ws.spec, &dv, true);
        give_place(&mut ws.spec, &events);
        acts.refs.extend(events);
        if let Some(index) = motion_without_place(&ws.spec) {
            if let Some(event) = place_notice(ui, &mut ws.spec.refs[index], index) {
                acts.refs.push(event);
            }
            ui.add_space(6.0);
        }
        if motion_without_shoes(&ws.spec) {
            shoes_picker(ui, &mut ws.spec.notes);
            ui.add_space(6.0);
        }
        let view = ws.video_work.view(now);
        let spec = &mut ws.spec;
        acts.video.extend(video_panel::video_panel(ui, &mut spec.video, &mut spec.duration_s, &view, true));
        let uses = lora_panel::uses_of(&ws.form_to_send());
        lora_panel::card(ui, loras, &mut ws.spec.loras, &uses, "motion", &mut acts.lora);
        let has_notes = !ws.spec.notes.trim().is_empty();
        widgets::panel(ui, "motion-notes", "Notes", has_notes, |ui| {
            ui.add(
                TextEdit::multiline(&mut ws.spec.notes)
                    .id_salt("motion-notes")
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .hint_text("Anything else for Bonsai, for every shot (e.g. her shoes)"),
            );
        });
        let warnings = motion_warnings(&ws.form_to_send());
        if !warnings.is_empty() {
            let title = format!("Warnings  ·  {}", warnings.len());
            widgets::panel(ui, "motion-warnings", &title, true, |ui| {
                for warning in &warnings {
                    icon_line(ui, icons::WARN, Palette::WARN, warning);
                }
            });
        }
        ui.add_space(8.0);
    });
}

/// `BH3_MOTION_SCROLL=<points>` (screenshots): Motion's inputs (and Write's plan) scrolled this far down.
pub(super) fn scroll_env() -> Option<f32> {
    static OFFSET: std::sync::OnceLock<Option<f32>> = std::sync::OnceLock::new();
    *OFFSET.get_or_init(|| std::env::var("BH3_MOTION_SCROLL").ok().and_then(|v| v.trim().parse().ok()))
}

/// Her feet are not in her picture: pick her shoes (they go into the notes), else a render takes
/// the video woman's bare feet.
fn shoes_picker(ui: &mut Ui, notes: &mut String) {
    egui::Frame::new()
        .fill(Palette::WARN.gamma_multiply(0.10))
        .stroke(Stroke::new(1.0_f32, Palette::WARN.gamma_multiply(0.40)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "{} Her feet are not in her picture. Her shoes? (else a render takes the video woman's bare feet)",
                    icons::WARN
                ))
                .color(Palette::WARN),
            );
            ui.horizontal_wrapped(|ui| {
                for shoes in SHOES {
                    if ui.button(shoes).on_hover_text("Goes into the notes; change it there").clicked() {
                        let sentence = match shoes {
                            "barefoot" => "She is barefoot.".to_string(),
                            s => format!("She wears {s}."),
                        };
                        if !notes.trim().is_empty() {
                            notes.push(' ');
                        }
                        notes.push_str(&sentence);
                    }
                }
            });
        });
}

/// The form's warnings that mean something on this page: no "action is empty" (the shots are
/// the action), no "has no description" (the main button describes) and no LoRA words (the LoRA
/// card says it).
fn motion_warnings(spec: &RequestSpec) -> Vec<String> {
    spec.warnings()
        .into_iter()
        .filter(|w| {
            !(w.contains("The action is empty")
                || w.contains("has no description")
                || w.contains("no trigger words")
                || w.contains("picture(s) sent to Bonsai"))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Outputs
// ---------------------------------------------------------------------------------------------

fn outputs(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig, view: &View, acts: &mut Actions) {
    if ws.plan.visible && !view.running {
        egui::Frame::new().inner_margin(Margin { left: 10, right: 6, top: 8, bottom: 6 }).show(ui, |ui| {
            plan_ui::view(ui, ws, view.now, acts);
        });
        return;
    }
    refresh_forms(ws, view.running);
    let clips = ws.forms.cache.as_ref().map_or(0, |c| c.clips.len());
    // Tabs and the tools of the shown form.
    egui::Frame::new().fill(Palette::HEADER).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let tabs = [
                (MotionTab::WithVideo, "With the video".to_string()),
                (MotionTab::WithoutVideo, "Without the video".to_string()),
                (MotionTab::Clips, format!("Cut prompts · {clips}")),
            ];
            for (tab, label) in tabs {
                let selected = ws.forms.tab == tab;
                let text = RichText::new(label).color(if selected { Palette::TEXT } else { Palette::TEXT_DIM });
                if ui.selectable_label(selected, text).clicked() {
                    ws.forms.tab = tab;
                }
            }
        });
        ui.add_space(2.0);
        ui.horizontal(|ui| tab_tools(ui, ws, view, acts));
    });
    egui::TopBottomPanel::bottom("motion-output-foot")
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 10, right: 6, top: 4, bottom: 6 }))
        .show_separator_line(true)
        .show_inside(ui, |ui| foot(ui, ws, view, acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 8, right: 2, top: 6, bottom: 4 }))
        .show_inside(ui, |ui| match ws.forms.tab {
            MotionTab::WithVideo if ws.forms.by_shot && !view.running => by_shot(ui, ws, config),
            MotionTab::WithVideo => {
                if config.show_reasoning && !ws.reasoning.trim().is_empty() {
                    steps_section(ui, ws, view.running);
                }
                prompt_editor(ui, ws, config.monospace_prompts, view.running);
            }
            MotionTab::WithoutVideo => without_tab(ui, ws, config, view),
            MotionTab::Clips => clips_tab(ui, ws, config, view, acts),
        });
}

/// Copy, score and words of the tab shown, then Save and the set saved last.
fn tab_tools(ui: &mut Ui, ws: &mut WriteState, view: &View, acts: &mut Actions) {
    let idle = !view.running;
    let has_prompt = !ws.prompt.trim().is_empty();
    if ws.forms.tab == MotionTab::WithVideo && ws.motion {
        for (by_shot, label, tip) in [
            (false, "Text", "The prompt as text: edit it here"),
            (true, "Shots", "Each [Shot N] beside the video's still of that shot, with the camera it asks for"),
        ] {
            if ui.selectable_label(ws.forms.by_shot == by_shot, label).on_hover_text(tip).clicked() {
                ws.forms.by_shot = by_shot;
            }
        }
        ui.add_space(6.0);
    }
    let (text, report) = match ws.forms.tab {
        MotionTab::WithVideo => (Some(ws.prompt.clone()), ws.lint.clone()),
        MotionTab::WithoutVideo => match ws.forms.cache.as_ref().and_then(|c| c.without.clone()) {
            Some((t, r)) => (Some(t), Some(r)),
            None => (None, None),
        },
        MotionTab::Clips => (None, None),
    };
    if let Some(text) = text.filter(|t| !t.trim().is_empty()) {
        let copy =
            ui.button(format!("{} Copy", icons::COPY)).on_hover_text("Copy this prompt for ComfyUI (Ctrl+Shift+C)");
        if copy.clicked() {
            let what = match ws.forms.tab {
                MotionTab::WithoutVideo => "The prompt without the video",
                _ => "The prompt",
            };
            acts.copy_form = Some((what.to_string(), text.clone()));
        }
        if let Some(report) = report.as_ref().filter(|_| idle) {
            widgets::badge(ui, &format!("score {}", report.score), score_color(report)).on_hover_text(report.summary());
        }
        ui.label(
            RichText::new(format!("{} words", thousands(word_count(&text) as u64))).small().color(Palette::TEXT_DIM),
        );
    }
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        let menu = ui.add_enabled_ui(has_prompt && idle, |ui| {
            ui.menu_button(format!("{} Save", icons::SAVE), |ui| {
                if ui.button("Save the set (all forms + README)").clicked() {
                    acts.save_set = true;
                    ui.close_menu();
                }
                if ui.button("Save the set in a folder...").clicked() {
                    acts.save_set_pick = true;
                    ui.close_menu();
                }
                if ui.button("Save this prompt as .txt...").clicked() {
                    acts.save_txt = true;
                    ui.close_menu();
                }
                if ui.button("Open the saved sets").clicked() {
                    acts.open_sets = true;
                    ui.close_menu();
                }
            })
        });
        menu.response.on_hover_text("Save the prompt in all its forms (a folder with a README), or as one .txt");
        if let Some(dir) = &ws.forms.last_set {
            let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let open = ui.small_button(format!("{} {name}", icons::FOLDER)).on_hover_text("Open the set saved last");
            if open.clicked() {
                acts.open_path = Some(dir.clone());
            }
        }
    });
}

/// How the prompt was written (the section writer's log), folded.
fn steps_section(ui: &mut Ui, ws: &WriteState, running: bool) {
    let steps = ws.reasoning.matches(", ").count() + 1;
    let title =
        if running { "How it is being written".to_string() } else { format!("How it was written · {steps} steps") };
    egui::CollapsingHeader::new(RichText::new(title).small().color(Palette::TEXT_DIM))
        .id_salt("motion-steps-log")
        .default_open(false)
        .show(ui, |ui| {
            ScrollArea::vertical().id_salt("motion-steps-scroll").max_height(110.0).show(ui, |ui| {
                ui.label(RichText::new(&ws.reasoning).size(12.0).color(Palette::TEXT_DIM));
            });
        });
}

/// The prompt shot by shot: each `[Shot N]` beside the video's still of that shot and the camera
/// its words ask for; Edit selects its line in the text.
fn by_shot(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig) {
    let Some(parts) = variants::parts(&ws.prompt) else {
        empty_note(ui, "Once the prompt is written, its shots show here beside the video's.");
        return;
    };
    let mut jump = None;
    ScrollArea::vertical().id_salt("motion-by-shot").auto_shrink([false, false]).show(ui, |ui| {
        widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new("Her").font(theme::semibold(13.5)).color(Palette::TEXT));
            read_only(
                ui,
                &parts.subjects.join(
                    "
",
                ),
                config.monospace_prompts,
            );
        });
        ui.add_space(6.0);
        for shot in &parts.shots {
            widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let head = format!("Shot {}", shot.number);
                    ui.label(RichText::new(head).font(theme::semibold(13.5)).color(Palette::TEXT));
                    ui.label(RichText::new(lengths::shot_timestamp(shot.start_s)).small().color(Palette::TEXT_DIM));
                    let camera = bh3::camera::spec_of(&shot.text).summary();
                    ui.label(RichText::new(format!("asks: {camera}")).small().color(Palette::TEXT_DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Edit").on_hover_text("Select this shot's line in the text").clicked() {
                            let marker = format!("[Shot {}]", shot.number);
                            jump = ws.prompt.lines().position(|l| l.contains(&marker)).map(|i| i + 1);
                        }
                    });
                });
                ui.horizontal_top(|ui| {
                    if let Some(still) = ws.video_work.still_near(shot.start_s) {
                        ui.add(
                            egui::Image::new(util::file_uri(still))
                                .max_height(120.0)
                                .max_width((ui.available_width() * 0.4).min(250.0))
                                .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("The video's shot (start, middle, end)");
                    }
                    ui.vertical(|ui| read_only(ui, &shot.text, config.monospace_prompts));
                });
            });
            ui.add_space(6.0);
        }
    });
    if jump.is_some() {
        ws.forms.by_shot = false;
        ws.jump_to_line = jump;
    }
}

fn without_tab(ui: &mut Ui, ws: &WriteState, config: &AppConfig, view: &View) {
    let Some((text, report)) = ws.forms.cache.as_ref().and_then(|c| c.without.as_ref()).filter(|_| !view.running)
    else {
        empty_note(
            ui,
            "Once the prompt is written, it also comes without the video: the same shots for a picture-only render.",
        );
        return;
    };
    ui.label(
        RichText::new(
            "For a render without the motion video: the same shots and moves, from her picture only (r2v, same \
             duration). The cuts can land a little late.",
        )
        .small()
        .color(Palette::TEXT_DIM),
    );
    issues_brief(ui, report);
    ScrollArea::vertical().id_salt("motion-without-scroll").auto_shrink([false, false]).show(ui, |ui| {
        read_only(ui, text, config.monospace_prompts);
    });
}

fn clips_tab(ui: &mut Ui, ws: &mut WriteState, config: &AppConfig, view: &View, acts: &mut Actions) {
    let clip_s = ws.forms.clip_seconds();
    ui.label(
        RichText::new(
            "One prompt per cut of the video, without the video: each a single take - the move once, then a still hold. Render them with the same settings and join them in order.",
        )
        .small()
        .color(Palette::TEXT_DIM),
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Clip length").color(Palette::TEXT_DIM));
        let mut chosen = clip_s;
        egui::ComboBox::from_id_salt("motion-clip-s")
            .width(64.0)
            .selected_text(format!("{chosen} s"))
            .show_ui(ui, |ui| {
                for s in 3..=8 {
                    ui.selectable_value(&mut chosen, s, format!("{s} s"));
                }
            })
            .response
            .on_hover_text("The duration of every cut's clip in ComfyUI (5 s fits a move and a hold)");
        ws.forms.clip_s = chosen;
    });
    let Some(cache) = ws.forms.cache.as_ref().filter(|c| !c.clips.is_empty() && !view.running) else {
        empty_note(ui, "Once the prompt is written, each cut of the video also gets a prompt of its own here.");
        return;
    };
    // Every cut's Copy in one row.
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Copy").color(Palette::TEXT_DIM));
        for (i, clip) in cache.clips.iter().enumerate() {
            let tip = format!("Copy the prompt of cut {} ({clip_s} s, score {})", i + 1, clip.report.score);
            if ui.button(format!("{} Cut {}", icons::COPY, i + 1)).on_hover_text(tip).clicked() {
                acts.copy_form = Some((format!("Cut {} ({clip_s} s)", i + 1), clip.text.clone()));
            }
        }
    });
    ui.add_space(4.0);
    let mut open = ws.forms.open_clip;
    ScrollArea::vertical().id_salt("motion-clips-scroll").auto_shrink([false, false]).show(ui, |ui| {
        for (i, clip) in cache.clips.iter().enumerate() {
            widgets::card_frame().inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let shown = open == Some(i);
                ui.horizontal(|ui| {
                    let arrow = if shown { icons::DOWN } else { icons::RIGHT };
                    let head = RichText::new(format!("{arrow}  Cut {}", i + 1))
                        .font(theme::semibold(13.5))
                        .color(Palette::TEXT);
                    if ui
                        .add(egui::Label::new(head).sense(Sense::click()))
                        .on_hover_text("Show or hide its prompt")
                        .clicked()
                    {
                        open = if shown { None } else { Some(i) };
                    }
                    let span = format!(
                        "{}-{} of the video",
                        lengths::shot_timestamp(clip.start_s),
                        lengths::shot_timestamp(clip.end_s)
                    );
                    ui.label(RichText::new(span).small().color(Palette::TEXT_DIM));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(format!("{} Copy", icons::COPY)).clicked() {
                            acts.copy_form = Some((format!("Cut {} ({clip_s} s)", i + 1), clip.text.clone()));
                        }
                        widgets::badge(ui, &format!("score {}", clip.report.score), score_color(&clip.report))
                            .on_hover_text(clip.report.summary());
                        ui.label(
                            RichText::new(format!("{} words", word_count(&clip.text)))
                                .small()
                                .color(Palette::TEXT_FAINT),
                        );
                    });
                });
                if shown {
                    read_only(ui, &clip.text, config.monospace_prompts);
                }
            });
            ui.add_space(4.0);
        }
    });
    ws.forms.open_clip = open;
}

fn empty_note(ui: &mut Ui, text: &str) {
    ui.add_space(20.0);
    ui.vertical_centered(|ui| ui.label(RichText::new(text).color(Palette::TEXT_DIM)));
}

/// Errors and warnings of a form, one line each.
fn issues_brief(ui: &mut Ui, report: &LintReport) {
    for issue in report.issues.iter().filter(|i| i.severity != Severity::Info) {
        icon_line(ui, icons::WARN, widgets::severity_color(issue.severity), issue.message.trim());
    }
}

/// Text to read and select, not to edit.
fn read_only(ui: &mut Ui, text: &str, monospace: bool) {
    let mut shown = text;
    let style = if monospace { egui::TextStyle::Monospace } else { egui::TextStyle::Body };
    ui.add(TextEdit::multiline(&mut shown).font(style).desired_width(f32::INFINITY).desired_rows(4));
}

/// Under the tabs: what ComfyUI needs, then the check of the prompt with the video.
fn foot(ui: &mut Ui, ws: &mut WriteState, view: &View, acts: &mut Actions) {
    if let Some(rows) = comfy_rows(&ws.form_to_send()).filter(|_| ws.motion) {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("In ComfyUI").font(theme::semibold(13.0)).color(Palette::TEXT));
            for (label, value, copy) in rows {
                ui.label(RichText::new(label).small().color(Palette::TEXT_DIM));
                let resp =
                    ui.add(egui::Label::new(RichText::new(&value).small().color(Palette::TEXT)).sense(Sense::click()));
                if resp.on_hover_text(format!("Click to copy \"{copy}\"")).clicked() {
                    acts.copy_form = Some((label.to_string(), copy));
                }
                ui.add_space(8.0);
            }
        })
        .response
        .on_hover_text(
            "The prompt has one [Shot N] for each of the video's shots inside this length: another length or video \
             leaves shots without words, and H3 copies the video's place and person there.",
        );
        ui.add_space(2.0);
    }
    let Some(report) = ws.lint.as_ref().filter(|_| !view.running) else { return };
    let errors = report.errors();
    let warnings = report.warnings();
    let hints = report.issues.len() - errors - warnings;
    let color = score_color(report);
    let verdict = if errors > 0 {
        "fix the errors before rendering"
    } else if warnings > 0 {
        "usable - see the warnings"
    } else {
        "ready for ComfyUI"
    };
    let title = format!(
        "Check  ·  score {} - {verdict}  ·  {}, {}, {}",
        report.score,
        plural(errors, "error", "errors"),
        plural(warnings, "warning", "warnings"),
        plural(hints, "hint", "hints")
    );
    let mut jump = None;
    egui::CollapsingHeader::new(RichText::new(title).color(color))
        .id_salt("motion-check")
        .default_open(errors + warnings > 0)
        .show(ui, |ui| {
            ScrollArea::vertical().id_salt("motion-check-scroll").max_height(140.0).show(ui, |ui| {
                let mut issues: Vec<&LintIssue> = report.issues.iter().collect();
                issues.sort_by_key(|i| (i.severity, i.line.unwrap_or(usize::MAX)));
                for (i, issue) in issues.into_iter().enumerate() {
                    if issue_row(ui, i, issue) {
                        jump = issue.line;
                    }
                }
            });
            ui.horizontal(|ui| {
                if let Some(fix) = writer::fix_from_report(report) {
                    if ui
                        .button(format!("{} Fix from check", icons::FIX))
                        .on_hover_text("Fix the errors and warnings in the Fix workspace")
                        .clicked()
                    {
                        acts.open_fix = Some(Some(fix));
                    }
                }
                if ui
                    .button(format!("{} Fix...", icons::FIX))
                    .on_hover_text("Open the prompt in the Fix workspace: every fix becomes a version")
                    .clicked()
                {
                    acts.open_fix = Some(None);
                }
                if ui
                    .small_button(format!("{} Stop Bonsai", icons::POWER))
                    .on_hover_text("Free the graphics memory for ComfyUI")
                    .clicked()
                {
                    acts.stop_server = true;
                }
            });
        });
    if jump.is_some() {
        ws.forms.tab = MotionTab::WithVideo;
        ws.jump_to_line = jump;
    }
}

/// What ComfyUI must get, as (label, shown value, copied value): the duration, the motion video
/// and the pictures (`None` without a video).
pub(super) fn comfy_rows(spec: &RequestSpec) -> Option<Vec<(&'static str, String, String)>> {
    let v = spec.used_video()?;
    let video = v.path.as_ref()?;
    let mut rows = vec![(
        "duration",
        format!("{} (renders {} s)", spec.duration_s, lengths::format_real(spec.duration_s as f32)),
        spec.duration_s.to_string(),
    )];
    // Its length and shots too: two trims of one clip had the same file name.
    let facts = match (v.length_s, v.shots.len()) {
        (Some(len), n) if n > 0 => format!(" ({len:.2} s, {})", plural(n, "shot", "shots")),
        (Some(len), _) => format!(" ({len:.2} s)"),
        _ => String::new(),
    };
    rows.push(("motion video", format!("{}{facts}", file_name(video)), file_name(video)));
    for (i, r) in spec.refs.iter().enumerate().take(request::max_refs(spec.mode)) {
        if let Some(path) = &r.image_path {
            const LABELS: [&str; 9] = [
                "Picture 1",
                "Picture 2",
                "Picture 3",
                "Picture 4",
                "Picture 5",
                "Picture 6",
                "Picture 7",
                "Picture 8",
                "Picture 9",
            ];
            rows.push((LABELS[i.min(8)], file_name(path), file_name(path)));
        }
    }
    Some(rows)
}

// ---------------------------------------------------------------------------------------------
// The Write page
// ---------------------------------------------------------------------------------------------

/// Write's steps: the pictures (optional), what happens, the prompt.
fn write_chips(ui: &mut Ui, ws: &WriteState, view: &View) {
    ui.spacing_mut().item_spacing.x = 6.0;
    let mode = ws.spec.mode;
    let used = &ws.spec.refs[..ws.spec.refs.len().min(request::max_refs(mode))];
    let pictures = used.iter().filter(|r| r.image_path.is_some() || !r.description.trim().is_empty()).count();
    let undescribed = used.iter().any(|r| r.image_path.is_some() && !r.send_image && r.description.trim().is_empty());
    let own = ws.sends_text();
    let steps = [
        (
            match (pictures, ws.describing_ref()) {
                (_, Some(_)) => "Pictures: describing".to_string(),
                (0, _) => "Pictures (optional)".to_string(),
                (n, _) => format!("Pictures · {n}"),
            },
            match (pictures, ws.describing_ref().is_some(), undescribed) {
                (_, true, _) => Step::Running,
                (0, ..) => Step::Todo,
                (_, _, true) => Step::Warn,
                _ => Step::Done,
            },
        ),
        (
            if own { "Your own wording".to_string() } else { "What happens".to_string() },
            if own || !ws.spec.action.trim().is_empty() { Step::Done } else { Step::Todo },
        ),
        (
            if ws.plan.ready() { "Plan: choose".to_string() } else { "Plan".to_string() },
            match (ws.plan.busy(), ws.plan.ready()) {
                (true, _) => Step::Running,
                (_, true) => Step::Warn,
                _ if ws.lint.is_some() || ws.job.is_some() => Step::Done,
                _ => Step::Todo,
            },
        ),
        (
            match (&ws.job, &ws.lint) {
                (Some(job), _) => format!("Prompt: {}", job.status_text(view.now).to_lowercase()),
                (None, Some(report)) => format!("Prompt · score {}", report.score),
                _ => "Prompt".to_string(),
            },
            match (&ws.job, &ws.lint) {
                (Some(_), _) => Step::Running,
                (None, Some(report)) if report.errors() == 0 => Step::Done,
                (None, Some(_)) => Step::Warn,
                _ => Step::Todo,
            },
        ),
    ];
    chips(ui, &steps);
}

/// Steps as chips with an arrow between them.
fn chips(ui: &mut Ui, steps: &[(String, Step)]) {
    for (i, (text, step)) in steps.iter().enumerate() {
        if i > 0 {
            ui.label(RichText::new(icons::RIGHT).small().color(Palette::TEXT_FAINT));
        }
        let (icon, color) = match step {
            Step::Done => (icons::CHECK, Palette::OK),
            Step::Running => (icons::RESTART, theme::accent(ui.ctx())),
            Step::Warn => (icons::WARN, Palette::WARN),
            Step::Todo => (icons::CIRCLE, Palette::TEXT_DIM),
        };
        egui::Frame::new()
            .fill(Palette::WIDGET.gamma_multiply(0.6))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(10, 4))
            .show(ui, |ui| ui.add(egui::Label::new(RichText::new(format!("{icon}  {text}")).color(color)).extend()));
    }
}

/// Write's tools beside the button (right to left): Writing settings, Templates, the mode.
fn write_tools(ui: &mut Ui, ws: &mut WriteState, config: &mut AppConfig, library: &Library, acts: &mut Actions) {
    let settings = ui.menu_button(format!("{} Writing", icons::SETTINGS), |ui| {
        ui.set_min_width(320.0);
        let mut right = RightPanel { ws: &mut *ws, config: &mut *config, library, acts: &mut *acts };
        right.generation(ui);
        let resp = right.config.auto_describe_toggle(ui);
        if resp {
            right.acts.auto_describe_changed = true;
        }
        right.last_run(ui);
    });
    settings.response.on_hover_text("Thinking, temperature, describing pictures by themselves, the last run");
    let mode = ws.spec.mode;
    let templates: Vec<Template> = library.templates().into_iter().filter(|t| t.mode == mode).collect();
    let menu = ui.menu_button(format!("{} Templates", icons::NOTE), |ui| {
        ui.set_min_width(260.0);
        if templates.is_empty() {
            ui.label(RichText::new(format!("No {mode} templates in the Library.")).color(Palette::TEXT_DIM));
        }
        for template in &templates {
            let resp = ui.button(template_title(&template.title)).on_hover_ui(|ui| {
                ui.set_max_width(380.0);
                ui.label(RichText::new(&template.text).monospace().size(12.0));
                ui.label(
                    RichText::new("Puts it into your own wording: fill in the <...> parts.")
                        .small()
                        .color(Palette::TEXT_DIM),
                );
            });
            if resp.clicked() {
                ws.use_template(template);
                ui.close_menu();
            }
        }
    });
    menu.response.on_hover_text("Start from a template (your own wording with <...> parts to fill in)");
    ui.add_space(4.0);
    for (m, label, tip) in [
        (
            Mode::F2v,
            "f2v",
            "First frame to video: Picture 1 is the clip's exact first frame (Picture 2 an optional last frame)",
        ),
        (
            Mode::R2v,
            "r2v",
            "Reference to video: up to 9 pictures give the people, the place and the look; the clip is new",
        ),
    ] {
        if ui.selectable_label(ws.spec.mode == m, label).on_hover_text(tip).clicked() {
            ws.set_mode(m);
        }
    }
}

/// Write's inputs: the form (or its own wording) in a column of its own.
fn write_inputs(ui: &mut Ui, ws: &mut WriteState, loras: &mut LoraLibrary, now: f64, acts: &mut Actions) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(8.0);
        if ui
            .selectable_label(ws.tab == RequestTab::Builder, "Form")
            .on_hover_text("Fill in the parts; the request is built from them")
            .clicked()
        {
            ws.tab = RequestTab::Builder;
        }
        let own = if ws.edited { "Own wording •" } else { "Own wording" };
        if ui
            .selectable_label(ws.tab == RequestTab::Text, own)
            .on_hover_text("The request as text: edit it, or type your own")
            .clicked()
        {
            ws.tab = RequestTab::Text;
        }
        let summary = request_summary(&ws.form_to_send());
        ui.add(egui::Label::new(RichText::new(summary).small().color(Palette::TEXT_DIM)).truncate());
    });
    ui.add_space(2.0);
    let warnings = write_warnings(&ws.form_to_send());
    egui::Frame::new().inner_margin(Margin { left: 8, right: 4, top: 0, bottom: 0 }).show(ui, |ui| match ws.tab {
        RequestTab::Builder => builder(ui, ws, loras, &warnings, now, acts),
        RequestTab::Text => text_tab(ui, ws),
    });
}

/// The form's warnings without "has no description" (the main button describes the pictures).
fn write_warnings(spec: &RequestSpec) -> Vec<String> {
    spec.warnings().into_iter().filter(|w| !w.contains("has no description")).collect()
}

/// Write's outputs: the prompt; below, the check and the checklist.
fn write_outputs(
    ui: &mut Ui,
    ws: &mut WriteState,
    config: &mut AppConfig,
    library: &Library,
    view: &View,
    acts: &mut Actions,
) {
    prompt_header(ui, ws, view, acts);
    // The plan has the room while it is shown (the check is the old prompt's).
    let planning = ws.plan.visible && !view.running;
    egui::TopBottomPanel::bottom("write-output-foot")
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 10, right: 6, top: 4, bottom: 6 }))
        .show_separator_line(true)
        .show_animated_inside(ui, !planning, |ui| {
            foot(ui, ws, view, acts);
            let mut right = RightPanel { ws: &mut *ws, config: &mut *config, library, acts: &mut *acts };
            ScrollArea::vertical()
                .id_salt("write-checklist-scroll")
                .max_height(220.0)
                .show(ui, |ui| right.checklist(ui));
        });
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin { left: 8, right: 2, top: 6, bottom: 4 }))
        .show_inside(ui, |ui| {
            if ws.plan.visible && !view.running {
                plan_ui::view(ui, ws, view.now, acts);
                return;
            }
            if ws.plan.has_plan() && !view.running {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("The clip was planned with Bonsai.").small().color(Palette::TEXT_DIM));
                    if ui.small_button("Show the plan").clicked() {
                        acts.show_plan = true;
                    }
                });
            }
            if config.show_reasoning && !ws.reasoning.trim().is_empty() {
                reasoning_section(ui, ws, view.running);
            }
            prompt_editor(ui, ws, config.monospace_prompts, view.running);
        });
}

/// Make the prompt's other forms again when the prompt, the clip length or its LoRA words changed.
fn refresh_forms(ws: &mut WriteState, running: bool) {
    if running {
        return;
    }
    let ctx = ws.prompt_context();
    let clip_s = ws.forms.clip_seconds();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    ws.prompt.hash(&mut hasher);
    clip_s.hash(&mut hasher);
    ctx.lora_triggers.hash(&mut hasher);
    let key = hasher.finish();
    if ws.forms.cache.as_ref().is_some_and(|c| c.key == key) {
        return;
    }
    let Some(parts) = variants::parts(&ws.prompt) else {
        ws.forms.cache = Some(FormsCache { key, without: None, clips: Vec::new() });
        return;
    };
    let without = variants::uses_video(&ws.prompt).then(|| variants::without_video(&ws.prompt)).flatten().map(|text| {
        let report = lint::lint(&text, &LintContext { video: None, ..ctx.clone() });
        (text, report)
    });
    let real = ctx.duration_s.map_or(f32::INFINITY, lengths::real_seconds);
    let cctx = LintContext { video: None, duration_s: Some(clip_s as f32), ..ctx.clone() };
    let clips = variants::single_takes(&ws.prompt, clip_s, &ctx.lora_triggers)
        .unwrap_or_default()
        .into_iter()
        .enumerate()
        .map(|(i, text)| {
            let start_s = parts.shots.get(i).map_or(0.0, |s| s.start_s);
            let end_s = parts.shots.get(i + 1).map_or(real, |s| s.start_s);
            let report = lint::lint(&text, &cctx);
            Clip { start_s, end_s: if end_s.is_finite() { end_s } else { start_s }, text, report }
        })
        .collect();
    ws.forms.cache = Some(FormsCache { key, without, clips });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(motion: bool) -> WriteState {
        let mut ws =
            WriteState { spec: default_spec(Mode::R2v, 11), motion, initialized: true, ..WriteState::default() };
        ws.sync_text();
        ws
    }

    fn picture(path: &str, description: &str) -> RefImage {
        RefImage {
            role: RefRole::PersonAndPlace,
            image_path: Some(path.into()),
            description: description.into(),
            ..RefImage::default()
        }
    }

    fn video(described: &[bool]) -> vid::RefVideo {
        vid::RefVideo {
            path: Some("dance.mp4".into()),
            length_s: Some(11.75),
            shots: described
                .iter()
                .enumerate()
                .map(|(i, d)| vid::VideoShot {
                    start_s: i as f32 * 2.0,
                    description: if *d { "she sways".into() } else { String::new() },
                    ..vid::VideoShot::default()
                })
                .collect(),
            ..vid::RefVideo::default()
        }
    }

    #[test]
    fn the_main_button_does_what_is_missing() {
        let mut ws = page(true);
        ws.spec.refs = vec![picture("her.jpg", "")];
        ws.spec.video = Some(video(&[true, false]));
        let ready = StatusSnapshot { state: ServerState::Ready, install_ok: true, ..StatusSnapshot::default() };
        let stopped = StatusSnapshot { install_ok: true, ..StatusSnapshot::default() };
        let manual = AppConfig { auto_start: false, ..AppConfig::default() };
        let auto = AppConfig { auto_start: true, ..AppConfig::default() };
        assert_eq!(run_kind(&ws, &manual, &stopped), Run::StartAndWrite);
        assert_eq!(run_kind(&ws, &auto, &stopped), Run::DescribeAndWrite, "auto-start needs no start");
        assert_eq!(missing_texts(&ws), vec!["the pictures", "the shots"]);
        ws.spec.refs[0].description = "a woman on a path".into();
        ws.spec.video = Some(video(&[true, true]));
        assert_eq!(run_kind(&ws, &manual, &ready), Run::Write);
        ws.prompt = "subject_definitions: ...".into();
        assert_eq!(run_kind(&ws, &manual, &ready), Run::WriteAgain);
        // Write never waits for a video's shots, even one left in an old draft.
        let mut write = page(false);
        write.spec.video = Some(video(&[false]));
        assert_eq!(shot_counts(&write), (0, 0));
    }

    #[test]
    fn each_page_says_what_it_still_needs() {
        let mut motion = page(true);
        assert!(page_missing(&motion).is_some_and(|m| m.starts_with("Add her picture")));
        motion.spec.refs = vec![picture("her.jpg", "a woman on a path")];
        assert!(page_missing(&motion).is_some_and(|m| m.starts_with("Add the reference video")));
        motion.spec.video = Some(video(&[true]));
        assert_eq!(page_missing(&motion), None);

        let mut write = page(false);
        assert!(page_missing(&write).is_some_and(|m| m.starts_with("Say what happens")));
        write.spec.action = "she walks to the window".into();
        assert_eq!(page_missing(&write), None);
        // Own wording with template blanks is not sent.
        write.tab = RequestTab::Text;
        write.edited = true;
        write.text = "Ref 1: <person 1, look, clothes>. 6 s: she waves.".into();
        assert!(page_missing(&write).is_some());
        write.text.clear();
        assert!(page_missing(&write).is_some_and(|m| m.starts_with("Type your request")));
    }
}
