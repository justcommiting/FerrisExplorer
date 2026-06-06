use eframe::egui;
use std::path::{Path, PathBuf};
use crate::core::{LocalFileProvider, FileProvider, VNode};
use crate::search::{QueryCompiler, ParsedQuery, filter_and_rank};
use crate::tab::{Tab, DirectorySizeState, ViewportMessage, SortColumn, SortDirection};
use crate::analyzer::{StorageAnalyzer, TreemapNode};
use crate::db::DbManager;

static VIEWPORT_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

pub struct FerrisExplorerApp {
    tabs: Vec<Tab>,
    active_tab_idx: usize,
    detached_tabs: Vec<(egui::ViewportId, Tab)>,

    // Communication channels
    tx: std::sync::mpsc::Sender<ViewportMessage>,
    rx: std::sync::mpsc::Receiver<ViewportMessage>,
    search_tx: std::sync::mpsc::Sender<(String, Vec<VNode>)>,
    search_rx: std::sync::mpsc::Receiver<(String, Vec<VNode>)>,

    // Disk Indexer State
    indexing_status: String,
    indexing_in_progress: bool,
    indexing_cancel_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    progress_rx: Option<std::sync::mpsc::Receiver<usize>>,
    done_rx: Option<std::sync::mpsc::Receiver<Result<usize, String>>>,

    // Space Hogger State
    show_space_hoggers: bool,
    space_hoggers_results: Vec<(PathBuf, u64)>,
    space_hoggers_in_progress: bool,
    space_hoggers_error: Option<String>,
    space_hogger_rx: Option<std::sync::mpsc::Receiver<Result<Vec<(PathBuf, u64)>, String>>>,

    // Directory Size State
    dir_sizes: std::collections::HashMap<PathBuf, DirectorySizeState>,
    dir_size_tx: std::sync::mpsc::Sender<(PathBuf, Result<u64, String>)>,
    dir_size_rx: std::sync::mpsc::Receiver<(PathBuf, Result<u64, String>)>,

    // Folder Scanner
    analyzer_rx: Option<std::sync::mpsc::Receiver<TreemapNode>>,

    // One-time visuals setup flag
    visuals_initialized: bool,

    // Saved searches
    saved_searches: Vec<String>,

    // Search history (last 30 queries, persisted)
    search_history: Vec<String>,
    show_history: bool,

    // Confirmation state for destructive operations (path, is_dir, optional_parent_to_navigate)
    confirm_delete: Option<(PathBuf, bool, Option<PathBuf>)>,

    // Global Search Overlay (Ctrl+P)
    show_overlay: bool,
    overlay_query: String,
    overlay_results: Vec<VNode>,
    overlay_selected_idx: usize,
}

impl FerrisExplorerApp {
    fn get_indexing_status() -> String {
        let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
        if db_path.exists() {
            if let Ok(meta) = std::fs::metadata(&db_path) {
                format!("Ready ({} KB)", meta.len() / 1024)
            } else {
                "Ready".to_string()
            }
        } else {
            "Not Indexed".to_string()
        }
    }

