//! Camera workspace: each shot's camera of a prompt in 3D.
//!
//! The prompt's `[Shot N]` lines are read into cameras ([`camera::spec_of`]: shot size, facing,
//! height, move) and drawn around a 1.65 m figure that faces the front: the shot size sets the
//! distance, the facing the angle around her (front, three-quarter, side, behind), the height a
//! low, eye-level or high camera; a pull-back, push-in, arc, pan or track moves along the
//! timeline. The scene is drawn with egui's painter (a small perspective projection, no 3D
//! engine): drag to orbit, scroll to zoom. The inset shows what the camera of the moment frames.

use bh3::camera::{self, Facing, Height, Move, Size, Spec};
use bh3::lengths;
use bh3::variants;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Layout, Margin, Pos2, Rect, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui,
};

use super::app::AppState;
use super::theme::{self, Palette};
use super::widgets::{self, icons};

/// A point in metres: x to her left (seen from the front camera), y up, z toward the front.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl V3 {
    const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
    fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    fn scale(self, k: f32) -> V3 {
        V3::new(self.x * k, self.y * k, self.z * k)
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn cross(self, o: V3) -> V3 {
        V3::new(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    fn norm(self) -> V3 {
        let l = self.len().max(1e-6);
        self.scale(1.0 / l)
    }
}

/// A camera: where it is and what it looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cam {
    pub eye: V3,
    pub target: V3,
}

/// Vertical field of view of a shot camera (a 2:3 portrait frame).
const SHOT_FOV_DEG: f32 = 40.0;

/// How much of her a shot size frames, top to bottom (m): head and shoulders, waist up, thighs
/// up, head to toe with a little room.
fn framed_height(size: Size) -> f32 {
    match size {
        Size::CloseUp => 0.5,
        Size::Waist => 0.85,
        Size::Thighs => 1.25,
        Size::Full => 1.95,
    }
}

/// How far the camera stands for a shot size (m): the framed height fills the frame.
fn distance(size: Size) -> f32 {
    framed_height(size) / 2.0 / (SHOT_FOV_DEG.to_radians() / 2.0).tan()
}

/// The height the camera aims at for a shot size (m): the middle of what it frames.
fn aim(size: Size) -> f32 {
    match size {
        Size::CloseUp => 1.52,
        Size::Waist => 1.38,
        Size::Thighs => 1.17,
        Size::Full => 0.9,
    }
}

/// The camera of a shot at `u` (0..1 through the shot): a pull-back or push-in happens in the
/// first 40 % of the shot, an arc, pan or track across all of it.
pub fn shot_camera(spec: &Spec, u: f32) -> Cam {
    let u = u.clamp(0.0, 1.0);
    let start = spec.size.unwrap_or(Size::Thighs);
    let size_move = ((u / 0.4).min(1.0) * std::f32::consts::FRAC_PI_2).sin();
    let (dist, aim_y) = match spec.movement {
        Some(Move::PullBack) => {
            let end = spec.end_size.unwrap_or(Size::Full);
            (
                distance(start) + (distance(end) - distance(start)) * size_move,
                aim(start) + (aim(end) - aim(start)) * size_move,
            )
        }
        Some(Move::PushIn) => {
            let end = spec.end_size.unwrap_or(Size::CloseUp);
            (
                distance(start) + (distance(end) - distance(start)) * size_move,
                aim(start) + (aim(end) - aim(start)) * size_move,
            )
        }
        _ => (distance(start), aim(start)),
    };
    let mut angle = spec.facing.unwrap_or(Facing::Front).degrees();
    if spec.movement == Some(Move::Orbit) {
        angle += 60.0 * u;
    }
    let rad = angle.to_radians();
    let height = match spec.height.unwrap_or(Height::Level) {
        Height::Low => 0.45,
        Height::Level => 1.45,
        Height::High => 2.45,
    };
    // In front is +z; the angle turns the camera to her left (+x) around her.
    let around = V3::new(rad.sin(), 0.0, rad.cos());
    let mut eye = V3::new(around.x * dist, height, around.z * dist);
    let mut target = V3::new(0.0, aim_y, 0.0);
    match spec.movement {
        Some(Move::Track) => {
            let side = V3::new(around.z, 0.0, -around.x).scale(0.9 * (u - 0.5));
            eye = eye.add(side);
            target = target.add(side);
        }
        Some(Move::Pan) => {
            let side = V3::new(around.z, 0.0, -around.x).scale(0.6 * (u - 0.5));
            target = target.add(side);
        }
        _ => {}
    }
    Cam { eye, target }
}

/// A view to draw from: its eye, the point it looks at, its vertical field of view.
#[derive(Debug, Clone, Copy)]
struct View {
    eye: V3,
    target: V3,
    fov_deg: f32,
}

impl View {
    /// `p` on `rect` (perspective; `None` behind the eye).
    fn project(&self, p: V3, rect: Rect) -> Option<Pos2> {
        let forward = self.target.sub(self.eye).norm();
        let up_hint = if forward.y.abs() > 0.98 { V3::new(0.0, 0.0, -1.0) } else { V3::new(0.0, 1.0, 0.0) };
        let right = forward.cross(up_hint).norm();
        let up = right.cross(forward);
        let d = p.sub(self.eye);
        let z = d.dot(forward);
        if z < 0.05 {
            return None;
        }
        let f = rect.height() / 2.0 / (self.fov_deg.to_radians() / 2.0).tan();
        Some(Pos2::new(rect.center().x + d.dot(right) / z * f, rect.center().y - d.dot(up) / z * f))
    }
}

/// The figure as line segments (1.65 m, facing +z), and the arrow that shows her front.
fn figure() -> (Vec<(V3, V3)>, (V3, V3)) {
    let p = V3::new;
    let lines = vec![
        // legs
        (p(0.1, 0.0, 0.02), p(0.1, 0.48, 0.0)),
        (p(0.1, 0.48, 0.0), p(0.13, 0.92, 0.0)),
        (p(-0.1, 0.0, 0.02), p(-0.1, 0.48, 0.0)),
        (p(-0.1, 0.48, 0.0), p(-0.13, 0.92, 0.0)),
        // hips, body, shoulders
        (p(-0.17, 0.92, 0.0), p(0.17, 0.92, 0.0)),
        (p(0.0, 0.92, 0.0), p(0.0, 1.38, 0.0)),
        (p(-0.2, 1.36, 0.0), p(0.2, 1.36, 0.0)),
        (p(-0.17, 0.92, 0.0), p(-0.2, 1.36, 0.0)),
        (p(0.17, 0.92, 0.0), p(0.2, 1.36, 0.0)),
        // arms
        (p(0.2, 1.36, 0.0), p(0.26, 1.08, 0.02)),
        (p(0.26, 1.08, 0.02), p(0.27, 0.82, 0.05)),
        (p(-0.2, 1.36, 0.0), p(-0.26, 1.08, 0.02)),
        (p(-0.26, 1.08, 0.02), p(-0.27, 0.82, 0.05)),
        // neck
        (p(0.0, 1.38, 0.0), p(0.0, 1.45, 0.0)),
    ];
    (lines, (p(0.0, 1.2, 0.05), p(0.0, 1.2, 0.35)))
}

/// The head: a ring of points around (0, 1.55, 0).
fn head(segments: usize, facing_camera: V3) -> Vec<V3> {
    // Drawn as a circle facing the viewer: two axes perpendicular to the view direction.
    let n = facing_camera.norm();
    let a = n.cross(V3::new(0.0, 1.0, 0.0)).norm();
    let a = if a.len() < 0.5 { V3::new(1.0, 0.0, 0.0) } else { a };
    let b = n.cross(a).norm();
    (0..=segments)
        .map(|i| {
            let t = i as f32 / segments as f32 * std::f32::consts::TAU;
            V3::new(0.0, 1.56, 0.0).add(a.scale(0.11 * t.cos())).add(b.scale(0.12 * t.sin()))
        })
        .collect()
}

#[derive(Default)]
pub struct CameraState {
    prompt: String,
    /// Where the prompt came from.
    source: String,
    /// Time in the clip (s).
    time: f32,
    /// Playing since (app time, clip time then).
    playing: Option<(f64, f32)>,
    /// The orbit view: turn around the figure (deg), tilt (deg), distance (m).
    yaw: f32,
    pitch: f32,
    dist: f32,
    /// The prompt's shots and cameras (parsed when the prompt changes).
    parsed: Option<(String, Vec<variants::Shot>, Vec<Spec>)>,
    /// The clip's real length when the prompt came from a page (else it is estimated).
    length_s: Option<f32>,
}

impl CameraState {
    fn shots(&mut self) -> (Vec<variants::Shot>, Vec<Spec>) {
        if self.parsed.as_ref().is_none_or(|(p, ..)| *p != self.prompt) {
            let shots = variants::parts(&self.prompt).map(|p| p.shots).unwrap_or_default();
            let specs = shots.iter().map(|s| camera::spec_of(&s.text)).collect();
            self.parsed = Some((self.prompt.clone(), shots, specs));
        }
        self.parsed.as_ref().map(|(_, s, c)| (s.clone(), c.clone())).unwrap_or_default()
    }

    fn orbit(&self) -> View {
        let (yaw, pitch) = (self.yaw.to_radians(), self.pitch.to_radians());
        let dist = if self.dist <= 0.0 { 6.0 } else { self.dist };
        let target = V3::new(0.0, 0.9, 0.0);
        let eye = target.add(V3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos()).scale(dist));
        View { eye, target, fov_deg: 45.0 }
    }
}

