use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::analyzer::{StorageAnalyzer, TreemapNode};
use crate::core::{FileProvider, LocalFileProvider, VNode};
use crate::db::DbManager;
use crate::search::{filter_and_rank, ParsedQuery, QueryCompiler};
use crate::tab::{DirectorySizeState, SortColumn, SortDirection, Tab, ViewportMessage};

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

/// Atomic counter for generating unique viewport IDs for detached tabs.
static VIEWPORT_COUNTER: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// Maximum number of search-history entries to persist.
const MAX_SEARCH_HISTORY: usize = 30;

/// Row height used throughout the file list.
const ROW_HEIGHT: f32 = 24.0;

// ---------------------------------------------------------------------------
// Colour palette — neutral, OS-native feel
// ---------------------------------------------------------------------------


const COLOUR_SELECTED_ROW: egui::Color32 = egui::Color32::from_rgb(9, 71, 119);
const COLOUR_HOVER_ROW: egui::Color32 = egui::Color32::from_rgb(50, 53, 55);
const COLOUR_OVERLAY_BG: egui::Color32 = egui::Color32::from_rgb(37, 37, 38);
const COLOUR_OVERLAY_BORDER: egui::Color32 = egui::Color32::from_rgb(60, 60, 60);
const COLOUR_ACCENT: egui::Color32 = egui::Color32::from_rgb(56, 132, 206);

// ---------------------------------------------------------------------------
// App state
// ---------------------------------------------------------------------------

pub struct FerrisExplorerApp {
    // Tabs
    tabs: Vec<Tab>,
    active_tab_idx: usize,
    detached_tabs: Vec<(egui::ViewportId, Tab)>,

    // Inter-thread channels
    tx: std::sync::mpsc::Sender<ViewportMessage>,
    rx: std::sync::mpsc::Receiver<ViewportMessage>,
    search_tx: std::sync::mpsc::Sender<(String, Vec<VNode>)>,
    search_rx: std::sync::mpsc::Receiver<(String, Vec<VNode>)>,

    // Disk indexer
    indexing_status: String,
    indexing_in_progress: bool,
    indexing_cancel_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    progress_rx: Option<std::sync::mpsc::Receiver<usize>>,
    done_rx: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,

    // Space hogger tool
    show_space_hoggers: bool,
    space_hoggers_results: Vec<(PathBuf, u64)>,
    space_hoggers_in_progress: bool,
    space_hoggers_error: Option<String>,
    space_hogger_rx: Option<std::sync::mpsc::Receiver<Result<Vec<(PathBuf, u64)>, String>>>,

    // Async directory size calculations
    dir_sizes: HashMap<PathBuf, DirectorySizeState>,
    dir_size_tx: std::sync::mpsc::Sender<(PathBuf, Result<u64, String>)>,
    dir_size_rx: std::sync::mpsc::Receiver<(PathBuf, Result<u64, String>)>,

    // Folder scanner (analyzer)
    analyzer_rx: Option<std::sync::mpsc::Receiver<TreemapNode>>,

    // One-time setup flag
    visuals_initialized: bool,

    // Saved searches (persisted to disk)
    saved_searches: Vec<String>,

    // Search history (last N queries, persisted)
    search_history: Vec<String>,
    show_history: bool,

    // Confirmation modal for delete (paths, are_dirs pairs, optional parent)
    confirm_delete: Option<Vec<(PathBuf, bool)>>,

    // Global search overlay (Ctrl+P / Cmd+P)
    show_overlay: bool,
    overlay_query: String,
    overlay_results: Vec<VNode>,
    overlay_selected_idx: usize,
}

