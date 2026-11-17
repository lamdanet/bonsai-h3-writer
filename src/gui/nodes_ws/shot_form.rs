//! The Shot node's form in Properties: duration, cuts and action ([`shot_panel`]), the look
//! ([`look_panel`]) and the dialogue ([`dialogue_panel`]).

use bh3::lengths;
use bh3::request::{CameraPreset, DialogueLine, RequestSpec, StylePreset};
use bh3::runtime::ModelName;
use bh3::video as vid;
use eframe::egui::{self, RichText, TextEdit, Ui};

use crate::gui::theme::Palette;
use crate::gui::widgets::{self, icons};

/// Duration, cuts and action. `with_video`: the spec's reference video decides the cuts.
pub(super) fn shot_panel(ui: &mut Ui, spec: &mut RequestSpec, with_video: bool) {
    let video = spec.used_video().filter(|_| with_video);
    let video_shots = video.map(|v| v.shots.len()).filter(|n| *n > 0);
    let video_action = video.is_some_and(|v| v.role.gives_action()) && video_shots.is_some();
    let mut durations = lengths::DURATIONS.to_vec();
    if let Some(fits) = video.and_then(|v| v.length_s).map(vid::suggested_duration) {
        durations.push(fits);
        durations.sort_unstable();
        durations.dedup();
    }
    let title = if with_video { "Shot" } else { "What happens" };
    widgets::panel(ui, "write-shot", title, true, |ui| {
        widgets::prop_row(ui, "Duration", |ui| {
            let resp = egui::ComboBox::from_id_salt("write-duration")
                .width(150.0)
                .selected_text(duration_label(spec.duration_s))
                .show_ui(ui, |ui| {
                    for d in durations {
                        ui.selectable_value(&mut spec.duration_s, d, duration_label(d));
                    }
                })
                .response;
            resp.on_hover_text(
                "H3 renders 24 fps on a 17k+5 frame grid, so the clip is a little longer than asked.\n\
                 The prompt uses the real length.",
            );
            let frames = lengths::frames_for_seconds(spec.duration_s as f32);
            ui.label(RichText::new(format!("{frames} frames at 24 fps")).color(Palette::TEXT_DIM));
        });
        widgets::prop_row(ui, "Cuts", |ui| {
            if let Some(shots) = video_shots {
                ui.label(format!("{} as in Video 1", cuts_label(shots as u32 - 1)))
                    .on_hover_text("The reference video's shots decide the cuts (Reference video panel)");
                return;
            }
            let suggested = lengths::suggested_max_cuts(spec.duration_s as f32);
            ui.add(
                egui::DragValue::new(&mut spec.cuts)
                    .range(0..=suggested + 1)
                    .speed(0.05)
                    .custom_formatter(|v, _| cuts_label(v.round().max(0.0) as u32))
                    .custom_parser(parse_cuts),
            )
            .on_hover_text("0 = one continuous take. About one cut per 3 s works best.");
            let text = format!("up to {suggested} for {} s", spec.duration_s);
            ui.label(RichText::new(text).color(Palette::TEXT_DIM));
        });
        widgets::prop_row(ui, "Action", |ui| {
            ui.add(
                TextEdit::multiline(&mut spec.action)
                    .id_salt("write-action")
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .hint_text(if video_action {
                        "Optional: Video 1's shots give the action - add what else happens"
                    } else {
                        "What happens: one continuous action per shot works best"
                    }),
            );
        });
    });
}

