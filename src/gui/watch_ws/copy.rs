//! The Copy motion page ([`bh3::copy_motion`]): Watch's video, shots and watching, then another
//! subject (or place) from pictures and a prompt with no reference video and no times inside a
//! shot - the watched beats become whole movements, each given time to play out, and the clip as
//! long as they need.
//!
//! - Left, after Watch's steps 1-3: **④ Character** (Watch's Change: the picture, the parts, the
//!   place from it or another picture), **⑤ Movements** (Find the movements: one request per shot)
//!   and **⑥ Length and prompt** (worked out from the movements or picked; Make the prompt finds
//!   what is missing first, then writes as Watch does).
//! - Middle: the Movements tab (each shot's list, editable, Find again) and the Prompt tab (the
//!   prompt without the video, Copy, its check and what ComfyUI needs).

use std::path::Path;

use bh3::copy_motion::{self, Timing};
use bh3::gen::Mode;
use bh3::lengths;
use bh3::lint::{LintContext, LintReport};
use bh3::service::{Event, JobId, JobKind};
use bh3::video_prompt::PlaceFrom;
use bh3::watch::SavedShot;
use eframe::egui::{self, CornerRadius, Margin, RichText, TextEdit, Ui};

use super::{prompt, Tab, WatchState};
use crate::gui::app::{AppState, ToastKind};
use crate::gui::theme::{self, Palette};
use crate::gui::widgets::{self, icons};

/// What runs for Copy motion (not saved).
#[derive(Default)]
pub(super) struct CopyJobs {
    asking: Option<Asking>,
    /// Shots (their numbers) whose movements are still to ask for.
    queue: Vec<usize>,
    /// Make the prompt once the movements are in.
    write_after: bool,
    error: Option<String>,
    /// The check of the prompt shown, and the prompt it was made of.
    lint: Option<(String, LintReport)>,
}

struct Asking {
    id: JobId,
    shot: usize,
    /// Writing the shot's watched text again for the picture (else its plan).
    adapt: bool,
    /// For Motion transfer (its own texts, from the full notes).
    transfer: bool,
    /// Who and where it is written for (the picture may change while it is written).
    cast: copy_motion::Cast,
    /// The notes it was asked with (to check that every section comes back).
    notes: String,
    since: f64,
    live: String,
}

impl CopyJobs {
    pub(super) fn busy(&self) -> bool {
        self.asking.is_some() || !self.queue.is_empty()
    }
}

/// What the Copy motion parts ask the page to do.
#[derive(Default)]
pub(super) struct CopyActs {
    /// Find the movements still missing.
    find: bool,
    /// Find this shot's movements again (`0`: every shot).
    again: Option<usize>,
    stop: bool,
    edited: bool,
    /// The length picked (`None`: worked out).
    seconds: Option<Option<u32>>,
    write: bool,
    copy: Option<String>,
}

/// The shots and their movements, the timing and the prompt (or why there is none yet).
struct Made {
    shots: Vec<SavedShot>,
    timing: Timing,
    prompt: Result<String, String>,
}

fn made(st: &WatchState) -> Option<Made> {
    let shots = prompt::shots_of(st)?;
    let copy = &st.saved.copy;
    let timing = copy_motion::timing(&shots, copy.seconds);
    let written = st.saved.prompt.prompt.trim();
    let prompt = match copy.lines(&shots) {
        None => Err("Find the movements first (step 5).".to_string()),
        Some(_) if written.is_empty() => Err("No prompt yet: Make the prompt (step 6, left).".to_string()),
        Some(lines) => copy_motion::prompt(written, &shots, &st.saved.prompt, &lines, &timing)
            .ok_or_else(|| "The prompt has no [Shot N] lines to write without times: Make the prompt again.".into()),
    };
    Some(Made { shots, timing, prompt })
}

/// The shots whose notes the requests are made of: on Motion transfer each watched shot's full
/// notes ([`copy_motion::rich`]), else the shots.
fn notes_shots(st: &WatchState) -> Option<Vec<SavedShot>> {
    notes_shots_for(st, st.transfer)
}

