//! Building blocks shared by every workspace: cards, headers, property rows, segmented buttons,
//! badges and the icon set.

use std::sync::OnceLock;

use eframe::egui::{
    self, text::LayoutJob, Align, Color32, CornerRadius, FontId, Layout, Margin, Response, RichText, Sense, Stroke,
    TextFormat, Ui,
};
use regex::Regex;

use super::theme::{self, Palette};

/// Icon glyphs (Phosphor, see [`theme::install_fonts`]).
pub mod icons {
    use egui_phosphor::regular as ph;

    pub const WRITE: &str = ph::PENCIL_SIMPLE_LINE;
    pub const REVIEW: &str = ph::MONITOR_PLAY;
    pub const CAMERA: &str = ph::VIDEO_CAMERA;
    pub const SKIP_BACK: &str = ph::SKIP_BACK;
    pub const SKIP_FORWARD: &str = ph::SKIP_FORWARD;
    pub const LEFT: &str = ph::CARET_LEFT;
    pub const NODES: &str = ph::GRAPH;
    pub const FIX: &str = ph::BANDAIDS;
    pub const CHAT: &str = ph::CHAT_CIRCLE_DOTS;
    pub const LIBRARY: &str = ph::BOOKS;
    pub const HISTORY: &str = ph::CLOCK_COUNTER_CLOCKWISE;
    pub const SERVER: &str = ph::CPU;
    pub const SETTINGS: &str = ph::GEAR_SIX;
    pub const PLAY: &str = ph::PLAY;
    pub const STOP: &str = ph::STOP;
    pub const PAUSE: &str = ph::PAUSE;
    pub const RESTART: &str = ph::ARROWS_CLOCKWISE;
    pub const FOLDER: &str = ph::FOLDER_SIMPLE;
    pub const COPY: &str = ph::COPY;
    pub const SAVE: &str = ph::FLOPPY_DISK;
    pub const TRASH: &str = ph::TRASH;
    pub const ADD: &str = ph::PLUS;
    pub const REMOVE: &str = ph::MINUS;
    pub const CHECK: &str = ph::CHECK;
    pub const CROSS: &str = ph::X_CIRCLE;
    pub const CLOSE: &str = ph::X;
    pub const WARN: &str = ph::WARNING;
    pub const INFO: &str = ph::INFO;
    pub const STAR: &str = ph::STAR;
    pub const POWER: &str = ph::POWER;
    pub const IMAGE: &str = ph::IMAGE;
    pub const FILE_TEXT: &str = ph::FILE_TEXT;
    pub const FILM_STRIP: &str = ph::FILM_STRIP;
    pub const FRAMES: &str = ph::FRAME_CORNERS;
    pub const WATCH: &str = ph::EYE;
    pub const COPY_MOTION: &str = ph::PERSON_SIMPLE_RUN;
    pub const NEW_ACTION: &str = ph::SHUFFLE;
    pub const MOTION_TRANSFER: &str = ph::USER_SWITCH;
    pub const VISION_ON: &str = ph::EYE;
    pub const VISION_OFF: &str = ph::EYE_SLASH;
    pub const PAPERCLIP: &str = ph::PAPERCLIP;
    pub const TUNE: &str = ph::SLIDERS_HORIZONTAL;
    pub const LORAS: &str = ph::SPARKLE;
    pub const THINK: &str = ph::LIGHTBULB;
    pub const SEARCH: &str = ph::MAGNIFYING_GLASS;
    pub const NOTE: &str = ph::NOTE_PENCIL;
    pub const UP: &str = ph::CARET_UP;
    pub const DOWN: &str = ph::CARET_DOWN;
    pub const RIGHT: &str = ph::CARET_RIGHT;
    pub const GLOBE: &str = ph::GLOBE;
    pub const DOWNLOAD: &str = ph::DOWNLOAD_SIMPLE;
    pub const PALETTE: &str = ph::PALETTE;
    pub const QUIT: &str = ph::SIGN_OUT;
    pub const EJECT: &str = ph::EJECT;
    pub const WRENCH: &str = ph::WRENCH;
    pub const BOOK: &str = ph::BOOK_OPEN_TEXT;
    pub const CIRCLE: &str = ph::CIRCLE;
    pub const UNDO: &str = ph::ARROW_COUNTER_CLOCKWISE;
    pub const REDO: &str = ph::ARROW_CLOCKWISE;
    pub const CUT: &str = ph::SCISSORS;
    pub const MORE: &str = ph::DOTS_THREE;
    pub const PASTE: &str = ph::CLIPBOARD_TEXT;
    pub const SELECT_ALL: &str = ph::SELECTION_ALL;
    pub const EDIT: &str = ph::PENCIL_SIMPLE;
    pub const ARROW_RIGHT: &str = ph::ARROW_RIGHT;
}

