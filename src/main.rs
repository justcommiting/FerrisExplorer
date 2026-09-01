mod analyzer;
mod app;
mod commands;
mod core;
mod db;
mod git;
mod nl;
mod ops;
mod search;
mod search_service;
mod sort;
mod sys;
mod tab;
#[cfg(test)]
mod testutil;
mod ui;
mod watch;

use app::FerrisExplorerApp;
use eframe::egui;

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
