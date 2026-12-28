//! TLIG YouTube Updater.

mod links;
mod plan;
mod store;
mod theme;
mod ui;
mod youtube;

use eframe::egui;

const APP_NAME: &str = "TLIG YouTube Updater";

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_app_id(store::APP_ID)
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size([920.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_NAME,
        options,
        Box::new(|cc| Ok(Box::new(ui::App::new(&cc.egui_ctx)))),
    )
}