fn notes_shots_for(st: &WatchState, transfer: bool) -> Option<Vec<SavedShot>> {
    match transfer {
        true => prompt::watched(st).map(|shots| shots.iter().map(copy_motion::rich).collect()),
        false => prompt::shots_of(st),
    }
}

/// The shots whose movements are missing (their numbers); on Motion transfer, those still to write
/// for the picture.
fn missing(st: &WatchState) -> Vec<usize> {
    let Some(shots) = notes_shots(st) else { return Vec::new() };
    let copy = &st.saved.copy;
    match st.transfer {
        true => copy.adapt_missing(&shots, true).iter().map(|s| s.shot).collect(),
        false => copy.missing(&shots).iter().map(|s| s.shot).collect(),
    }
}

/// Motion transfer's Make the prompt: every shot written for the picture first (the pictures
/// looked at before, so it waits for them), then the prompt.
pub(super) fn write_for_transfer(app: &mut AppState) {
    let all: Vec<usize> = notes_shots(&app.watch).map_or_else(Vec::new, |s| s.iter().map(|s| s.shot).collect());
    if all.is_empty() {
        return;
    }
    app.watch.copy_jobs.write_after = true;
    queue(app, all);
}

/// Motion transfer: every ticked shot is written for the picture (and there is a picture).
pub(super) fn all_written(st: &WatchState) -> bool {
    let copy = &st.saved.copy;
    copy.adapts() && !st.copy_jobs.busy() && notes_shots(st).is_some_and(|s| copy.adapt_missing(&s, true).is_empty())
}

/// Motion transfer's step 5: the shots written for the picture, Write it for your picture.
pub(super) fn adapt_step(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    let Some(shots) = notes_shots(st) else { return };
    if !st.saved.copy.adapts() {
        let text = "Choose a picture (step 4): what Bonsai saw is then written again with its character and place.";
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
        return;
    }
    let have = shots.len() - st.saved.copy.adapt_missing(&shots, true).len();
    match &st.copy_jobs.asking {
        Some(a) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let text =
                    format!("{} is writing shot {} for your picture... {:.0} s", st.model, a.shot, now - a.since);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            });
            if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        }
        None if !st.copy_jobs.queue.is_empty() => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let text = format!("{} looks at the pictures first...", st.model);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            });
        }
        None => {
            if have < shots.len() {
                let label = match have {
                    0 => format!("{} Write it now (to check it first)", icons::WRITE),
                    _ => format!("{} Write the rest now", icons::WRITE),
                };
                let ready = st.run.is_none() && st.combine.is_none();
                let tip = "Or just Make the prompt (step 6): it writes what is missing first";
                if ui.add_enabled(ready, egui::Button::new(label)).on_hover_text(tip).clicked() {
                    acts.find = true;
                }
            } else {
                let text = format!("{} Written for your picture", icons::CHECK);
                ui.label(RichText::new(text).small().color(Palette::OK));
            }
            if have == shots.len() {
                let tip = format!("{} writes every shot anew (your edits are replaced)", st.model);
                if ui.button(format!("{} Write them again", icons::RESTART)).on_hover_text(tip).clicked() {
                    acts.again = Some(0);
                }
            }
        }
    }
    let text = format!(
        "{have} of {} shot{} written for your picture. Check them on the For your picture tab (middle).",
        shots.len(),
        if shots.len() == 1 { "" } else { "s" },
    );
    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    if let Some(e) = &st.copy_jobs.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// Motion transfer's For your picture tab: each shot's notes written again, editable.