    fn icon_for_file(node: &VNode) -> &'static str {
        if node.is_dir {
            return "📁";
        }
        match node.path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref() {
            Some("rs" | "py" | "js" | "ts" | "go" | "rb" | "java" | "c" | "cpp" | "h" | "hpp") => "📄",
            Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico") => "🖼",
            Some("mp4" | "avi" | "mkv" | "mov" | "webm") => "🎬",
            Some("mp3" | "wav" | "flac" | "ogg" | "aac") => "🎵",
            Some("pdf") => "📕",
            Some("zip" | "tar" | "gz" | "rar" | "7z") => "📦",
            Some("toml" | "json" | "yaml" | "yml" | "xml" | "ini" | "cfg") => "⚙",
            Some("md" | "txt" | "doc" | "docx") => "📝",
            _ => "📄",
        }
    }

    fn kind_for_file(node: &VNode) -> &'static str {
        if node.is_dir {
            return "Folder";
        }
        match node.path.extension().and_then(|e| e.to_str()).map(|e| e.to_lowercase()).as_deref() {
            Some("rs") => "Rust",
            Some("py") => "Python",
            Some("js") => "JavaScript",
            Some("ts") => "TypeScript",
            Some("toml") => "TOML",
            Some("json") => "JSON",
            Some("md") => "Markdown",
            Some("png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp") => "Image",
            Some("mp4" | "avi" | "mkv" | "mov") => "Video",
            Some("mp3" | "wav" | "flac" | "ogg") => "Audio",
            Some("pdf") => "PDF",
            Some("zip" | "tar" | "gz" | "rar" | "7z") => "Archive",
            Some("html" | "css") => "Web",
            Some("sh" | "bat" | "ps1") => "Script",
            Some("exe" | "dll" | "msi") => "Binary",
            _ => "File",
        }
    }

    pub fn new() -> Self {
        let current_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"));

        let provider = LocalFileProvider;
        let mut first_tab = Tab {
            current_dir: current_dir.clone(),
            items: Vec::new(),
            selected_node: None,
            search_query: String::new(),
            analyzing: false,
            analyzer_result: None,
            analyzer_target: None,
            sort_column: SortColumn::Name,
            sort_direction: SortDirection::Ascending,
            search_results: Vec::new(),
            search_cancel: None,
        };

        first_tab.refresh(&provider);

        let (tx, rx) = std::sync::mpsc::channel();
        let (search_tx, search_rx) = std::sync::mpsc::channel();

        let (dir_size_tx, dir_size_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            tabs: vec![first_tab],
            active_tab_idx: 0,
            detached_tabs: Vec::new(),
            tx,
            rx,
            search_tx,
            search_rx,
            indexing_status: String::new(),
            indexing_in_progress: false,
            indexing_cancel_flag: None,
            progress_rx: None,
            done_rx: None,
            show_space_hoggers: false,
            space_hoggers_results: Vec::new(),
            space_hoggers_in_progress: false,
            space_hoggers_error: None,
            space_hogger_rx: None,
            dir_sizes: std::collections::HashMap::new(),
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
        };
        app.indexing_status = Self::get_indexing_status();

        app
    }


    pub fn format_size(bytes: u64) -> String {
        if bytes == 0 {
            return "0 B".to_string();
        }
        let units = ["B", "KB", "MB", "GB", "TB"];
        let mut size = bytes as f64;
        let mut idx = 0;
        while size >= 1024.0 && idx < units.len() - 1 {
            size /= 1024.0;
            idx += 1;
        }
        format!("{:.2} {}", size, units[idx])
    }

    fn format_timestamp(secs: u64) -> String {
        if secs == 0 {
            return "-".to_string();
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let age_secs = now.saturating_sub(secs);
        let age_days = age_secs / 86400;
        if age_days == 0 {
            return "Today".to_string();
        }
        if age_days == 1 {
            return "Yesterday".to_string();
        }
        if age_days < 7 {
            return format!("{}d ago", age_days);
        }
        // Use a simple date format
        let days_since_epoch = secs / 86400;
        let year = 1970 + (days_since_epoch as f64 / 365.25) as u64;
        let month = ((days_since_epoch as f64 / 30.4375) % 12.0 + 1.0) as u64;
        let day = (days_since_epoch as f64 % 30.4375 + 1.0) as u64;
        format!("{:02}/{:02}/{:04}", month, day, year)
    }

    fn launch_file(path: &Path) {
        let result = match std::env::consts::OS {
            "macos" => std::process::Command::new("open").arg(path).spawn(),
            "windows" => std::process::Command::new("cmd")
                .args(&["/C", "start", &path.to_string_lossy()])
                .spawn(),
            _ => std::process::Command::new("xdg-open").arg(path).spawn(),
        };
        if let Err(e) = result {
            eprintln!("Failed to launch file '{}': {e}", path.display());
        }
    }

    fn load_saved_searches() -> Vec<String> {
        let path = crate::sys::get_home_dir().join(".ferris_explorer_saved_searches.json");
        if let Ok(content) = std::fs::read_to_string(&path) {
            serde_json::from_str(&content).unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    fn save_saved_searches(searches: &[String]) {
        let path = crate::sys::get_home_dir().join(".ferris_explorer_saved_searches.json");
        if let Ok(json) = serde_json::to_string(searches) {
            if let Err(e) = std::fs::write(&path, &json) {
                eprintln!("Failed to save searches: {e}");
            }
        }
    }

    fn load_search_history() -> Vec<String> {
        let path = crate::sys::get_home_dir().join(".ferris_explorer_search_history.json");
        if let Ok(content) = std::fs::read_to_string(&path) {
            serde_json::from_str(&content).unwrap_or_default()
        } else {
            Vec::new()
        }
    }

    fn save_search_history(history: &[String]) {
        let path = crate::sys::get_home_dir().join(".ferris_explorer_search_history.json");
        if let Ok(json) = serde_json::to_string(history) {
            if let Err(e) = std::fs::write(&path, &json) {
                eprintln!("Failed to save search history: {e}");
            }
        }
    }

    fn push_search_history(history: &mut Vec<String>, query: String) {
        if query.is_empty() {
            return;
        }
        if let Some(pos) = history.iter().position(|h| *h == query) {
            history.remove(pos);
        }
        history.insert(0, query);
        history.truncate(30);
        Self::save_search_history(history);
    }

    fn sort_items(tab: &Tab, items: &mut Vec<VNode>, dir_sizes: &std::collections::HashMap<PathBuf, DirectorySizeState>) {
        match tab.sort_column {
            SortColumn::Name => {
                if tab.sort_direction == SortDirection::Ascending {
                    items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                } else {
                    items.sort_by(|a, b| b.name.to_lowercase().cmp(&a.name.to_lowercase()));
                }
            }
            SortColumn::Size => {
                items.sort_by(|a, b| {
                    let size_a = if a.is_dir {
                        match dir_sizes.get(&a.path) {
                            Some(DirectorySizeState::Done(s)) => *s,
                            _ => a.size,
                        }
                    } else {
                        a.size
                    };
                    let size_b = if b.is_dir {
                        match dir_sizes.get(&b.path) {
                            Some(DirectorySizeState::Done(s)) => *s,
                            _ => b.size,
                        }
                    } else {
                        b.size
                    };
                    if tab.sort_direction == SortDirection::Descending {
                        size_b.cmp(&size_a)
                    } else {
                        size_a.cmp(&size_b)
                    }
                });
            }
            SortColumn::Modified => {
                if tab.sort_direction == SortDirection::Ascending {
                    items.sort_by(|a, b| a.modified_at.cmp(&b.modified_at));
                } else {
                    items.sort_by(|a, b| b.modified_at.cmp(&a.modified_at));
                }
            }
        }
    }
}

impl eframe::App for FerrisExplorerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // Handle incoming tab updates/merges from detached viewports
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                ViewportMessage::Remerge(mut tab) => {
                    tab.refresh(&LocalFileProvider);
                    self.tabs.push(tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }
                ViewportMessage::UpdateTab(vp_id, updated_tab) => {
                    if let Some(pos) = self.detached_tabs.iter().position(|(id, _)| *id == vp_id) {
                        self.detached_tabs[pos].1 = updated_tab;
                    }
                }
                ViewportMessage::Close(vp_id) => {
                    self.detached_tabs.retain(|(id, _)| *id != vp_id);
                }
            }
        }

        // Handle incoming search progressive streams
        while let Ok((query_id, results)) = self.search_rx.try_recv() {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            if active_tab.search_query == query_id {
                active_tab.search_results = results;
            }
        }

        // Handle completion of Space Hogger calculations
        if let Some(rx) = &self.space_hogger_rx {
            if let Ok(res) = rx.try_recv() {
                self.space_hoggers_in_progress = false;
                self.space_hogger_rx = None;
                match res {
                    Ok(results) => {
                        self.space_hoggers_results = results;
                    }
                    Err(err) => {
                        self.space_hoggers_error = Some(err);
                    }
                }
            }
        }

        // Handle completion of folder scanner
        if let Some(rx) = &self.analyzer_rx {
            if let Ok(res) = rx.try_recv() {
                self.analyzer_rx = None;
                let active_tab = &mut self.tabs[self.active_tab_idx];
                active_tab.analyzer_result = Some(res);
                active_tab.analyzing = false;
            }
        }

        // Process incoming directory size calculations
        while let Ok((path, res)) = self.dir_size_rx.try_recv() {
            match res {
                Ok(size) => {
                    self.dir_sizes.insert(path.clone(), DirectorySizeState::Done(size));
                    for tab in &mut self.tabs {
                        for node in &mut tab.items {
                            if node.is_dir && node.path == path {
                                node.size = size;
                            }
                        }
                        for node in &mut tab.search_results {
                            if node.is_dir && node.path == path {
                                node.size = size;
                            }
                        }
                    }
                    for (_, tab) in &mut self.detached_tabs {
                        for node in &mut tab.items {
                            if node.is_dir && node.path == path {
                                node.size = size;
                            }
                        }
                    }
                }
                Err(_) => {
                    self.dir_sizes.insert(path, DirectorySizeState::Failed);
                }
            }
        }

        // Handle incoming progress updates from indexer background worker
        if let Some(rx) = &self.progress_rx {
            while let Ok(count) = rx.try_recv() {
                self.indexing_status = format!("Indexing: {} files...", count);
            }
        }

        // Handle completion of indexer background worker
        if let Some(rx) = &self.done_rx {
            if let Ok(res) = rx.try_recv() {
                self.indexing_in_progress = false;
                self.progress_rx = None;
                self.done_rx = None;
                self.indexing_cancel_flag = None;
                match res {
                    Ok(count) => {
                        let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                        let fmt_size = std::fs::metadata(&db_path).map(|m| format!("{} KB", m.len() / 1024)).unwrap_or_default();
                        self.indexing_status = format!("Ready ({} files, {})", count, fmt_size);
                    }
                    Err(err) => {
                        self.indexing_status = format!("Failed: {}", err);
                    }
                }
            }
        }

        // ── Delete Confirmation Modal (files and directories) ──
        if let Some((ref path, is_dir, ref parent_opt)) = self.confirm_delete.clone() {
            let mut open = true;
            let title = if is_dir { "🗑 Delete Directory" } else { "🗑 Delete File" };
            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label("Are you sure you want to permanently delete:");
                    ui.label(egui::RichText::new(path.to_string_lossy().to_string()).strong());
                    if is_dir {
                        ui.label("This action cannot be undone. All files and subfolders will be deleted.");
                    } else {
                        ui.label("This action cannot be undone.");
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Yes, Delete").clicked() {
                            // Delete from filesystem
                            if let Err(e) = futures::executor::block_on(LocalFileProvider.remove(path, is_dir)) {
                                eprintln!("Failed to delete: {e}");
                            }
                            // Delete from SQLite index
                            let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                            if db_path.exists() {
                                if let Err(e) = DbManager::delete_from_index(&db_path, path) {
                                    eprintln!("Failed to remove from index: {e}");
                                }
                            }
                            // Navigate parent if directory
                            let active_tab = &mut self.tabs[self.active_tab_idx];
                            if let Some(parent) = parent_opt {
                                active_tab.current_dir = parent.clone();
                            }
                            active_tab.refresh(&LocalFileProvider);
                            // Clear selection if the deleted item was selected
                            if let Some(ref sel) = active_tab.selected_node {
                                if sel.path == *path {
                                    active_tab.selected_node = None;
                                }
                            }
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

        // Adjust UI visuals
        if !self.visuals_initialized {
            let mut visuals = egui::Visuals::dark();
            visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(224, 90, 71));
            visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(224, 90, 71));
            ctx.set_visuals(visuals);
            self.visuals_initialized = true;
        }

        let provider = &LocalFileProvider;

        // Keyboard shortcuts (global)
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::P)) {
            self.show_overlay = !self.show_overlay;
            if self.show_overlay {
                self.overlay_query.clear();
                self.overlay_results.clear();
                self.overlay_selected_idx = 0;
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            if self.show_overlay {
                self.show_overlay = false;
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            // Focus search - handled by giving search widget id focus via memory
            ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("search_input")));
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::W)) {
            if self.tabs.len() > 1 {
                self.tabs.remove(self.active_tab_idx);
                if self.active_tab_idx >= self.tabs.len() {
                    self.active_tab_idx = self.tabs.len() - 1;
                }
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp)) {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            if let Some(parent) = active_tab.current_dir.parent() {
                active_tab.current_dir = parent.to_path_buf();
                active_tab.refresh(provider);
            }
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            if let Some(node) = &active_tab.selected_node {
                let parent_opt = node.path.parent().map(|p| p.to_path_buf());
                self.confirm_delete = Some((node.path.clone(), node.is_dir, if node.is_dir { parent_opt } else { None }));
            }
        }

        // --- TAB BAR ---
        egui::TopBottomPanel::top("tab_bar").show(ctx, |ui| {
            ui.horizontal(|ui| {
                let mut tab_to_close = None;
                let mut tab_to_detach = None;

                for (idx, tab) in self.tabs.iter().enumerate() {
                    let folder_name = tab.current_dir.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_string());

                    let is_active = idx == self.active_tab_idx;

                    ui.horizontal(|ui| {
                        if ui.selectable_label(is_active, format!(" {} ", folder_name)).clicked() {
                            self.active_tab_idx = idx;
                        }

                        if ui.small_button("↑").on_hover_text("Detach tab").clicked() {
                            tab_to_detach = Some(idx);
                        }

                        if self.tabs.len() > 1 {
                            if ui.small_button("✕").clicked() {
                                tab_to_close = Some(idx);
                            }
                        }
                    });
                    ui.add_space(6.0);
                }

                // Add tab button
                if ui.button("+").on_hover_text("New Tab").clicked() {
                    let home = crate::sys::get_home_dir();
                    let mut new_tab = Tab {
                        current_dir: home.clone(),
                        items: Vec::new(),
                        selected_node: None,
                        search_query: String::new(),
                        analyzing: false,
                        analyzer_result: None,
                        analyzer_target: None,
                        sort_column: SortColumn::Name,
                        sort_direction: SortDirection::Ascending,
                        search_results: Vec::new(),
                        search_cancel: None,
                    };
                    new_tab.refresh(provider);
                    self.tabs.push(new_tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }

                if let Some(idx) = tab_to_close {
                    self.tabs.remove(idx);
                    if self.active_tab_idx >= self.tabs.len() {
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                }

                if let Some(idx) = tab_to_detach {
                    let tab = self.tabs.remove(idx);
                    let counter = VIEWPORT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let viewport_id = egui::ViewportId::from_hash_of(&format!("detached_tab_{}", counter));
                    self.detached_tabs.push((viewport_id, tab));

                    if self.tabs.is_empty() {
                        let home = crate::sys::get_home_dir();
                        let mut new_tab = Tab {
                            current_dir: home.clone(),
                            items: Vec::new(),
                            selected_node: None,
                            search_query: String::new(),
                            analyzing: false,
                            analyzer_result: None,
                            analyzer_target: None,
                            sort_column: SortColumn::Name,
                            sort_direction: SortDirection::Ascending,
                            search_results: Vec::new(),
                            search_cancel: None,
                        };
                        new_tab.refresh(provider);
                        self.tabs.push(new_tab);
                    }
                    if self.active_tab_idx >= self.tabs.len() {
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                }
            });
        });

        // --- BREADCRUMB + SEARCH BAR + FILTER CHIPS ---
        let mut triggered_search = false;
        egui::TopBottomPanel::top("top_navigation").show(ctx, |ui| {
            let active_tab = &mut self.tabs[self.active_tab_idx];

            // Row 1: Breadcrumb + Search
            ui.horizontal(|ui| {
                ui.style_mut().spacing.item_spacing.x = 4.0;

                // Breadcrumb path rendering
                let mut current_build = PathBuf::new();
                let components: Vec<_> = active_tab.current_dir.components().collect();

                for (idx, comp) in components.iter().enumerate() {
                    let segment_name = match comp {
                        std::path::Component::RootDir => "/",
                        c => c.as_os_str().to_str().unwrap_or(""),
                    };

                    if segment_name.is_empty() {
                        continue;
                    }

                    if idx > 0 {
                        ui.label("›");
                    }

                    current_build.push(comp);
                    let target_path = current_build.clone();

                    if ui.selectable_label(false, segment_name).clicked() {
                        active_tab.current_dir = target_path;
                        active_tab.refresh(provider);
                        break;
                    }
                }

                // Search bar - right aligned, fills remaining width
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let search_resp = ui.add_sized(
                        [ui.available_width().max(180.0), 24.0],
                        egui::TextEdit::singleline(&mut active_tab.search_query)
                            .hint_text("Search...  (type:pdf  size:>1mb  modified:<7d)")
                            .id(egui::Id::new("search_input")),
                    );

                    // Handle search on change or Enter
                    if search_resp.changed() || (search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        Self::push_search_history(&mut self.search_history, active_tab.search_query.clone());
                        triggered_search = true;
                    }

                    // Show history dropdown on focus with content
                    if search_resp.gained_focus() {
                        self.show_history = !active_tab.search_query.is_empty();
                    }
                    if search_resp.changed() {
                        self.show_history = !active_tab.search_query.is_empty();
                    }

                    // History dropdown in a popup below the search bar
                    if self.show_history && !self.search_history.is_empty() {
                        let query_lower = active_tab.search_query.to_lowercase();
                        let matches: Vec<&String> = self.search_history.iter()
                            .filter(|h| h.to_lowercase().contains(&query_lower))
                            .take(8)
                            .collect();
                        if !matches.is_empty() {
                            let popup_id = egui::Id::new("search_history_popup");
                            egui::popup::popup_below_widget(ui, popup_id, &search_resp, egui::PopupCloseBehavior::CloseOnClickOutside, |ui| {
                                ui.set_min_width(search_resp.rect.width());
                                for hist in matches {
                                    if ui.selectable_label(false, format!("🕐  {hist}")).clicked() {
                                        active_tab.search_query = hist.clone();
                                        triggered_search = true;
                                        self.show_history = false;
                                        ui.close_menu();
                                    }
                                }
                            });
                        }
                    }
                });
            });

            // Row 2: Filter chips (only when search is active)
            if !active_tab.search_query.is_empty() {
                let parsed = ParsedQuery::parse(&active_tab.search_query);
                let has_filters = parsed.ext.is_some() || parsed.min_size.is_some()
                    || parsed.max_size.is_some() || parsed.max_age_secs.is_some()
                    || parsed.min_age_secs.is_some();

                if has_filters {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.style_mut().spacing.item_spacing.x = 4.0;
                        ui.label("Filters:");
                        let mut query = active_tab.search_query.clone();

                        if let Some(ref ext) = parsed.ext {
                            if ui.selectable_label(false, format!("📄 {} ✕", ext)).clicked() {
                                query = query.replace(&format!("type:{}", ext), "").trim().to_string();
                            }
                        }
                        if let Some(min) = parsed.min_size {
                            let label = format!("📦 >{}", Self::format_size(min));
                            if ui.selectable_label(false, format!("{} ✕", label)).clicked() {
                                query = query.split_whitespace()
                                    .filter(|t| !t.starts_with("size:>"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(max) = parsed.max_size {
                            let label = format!("📦 <{}", Self::format_size(max));
                            if ui.selectable_label(false, format!("{} ✕", label)).clicked() {
                                query = query.split_whitespace()
                                    .filter(|t| !t.starts_with("size:<"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(max_age) = parsed.max_age_secs {
                            let days = max_age / 86400;
                            let label = format!("📅 <{}d", days);
                            if ui.selectable_label(false, format!("{} ✕", label)).clicked() {
                                query = query.split_whitespace()
                                    .filter(|t| !t.starts_with("modified:<"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }
                        if let Some(min_age) = parsed.min_age_secs {
                            let days = min_age / 86400;
                            let label = format!("📅 >{}d", days);
                            if ui.selectable_label(false, format!("{} ✕", label)).clicked() {
                                query = query.split_whitespace()
                                    .filter(|t| !t.starts_with("modified:>"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                            }
                        }

                        if query != active_tab.search_query {
                            active_tab.search_query = query;
                            triggered_search = true;
                        }
                    });
                }
            }
        });

        // Execute search (outside panel to avoid borrow conflicts)
        if triggered_search {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            if let Some(cancel) = &active_tab.search_cancel {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            active_tab.search_cancel = None;

            if active_tab.search_query.is_empty() {
                active_tab.search_results.clear();
            } else {
                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                let parsed = ParsedQuery::parse(&active_tab.search_query);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();

                if db_path.exists() {
                    if let Ok(res) = DbManager::query_disk_index(&db_path, &parsed) {
                        let results = filter_and_rank(res, &parsed, now);
                        active_tab.search_results = results;
                    }
                } else {
                    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    active_tab.search_cancel = Some(cancel.clone());
                    active_tab.search_results.clear();
                    let root = active_tab.current_dir.clone();
                    let tx = self.search_tx.clone();
                    let query_id = active_tab.search_query.clone();
                    std::thread::spawn(move || {
                        crate::search::walk_dir_search(root, parsed, cancel, tx, query_id);
                    });
                }
            }
        }

        // --- LEFT PANEL: Favorites & Tools ---
        egui::SidePanel::left("favorites_panel")
            .resizable(true)
            .default_width(160.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                let active_tab = &mut self.tabs[self.active_tab_idx];

                // Favorites section
                ui.heading("Favorites");
                ui.separator();
                ui.add_space(4.0);

                let home = crate::sys::get_home_dir();
                let documents = home.join("Documents");
                let downloads = home.join("Downloads");
                let desktop = home.join("Desktop");

                if ui.selectable_label(false, "📁 Home").clicked() {
                    active_tab.current_dir = home;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "📁 Documents").clicked() {
                    active_tab.current_dir = documents;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "📁 Downloads").clicked() {
                    active_tab.current_dir = downloads;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "📁 Desktop").clicked() {
                    active_tab.current_dir = desktop;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "📁 FerrisExplorer Project").clicked() {
                    active_tab.current_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
                    active_tab.refresh(provider);
                }

                // Drives section (collapsible)
                ui.add_space(8.0);
                egui::CollapsingHeader::new("💿 Drives")
                    .default_open(true)
                    .show(ui, |ui| {
                        for drive in crate::sys::get_drives() {
                            let name = drive.to_string_lossy().into_owned();
                            if ui.selectable_label(false, &name).clicked() {
                                active_tab.current_dir = drive;
                                active_tab.refresh(provider);
                            }
                        }
                    });

                // Index section (collapsible)
                ui.add_space(8.0);
                egui::CollapsingHeader::new("⚡ Index")
                    .default_open(true)
                    .show(ui, |ui| {
                        ui.weak(format!("Status: {}", self.indexing_status));
                        ui.add_space(4.0);

                        if self.indexing_in_progress {
                            if ui.button("✕ Cancel Index").clicked() {
                                if let Some(cancel) = &self.indexing_cancel_flag {
                                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                                }
                            }
                        } else {
                            if ui.button("Rebuild Index").clicked() {
                                self.indexing_in_progress = true;
                                self.indexing_status = "Starting indexer...".to_string();

                                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                                self.indexing_cancel_flag = Some(cancel.clone());

                                let (p_tx, p_rx) = std::sync::mpsc::channel();
                                let (d_tx, d_rx) = std::sync::mpsc::channel();

                                self.progress_rx = Some(p_rx);
                                self.done_rx = Some(d_rx);

                                let roots = crate::sys::get_drives();
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");

                                std::thread::spawn(move || {
                                    if db_path.exists() {
                                        if let Err(e) = std::fs::remove_file(&db_path) {
                                            eprintln!("Failed to remove old index file: {e}");
                                        }
                                    }
                                    let res = DbManager::index_multiple_to_sqlite(&db_path, &roots, cancel, p_tx)
                                        .map_err(|e| e.to_string());
                                    let _ = d_tx.send(res);
                                });
                            }
                        }
                    });

                // Tools section (collapsible)
                ui.add_space(8.0);
                egui::CollapsingHeader::new("🔧 Tools")
                    .default_open(false)
                    .show(ui, |ui| {
                        if ui.button("📊 Space Hoggers Finder").clicked() {
                            self.show_space_hoggers = true;
                            self.space_hoggers_in_progress = true;
                            self.space_hoggers_error = None;
                            self.space_hoggers_results.clear();

                            let (tx, rx) = std::sync::mpsc::channel();
                            self.space_hogger_rx = Some(rx);

                            std::thread::spawn(move || {
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                if !db_path.exists() {
                                    let _ = tx.send(Err("SQLite index file (.db) does not exist. Please build the index first.".to_string()));
                                } else {
                                    let res = DbManager::query_space_hoggers_from_sqlite(&db_path)
                                        .map_err(|e| e.to_string());
                                    let _ = tx.send(res);
                                }
                            });
                        }
                    });

                // Saved Searches (collapsible)
                ui.add_space(8.0);
                egui::CollapsingHeader::new("💾 Saved Searches")
                    .default_open(false)
                    .show(ui, |ui| {
                        if ui.button("💾 Save Current").on_hover_text("Save the current search query for quick access").clicked() {
                            let query = active_tab.search_query.clone();
                            if !query.is_empty() && !self.saved_searches.contains(&query) {
                                self.saved_searches.push(query);
                                Self::save_saved_searches(&self.saved_searches);
                            }
                        }
                        let mut to_remove: Option<usize> = None;
                        for (idx, saved) in self.saved_searches.iter().enumerate() {
                            ui.horizontal(|ui| {
                                if ui.selectable_label(false, format!("🔍 {saved}")).clicked() {
                                    active_tab.search_query = saved.clone();
                                }
                                if ui.small_button("✕").on_hover_text("Remove").clicked() {
                                    to_remove = Some(idx);
                                }
                            });
                        }
                        if let Some(idx) = to_remove {
                            self.saved_searches.remove(idx);
                            Self::save_saved_searches(&self.saved_searches);
                        }
                        if self.saved_searches.is_empty() {
                            ui.weak("No saved searches.");
                        }
                    });
                });
            });

        // --- RIGHT PANEL: Previews & Details ---
        egui::SidePanel::right("preview_panel")
            .resizable(true)
            .default_width(220.0)
            .show(ctx, |ui| {
                let active_tab = &mut self.tabs[self.active_tab_idx];
                ui.heading("Details");
                ui.separator();
                ui.add_space(6.0);

                // Current Directory Info
                ui.label(format!("📁 Current: {}", active_tab.current_dir.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "/".to_string())));
                ui.label(format!("Path: {}", active_tab.current_dir.to_string_lossy()));
                ui.label(format!("Items: {}", active_tab.items.len()));

                let reveal_label = if cfg!(target_os = "windows") {
                    "📂 Reveal in Explorer"
                } else if cfg!(target_os = "macos") {
                    "📂 Reveal in Finder"
                } else {
                    "📂 Reveal in File Manager"
                };
                if ui.button(reveal_label).clicked() {
                    if let Err(e) = crate::sys::reveal_in_finder(&active_tab.current_dir) {
                        eprintln!("Reveal in finder failed: {e}");
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // Selected Node Details + Preview (auto on selection)
                if let Some(node) = &active_tab.selected_node {
                    ui.label(format!("Name: {}", node.name));
                    ui.label(format!("Path: {}", node.path.to_string_lossy()));
                    ui.label(format!("Size: {}", Self::format_size(node.size)));
                    ui.label(format!("Type: {}", if node.is_dir { "Directory" } else { "File" }));
                    ui.add_space(6.0);

                    // Quick actions
                    if ui.button("📂 Reveal").clicked() {
                        if let Err(e) = crate::sys::reveal_in_finder(&node.path) {
                            eprintln!("Reveal in finder failed: {e}");
                        }
                    }

                    if !node.is_dir {
                        if ui.button("▶ Open").clicked() {
                            Self::launch_file(&node.path);
                        }
                    } else {
                        if ui.button("🔍 Scan Folder").clicked() {
                            active_tab.analyzing = true;
                            active_tab.analyzer_target = Some(node.path.clone());
                            active_tab.analyzer_result = None;
                            let path = node.path.clone();
                            let (tx, rx) = std::sync::mpsc::channel();
                            self.analyzer_rx = Some(rx);
                            std::thread::spawn(move || {
                                let res = StorageAnalyzer::scan_directory_parallel(&path);
                                let _ = tx.send(res);
                            });
                        }
                    }

                    // ── Auto File Preview ──
                    if !node.is_dir {
                        let ext = node.path.extension()
                            .and_then(|e| e.to_str())
                            .map(|e| e.to_lowercase())
                            .unwrap_or_default();

                        // Image preview
                        if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp") {
                            if let Ok(img) = image::open(&node.path) {
                                let (w, h) = (img.width(), img.height());
                                let rgba = img.to_rgba8();
                                let pixels = rgba.into_raw();
                                let color_img = egui::ColorImage::from_rgba_unmultiplied(
                                    [w as usize, h as usize],
                                    &pixels,
                                );
                                let max_w = ui.available_width().max(60.0).min(200.0);
                                let scale = (max_w / w as f32).min(200.0 / h as f32).min(1.0);
                                let preview_size = egui::Vec2::new(w as f32 * scale, h as f32 * scale);
                                ui.add_space(8.0);
                                ui.separator();
                                ui.label(egui::RichText::new("Preview").strong());
                                let texture = ctx.load_texture("preview_img", color_img, Default::default());
                                ui.add(egui::Image::from_texture(&texture).fit_to_exact_size(preview_size));
                                ui.label(format!("{w} × {h}"));
                            }
                        }

                        // Text preview
                        if matches!(ext.as_str(), "txt" | "rs" | "py" | "js" | "ts" | "toml" | "json" | "md" | "css" | "html" | "xml" | "yaml" | "yml" | "sh" | "bat" | "ini" | "cfg" | "log" | "csv") {
                            if let Ok(content) = std::fs::read_to_string(&node.path) {
                                let lines: Vec<&str> = content.lines().take(30).collect();
                                if !lines.is_empty() {
                                    ui.add_space(8.0);
                                    ui.separator();
                                    ui.label(egui::RichText::new("Preview (first 30 lines)").strong());
                                    egui::ScrollArea::vertical()
                                        .max_height(150.0)
                                        .show(ui, |ui| {
                                            for line in &lines {
                                                ui.label(egui::RichText::new(*line).monospace().size(11.0));
                                            }
                                            if content.lines().count() > 30 {
                                                ui.label(egui::RichText::new("...").italics());
                                            }
                                        });
                                }
                            }
                        }
                    }
                } else {
                    ui.weak("Select a file or folder to view details.");
                }

                ui.add_space(10.0);
                if active_tab.analyzing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Calculating size...");
                    });
                } else if let Some(res) = &active_tab.analyzer_result {
                    ui.separator();
                    ui.heading("Folder Scan Results");
                    ui.label(format!("Target: {}", res.name));
                    ui.label(format!("Total Size: {}", Self::format_size(res.size)));
                    if let Some(children) = &res.children {
                        ui.add_space(4.0);
                        ui.label("Largest subfolders:");
                        let mut sorted_children = children.clone();
                        sorted_children.sort_by(|a, b| b.size.cmp(&a.size));

                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for child in sorted_children.iter().take(5) {
                                ui.label(format!("* {} ({})", child.name, Self::format_size(child.size)));
                            }
                        });
                    }
                }
            });

        // --- MAIN CENTER PANEL: Files Grid/Table ---
        egui::CentralPanel::default().show(ctx, |ui| {
            let active_tab = &mut self.tabs[self.active_tab_idx];

            // Determine if we have search results
            let is_searching = !active_tab.search_query.is_empty();
            if is_searching {
                let result_count = active_tab.search_results.len();
                ui.label(format!("🔍 Search: '{}' — {} results", active_tab.search_query, result_count));
            } else {
                ui.label(format!("📁 {}", active_tab.current_dir.to_string_lossy()));
            }
            ui.separator();
            ui.add_space(4.0);

            // Fetch and sort file nodes
            let display_items: Vec<VNode> = if is_searching {
                active_tab.search_results.clone()
            } else {
                let parsed = ParsedQuery::parse(&active_tab.search_query);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let items: Vec<VNode> = active_tab.items.iter().cloned().collect();
                filter_and_rank(items, &parsed, now)
            };

            if !display_items.is_empty() {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let total_width = ui.available_width().max(400.0);
                    let col_name_w = (total_width * 0.45).max(120.0);
                    let col_size_w = (total_width * 0.15).max(60.0);
                    let col_modified_w = (total_width * 0.22).max(80.0);
                    let col_kind_w = (total_width * 0.18).max(60.0);
                    // Normalize to available width if total exceeds it
                    let raw_total = col_name_w + col_size_w + col_modified_w + col_kind_w;
                    let available = ui.available_width();
                    let (col_name_w, col_size_w, col_modified_w, col_kind_w) = if raw_total > available {
                        let ratio = available / raw_total;
                        (col_name_w * ratio, col_size_w * ratio, col_modified_w * ratio, col_kind_w * ratio)
                    } else {
                        (col_name_w, col_size_w, col_modified_w, col_kind_w)
                    };

                    let mut sort_column = active_tab.sort_column.clone();
                    let mut sort_direction = active_tab.sort_direction.clone();
                    let mut clicked_column: Option<SortColumn> = None;

                    // Column headers
                    ui.horizontal(|ui| {
                        ui.set_height(24.0);

                        // Name header
                        let name_text = if sort_column == SortColumn::Name {
                            if sort_direction == SortDirection::Ascending { "📛 Name ▲" } else { "📛 Name ▼" }
                        } else { "📛 Name" };
                        if ui.add_sized([col_name_w, 20.0], egui::Button::new(name_text).frame(false)).clicked() {
                            clicked_column = Some(SortColumn::Name);
                        }

                        // Size header
                        let size_text = if sort_column == SortColumn::Size {
                            if sort_direction == SortDirection::Ascending { "📦 Size ▲" } else { "📦 Size ▼" }
                        } else { "📦 Size" };
                        if ui.add_sized([col_size_w, 20.0], egui::Button::new(size_text).frame(false)).clicked() {
                            clicked_column = Some(SortColumn::Size);
                        }

                        // Modified header
                        let mod_text = if sort_column == SortColumn::Modified {
                            if sort_direction == SortDirection::Ascending { "📅 Modified ▲" } else { "📅 Modified ▼" }
                        } else { "📅 Modified" };
                        if ui.add_sized([col_modified_w, 20.0], egui::Button::new(mod_text).frame(false)).clicked() {
                            clicked_column = Some(SortColumn::Modified);
                        }

                        // Kind header
                        let kind_text = if sort_column == SortColumn::Name {
                            "🔖 Kind" // not sortable by kind in this phase
                        } else { "🔖 Kind" };
                        ui.add_sized([col_kind_w, 20.0], egui::Label::new(kind_text));
                    });

                    // Process sort click
                    if let Some(col) = clicked_column {
                        if sort_column == col {
                            sort_direction = match sort_direction {
                                SortDirection::Ascending => SortDirection::Descending,
                                SortDirection::Descending => SortDirection::Ascending,
                            };
                        } else {
                            sort_column = col;
                            sort_direction = SortDirection::Ascending;
                        }
                        active_tab.sort_column = sort_column;
                        active_tab.sort_direction = sort_direction;
                    }

                    // Sort items
                    let mut sorted_items = display_items;
                    Self::sort_items(active_tab, &mut sorted_items, &self.dir_sizes);

                    // File rows
                    for node in sorted_items {
                        let is_selected = active_tab.selected_node.as_ref()
                            .map_or(false, |s| s.path == node.path);

                        let icon = Self::icon_for_file(&node);
                        let label_text = format!("{} {}", icon, node.name);

                        ui.horizontal(|ui| {
                            ui.set_height(24.0);

                            // Row background: hover or selected
                            let row_rect = egui::Rect::from_min_size(ui.cursor().min, egui::Vec2::new(col_name_w + col_size_w + col_modified_w + col_kind_w, 24.0));
                            let hover_bg = egui::Color32::from_rgba_unmultiplied(42, 45, 46, 255);
                            let selected_bg = egui::Color32::from_rgb(9, 71, 119);
                            let row_bg = if is_selected { selected_bg }
                                else if ui.rect_contains_pointer(row_rect) { hover_bg }
                                else { egui::Color32::TRANSPARENT };
                            ui.painter().rect_filled(row_rect, egui::Rounding::same(2.0), row_bg);

                            // Name cell
                            let response = ui.add_sized([col_name_w, 22.0], egui::SelectableLabel::new(is_selected, &label_text));
                            if response.clicked() {
                                active_tab.selected_node = Some(node.clone());
                            }
                            if response.double_clicked() {
                                if node.is_dir {
                                    active_tab.search_query.clear();
                                    active_tab.search_results.clear();
                                    active_tab.current_dir = node.path.clone();
                                    active_tab.refresh(provider);
                                } else {
                                    Self::launch_file(&node.path);
                                }
                            }

                            // 3-dot menu on hover
                            let is_hovered = ui.rect_contains_pointer(row_rect);
                            if is_hovered {
                                let dots_resp = ui.add_sized(
                                    [20.0, 20.0],
                                    egui::Button::new("⋯").frame(false),
                                );
                                if dots_resp.clicked() {
                                    // Open context menu programmatically
                                }
                                dots_resp.context_menu(|ui| {
                                    if ui.button("▶ Open").clicked() {
                                        if node.is_dir {
                                            active_tab.search_query.clear();
                                            active_tab.search_results.clear();
                                            active_tab.current_dir = node.path.clone();
                                            active_tab.refresh(provider);
                                        } else {
                                            Self::launch_file(&node.path);
                                        }
                                        ui.close_menu();
                                    }
                                    if ui.button("📂 Reveal in Explorer").clicked() {
                                        let _ = crate::sys::reveal_in_finder(&node.path);
                                        ui.close_menu();
                                    }
                                    if ui.button("📋 Copy Path").clicked() {
                                        ui.output_mut(|o| o.copied_text = node.path.to_string_lossy().to_string());
                                        ui.close_menu();
                                    }
                                    ui.separator();
                                    if ui.button("✏ Rename").clicked() {
                                        ui.close_menu();
                                    }
                                    if ui.button("🗑 Delete").clicked() {
                                        let parent_opt = node.path.parent().map(|p| p.to_path_buf());
                                        self.confirm_delete = Some((node.path.clone(), node.is_dir, if node.is_dir { parent_opt } else { None }));
                                        ui.close_menu();
                                    }
                                });
                            } else {
                                ui.add_space(20.0);
                            }

                            // Also support right-click directly on row
                            let row_response = ui.interact(row_rect, egui::Id::new(format!("row_{}", node.path.display())), egui::Sense::click());
                            row_response.context_menu(|ui| {
                                if ui.button("▶ Open").clicked() {
                                    if node.is_dir {
                                        active_tab.search_query.clear();
                                        active_tab.search_results.clear();
                                        active_tab.current_dir = node.path.clone();
                                        active_tab.refresh(provider);
                                    } else {
                                        Self::launch_file(&node.path);
                                    }
                                    ui.close_menu();
                                }
                                if ui.button("📂 Reveal in Explorer").clicked() {
                                    let _ = crate::sys::reveal_in_finder(&node.path);
                                    ui.close_menu();
                                }
                                if ui.button("📋 Copy Path").clicked() {
                                    ui.output_mut(|o| o.copied_text = node.path.to_string_lossy().to_string());
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("✏ Rename").clicked() {
                                    ui.close_menu();
                                }
                                if ui.button("🗑 Delete").clicked() {
                                    let parent_opt = node.path.parent().map(|p| p.to_path_buf());
                                    self.confirm_delete = Some((node.path.clone(), node.is_dir, if node.is_dir { parent_opt } else { None }));
                                    ui.close_menu();
                                }
                            });

                            // Size cell
                            if node.is_dir {
                                let state = self.dir_sizes.get(&node.path).cloned();
                                match state {
                                    Some(DirectorySizeState::Done(size)) => {
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(Self::format_size(size)));
                                    }
                                    Some(DirectorySizeState::Calculating) => {
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("...").weak()));
                                    }
                                    Some(DirectorySizeState::Failed) => {
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("Error").color(egui::Color32::RED)));
                                    }
                                    None => {
                                        self.dir_sizes.insert(node.path.clone(), DirectorySizeState::Calculating);
                                        let tx = self.dir_size_tx.clone();
                                        let path = node.path.clone();
                                        std::thread::spawn(move || {
                                            let mut size = 0;
                                            let mut stack = vec![path.clone()];
                                            while let Some(curr) = stack.pop() {
                                                if let Ok(entries) = std::fs::read_dir(curr) {
                                                    for entry in entries.flatten() {
                                                        if let Ok(meta) = entry.metadata() {
                                                            if meta.is_dir() {
                                                                stack.push(entry.path());
                                                            } else {
                                                                size += meta.len();
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            let _ = tx.send((path, Ok(size)));
                                        });
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("...").weak()));
                                    }
                                }
                            } else {
                                ui.add_sized([col_size_w, 20.0], egui::Label::new(Self::format_size(node.size)));
                            }

                            // Modified cell
                            ui.add_sized([col_modified_w, 20.0], egui::Label::new(Self::format_timestamp(node.modified_at)));

                            // Kind cell
                            ui.add_sized([col_kind_w, 20.0], egui::Label::new(Self::kind_for_file(&node)));

                            ui.allocate_space(egui::Vec2::ZERO); // consume remaining space
                        });
                    }
                });
            } else if is_searching {
                ui.weak("No matching files found.");
            } else {
                ui.weak("Empty directory.");
            }
        });

        // --- STATUS BAR ---
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            let active_tab = &self.tabs[self.active_tab_idx];
            ui.horizontal(|ui| {
                let item_count = active_tab.items.len();
                let selected = active_tab.selected_node.is_some() as usize;
                ui.label(format!("{} items", item_count));
                ui.separator();
                if selected > 0 {
                    ui.label(format!("{} selected", selected));
                    ui.separator();
                }
                // Directory size
                let dir_size: u64 = active_tab.items.iter().map(|n| n.size).sum();
                if dir_size > 0 {
                    ui.label(Self::format_size(dir_size));
                    ui.separator();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("⚡ {}", self.indexing_status));
                });
            });
        });

        // --- SECONDARY WINDOWS (DETACHED TABS) ---
        let tx = self.tx.clone();
        for (vp_id, tab) in &self.detached_tabs {
            let vp_id = *vp_id;
            let mut tab = tab.clone();
            let provider = LocalFileProvider;
            let tx = tx.clone();

            ctx.show_viewport_immediate(
                vp_id,
                egui::ViewportBuilder::default()
                    .with_title(format!("FerrisExplorer (Detached) - {}", tab.current_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "/".to_string())))
                    .with_inner_size([800.0, 500.0]),
                move |ctx, _| {
                    let mut visuals = egui::Visuals::dark();
                    visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(224, 90, 71));
                    visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(224, 90, 71));
                    ctx.set_visuals(visuals);

                    egui::TopBottomPanel::top("detached_top").show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(format!("Path: {}", tab.current_dir.to_string_lossy()));

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("Merge Back").clicked() {
                                    let _ = tx.send(ViewportMessage::Remerge(tab.clone()));
                                    let _ = tx.send(ViewportMessage::Close(vp_id));
                                }

                                if ui.add(egui::TextEdit::singleline(&mut tab.search_query).desired_width(120.0)).changed() {
                                    let _ = tx.send(ViewportMessage::UpdateTab(vp_id, tab.clone()));
                                }
                            });
                        });
                    });

                    egui::CentralPanel::default().show(ctx, |ui| {
                        let filtered: Vec<VNode> = tab.items.iter()
                            .filter(|n| QueryCompiler::fuzzy_match(&n.name, &tab.search_query))
                            .cloned()
                            .collect();

                        if filtered.is_empty() {
                            ui.weak("No files found.");
                        } else {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                let available = ui.available_width().max(300.0);
                                let col_name_w = (available * 0.55).max(120.0);
                                let col_size_w = (available * 0.20).max(60.0);
                                let col_modified_w = (available * 0.25).max(80.0);
                                let raw_total = col_name_w + col_size_w + col_modified_w;
                                let avail = ui.available_width();
                                let (col_name_w, col_size_w, col_modified_w) = if raw_total > avail {
                                    let ratio = avail / raw_total;
                                    (col_name_w * ratio, col_size_w * ratio, col_modified_w * ratio)
                                } else {
                                    (col_name_w, col_size_w, col_modified_w)
                                };

                                egui::Grid::new("detached_grid")
                                    .num_columns(3)
                                    .spacing([20.0, 8.0])
                                    .striped(true)
                                    .show(ui, |ui| {
                                        ui.add_sized([col_name_w, 20.0], egui::Label::new(egui::RichText::new("📛 Name").strong()));
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("📦 Size").strong()));
                                        ui.add_sized([col_modified_w, 20.0], egui::Label::new(egui::RichText::new("📅 Modified").strong()));
                                        ui.end_row();

                                        for node in filtered {
                                            let icon = if node.is_dir { "📁" } else { "📄" };
                                            let label_text = format!("{} {}", icon, node.name);

                                            let response = ui.add_sized([col_name_w, 20.0], egui::SelectableLabel::new(false, &label_text));
                                            if response.double_clicked() {
                                                if node.is_dir {
                                                    tab.current_dir = node.path.clone();
                                                    if let Ok(nodes) = futures::executor::block_on(provider.read_dir(&tab.current_dir)) {
                                                        tab.items = nodes;
                                                    }
                                                    let _ = tx.send(ViewportMessage::UpdateTab(vp_id, tab.clone()));
                                                } else {
                                                    FerrisExplorerApp::launch_file(&node.path);
                                                }
                                            }

                                            let size_str = if node.is_dir {
                                                if node.size > 0 {
                                                    FerrisExplorerApp::format_size(node.size)
                                                } else {
                                                    "-".to_string()
                                                }
                                            } else {
                                                FerrisExplorerApp::format_size(node.size)
                                            };
                                            ui.add_sized([col_size_w, 20.0], egui::Label::new(size_str));

                                            ui.add_sized([col_modified_w, 20.0], egui::Label::new(FerrisExplorerApp::format_timestamp(node.modified_at)));

                                            ui.end_row();
                                        }
                                    });
                            });
                        }
                    });

                    if ctx.input(|i| i.viewport().close_requested()) {
                        let _ = tx.send(ViewportMessage::Close(vp_id));
                    }
                }
            );
        }

        if self.show_space_hoggers {
            let mut open = self.show_space_hoggers;
            let provider = LocalFileProvider;
            egui::Window::new("📊 Space Hoggers Finder")
                .open(&mut open)
                .resizable(true)
                .default_size([700.0, 450.0])
                .show(ctx, |ui| {
                    ui.label("Lists the largest folders using the search index.");
                    ui.add_space(4.0);

                    if ui.button("🔄 Recalculate").clicked() {
                        self.space_hoggers_in_progress = true;
                        self.space_hoggers_error = None;
                        self.space_hoggers_results.clear();

                        let (tx, rx) = std::sync::mpsc::channel();
                        self.space_hogger_rx = Some(rx);

                        std::thread::spawn(move || {
                            let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                            if !db_path.exists() {
                                let _ = tx.send(Err("SQLite index file (.db) does not exist. Please build the index first.".to_string()));
                            } else {
                                let res = DbManager::query_space_hoggers_from_sqlite(&db_path)
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(res);
                            }
                        });
                    }
                    ui.separator();

                    if self.space_hoggers_in_progress {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Analyzing index...");
                        });
                    } else if let Some(err) = &self.space_hoggers_error {
                        ui.colored_label(egui::Color32::RED, format!("Error: {}", err));
                    } else if self.space_hoggers_results.is_empty() {
                        ui.label("No data. Ensure your index is built and click Recalculate.");
                    } else {
                        ui.label("Top Space-Hogging Directories:");
                        ui.add_space(4.0);

                        let total_w = ui.available_width();
                        let min_col = 70.0_f32;
                        let col_size_w = min_col.max(total_w * 0.12);
                        let col_act_w = min_col.max(total_w * 0.10);
                        let col_path_w = (total_w - col_size_w - col_act_w).max(min_col * 3.0);

                        egui::ScrollArea::vertical().show(ui, |ui| {
                            egui::Grid::new("space_hoggers_grid")
                                .num_columns(3)
                                .spacing([15.0, 6.0])
                                .striped(true)
                                .show(ui, |ui| {
                                    ui.add_sized([col_path_w, 20.0], egui::Label::new(egui::RichText::new("Directory Path").strong()));
                                    ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("Size").strong()));
                                    ui.add_sized([col_act_w, 20.0], egui::Label::new(egui::RichText::new("Action").strong()));
                                    ui.end_row();

                                    let results = self.space_hoggers_results.clone();
                                    for (path, size) in results {
                                        ui.add_sized([col_path_w, 20.0], egui::Label::new(path.to_string_lossy().to_string()).truncate());
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(Self::format_size(size)));

                                        ui.allocate_ui_with_layout(
                                            egui::Vec2::new(col_act_w, 20.0),
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                if ui.small_button("Go To").clicked() {
                                                    let active_tab = &mut self.tabs[self.active_tab_idx];
                                                    active_tab.search_query.clear();
                                                    active_tab.search_results.clear();
                                                    active_tab.current_dir = path.clone();
                                                    active_tab.refresh(&provider);
                                                }
                                            }
                                        );
                                        ui.end_row();
                                    }
                                });
                        });
                    }
                });
            self.show_space_hoggers = open;
        }

        // ── GLOBAL SEARCH OVERLAY (Ctrl+P) ──
        if self.show_overlay {
            let overlay_height = ctx.screen_rect().height() * 0.7;
            let overlay_width = ctx.screen_rect().width() * 0.6;

            // Dimmed backdrop
            let backdrop_rect = ctx.screen_rect();
            egui::Area::new(egui::Id::new("overlay_backdrop"))
                .fixed_pos(backdrop_rect.min)
                .interactable(true)
                .show(ctx, |ui| {
                    ui.painter().rect_filled(backdrop_rect, egui::Rounding::ZERO, egui::Color32::from_black_alpha(180));
                });

            // Overlay panel
            let overlay_rect = egui::Rect::from_center_size(
                ctx.screen_rect().center(),
                egui::Vec2::new(overlay_width, overlay_height),
            );

            egui::Area::new(egui::Id::new("search_overlay"))
                .fixed_pos(overlay_rect.min)
                .interactable(true)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style())
                        .fill(egui::Color32::from_rgb(37, 37, 38))
                        .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(60, 60, 60)))
                        .show(ui, |ui| {
                            ui.set_min_size(egui::Vec2::new(overlay_width, overlay_height));

                            // Search input
                            ui.add_space(12.0);
                            let search_resp = ui.add_sized(
                                [overlay_width - 24.0, 36.0],
                                egui::TextEdit::singleline(&mut self.overlay_query)
                                    .hint_text("Search all files and folders...")
                                    .font(egui::TextStyle::Body)
                                    .desired_width(f32::INFINITY)
                                    .id(egui::Id::new("overlay_search_input")),
                            );
                            ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("overlay_search_input")));

                            // Search on type
                            if !self.overlay_query.is_empty() {
                                let p = ParsedQuery::parse(&self.overlay_query);
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                if db_path.exists() {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    if let Ok(res) = DbManager::query_disk_index(&db_path, &p) {
                                        let results = filter_and_rank(res, &p, now);
                                        self.overlay_results = results;
                                    }
                                }
                            }

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(4.0);

                            let result_count = self.overlay_results.len();

                            if self.overlay_query.is_empty() {
                                // Show recent searches when empty
                                ui.label(egui::RichText::new("Recent searches:").strong());
                                ui.add_space(4.0);
                                for hist in self.search_history.iter().take(8) {
                                    if ui.selectable_label(false, format!("🕐  {hist}")).clicked() {
                                        self.overlay_query = hist.clone();
                                    }
                                }
                                if self.search_history.is_empty() {
                                    ui.weak("No recent searches. Start typing to search all indexed files.");
                                }
                            } else if result_count == 0 {
                                ui.weak("No results found.");
                            } else {
                                // Results header
                                ui.label(format!("{} results", result_count));
                                ui.add_space(4.0);

                                // Clamp selected index
                                if self.overlay_selected_idx >= result_count {
                                    self.overlay_selected_idx = result_count.saturating_sub(1);
                                }

                                // Keyboard navigation in overlay
                                if search_resp.changed() {
                                    self.overlay_selected_idx = 0;
                                }
                                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                                    self.overlay_selected_idx = (self.overlay_selected_idx + 1).min(result_count - 1);
                                }
                                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                                    self.overlay_selected_idx = self.overlay_selected_idx.saturating_sub(1);
                                }
                                if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
                                    if let Some(node) = self.overlay_results.get(self.overlay_selected_idx) {
                                        if node.is_dir {
                                            let active_tab = &mut self.tabs[self.active_tab_idx];
                                            active_tab.current_dir = node.path.clone();
                                            active_tab.refresh(&LocalFileProvider);
                                        } else {
                                            Self::launch_file(&node.path);
                                        }
                                        self.show_overlay = false;
                                    }
                                }

                                // Scrollable results
                                let result_height = (overlay_height - 160.0).max(100.0);
                                egui::ScrollArea::vertical()
                                    .max_height(result_height)
                                    .show(ui, |ui| {
                                        for (idx, node) in self.overlay_results.iter().enumerate() {
                                            let is_selected = idx == self.overlay_selected_idx;
                                            let icon = Self::icon_for_file(node);
                                            let selected_bg = egui::Color32::from_rgb(9, 71, 119);

                                            let row_rect = egui::Rect::from_min_size(
                                                ui.cursor().min,
                                                egui::Vec2::new(overlay_width - 24.0, 28.0),
                                            );

                                            let bg = if is_selected { selected_bg } else { egui::Color32::TRANSPARENT };
                                            ui.painter().rect_filled(row_rect, egui::Rounding::same(2.0), bg);

                                            ui.horizontal(|ui| {
                                                ui.set_height(28.0);
                                                let label = format!("{}  {}  ·  {}  ·  {}",
                                                    icon,
                                                    node.name,
                                                    Self::format_size(node.size),
                                                    node.path.to_string_lossy(),
                                                );
                                                if ui.selectable_label(is_selected, &label).clicked() {
                                                    self.overlay_selected_idx = idx;
                                                    if node.is_dir {
                                                        let active_tab = &mut self.tabs[self.active_tab_idx];
                                                        active_tab.current_dir = node.path.clone();
                                                        active_tab.refresh(&LocalFileProvider);
                                                        self.show_overlay = false;
                                                    } else {
                                                        Self::launch_file(&node.path);
                                                        self.show_overlay = false;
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
}
