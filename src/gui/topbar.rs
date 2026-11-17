//! The window chrome: the sidebar on the left (the app menu behind the logo, one icon per
//! workspace, Settings at the bottom) and the top bar (the workspace's title on the left, the
//! Bonsai power switch on the right). It also handles the global shortcuts (workspaces, zoom)
//! and shows the About dialog.

use std::path::Path;
use std::time::Duration;

use bh3::config::{ModelTask, RememberedModel};
use bh3::server::ServerState;
use bh3::service::Command;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Id, Key, KeyboardShortcut, Layout, Margin, Modifiers, Rect, RichText,
    Sense, Stroke, StrokeKind, Ui, UiBuilder,
};

use super::app::{AppState, ToastKind, Workspace};
use super::models_ws;
use super::settings::{self, Category};
use super::theme::{self, Palette};
use super::util;
use super::widgets::{self, icons};

/// Height of the top bar.
const BAR_HEIGHT: f32 = 44.0;
/// Width of the sidebar.
const SIDEBAR_WIDTH: f32 = 72.0;
/// Size of a sidebar entry.
const NAV_ITEM: egui::Vec2 = egui::vec2(60.0, 50.0);
/// In a window too short for every entry they get lower, down to this; under
/// [`NAV_LABEL_MIN`] only the icon is drawn (the tooltip names it).
const NAV_ITEM_MIN_H: f32 = 32.0;
const NAV_LABEL_MIN: f32 = 46.0;
const NAV_GAP: f32 = 4.0;
/// UI scale limits (the Settings slider uses the same) and the step of View > Zoom.
pub const SCALE_MIN: f32 = 0.75;
pub const SCALE_MAX: f32 = 2.0;
const SCALE_STEP: f32 = 0.1;
/// Ctrl+1..9 select the workspaces in [`Workspace::all`] order (the last two have none).
const WORKSPACE_KEYS: [Key; 9] =
    [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
/// egui memory key of the About dialog's open flag.
const ABOUT_KEY: &str = "bh3-about-open";
/// egui memory key of "one of the top bar's menus is open" (set while the menus are drawn).
const MENU_OPEN_KEY: &str = "bh3-menu-open";
/// Size of the power switch pill.
const SWITCH_W: f32 = 34.0;
const SWITCH_H: f32 = 18.0;
/// Clicks on the power switch this close together give one command: a double-click must not
/// stop and restart Bonsai, or start it and cancel the start.
const SWITCH_DEBOUNCE_SECS: f64 = 0.6;
/// egui memory key of the time of the last power-switch command.
const SWITCH_CLICK_KEY: &str = "bh3-power-click";

/// What a menu entry asks for (applied after the menus are drawn).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Action {
    OpenConfigFolder,
    OpenHistoryFolder,
    Quit,
    Start,
    Stop,
    Restart,
    FreeGpu,
    ChangeFolder,
    OpenBonsaiFolder,
    OpenServerLog,
    OpenWebUi,
    Show(Workspace),
    ZoomIn,
    ZoomOut,
    ZoomReset,
    GuideRef,
    About,
}

