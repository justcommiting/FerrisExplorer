use std::path::Path;

use eframe::egui;

use crate::app::FerrisExplorerApp;
use crate::core::VNode;

// Shared palette. Everything else in the UI is built from these few tones so
// panels, overlays, and detached viewports read as one theme rather than a
// patchwork of ad-hoc colours.
pub const COLOUR_ACCENT: egui::Color32 = egui::Color32::from_rgb(74, 158, 235);
pub const COLOUR_BG_BASE: egui::Color32 = egui::Color32::from_rgb(24, 24, 26);
pub const COLOUR_BG_PANEL: egui::Color32 = egui::Color32::from_rgb(30, 30, 33);
pub const COLOUR_BG_ELEVATED: egui::Color32 = egui::Color32::from_rgb(38, 38, 42);
pub const COLOUR_BORDER: egui::Color32 = egui::Color32::from_rgb(54, 54, 58);
pub const COLOUR_SELECTED_ROW: egui::Color32 =
    egui::Color32::from_rgba_premultiplied(20, 45, 66, 200);
pub const COLOUR_OVERLAY_BG: egui::Color32 = COLOUR_BG_ELEVATED;
pub const COLOUR_OVERLAY_BORDER: egui::Color32 = COLOUR_BORDER;

pub const ROW_HEIGHT: f32 = 26.0;

/// Apply the app's theme (colours, spacing, rounding) to a context. Called
/// once for the main window and again for each detached viewport so every
/// window matches -- `egui::Context::set_visuals` is per-viewport, it does
/// not inherit from the parent.
pub fn apply_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();

    visuals.panel_fill = COLOUR_BG_PANEL;
    visuals.window_fill = COLOUR_BG_ELEVATED;
    visuals.extreme_bg_color = COLOUR_BG_BASE;
    visuals.faint_bg_color = egui::Color32::from_rgb(34, 34, 37);
    visuals.window_stroke = egui::Stroke::new(1.0_f32, COLOUR_BORDER);

    visuals.selection.bg_fill = COLOUR_ACCENT.linear_multiply(0.35);
    visuals.selection.stroke = egui::Stroke::new(1.0_f32, COLOUR_ACCENT);

    visuals.widgets.noninteractive.bg_fill = COLOUR_BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0_f32, COLOUR_BORDER);

    visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(44, 44, 48);
    visuals.widgets.inactive.rounding = egui::Rounding::same(4.0);

    visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(52, 52, 58);
    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0_f32, COLOUR_ACCENT);
    visuals.widgets.hovered.rounding = egui::Rounding::same(4.0);

    visuals.widgets.active.bg_fill = COLOUR_ACCENT.linear_multiply(0.5);
    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5_f32, COLOUR_ACCENT);
    visuals.widgets.active.rounding = egui::Rounding::same(4.0);

    ctx.set_visuals(visuals);

    ctx.style_mut(|style| {
        style.spacing.item_spacing = egui::vec2(6.0, 6.0);
        style.spacing.button_padding = egui::vec2(8.0, 4.0);
        style.spacing.window_margin = egui::Margin::same(10.0);
    });
}

const SECS_PER_DAY: u64 = 86_400;