/// The real length of the clip of a page's prompt (H3 renders a little more than the duration).
fn page_length(app: &AppState, page: super::app::Workspace) -> Option<f32> {
    let spec = super::write::page_state(app, page).spec();
    (spec.duration_s > 0).then(|| bh3::lengths::real_seconds(spec.duration_s as f32))
}

/// The clip's length without a page: the last shot plus about one shot's length.
fn clip_length(shots: &[variants::Shot]) -> f32 {
    let last = shots.last().map_or(0.0, |s| s.start_s);
    let mean = if shots.len() > 1 { last / (shots.len() - 1) as f32 } else { 3.0 };
    last + mean.clamp(1.5, 4.0)
}

/// The shot at `time` and how far through it (0..1).
fn shot_at(shots: &[variants::Shot], time: f32, length: f32) -> Option<(usize, f32)> {
    let i = shots.iter().rposition(|s| s.start_s <= time + 1e-4)?;
    let end = shots.get(i + 1).map_or(length, |s| s.start_s);
    let span = (end - shots[i].start_s).max(1e-3);
    Some((i, ((time - shots[i].start_s) / span).clamp(0.0, 1.0)))
}

#[derive(Default)]
struct Actions {
    from_motion: bool,
    from_review: bool,
    toggle_play: bool,
    seek: Option<f32>,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    // It follows the Motion page's prompt (else Write's) until another one is taken or pasted.
    let following = app.camera.source.is_empty()
        || app.camera.source.starts_with("the Motion")
        || app.camera.source.starts_with("the Write");
    let (latest, page) = super::write::latest_prompt(app);
    if following && !latest.trim().is_empty() && latest != app.camera.prompt {
        app.camera.prompt = latest.to_string();
        app.camera.source = format!("the {} page", page.label());
        app.camera.length_s = page_length(app, page);
    }
    let (shots, _) = app.camera.shots();
    let length = app
        .camera
        .length_s
        .filter(|l| shots.last().is_none_or(|s| *l > s.start_s))
        .unwrap_or_else(|| clip_length(&shots));
    if let Some((since, from)) = app.camera.playing {
        let t = from + (app.time - since) as f32;
        if t >= length {
            app.camera.time = length;
            app.camera.playing = None;
        } else {
            app.camera.time = t;
            ctx.request_repaint();
        }
    }
    let mut acts = Actions::default();
    egui::SidePanel::left("camera-left")
        .resizable(true)
        .default_width(300.0)
        .width_range(240.0..=440.0)
        .frame(egui::Frame::new().fill(Palette::SIDE).inner_margin(Margin::same(10)))
        .show(ctx, |ui| left_panel(ui, &mut app.camera, length, &mut acts));
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(Palette::REGION).inner_margin(Margin::same(10)))
        .show(ctx, |ui| scene(ui, &mut app.camera, length, &mut acts));
    if acts.from_motion {
        let (latest, page) = super::write::latest_prompt(app);
        app.camera.prompt = latest.to_string();
        app.camera.source = format!("the {} page", page.label());
        app.camera.length_s = page_length(app, page);
    }
    if acts.from_review {
        app.camera.prompt = app.review.prompt_text().to_string();
        app.camera.source = "the Review workspace".to_string();
        app.camera.length_s = None;
    }
    if let Some(t) = acts.seek {
        app.camera.time = t.clamp(0.0, length);
        if app.camera.playing.is_some() {
            app.camera.playing = Some((app.time, app.camera.time));
        }
    }
    if acts.toggle_play {
        let cs = &mut app.camera;
        cs.playing = match cs.playing {
            Some(_) => None,
            None => Some((app.time, if cs.time >= length - 0.01 { 0.0 } else { cs.time })),
        };
    }
}

