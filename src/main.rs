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

/// Where panics are recorded. A GUI app launched from Finder has no visible
/// stderr, so without this a crash leaves no trace.
fn crash_log_path() -> std::path::PathBuf {
    sys::get_home_dir().join(".ferris_explorer_crash.log")
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        use std::io::Write;
        let when = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let thread = std::thread::current();
        let entry = format!(
            "[{when}] thread '{}' panicked: {info}\n{}\n",
            thread.name().unwrap_or("<unnamed>"),
            std::backtrace::Backtrace::capture()
        );
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(crash_log_path())
        {
            let _ = f.write_all(entry.as_bytes());
        }
        default_hook(info);
    }));
}

fn main() -> eframe::Result<()> {
    install_panic_hook();

    // 1. Initialize Tokio runtime context
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("FerrisExplorer: cannot start async runtime: {e}");
            std::process::exit(1);
        }
    };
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
