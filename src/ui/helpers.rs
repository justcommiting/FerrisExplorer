use std::path::Path;

use eframe::egui;

use crate::app::FerrisExplorerApp;
use crate::core::VNode;

pub const COLOUR_SELECTED_ROW: egui::Color32 = egui::Color32::from_rgb(9, 71, 119);
pub const COLOUR_OVERLAY_BG: egui::Color32 = egui::Color32::from_rgb(37, 37, 38);
pub const COLOUR_OVERLAY_BORDER: egui::Color32 = egui::Color32::from_rgb(60, 60, 60);
pub const COLOUR_ACCENT: egui::Color32 = egui::Color32::from_rgb(56, 132, 206);

pub const ROW_HEIGHT: f32 = 24.0;

impl FerrisExplorerApp {
    pub fn format_size(bytes: u64) -> String {
        if bytes == 0 {
            return "0 B".to_string();
        }
        const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
        let mut size = bytes as f64;
        let mut idx = 0;
        while size >= 1024.0 && idx < UNITS.len() - 1 {
            size /= 1024.0;
            idx += 1;
        }
        format!("{:.1} {}", size, UNITS[idx])
    }

    pub fn format_timestamp(secs: u64) -> String {
        if secs == 0 {
            return "--".to_string();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let age = now.saturating_sub(secs);
        let days = age / 86400;
        match days {
            0 => "Today".to_string(),
            1 => "Yesterday".to_string(),
            2..=6 => format!("{} days ago", days),
            _ => {
                let total_days = secs / 86400;
                let year = 1970 + (total_days as f64 / 365.25) as u64;
                let month = ((total_days as f64 / 30.4375) % 12.0 + 1.0) as u64;
                let day = (total_days as f64 % 30.4375 + 1.0) as u64;
                format!("{:02}/{:02}/{:04}", month, day, year)
            }
        }
    }

    pub fn kind_label(node: &VNode) -> &'static str {
        if node.is_dir {
            return "Folder";
        }
        match node
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .as_deref()
        {
            Some("rs") => "Rust Source",
            Some("py") => "Python",
            Some("js") => "JavaScript",
            Some("ts") => "TypeScript",
            Some("toml") => "TOML",
            Some("json") => "JSON",
            Some("md") => "Markdown",
            Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp") => "Image",
            Some("mp4" | "avi" | "mkv" | "mov") => "Video",
            Some("mp3" | "wav" | "flac" | "ogg") => "Audio",
            Some("pdf") => "PDF Document",
            Some("zip" | "tar" | "gz" | "rar" | "7z") => "Archive",
            Some("html" | "css") => "Web",
            Some("sh" | "bat" | "ps1") => "Script",
            Some("exe" | "dll" | "msi") => "Executable",
            Some("yaml" | "yml") => "YAML",
            Some("xml") => "XML",
            Some("csv") => "CSV",
            Some("log") => "Log",
            Some("txt") => "Text",
            _ => "File",
        }
    }

    pub fn launch_file(path: &Path) {
        let result = match std::env::consts::OS {
            "macos" => std::process::Command::new("open").arg(path).spawn(),
            "windows" => std::process::Command::new("cmd")
                .args(["/C", "start", &path.to_string_lossy()])
                .spawn(),
            _ => std::process::Command::new("xdg-open").arg(path).spawn(),
        };
        if let Err(e) = result {
            eprintln!("Failed to open '{}': {e}", path.display());
        }
    }

    pub fn reveal_label() -> &'static str {
        if cfg!(target_os = "windows") {
            "Show in Explorer"
        } else if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in File Manager"
        }
    }
}