fn left_panel(ui: &mut Ui, cs: &mut CameraState, length: f32, acts: &mut Actions) {
    let (shots, specs) = cs.shots();
    ScrollArea::vertical().id_salt("camera-left-scroll").auto_shrink([false, false]).show(ui, |ui| {
        let title = match shots.len() {
            0 => "Prompt".to_string(),
            n => format!("Prompt  ·  {n} shots"),
        };
        widgets::panel(ui, "camera-prompt", &title, false, |ui| {
            if !cs.source.is_empty() {
                ui.label(RichText::new(format!("From {}.", cs.source)).small().color(Palette::TEXT_DIM));
            }
            ui.horizontal_wrapped(|ui| {
                if ui.small_button("Take Motion's prompt").clicked() {
                    acts.from_motion = true;
                }
                if ui.small_button("Take Review's prompt").clicked() {
                    acts.from_review = true;
                }
            });
            if ui
                .add(
                    TextEdit::multiline(&mut cs.prompt)
                        .id_salt("camera-prompt-text")
                        .font(egui::TextStyle::Monospace)
                        .desired_rows(8)
                        .desired_width(f32::INFINITY)
                        .hint_text("Paste a prompt with [Shot N] lines"),
                )
                .changed()
            {
                cs.source = "your text".to_string();
            }
        });
        widgets::panel(ui, "camera-shots", "Shots", true, |ui| {
            if shots.is_empty() {
                ui.label(RichText::new("The prompt's [Shot N] lines show here.").small().color(Palette::TEXT_DIM));
                return;
            }
            let current = shot_at(&shots, cs.time, length).map(|(i, _)| i);
            for (i, (shot, spec)) in shots.iter().zip(&specs).enumerate() {
                let selected = current == Some(i);
                let frame = egui::Frame::new()
                    .fill(if selected { Palette::WIDGET } else { Palette::WIDGET.gamma_multiply(0.45) })
                    .stroke(if selected { Stroke::new(1.0_f32, shot_color(ui, i)) } else { Stroke::NONE })
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(8, 6));
                let resp = frame
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(format!("Shot {}", i + 1)).strong().color(shot_color(ui, i)));
                            ui.label(
                                RichText::new(lengths::shot_timestamp(shot.start_s)).small().color(Palette::TEXT_FAINT),
                            );
                        });
                        ui.label(RichText::new(spec.summary()).small().color(Palette::TEXT_DIM));
                    })
                    .response
                    .interact(Sense::click())
                    .on_hover_text(shot.text.as_str());
                if resp.clicked() {
                    acts.seek = Some(shot.start_s);
                }
                ui.add_space(3.0);
            }
            ui.label(
                RichText::new(
                    "What it is for: see before rendering whether each shot's words ask for the camera of the \
                     video's shot - how close, from which side, how high, how it moves. If one is wrong, change \
                     that [Shot N]'s first sentence. Cameras are read from the words; one the words do not name \
                     stands at eye level in front.",
                )
                .small()
                .color(Palette::TEXT_FAINT),
            );
        });
    });
}