pub fn show(app: &mut AppState, ctx: &egui::Context) {
    settings::flush_pending(app, ctx);
    handle_shortcuts(app, ctx);

    let mut action = None;
    egui::SidePanel::left("bh3-sidebar")
        .exact_width(SIDEBAR_WIDTH)
        .resizable(false)
        .frame(egui::Frame::new().fill(Palette::BAR).inner_margin(Margin::symmetric(6, 10)))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = NAV_GAP;
            ui.vertical_centered(|ui| {
                if let Some(a) = app_menu(ui, app) {
                    action = Some(a);
                }
            });
            ui.add_space(10.0);
            let full = ui.available_rect_before_wrap();
            // Every entry at full height when they fit (Settings and a gap above it included).
            let count = Workspace::all().len() as f32;
            let item_h = ((full.height() - NAV_GAP * (count + 1.0)) / count).clamp(NAV_ITEM_MIN_H, NAV_ITEM.y);
            // Settings sits at the bottom, the other workspaces from the top.
            let mut bottom = ui.new_child(
                UiBuilder::new().id_salt("bh3-sidebar-bottom").max_rect(full).layout(Layout::bottom_up(Align::Center)),
            );
            nav_item(&mut bottom, app, Workspace::Settings, item_h);
            let mut top = ui.new_child(
                UiBuilder::new().id_salt("bh3-sidebar-top").max_rect(full).layout(Layout::top_down(Align::Center)),
            );
            top.spacing_mut().item_spacing.y = NAV_GAP;
            for ws in Workspace::all().into_iter().filter(|w| *w != Workspace::Settings) {
                nav_item(&mut top, app, ws, item_h);
            }
        });
    egui::TopBottomPanel::top("bh3-topbar")
        .exact_height(BAR_HEIGHT)
        .frame(egui::Frame::new().fill(Palette::BAR).inner_margin(Margin::symmetric(16, 0)))
        .show(ctx, |ui| {
            let full = ui.max_rect();
            // Right side first, so the title knows how much room is left.
            let mut right = ui.new_child(
                UiBuilder::new()
                    .id_salt("bh3-topbar-right")
                    .max_rect(full)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            power_area(&mut right, app);
            let right_edge = (right.min_rect().left() - 12.0).max(full.left());
            let left_rect = Rect::from_min_max(full.min, egui::pos2(right_edge, full.bottom()));
            let mut left = ui.new_child(
                UiBuilder::new()
                    .id_salt("bh3-topbar-left")
                    .max_rect(left_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            left.set_clip_rect(left_rect.intersect(ui.clip_rect()));
            workspace_title(&mut left, app.workspace, &app.model_name());
        });
    if let Some(a) = action {
        apply(app, ctx, a);
    }
    show_about(ctx);
}

/// The workspace's icon in the accent colour, its name and what it is for.
fn workspace_title(ui: &mut Ui, ws: Workspace, model: &bh3::runtime::ModelName) {
    let accent = theme::accent(ui.ctx());
    ui.spacing_mut().item_spacing.x = 10.0;
    ui.label(RichText::new(ws.icon()).font(theme::icon_fill(18.0)).color(accent));
    ui.label(RichText::new(ws.label()).font(theme::semibold(16.0)).color(Palette::TEXT));
    ui.add(egui::Label::new(RichText::new(ws.subtitle(model)).color(Palette::TEXT_FAINT)).truncate());
}

// --- shortcuts -------------------------------------------------------------------------------

fn workspace_shortcut(index: usize) -> Option<KeyboardShortcut> {
    WORKSPACE_KEYS.get(index).map(|key| KeyboardShortcut::new(Modifiers::COMMAND, *key))
}

/// "Ctrl+1" for the workspace at `index`.
fn workspace_shortcut_text(ctx: &egui::Context, index: usize) -> String {
    workspace_shortcut(index).map(|s| ctx.format_shortcut(&s)).unwrap_or_default()
}

fn handle_shortcuts(app: &mut AppState, ctx: &egui::Context) {
    // egui's own Ctrl+Plus/Minus/0 zoom would not be saved: the app handles these keys itself.
    if ctx.options(|o| o.zoom_with_keyboard) {
        ctx.options_mut(|o| o.zoom_with_keyboard = false);
    }
    // A dialog, popup or menu is on top: its keys are consumed below but do nothing.
    let blocked = app.show_setup || about_open(ctx) || overlay_open(ctx);
    let all = Workspace::all();
    let current = all.iter().position(|w| *w == app.workspace).unwrap_or(0);
    let mut target = None;
    let mut zoom: Option<Action> = None;
    ctx.input_mut(|i| {
        for (index, ws) in all.iter().enumerate() {
            if workspace_shortcut(index).is_some_and(|s| i.consume_shortcut(&s)) {
                target = Some(*ws);
            }
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::PageDown)) {
            target = Some(all[(current + 1) % all.len()]);
        }
        if i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::PageUp)) {
            target = Some(all[(current + all.len() - 1) % all.len()]);
        }
        use egui::gui_zoom::kb_shortcuts as zk;
        if i.consume_shortcut(&zk::ZOOM_RESET) {
            zoom = Some(Action::ZoomReset);
        } else if i.consume_shortcut(&zk::ZOOM_IN) || i.consume_shortcut(&zk::ZOOM_IN_SECONDARY) {
            zoom = Some(Action::ZoomIn);
        } else if i.consume_shortcut(&zk::ZOOM_OUT) {
            zoom = Some(Action::ZoomOut);
        }
    });
    if blocked {
        return;
    }
    if let Some(ws) = target {
        app.workspace = ws;
    }
    if let Some(z) = zoom {
        apply(app, ctx, z);
    }
}

/// A modal dialog (of any workspace), a popup (combo box list, colour picker), a context menu or
/// a top-bar menu was shown last frame.
fn overlay_open(ctx: &egui::Context) -> bool {
    let menu_open = ctx.data(|d| d.get_temp::<bool>(Id::new(MENU_OPEN_KEY))).unwrap_or(false);
    menu_open
        || ctx.is_context_menu_open()
        || ctx.memory(|m| {
            // egui keeps a popup "open" after its widget stops being drawn: only a visible one counts.
            m.top_modal_layer().is_some()
                || (m.any_popup_open() && m.areas().visible_layer_ids().iter().any(|layer| m.is_popup_open(layer.id)))
        })
}

// --- menus -----------------------------------------------------------------------------------

/// Common setup of a menu's content.
fn menu_body(ui: &mut Ui) {
    ui.set_min_width(250.0);
    ui.spacing_mut().item_spacing.y = 1.0;
}