/// Colour for a lint severity / toast kind name.
pub fn severity_color(sev: bh3::lint::Severity) -> Color32 {
    match sev {
        bh3::lint::Severity::Error => Palette::ERR,
        bh3::lint::Severity::Warning => Palette::WARN,
        bh3::lint::Severity::Info => Palette::INFO,
    }
}

/// Editor header: the title in the title font on the left, `add_right` laid out right-to-left,
/// a thin border below.
pub fn area_header(ui: &mut Ui, title: &str, add_right: impl FnOnce(&mut Ui)) {
    let shown = egui::Frame::new().fill(Palette::HEADER).inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.set_min_height(24.0);
            ui.label(RichText::new(title).font(theme::semibold(14.0)).color(Palette::TEXT));
            // Clipped to what is left of the row: a narrow window drew the word count over the title.
            let rest = ui.available_rect_before_wrap();
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.set_clip_rect(rest.intersect(ui.clip_rect()));
                add_right(ui);
            });
        });
    });
    let r = shown.response.rect;
    ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0_f32, Palette::OUTLINE));
}

/// Frame of a card: the card fill, a soft border, rounded corners.
pub fn card_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Palette::PANEL_BODY)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(10))
}

/// Collapsible card: a title row with a chevron (click to fold), the content below. The open
/// state is remembered per `id_salt`. Returns whether it is open.
pub fn panel(ui: &mut Ui, id_salt: &str, title: &str, default_open: bool, add: impl FnOnce(&mut Ui)) -> bool {
    let id = ui.make_persistent_id(("bh3-panel", id_salt));
    let mut open = ui.data_mut(|d| *d.get_persisted_mut_or(id, default_open));
    card_frame().inner_margin(Margin::same(0)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 0.0;
        let header_h = 32.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), header_h), Sense::click());
        if resp.hovered() {
            let radius = if open { CornerRadius { nw: 10, ne: 10, sw: 0, se: 0 } } else { CornerRadius::same(10) };
            ui.painter().rect_filled(rect.shrink(1.0), radius, Palette::PANEL_HEADER);
        }
        ui.painter().text(
            rect.left_center() + egui::vec2(12.0, 0.0),
            egui::Align2::LEFT_CENTER,
            title,
            theme::semibold(13.0),
            Palette::TEXT,
        );
        let chevron = if open { icons::DOWN } else { icons::RIGHT };
        let chevron_color = if resp.hovered() { Palette::TEXT } else { Palette::TEXT_FAINT };
        ui.painter().text(
            rect.right_center() - egui::vec2(12.0, 0.0),
            egui::Align2::RIGHT_CENTER,
            chevron,
            egui::FontId::proportional(13.0),
            chevron_color,
        );
        if resp.clicked() {
            open = !open;
            ui.data_mut(|d| d.insert_persisted(id, open));
        }
        if open {
            egui::Frame::new().inner_margin(Margin { left: 12, right: 12, top: 0, bottom: 12 }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 5.0;
                add(ui);
            });
        }
    });
    ui.add_space(8.0);
    open
}

/// Property row: dim right-aligned label in the left ~40 %, widget(s) in the rest.
pub fn prop_row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let label_w = (ui.available_width() * 0.4).clamp(70.0, 170.0);
        ui.allocate_ui_with_layout(egui::vec2(label_w, 22.0), Layout::right_to_left(Align::Center), |ui| {
            ui.label(RichText::new(label).color(Palette::TEXT_DIM));
        });
        add(ui)
    })
    .inner
}