/// A colour per shot (the accent turned around the hue circle).
fn shot_color(ui: &Ui, i: usize) -> Color32 {
    const COLORS: [Color32; 6] = [
        Color32::from_rgb(120, 170, 255),
        Color32::from_rgb(255, 170, 90),
        Color32::from_rgb(120, 220, 150),
        Color32::from_rgb(240, 110, 150),
        Color32::from_rgb(200, 150, 255),
        Color32::from_rgb(240, 220, 100),
    ];
    let _ = ui;
    COLORS[i % COLORS.len()]
}

/// The 3D view, the camera's own view and the timeline.
fn scene(ui: &mut Ui, cs: &mut CameraState, length: f32, acts: &mut Actions) {
    let (shots, specs) = cs.shots();
    if shots.is_empty() {
        ui.centered_and_justified(|ui| {
            ui.label(
                RichText::new("Write a motion prompt on the Motion page, or paste one on the left, to see its cameras")
                    .color(Palette::TEXT_DIM),
            );
        });
        return;
    }
    let avail = ui.available_size();
    let controls_h = 70.0;
    let view_h = (avail.y - controls_h).max(200.0);
    let inset_w = (view_h * 2.0 / 3.0 * 0.62).min(avail.x * 0.3).max(0.0);
    let current = shot_at(&shots, cs.time, length);
    ui.horizontal_top(|ui| {
        // The orbit view.
        let (rect, resp) =
            // Never negative: the first frame after a start has no window size yet.
            ui.allocate_exact_size(egui::vec2((avail.x - inset_w - 12.0).max(1.0), view_h), Sense::click_and_drag());
        if resp.dragged() {
            let d = resp.drag_delta();
            cs.yaw -= d.x * 0.4;
            cs.pitch = (cs.pitch + d.y * 0.3).clamp(-10.0, 85.0);
        }
        if resp.double_clicked() {
            (cs.yaw, cs.pitch, cs.dist) = (30.0, 18.0, 0.0);
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if scroll != 0.0 {
                let d = if cs.dist <= 0.0 { 6.0 } else { cs.dist };
                cs.dist = (d * (1.0 - scroll * 0.002)).clamp(2.0, 20.0);
            }
        }
        if cs.dist <= 0.0 && cs.yaw == 0.0 && cs.pitch == 0.0 {
            (cs.yaw, cs.pitch) = (30.0, 18.0);
        }
        draw_orbit(ui, rect, cs.orbit(), &shots, &specs, current, length);
        // Preset views over the corner.
        let mut corner =
            ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink(8.0)).layout(Layout::left_to_right(Align::Min)));
        for (label, yaw, pitch) in [("Front", 0.0, 8.0), ("Side", 90.0, 8.0), ("Top", 0.0, 85.0), ("3/4", 30.0, 18.0)] {
            if corner.small_button(label).clicked() {
                (cs.yaw, cs.pitch) = (yaw, pitch);
            }
        }
        ui.add_space(12.0);
        // What the camera of the moment frames.
        ui.vertical(|ui| {
            let (inset, _) = ui.allocate_exact_size(egui::vec2(inset_w, inset_w * 1.5), Sense::hover());
            if let Some((i, u)) = current {
                draw_camera_view(ui, inset, shot_camera(&specs[i], u), shot_color(ui, i));
                ui.label(
                    RichText::new(format!("Shot {} - what the camera sees", i + 1)).small().color(Palette::TEXT_DIM),
                );
                ui.label(RichText::new(specs[i].summary()).small());
            }
        });
    });
    ui.add_space(6.0);
    if let Some(t) = timeline(ui, &shots, cs.time, length) {
        acts.seek = Some(t);
    }
    ui.horizontal(|ui| {
        let (icon, tip) = if cs.playing.is_some() {
            (icons::PAUSE, "Pause")
        } else {
            (icons::PLAY, "Play the cameras through the clip")
        };
        if widgets::icon_button(ui, icon, tip).clicked() {
            acts.toggle_play = true;
        }
        if widgets::icon_button(ui, icons::SKIP_BACK, "Start").clicked() {
            acts.seek = Some(0.0);
        }
        let mut text = format!("{} / {}", lengths::shot_timestamp(cs.time), lengths::shot_timestamp(length));
        if let Some((i, _)) = current {
            text.push_str(&format!("  ·  shot {}", i + 1));
        }
        ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.label(
                RichText::new("Drag to turn, scroll to zoom, double-click to reset").small().color(Palette::TEXT_FAINT),
            );
        });
    });
}