/// The app menu behind the logo at the top of the sidebar: File, Bonsai, View and Help as
/// submenus, then About.
fn app_menu(ui: &mut Ui, app: &AppState) -> Option<Action> {
    let mut action = None;
    ui.scope(|ui| {
        let w = &mut ui.style_mut().visuals.widgets;
        w.inactive.weak_bg_fill = Color32::TRANSPARENT;
        w.inactive.bg_stroke = Stroke::NONE;
        w.hovered.weak_bg_fill = Palette::BAR_HOVER;
        w.hovered.bg_stroke = Stroke::NONE;
        w.active.weak_bg_fill = Palette::BAR_HOVER;
        w.open.weak_bg_fill = Palette::BAR_HOVER;
        w.open.bg_stroke = Stroke::NONE;
        let logo = egui::Button::image(widgets::app_icon(30.0))
            .corner_radius(CornerRadius::same(10))
            .min_size(egui::vec2(44.0, 44.0));
        let menu = egui::menu::menu_custom_button(ui, logo, |ui| {
            menu_body(ui);
            ui.menu_button("File", |ui| {
                menu_body(ui);
                file_menu(ui, &mut action);
            });
            ui.menu_button("Model", |ui| {
                menu_body(ui);
                bonsai_menu(ui, app, &mut action);
            });
            ui.menu_button("View", |ui| {
                menu_body(ui);
                view_menu(ui, app, &mut action);
            });
            ui.menu_button("Help", |ui| {
                menu_body(ui);
                help_menu(ui, &mut action);
            });
            widgets::menu_separator(ui);
            item(ui, &mut action, Action::About, icons::INFO, &format!("About {}...", bh3::APP_NAME), "");
        });
        menu.response.on_hover_text("Menu: File, Model, View, Help");
        // egui stores the open menu of a bar under the id of the Ui the menu button is in.
        let open = egui::menu::BarState::load(ui.ctx(), ui.id()).is_some();
        ui.ctx().data_mut(|d| d.insert_temp(Id::new(MENU_OPEN_KEY), open));
    });
    action
}

/// A menu entry that is always enabled.
fn item(
    ui: &mut Ui,
    action: &mut Option<Action>,
    a: Action,
    icon: &str,
    label: &str,
    shortcut: &str,
) -> egui::Response {
    let response = widgets::menu_item(ui, icon, label, shortcut, true);
    if response.clicked() {
        *action = Some(a);
    }
    response
}

/// A menu entry that may be disabled; `tip` explains it either way.
fn item_if(ui: &mut Ui, action: &mut Option<Action>, a: Action, icon: &str, label: &str, enabled: bool, tip: &str) {
    if widgets::menu_item(ui, icon, label, "", enabled).on_hover_text(tip).clicked() {
        *action = Some(a);
    }
}

fn file_menu(ui: &mut Ui, action: &mut Option<Action>) {
    item(ui, action, Action::OpenConfigFolder, icons::FOLDER, "Open config folder", "")
        .on_hover_text("Settings, history, chats, library edits and the server log");
    item(ui, action, Action::OpenHistoryFolder, icons::HISTORY, "Open history folder", "")
        .on_hover_text("One .json file per written prompt");
    widgets::menu_separator(ui);
    item(ui, action, Action::Quit, icons::QUIT, "Quit", "Alt+F4")
        .on_hover_text("Close the app (stops the model if the app started it and \"Stop on exit\" is on)");
}

fn bonsai_menu(ui: &mut Ui, app: &AppState, action: &mut Option<Action>) {
    let state = &app.status.state;
    let running = matches!(state, ServerState::Ready | ServerState::Starting | ServerState::Loading);
    let install_ok = app.status.install_ok;
    let model = app.model_name();
    let no_folder = "Choose a model first (Model workspace, or Model > Change Bonsai-demo folder...)".to_string();

    let start_tip = if !install_ok {
        no_folder.clone()
    } else if running {
        model.fill("{model} is already running")
    } else {
        model.fill("Start {model} now, even when other programs use the GPU")
    };
    item_if(ui, action, Action::Start, icons::PLAY, "Start", install_ok && !running, &start_tip);
    let stop_tip =
        if running { model.fill("Stop {model} (cancels running jobs)") } else { model.fill("{model} is not running") };
    item_if(ui, action, Action::Stop, icons::STOP, "Stop", running, &stop_tip);
    let restart_tip =
        if install_ok { model.fill("Stop and start {model} again (new launch options apply)") } else { no_folder };
    let restart_ok = install_ok && !matches!(state, ServerState::Stopping);
    item_if(ui, action, Action::Restart, icons::RESTART, "Restart", restart_ok, &restart_tip);
    let again = if app.config.auto_start {
        "It starts again by itself when a prompt or chat message needs it."
    } else {
        "Turn it on again with the switch in the top bar."
    };
    let free_tip = format!("Stop {} so ComfyUI gets the whole GPU (the model holds most of it). {again}", model.mid());
    item_if(ui, action, Action::FreeGpu, icons::EJECT, "Free GPU for ComfyUI", running, &free_tip);
    widgets::menu_separator(ui);
    item(ui, action, Action::ChangeFolder, icons::FOLDER, "Change Bonsai-demo folder...", "")
        .on_hover_text("Pick the Bonsai-demo folder (the one with start_bonsai.bat)");
    let folder = app.config.bonsai_dir.as_ref();
    let folder_tip = folder.map_or("No Bonsai-demo folder chosen yet".to_string(), |d| d.display().to_string());
    let open_folder = "Open Bonsai-demo folder";
    item_if(ui, action, Action::OpenBonsaiFolder, icons::FOLDER, open_folder, folder.is_some(), &folder_tip);
    let log = bh3::server::default_log_path();
    let has_log = log.is_file();
    let log_tip = if has_log {
        log.display().to_string()
    } else {
        "No log yet: it is written when the app starts the model".to_string()
    };
    item_if(ui, action, Action::OpenServerLog, icons::NOTE, "Open server log", has_log, &log_tip);
    let ready = state.is_ready();
    let web_tip = if ready {
        format!("Open {} in the browser", app.config.base_url())
    } else {
        model.fill("{model} is not running")
    };
    item_if(ui, action, Action::OpenWebUi, icons::GLOBE, "Open the server's web UI", ready, &web_tip);
}