/// Segmented control: the options side by side on a dark track, the current one raised in blue.
/// Returns true on change.
pub fn enum_buttons<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let mut changed = false;
    egui::Frame::new()
        .fill(Palette::INPUT)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::same(2))
        .show(ui, |ui| {
            // Left to right also inside a right-to-left row (a header's right side), one row high.
            let row = egui::vec2(ui.available_width(), 22.0);
            ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let n = options.len().max(1) as f32;
                let w = ((ui.available_width() - 2.0 * (n - 1.0)) / n).max(30.0);
                for (opt, label) in options {
                    let selected = *value == *opt;
                    let text = RichText::new(*label).color(if selected { Color32::WHITE } else { Palette::TEXT_DIM });
                    let button = egui::Button::new(text)
                        .fill(if selected { Palette::BLUE } else { Color32::TRANSPARENT })
                        .stroke(Stroke::NONE)
                        .corner_radius(CornerRadius::same(6))
                        .min_size(egui::vec2(w, 22.0));
                    if ui.add(button).clicked() && !selected {
                        *value = *opt;
                        changed = true;
                    }
                }
            });
        });
    changed
}

/// Big accent-coloured main action button.
pub fn primary_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let accent = theme::accent(ui.ctx());
    let fill = if enabled { accent } else { Palette::WIDGET };
    let color = if enabled { Color32::WHITE } else { Palette::TEXT_FAINT };
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(text).font(theme::semibold(14.0)).color(color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .corner_radius(CornerRadius::same(9))
            .min_size(egui::vec2(ui.available_width(), 34.0)),
    )
}

/// A score from 0 to 100 as a ring: the arc in `color`, the number in the middle. `diameter` in
/// points.
pub fn score_ring(ui: &mut Ui, score: u8, color: Color32, diameter: f32) -> Response {
    let (rect, response) = ui.allocate_exact_size(egui::vec2(diameter, diameter), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let width = (diameter * 0.09).max(2.5);
        let radius = diameter / 2.0 - width / 2.0 - 0.5;
        let center = rect.center();
        painter.circle_stroke(center, radius, Stroke::new(width, Palette::WIDGET));
        let fraction = f32::from(score.min(100)) / 100.0;
        if fraction > 0.0 {
            let steps = (64.0 * fraction).ceil().max(2.0) as usize;
            let start = -std::f32::consts::FRAC_PI_2;
            let points: Vec<egui::Pos2> = (0..=steps)
                .map(|i| {
                    let a = start + std::f32::consts::TAU * fraction * i as f32 / steps as f32;
                    center + radius * egui::vec2(a.cos(), a.sin())
                })
                .collect();
            painter.add(egui::Shape::line(points, Stroke::new(width, color)));
        }
        painter.text(center, egui::Align2::CENTER_CENTER, score.to_string(), theme::semibold(diameter * 0.36), color);
    }
    response
}

/// The layout of a prompt: section names (`summary:`) in the accent colour, `<Subject 1>`,
/// `<Picture 2>` and `[Shot 1]` tags in blue, the rest in the text colour.
pub fn prompt_layout(text: &str, font: FontId, accent: Color32) -> LayoutJob {
    static TOKENS: OnceLock<Regex> = OnceLock::new();
    let re = TOKENS.get_or_init(|| {
        Regex::new(
            r"(?m)^(subject_definitions|summary|retention_analysis|detailed_description|overall_soundscape|non_diegetic_music):|<(?:Subject|Picture) \d+>|\[Shot \d+\]",
        )
        .expect("prompt token pattern")
    });
    let plain = TextFormat { font_id: font.clone(), color: Palette::TEXT, ..Default::default() };
    let mut job = LayoutJob::default();
    let mut at = 0;
    for m in re.find_iter(text) {
        job.append(&text[at..m.start()], 0.0, plain.clone());
        let color = if m.as_str().ends_with(':') { accent } else { Palette::INFO };
        job.append(m.as_str(), 0.0, TextFormat { color, ..plain.clone() });
        at = m.end();
    }
    job.append(&text[at..], 0.0, plain);
    job
}