fn line(painter: &egui::Painter, view: &View, rect: Rect, a: V3, b: V3, stroke: Stroke) {
    if let (Some(p), Some(q)) = (view.project(a, rect), view.project(b, rect)) {
        painter.line_segment([p, q], stroke);
    }
}

/// A camera body: its frustum (a 2:3 frame) toward its target.
fn draw_frustum(painter: &egui::Painter, view: &View, rect: Rect, cam: Cam, color: Color32, strong: bool) {
    let forward = cam.target.sub(cam.eye).norm();
    let right = forward.cross(V3::new(0.0, 1.0, 0.0)).norm();
    let up = right.cross(forward);
    let depth = if strong { 0.45 } else { 0.3 };
    let half_h = depth * (SHOT_FOV_DEG.to_radians() / 2.0).tan();
    let half_w = half_h * 2.0 / 3.0;
    let center = cam.eye.add(forward.scale(depth));
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(sx, sy)| center.add(right.scale(sx * half_w)).add(up.scale(sy * half_h)));
    let stroke = Stroke::new(if strong { 2.0_f32 } else { 1.0 }, color);
    for i in 0..4 {
        line(painter, view, rect, cam.eye, corners[i], stroke);
        line(painter, view, rect, corners[i], corners[(i + 1) % 4], stroke);
    }
    if strong {
        // The line of sight to what it frames.
        line(painter, view, rect, cam.eye, cam.target, Stroke::new(1.0_f32, color.gamma_multiply(0.5)));
    }
}