fn view_menu(ui: &mut Ui, app: &AppState, action: &mut Option<Action>) {
    let ctx = ui.ctx().clone();
    for (index, ws) in Workspace::all().into_iter().enumerate() {
        let icon = if ws == app.workspace { icons::CHECK } else { ws.icon() };
        let shortcut = workspace_shortcut_text(&ctx, index);
        item(ui, action, Action::Show(ws), icon, ws.label(), &shortcut);
    }
    widgets::menu_separator(ui);
    let scale = app.config.ui_scale;
    let r = widgets::menu_item(ui, icons::SEARCH, "Zoom in", "Ctrl++", scale < SCALE_MAX - 0.001)
        .on_hover_text("Make the whole interface bigger (UI scale +10 %)");
    if r.clicked() {
        *action = Some(Action::ZoomIn);
    }
    let r = widgets::menu_item(ui, "", "Zoom out", "Ctrl+-", scale > SCALE_MIN + 0.001)
        .on_hover_text("Make the whole interface smaller (UI scale -10 %)");
    if r.clicked() {
        *action = Some(Action::ZoomOut);
    }
    let label = format!("Reset zoom ({:.0} %)", scale * 100.0);
    let r = widgets::menu_item(ui, "", &label, "Ctrl+0", (scale - 1.0).abs() > 0.001)
        .on_hover_text("Back to 100 % (also in Settings > Interface)");
    if r.clicked() {
        *action = Some(Action::ZoomReset);
    }
}

fn help_menu(ui: &mut Ui, action: &mut Option<Action>) {
    item(ui, action, Action::GuideRef, icons::GLOBE, "H3 guide - r2v reference mode", "")
        .on_hover_text(bh3::GUIDE_REF_URL);
    widgets::menu_separator(ui);
    item(ui, action, Action::About, icons::INFO, &format!("About {}...", bh3::APP_NAME), "");
}

fn apply(app: &mut AppState, ctx: &egui::Context, action: Action) {
    match action {
        Action::OpenConfigFolder => open_or_toast(app, &bh3::config::config_dir()),
        Action::OpenHistoryFolder => open_or_toast(app, &bh3::history::history_dir()),
        Action::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        Action::Start => app.send(Command::StartServer),
        Action::Stop => app.send(Command::StopServer),
        Action::Restart => app.send(Command::RestartServer),
        Action::FreeGpu => {
            app.send(Command::StopServer);
            let text = format!("Stopping {} to free the GPU for ComfyUI...", app.model_name().mid());
            app.toast(ToastKind::Info, text);
        }
        Action::ChangeFolder => app.show_setup = true,
        Action::OpenBonsaiFolder => {
            if let Some(dir) = app.config.bonsai_dir.clone() {
                open_or_toast(app, &dir);
            }
        }
        Action::OpenServerLog => open_or_toast(app, &bh3::server::default_log_path()),
        Action::OpenWebUi => util::open_url(ctx, &app.config.base_url()),
        Action::Show(ws) => app.workspace = ws,
        Action::ZoomIn => set_scale(app, app.config.ui_scale + SCALE_STEP),
        Action::ZoomOut => set_scale(app, app.config.ui_scale - SCALE_STEP),
        Action::ZoomReset => set_scale(app, 1.0),
        Action::GuideRef => util::open_url(ctx, bh3::GUIDE_REF_URL),
        Action::About => set_about(ctx, true),
    }
}

fn open_or_toast(app: &mut AppState, path: &Path) {
    if let Err(e) = util::open_path(path) {
        app.toast(ToastKind::Error, format!("Could not open {}: {e:#}", path.display()));
    }
}

/// Store a new UI scale (rounded to 5 %, clamped) and save it when it changed.
pub fn set_scale(app: &mut AppState, scale: f32) {
    let scale = ((scale * 20.0).round() / 20.0).clamp(SCALE_MIN, SCALE_MAX);
    if (scale - app.config.ui_scale).abs() > 0.001 {
        app.config.ui_scale = scale;
        app.save_config();
    }
}