pub(super) fn look_panel(ui: &mut Ui, spec: &mut RequestSpec, model: &ModelName) {
    widgets::panel(ui, "write-look", "Look", true, |ui| {
        widgets::prop_row(ui, "Style", |ui| {
            egui::ComboBox::from_id_salt("write-style").width(170.0).selected_text(spec.style.label()).show_ui(
                ui,
                |ui| {
                    for &style in StylePreset::all() {
                        let resp = ui.selectable_value(&mut spec.style, style, style.label());
                        if !style.words().is_empty() {
                            resp.on_hover_text(style.words());
                        }
                    }
                },
            );
            if spec.style == StylePreset::Custom {
                ui.add(
                    TextEdit::singleline(&mut spec.style_custom)
                        .id_salt("write-style-custom")
                        .desired_width(f32::INFINITY)
                        .hint_text("your look: colours, light, grain, lens"),
                );
            } else {
                ui.add(egui::Label::new(RichText::new(spec.style.words()).color(Palette::TEXT_DIM)).truncate());
            }
        });
        widgets::prop_row(ui, "Camera", |ui| {
            egui::ComboBox::from_id_salt("write-camera").width(170.0).selected_text(spec.camera.label()).show_ui(
                ui,
                |ui| {
                    for &camera in CameraPreset::all() {
                        let resp = ui.selectable_value(&mut spec.camera, camera, camera.label());
                        if !camera.words().is_empty() {
                            resp.on_hover_text(camera.words());
                        }
                    }
                },
            );
            match spec.camera {
                CameraPreset::Custom => {
                    ui.add(
                        TextEdit::singleline(&mut spec.camera_custom)
                            .id_salt("write-camera-custom")
                            .desired_width(f32::INFINITY)
                            .hint_text("how the camera moves"),
                    );
                }
                CameraPreset::Auto => {
                    ui.label(RichText::new(format!("{model} chooses")).color(Palette::TEXT_DIM));
                }
                preset => {
                    ui.add(egui::Label::new(RichText::new(preset.words()).color(Palette::TEXT_DIM)).truncate());
                }
            }
        });
        let rows: [(&str, &mut String, &str, &str); 3] = [
            (
                "Place",
                &mut spec.place,
                "write-place",
                "where it happens, light, time of day (when no picture gives it)",
            ),
            ("Outfit", &mut spec.outfit, "write-outfit", "empty = keep the outfit of the pictures"),
            (
                "Extra people",
                &mut spec.extra_people,
                "write-extra-people",
                "people without a photo, e.g. a young man with short dark hair, blue shirt",
            ),
        ];
        for (label, value, id, hint) in rows {
            widgets::prop_row(ui, label, |ui| {
                ui.add(
                    TextEdit::multiline(value).id_salt(id).desired_rows(1).desired_width(f32::INFINITY).hint_text(hint),
                );
            });
        }
    });
}

pub(super) fn dialogue_panel(ui: &mut Ui, spec: &mut RequestSpec, model: &ModelName) {
    let title = match spec.dialogue.len() {
        0 => "Dialogue".to_string(),
        n => format!("Dialogue  ·  {n}"),
    };
    widgets::panel(ui, "write-dialogue", &title, true, |ui| {
        let mut remove = None;
        for (i, line) in spec.dialogue.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(
                    TextEdit::singleline(&mut line.speaker)
                        .id_salt(("write-dialogue-speaker", i))
                        .desired_width(110.0)
                        .hint_text("she / the man"),
                );
                let width = (ui.available_width() - 30.0).max(80.0);
                ui.add(
                    TextEdit::singleline(&mut line.words)
                        .id_salt(("write-dialogue-words", i))
                        .desired_width(width)
                        .hint_text("the exact words"),
                );
                if widgets::icon_button(ui, icons::TRASH, "Remove this line").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            spec.dialogue.remove(i);
        }
        ui.horizontal(|ui| {
            let add = ui.button(format!("{} Add line", icons::ADD)).on_hover_text("Add a line of dialogue");
            if add.clicked() {
                spec.dialogue.push(DialogueLine::default());
            }
            ui.label(
                RichText::new(format!("Exact words are kept; {} adds the speaker ids and <d> tags", model.mid()))
                    .small()
                    .color(Palette::TEXT_DIM),
            );
        });
    });
}

/// `6 s → 6.58 s`.
fn duration_label(seconds: u32) -> String {
    format!("{seconds} s  →  {} s", lengths::format_real(seconds as f32))
}

fn cuts_label(cuts: u32) -> String {
    match cuts {
        0 => "one take".to_string(),
        1 => "1 cut".to_string(),
        n => format!("{n} cuts"),
    }
}

/// Typed cuts: a number, or "one take".
fn parse_cuts(text: &str) -> Option<f64> {
    let text = text.trim().to_ascii_lowercase();
    if text.starts_with("one") || text.starts_with("no") {
        return Some(0.0);
    }
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    digits.parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_cuts() {
        assert_eq!(parse_cuts("one take"), Some(0.0));
        assert_eq!(parse_cuts("2 cuts"), Some(2.0));
        assert_eq!(cuts_label(1), "1 cut");
    }
}