// ---------------------------------------------------------------------------
// Helpers (associated but not ui-specific)
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    // ── Formatting ──────────────────────────────────────────────────────

    /// Human-readable file size.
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

    /// Relative-time or date string for a unix timestamp.
    fn format_timestamp(secs: u64) -> String {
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
                // Approximate calendar date from epoch seconds.
                let total_days = secs / 86400;
                let year = 1970 + (total_days as f64 / 365.25) as u64;
                let month = ((total_days as f64 / 30.4375) % 12.0 + 1.0) as u64;
                let day = (total_days as f64 % 30.4375 + 1.0) as u64;
                format!("{:02}/{:02}/{:04}", month, day, year)
            }
        }
    }

    // ── File type classification ────────────────────────────────────────

    /// Short human-readable kind string for a file node.
    fn kind_label(node: &VNode) -> &'static str {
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

    // ── OS integration ──────────────────────────────────────────────────

    fn launch_file(path: &Path) {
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

    /// Platform-appropriate label for revealing a file in the system explorer.
    fn reveal_label() -> &'static str {
        if cfg!(target_os = "windows") {
            "Show in Explorer"
        } else if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in File Manager"
        }
    }

    // ── Persisted search data ───────────────────────────────────────────

    fn saved_searches_path() -> PathBuf {
        crate::sys::get_home_dir().join(".ferris_explorer_saved_searches.json")
    }

    fn search_history_path() -> PathBuf {
        crate::sys::get_home_dir().join(".ferris_explorer_search_history.json")
    }

    fn load_saved_searches() -> Vec<String> {
        std::fs::read_to_string(Self::saved_searches_path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    fn persist_saved_searches(searches: &[String]) {
        if let Ok(json) = serde_json::to_string(searches) {
            if let Err(e) = std::fs::write(Self::saved_searches_path(), &json) {
                eprintln!("Failed to save searches: {e}");
            }
        }
    }

    fn load_search_history() -> Vec<String> {
        std::fs::read_to_string(Self::search_history_path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    fn persist_search_history(history: &[String]) {
        if let Ok(json) = serde_json::to_string(history) {
            if let Err(e) = std::fs::write(Self::search_history_path(), &json) {
                eprintln!("Failed to save search history: {e}");
            }
        }
    }

    fn push_search_history(history: &mut Vec<String>, query: String) {
        if query.is_empty() {
            return;
        }
        // Move to front if already present; otherwise insert.
        if let Some(pos) = history.iter().position(|h| *h == query) {
            history.remove(pos);
        }
        history.insert(0, query);
        history.truncate(MAX_SEARCH_HISTORY);
        Self::persist_search_history(history);
    }

    // ── Index status ────────────────────────────────────────────────────

    fn db_path() -> PathBuf {
        crate::sys::get_home_dir().join(".ferris_explorer_index.db")
    }

    fn compute_indexing_status() -> String {
        let db = Self::db_path();
        if db.exists() {
            if let Ok(meta) = std::fs::metadata(&db) {
                format!("Index ready ({} KB)", meta.len() / 1024)
            } else {
                "Index ready".to_string()
            }
        } else {
            "Not indexed".to_string()
        }
    }

    // ── Sorting ─────────────────────────────────────────────────────────

    fn sort_items(
        tab: &Tab,
        items: &mut [VNode],
        dir_sizes: &HashMap<PathBuf, DirectorySizeState>,
    ) {
        let resolve_size = |node: &VNode| -> u64 {
            if node.is_dir {
                match dir_sizes.get(&node.path) {
                    Some(DirectorySizeState::Done(s)) => *s,
                    _ => node.size,
                }
            } else {
                node.size
            }
        };

        match tab.sort_column {
            SortColumn::Name => {
                items.sort_by(|a, b| {
                    let cmp = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
            }
            SortColumn::Size => {
                items.sort_by(|a, b| {
                    let cmp = resolve_size(a).cmp(&resolve_size(b));
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
            }
            SortColumn::Modified => {
                items.sort_by(|a, b| {
                    let cmp = a.modified_at.cmp(&b.modified_at);
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
            }
        }
    }




    // ── Directory-size background worker launcher ───────────────────────

    fn request_dir_size(&mut self, path: PathBuf) {
        self.dir_sizes
            .insert(path.clone(), DirectorySizeState::Calculating);
        let tx = self.dir_size_tx.clone();
        std::thread::spawn(move || {
            let mut total: u64 = 0;
            let mut stack = vec![path.clone()];
            while let Some(dir) = stack.pop() {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        if let Ok(meta) = entry.metadata() {
                            if meta.is_dir() {
                                stack.push(entry.path());
                            } else {
                                total += meta.len();
                            }
                        }
                    }
                }
            }
            let _ = tx.send((path, Ok(total)));
        });
    }
}

// ---------------------------------------------------------------------------
// Constructor
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    pub fn new() -> Self {
        let current_dir =
            std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        let provider = LocalFileProvider;
        let mut first_tab = Tab::new(current_dir);
        first_tab.refresh(&provider);

        let (tx, rx) = std::sync::mpsc::channel();
        let (search_tx, search_rx) = std::sync::mpsc::channel();
        let (dir_size_tx, dir_size_rx) = std::sync::mpsc::channel();

        let indexing_status = Self::compute_indexing_status();

        Self {
            tabs: vec![first_tab],
            active_tab_idx: 0,
            detached_tabs: Vec::new(),

            tx,
            rx,
            search_tx,
            search_rx,

            indexing_status,
            indexing_in_progress: false,
            indexing_cancel_flag: None,
            progress_rx: None,
            done_rx: None,

            show_space_hoggers: false,
            space_hoggers_results: Vec::new(),
            space_hoggers_in_progress: false,
            space_hoggers_error: None,
            space_hogger_rx: None,

            dir_sizes: HashMap::new(),
            dir_size_tx,
            dir_size_rx,

            analyzer_rx: None,
            visuals_initialized: false,

            saved_searches: Self::load_saved_searches(),
            search_history: Self::load_search_history(),
            show_history: false,

            confirm_delete: None,
            show_overlay: false,
            overlay_query: String::new(),
            overlay_results: Vec::new(),
            overlay_selected_idx: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Main update loop
// ---------------------------------------------------------------------------

impl eframe::App for FerrisExplorerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // ── Process background messages ─────────────────────────────────
        self.process_background_messages();

        // ── One-time visual setup ───────────────────────────────────────
        if !self.visuals_initialized {
            let mut visuals = egui::Visuals::dark();
            visuals.widgets.hovered.bg_stroke =
                egui::Stroke::new(1.0, COLOUR_ACCENT);
            visuals.widgets.active.bg_stroke =
                egui::Stroke::new(1.5, COLOUR_ACCENT);
            ctx.set_visuals(visuals);
            self.visuals_initialized = true;
        }

        let provider = &LocalFileProvider;

        // ── Delete confirmation modal ───────────────────────────────────
        self.show_delete_confirmation(ctx);

        // ── Global keyboard shortcuts ───────────────────────────────────
        self.handle_keyboard_shortcuts(ctx, provider);

        // ── Panels ──────────────────────────────────────────────────────
        let mut triggered_search = false;

        // Tab bar (top)
        self.show_tab_bar(ctx, provider);

        // Navigation bar: breadcrumb + search (top, below tabs)
        self.show_navigation_bar(ctx, provider, &mut triggered_search);

        // Execute search if triggered
        if triggered_search {
            self.execute_search();
        }

        // Status bar (bottom)
        self.show_status_bar(ctx);

        // Sidebar (left)
        self.show_sidebar(ctx, provider);

        // Details panel (right)
        self.show_details_panel(ctx);

        // Central file list
        self.show_file_list(ctx, provider);

        // Detached tab viewports
        self.show_detached_viewports(ctx);

        // Space hoggers window
        self.show_space_hoggers_window(ctx);

        // Global search overlay
        self.show_global_search_overlay(ctx);
    }
}

// ---------------------------------------------------------------------------
// Background message processing
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn process_background_messages(&mut self) {
        // Viewport messages (tab merge/update/close)
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                ViewportMessage::Remerge(mut tab) => {
                    tab.refresh(&LocalFileProvider);
                    self.tabs.push(tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }
                ViewportMessage::UpdateTab(vp_id, updated_tab) => {
                    if let Some(pos) =
                        self.detached_tabs.iter().position(|(id, _)| *id == vp_id)
                    {
                        self.detached_tabs[pos].1 = updated_tab;
                    }
                }
                ViewportMessage::Close(vp_id) => {
                    self.detached_tabs.retain(|(id, _)| *id != vp_id);
                }
            }
        }

        // Progressive search results
        while let Ok((query_id, results)) = self.search_rx.try_recv() {
            let tab = &mut self.tabs[self.active_tab_idx];
            if tab.search_query == query_id {
                tab.search_results = results;
            }
        }

        // Space hogger completion
        if let Some(rx) = &self.space_hogger_rx {
            if let Ok(res) = rx.try_recv() {
                self.space_hoggers_in_progress = false;
                self.space_hogger_rx = None;
                match res {
                    Ok(results) => self.space_hoggers_results = results,
                    Err(err) => self.space_hoggers_error = Some(err),
                }
            }
        }

        // Folder scanner completion
        if let Some(rx) = &self.analyzer_rx {
            if let Ok(res) = rx.try_recv() {
                self.analyzer_rx = None;
                let tab = &mut self.tabs[self.active_tab_idx];
                tab.analyzer_result = Some(res);
                tab.analyzing = false;
            }
        }

        // Directory size results
        while let Ok((path, res)) = self.dir_size_rx.try_recv() {
            match res {
                Ok(size) => {
                    self.dir_sizes
                        .insert(path.clone(), DirectorySizeState::Done(size));
                    // Update cached sizes across all tabs.
                    for tab in &mut self.tabs {
                        Self::update_node_size(&mut tab.items, &path, size);
                        Self::update_node_size(&mut tab.search_results, &path, size);
                    }
                    for (_, tab) in &mut self.detached_tabs {
                        Self::update_node_size(&mut tab.items, &path, size);
                    }
                }
                Err(_) => {
                    self.dir_sizes.insert(path, DirectorySizeState::Failed);
                }
            }
        }

        // Indexer progress
        if let Some(rx) = &self.progress_rx {
            while let Ok(count) = rx.try_recv() {
                self.indexing_status = format!("Indexing: {} files...", count);
            }
        }

        // Indexer completion
        if let Some(rx) = &self.done_rx {
            if let Ok(res) = rx.try_recv() {
                self.indexing_in_progress = false;
                self.progress_rx = None;
                self.done_rx = None;
                self.indexing_cancel_flag = None;
                match res {
                    Ok(count) => {
                        let db = Self::db_path();
                        let size_str = std::fs::metadata(&db)
                            .map(|m| format!("{} KB", m.len() / 1024))
                            .unwrap_or_default();
                        self.indexing_status =
                            format!("Index ready ({} files, {})", count, size_str);
                    }
                    Err(err) => {
                        self.indexing_status = format!("Index failed: {}", err);
                    }
                }
            }
        }
    }

    /// Update the `size` field of all directory nodes matching `path`.
    fn update_node_size(nodes: &mut [VNode], path: &PathBuf, size: u64) {
        for node in nodes.iter_mut() {
            if node.is_dir && node.path == *path {
                node.size = size;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Keyboard shortcuts
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn handle_keyboard_shortcuts(
        &mut self,
        ctx: &egui::Context,
        provider: &LocalFileProvider,
    ) {
        // Cmd/Ctrl+P — toggle global search overlay
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::P)) {
            self.show_overlay = !self.show_overlay;
            if self.show_overlay {
                self.overlay_query.clear();
                self.overlay_results.clear();
                self.overlay_selected_idx = 0;
            }
        }

        // Escape — close overlay
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            if self.show_overlay {
                self.show_overlay = false;
            }
        }

        // Cmd/Ctrl+F — focus search bar
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("search_input")));
        }

        // Cmd/Ctrl+W — close tab
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::W)) {
            if self.tabs.len() > 1 {
                self.tabs.remove(self.active_tab_idx);
                if self.active_tab_idx >= self.tabs.len() {
                    self.active_tab_idx = self.tabs.len() - 1;
                }
            }
        }

        // Alt+Up — go to parent directory
        if ctx
            .input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp))
        {
            let tab = &mut self.tabs[self.active_tab_idx];
            if let Some(parent) = tab.current_dir.parent() {
                tab.navigate_to(parent.to_path_buf(), provider);
            }
        }

        // Delete — delete selected items
        if ctx
            .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete))
        {
            let tab = &self.tabs[self.active_tab_idx];
            if !tab.selected_nodes.is_empty() {
                let targets: Vec<(PathBuf, bool)> = tab
                    .selected_nodes
                    .iter()
                    .map(|n| (n.path.clone(), n.is_dir))
                    .collect();
                self.confirm_delete = Some(targets);
            }
        }

        // Ctrl+A — select all
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::A)) {
            let tab = &mut self.tabs[self.active_tab_idx];
            tab.selected_nodes = tab.items.clone();
        }
    }
}