// --- sidebar ---------------------------------------------------------------------------------

/// One workspace in the sidebar, `height` high: its icon over its name (only the icon when it is
/// lower than [`NAV_LABEL_MIN`]). The active one has an accent-tinted background, a filled icon in
/// the accent colour and a bar on the left edge.
fn nav_item(ui: &mut Ui, app: &mut AppState, ws: Workspace, height: f32) {
    let ctx = ui.ctx().clone();
    let accent = theme::accent(&ctx);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(NAV_ITEM.x, height), Sense::click());
    let labelled = height >= NAV_LABEL_MIN;
    let active = ws == app.workspace;
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hot = ctx.animate_bool_with_time(Id::new(("bh3-nav-hover", ws.label())), response.hovered(), 0.12);
        if active {
            painter.rect_filled(rect, CornerRadius::same(10), accent.gamma_multiply(0.16));
            let bar = Rect::from_center_size(
                egui::pos2(rect.left() - 4.5, rect.center().y),
                egui::vec2(3.0, (height - 22.0).max(10.0)),
            );
            painter.rect_filled(bar, CornerRadius::same(2), accent);
        } else if hot > 0.0 {
            painter.rect_filled(rect, CornerRadius::same(10), Palette::BAR_HOVER.gamma_multiply(hot));
        }
        let (icon_font, icon_color) = if active {
            (theme::icon_fill(21.0), accent)
        } else {
            let color = if response.hovered() { Palette::TEXT } else { Palette::TEXT_DIM };
            (FontId::proportional(21.0), color)
        };
        let icon_at = if labelled { rect.center() - egui::vec2(0.0, 8.0) } else { rect.center() };
        painter.text(icon_at, egui::Align2::CENTER_CENTER, ws.icon(), icon_font, icon_color);
        if labelled {
            let label_color = if active { Palette::TEXT } else { Palette::TEXT_FAINT };
            let label_font = if active { theme::semibold(10.5) } else { FontId::proportional(10.5) };
            painter.text(
                rect.center() + egui::vec2(0.0, 13.0),
                egui::Align2::CENTER_CENTER,
                ws.label(),
                label_font,
                label_color,
            );
        }
    }
    let index = Workspace::all().iter().position(|w| *w == ws).unwrap_or(0);
    let tip = format!("{} ({})", ws.label(), workspace_shortcut_text(&ctx, index));
    if response.on_hover_text(tip).clicked() {
        app.workspace = ws;
    }
}

// --- Model power switch ----------------------------------------------------------------------

/// Right end of the bar (laid out right to left): the switch, the model menu, then the AUTO and
/// busy badges.
fn power_area(ui: &mut Ui, app: &mut AppState) {
    ui.spacing_mut().item_spacing.x = 6.0;
    power_switch(ui, app);
    model_menu(ui, app);
    if app.config.auto_start {
        let auto_stop = auto_stop_text(app.config.auto_stop_idle_minutes)
            .map(|t| format!("\nAuto-stop: {t}, when this app started it."))
            .unwrap_or_default();
        let tip = format!(
            "Auto-start is on: {} starts by itself when a prompt or chat message needs it.{auto_stop}\n\
             Click to change it in Settings > Model server.",
            app.model_name()
        );
        if small_badge(ui, "AUTO", Palette::INFO).on_hover_text(tip).clicked() {
            app.workspace = Workspace::Settings;
            app.settings.category = Category::Server;
        }
    }
    if app.status.busy {
        let queued = app.status.queued;
        let model = app.model_name();
        let (text, tip) = if queued > 0 {
            (format!("busy +{queued}"), format!("{model} is working on a job; {queued} more waiting"))
        } else {
            ("busy".to_string(), format!("{model} is working on a job"))
        };
        small_badge(ui, &text, Palette::WARN).on_hover_text(tip);
    }
}

