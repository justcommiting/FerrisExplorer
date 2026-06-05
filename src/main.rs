mod core;
mod db;
mod search;
mod watcher;
mod analyzer;
mod sys;
mod gui;

use eframe::egui;
use gui::FerrisExplorerApp;

fn main() -> eframe::Result<()> {
    // 1. Initialize Tokio runtime context
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = rt.enter();

    // 2. Configure window viewport options
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FerrisExplorer")
            .with_inner_size([960.0, 620.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };

    // 3. Launch native desktop GUI
    eframe::run_native(
        "FerrisExplorer",
        options,
        Box::new(|_cc| Ok(Box::new(FerrisExplorerApp::new()))),
    )
}