fn adapted_tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    let Some(shots) = notes_shots(st) else {
        let text = format!("Watch every ticked shot first: {} writes what it saw for your picture.", st.model);
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    };
    let text = format!(
        "What {model} saw in each shot - its look, start and end pose, movements, camera, place and timed beats - \
         written again for your picture: the same movements, poses, times and camera, with your character and your \
         place. The prompt (with the video) is made from this text. Fix anything wrong.",
        model = st.model
    );
    ui.label(RichText::new(text).color(Palette::TEXT_DIM));
    ui.add_space(6.0);
    let asking = st.copy_jobs.asking.as_ref().map(|a| (a.shot, a.live.clone(), a.since));
    let queued = st.copy_jobs.queue.clone();
    let busy = st.copy_jobs.busy();
    for shot in &shots {
        widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let written = st.saved.copy.adapted_of(shot, true).is_some();
            let old = st.saved.copy.transfer_adapted.iter().any(|m| m.shot == shot.shot);
            ui.horizontal(|ui| {
                let title = format!("Shot {} · {:.2} - {:.2} s", shot.shot, shot.start_s, shot.end_s);
                ui.label(RichText::new(title).strong());
                let (text, color) = match () {
                    _ if asking.as_ref().is_some_and(|a| a.0 == shot.shot) => ("writing...", Palette::TEXT_DIM),
                    _ if queued.contains(&shot.shot) => ("waiting", Palette::TEXT_FAINT),
                    _ if !written && old => ("out of date: the picture or the shot changed", Palette::WARN),
                    _ if !written => ("not written yet", Palette::TEXT_FAINT),
                    _ => ("written for your picture", Palette::OK),
                };
                ui.label(RichText::new(text).small().color(color));
                if st.saved.copy.transfer_adapted.iter().any(|m| m.shot == shot.shot && m.edited()) {
                    ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = ui.add_enabled(!busy, egui::Button::new(format!("{} Write again", icons::RESTART)));
                    if b.on_hover_text("Write this shot for your picture again (your edits are replaced)").clicked() {
                        acts.again = Some(shot.shot);
                    }
                });
            });
            if let Some((_, live, since)) = asking.as_ref().filter(|a| a.0 == shot.shot) {
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("{} · {secs}", live.trim())).small().color(Palette::TEXT_DIM));
                return;
            }
            if old {
                let entry = st.saved.copy.adapted_entry(shot.shot, true);
                let edit = TextEdit::multiline(&mut entry.text).desired_rows(8).desired_width(f32::INFINITY);
                if ui.add(edit).changed() {
                    acts.edited = true;
                }
            }
        });
        ui.add_space(6.0);
    }
}

/// Step 5, Movements: what is found, Find the movements, the one being asked.
pub(super) fn moves_step(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    let Some(shots) = prompt::shots_of(st) else { return };
    let have = shots.len() - st.saved.copy.missing(&shots).len();
    let jobs = &st.copy_jobs;
    match &jobs.asking {
        Some(a) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                let what = if a.adapt { "writing what it saw for your picture" } else { "finding the movements" };
                let text = format!("{} is {what}: shot {}... {:.0} s", st.model, a.shot, now - a.since);
                ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
            });
            if ui.button(format!("{} Stop", icons::STOP)).clicked() {
                acts.stop = true;
            }
        }
        None => {
            let label = match have {
                0 => format!("{} Find the movements", icons::SEARCH),
                h if h < shots.len() => format!("{} Find the rest", icons::SEARCH),
                _ => format!("{} Found", icons::CHECK),
            };
            let ready = have < shots.len() && !st.run.is_some() && st.combine.is_none();
            if widgets::primary_button(ui, &label, ready).clicked() {
                acts.find = true;
            }
            if have == shots.len() {
                let tip = format!("{} finds every shot's movements anew (your edits are replaced)", st.model);
                if ui.button(format!("{} Find them again", icons::RESTART)).on_hover_text(tip).clicked() {
                    acts.again = Some(0);
                }
            }
        }
    }
    let text = format!(
        "{have} of {} shot{} · each shot's opening, its parts with the camera, in the shot's own times (the prompt \
         turns them into 'by about halfway through the clip ...'). Check them on the Movements tab (middle).",
        shots.len(),
        if shots.len() == 1 { "" } else { "s" },
    );
    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    if let Some(e) = &jobs.error {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).small().color(Palette::ERR));
    }
}