/// "Model: <label>": the model the server runs, switched in one click ([`models_ws::switch_model`]:
/// a running server restarts with the new one). Disabled while a job runs or the server stops.
fn model_menu(ui: &mut Ui, app: &mut AppState) {
    let choices = models_ws::choices(app);
    if choices.is_empty() {
        return;
    }
    let active = choices.iter().find(|c| c.active);
    let busy = app.bonsai_job_running();
    let stopping = app.status.state == ServerState::Stopping;
    let running = matches!(app.status.state, ServerState::Ready | ServerState::Loading | ServerState::Starting);
    let label = active.map_or("choose", |c| c.label.as_str());
    let color = if active.is_some_and(|c| !c.usable) { Palette::ERR } else { Palette::TEXT };
    let text = RichText::new(format!("Write: {label}")).size(12.5).color(color);
    let mut picked = None;
    let combo = ui.add_enabled_ui(!busy && !stopping, |ui| {
        egui::ComboBox::from_id_salt("bh3-topbar-model")
            .selected_text(text)
            .width(60.0)
            .wrap_mode(egui::TextWrapMode::Extend)
            .show_ui(ui, |ui| {
                ui.set_min_width(300.0);
                for choice in &choices {
                    let enabled = choice.usable || choice.active;
                    let r = ui.add_enabled(
                        enabled,
                        egui::SelectableLabel::new(choice.active, RichText::new(&choice.label).strong()),
                    );
                    if r.on_hover_text(choice.path().display().to_string()).clicked() && !choice.active {
                        picked = Some(choice.clone());
                    }
                    ui.label(RichText::new(&choice.note).small().color(Palette::TEXT_DIM));
                    ui.add_space(2.0);
                }
            })
            .response
    });
    let mut tip = match active {
        Some(c) => format!("{} writes prompts (and chats): {}", c.label, c.note),
        None => "No model is chosen".to_string(),
    };
    tip.push_str(if running {
        "\nPick another model to switch: the server restarts with it."
    } else {
        "\nPick another model to switch: it is used on the next start."
    });
    let disabled =
        if busy { models_ws::SWITCH_BUSY.to_string() } else { app.model_name().fill("{model} is stopping...") };
    combo.inner.on_hover_text(tip).on_disabled_hover_text(disabled);
    if let Some(choice) = picked {
        models_ws::switch_model(app, &choice);
    }
    task_menu(ui, app, ModelTask::Describe);
    task_menu(ui, app, ModelTask::Refine);
}

/// "Describe: <label>" / "Refine: <label>": the model of a task that may have its own
/// ([`bh3::config::RuntimeConfig::model_for`]); "same as Write" by default. The app switches to it
/// for that task's jobs and back. A model for describing needs its vision file.
fn task_menu(ui: &mut Ui, app: &mut AppState, task: ModelTask) {
    let own = app.config.runtime.model_for(task).cloned();
    let config = &app.config;
    let label = match &own {
        Some(m) => bh3::runtime::model_file_label(
            &m.model.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        ),
        None => "same".to_string(),
    };
    let short = match task {
        ModelTask::Describe => "Describe",
        ModelTask::Refine => "Refine",
        ModelTask::Write => "Write",
    };
    let busy = app.bonsai_job_running();
    let mut picked: Option<Option<RememberedModel>> = None;
    let combo = ui.add_enabled_ui(!busy, |ui| {
        egui::ComboBox::from_id_salt(("bh3-topbar-task", task.id()))
            .selected_text(RichText::new(format!("{short}: {label}")).size(12.5))
            .width(60.0)
            .wrap_mode(egui::TextWrapMode::Extend)
            .show_ui(ui, |ui| {
                ui.set_min_width(300.0);
                if ui.selectable_label(own.is_none(), RichText::new("Same as Write").strong()).clicked()
                    && own.is_some()
                {
                    picked = Some(None);
                }
                ui.label(
                    RichText::new("The writing model does this too: no switching").small().color(Palette::TEXT_DIM),
                );
                ui.add_space(2.0);
                // Read only while the menu is open (it looks at the disk).
                for choice in bh3::runtime::task_models(config) {
                    let usable = task != ModelTask::Describe || choice.mmproj.is_some();
                    let selected = own.as_ref().is_some_and(|o| bh3::runtime::same_file(&o.model, &choice.model));
                    let r = ui.add_enabled(
                        usable,
                        egui::SelectableLabel::new(selected, RichText::new(&choice.label).strong()),
                    );
                    let r = r
                        .on_hover_text(choice.model.display().to_string())
                        .on_disabled_hover_text("No vision file: it cannot see pictures");
                    if r.clicked() && !selected {
                        picked =
                            Some(Some(RememberedModel { model: choice.model.clone(), mmproj: choice.mmproj.clone() }));
                    }
                    ui.label(RichText::new(&choice.note).small().color(Palette::TEXT_DIM));
                    ui.add_space(2.0);
                }
            })
            .response
    });
    let tip = match &own {
        Some(_) => format!(
            "{} with {label}: the app switches to it for these jobs and back for writing (each switch \
             loads the other model, about 15-35 s)",
            task.label()
        ),
        None => format!("{} with the writing model", task.label()),
    };
    combo.inner.on_hover_text(tip).on_disabled_hover_text(models_ws::SWITCH_BUSY);
    if let Some(choice) = picked {
        if let Some(slot) = app.config.runtime.task_slot(task) {
            *slot = choice;
        }
        app.save_config();
    }
}

/// Compact clickable badge sized for the bar.
fn small_badge(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(10.5), color);
    let size = egui::vec2(galley.size().x + 12.0, 16.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if ui.is_rect_visible(rect) {
        let fill = if response.hovered() { color.gamma_multiply(0.35) } else { color.gamma_multiply(0.2) };
        let stroke = Stroke::new(1.0_f32, color.gamma_multiply(0.6));
        ui.painter().rect(rect, CornerRadius::same(8), fill, stroke, StrokeKind::Inside);
        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    }
    response
}

