//! Pieces the prompt pages share: whether the model can take a job ([`bonsai_blocked`],
//! [`needs_start`]) and picture covers ([`paint_cover`]).

use bh3::server::ServerState;
use bh3::service::StatusSnapshot;
use eframe::egui::{self, CornerRadius, Rect, Ui};

use super::app::AppState;

/// Whether the model can take a job now and what to say about it.
struct BonsaiView {
    /// It can take a job (running, starting, or auto-start can start it).
    can_run: bool,
    /// Why it cannot (or what happens first).
    hint: Option<String>,
    /// It is stopped and does not start by itself: the main button starts it first.
    start_first: bool,
}

/// What the main buttons need to know about the model (the service starts it by itself with
/// auto-start; else the user's click does, see [`needs_start`]).
fn bonsai_view(app: &AppState) -> BonsaiView {
    let status = &app.status;
    let known = *status != StatusSnapshot::default();
    let model = app.model_name();
    let (can_run, hint) = match &status.state {
        _ if !known => (true, None),
        ServerState::Ready => (true, None),
        ServerState::Starting | ServerState::Loading => (true, None),
        _ if !status.install_ok => (false, Some("Choose a model first (Model workspace)".to_string())),
        _ => (true, None),
    };
    let hint = hint.map(|h| model.fill(&h));
    let start_first = status.install_ok
        && !app.config.auto_start
        && known
        && matches!(status.state, ServerState::Stopped | ServerState::Failed(_));
    BonsaiView { can_run, hint, start_first }
}

/// The model is off and does not start by itself: a button that runs a job starts it first (the
/// user's click, never by itself).
pub fn needs_start(app: &AppState) -> bool {
    bonsai_view(app).start_first
}

/// Why the model cannot take a job now (`None`: it can, maybe after an auto-start).
pub fn bonsai_blocked(app: &AppState) -> Option<String> {
    let view = bonsai_view(app);
    (!view.can_run).then(|| view.hint.unwrap_or_else(|| format!("{} cannot take a job now", app.model_name())))
}

/// The picture at `uri` cropped to fill `rect` (centred), with rounded corners. Nothing while it
/// is still loading.
pub(super) fn paint_cover(ui: &Ui, uri: &str, rect: Rect, radius: CornerRadius) {
    let poll = ui.ctx().try_load_texture(uri, egui::TextureOptions::LINEAR, egui::SizeHint::Scale(1.0.into()));
    let Ok(egui::load::TexturePoll::Ready { texture }) = poll else {
        return;
    };
    let (w, h) = (texture.size.x.max(1.0), texture.size.y.max(1.0));
    let target = rect.width() / rect.height().max(1.0);
    // Keep the middle part of the picture that has the slot's shape.
    let uv = if w / h > target {
        let keep = target * h / w;
        Rect::from_min_max(egui::pos2(0.5 - keep / 2.0, 0.0), egui::pos2(0.5 + keep / 2.0, 1.0))
    } else {
        let keep = (w / h) / target;
        Rect::from_min_max(egui::pos2(0.0, 0.5 - keep / 2.0), egui::pos2(0.5 + keep / 2.0, 1.0))
    };
    egui::Image::new(texture).uv(uv).corner_radius(radius).paint_at(ui, rect);
}