/// Small icon button with a tooltip.
pub fn icon_button(ui: &mut Ui, icon: &str, tooltip: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(icon).size(14.0)).frame(true).min_size(egui::vec2(26.0, 24.0)))
        .on_hover_text(tooltip)
}

/// Rounded coloured label. The response covers the whole badge and senses clicks (tooltips,
/// clickable badges).
pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let shown = egui::Frame::new()
        .fill(color.gamma_multiply(0.16))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(8, 2))
        .show(ui, |ui| ui.add(egui::Label::new(RichText::new(text).small().color(color)).selectable(false)));
    shown.response.interact(Sense::click())
}

/// Small dim upper-case section label.
pub fn section_label(ui: &mut Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(RichText::new(text.to_uppercase()).font(theme::semibold(10.5)).color(Palette::TEXT_FAINT));
}

/// "Copy" button that puts `text` on the clipboard. Returns true when clicked.
pub fn copy_button(ui: &mut Ui, text: &str, label: &str) -> bool {
    let clicked = ui
        .add_enabled(!text.is_empty(), egui::Button::new(format!("{} {label}", icons::COPY)))
        .on_hover_text("Copy to the clipboard")
        .clicked();
    if clicked {
        ui.ctx().copy_text(text.to_owned());
    }
    clicked
}

/// Monospace text area on the dark input background. Read-only when `editable` is false.
pub fn code_view(ui: &mut Ui, id_salt: &str, text: &mut String, rows: usize, editable: bool) -> Response {
    let edit = egui::TextEdit::multiline(text)
        .id_salt(id_salt)
        .font(egui::TextStyle::Monospace)
        .desired_rows(rows)
        .desired_width(f32::INFINITY)
        .lock_focus(true)
        .interactive(editable)
        .background_color(Palette::INPUT);
    ui.add(edit)
}

/// Horizontal separator line in the outline colour.
pub fn thin_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, Palette::OUTLINE);
}

/// Format seconds as "4m 05s" / "52s".
pub fn fmt_secs(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}h {:02}m", secs / 3600, (secs % 3600) / 60)
    } else if secs >= 60 {
        format!("{}m {:02}s", secs / 60, secs % 60)
    } else {
        format!("{secs}s")
    }
}

/// PNG bytes of the app icon (`assets/icon.png`).
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/icon.png");

/// The app icon, `size` points square. Mipmapped, so it stays smooth when drawn small.
pub fn app_icon(size: f32) -> egui::Image<'static> {
    egui::Image::from_bytes("bytes://bh3-icon.png", APP_ICON_PNG)
        .texture_options(egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear)))
        .fit_to_exact_size(egui::vec2(size, size))
}

/// `BH3_DEMO=1`: workspaces may show sample content for screenshots. Always false in normal runs.
pub fn demo_mode() -> bool {
    static DEMO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DEMO.get_or_init(|| std::env::var("BH3_DEMO").is_ok_and(|v| v.trim() == "1"))
}

/// Frame of modal dialogs: dark popup background, thin outline, soft shadow, 16 px margin.
pub fn dialog_frame() -> egui::Frame {
    egui::Frame::new()
        .fill(Palette::DIALOG)
        .stroke(Stroke::new(1.0_f32, Palette::OUTLINE))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(20))
        .shadow(egui::Shadow { offset: [0, 12], blur: 36, spread: 0, color: Color32::from_black_alpha(150) })
}