fn auto_stop_text(minutes: u32) -> Option<String> {
    match minutes {
        0 => None,
        1 => Some("after 1 idle minute".to_string()),
        m => Some(format!("after {m} idle minutes")),
    }
}

fn power_switch(ui: &mut Ui, app: &mut AppState) {
    let state = app.status.state.clone();
    let can_start = app.status.install_ok;
    let (word, label_color, on, pulsing) = match &state {
        ServerState::Ready => ("Ready", Palette::TEXT, true, false),
        ServerState::Starting => ("Starting...", Palette::WARN, true, true),
        ServerState::Loading => ("Loading...", Palette::WARN, true, true),
        ServerState::Stopping => ("Stopping...", Palette::WARN, false, true),
        ServerState::Failed(_) => ("Failed", Palette::ERR, false, false),
        ServerState::Stopped => ("Off", Palette::TEXT_DIM, false, false),
    };
    let label = format!("{}: {word}", app.model_name());
    let ctx = ui.ctx().clone();
    let galley = ui.painter().layout_no_wrap(label, FontId::proportional(13.0), label_color);
    let pad = 12.0;
    let size = egui::vec2(pad + galley.size().x + 10.0 + SWITCH_W + 6.0, 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());

    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let fill = if response.hovered() { Palette::WIDGET } else { Palette::PANEL_BODY };
        painter.rect(rect, CornerRadius::same(15), fill, Stroke::new(1.0_f32, Palette::OUTLINE), StrokeKind::Inside);
        let text_pos = egui::pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0);
        painter.galley(text_pos, galley, label_color);

        let pill = Rect::from_min_size(
            egui::pos2(rect.right() - 6.0 - SWITCH_W, rect.center().y - SWITCH_H / 2.0),
            egui::vec2(SWITCH_W, SWITCH_H),
        );
        let fill = match &state {
            ServerState::Ready => Palette::OK,
            ServerState::Failed(_) => Palette::ERR,
            ServerState::Stopped => Palette::WIDGET,
            _ => {
                let pulse = 0.5 + 0.5 * (app.time * 4.5).sin() as f32;
                Color32::from_gray(70).lerp_to_gamma(Palette::WARN, 0.35 + 0.65 * pulse)
            }
        };
        let fill = if response.hovered() { fill.lerp_to_gamma(Color32::WHITE, 0.12) } else { fill };
        let radius = CornerRadius::same((SWITCH_H / 2.0) as u8);
        painter.rect(pill, radius, fill, Stroke::new(1.0_f32, Palette::OUTLINE), StrokeKind::Outside);
        let t = ctx.animate_bool_with_time(Id::new("bh3-power-knob"), on, 0.18);
        let x = egui::lerp((pill.left() + SWITCH_H / 2.0)..=(pill.right() - SWITCH_H / 2.0), t);
        let knob = if on { Color32::WHITE } else { Color32::from_gray(200) };
        let knob_r = SWITCH_H / 2.0 - 2.5;
        painter.circle(
            egui::pos2(x, pill.center().y),
            knob_r,
            knob,
            Stroke::new(1.0_f32, Color32::from_black_alpha(60)),
        );
    }
    if pulsing {
        ctx.request_repaint_after(Duration::from_millis(40));
    }

    let response = response.on_hover_text(power_tooltip(app, can_start));
    if response.clicked() && take_switch_click(&ctx, app.time) {
        match &state {
            ServerState::Ready | ServerState::Starting | ServerState::Loading => app.send(Command::StopServer),
            _ if !can_start => app.show_setup = true,
            _ => app.send(Command::StartServer),
        }
    }
}

/// Whether a click on the power switch at `now` gives a command; remembers the time when it does.
fn take_switch_click(ctx: &egui::Context, now: f64) -> bool {
    let id = Id::new(SWITCH_CLICK_KEY);
    let accept = switch_click_counts(ctx.data(|d| d.get_temp::<f64>(id)), now);
    if accept {
        ctx.data_mut(|d| d.insert_temp(id, now));
    }
    accept
}

/// A click counts unless it comes within [`SWITCH_DEBOUNCE_SECS`] after the last one that counted.
fn switch_click_counts(last: Option<f64>, now: f64) -> bool {
    last.is_none_or(|t| now < t || now - t >= SWITCH_DEBOUNCE_SECS)
}