/// Convert days since the Unix epoch into a `(year, month, day)` civil date.
///
/// This is Howard Hinnant's `civil_from_days`, which is exact for the
/// proleptic Gregorian calendar. It replaces arithmetic that divided by the
/// *average* year and month lengths (365.25 and 30.4375); that drifted badly,
/// rendering 2000-01-01 as "12/30/1999" and today's date two days early.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    // Shift the epoch to 0000-03-01 so leap days fall at the end of the cycle.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // day of era, [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // day of year, [0, 365]
    let mp = (5 * doy + 2) / 153; // March-based month, [0, 11]
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Render a modification time relative to `now`, falling back to an absolute
/// date once it is more than a week old.
///
/// Dates are UTC: converting to local time would need a timezone database,
/// which the app does not carry.
fn format_timestamp_at(secs: u64, now: u64) -> String {
    if secs == 0 {
        return "--".to_string();
    }
    let days_ago = now.saturating_sub(secs) / SECS_PER_DAY;
    match days_ago {
        0 => "Today".to_string(),
        1 => "Yesterday".to_string(),
        2..=6 => format!("{} days ago", days_ago),
        _ => {
            let (year, month, day) = civil_from_days((secs / SECS_PER_DAY) as i64);
            format!("{:02}/{:02}/{:04}", month, day, year)
        }
    }
}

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
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        format_timestamp_at(secs, now)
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

    /// A single glyph representing a node's kind, used ahead of the name in
    /// row/list views so file type is scannable without reading the Kind
    /// column.
    pub fn kind_icon(node: &VNode) -> &'static str {
        if node.is_dir {
            return "📁";
        }
        match node
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .as_deref()
        {
            Some("rs" | "py" | "js" | "ts" | "c" | "cpp" | "h" | "go" | "java" | "rb") => "📜",
            Some("toml" | "json" | "yaml" | "yml" | "xml" | "ini" | "cfg") => "⚙",
            Some("md" | "txt" | "log" | "csv") => "📄",
            Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp") => "🖼",
            Some("mp4" | "avi" | "mkv" | "mov") => "🎬",
            Some("mp3" | "wav" | "flac" | "ogg") => "🎵",
            Some("pdf") => "📕",
            Some("zip" | "tar" | "gz" | "rar" | "7z") => "📦",
            Some("html" | "css") => "🌐",
            Some("sh" | "bat" | "ps1") => "🖥",
            Some("exe" | "dll" | "msi") => "⚡",
            _ => "📄",
        }
    }

    /// Arguments for `cmd /C start` so a path with spaces is not treated as a
    /// window title, and the path is a separate argv token rather than
    /// interpolated into a shell line.
    pub fn windows_start_args(path: &Path) -> Vec<std::ffi::OsString> {
        vec![
            "/C".into(),
            "start".into(),
            "".into(),
            path.as_os_str().to_os_string(),
        ]
    }

    pub fn launch_file(path: &Path) {
        let result = match std::env::consts::OS {
            "macos" => std::process::Command::new("open").arg(path).spawn(),
            "windows" => std::process::Command::new("cmd")
                .args(Self::windows_start_args(path))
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Seconds since the epoch for a given civil date, computed independently
    /// of `civil_from_days` (days_from_civil, the inverse algorithm).
    fn epoch_secs(year: i64, month: u32, day: u32) -> u64 {
        let y = if month <= 2 { year - 1 } else { year };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = y - era * 400;
        let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
        let doy = (153 * mp + 2) / 5 + day as i64 - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = era * 146_097 + doe - 719_468;
        (days as u64) * SECS_PER_DAY
    }

    #[test]
    fn civil_from_days_matches_known_dates() {
        // The four cases the previous average-length arithmetic got wrong,
        // plus the epoch and a leap day.
        let cases = [
            (0_i64, (1970, 1, 1)),
            (10_957, (2000, 1, 1)),   // was rendered 12/30/1999
            (10_655, (1999, 3, 5)),   // was rendered 03/02/1999
            (19_782, (2024, 2, 29)),  // leap day
            (20_453, (2025, 12, 31)), // was rendered 12/30/2025
            (20_662, (2026, 7, 28)),  // was rendered 07/26/2026
        ];
        for (days, expected) in cases {
            assert_eq!(civil_from_days(days), expected, "day {days}");
        }
    }

    #[test]
    fn civil_from_days_round_trips_across_decades() {
        // Every day from 1970 to ~2040 must survive a round trip.
        for days in 0..25_600_i64 {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(
                epoch_secs(y, m, d) / SECS_PER_DAY,
                days as u64,
                "round trip failed at day {days} -> {y}-{m}-{d}"
            );
        }
    }

    #[test]
    fn civil_from_days_handles_year_and_month_boundaries() {
        for (y, m, d) in [
            (2023, 12, 31),
            (2024, 1, 1),
            (2024, 2, 28),
            (2024, 3, 1),
            (2100, 2, 28), // 2100 is not a leap year
            (2100, 3, 1),
        ] {
            let days = (epoch_secs(y, m, d) / SECS_PER_DAY) as i64;
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }

    #[test]
    fn format_timestamp_uses_relative_labels_within_a_week() {
        let now = epoch_secs(2026, 7, 28);
        assert_eq!(format_timestamp_at(now, now), "Today");
        assert_eq!(format_timestamp_at(now - SECS_PER_DAY, now), "Yesterday");
        assert_eq!(
            format_timestamp_at(now - 3 * SECS_PER_DAY, now),
            "3 days ago"
        );
        assert_eq!(
            format_timestamp_at(now - 6 * SECS_PER_DAY, now),
            "6 days ago"
        );
    }

    #[test]
    fn format_timestamp_switches_to_an_absolute_date_after_a_week() {
        let now = epoch_secs(2026, 7, 28);
        assert_eq!(
            format_timestamp_at(now - 7 * SECS_PER_DAY, now),
            "07/21/2026"
        );
        assert_eq!(
            format_timestamp_at(epoch_secs(2000, 1, 1), now),
            "01/01/2000"
        );
    }

    #[test]
    fn format_timestamp_reports_unknown_and_future_times_safely() {
        let now = epoch_secs(2026, 7, 28);
        // 0 means "the filesystem did not tell us".
        assert_eq!(format_timestamp_at(0, now), "--");
        // A clock-skewed future mtime must not underflow into a huge age.
        assert_eq!(format_timestamp_at(now + 30 * SECS_PER_DAY, now), "Today");
    }

    #[test]
    fn windows_start_uses_empty_title_and_a_separate_path_arg() {
        let path = Path::new(r"C:\Program Files\app.exe");
        let args = FerrisExplorerApp::windows_start_args(path);
        assert_eq!(args[0], "/C");
        assert_eq!(args[1], "start");
        assert_eq!(args[2], "");
        assert_eq!(args[3], path);
    }

    #[test]
    fn format_size_uses_binary_units_matching_the_search_filters() {
        assert_eq!(FerrisExplorerApp::format_size(0), "0 B");
        assert_eq!(FerrisExplorerApp::format_size(999), "999.0 B");
        assert_eq!(FerrisExplorerApp::format_size(1024), "1.0 KB");
        assert_eq!(FerrisExplorerApp::format_size(1024 * 1024), "1.0 MB");
        assert_eq!(FerrisExplorerApp::format_size(1024_u64.pow(4)), "1.0 TB");
        // Stops at the largest unit rather than running off the end of UNITS.
        assert_eq!(FerrisExplorerApp::format_size(u64::MAX), "16777216.0 TB");
    }
}