/// Menu entry: icon column, label, shortcut right-aligned in dim text, a soft highlight on
/// hover. Disabled entries are greyed out but still show their tooltip. Closes the menu on click.
pub fn menu_item(ui: &mut Ui, icon: &str, label: &str, shortcut: &str, enabled: bool) -> Response {
    const ICON_COL: f32 = 28.0;
    const HEIGHT: f32 = 26.0;
    let text_color = if enabled { Palette::TEXT } else { Palette::TEXT_FAINT };
    let label_galley =
        ui.painter().layout_no_wrap(label.to_owned(), egui::FontId::proportional(13.0), Color32::PLACEHOLDER);
    let shortcut_galley = (!shortcut.is_empty()).then(|| {
        ui.painter().layout_no_wrap(shortcut.to_owned(), egui::FontId::proportional(12.0), Color32::PLACEHOLDER)
    });
    let needed = ICON_COL + label_galley.size().x + shortcut_galley.as_ref().map_or(0.0, |g| 32.0 + g.size().x) + 10.0;
    let width = ui.available_width().max(needed);
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, HEIGHT), sense);
    if ui.is_rect_visible(rect) {
        let hot = enabled && response.hovered();
        let painter = ui.painter();
        if hot {
            painter.rect_filled(rect, CornerRadius::same(6), Palette::WIDGET_HOVER);
        }
        let fg = if hot { Color32::WHITE } else { text_color };
        if !icon.is_empty() {
            let icon_color = if hot {
                Color32::WHITE
            } else if enabled {
                Palette::TEXT_DIM
            } else {
                Palette::TEXT_FAINT
            };
            painter.text(
                egui::pos2(rect.left() + ICON_COL / 2.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                icon,
                egui::FontId::proportional(15.0),
                icon_color,
            );
        }
        let label_pos = egui::pos2(rect.left() + ICON_COL, rect.center().y - label_galley.size().y / 2.0);
        painter.galley_with_override_text_color(label_pos, label_galley, fg);
        if let Some(galley) = shortcut_galley {
            let pos = egui::pos2(rect.right() - 8.0 - galley.size().x, rect.center().y - galley.size().y / 2.0);
            let color = if hot { Color32::from_gray(225) } else { Palette::TEXT_FAINT };
            painter.galley_with_override_text_color(pos, galley, color);
        }
    }
    if response.clicked() {
        ui.close_menu();
    }
    response
}

/// Thin line between groups of menu entries.
pub fn menu_separator(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 7.0), Sense::hover());
    ui.painter().hline(rect.left() + 4.0..=rect.right() - 4.0, rect.center().y, Stroke::new(1.0_f32, Palette::OUTLINE));
}

/// Colour for a usage fraction (VRAM, context): green, yellow from 80 %, red from 97 %.
pub fn usage_color(fraction: f32) -> Color32 {
    if fraction >= 0.97 {
        Palette::ERR
    } else if fraction >= 0.8 {
        Palette::WARN
    } else {
        Palette::OK
    }
}

/// Model file name for tight spaces: no folder, no `.gguf`, and a long name is cut in the middle
/// while the size and quantization stay readable:
/// `Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf` -> `Ternary-Bonsai-2-27B…PTQ1_0`.
pub fn short_model_name(name: &str, max_chars: usize) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = if file.to_ascii_lowercase().ends_with(".gguf") { &file[..file.len() - 5] } else { file };
    if stem.chars().count() <= max_chars {
        return stem.to_string();
    }
    let tokens: Vec<&str> = stem.split('-').collect();
    let is_size = |t: &&str| t.strip_suffix(['B', 'b']).is_some_and(|n| !n.is_empty() && n.parse::<f32>().is_ok());
    if let (Some(size_at), Some(quant)) = (tokens.iter().position(is_size), tokens.last()) {
        if size_at + 1 < tokens.len() - 1 {
            let short = format!("{}…{quant}", tokens[..=size_at].join("-"));
            if short.chars().count() <= max_chars {
                return short;
            }
        }
    }
    let chars: Vec<char> = stem.chars().collect();
    let keep = max_chars.max(4) - 1;
    let head = keep * 2 / 3;
    let tail = keep - head;
    let start: String = chars[..head].iter().collect();
    let end: String = chars[chars.len() - tail..].iter().collect();
    format!("{start}…{end}")
}

/// What the describe settings menu asked for.
#[derive(Default)]
pub struct LookMenu {
    /// The thinking or temperature changed (save the draft).
    pub changed: bool,
    /// "Describe again with these".
    pub redescribe: bool,
}

