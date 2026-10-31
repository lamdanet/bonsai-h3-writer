//! Bonsai H3 Writer - desktop app.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gui;

use eframe::egui;

/// `BH3_WINDOW=1536x800` (screenshots): the window's inner size in points, e.g. a maximised window
/// on a 1920x1080 laptop screen at 125 %.
fn window_size() -> [f32; 2] {
    let parsed = std::env::var("BH3_WINDOW").ok().and_then(|v| {
        let (w, h) = v.trim().split_once(['x', 'X'])?;
        Some([w.trim().parse::<f32>().ok()?, h.trim().parse::<f32>().ok()?])
    });
    parsed.filter(|[w, h]| *w >= 640.0 && *h >= 480.0).unwrap_or([1440.0, 900.0])
}

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_title(format!("{} {}", bh3::APP_NAME, bh3::VERSION))
        .with_app_id(bh3::APP_ID)
        .with_inner_size(window_size())
        .with_min_inner_size([980.0, 620.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")) {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(bh3::APP_NAME, options, Box::new(|cc| Ok(Box::new(gui::BonsaiApp::new(cc)))))
}
