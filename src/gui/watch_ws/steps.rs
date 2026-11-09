//! The Watch page's numbered steps (① Video ② Shots ③ Watch ④ Change ⑤ Prompt): the step at hand
//! is open with one line saying what to do, a finished step folds to a ✓ and what was chosen
//! (Change opens it again), a later step is greyed with what it waits for.

use eframe::egui::{self, Align, Align2, Color32, Layout, Margin, RichText, Sense, Ui};

use crate::gui::theme::{self, Palette};
use crate::gui::widgets::{self, icons};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Look {
    /// The step at hand.
    Open,
    /// Finished (shown folded unless opened again).
    Done,
    /// Waits for an earlier step.
    Later,
}

/// One step's card.
pub(crate) struct Card<'a> {
    pub n: u8,
    pub title: &'a str,
    pub look: Look,
    /// What to do (open), what was chosen (done) or what it waits for (later).
    pub note: &'a str,
    /// A finished step opened again by Change.
    pub opened: bool,
}

/// Draw `card`, its body when it is open; `Some(open)` when Change / Done was clicked.
pub(crate) fn card(ui: &mut Ui, card: Card, add: impl FnOnce(&mut Ui)) -> Option<bool> {
    let mut toggled = None;
    let accent = theme::accent(ui.ctx());
    let body = card.look == Look::Open || (card.look == Look::Done && card.opened);
    widgets::card_frame().inner_margin(Margin::same(10)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(egui::vec2(22.0, 22.0), Sense::hover());
            let (fill, mark, color) = match card.look {
                Look::Done => (Palette::OK, icons::CHECK.to_string(), Color32::BLACK),
                Look::Open => (accent, card.n.to_string(), Color32::WHITE),
                Look::Later => (Palette::WIDGET, card.n.to_string(), Palette::TEXT_FAINT),
            };
            ui.painter().circle_filled(rect.center(), 11.0, fill);
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, mark, theme::semibold(12.0), color);
            let title_color = if card.look == Look::Later { Palette::TEXT_FAINT } else { Palette::TEXT };
            ui.label(RichText::new(card.title).font(theme::semibold(14.0)).color(title_color));
            if card.look == Look::Done {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let label = if card.opened { "Done" } else { "Change" };
                    if ui.small_button(label).clicked() {
                        toggled = Some(!card.opened);
                    }
                });
            }
        });
        if !card.note.is_empty() {
            let color = match card.look {
                Look::Open => Palette::TEXT_DIM,
                Look::Done => Palette::TEXT,
                Look::Later => Palette::TEXT_FAINT,
            };
            ui.add(egui::Label::new(RichText::new(card.note).small().color(color)).wrap());
        }
        if body {
            ui.add_space(4.0);
            add(ui);
        }
    });
    ui.add_space(8.0);
    toggled
}