fn draw_orbit(
    ui: &Ui,
    rect: Rect,
    view: View,
    shots: &[variants::Shot],
    specs: &[Spec],
    current: Option<(usize, f32)>,
    length: f32,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(6), Color32::from_rgb(16, 18, 23));
    // Ground grid.
    let grid = Stroke::new(1.0_f32, Color32::from_rgb(40, 44, 54));
    for i in -8..=8 {
        let k = i as f32 * 0.5;
        line(&painter, &view, rect, V3::new(k, 0.0, -4.0), V3::new(k, 0.0, 4.0), grid);
        line(&painter, &view, rect, V3::new(-4.0, 0.0, k), V3::new(4.0, 0.0, k), grid);
    }
    // "front" on the ground.
    if let Some(p) = view.project(V3::new(0.0, 0.0, 4.2), rect) {
        painter.text(p, egui::Align2::CENTER_CENTER, "front", egui::FontId::proportional(11.0), Palette::TEXT_FAINT);
    }
    // The figure.
    let (lines, front) = figure();
    let body = Stroke::new(2.0_f32, Color32::from_rgb(220, 222, 228));
    for (a, b) in lines {
        line(&painter, &view, rect, a, b, body);
    }
    let ring: Vec<Pos2> =
        head(20, view.eye.sub(V3::new(0.0, 1.56, 0.0))).into_iter().filter_map(|p| view.project(p, rect)).collect();
    if ring.len() > 2 {
        painter.add(egui::Shape::line(ring, body));
    }
    line(&painter, &view, rect, front.0, front.1, Stroke::new(2.0_f32, theme::accent(ui.ctx())));
    // Every shot's camera, its path when it moves, the current one strong.
    let mut labels: Vec<(Pos2, String, Color32)> = Vec::new();
    for (i, (shot, spec)) in shots.iter().zip(specs).enumerate() {
        let color = shot_color(ui, i);
        let is_current = current.is_some_and(|(c, _)| c == i);
        let moves = spec.movement.is_some_and(|m| m != Move::Static);
        if moves {
            let path: Vec<Pos2> =
                (0..=16).filter_map(|k| view.project(shot_camera(spec, k as f32 / 16.0).eye, rect)).collect();
            if path.len() > 1 {
                painter.add(egui::Shape::line(path, Stroke::new(1.0_f32, color.gamma_multiply(0.6))));
            }
        }
        let u = match current {
            Some((c, u)) if c == i => u,
            _ => 0.0,
        };
        let cam = shot_camera(spec, u);
        draw_frustum(
            &painter,
            &view,
            rect,
            cam,
            if is_current { color } else { color.gamma_multiply(0.45) },
            is_current,
        );
        if let Some(p) = view.project(cam.eye.add(V3::new(0.0, 0.18, 0.0)), rect) {
            match labels.iter_mut().find(|(q, ..)| q.distance(p) < 14.0) {
                Some((_, text, _)) => text.push_str(&format!("·{}", i + 1)),
                None => labels.push((p, format!("{}", i + 1), color)),
            }
        }
        let _ = (shot, length);
    }
    for (p, text, color) in labels {
        painter.text(p, egui::Align2::CENTER_BOTTOM, text, egui::FontId::proportional(13.0), color);
    }
}