// ---------------------------------------------------------------------------
// Delete confirmation
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_delete_confirmation(&mut self, ctx: &egui::Context) {
        if let Some(ref targets) = self.confirm_delete.clone() {
            let mut open = true;
            let count = targets.len();
            let title = if count == 1 {
                if targets[0].1 { "Delete Folder" } else { "Delete File" }
            } else {
                "Delete Multiple Items"
            };

            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if count == 1 {
                        ui.label("Are you sure you want to permanently delete:");
                        ui.label(
                            egui::RichText::new(targets[0].0.to_string_lossy().to_string())
                                .strong(),
                        );
                        if targets[0].1 {
                            ui.label(
                                "This will delete all files and subfolders. This cannot be undone.",
                            );
                        } else {
                            ui.label("This cannot be undone.");
                        }
                    } else {
                        ui.label(format!("Are you sure you want to permanently delete {} items?", count));
                        egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                            for (path, _) in targets.iter() {
                                ui.label(
                                    egui::RichText::new(path.to_string_lossy().to_string())
                                        .strong()
                                        .small(),
                                );
                            }
                        });
                        ui.label("This cannot be undone.");
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let delete_label = if count == 1 { "Delete".to_string() } else { format!("Delete {} items", count) };
                        if ui.button(delete_label).clicked() {
                            let db = Self::db_path();
                            for (path, is_dir) in targets.iter() {
                                if let Err(e) = futures::executor::block_on(
                                    LocalFileProvider.remove(path, *is_dir),
                                ) {
                                    eprintln!("Failed to delete '{}': {e}", path.display());
                                }
                                if db.exists() {
                                    if let Err(e) = DbManager::delete_from_index(&db, path) {
                                        eprintln!("Failed to remove from index: {e}");
                                    }
                                }
                            }
                            let tab = &mut self.tabs[self.active_tab_idx];
                            tab.selected_nodes.clear();
                            tab.last_selected_path = None;
                            tab.refresh(&LocalFileProvider);
                            self.confirm_delete = None;
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_delete = None;
                        }
                    });
                });

            if !open {
                self.confirm_delete = None;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Tab bar
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_tab_bar(&mut self, ctx: &egui::Context, provider: &LocalFileProvider) {
        egui::TopBottomPanel::top("tab_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let mut tab_to_close: Option<usize> = None;
                let mut tab_to_detach: Option<usize> = None;

                for (idx, tab) in self.tabs.iter().enumerate() {
                    let name = tab
                        .current_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_string());

                    let is_active = idx == self.active_tab_idx;

                    ui.horizontal(|ui| {
                        if ui
                            .selectable_label(is_active, format!(" {} ", name))
                            .clicked()
                        {
                            self.active_tab_idx = idx;
                        }
                        if ui
                            .small_button("^")
                            .on_hover_text("Detach tab")
                            .clicked()
                        {
                            tab_to_detach = Some(idx);
                        }
                        if self.tabs.len() > 1
                            && ui.small_button("x").on_hover_text("Close tab").clicked()
                        {
                            tab_to_close = Some(idx);
                        }
                    });
                    ui.add_space(4.0);
                }

                // New tab button
                if ui.button("+").on_hover_text("New Tab").clicked() {
                    let home = crate::sys::get_home_dir();
                    let mut new_tab = Tab::new(home);
                    new_tab.refresh(provider);
                    self.tabs.push(new_tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }

                // Apply deferred close/detach
                if let Some(idx) = tab_to_close {
                    self.tabs.remove(idx);
                    if self.active_tab_idx >= self.tabs.len() {
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                }

                if let Some(idx) = tab_to_detach {
                    let tab = self.tabs.remove(idx);
                    let counter = VIEWPORT_COUNTER
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let viewport_id = egui::ViewportId::from_hash_of(&format!(
                        "detached_tab_{}",
                        counter
                    ));
                    self.detached_tabs.push((viewport_id, tab));

                    // Ensure at least one tab remains
                    if self.tabs.is_empty() {
                        let home = crate::sys::get_home_dir();
                        let mut new_tab = Tab::new(home);
                        new_tab.refresh(provider);
                        self.tabs.push(new_tab);
                    }
                    if self.active_tab_idx >= self.tabs.len() {
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                }
            });
        });
    }
}