/// Step 6, Length and prompt: the length (worked out or picked) and Make the prompt.
pub(super) fn make(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    let Some(m) = made(st) else { return };
    let t = &m.timing;
    let auto = copy_motion::auto_seconds(t.video);
    let label = |s: Option<u32>| match s {
        None => format!("As the video: {auto} s"),
        Some(s) => format!("{s} s"),
    };
    let mut chosen = st.saved.copy.seconds;
    ui.horizontal(|ui| {
        ui.label("Length");
        egui::ComboBox::from_id_salt("copy-length").selected_text(label(chosen)).show_ui(ui, |ui| {
            ui.selectable_value(&mut chosen, None, label(None));
            for d in lengths::DURATIONS {
                ui.selectable_value(&mut chosen, Some(d), label(Some(d)));
            }
        });
    });
    if chosen != st.saved.copy.seconds {
        acts.seconds = Some(chosen);
    }
    let mut line = format!(
        "The video's {:.1} s → a {} s prompt (real {} s): the motion stretches to fill it",
        t.video,
        t.requested,
        lengths::format_real(t.requested as f32)
    );
    let quicker = t.real + 0.05 < t.video;
    if quicker {
        line.push_str(" - shorter than the video, so it will be quicker");
    }
    ui.label(RichText::new(line).small().color(if quicker { Palette::WARN } else { Palette::TEXT_DIM }));
    let why = prompt::why_not(st, Some(&m.shots));
    let writing = st.prompt_jobs.writing;
    match writing {
        Some((_, since)) => {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0));
                ui.label(RichText::new(format!("Writing the prompt... {:.0} s", now - since)).color(Palette::TEXT_DIM));
            });
        }
        None => {
            let label =
                if st.saved.prompt.prompt.trim().is_empty() { "Make the prompt" } else { "Make the prompt again" };
            let ready = why.is_none() && !st.copy_jobs.busy();
            if widgets::primary_button(ui, &format!("{} {label}", icons::WRITE), ready).clicked() {
                acts.write = true;
            }
        }
    }
    let text = match &why {
        Some(w) => w.clone(),
        None if st.copy_jobs.write_after => {
            format!("{} finds the movements first, then writes the prompt.", st.model)
        }
        None => format!(
            "{} writes the prompt with the video as Watch does; this page shows it without the video and \
             without times.",
            st.model
        ),
    };
    ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
}