fn power_tooltip(app: &AppState, can_start: bool) -> String {
    let st = &app.status;
    let model = app.model_name();
    let mut lines = vec![match &st.state {
        ServerState::Ready if st.started_by_us => model.fill("{model} is running (started by this app)"),
        ServerState::Ready => model.fill("{model} is running (started outside this app)"),
        ServerState::Starting => model.fill("{model} is starting..."),
        ServerState::Loading => model.fill("{model} is loading..."),
        ServerState::Stopping => model.fill("{model} is stopping..."),
        ServerState::Failed(e) => format!("The last start failed: {e}"),
        ServerState::Stopped => model.fill("{model} is off"),
    }];
    if let Some(props) = &st.props {
        lines.push(format!("Model: {} · context {} tokens", props.model_name, props.n_ctx));
    } else if let Some(model) = st.install.as_ref().and_then(|i| i.primary_model()) {
        let name = model.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        lines.push(format!("Model: {name}"));
    }
    lines.push(String::new());
    let click = match &st.state {
        ServerState::Ready => model.fill("Click to stop {model} and free the GPU."),
        ServerState::Starting | ServerState::Loading => "Click to cancel the start.".to_string(),
        ServerState::Stopping => "Click to start it again once it has stopped.".to_string(),
        _ if !can_start => "No usable model or Bonsai-demo folder yet: click to choose one.".to_string(),
        _ => model.fill("Click to start {model}."),
    };
    lines.push(click);
    lines.push(if app.config.auto_start {
        "Auto-start: on - starts by itself when a prompt or chat message needs it.".to_string()
    } else {
        model.fill("Auto-start: off - turn {model} on here before writing.")
    });
    lines.push(match auto_stop_text(app.config.auto_stop_idle_minutes) {
        Some(t) => {
            let left = st.auto_stop_in_secs.map(|s| format!(" (in {})", widgets::fmt_secs(s))).unwrap_or_default();
            format!("Auto-stop: {t}, when this app started it{left}.")
        }
        None => "Auto-stop: off.".to_string(),
    });
    lines.join("\n")
}

// --- About -----------------------------------------------------------------------------------

fn about_open(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(ABOUT_KEY))).unwrap_or(false)
}

fn set_about(ctx: &egui::Context, open: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new(ABOUT_KEY), open));
}

fn show_about(ctx: &egui::Context) {
    if !about_open(ctx) {
        return;
    }
    let modal = egui::Modal::new(Id::new("bh3-about")).frame(widgets::dialog_frame()).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.style_mut().interaction.selectable_labels = false;
        ui.horizontal(|ui| {
            ui.add(widgets::app_icon(60.0));
            ui.add_space(10.0);
            ui.vertical(|ui| {
                ui.add_space(4.0);
                ui.label(RichText::new(bh3::APP_NAME).size(19.0).strong().color(Palette::TEXT));
                ui.label(RichText::new(format!("Version {}", bh3::VERSION)).color(Palette::TEXT_DIM));
                let license = format!("MIT License · © 2026 {} contributors", bh3::APP_NAME);
                ui.label(RichText::new(license).small().color(Palette::TEXT_FAINT));
            });
        });
        ui.add_space(12.0);
        ui.label(
            "Writes MiniMax H3 reference-to-video (r2v) prompts with a local model (Bonsai 2 27B or \
             Qwen3.8 27B Q4) and checks them against the official H3 prompt guide.",
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "It starts the model when a prompt needs it and stops it after idle minutes, so ComfyUI \
                 gets the GPU back.",
            )
            .color(Palette::TEXT_DIM),
        );
        ui.add_space(10.0);
        ui.hyperlink_to(format!("{} H3 guide - r2v reference mode", icons::GLOBE), bh3::GUIDE_REF_URL);
        ui.add_space(14.0);
        let mut close = false;
        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                close = ui
                    .add(egui::Button::new("Close").min_size(egui::vec2(84.0, 24.0)))
                    .on_hover_text("Close (Esc or Enter)")
                    .clicked();
            });
        });
        close
    });
    let enter = ctx.input(|i| i.key_pressed(Key::Enter));
    if modal.inner || modal.should_close() || enter {
        set_about(ctx, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pass(ctx: &egui::Context, run_ui: impl FnMut(&egui::Context)) {
        let _ = ctx.run(egui::RawInput::default(), run_ui);
    }

    #[test]
    fn double_click_on_the_switch_gives_one_command() {
        assert!(switch_click_counts(None, 3.0));
        assert!(!switch_click_counts(Some(3.0), 3.25));
        assert!(switch_click_counts(Some(3.0), 3.0 + SWITCH_DEBOUNCE_SECS));
        assert!(switch_click_counts(Some(9.0), 1.0));
    }

    #[test]
    fn shortcuts_wait_for_dialogs_and_popups() {
        let ctx = egui::Context::default();
        pass(&ctx, |ctx| {
            egui::Modal::new(Id::new("test-modal")).show(ctx, |ui| ui.label("Sure?"));
        });
        pass(&ctx, |ctx| assert!(overlay_open(ctx)));
        pass(&ctx, |ctx| assert!(!overlay_open(ctx)));

        let popup = Id::new("test-popup");
        ctx.memory_mut(|m| m.open_popup(popup));
        pass(&ctx, |ctx| {
            egui::Area::new(popup).order(egui::Order::Foreground).show(ctx, |ui| ui.label("list"));
        });
        pass(&ctx, |ctx| assert!(overlay_open(ctx)));
        // Still open in egui's memory but no longer drawn (its workspace was left): no block.
        pass(&ctx, |ctx| assert!(!overlay_open(ctx)));
        assert!(ctx.memory(|m| m.any_popup_open()));
    }
}
