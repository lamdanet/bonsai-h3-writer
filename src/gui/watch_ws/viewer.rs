//! The Shots tab's player, as Convert's: the whole video large, a timeline with the cuts (orange,
//! with the shot's number) and the ticked shots (shaded) to click or drag, and the controls - to the
//! first frame, a frame back and on, play and pause, speed (1x, 1/2x, 1/4x), Loop. Each shot's own
//! picture below plays that shot by itself. Keys when no text box has focus: Space plays or
//! pauses, Left and Right step a frame, L loops.

use std::collections::VecDeque;

use bh3::frames::{self, Cuts};
use bh3::video::PlayFrames;
use eframe::egui::{self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Rect, RichText, Sense, Stroke, Ui};

use crate::gui::theme::Palette;
use crate::gui::util;
use crate::gui::widgets::{self, icons};

const SPEEDS: [(f32, &str); 3] = [(1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// The picture's height.
const VIEW_H: f32 = 330.0;
/// Frames loaded ahead of the one shown (about half a second at 30 fps).
const AHEAD: usize = 16;

/// Where the player is (not saved).
pub(super) struct Viewer {
    /// The frame shown, with its fraction (it moves on by the time passed).
    pos: f32,
    pub(super) playing: bool,
    looping: bool,
    speed: f32,
    /// When the position last moved on.
    last: f64,
    /// The last frame whose picture was ready: shown while the one due is still loading (no
    /// loading flash between frames).
    ready: Option<usize>,
    /// `BH3_WATCH_PLAY=1` (checking from scripts): play from the start, and count the frames
    /// drawn while playing and those whose picture was not ready when due.
    check: Option<(u32, u32)>,
}

impl Default for Viewer {
    fn default() -> Self {
        let check = std::env::var("BH3_WATCH_PLAY").is_ok_and(|v| v == "1").then_some((0, 0));
        Self { pos: 0.0, playing: check.is_some(), looping: true, speed: 1.0, last: 0.0, ready: None, check }
    }
}

impl Viewer {
    /// The frames it plays: the whole video.
    fn bounds(&self, f: &PlayFrames) -> (usize, usize) {
        (0, f.count.saturating_sub(1))
    }

    /// Move on by the time passed through the parts it plays (the ticked shots, one after
    /// another); after the last, from the first again (Loop) or stop.
    fn advance(&mut self, f: &PlayFrames, now: f64, parts: &[(usize, usize)]) {
        let (a, b) = self.bounds(f);
        let dt = (now - self.last).clamp(0.0, 0.25) as f32;
        self.last = now;
        if self.pos < a as f32 || self.pos >= b as f32 + 1.0 {
            self.pos = parts.first().map_or(a, |p| p.0) as f32;
        }
        if !self.playing {
            return;
        }
        // Moved (or seeked) onto a shot that is not ticked: on to the next ticked one.
        if !parts.iter().any(|&(s, e)| self.pos >= s as f32 && self.pos < e as f32 + 1.0) {
            match parts.iter().find(|&&(s, _)| s as f32 > self.pos) {
                Some(&(s, _)) => self.pos = s as f32,
                None if self.looping => self.pos = parts.first().map_or(a, |p| p.0) as f32,
                None => {
                    self.playing = false;
                    return;
                }
            }
        }
        let mut step = dt * f.fps * self.speed;
        // Through the end of a part into the next one (a long step may pass several).
        for _ in 0..parts.len() + 1 {
            let Some(at) = parts.iter().position(|&(s, e)| self.pos >= s as f32 && self.pos < e as f32 + 1.0) else {
                break;
            };
            let end = parts[at].1 as f32 + 1.0;
            if self.pos + step < end {
                self.pos += step;
                return;
            }
            step -= end - self.pos;
            match parts.get(at + 1) {
                Some(&(s, _)) => self.pos = s as f32,
                None if self.looping => self.pos = parts[0].0 as f32,
                None => {
                    self.pos = parts[at].1 as f32;
                    self.playing = false;
                    return;
                }
            }
        }
    }

    /// The frame after `frame` in playing order (round the parts).
    fn next_frame(frame: usize, parts: &[(usize, usize)]) -> usize {
        match parts.iter().position(|&(s, e)| frame >= s && frame <= e) {
            Some(at) if frame < parts[at].1 => frame + 1,
            Some(at) => parts[(at + 1) % parts.len()].0,
            None => parts.iter().find(|&&(s, _)| s > frame).or(parts.first()).map_or(frame, |p| p.0),
        }
    }

    fn seek(&mut self, frame: usize, now: f64) {
        self.pos = frame as f32;
        self.last = now;
    }
}

/// The player: the picture, the timeline and the controls.
pub(super) fn show(ui: &mut Ui, v: &mut Viewer, f: &PlayFrames, cuts: &Cuts, now: f64, shown: &mut VecDeque<String>) {
    // The ticked shots play, one after another; none ticked: the whole video.
    let end = f.count.saturating_sub(1);
    let mut parts: Vec<(usize, usize)> =
        cuts.shots().into_iter().filter(|&(s, _)| cuts.used(s)).map(|(s, e)| (s.min(end), e.min(end))).collect();
    if parts.is_empty() {
        parts.push((0, end));
    }
    v.advance(f, now, &parts);
    let (a, b) = v.bounds(f);
    let here = (v.pos.floor() as usize).clamp(a, b);
    // Keys, when no text box takes them.
    let free = ui.ctx().memory(|m| m.focused().is_none());
    if free {
        let (space, left, right, l) = ui.input(|i| {
            (
                i.key_pressed(Key::Space),
                i.key_pressed(Key::ArrowLeft),
                i.key_pressed(Key::ArrowRight),
                i.key_pressed(Key::L),
            )
        });
        if space {
            v.playing = !v.playing;
            v.last = now;
        }
        if left {
            v.playing = false;
            v.seek(here.saturating_sub(1).max(a), now);
        }
        if right {
            v.playing = false;
            v.seek((here + 1).min(b), now);
        }
        if l {
            v.looping = !v.looping;
        }
    }
    let here = (v.pos.floor() as usize).clamp(a, b);
    let ctx = ui.ctx().clone();
    let loaded = |frame: usize| {
        let uri = util::file_uri(&f.frame(frame));
        let poll = ctx.try_load_texture(&uri, egui::TextureOptions::default(), egui::SizeHint::default());
        (uri, matches!(poll, Ok(egui::load::TexturePoll::Ready { .. })))
    };
    // The next frames load while this one shows (in the order they play, round the shot).
    let mut next = here;
    for _ in 0..AHEAD.min(b - a) {
        next = Viewer::next_frame(next, &parts);
        let (uri, _) = loaded(next);
        super::remember(shown, &uri);
    }
    // The frame due, or the last one ready while it loads.
    let (uri, ready) = loaded(here);
    if let Some((drawn, late)) = v.check.as_mut().filter(|_| v.playing) {
        *drawn += 1;
        *late += u32::from(!ready);
        if *drawn % 30 == 1 {
            let line = format!("{drawn} frames drawn while playing, {late} not ready when due\n");
            let _ = std::fs::write(bh3::config::config_dir().join("viewer_check.txt"), line);
        }
    }
    let shows = match (ready, v.ready) {
        (true, _) => {
            v.ready = Some(here);
            uri
        }
        (false, Some(r)) if (a..=b).contains(&r) => util::file_uri(&f.frame(r)),
        (false, _) => uri,
    };
    super::remember(shown, &shows);
    let uri = shows;
    let max_w = ui.available_width();
    let resp = ui
        .vertical_centered(|ui| {
            let img = egui::Image::new(uri)
                .max_height(VIEW_H)
                .max_width(max_w)
                .corner_radius(CornerRadius::same(4))
                .sense(Sense::click());
            ui.add(img)
        })
        .inner;
    let tip = if v.playing { "Pause (Space)" } else { "Play (Space)" };
    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip).clicked() {
        v.playing = !v.playing;
        v.last = now;
    }
    ui.add_space(4.0);
    timeline(ui, v, f, cuts, (a, b), now);
    ui.horizontal_wrapped(|ui| {
        if widgets::icon_button(ui, icons::SKIP_BACK, "To the start of the first ticked shot").clicked() {
            v.seek(parts[0].0, now);
        }
        if widgets::icon_button(ui, icons::LEFT, "A frame back (Left)").clicked() {
            v.playing = false;
            v.seek(here.saturating_sub(1).max(a), now);
        }
        let (icon, tip) = if v.playing { (icons::PAUSE, "Pause (Space)") } else { (icons::PLAY, "Play (Space)") };
        if widgets::icon_button(ui, icon, tip).clicked() {
            v.playing = !v.playing;
            v.last = now;
        }
        if widgets::icon_button(ui, icons::RIGHT, "A frame on (Right)").clicked() {
            v.playing = false;
            v.seek((here + 1).min(b), now);
        }
        ui.add_space(6.0);
        for (speed, label) in SPEEDS {
            if ui.selectable_label((v.speed - speed).abs() < 1e-3, label).on_hover_text("Playing speed").clicked() {
                v.speed = speed;
            }
        }
        ui.add_space(6.0);
        ui.checkbox(&mut v.looping, "Loop (L)").on_hover_text("Play it over and over");
        ui.add_space(6.0);
        let t = frames::frame_time(here, f.fps);
        let shot = match cuts.at.is_empty() {
            true => String::new(),
            false => format!(" · shot {}", cuts.shot_index(here) + 1),
        };
        let text = format!("{t:.2} / {:.2} s · frame {}{shot}", f.length_s, here + 1);
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });
    let note = "Plays the ticked shots (shaded on the timeline), or the whole video when none is ticked. No sound.";
    ui.label(RichText::new(note).small().color(Palette::TEXT_FAINT));
}

/// The timeline, as Convert's: the video from left to right, the ticked shots shaded, the cuts as
/// orange lines with the shot's number and the player's position. Click or drag to move.
fn timeline(ui: &mut Ui, v: &mut Viewer, f: &PlayFrames, cuts: &Cuts, (a, b): (usize, usize), now: f64) {
    let n = (b - a + 1).max(1);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), Sense::click_and_drag());
    let w = rect.width().max(1.0);
    let x_of = |frame: f32| rect.left() + ((frame - a as f32) / n as f32).clamp(0.0, 1.0) * w;
    let frame_at = |x: f32| a + ((((x - rect.left()) / w) * n as f32).floor().max(0.0) as usize).min(n - 1);
    if resp.dragged() || resp.clicked() {
        if let Some(p) = resp.interact_pointer_pos() {
            v.seek(frame_at(p.x), now);
        }
    }
    let painter = ui.painter_at(rect.expand(2.0));
    let track =
        Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 8.0), egui::pos2(rect.right(), rect.bottom() - 6.0));
    painter.rect_filled(track, CornerRadius::same(4), Palette::INPUT);
    // The ticked shots.
    for (first, last) in cuts.shots() {
        if cuts.used(first) {
            let band = Rect::from_min_max(
                egui::pos2(x_of(first as f32), track.top()),
                egui::pos2(x_of(last as f32 + 1.0), track.bottom()),
            );
            painter.rect_filled(band, CornerRadius::ZERO, Palette::BLUE.gamma_multiply(0.18));
        }
    }
    // A shot's number only where it does not run into the one before (125 cuts made a blur).
    let mut last_label = f32::NEG_INFINITY;
    for (k, &c) in cuts.at.iter().enumerate() {
        if c <= a || c > b {
            continue;
        }
        let x = x_of(c as f32);
        let label = x - last_label >= 24.0;
        if label {
            last_label = x;
        }
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, track.bottom())],
            Stroke::new(2.0_f32, Palette::WARN),
        );
        if label {
            painter.text(
                egui::pos2(x + 3.0, rect.top()),
                Align2::LEFT_TOP,
                format!("{}", k + 2),
                FontId::proportional(9.5),
                Palette::WARN,
            );
        }
    }
    let px = x_of(v.pos);
    painter.line_segment(
        [egui::pos2(px, rect.top() + 2.0), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    // The playhead's knob, to grab.
    painter.circle_filled(egui::pos2(px, track.center().y), 6.0, Color32::WHITE);
    if let Some(p) = resp.hover_pos() {
        let fr = frame_at(p.x);
        let shot = cuts.shot_index(fr) + 1;
        resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!(
            "{:.2} s · frame {} · shot {shot}",
            frames::frame_time(fr, f.fps),
            fr + 1
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames() -> PlayFrames {
        PlayFrames { dir: std::path::PathBuf::new(), count: 100, fps: 10.0, length_s: 10.0 }
    }

    #[test]
    fn only_the_ticked_shots_play_then_loop() {
        let f = frames();
        let parts = [(10, 19), (50, 59)];
        let mut v = Viewer { playing: true, last: 0.0, ..Viewer::default() };
        v.pos = 0.0;
        // Frames drawn every 50 ms up to `to`.
        let run = |v: &mut Viewer, to: f64| {
            let mut t = v.last;
            while t + 0.05 <= to + 1e-9 {
                t += 0.05;
                v.advance(&f, t, &parts);
            }
        };
        // Starts on an unticked shot: goes to the first ticked one.
        v.advance(&f, 0.0, &parts);
        assert_eq!(v.pos.floor() as usize, 10);
        // 0.95 s at 10 fps: 9.5 frames on, still in the first part.
        run(&mut v, 0.95);
        assert_eq!(v.pos.floor() as usize, 19);
        // On past its end: into the second part, skipping 20-49.
        run(&mut v, 1.15);
        assert_eq!(v.pos.floor() as usize, 51);
        // Past the last: round to the first (Loop on).
        run(&mut v, 2.15);
        assert_eq!(v.pos.floor() as usize, 11);
        // Loop off: stops at the end of the last.
        v.looping = false;
        v.pos = 58.0;
        v.last = 3.0;
        run(&mut v, 3.25);
        assert!(!v.playing);
        assert_eq!(v.pos as usize, 59);
    }

    #[test]
    fn frames_load_in_playing_order() {
        let parts = [(10, 12), (50, 51)];
        assert_eq!(Viewer::next_frame(11, &parts), 12);
        assert_eq!(Viewer::next_frame(12, &parts), 50);
        assert_eq!(Viewer::next_frame(51, &parts), 10);
        assert_eq!(Viewer::next_frame(30, &parts), 50);
    }
}