// ---------------------------------------------------------------------------
// Navigation bar (breadcrumb + search)
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_navigation_bar(
        &mut self,
        ctx: &egui::Context,
        provider: &LocalFileProvider,
        triggered_search: &mut bool,
    ) {
        egui::TopBottomPanel::top("navigation_bar").show(ctx, |ui| {
            let tab = &mut self.tabs[self.active_tab_idx];

            // Row 1: breadcrumb + search
            ui.horizontal(|ui| {
                ui.style_mut().spacing.item_spacing.x = 4.0;

                // Back button
                if ui
                    .add_enabled(
                        tab.current_dir.parent().is_some(),
                        egui::Button::new("<").small(),
                    )
                    .on_hover_text("Go up one level")
                    .clicked()
                {
                    if let Some(parent) = tab.current_dir.parent() {
                        tab.navigate_to(parent.to_path_buf(), provider);
                    }
                }

                // Breadcrumb
                let mut build_path = PathBuf::new();
                let components: Vec<_> = tab.current_dir.components().collect();

                for (idx, comp) in components.iter().enumerate() {
                    let segment = match comp {
                        std::path::Component::RootDir => "/",
                        c => c.as_os_str().to_str().unwrap_or(""),
                    };
                    if segment.is_empty() {
                        continue;
                    }
                    if idx > 0 {
                        ui.label(">");
                    }
                    build_path.push(comp);
                    let target = build_path.clone();

                    if ui.selectable_label(false, segment).clicked() {
                        tab.navigate_to(target, provider);
                        break;
                    }
                }

                // Search bar — right aligned
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        let search_resp = ui.add_sized(
                            [ui.available_width().max(180.0), 22.0],
                            egui::TextEdit::singleline(&mut tab.search_query)
                                .hint_text("Search  (type:pdf  size:>1mb  modified:<7d)")
                                .id(egui::Id::new("search_input")),
                        );

                        if search_resp.changed()
                            || (search_resp.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                        {
                            Self::push_search_history(
                                &mut self.search_history,
                                tab.search_query.clone(),
                            );
                            *triggered_search = true;
                        }

                        // History popup
                        if search_resp.gained_focus() || search_resp.changed() {
                            self.show_history = !tab.search_query.is_empty();
                        }
                        if self.show_history && !self.search_history.is_empty() {
                            let query_lower = tab.search_query.to_lowercase();
                            let matches: Vec<&String> = self
                                .search_history
                                .iter()
                                .filter(|h| h.to_lowercase().contains(&query_lower))
                                .take(8)
                                .collect();
                            if !matches.is_empty() {
                                let popup_id =
                                    egui::Id::new("search_history_popup");
                                egui::popup::popup_below_widget(
                                    ui,
                                    popup_id,
                                    &search_resp,
                                    egui::PopupCloseBehavior::CloseOnClickOutside,
                                    |ui| {
                                        ui.set_min_width(search_resp.rect.width());
                                        for hist in matches {
                                            if ui
                                                .selectable_label(false, hist.as_str())
                                                .clicked()
                                            {
                                                tab.search_query = hist.clone();
                                                *triggered_search = true;
                                                self.show_history = false;
                                                ui.close_menu();
                                            }
                                        }
                                    },
                                );
                            }
                        }
                    },
                );
            });

            // Row 2: active filter chips
            if !tab.search_query.is_empty() {
                let parsed = ParsedQuery::parse(&tab.search_query);
                let has_filters = parsed.ext.is_some()
                    || parsed.min_size.is_some()
                    || parsed.max_size.is_some()
                    || parsed.max_age_secs.is_some()
                    || parsed.min_age_secs.is_some();

                if has_filters {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.style_mut().spacing.item_spacing.x = 4.0;
                        ui.label("Filters:");
                        let mut query = tab.search_query.clone();

                        if let Some(ref ext) = parsed.ext {
                            if ui
                                .selectable_label(false, format!("{} [x]", ext))
                                .clicked()
                            {
                                query = query
                                    .replace(&format!("type:{}", ext), "")
                                    .trim()
                                    .to_string();
                            }
                        }
                        if let Some(min) = parsed.min_size {
                            let label =
                                format!(">{} [x]", Self::format_size(min));
                            if ui.selectable_label(false, &label).clicked() {
                                query = query
                                    .split_whitespace()
                                    .filter(|t| !t.starts_with("size:>"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(max) = parsed.max_size {
                            let label =
                                format!("<{} [x]", Self::format_size(max));
                            if ui.selectable_label(false, &label).clicked() {
                                query = query
                                    .split_whitespace()
                                    .filter(|t| !t.starts_with("size:<"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(max_age) = parsed.max_age_secs {
                            let days = max_age / 86400;
                            let label = format!("<{}d [x]", days);
                            if ui.selectable_label(false, &label).clicked() {
                                query = query
                                    .split_whitespace()
                                    .filter(|t| !t.starts_with("modified:<"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(min_age) = parsed.min_age_secs {
                            let days = min_age / 86400;
                            let label = format!(">{}d [x]", days);
                            if ui.selectable_label(false, &label).clicked() {
                                query = query
                                    .split_whitespace()
                                    .filter(|t| !t.starts_with("modified:>"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }

                        if query != tab.search_query {
                            tab.search_query = query;
                            *triggered_search = true;
                        }
                    });
                }
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Search execution
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn execute_search(&mut self) {
        let tab = &mut self.tabs[self.active_tab_idx];
        tab.cancel_search();

        if tab.search_query.is_empty() {
            return;
        }

        let db = Self::db_path();
        let parsed = ParsedQuery::parse(&tab.search_query);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if db.exists() {
            // Use the indexed database for fast search.
            if let Ok(res) = DbManager::query_disk_index(&db, &parsed) {
                tab.search_results = filter_and_rank(res, &parsed, now);
            }
        } else {
            // Fall back to live filesystem crawl.
            let cancel =
                std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            tab.search_cancel = Some(cancel.clone());
            let root = tab.current_dir.clone();
            let tx = self.search_tx.clone();
            let query_id = tab.search_query.clone();
            std::thread::spawn(move || {
                crate::search::walk_dir_search(root, parsed, cancel, tx, query_id);
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Status bar
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_status_bar(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            let tab = &self.tabs[self.active_tab_idx];
            ui.horizontal(|ui| {
                ui.label(format!("{} items", tab.items.len()));
                ui.separator();
                let sel_count = tab.selected_nodes.len();
                if sel_count > 0 {
                    let sel_size: u64 =
                        tab.selected_nodes.iter().map(|n| n.size).sum();
                    if sel_count == 1 {
                        ui.label("1 selected");
                    } else {
                        ui.label(format!("{} selected", sel_count));
                    }
                    if sel_size > 0 {
                        ui.label(format!("({})", Self::format_size(sel_size)));
                    }
                    ui.separator();
                }
                let total_size: u64 = tab.items.iter().map(|n| n.size).sum();
                if total_size > 0 {
                    ui.label(Self::format_size(total_size));
                    ui.separator();
                }
                ui.with_layout(
                    egui::Layout::right_to_left(egui::Align::Center),
                    |ui| {
                        ui.label("Click to select  ·  Ctrl+Click to multi-select  ·  Shift+Click for range");
                        ui.separator();
                        ui.label(&self.indexing_status);
                    },
                );
            });
        });
    }
}

// ---------------------------------------------------------------------------
// Sidebar (Favourites, Drives, Index, Tools, Saved Searches)
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_sidebar(&mut self, ctx: &egui::Context, provider: &LocalFileProvider) {
        // Collect sidebar actions to apply after the panel is drawn,
        // avoiding holding &mut tab across closures that also borrow self.
        let mut navigate_to: Option<PathBuf> = None;
        let mut set_search_query: Option<String> = None;
        let mut do_start_indexing = false;
        let mut do_cancel_indexing = false;
        let mut do_start_space_hogger = false;
        let mut do_save_current_search = false;
        let mut saved_search_to_remove: Option<usize> = None;

        let active_idx = self.active_tab_idx;
        let current_search_query = self.tabs[active_idx].search_query.clone();

        egui::SidePanel::left("sidebar")
            .resizable(true)
            .default_width(160.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    // Favourites
                    ui.heading("Favourites");
                    ui.separator();
                    ui.add_space(4.0);

                    let home = crate::sys::get_home_dir();

                    let favourites: Vec<(&str, PathBuf)> = vec![
                        ("Home", home.clone()),
                        ("Documents", home.join("Documents")),
                        ("Downloads", home.join("Downloads")),
                        ("Desktop", home.join("Desktop")),
                    ];

                    for (label, path) in favourites {
                        if ui.selectable_label(false, label).clicked() {
                            navigate_to = Some(path);
                        }
                    }

                    // Drives
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Volumes")
                        .default_open(true)
                        .show(ui, |ui| {
                            for drive in crate::sys::get_drives() {
                                let name = drive.to_string_lossy().into_owned();
                                if ui.selectable_label(false, &name).clicked() {
                                    navigate_to = Some(drive);
                                }
                            }
                        });

                    // Index
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Index")
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(&self.indexing_status)
                                    .weak()
                                    .small(),
                            );
                            ui.add_space(4.0);

                            if self.indexing_in_progress {
                                if ui.button("Cancel Indexing").clicked() {
                                    do_cancel_indexing = true;
                                }
                            } else if ui.button("Rebuild Index").clicked() {
                                do_start_indexing = true;
                            }
                        });

                    // Tools
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Tools")
                        .default_open(false)
                        .show(ui, |ui| {
                            if ui.button("Space Usage Finder").clicked() {
                                do_start_space_hogger = true;
                            }
                        });

                    // Saved Searches
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Saved Searches")
                        .default_open(false)
                        .show(ui, |ui| {
                            if ui
                                .button("Save Current Search")
                                .on_hover_text(
                                    "Save the current search query for quick access",
                                )
                                .clicked()
                            {
                                do_save_current_search = true;
                            }

                            for (idx, saved) in
                                self.saved_searches.iter().enumerate()
                            {
                                ui.horizontal(|ui| {
                                    if ui
                                        .selectable_label(false, saved.as_str())
                                        .clicked()
                                    {
                                        set_search_query = Some(saved.clone());
                                    }
                                    if ui
                                        .small_button("x")
                                        .on_hover_text("Remove")
                                        .clicked()
                                    {
                                        saved_search_to_remove = Some(idx);
                                    }
                                });
                            }
                            if self.saved_searches.is_empty() {
                                ui.label(
                                    egui::RichText::new("No saved searches.")
                                        .weak(),
                                );
                            }
                        });
                });
            });

        // Apply deferred actions
        if let Some(path) = navigate_to {
            self.tabs[active_idx].navigate_to(path, provider);
        }
        if let Some(query) = set_search_query {
            self.tabs[active_idx].search_query = query;
        }
        if do_cancel_indexing {
            if let Some(cancel) = &self.indexing_cancel_flag {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        }
        if do_start_indexing {
            self.start_indexing();
        }
        if do_start_space_hogger {
            self.start_space_hogger_scan();
        }
        if do_save_current_search {
            let query = current_search_query;
            if !query.is_empty() && !self.saved_searches.contains(&query) {
                self.saved_searches.push(query);
                Self::persist_saved_searches(&self.saved_searches);
            }
        }
        if let Some(idx) = saved_search_to_remove {
            self.saved_searches.remove(idx);
            Self::persist_saved_searches(&self.saved_searches);
        }
    }

    fn start_indexing(&mut self) {
        self.indexing_in_progress = true;
        self.indexing_status = "Starting indexer...".to_string();

        let cancel =
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.indexing_cancel_flag = Some(cancel.clone());

        let (p_tx, p_rx) = std::sync::mpsc::channel();
        let (d_tx, d_rx) = std::sync::mpsc::channel();
        self.progress_rx = Some(p_rx);
        self.done_rx = Some(d_rx);

        let roots = crate::sys::get_drives();
        let db = Self::db_path();

        std::thread::spawn(move || {
            if db.exists() {
                if let Err(e) = std::fs::remove_file(&db) {
                    eprintln!("Failed to remove old index: {e}");
                }
            }
            let res = DbManager::index_multiple_to_sqlite(&db, &roots, cancel, p_tx)
                .map_err(|e| e.to_string());
            let _ = d_tx.send(res);
        });
    }

    fn start_space_hogger_scan(&mut self) {
        self.show_space_hoggers = true;
        self.space_hoggers_in_progress = true;
        self.space_hoggers_error = None;
        self.space_hoggers_results.clear();

        let (tx, rx) = std::sync::mpsc::channel();
        self.space_hogger_rx = Some(rx);

        std::thread::spawn(move || {
            let db = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
            if !db.exists() {
                let _ = tx.send(Err(
                    "No index found. Please build the index first.".to_string(),
                ));
            } else {
                let res = DbManager::query_space_hoggers_from_sqlite(&db)
                    .map_err(|e| e.to_string());
                let _ = tx.send(res);
            }
        });
    }
}

// ---------------------------------------------------------------------------
// Details / preview panel (right side)
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_details_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("details_panel")
            .resizable(true)
            .default_width(220.0)
            .show(ctx, |ui| {
                let tab = &mut self.tabs[self.active_tab_idx];

                ui.heading("Details");
                ui.separator();
                ui.add_space(4.0);

                // Current directory info
                let dir_name = tab
                    .current_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "/".to_string());
                ui.label(format!("Location: {}", dir_name));
                ui.label(
                    egui::RichText::new(tab.current_dir.to_string_lossy().to_string())
                        .weak()
                        .small(),
                );
                ui.label(format!("{} items", tab.items.len()));

                if ui.button(Self::reveal_label()).clicked() {
                    let _ = crate::sys::reveal_in_finder(&tab.current_dir);
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                // Selected item details
                let sel_count = tab.selected_nodes.len();
                if sel_count == 0 {
                    ui.label(
                        egui::RichText::new(
                            "Select a file or folder to view details.",
                        )
                        .weak(),
                    );
                } else if sel_count > 1 {
                    // Multi-selection summary
                    ui.label(
                        egui::RichText::new(format!("{} items selected", sel_count)).strong(),
                    );
                    let total_size: u64 = tab.selected_nodes.iter().map(|n| n.size).sum();
                    ui.label(format!("Total size: {}", Self::format_size(total_size)));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Selected items:").weak().small());
                    egui::ScrollArea::vertical().max_height(120.0).show(ui, |ui| {
                        for node in &tab.selected_nodes {
                            ui.label(
                                egui::RichText::new(format!(
                                    "  {} {}",
                                    if node.is_dir { "📁" } else { "📄" },
                                    node.name
                                ))
                                .small(),
                            );
                        }
                    });
                    ui.add_space(4.0);
                    let sel_paths: Vec<(PathBuf, bool)> = tab
                        .selected_nodes
                        .iter()
                        .map(|n| (n.path.clone(), n.is_dir))
                        .collect();
                    if ui
                        .button(format!("Delete {} items", sel_count))
                        .on_hover_text("Permanently delete selected items")
                        .clicked()
                    {
                        self.confirm_delete = Some(sel_paths);
                    }
                } else if let Some(node) = tab.selected_nodes.first().cloned() {
                    ui.label(
                        egui::RichText::new(&node.name).strong(),
                    );
                    ui.label(
                        egui::RichText::new(node.path.to_string_lossy().to_string())
                            .weak()
                            .small(),
                    );
                    ui.add_space(2.0);
                    ui.label(format!(
                        "Size: {}",
                        Self::format_size(node.size)
                    ));
                    ui.label(format!(
                        "Kind: {}",
                        Self::kind_label(&node)
                    ));
                    ui.label(format!(
                        "Modified: {}",
                        Self::format_timestamp(node.modified_at)
                    ));
                    ui.add_space(4.0);

                    // Quick actions
                    if ui.button(Self::reveal_label()).clicked() {
                        let _ = crate::sys::reveal_in_finder(&node.path);
                    }
                    if !node.is_dir {
                        if ui.button("Open").clicked() {
                            Self::launch_file(&node.path);
                        }
                    } else if ui.button("Scan Folder Size").clicked() {
                        tab.analyzing = true;
                        tab.analyzer_target = Some(node.path.clone());
                        tab.analyzer_result = None;
                        let path = node.path.clone();
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.analyzer_rx = Some(rx);
                        std::thread::spawn(move || {
                            let res =
                                StorageAnalyzer::scan_directory_parallel(&path);
                            let _ = tx.send(res);
                        });
                    }

                    // Auto file preview
                    if !node.is_dir {
                        Self::show_file_preview(ui, ctx, &node);
                    }
                }

                // Folder scan results
                ui.add_space(8.0);
                if tab.analyzing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Scanning...");
                    });
                } else if let Some(res) = &tab.analyzer_result {
                    ui.separator();
                    ui.label(egui::RichText::new("Scan Results").strong());
                    ui.label(format!("Target: {}", res.name));
                    ui.label(format!(
                        "Total: {}",
                        Self::format_size(res.size)
                    ));
                    if let Some(children) = &res.children {
                        ui.add_space(4.0);
                        ui.label("Largest items:");
                        let mut sorted = children.clone();
                        sorted.sort_by(|a, b| b.size.cmp(&a.size));
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for child in sorted.iter().take(5) {
                                ui.label(format!(
                                    "  {} ({})",
                                    child.name,
                                    Self::format_size(child.size)
                                ));
                            }
                        });
                    }
                }
            });
    }

    fn show_file_preview(
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        node: &VNode,
    ) {
        let ext = node
            .path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .unwrap_or_default();

        // Image preview
        if matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
        ) {
            if let Ok(img) = image::open(&node.path) {
                let (w, h) = (img.width(), img.height());
                let rgba = img.to_rgba8();
                let pixels = rgba.into_raw();
                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                    [w as usize, h as usize],
                    &pixels,
                );
                let max_w = ui.available_width().max(60.0).min(200.0);
                let scale =
                    (max_w / w as f32).min(200.0 / h as f32).min(1.0);
                let preview_size =
                    egui::Vec2::new(w as f32 * scale, h as f32 * scale);
                ui.add_space(8.0);
                ui.separator();
                ui.label(egui::RichText::new("Preview").strong());
                let texture = ctx.load_texture(
                    "preview_img",
                    color_img,
                    Default::default(),
                );
                ui.add(
                    egui::Image::from_texture(&texture)
                        .fit_to_exact_size(preview_size),
                );
                ui.label(format!("{} x {}", w, h));
            }
        }

        // Text preview
        let text_extensions = [
            "txt", "rs", "py", "js", "ts", "toml", "json", "md", "css",
            "html", "xml", "yaml", "yml", "sh", "bat", "ini", "cfg", "log",
            "csv",
        ];
        if text_extensions.contains(&ext.as_str()) {
            if let Ok(content) = std::fs::read_to_string(&node.path) {
                let lines: Vec<&str> = content.lines().take(30).collect();
                if !lines.is_empty() {
                    ui.add_space(8.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new("Preview (first 30 lines)")
                            .strong(),
                    );
                    egui::ScrollArea::vertical()
                        .max_height(150.0)
                        .show(ui, |ui| {
                            for line in &lines {
                                ui.label(
                                    egui::RichText::new(*line)
                                        .monospace()
                                        .size(11.0),
                                );
                            }
                            if content.lines().count() > 30 {
                                ui.label(
                                    egui::RichText::new("...").italics(),
                                );
                            }
                        });
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Central file list
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_file_list(
        &mut self,
        ctx: &egui::Context,
        provider: &LocalFileProvider,
    ) {
        // Extract data from tab before entering the closure to avoid borrow
        // conflicts between &mut self.tabs[idx] and &self.dir_sizes / &mut self.
        let active_idx = self.active_tab_idx;

        // Pre-read tab state we need.
        let is_searching = !self.tabs[active_idx].search_query.is_empty();
        let header_text = if is_searching {
            format!(
                "Search: '{}' -- {} results",
                self.tabs[active_idx].search_query,
                self.tabs[active_idx].search_results.len()
            )
        } else {
            self.tabs[active_idx]
                .current_dir
                .to_string_lossy()
                .to_string()
        };

        let display_items: Vec<VNode> = if is_searching {
            self.tabs[active_idx].search_results.clone()
        } else {
            let parsed =
                ParsedQuery::parse(&self.tabs[active_idx].search_query);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            filter_and_rank(self.tabs[active_idx].items.clone(), &parsed, now)
        };

        let sort_col = self.tabs[active_idx].sort_column.clone();
        let sort_dir = self.tabs[active_idx].sort_direction.clone();

        // Sort items
        let mut sorted_items = display_items;
        Self::sort_items(
            &self.tabs[active_idx],
            &mut sorted_items,
            &self.dir_sizes,
        );

        // Prepare dir-size lookup snapshot to avoid borrowing self inside the loop.
        let dir_size_snapshot: HashMap<PathBuf, DirectorySizeState> =
            self.dir_sizes.clone();

        // Snapshot of selection for row rendering (avoids borrow conflict).
        let selected_paths: std::collections::HashSet<PathBuf> = self.tabs[active_idx]
            .selected_nodes
            .iter()
            .map(|n| n.path.clone())
            .collect();
        let last_selected_path = self.tabs[active_idx].last_selected_path.clone();

        // Deferred actions to apply after panel rendering.
        // Each action carries the modifiers that were held when the click happened.
        enum SelectAction {
            Single(VNode),
            Toggle(VNode),
            Range(VNode),
        }
        let mut select_action: Option<SelectAction> = None;
        let mut navigate_to: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;
        let mut new_sort_col: Option<SortColumn> = None;

        let mut confirm_delete: Option<Vec<(PathBuf, bool)>> = None;
        let mut dir_size_requests: Vec<PathBuf> = Vec::new();

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label(&header_text);
            ui.separator();
            ui.add_space(2.0);

            if sorted_items.is_empty() {
                if is_searching {
                    ui.label(
                        egui::RichText::new("No matching files found.").weak(),
                    );
                } else {
                    ui.label(
                        egui::RichText::new("This folder is empty.").weak(),
                    );
                }
                return;
            }

            egui::ScrollArea::vertical().show(ui, |ui| {
                let total_width = ui.available_width().max(400.0);
                let available = ui.available_width();

                let raw_name = (total_width * 0.45).max(120.0);
                let raw_size = (total_width * 0.15).max(60.0);
                let raw_mod = (total_width * 0.22).max(80.0);
                let raw_kind = (total_width * 0.18).max(60.0);
                let raw_total = raw_name + raw_size + raw_mod + raw_kind;

                let (col_name, col_size, col_mod, col_kind) =
                    if raw_total > available {
                        let r = available / raw_total;
                        (raw_name * r, raw_size * r, raw_mod * r, raw_kind * r)
                    } else {
                        (raw_name, raw_size, raw_mod, raw_kind)
                    };

                // Column headers
                ui.horizontal(|ui| {
                    ui.set_height(ROW_HEIGHT);

                    if let Some(col) = Self::column_header(
                        ui, "Name", col_name, &sort_col, &sort_dir, SortColumn::Name,
                    ) {
                        new_sort_col = Some(col);
                    }
                    if let Some(col) = Self::column_header(
                        ui, "Size", col_size, &sort_col, &sort_dir, SortColumn::Size,
                    ) {
                        new_sort_col = Some(col);
                    }
                    if let Some(col) = Self::column_header(
                        ui, "Modified", col_mod, &sort_col, &sort_dir, SortColumn::Modified,
                    ) {
                        new_sort_col = Some(col);
                    }
                    ui.add_sized(
                        [col_kind, 20.0],
                        egui::Label::new(egui::RichText::new("Kind")),
                    );
                });

                // File rows
                for node in &sorted_items {
                    let is_selected = selected_paths.contains(&node.path);

                    ui.horizontal(|ui| {
                        ui.set_height(ROW_HEIGHT);

                        // Row background
                        let row_rect = egui::Rect::from_min_size(
                            ui.cursor().min,
                            egui::Vec2::new(
                                col_name + col_size + col_mod + col_kind,
                                ROW_HEIGHT,
                            ),
                        );
                        let is_hovered = ui.rect_contains_pointer(row_rect);
                        let row_bg = if is_selected {
                            COLOUR_SELECTED_ROW
                        } else if is_hovered {
                            COLOUR_HOVER_ROW
                        } else {
                            egui::Color32::TRANSPARENT
                        };
                        ui.painter().rect_filled(
                            row_rect,
                            egui::Rounding::same(2.0),
                            row_bg,
                        );

                        // Checkbox hint on hover or when any selection is active
                        let checkbox_size = 14.0_f32;
                        let checkbox_rect = egui::Rect::from_min_size(
                            egui::pos2(
                                row_rect.min.x + 3.0,
                                row_rect.center().y - checkbox_size / 2.0,
                            ),
                            egui::vec2(checkbox_size, checkbox_size),
                        );
                        if is_hovered || is_selected || !selected_paths.is_empty() {
                            let cb_border = if is_selected {
                                COLOUR_ACCENT
                            } else {
                                egui::Color32::from_gray(100)
                            };
                            let cb_fill = if is_selected {
                                COLOUR_ACCENT
                            } else {
                                egui::Color32::TRANSPARENT
                            };
                            ui.painter().rect(
                                checkbox_rect,
                                egui::Rounding::same(3.0),
                                cb_fill,
                                egui::Stroke::new(1.5, cb_border),
                            );
                            if is_selected {
                                // Checkmark
                                let c = checkbox_rect.center();
                                ui.painter().line_segment(
                                    [egui::pos2(c.x - 3.5, c.y), egui::pos2(c.x - 1.0, c.y + 2.5)],
                                    egui::Stroke::new(1.5, egui::Color32::WHITE),
                                );
                                ui.painter().line_segment(
                                    [egui::pos2(c.x - 1.0, c.y + 2.5), egui::pos2(c.x + 3.5, c.y - 2.5)],
                                    egui::Stroke::new(1.5, egui::Color32::WHITE),
                                );
                            }
                        }

                        // Name cell
                        let response = ui.add_sized(
                            [col_name, 22.0],
                            egui::SelectableLabel::new(is_selected, &node.name),
                        );
                        if response.clicked() {
                            let modifiers = ui.input(|i| i.modifiers);
                            if modifiers.ctrl || modifiers.mac_cmd {
                                select_action = Some(SelectAction::Toggle(node.clone()));
                            } else if modifiers.shift {
                                select_action = Some(SelectAction::Range(node.clone()));
                            } else {
                                select_action = Some(SelectAction::Single(node.clone()));
                            }
                        }
                        if response.double_clicked() {
                            if node.is_dir {
                                navigate_to = Some(node.path.clone());
                            } else {
                                launch_path = Some(node.path.clone());
                            }
                        }

                        // Context menu
                        let node_path = node.path.clone();
                        let node_is_dir = node.is_dir;
                        let node_is_also_selected = is_selected;
                        let selected_count_snapshot = selected_paths.len();
                        response.context_menu(|ui| {
                            if ui.button("Open").clicked() {
                                if node_is_dir {
                                    navigate_to = Some(node_path.clone());
                                } else {
                                    launch_path = Some(node_path.clone());
                                }
                                ui.close_menu();
                            }
                            if ui.button(Self::reveal_label()).clicked() {
                                let _ = crate::sys::reveal_in_finder(&node_path);
                                ui.close_menu();
                            }
                            if ui.button("Copy Path").clicked() {
                                ui.output_mut(|o| {
                                    o.copied_text =
                                        node_path.to_string_lossy().to_string();
                                });
                                ui.close_menu();
                            }
                            ui.separator();
                            // Delete acts on the whole selection if this row is part of it,
                            // otherwise just this single item.
                            let del_label = if node_is_also_selected && selected_count_snapshot > 1 {
                                format!("Delete {} selected items", selected_count_snapshot)
                            } else {
                                "Delete".to_string()
                            };
                            if ui.button(del_label).clicked() {
                                if node_is_also_selected && selected_count_snapshot > 1 {
                                    // Will be filled from selected_paths below
                                    confirm_delete = Some(vec![(node_path.clone(), node_is_dir)]);
                                    // Signal to use full selection: we'll override below
                                } else {
                                    confirm_delete = Some(vec![(node_path.clone(), node_is_dir)]);
                                }
                                ui.close_menu();
                            }
                        });

                        // Size cell
                        if node.is_dir {
                            match dir_size_snapshot.get(&node.path) {
                                Some(DirectorySizeState::Done(size)) => {
                                    ui.add_sized(
                                        [col_size, 20.0],
                                        egui::Label::new(Self::format_size(
                                            *size,
                                        )),
                                    );
                                }
                                Some(DirectorySizeState::Calculating) => {
                                    ui.add_sized(
                                        [col_size, 20.0],
                                        egui::Label::new(
                                            egui::RichText::new("...").weak(),
                                        ),
                                    );
                                }
                                Some(DirectorySizeState::Failed) => {
                                    ui.add_sized(
                                        [col_size, 20.0],
                                        egui::Label::new(
                                            egui::RichText::new("--").weak(),
                                        ),
                                    );
                                }
                                None => {
                                    dir_size_requests
                                        .push(node.path.clone());
                                    ui.add_sized(
                                        [col_size, 20.0],
                                        egui::Label::new(
                                            egui::RichText::new("...").weak(),
                                        ),
                                    );
                                }
                            }
                        } else {
                            ui.add_sized(
                                [col_size, 20.0],
                                egui::Label::new(Self::format_size(node.size)),
                            );
                        }

                        // Modified cell
                        ui.add_sized(
                            [col_mod, 20.0],
                            egui::Label::new(Self::format_timestamp(
                                node.modified_at,
                            )),
                        );

                        // Kind cell
                        ui.add_sized(
                            [col_kind, 20.0],
                            egui::Label::new(Self::kind_label(node)),
                        );
                    });
                }
            });
        });

        // Apply deferred state changes
        if let Some(action) = select_action {
            match action {
                SelectAction::Single(node) => {
                    // Plain click: replace selection with just this node
                    let tab = &mut self.tabs[active_idx];
                    tab.selected_nodes = vec![node.clone()];
                    tab.last_selected_path = Some(node.path.clone());
                }
                SelectAction::Toggle(node) => {
                    // Ctrl+Click: toggle membership in selection
                    let tab = &mut self.tabs[active_idx];
                    if tab.is_selected(&node.path) {
                        tab.selected_nodes.retain(|n| n.path != node.path);
                    } else {
                        tab.selected_nodes.push(node.clone());
                        tab.last_selected_path = Some(node.path.clone());
                    }
                }
                SelectAction::Range(node) => {
                    // Shift+Click: select range from last_selected to this node
                    // We use the sorted_items order to determine the range.
                    let anchor = last_selected_path.clone();
                    let tab = &mut self.tabs[active_idx];
                    if let Some(anchor_path) = anchor {
                        let positions: Vec<usize> = sorted_items
                            .iter()
                            .enumerate()
                            .filter(|(_, n)| n.path == anchor_path || n.path == node.path)
                            .map(|(i, _)| i)
                            .collect();
                        if positions.len() >= 2 {
                            let start = *positions.iter().min().unwrap();
                            let end = *positions.iter().max().unwrap();
                            // Keep previously selected items outside the range,
                            // add all items in [start..=end]
                            let range_nodes: Vec<VNode> =
                                sorted_items[start..=end].to_vec();
                            // Merge: keep items outside range that were already selected,
                            // then add range
                            let mut merged: Vec<VNode> = tab
                                .selected_nodes
                                .iter()
                                .filter(|n| {
                                    !sorted_items[start..=end]
                                        .iter()
                                        .any(|r| r.path == n.path)
                                })
                                .cloned()
                                .collect();
                            merged.extend(range_nodes);
                            tab.selected_nodes = merged;
                        } else {
                            // Anchor not found in current view, fall back to single
                            tab.selected_nodes = vec![node.clone()];
                            tab.last_selected_path = Some(node.path.clone());
                        }
                    } else {
                        // No anchor yet, treat as single
                        tab.selected_nodes = vec![node.clone()];
                        tab.last_selected_path = Some(node.path.clone());
                    }
                }
            }
        }
        if let Some(path) = navigate_to {
            self.tabs[active_idx].navigate_to(path, provider);
        }
        if let Some(path) = launch_path {
            Self::launch_file(&path);
        }
        if let Some(col) = new_sort_col {
            if self.tabs[active_idx].sort_column == col {
                self.tabs[active_idx].sort_direction =
                    match self.tabs[active_idx].sort_direction {
                        SortDirection::Ascending => SortDirection::Descending,
                        SortDirection::Descending => SortDirection::Ascending,
                    };
            } else {
                self.tabs[active_idx].sort_column = col;
                self.tabs[active_idx].sort_direction = SortDirection::Ascending;
            }
        }
        // If context menu delete was triggered while multiple are selected and
        // the right-clicked item is in the selection, expand to full selection.
        if let Some(ref mut del_targets) = confirm_delete {
            if del_targets.len() == 1 {
                let del_path = del_targets[0].0.clone();
                if selected_paths.contains(&del_path) && selected_paths.len() > 1 {
                    *del_targets = self.tabs[active_idx]
                        .selected_nodes
                        .iter()
                        .map(|n| (n.path.clone(), n.is_dir))
                        .collect();
                }
            }
            self.confirm_delete = Some(del_targets.clone());
        }
        for path in dir_size_requests {
            self.request_dir_size(path);
        }
    }

    /// Render a clickable, sortable column header. Returns `Some(col)` if clicked.
    fn column_header(
        ui: &mut egui::Ui,
        label: &str,
        width: f32,
        current_col: &SortColumn,
        current_dir: &SortDirection,
        this_col: SortColumn,
    ) -> Option<SortColumn> {
        let text = if *current_col == this_col {
            let arrow = match current_dir {
                SortDirection::Ascending => " ^",
                SortDirection::Descending => " v",
            };
            format!("{}{}", label, arrow)
        } else {
            label.to_string()
        };

        if ui
            .add_sized(
                [width, 20.0],
                egui::Button::new(egui::RichText::new(text)).frame(false),
            )
            .clicked()
        {
            Some(this_col)
        } else {
            None
        }
    }
}

// ---------------------------------------------------------------------------
// Detached viewport windows
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_detached_viewports(&mut self, ctx: &egui::Context) {
        let tx = self.tx.clone();

        for (vp_id, tab) in &self.detached_tabs {
            let vp_id = *vp_id;
            let mut tab = tab.clone();
            let provider = LocalFileProvider;
            let tx = tx.clone();

            ctx.show_viewport_immediate(
                vp_id,
                egui::ViewportBuilder::default()
                    .with_title(format!(
                        "FerrisExplorer - {}",
                        tab.current_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "/".to_string())
                    ))
                    .with_inner_size([800.0, 500.0]),
                move |ctx, _| {
                    let mut visuals = egui::Visuals::dark();
                    visuals.widgets.hovered.bg_stroke =
                        egui::Stroke::new(1.0, COLOUR_ACCENT);
                    visuals.widgets.active.bg_stroke =
                        egui::Stroke::new(1.5, COLOUR_ACCENT);
                    ctx.set_visuals(visuals);

                    egui::TopBottomPanel::top("detached_top").show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!(
                                "{}",
                                tab.current_dir.to_string_lossy()
                            ));
                            ui.with_layout(
                                egui::Layout::right_to_left(
                                    egui::Align::Center,
                                ),
                                |ui| {
                                    if ui.button("Merge Back").clicked() {
                                        let _ = tx.send(
                                            ViewportMessage::Remerge(
                                                tab.clone(),
                                            ),
                                        );
                                        let _ = tx.send(
                                            ViewportMessage::Close(vp_id),
                                        );
                                    }
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(
                                                &mut tab.search_query,
                                            )
                                            .desired_width(120.0),
                                        )
                                        .changed()
                                    {
                                        let _ = tx.send(
                                            ViewportMessage::UpdateTab(
                                                vp_id,
                                                tab.clone(),
                                            ),
                                        );
                                    }
                                },
                            );
                        });
                    });

                    egui::CentralPanel::default().show(ctx, |ui| {
                        let filtered: Vec<VNode> = tab
                            .items
                            .iter()
                            .filter(|n| {
                                QueryCompiler::fuzzy_match(
                                    &n.name,
                                    &tab.search_query,
                                )
                            })
                            .cloned()
                            .collect();

                        if filtered.is_empty() {
                            ui.label(
                                egui::RichText::new("No files found.").weak(),
                            );
                        } else {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                let avail =
                                    ui.available_width().max(300.0);
                                let col_name = (avail * 0.55).max(120.0);
                                let col_size = (avail * 0.20).max(60.0);
                                let col_mod = (avail * 0.25).max(80.0);
                                let raw = col_name + col_size + col_mod;
                                let w = ui.available_width();
                                let (col_name, col_size, col_mod) =
                                    if raw > w {
                                        let r = w / raw;
                                        (
                                            col_name * r,
                                            col_size * r,
                                            col_mod * r,
                                        )
                                    } else {
                                        (col_name, col_size, col_mod)
                                    };

                                egui::Grid::new("detached_grid")
                                    .num_columns(3)
                                    .spacing([20.0, 8.0])
                                    .striped(true)
                                    .show(ui, |ui| {
                                        ui.add_sized(
                                            [col_name, 20.0],
                                            egui::Label::new(
                                                egui::RichText::new("Name")
                                                    .strong(),
                                            ),
                                        );
                                        ui.add_sized(
                                            [col_size, 20.0],
                                            egui::Label::new(
                                                egui::RichText::new("Size")
                                                    .strong(),
                                            ),
                                        );
                                        ui.add_sized(
                                            [col_mod, 20.0],
                                            egui::Label::new(
                                                egui::RichText::new(
                                                    "Modified",
                                                )
                                                .strong(),
                                            ),
                                        );
                                        ui.end_row();

                                        for node in &filtered {
                                            let resp = ui.add_sized(
                                                [col_name, 20.0],
                                                egui::SelectableLabel::new(
                                                    false,
                                                    &node.name,
                                                ),
                                            );
                                            if resp.double_clicked() {
                                                if node.is_dir {
                                                    tab.current_dir =
                                                        node.path.clone();
                                                    if let Ok(nodes) =
                                                        futures::executor::block_on(
                                                            provider.read_dir(
                                                                &tab
                                                                    .current_dir,
                                                            ),
                                                        )
                                                    {
                                                        tab.items = nodes;
                                                    }
                                                    let _ = tx.send(
                                                        ViewportMessage::UpdateTab(
                                                            vp_id,
                                                            tab.clone(),
                                                        ),
                                                    );
                                                } else {
                                                    FerrisExplorerApp::launch_file(
                                                        &node.path,
                                                    );
                                                }
                                            }

                                            let size_str = if node.is_dir {
                                                if node.size > 0 {
                                                    FerrisExplorerApp::format_size(
                                                        node.size,
                                                    )
                                                } else {
                                                    "--".to_string()
                                                }
                                            } else {
                                                FerrisExplorerApp::format_size(
                                                    node.size,
                                                )
                                            };
                                            ui.add_sized(
                                                [col_size, 20.0],
                                                egui::Label::new(size_str),
                                            );
                                            ui.add_sized(
                                                [col_mod, 20.0],
                                                egui::Label::new(
                                                    FerrisExplorerApp::format_timestamp(
                                                        node.modified_at,
                                                    ),
                                                ),
                                            );
                                            ui.end_row();
                                        }
                                    });
                            });
                        }
                    });

                    if ctx
                        .input(|i| i.viewport().close_requested())
                    {
                        let _ = tx.send(ViewportMessage::Close(vp_id));
                    }
                },
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Space hoggers window
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_space_hoggers_window(&mut self, ctx: &egui::Context) {
        if !self.show_space_hoggers {
            return;
        }

        let mut open = true;
        let provider = LocalFileProvider;

        egui::Window::new("Space Usage Finder")
            .open(&mut open)
            .resizable(true)
            .default_size([700.0, 450.0])
            .show(ctx, |ui| {
                ui.label("Largest folders in the search index.");
                ui.add_space(4.0);

                if ui.button("Recalculate").clicked() {
                    self.start_space_hogger_scan();
                }
                ui.separator();

                if self.space_hoggers_in_progress {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Analysing index...");
                    });
                } else if let Some(err) = &self.space_hoggers_error {
                    ui.colored_label(
                        egui::Color32::RED,
                        format!("Error: {}", err),
                    );
                } else if self.space_hoggers_results.is_empty() {
                    ui.label(
                        "No data. Ensure your index is built and click Recalculate.",
                    );
                } else {
                    ui.label("Top space-consuming directories:");
                    ui.add_space(4.0);

                    let total_w = ui.available_width();
                    let min_col = 70.0_f32;
                    let col_size_w = min_col.max(total_w * 0.12);
                    let col_act_w = min_col.max(total_w * 0.10);
                    let col_path_w =
                        (total_w - col_size_w - col_act_w).max(min_col * 3.0);

                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("space_hoggers_grid")
                            .num_columns(3)
                            .spacing([15.0, 6.0])
                            .striped(true)
                            .show(ui, |ui| {
                                ui.add_sized(
                                    [col_path_w, 20.0],
                                    egui::Label::new(
                                        egui::RichText::new("Directory Path")
                                            .strong(),
                                    ),
                                );
                                ui.add_sized(
                                    [col_size_w, 20.0],
                                    egui::Label::new(
                                        egui::RichText::new("Size").strong(),
                                    ),
                                );
                                ui.add_sized(
                                    [col_act_w, 20.0],
                                    egui::Label::new(
                                        egui::RichText::new("Action")
                                            .strong(),
                                    ),
                                );
                                ui.end_row();

                                let results =
                                    self.space_hoggers_results.clone();
                                for (path, size) in results {
                                    ui.add_sized(
                                        [col_path_w, 20.0],
                                        egui::Label::new(
                                            path.to_string_lossy()
                                                .to_string(),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_sized(
                                        [col_size_w, 20.0],
                                        egui::Label::new(
                                            Self::format_size(size),
                                        ),
                                    );
                                    ui.allocate_ui_with_layout(
                                        egui::Vec2::new(col_act_w, 20.0),
                                        egui::Layout::left_to_right(
                                            egui::Align::Center,
                                        ),
                                        |ui| {
                                            if ui
                                                .small_button("Go To")
                                                .clicked()
                                            {
                                                let tab = &mut self.tabs
                                                    [self.active_tab_idx];
                                                tab.navigate_to(
                                                    path.clone(),
                                                    &provider,
                                                );
                                            }
                                        },
                                    );
                                    ui.end_row();
                                }
                            });
                    });
                }
            });

        self.show_space_hoggers = open;
    }
}