/// The describe settings of a picture (or a video's shots): a small button that opens Thinking
/// and Temperature for Bonsai's description, Reset and "Describe again with these". The button
/// shows the settings when they are not the default. `what` names the subject ("picture 2"),
/// `again_tip` says what "Describe again with these" does with the text; `id_salt` keeps the menus
/// of several cards apart (egui keeps one menu state per id).
pub fn describe_look_menu(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    look: &mut bh3::describe::Look,
    what: &str,
    can_redescribe: bool,
    again_tip: &str,
) -> LookMenu {
    ui.push_id(id_salt, |ui| look_menu(ui, look, what, can_redescribe, again_tip)).inner
}

fn look_menu(
    ui: &mut Ui,
    look: &mut bh3::describe::Look,
    what: &str,
    can_redescribe: bool,
    again_tip: &str,
) -> LookMenu {
    use bh3::gen::ThinkingMode;
    let mut out = LookMenu::default();
    let label = look.label();
    let text = if label.is_empty() {
        RichText::new(icons::TUNE).size(13.0)
    } else {
        RichText::new(format!("{} {label}", icons::TUNE)).small().color(theme::accent(ui.ctx()))
    };
    let menu = ui.menu_button(text, |ui| {
        ui.set_width(270.0);
        ui.label(RichText::new(format!("How the model looks at {what}")).strong());
        ui.add_space(2.0);
        ui.label(RichText::new("Thinking").color(Palette::TEXT_DIM));
        let options = ThinkingMode::all().map(|m| (m, m.label()));
        out.changed |= enum_buttons(ui, &mut look.thinking, &options);
        let (hint, color) = match look.thinking {
            ThinkingMode::Off => {
                ("Off: no reasoning, the tested setting (~18 s a picture).".to_string(), Palette::TEXT_DIM)
            }
            mode => (
                format!(
                    "{}: the model reasons first (up to {} more tokens). A picture can take 1-3 minutes and the GPU runs \
                     hot.",
                    mode.label(),
                    bh3::describe::thinking_room(mode)
                ),
                Palette::WARN,
            ),
        };
        ui.label(RichText::new(hint).small().color(color));
        ui.add_space(4.0);
        prop_row(ui, "Temperature", |ui| {
            ui.spacing_mut().slider_width = (ui.available_width() - 54.0).max(60.0);
            let slider = egui::Slider::new(&mut look.temperature, 0.0..=1.5).step_by(0.05).fixed_decimals(2);
            let resp = ui.add(slider).on_hover_text("0.2 (default): the same facts every time; higher: freer wording");
            out.changed |= resp.changed();
        });
        let auto = look.auto_max_tokens();
        prop_row(ui, "Max tokens", |ui| {
            let mut value = look.max_tokens();
            let (lo, hi) = (*bh3::describe::LOOK_TOKENS.start(), *bh3::describe::LOOK_TOKENS.end());
            let drag = egui::DragValue::new(&mut value).range(lo..=hi).speed(16.0);
            let resp =
                ui.add_sized([90.0, 20.0], drag).on_hover_text("Most new tokens of the description, thinking included");
            if resp.changed() {
                // The automatic limit typed by hand stays automatic.
                look.max_tokens = (value != auto).then_some(value);
                out.changed = true;
            }
            if look.max_tokens.is_some() {
                let back = ui.small_button(format!("Auto ({auto})")).on_hover_text(format!(
                    "{} tokens for the description{}",
                    bh3::describe::MAX_TOKENS,
                    if look.thinking == ThinkingMode::Off { "" } else { " and room for the thinking" }
                ));
                if back.clicked() {
                    look.max_tokens = None;
                    out.changed = true;
                }
            } else {
                ui.label(RichText::new("auto").small().color(Palette::TEXT_FAINT));
            }
        });
        if look.thinking != ThinkingMode::Off && look.max_tokens() < auto {
            let text = format!("{} Thinking may use all {} tokens before it writes.", icons::WARN, look.max_tokens());
            ui.label(RichText::new(text).small().color(Palette::WARN));
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let default = look.is_default();
            let reset = ui
                .add_enabled(!default, egui::Button::new("Reset"))
                .on_hover_text("Thinking high, temperature 0.2, tokens auto")
                .on_disabled_hover_text("These are the default settings");
            if reset.clicked() {
                *look = bh3::describe::Look::default();
                out.changed = true;
            }
            let again = ui
                .add_enabled(can_redescribe, egui::Button::new(format!("{} Describe again with these", icons::RESTART)))
                .on_hover_text(again_tip)
                .on_disabled_hover_text("Add a picture first, or wait for the describe that runs");
            if again.clicked() {
                out.redescribe = true;
                ui.close_menu();
            }
        });
        ui.label(
            RichText::new(
                "Saved with it. Each setting keeps its own description: one made before comes back at once (Re-describe asks the model again).",
            )
                .small()
                .color(Palette::TEXT_FAINT),
        );
    });
    menu.response.on_hover_text(if label.is_empty() {
        format!("Describe settings of {what}: thinking high, temperature 0.2, tokens auto")
    } else {
        format!("Describe settings of {what}: {label}")
    });
    out
}