/// What a shot camera frames: the figure and the ground through a 2:3 frame.
pub(super) fn draw_camera_view(ui: &Ui, rect: Rect, cam: Cam, color: Color32) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgb(28, 31, 38));
    let view = View { eye: cam.eye, target: cam.target, fov_deg: SHOT_FOV_DEG };
    let grid = Stroke::new(1.0_f32, Color32::from_rgb(52, 56, 66));
    for i in -8..=8 {
        let k = i as f32 * 0.5;
        line(&painter, &view, rect, V3::new(k, 0.0, -4.0), V3::new(k, 0.0, 4.0), grid);
        line(&painter, &view, rect, V3::new(-4.0, 0.0, k), V3::new(4.0, 0.0, k), grid);
    }
    let (lines, front) = figure();
    let body = Stroke::new(2.5_f32, Color32::from_rgb(230, 232, 238));
    for (a, b) in lines {
        line(&painter, &view, rect, a, b, body);
    }
    let ring: Vec<Pos2> =
        head(24, cam.eye.sub(V3::new(0.0, 1.56, 0.0))).into_iter().filter_map(|p| view.project(p, rect)).collect();
    if ring.len() > 2 {
        painter.add(egui::Shape::line(ring, body));
    }
    line(&painter, &view, rect, front.0, front.1, Stroke::new(2.0_f32, theme::accent(ui.ctx())));
    painter.rect_stroke(rect, CornerRadius::same(4), Stroke::new(1.5_f32, color), egui::StrokeKind::Inside);
}