/// The Movements tab (middle): each shot's movements, editable.
pub(super) fn moves_tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    if st.transfer {
        adapted_tab(ui, st, now, acts);
        return;
    }
    let Some(shots) = prompt::shots_of(st) else {
        let text = format!("Watch every ticked shot first: {} finds the movements in what it saw.", st.model);
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        return;
    };
    let text = format!(
        "For each shot, {model} first writes What {model} saw again for your picture - the same look / motion / camera \
         / place text with the same movements and times, but your character and your place - then turns that into a \
         plan: START (the opening pose and framing), PART from-to (what the body keeps doing through that stretch) each \
         with CAM (the camera then), and a SUMMARY. The prompt keeps no times: each part starts at its milestone \
         ('by about halfway through the clip'). Fix any text; keep the plan's tags.",
        model = st.model
    );
    ui.label(RichText::new(text).color(Palette::TEXT_DIM));
    ui.add_space(6.0);
    let asking = st.copy_jobs.asking.as_ref().map(|a| (a.shot, a.live.clone(), a.since, a.adapt));
    let queued = st.copy_jobs.queue.clone();
    let busy = st.copy_jobs.busy();
    for shot in &shots {
        let fresh = st.saved.copy.moves_of(shot).is_some();
        widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title = format!("Shot {} · {:.2} - {:.2} s", shot.shot, shot.start_s, shot.end_s);
                ui.label(RichText::new(title).strong());
                let n = st
                    .saved
                    .copy
                    .moves_of(shot)
                    .map_or(0, |m| copy_motion::shot_lines(&m.text, shot.end_s - shot.start_s).parts.len());
                let (text, color) = match () {
                    _ if asking.as_ref().is_some_and(|a| a.0 == shot.shot && a.3) => {
                        ("writing it for your picture...".to_string(), Palette::TEXT_DIM)
                    }
                    _ if asking.as_ref().is_some_and(|a| a.0 == shot.shot) => {
                        ("finding the movements...".to_string(), Palette::TEXT_DIM)
                    }
                    _ if queued.contains(&shot.shot) => ("waiting".to_string(), Palette::TEXT_FAINT),
                    _ if !fresh && st.saved.copy.moves.iter().any(|m| m.shot == shot.shot) => {
                        ("the shot changed since: Find again".to_string(), Palette::WARN)
                    }
                    _ if !fresh => ("not found yet".to_string(), Palette::TEXT_FAINT),
                    _ => (format!("{n} part{}", if n == 1 { "" } else { "s" }), Palette::TEXT_DIM),
                };
                ui.label(RichText::new(text).small().color(color));
                if st.saved.copy.moves.iter().any(|m| m.shot == shot.shot && m.edited()) {
                    ui.label(RichText::new("edited").small().color(Palette::TEXT_FAINT));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let b = ui.add_enabled(!busy, egui::Button::new(format!("{} Find again", icons::RESTART)));
                    let tip = "Write this shot for your picture and find its movements again (your edits are replaced)";
                    if b.on_hover_text(tip).clicked() {
                        acts.again = Some(shot.shot);
                    }
                });
            });
            if let Some((_, live, since, _)) = asking.as_ref().filter(|a| a.0 == shot.shot) {
                let secs = widgets::fmt_secs((now - since).max(0.0) as u64);
                ui.label(RichText::new(format!("{} · {secs}", live.trim())).small().color(Palette::TEXT_DIM));
                return;
            }
            // What the model saw, written again for the picture's character and place.
            if st.saved.copy.adapts() && st.saved.copy.adapted.iter().any(|m| m.shot == shot.shot) {
                let stale = st.saved.copy.adapted_of(shot, false).is_none();
                let head = match stale {
                    true => "For your picture - out of date (the picture changed): Find again",
                    false => "For your picture (what it saw, with your character and place)",
                };
                let color = if stale { Palette::WARN } else { Palette::TEXT_DIM };
                ui.label(RichText::new(head).small().strong().color(color));
                let entry = st.saved.copy.adapted_entry(shot.shot, false);
                let edit = TextEdit::multiline(&mut entry.text).desired_rows(6).desired_width(f32::INFINITY);
                if ui.add(edit).changed() {
                    acts.edited = true;
                }
                ui.add_space(4.0);
            }
            if !st.saved.copy.moves.iter().any(|m| m.shot == shot.shot) {
                return;
            }
            ui.label(RichText::new("The plan").small().strong().color(Palette::TEXT_DIM));
            let entry = st.saved.copy.entry(shot.shot);
            let edit = TextEdit::multiline(&mut entry.text).desired_rows(4).desired_width(f32::INFINITY);
            if ui.add(edit).changed() {
                acts.edited = true;
            }
        });
        ui.add_space(6.0);
    }
}