#[cfg(test)]
mod tests {
    use super::{icons, short_model_name};

    /// Every icon glyph of the shell must exist in the fonts the app loads (a missing one renders
    /// as an empty box).
    #[test]
    fn icon_glyphs_exist_in_the_fonts() {
        let ctx = eframe::egui::Context::default();
        super::theme::install_fonts(&ctx);
        let _ = ctx.run(Default::default(), |_| {});
        let used = [
            icons::WRITE,
            icons::CHAT,
            icons::LIBRARY,
            icons::HISTORY,
            icons::SERVER,
            icons::SETTINGS,
            icons::PLAY,
            icons::STOP,
            icons::RESTART,
            icons::FOLDER,
            icons::ADD,
            icons::CHECK,
            icons::WARN,
            icons::INFO,
            icons::NOTE,
            icons::SEARCH,
            icons::LIBRARY,
            icons::TRASH,
            icons::DOWNLOAD,
            icons::PAUSE,
            icons::QUIT,
            icons::EJECT,
            icons::GLOBE,
            icons::PALETTE,
            icons::CLOSE,
            icons::DOWN,
            icons::RIGHT,
            "…",
            "›",
            "°",
            "·",
            "•",
            "●",
            "→",
            "≈",
            "≤",
        ];
        let font = eframe::egui::FontId::proportional(13.0);
        let missing: Vec<&str> = used.into_iter().filter(|g| !ctx.fonts(|f| f.has_glyphs(&font, g))).collect();
        assert!(missing.is_empty(), "glyphs missing from the fonts: {missing:?}");
        // The icons are Phosphor's private-use code points, which the text font leaves free.
        assert!(icons::WRITE.chars().all(|c| ('\u{E000}'..='\u{F8FF}').contains(&c)));
    }

    #[test]
    fn short_model_names() {
        assert_eq!(short_model_name("Bonsai2-27B-PTQ1_0.gguf", 28), "Bonsai2-27B-PTQ1_0");
        assert_eq!(
            short_model_name(r"D:\m\Ternary-Bonsai-2-27B-Uncensored-Heretic-PTQ1_0.gguf", 28),
            "Ternary-Bonsai-2-27B…PTQ1_0"
        );
        let generic = short_model_name("averyveryverylongmodelnamewithoutanydashes.gguf", 20);
        assert_eq!(generic.chars().count(), 20);
        assert!(generic.contains('…'));
    }

    #[test]
    fn prompt_sections_and_tags_are_coloured() {
        let accent = eframe::egui::Color32::from_rgb(1, 2, 3);
        let job = super::prompt_layout(
            "summary:\n<Subject 1> in [Shot 1] waves.",
            eframe::egui::FontId::monospace(13.0),
            accent,
        );
        let colours: Vec<(String, eframe::egui::Color32)> = job
            .sections
            .iter()
            .map(|s| (job.text[s.byte_range.clone()].to_string(), s.format.color))
            .filter(|(t, _)| !t.is_empty())
            .collect();
        assert_eq!(
            colours,
            vec![
                ("summary:".to_string(), accent),
                ("\n".to_string(), super::Palette::TEXT),
                ("<Subject 1>".to_string(), super::Palette::INFO),
                (" in ".to_string(), super::Palette::TEXT),
                ("[Shot 1]".to_string(), super::Palette::INFO),
                (" waves.".to_string(), super::Palette::TEXT),
            ]
        );
    }
}