/// The clip's timeline with the shots; returns the time clicked or dragged to.
fn timeline(ui: &mut Ui, shots: &[variants::Shot], time: f32, length: f32) -> Option<f32> {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let x_of = |t: f32| rect.left() + (t / length.max(0.001)).clamp(0.0, 1.0) * rect.width();
    painter.rect_filled(rect, CornerRadius::same(4), Palette::WIDGET);
    for (i, shot) in shots.iter().enumerate() {
        let end = shots.get(i + 1).map_or(length, |s| s.start_s);
        let seg = Rect::from_min_max(Pos2::new(x_of(shot.start_s), rect.top()), Pos2::new(x_of(end), rect.bottom()));
        painter.rect_filled(
            seg.shrink2(egui::vec2(0.5, 0.0)),
            CornerRadius::same(3),
            shot_color(ui, i).gamma_multiply(0.25),
        );
        painter.text(
            seg.left_center() + egui::vec2(5.0, 0.0),
            egui::Align2::LEFT_CENTER,
            format!("{}", i + 1),
            egui::FontId::proportional(11.0),
            shot_color(ui, i),
        );
    }
    let x = x_of(time);
    painter.line_segment([Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())], Stroke::new(2.0_f32, Color32::WHITE));
    let pointer = resp.interact_pointer_pos().filter(|_| resp.clicked() || resp.dragged())?;
    Some(((pointer.x - rect.left()) / rect.width()).clamp(0.0, 1.0) * length)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(text: &str) -> Spec {
        camera::spec_of(text)
    }

    #[test]
    fn a_shots_words_place_its_camera() {
        let front = shot_camera(&spec("A medium shot from the thighs up, facing the camera, eye level."), 0.0);
        assert!(front.eye.z > 1.5 && front.eye.x.abs() < 1e-4, "in front: {front:?}");
        assert!((front.eye.y - 1.45).abs() < 1e-4);
        let behind = shot_camera(&spec("A medium shot from behind at eye level."), 0.0);
        assert!(behind.eye.z < -1.5, "behind: {behind:?}");
        let side = shot_camera(&spec("A medium shot from the thighs up, her left side to the camera."), 0.0);
        assert!(side.eye.x > 1.5 && side.eye.z.abs() < 1e-3, "at her left: {side:?}");
        let low = shot_camera(&spec("A low-angle medium shot from the thighs up."), 0.0);
        assert!(low.eye.y < 0.6 && low.target.y > low.eye.y, "low, looking up: {low:?}");
        // Closer for a closer shot.
        let close = shot_camera(&spec("A close-up of her face."), 0.0);
        let wide = shot_camera(&spec("A wide full-body shot."), 0.0);
        assert!(close.eye.len() < front.eye.len() && front.eye.len() < wide.eye.len());
    }

    #[test]
    fn each_shot_size_frames_its_part_of_her() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), egui::vec2(200.0, 300.0));
        let at = |text: &str, y: f32| {
            let cam = shot_camera(&spec(text), 0.0);
            let view = View { eye: cam.eye, target: cam.target, fov_deg: SHOT_FOV_DEG };
            view.project(V3::new(0.0, y, 0.0), rect).map(|p| rect.contains(p))
        };
        // Thighs up: her head and her thighs in the frame, her feet out of it.
        let thighs = "A medium shot from the thighs up, facing the camera, eye level.";
        assert_eq!((at(thighs, 1.7), at(thighs, 0.65), at(thighs, 0.05)), (Some(true), Some(true), Some(false)));
        // Full body: head to feet.
        let full = "A wide full-body shot, facing the camera, eye level.";
        assert_eq!((at(full, 1.7), at(full, 0.02)), (Some(true), Some(true)));
        // A close-up: her face, not her waist.
        let close = "A close-up of the head and shoulders, eye level.";
        assert_eq!((at(close, 1.6), at(close, 1.0)), (Some(true), Some(false)));
    }

    #[test]
    fn a_pull_back_moves_out_in_the_first_part_of_the_shot() {
        let s = spec(
            "A medium shot from the thighs up, facing the camera, eye level, then pulls back to a wide full-body shot.",
        );
        let (start, mid, end) = (shot_camera(&s, 0.0), shot_camera(&s, 0.2), shot_camera(&s, 0.5));
        assert!(start.eye.z < mid.eye.z && mid.eye.z < end.eye.z);
        assert!((end.eye.z - distance(Size::Full)).abs() < 1e-3, "full body after 40 %: {end:?}");
        assert_eq!(shot_camera(&s, 0.9), end);
    }

    #[test]
    fn the_view_projects_what_it_looks_at_to_the_middle() {
        let rect = Rect::from_min_size(Pos2::new(0.0, 0.0), egui::vec2(200.0, 300.0));
        let view = View { eye: V3::new(0.0, 1.45, 2.2), target: V3::new(0.0, 1.1, 0.0), fov_deg: SHOT_FOV_DEG };
        let p = view.project(view.target, rect).expect("in front");
        assert!((p.x - 100.0).abs() < 0.01 && (p.y - 150.0).abs() < 0.01, "{p:?}");
        assert!(view.project(V3::new(0.0, 1.45, 3.0), rect).is_none(), "behind the camera");
        // Higher is up on the screen.
        let above = view.project(V3::new(0.0, 1.8, 0.0), rect).unwrap();
        assert!(above.y < p.y);
    }

    #[test]
    fn the_shot_and_its_progress_come_from_the_time() {
        let shots: Vec<variants::Shot> = [0.0, 3.036, 4.605]
            .iter()
            .enumerate()
            .map(|(i, s)| variants::Shot { number: i + 1, start_s: *s, text: String::new() })
            .collect();
        let length = clip_length(&shots);
        assert!((length - 4.605 * 1.5).abs() < 1e-3, "the last shot plus a mean shot: {length}");
        assert_eq!(shot_at(&shots, 1.518, length).map(|(i, u)| (i, (u * 100.0).round())), Some((0, 50.0)));
        assert_eq!(shot_at(&shots, 3.036, length).map(|(i, _)| i), Some(1));
    }
}