/// The Prompt tab (middle): the prompt without the video and without times.
pub(super) fn tab(ui: &mut Ui, st: &mut WatchState, now: f64, acts: &mut CopyActs) {
    if let Some((_, since)) = st.prompt_jobs.writing {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0));
            ui.label(RichText::new(format!("Writing the prompt... {:.0} s", now - since)).font(theme::semibold(15.0)));
        });
        return;
    }
    if let Some(e) = st.prompt_jobs.error.as_ref().or(st.copy_jobs.error.as_ref()) {
        ui.label(RichText::new(format!("{} {e}", icons::WARN)).color(Palette::ERR));
    }
    let Some(m) = made(st) else {
        ui.label(RichText::new("Watch every ticked shot first.").color(Palette::TEXT_DIM));
        return;
    };
    let text = match m.prompt {
        Ok(t) => t,
        Err(why) => {
            ui.label(RichText::new(why).color(Palette::TEXT_DIM));
            return;
        }
    };
    comfy_line(ui, st, &m.timing);
    ui.add_space(6.0);
    let pictures = pictures(st).len();
    let jobs = &mut st.copy_jobs;
    if jobs.lint.as_ref().is_none_or(|(p, _)| *p != text) {
        let ctx = LintContext {
            mode: Mode::R2v,
            duration_s: Some(m.timing.requested as f32),
            ref_count: Some(pictures),
            ..LintContext::default()
        };
        jobs.lint = Some((text.clone(), bh3::lint::lint(&text, &ctx)));
    }
    let report = jobs.lint.as_ref().map(|(_, r)| r.clone());
    ui.horizontal(|ui| {
        if ui.button(format!("{} Copy", icons::COPY)).clicked() {
            acts.copy = Some(text.clone());
        }
        if let Some(r) = &report {
            let color = if r.errors() > 0 {
                Palette::ERR
            } else if r.warnings() > 0 {
                Palette::WARN
            } else {
                Palette::OK
            };
            widgets::score_ring(ui, r.score, color, 26.0);
            ui.label(RichText::new(format!("{} words · {}", r.word_count, r.summary())).color(Palette::TEXT_DIM));
        }
        let note = "No video, no times inside a shot. To change it, edit the movements, or the prompt on Watch.";
        ui.label(RichText::new(note).small().color(Palette::TEXT_DIM));
    });
    let accent = theme::accent(ui.ctx());
    let mut layouter = |ui: &Ui, s: &str, wrap: f32| {
        let mut job = widgets::prompt_layout(s, egui::FontId::monospace(12.5), accent);
        job.wrap.max_width = wrap;
        ui.fonts(|f| f.layout_job(job))
    };
    let mut shown = text;
    let edit = TextEdit::multiline(&mut shown).desired_width(f32::INFINITY).desired_rows(24).layouter(&mut layouter);
    ui.add(edit.interactive(false));
    if let Some(r) = report.filter(|r| !r.issues.is_empty()) {
        egui::CollapsingHeader::new(format!("The check ({} notes)", r.issues.len())).id_salt("copy-check").show(
            ui,
            |ui| {
                for issue in &r.issues {
                    ui.label(
                        RichText::new(format!("• {}", issue.message)).color(widgets::severity_color(issue.severity)),
                    );
                }
            },
        );
    }
}

/// The pictures ComfyUI gets, in order.
fn pictures(st: &WatchState) -> Vec<String> {
    let setup = &st.saved.prompt;
    let name = |p: Option<&Path>| p.and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
    let mut out = Vec::new();
    if setup.swaps() || setup.place_from_picture() {
        out.extend(name(setup.picture.as_deref()));
    }
    if setup.place == PlaceFrom::OtherPicture {
        out.extend(name(setup.place_picture.as_deref()));
    }
    out
}

/// What ComfyUI needs: the length, the pictures, no video.
fn comfy_line(ui: &mut Ui, st: &WatchState, t: &Timing) {
    let mut parts =
        vec![format!("r2v · duration {} s (real {} s)", t.requested, lengths::format_real(t.requested as f32))];
    for (k, p) in pictures(st).into_iter().enumerate() {
        parts.push(format!("Picture {}: {p}", k + 1));
    }
    parts.push("no video".into());
    egui::Frame::new()
        .fill(Palette::INPUT)
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("In ComfyUI: {}", parts.join(" · "))).color(Palette::TEXT_DIM));
        });
}

