//! A right-click menu for text boxes: Undo, Redo, Cut, Copy, Paste, Select all. The pick is
//! replayed on the box the next frame as the keyboard's own event (Ctrl+Z, Cut, Paste ...), so
//! egui's editing does the work - the selection, the undo history - and a paste goes through the
//! same handling as Ctrl+V (the chat's long pastes and copied messages).
//!
//! Use: [`replay`] before adding the box, [`menu`] on its response.

use eframe::egui::{self, Event, Id, Key, Modifiers, Response, Ui};

use super::widgets::icons;

/// What was picked in the menu of a box.
#[derive(Debug, Clone, PartialEq)]
enum Pick {
    Undo,
    Redo,
    Cut,
    Copy,
    Paste(String),
    SelectAll,
}

fn slot(id: Id) -> Id {
    id.with("bh3-text-menu")
}

/// Ctrl (Command on a Mac) with `key`, as the keyboard sends it.
fn shortcut(key: Key) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed: true,
        repeat: false,
        modifiers: Modifiers {
            ctrl: !cfg!(target_os = "macos"),
            mac_cmd: cfg!(target_os = "macos"),
            command: true,
            ..Modifiers::NONE
        },
    }
}

impl Pick {
    fn event(self) -> Event {
        match self {
            Pick::Undo => shortcut(Key::Z),
            Pick::Redo => shortcut(Key::Y),
            Pick::Cut => Event::Cut,
            Pick::Copy => Event::Copy,
            Pick::Paste(text) => Event::Paste(text),
            Pick::SelectAll => shortcut(Key::A),
        }
    }
}

/// Before the text box `id` is added: give it the focus and its event when something was picked
/// in its menu last frame.
pub fn replay(ui: &Ui, id: Id) {
    let Some(pick) = ui.ctx().data_mut(|d| d.remove_temp::<Option<Pick>>(slot(id))).flatten() else {
        return;
    };
    ui.memory_mut(|m| m.request_focus(id));
    ui.ctx().input_mut(|i| i.events.push(pick.event()));
}

/// The text on the clipboard, if any.
fn clipboard_text() -> Option<String> {
    arboard::Clipboard::new().ok()?.get_text().ok().filter(|t| !t.is_empty())
}

/// The right-click menu of the text box `response` (its id is the box's), for the text `text`.
pub fn menu(response: &Response, text: &str) {
    let id = response.id;
    response.context_menu(|ui| {
        let state = egui::TextEdit::load_state(ui.ctx(), id);
        let range = state.as_ref().and_then(|s| s.cursor.char_range());
        let selected = range.is_some_and(|r| r.primary.index != r.secondary.index);
        let current = (range.unwrap_or_default(), text.to_owned());
        let (undo, redo) =
            state.map(|s| s.undoer()).map_or((false, false), |u| (u.has_undo(&current), u.has_redo(&current)));
        let item = |ui: &mut Ui, enabled: bool, label: String, keys: &str| {
            let button = egui::Button::new(label).shortcut_text(keys).min_size(egui::vec2(170.0, 0.0));
            ui.add_enabled(enabled, button).clicked()
        };
        let mut pick = None;
        if item(ui, undo, format!("{} Undo", icons::UNDO), "Ctrl+Z") {
            pick = Some(Pick::Undo);
        }
        if item(ui, redo, format!("{} Redo", icons::REDO), "Ctrl+Y") {
            pick = Some(Pick::Redo);
        }
        ui.separator();
        if item(ui, selected, format!("{} Cut", icons::CUT), "Ctrl+X") {
            pick = Some(Pick::Cut);
        }
        if item(ui, selected, format!("{} Copy", icons::COPY), "Ctrl+C") {
            pick = Some(Pick::Copy);
        }
        let mut close = false;
        if item(ui, true, format!("{} Paste", icons::PASTE), "Ctrl+V") {
            match clipboard_text() {
                Some(text) => pick = Some(Pick::Paste(text)),
                // Nothing to paste: the box gets its focus back as it was.
                None => {
                    ui.memory_mut(|m| m.request_focus(id));
                    close = true;
                }
            }
        }
        ui.separator();
        if item(ui, !text.is_empty(), format!("{} Select all", icons::SELECT_ALL), "Ctrl+A") {
            pick = Some(Pick::SelectAll);
        }
        if pick.is_some() || close {
            ui.close_menu();
        }
        if let Some(pick) = pick {
            ui.ctx().data_mut(|d| d.insert_temp(slot(id), Some(pick)));
            ui.ctx().request_repaint();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_replay_as_the_keyboards_events() {
        assert_eq!(Pick::Cut.event(), Event::Cut);
        assert_eq!(Pick::Paste("a".into()).event(), Event::Paste("a".into()));
        let Event::Key { key, modifiers, pressed, .. } = Pick::Undo.event() else { panic!("a key") };
        assert!(pressed && key == Key::Z && modifiers.command);
        assert!(modifiers.matches_logically(Modifiers::COMMAND));
        let Event::Key { key, .. } = Pick::Redo.event() else { panic!("a key") };
        assert_eq!(key, Key::Y);
    }
}