// ---------------------------------------------------------------------------
// Global search overlay (Ctrl/Cmd+P)
// ---------------------------------------------------------------------------

impl FerrisExplorerApp {
    fn show_global_search_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_overlay {
            return;
        }

        let screen = ctx.screen_rect();
        let overlay_w = screen.width() * 0.6;
        let overlay_h = screen.height() * 0.7;

        // Dimmed backdrop
        egui::Area::new(egui::Id::new("overlay_backdrop"))
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.painter().rect_filled(
                    screen,
                    egui::Rounding::ZERO,
                    egui::Color32::from_black_alpha(180),
                );
            });

        // Overlay panel
        let overlay_rect = egui::Rect::from_center_size(
            screen.center(),
            egui::Vec2::new(overlay_w, overlay_h),
        );

        egui::Area::new(egui::Id::new("search_overlay"))
            .fixed_pos(overlay_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(COLOUR_OVERLAY_BG)
                    .stroke(egui::Stroke::new(1.0, COLOUR_OVERLAY_BORDER))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::Vec2::new(overlay_w, overlay_h));

                        ui.add_space(12.0);
                        let search_resp = ui.add_sized(
                            [overlay_w - 24.0, 36.0],
                            egui::TextEdit::singleline(&mut self.overlay_query)
                                .hint_text("Search all files and folders...")
                                .font(egui::TextStyle::Body)
                                .desired_width(f32::INFINITY)
                                .id(egui::Id::new("overlay_search_input")),
                        );
                        ctx.memory_mut(|mem| {
                            mem.request_focus(egui::Id::new(
                                "overlay_search_input",
                            ))
                        });

                        // Search as you type
                        if !self.overlay_query.is_empty() {
                            let p = ParsedQuery::parse(&self.overlay_query);
                            let db = Self::db_path();
                            if db.exists() {
                                let now = std::time::SystemTime::now()
                                    .duration_since(std::time::UNIX_EPOCH)
                                    .unwrap_or_default()
                                    .as_secs();
                                if let Ok(res) =
                                    DbManager::query_disk_index(&db, &p)
                                {
                                    self.overlay_results =
                                        filter_and_rank(res, &p, now);
                                }
                            }
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);

                        let count = self.overlay_results.len();

                        if self.overlay_query.is_empty() {
                            // Show recent searches
                            ui.label(
                                egui::RichText::new("Recent searches:")
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            for hist in self.search_history.iter().take(8) {
                                if ui
                                    .selectable_label(false, hist.as_str())
                                    .clicked()
                                {
                                    self.overlay_query = hist.clone();
                                }
                            }
                            if self.search_history.is_empty() {
                                ui.label(
                                    egui::RichText::new(
                                        "No recent searches. Start typing to search indexed files.",
                                    )
                                    .weak(),
                                );
                            }
                        } else if count == 0 {
                            ui.label(
                                egui::RichText::new("No results found.")
                                    .weak(),
                            );
                        } else {
                            ui.label(format!("{} results", count));
                            ui.add_space(4.0);

                            // Clamp selection
                            if self.overlay_selected_idx >= count {
                                self.overlay_selected_idx =
                                    count.saturating_sub(1);
                            }
                            if search_resp.changed() {
                                self.overlay_selected_idx = 0;
                            }

                            // Keyboard navigation
                            if ctx.input_mut(|i| {
                                i.consume_key(
                                    egui::Modifiers::NONE,
                                    egui::Key::ArrowDown,
                                )
                            }) {
                                self.overlay_selected_idx = (self
                                    .overlay_selected_idx
                                    + 1)
                                .min(count - 1);
                            }
                            if ctx.input_mut(|i| {
                                i.consume_key(
                                    egui::Modifiers::NONE,
                                    egui::Key::ArrowUp,
                                )
                            }) {
                                self.overlay_selected_idx = self
                                    .overlay_selected_idx
                                    .saturating_sub(1);
                            }
                            if ctx.input_mut(|i| {
                                i.consume_key(
                                    egui::Modifiers::NONE,
                                    egui::Key::Enter,
                                )
                            }) {
                                if let Some(node) = self
                                    .overlay_results
                                    .get(self.overlay_selected_idx)
                                {
                                    if node.is_dir {
                                        let tab = &mut self.tabs
                                            [self.active_tab_idx];
                                        tab.navigate_to(
                                            node.path.clone(),
                                            &LocalFileProvider,
                                        );
                                    } else {
                                        Self::launch_file(&node.path);
                                    }
                                    self.show_overlay = false;
                                }
                            }

                            // Scrollable results
                            let result_h =
                                (overlay_h - 160.0).max(100.0);
                            egui::ScrollArea::vertical()
                                .max_height(result_h)
                                .show(ui, |ui| {
                                    for (idx, node) in self
                                        .overlay_results
                                        .iter()
                                        .enumerate()
                                    {
                                        let is_sel = idx
                                            == self.overlay_selected_idx;

                                        let row_rect =
                                            egui::Rect::from_min_size(
                                                ui.cursor().min,
                                                egui::Vec2::new(
                                                    overlay_w - 24.0,
                                                    28.0,
                                                ),
                                            );
                                        let bg = if is_sel {
                                            COLOUR_SELECTED_ROW
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };
                                        ui.painter().rect_filled(
                                            row_rect,
                                            egui::Rounding::same(2.0),
                                            bg,
                                        );

                                        ui.horizontal(|ui| {
                                            ui.set_height(28.0);
                                            let label = format!(
                                                "{}  --  {}  --  {}",
                                                node.name,
                                                Self::format_size(
                                                    node.size
                                                ),
                                                node.path
                                                    .to_string_lossy(),
                                            );
                                            if ui
                                                .selectable_label(
                                                    is_sel, &label,
                                                )
                                                .clicked()
                                            {
                                                self.overlay_selected_idx =
                                                    idx;
                                                if node.is_dir {
                                                    let tab = &mut self
                                                        .tabs
                                                        [self
                                                            .active_tab_idx];
                                                    tab.navigate_to(
                                                        node.path.clone(),
                                                        &LocalFileProvider,
                                                    );
                                                    self.show_overlay =
                                                        false;
                                                } else {
                                                    Self::launch_file(
                                                        &node.path,
                                                    );
                                                    self.show_overlay =
                                                        false;
                                                }
                                            }
                                        });
                                    }
                                });
                        }

                        ui.add_space(8.0);
                    });
            });
    }
}