/// Do what the Copy motion parts asked.
pub(super) fn apply(app: &mut AppState, ctx: &egui::Context, acts: CopyActs) {
    let now = app.time;
    if acts.stop {
        stop(app);
    }
    if acts.edited {
        app.watch.dirty_since = Some(now);
    }
    if let Some(s) = acts.seconds {
        app.watch.saved.copy.seconds = s;
        app.watch.dirty_since = Some(now);
    }
    if acts.find {
        let todo = missing(&app.watch);
        queue(app, todo);
    }
    if let Some(shot) = acts.again {
        let all: Vec<usize> = match shot {
            0 => notes_shots(&app.watch).map_or_else(Vec::new, |s| s.iter().map(|s| s.shot).collect()),
            n => vec![n],
        };
        // Both steps again: the text for the picture is written anew, then the plan from it.
        let transfer = app.watch.transfer;
        app.watch.saved.copy.clear_adapted(&all, transfer);
        queue(app, all);
    }
    if acts.write {
        let todo = missing(&app.watch);
        if todo.is_empty() {
            prompt::write(app);
        } else {
            app.watch.copy_jobs.write_after = true;
            queue(app, todo);
        }
    }
    if let Some(text) = acts.copy {
        ctx.copy_text(text);
        app.toast(ToastKind::Ok, "Copied");
    }
}

fn queue(app: &mut AppState, shots: Vec<usize>) {
    if shots.is_empty() {
        return;
    }
    let jobs = &mut app.watch.copy_jobs;
    jobs.error = None;
    for s in shots {
        if !jobs.queue.contains(&s) && jobs.asking.as_ref().is_none_or(|a| a.shot != s) {
            jobs.queue.push(s);
        }
    }
    app.watch.tab = Tab::Moves;
}

/// Stop everything queued or asked (another page is shown).
pub(super) fn stop_all(app: &mut AppState) {
    stop(app);
}

fn stop(app: &mut AppState) {
    let jobs = &mut app.watch.copy_jobs;
    jobs.queue.clear();
    jobs.write_after = false;
    if let Some(a) = jobs.asking.take() {
        app.cancel(a.id);
    }
}

/// Ask for the next shot's movements when none is on its way; make the prompt when it waited.
pub(super) fn drive(app: &mut AppState) {
    // The plan is written for the picture's character and place (their descriptions are its key).
    let cast = copy_motion::Cast::of(&app.watch.saved.prompt);
    if app.watch.saved.copy.cast != cast {
        app.watch.saved.copy.cast = cast;
    }
    let st = &app.watch;
    if st.copy_jobs.asking.is_some() || st.run.is_some() || st.combine.is_some() {
        return;
    }
    // The pictures are described first, so the plan can be written for them.
    if !st.copy_jobs.queue.is_empty() && prompt::looks_pending(st) {
        if !prompt::looking(st) {
            prompt::ask_looks(&mut app.watch);
        }
        return;
    }
    let Some(shots) = notes_shots(st) else {
        if !st.copy_jobs.queue.is_empty() {
            stop(app);
        }
        return;
    };
    let Some(number) = st.copy_jobs.queue.first().copied() else {
        if std::mem::take(&mut app.watch.copy_jobs.write_after) && missing(&app.watch).is_empty() {
            prompt::write(app);
        }
        return;
    };
    let Some(k) = shots.iter().position(|s| s.shot == number) else {
        app.watch.copy_jobs.queue.remove(0);
        return;
    };
    let copy = &app.watch.saved.copy;
    let transfer = app.watch.transfer;
    // Motion transfer: only written for the picture (when there is one and it is not yet).
    if transfer && !copy.adapts() {
        let setup = &app.watch.saved.prompt;
        if setup.swaps() || setup.place != bh3::video_prompt::PlaceFrom::Video {
            // A picture is chosen but nothing of it could be read: never fall back to the video
            // person's own notes without saying so.
            let model = app.watch.model.clone();
            stop(app);
            app.watch.copy_jobs.error =
                Some(format!("{model} could not look at your picture (see step 4): nothing was written for it."));
            return;
        }
        app.watch.copy_jobs.queue.remove(0);
        return;
    }
    if transfer && copy.adapted_of(&shots[k], true).is_some() {
        app.watch.copy_jobs.queue.remove(0);
        return;
    }
    // First the shot's watched text written again for the picture; the shot stays queued for its plan.
    let notes = match transfer {
        true => None,
        false => copy.notes_of(&shots[k]),
    };
    let (messages, params, adapt) = match notes {
        None => (copy_motion::adapt_messages(&shots[k].text, &copy.cast), copy_motion::adapt_params(), true),
        Some(notes) => {
            app.watch.copy_jobs.queue.remove(0);
            (copy_motion::moves_messages(&shots[k], k + 1, shots.len(), &notes), copy_motion::params(), false)
        }
    };
    super::wake_bonsai(app);
    let id = app.submit(JobKind::Chat { messages, params });
    let cast = app.watch.saved.copy.cast.clone();
    let notes = shots[k].text.clone();
    app.watch.copy_jobs.asking =
        Some(Asking { id, shot: number, adapt, transfer, cast, notes, since: app.time, live: String::new() });
}

