//! The Shots tab's player: the video (or a shot of it) large, with Convert's controls - play and
//! pause, a frame back and on, to the start, speed (1x, 1/2x, 1/4x), Loop, and a timeline with the
//! cuts to click or drag. Clicking a shot's picture plays that shot here; "Whole video" plays all.
//! Keys when no text box has focus: Space plays or pauses, Left and Right step a frame, L loops.

use std::collections::VecDeque;

use bh3::frames::{self, Cuts};
use bh3::video::PlayFrames;
use eframe::egui::{self, Align2, Color32, CornerRadius, CursorIcon, FontId, Key, Rect, RichText, Sense, Stroke, Ui};

use crate::gui::theme::{self, Palette};
use crate::gui::util;
use crate::gui::widgets::{self, icons};

const SPEEDS: [(f32, &str); 4] = [(2.0, "2x"), (1.0, "1x"), (0.5, "1/2x"), (0.25, "1/4x")];
/// The picture's height.
const VIEW_H: f32 = 330.0;
/// Frames loaded ahead of the one shown (about half a second at 30 fps).
const AHEAD: usize = 16;

/// Where the player is (not saved).
pub(super) struct Viewer {
    /// The shot it plays (first, last frame); `None`: the whole video.
    pub(super) range: Option<(usize, usize)>,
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
        Self {
            range: None,
            pos: 0.0,
            playing: check.is_some(),
            looping: true,
            speed: 1.0,
            last: 0.0,
            ready: None,
            check,
        }
    }
}

impl Viewer {
    /// Play `range` from its start (a shot's picture was clicked); the same shot again pauses or
    /// plays on.
    pub(super) fn play_shot(&mut self, range: (usize, usize), now: f64) {
        if self.range == Some(range) {
            self.playing = !self.playing;
        } else {
            self.range = Some(range);
            self.pos = range.0 as f32;
            self.playing = true;
        }
        self.last = now;
    }

    /// The frames it plays.
    fn bounds(&self, f: &PlayFrames) -> (usize, usize) {
        let end = f.count.saturating_sub(1);
        match self.range {
            Some((a, b)) => (a.min(end), b.min(end)),
            None => (0, end),
        }
    }

    /// Move on by the time passed; at the end, from the start again (Loop) or stop.
    fn advance(&mut self, f: &PlayFrames, now: f64) {
        let (a, b) = self.bounds(f);
        let dt = (now - self.last).clamp(0.0, 0.25) as f32;
        self.last = now;
        if self.pos < a as f32 || self.pos >= b as f32 + 1.0 {
            self.pos = a as f32;
        }
        if !self.playing {
            return;
        }
        self.pos += dt * f.fps * self.speed;
        if self.pos >= b as f32 + 1.0 {
            match self.looping {
                true => self.pos = a as f32 + (self.pos - b as f32 - 1.0) % ((b - a + 1) as f32),
                false => {
                    self.pos = b as f32;
                    self.playing = false;
                }
            }
        }
    }

    fn seek(&mut self, frame: usize, now: f64) {
        self.pos = frame as f32;
        self.last = now;
    }
}

/// The player: the picture, the timeline and the controls.
pub(super) fn show(ui: &mut Ui, v: &mut Viewer, f: &PlayFrames, cuts: &Cuts, now: f64, shown: &mut VecDeque<String>) {
    v.advance(f, now);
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
    for k in 1..=AHEAD.min(b - a) {
        let next = a + (here - a + k) % (b - a + 1);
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
        if widgets::icon_button(ui, icons::SKIP_BACK, "To the start").clicked() {
            v.seek(a, now);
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
        let label = if v.range.is_some() { "Loop the shot (L)" } else { "Loop (L)" };
        ui.checkbox(&mut v.looping, label).on_hover_text("Play it over and over");
        ui.add_space(6.0);
        if v.range.is_some() && ui.button("Whole video").on_hover_text("Play the whole video, not one shot").clicked() {
            v.range = None;
            v.last = now;
        }
        let t = frames::frame_time(here, f.fps);
        let shot = cuts.shot_index(here) + 1;
        let text = match v.range {
            Some(_) => {
                let (sa, sb) = (frames::frame_time(a, f.fps), frames::frame_time(b + 1, f.fps));
                format!("{:.2} / {:.2} s · shot {shot} ({sa:.2} - {sb:.2} s) · frame {}", t - sa, sb - sa, here + 1)
            }
            None => format!("{t:.2} / {:.2} s · shot {shot} · frame {}", f.length_s, here + 1),
        };
        ui.label(RichText::new(text).small().color(Palette::TEXT_DIM));
    });
    ui.label(RichText::new("The player has no sound.").small().color(Palette::TEXT_FAINT));
}

/// The timeline of what plays (the shot, or the whole video with its cuts): click or drag to move.
fn timeline(ui: &mut Ui, v: &mut Viewer, f: &PlayFrames, cuts: &Cuts, (a, b): (usize, usize), now: f64) {
    let n = (b - a + 1).max(1);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 28.0), Sense::click_and_drag());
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
        Rect::from_min_max(egui::pos2(rect.left(), rect.top() + 8.0), egui::pos2(rect.right(), rect.bottom() - 4.0));
    painter.rect_filled(track, CornerRadius::same(4), Palette::INPUT);
    let done = Rect::from_min_max(track.min, egui::pos2(x_of(v.pos), track.bottom()));
    painter.rect_filled(done, CornerRadius::same(4), theme::accent(ui.ctx()).gamma_multiply(0.45));
    for (k, &c) in cuts.at.iter().enumerate() {
        if c <= a || c > b {
            continue;
        }
        let x = x_of(c as f32);
        painter.line_segment(
            [egui::pos2(x, rect.top()), egui::pos2(x, track.bottom())],
            Stroke::new(2.0_f32, Palette::WARN),
        );
        painter.text(
            egui::pos2(x + 3.0, rect.top()),
            Align2::LEFT_TOP,
            format!("{}", k + 2),
            FontId::proportional(9.5),
            Palette::WARN,
        );
    }
    let px = x_of(v.pos);
    painter.line_segment(
        [egui::pos2(px, rect.top() + 2.0), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    if let Some(p) = resp.hover_pos() {
        let fr = frame_at(p.x);
        resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!(
            "{:.2} s · frame {}",
            frames::frame_time(fr, f.fps),
            fr + 1
        ));
    }
}