/// The model's answers. Saved at once: they may come while another page is shown.
pub(super) fn on_event(app: &mut AppState, ev: &Event) {
    let st = &mut app.watch;
    let Some((id, shot, adapt, transfer)) = st.copy_jobs.asking.as_ref().map(|a| (a.id, a.shot, a.adapt, a.transfer))
    else {
        return;
    };
    match ev {
        Event::JobDelta { id: got, content, .. } if *got == id => {
            if let Some(a) = st.copy_jobs.asking.as_mut() {
                a.live.push_str(content);
            }
        }
        Event::ChatDone { id: got, result } if *got == id => {
            let Some(asked) = st.copy_jobs.asking.take() else { return };
            // The shot as it was asked (its notes then), on the page that asked.
            let found = notes_shots_for(st, transfer).and_then(|s| s.into_iter().find(|s| s.shot == shot));
            let Some(saved_shot) = found.filter(|s| s.text == asked.notes) else { return };
            let again = if transfer { "Write again" } else { "Find again" };
            if adapt {
                if copy_motion::tidy_adapted(&result.content).trim().is_empty() {
                    st.copy_jobs.error = Some(format!("{} gave no text for shot {shot}: {again}.", st.model));
                    st.copy_jobs.queue.retain(|s| *s != shot);
                    st.copy_jobs.write_after = false;
                    return;
                }
                let gaps = copy_motion::adapt_gaps(&asked.notes, &result.content);
                if !gaps.is_empty() {
                    st.copy_jobs.error = Some(format!(
                        "Shot {shot}: {} left out its {} - {again}, or add it on the For your picture tab.",
                        st.model,
                        gaps.join(", ")
                    ));
                }
                st.saved.copy.put_adapted(&saved_shot, &result.content, &asked.cast, transfer);
                if let Err(e) = st.save() {
                    app.toast(ToastKind::Error, e);
                }
                return;
            }
            if copy_motion::tidy_list(&result.content).trim().is_empty() {
                st.copy_jobs.error = Some(format!("{} gave no movements for shot {shot}: Find again.", st.model));
                st.copy_jobs.write_after = false;
                return;
            }
            if result.finish_reason == "length" {
                st.copy_jobs.error = Some(format!("Shot {shot}: the answer hit the token limit, the list may be cut."));
            }
            st.saved.copy.put(&saved_shot, &result.content);
            if let Err(e) = st.save() {
                app.toast(ToastKind::Error, e);
            }
        }
        Event::JobFailed { id: got, error } if *got == id => {
            st.copy_jobs.asking = None;
            st.copy_jobs.queue.clear();
            st.copy_jobs.write_after = false;
            st.copy_jobs.error = Some(format!("{} could not answer: {error}", st.model));
        }
        // Bonsai stopped (its power switch): nothing is asked again by itself.
        Event::JobCancelled(got) if *got == id => {
            st.copy_jobs.asking = None;
            st.copy_jobs.queue.clear();
            st.copy_jobs.write_after = false;
        }
        _ => {}
    }
}
