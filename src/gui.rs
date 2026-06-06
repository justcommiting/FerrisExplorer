use eframe::egui;
use std::path::{Path, PathBuf};
use crate::core::{LocalFileProvider, FileProvider, VNode};
use crate::search::{QueryCompiler, ParsedQuery, filter_and_rank};
use crate::tab::{Tab, DirectorySizeState, ViewportMessage};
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
    disk_index_active: bool,

    // Compressed Format / In-Memory Cache States
    use_compressed_format: bool,
    compressed_index_cache: Option<Vec<VNode>>,
    loading_cache_in_progress: bool,
    loading_cache_done_rx: Option<std::sync::mpsc::Receiver<Result<Vec<VNode>, String>>>,
    search_needs_update: bool,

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

    // Folder Scanner (fixed timeout bug: use persistent receiver instead of blocking recv_timeout)
    analyzer_rx: Option<std::sync::mpsc::Receiver<TreemapNode>>,

    // One-time visuals setup flag (avoids set_visuals every frame)
    visuals_initialized: bool,

    // Sort state for the file grid
    sort_by_size: bool,
    sort_descending: bool,

    // Saved searches
    saved_searches: Vec<String>,

    // Search history (last 30 queries, persisted)
    search_history: Vec<String>,
    show_history: bool,

    // Confirmation state for destructive operations
    confirm_delete_dir: Option<(PathBuf, PathBuf)>, // (dir_to_delete, parent_to_navigate_to)
}

impl FerrisExplorerApp {
    fn get_indexing_status(use_compressed_format: bool) -> String {
        let home = crate::sys::get_home_dir();
        let path = if use_compressed_format {
            home.join(".ferris_explorer_index.json.gz")
        } else {
            home.join(".ferris_explorer_index.db")
        };

        if path.exists() {
            if let Ok(meta) = std::fs::metadata(&path) {
                format!("Ready ({} KB)", meta.len() / 1024)
            } else {
                "Ready".to_string()
            }
        } else {
            "Not Indexed".to_string()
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
            system_search_active: false,
            system_search_query: String::new(),
            system_search_results: Vec::new(),
            system_search_cancel: None,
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
            disk_index_active: false,
            use_compressed_format: true,
            compressed_index_cache: None,
            loading_cache_in_progress: false,
            loading_cache_done_rx: None,
            search_needs_update: false,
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
            sort_by_size: false,
            sort_descending: false,
            saved_searches: Self::load_saved_searches(),
            search_history: Self::load_search_history(),
            show_history: false,
            confirm_delete_dir: None,
        };
        app.indexing_status = Self::get_indexing_status(app.use_compressed_format);

        // Auto-load the compressed index into memory on startup so searches work immediately
        let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
        if gz_path.exists() {
            app.loading_cache_in_progress = true;
            let (tx, rx) = std::sync::mpsc::channel();
            app.loading_cache_done_rx = Some(rx);
            std::thread::spawn(move || {
                let res = DbManager::load_compressed_index(&gz_path)
                    .map_err(|e| e.to_string());
                let _ = tx.send(res);
            });
        }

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
        // Remove duplicate if exists
        if let Some(pos) = history.iter().position(|h| *h == query) {
            history.remove(pos);
        }
        // Add to front
        history.insert(0, query);
        // Keep last 30
        history.truncate(30);
        Self::save_search_history(history);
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

        // Handle incoming system search progressive streams
        while let Ok((query_id, results)) = self.search_rx.try_recv() {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            if active_tab.system_search_query == query_id {
                active_tab.system_search_results = results;
            }
        }

        // Handle completion of compressed index cache loading
        if let Some(rx) = &self.loading_cache_done_rx {
            if let Ok(res) = rx.try_recv() {
                self.loading_cache_in_progress = false;
                self.loading_cache_done_rx = None;
                match res {
                    Ok(nodes) => {
                        self.compressed_index_cache = Some(nodes);
                        let active_tab = &mut self.tabs[self.active_tab_idx];
                        if !active_tab.search_query.is_empty() {
                            let parsed = ParsedQuery::parse(&active_tab.search_query);
                            let now = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs();
                            if let Some(cached_nodes) = &self.compressed_index_cache {
                                let results = filter_and_rank(cached_nodes.clone(), &parsed, now);
                                active_tab.system_search_results = results;
                                active_tab.system_search_query = active_tab.search_query.clone();
                            }
                        }
                    }
                    Err(err) => {
                        self.indexing_status = format!("Load Error: {}", err);
                    }
                }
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

        // Handle completion of folder scanner (persistent receiver, no more 500ms timeout bug)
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
                        for node in &mut tab.system_search_results {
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
                        let fmt_size = if self.use_compressed_format {
                            let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                            std::fs::metadata(&gz_path).map(|m| format!("{} KB", m.len() / 1024)).unwrap_or_default()
                        } else {
                            let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                            std::fs::metadata(&db_path).map(|m| format!("{} KB", m.len() / 1024)).unwrap_or_default()
                        };
                        self.indexing_status = format!("Ready ({} files, {})", count, fmt_size);
                        
                        // Clear the cache since the index has been rebuilt!
                        if self.use_compressed_format {
                            self.compressed_index_cache = None;
                        }
                    }
                    Err(err) => {
                        self.indexing_status = format!("Failed: {}", err);
                    }
                }
            }
        }

        // ── Delete Directory Confirmation Modal ──
        if let Some((ref dir, ref parent)) = self.confirm_delete_dir.clone() {
            let mut open = true;
            egui::Window::new("🗑 Confirm Delete")
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("Are you sure you want to permanently delete:"));
                    ui.label(egui::RichText::new(dir.to_string_lossy().to_string()).strong());
                    ui.label("This action cannot be undone. All files and subfolders will be deleted.");
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        if ui.button("Yes, Delete").clicked() {
                            if let Err(e) = futures::executor::block_on(LocalFileProvider.remove(dir, true)) {
                                eprintln!("Failed to delete directory: {e}");
                            }
                            let active_tab = &mut self.tabs[self.active_tab_idx];
                            active_tab.current_dir = parent.clone();
                            active_tab.refresh(&LocalFileProvider);
                            self.confirm_delete_dir = None;
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_delete_dir = None;
                        }
                    });
                });
            if !open {
                self.confirm_delete_dir = None;
            }
        }

        // Adjust UI visuals to match high-premium theme (dark background + orange accent)
        // Only set on first frame to avoid redundant work every ~60fps
        if !self.visuals_initialized {
            let mut visuals = egui::Visuals::dark();
            visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, egui::Color32::from_rgb(224, 90, 71));
            visuals.widgets.active.bg_stroke = egui::Stroke::new(1.5, egui::Color32::from_rgb(224, 90, 71));
            ctx.set_visuals(visuals);
            self.visuals_initialized = true;
        }

        // Share the provider reference to satisfy disjoint borrows in closures
        let provider = &LocalFileProvider;

        // --- TOP TAB BAR PANEL ---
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

                        // Detach button
                        if ui.small_button("[^]").on_hover_text("Drag tab out (Detach)").clicked() {
                            tab_to_detach = Some(idx);
                        }

                        // Close button
                        if self.tabs.len() > 1 {
                            if ui.small_button("x").clicked() {
                                tab_to_close = Some(idx);
                            }
                        }
                    });
                    ui.add_space(6.0);
                }

                // Add tab button
                if ui.button("[+]").on_hover_text("New Tab").clicked() {
                    let home = crate::sys::get_home_dir();
                    let mut new_tab = Tab {
                        current_dir: home.clone(),
                        items: Vec::new(),
                        selected_node: None,
                        search_query: String::new(),
                        analyzing: false,
                        analyzer_result: None,
                        analyzer_target: None,
                        system_search_active: false,
                        system_search_query: String::new(),
                        system_search_results: Vec::new(),
                        system_search_cancel: None,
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
                            system_search_active: false,
                            system_search_query: String::new(),
                            system_search_results: Vec::new(),
                            system_search_cancel: None,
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

        // --- TOP PANEL: Search & Navigation ---
        egui::TopBottomPanel::top("top_navigation").show(ctx, |ui| {
            let active_tab = &mut self.tabs[self.active_tab_idx];
            ui.horizontal(|ui| {
                ui.style_mut().spacing.item_spacing.x = 8.0;
                
                // Navigate Up button
                if ui.button("[^] Up").clicked() {
                    if let Some(parent) = active_tab.current_dir.parent() {
                        active_tab.current_dir = parent.to_path_buf();
                        active_tab.refresh(provider);
                    }
                }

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
                    
                    if idx > 0 && comp != &components[1] && segment_name != "/" {
                        ui.label(">");
                    }
                    
                    current_build.push(comp);
                    let target_path = current_build.clone();
                    
                    if ui.selectable_label(false, segment_name).clicked() {
                        active_tab.current_dir = target_path;
                        active_tab.refresh(provider);
                        break;
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut trigger_search = false;

                    let search_resp = ui.add(
                        egui::TextEdit::singleline(&mut active_tab.search_query)
                            .hint_text("Search here... (type:pdf size:>1mb modified:<7d)")
                            .desired_width(240.0),
                    );

                    // Save to history on Enter
                    if search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        Self::push_search_history(&mut self.search_history, active_tab.search_query.clone());
                        trigger_search = true;
                    }
                    // Also trigger on Enter while focused
                    if search_resp.changed() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        Self::push_search_history(&mut self.search_history, active_tab.search_query.clone());
                        trigger_search = true;
                    }

                    if search_resp.changed() {
                        trigger_search = true;
                        self.show_history = !active_tab.search_query.is_empty();
                    }

                    // Focus the search box to show history
                    if search_resp.gained_focus() && !active_tab.search_query.is_empty() {
                        self.show_history = true;
                    }

                    // Toggles system background crawler (Fuzzy crawl)
                    if ui.checkbox(&mut active_tab.system_search_active, "System").changed() {
                        if active_tab.system_search_active {
                            self.disk_index_active = false; // mutually exclusive
                        }
                        trigger_search = true;
                    }

                    // Toggles instant SQL pre-indexed query
                    if ui.checkbox(&mut self.disk_index_active, "Disk Index").changed() {
                        if self.disk_index_active {
                            active_tab.system_search_active = true; // active search layout
                        } else {
                            active_tab.system_search_active = false;
                        }
                        trigger_search = true;
                    }

                    if self.search_needs_update {
                        trigger_search = true;
                        self.search_needs_update = false;
                    }

                    if trigger_search {
                        // Cancel previous active search crawler
                        if let Some(cancel) = &active_tab.system_search_cancel {
                            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        active_tab.system_search_cancel = None;

                        if active_tab.system_search_active {
                            let query = active_tab.search_query.clone();
                            if query.is_empty() {
                                active_tab.system_search_results.clear();
                                active_tab.system_search_query.clear();
                            } else if self.disk_index_active {
                                if self.use_compressed_format {
                                    // 1a. Instant filtered + ranked query from in-memory compressed cache
                                    let parsed = ParsedQuery::parse(&query);
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    if let Some(nodes) = &self.compressed_index_cache {
                                        let results = filter_and_rank(nodes.clone(), &parsed, now);
                                        active_tab.system_search_results = results;
                                        active_tab.system_search_query = query;
                                    } else if !self.loading_cache_in_progress {
                                        self.loading_cache_in_progress = true;
                                        let (tx, rx) = std::sync::mpsc::channel();
                                        self.loading_cache_done_rx = Some(rx);
                                        let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                                        std::thread::spawn(move || {
                                            let res = DbManager::load_compressed_index(&gz_path)
                                                .map_err(|e| e.to_string());
                                            let _ = tx.send(res);
                                        });
                                        active_tab.system_search_results.clear();
                                        active_tab.system_search_query = query;
                                    }
                                } else {
                                    // 1b. Instant SQL Query from disk file (no crawler thread needed)
                                    let parsed = ParsedQuery::parse(&query);
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                    if db_path.exists() {
                                        if let Ok(res) = DbManager::query_disk_index(&db_path, &parsed) {
                                            let results = filter_and_rank(res, &parsed, now);
                                            active_tab.system_search_results = results;
                                            active_tab.system_search_query = query;
                                        }
                                    } else {
                                        active_tab.system_search_results = Vec::new();
                                        active_tab.system_search_query = query;
                                    }
                                }
                            } else {
                                // 2. Async System Crawler thread (real-time walk) with parsed query
                                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                                active_tab.system_search_cancel = Some(cancel.clone());
                                active_tab.system_search_query = query.clone();
                                active_tab.system_search_results.clear();

                                let root = active_tab.current_dir.clone();
                                let tx = self.search_tx.clone();
                                let query_id = query.clone();
                                let parsed = ParsedQuery::parse(&query);

                                std::thread::spawn(move || {
                                    crate::search::walk_dir_search(root, parsed, cancel, tx, query_id);
                                });
                            }
                        } else {
                            active_tab.system_search_results.clear();
                            active_tab.system_search_query.clear();
                        }
                    }

                    ui.label("Search:");
                });

                // Auto-complete dropdown from search history
                if self.show_history {
                    let query = active_tab.search_query.to_lowercase();
                    let matches: Vec<String> = self.search_history.iter()
                        .filter(|h| h.to_lowercase().contains(&query))
                        .take(8)
                        .cloned()
                        .collect();
                    if !matches.is_empty() {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            for hist in &matches {
                                if ui.selectable_label(false, format!("🕐 {hist}")).clicked() {
                                    active_tab.search_query = hist.clone();
                                    self.search_needs_update = true;
                                    self.show_history = false;
                                }
                            }
                        });
                    } else {
                        self.show_history = false;
                    }
                }
            });
        });

        // --- LEFT PANEL: Favorites & Settings ---
        egui::SidePanel::left("favorites_panel")
            .resizable(true)
            .default_width(160.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                let active_tab = &mut self.tabs[self.active_tab_idx];
                ui.heading("Favorites");
                ui.separator();
                ui.add_space(4.0);

                let home = crate::sys::get_home_dir();
                let documents = home.join("Documents");
                let downloads = home.join("Downloads");
                let desktop = home.join("Desktop");

                if ui.selectable_label(false, "Home").clicked() {
                    active_tab.current_dir = home;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "Documents").clicked() {
                    active_tab.current_dir = documents;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "Downloads").clicked() {
                    active_tab.current_dir = downloads;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "Desktop").clicked() {
                    active_tab.current_dir = desktop;
                    active_tab.refresh(provider);
                }
                if ui.selectable_label(false, "FerrisExplorer Project").clicked() {
                    active_tab.current_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
                    active_tab.refresh(provider);
                }

                ui.add_space(10.0);
                ui.heading("Drives");
                ui.separator();
                for drive in crate::sys::get_drives() {
                    let name = drive.to_string_lossy().into_owned();
                    if ui.selectable_label(false, &name).clicked() {
                        active_tab.current_dir = drive;
                        active_tab.refresh(provider);
                    }
                }

                ui.add_space(30.0);
                ui.heading("Offline Index");
                ui.separator();
                ui.add_space(4.0);
                ui.weak(format!("Status:\n{}", self.indexing_status));
                ui.add_space(6.0);

                ui.vertical(|ui| {
                    ui.label("Format:");
                    let mut format_changed = false;
                    if ui.radio_value(&mut self.use_compressed_format, true, "Compressed (.json.gz)").changed() {
                        format_changed = true;
                    }
                    if ui.radio_value(&mut self.use_compressed_format, false, "SQLite (.db)").changed() {
                        format_changed = true;
                    }
                    if format_changed {
                        self.indexing_status = Self::get_indexing_status(self.use_compressed_format);
                        if self.disk_index_active {
                            self.search_needs_update = true;
                        }
                    }
                });
                ui.add_space(8.0);

                if self.indexing_in_progress {
                    if ui.button("[Cancel Index]").clicked() {
                        if let Some(cancel) = &self.indexing_cancel_flag {
                            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                    }
                } else {
                    if ui.button("Build Index").clicked() {
                        self.indexing_in_progress = true;
                        self.indexing_status = "Starting indexer...".to_string();
                        
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        self.indexing_cancel_flag = Some(cancel.clone());
                        
                        let (p_tx, p_rx) = std::sync::mpsc::channel();
                        let (d_tx, d_rx) = std::sync::mpsc::channel();
                        
                        self.progress_rx = Some(p_rx);
                        self.done_rx = Some(d_rx);
                        
                        let search_root = active_tab.current_dir.clone();
                        let use_compressed = self.use_compressed_format;
                        
                        std::thread::spawn(move || {
                            let res = if use_compressed {
                                let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                                DbManager::build_compressed_index(&gz_path, &search_root, cancel, p_tx)
                            } else {
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                if db_path.exists() {
                                    if let Err(e) = std::fs::remove_file(&db_path) {
                                        eprintln!("Failed to remove old index file: {e}");
                                    }
                                }
                                DbManager::index_directory_to_sqlite(&db_path, &search_root, cancel, p_tx)
                            }.map_err(|e| e.to_string());
                            let _ = d_tx.send(res);
                        });
                    }

                    if ui.button("Index All Drives").clicked() {
                        self.indexing_in_progress = true;
                        self.indexing_status = "Starting indexer (All Drives)...".to_string();
                        
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        self.indexing_cancel_flag = Some(cancel.clone());
                        
                        let (p_tx, p_rx) = std::sync::mpsc::channel();
                        let (d_tx, d_rx) = std::sync::mpsc::channel();
                        
                        self.progress_rx = Some(p_rx);
                        self.done_rx = Some(d_rx);
                        
                        let roots = crate::sys::get_drives();
                        let use_compressed = self.use_compressed_format;
                        
                        std::thread::spawn(move || {
                            let res = if use_compressed {
                                let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                                DbManager::build_compressed_index_multi(&gz_path, &roots, cancel, p_tx)
                            } else {
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                if db_path.exists() {
                                    if let Err(e) = std::fs::remove_file(&db_path) {
                                        eprintln!("Failed to remove old index file: {e}");
                                    }
                                }
                                DbManager::index_multiple_to_sqlite(&db_path, &roots, cancel, p_tx)
                            }.map_err(|e| e.to_string());
                            let _ = d_tx.send(res);
                        });
                    }

                    if ui.button("Append to Index (All Drives)").clicked() {
                        self.indexing_in_progress = true;
                        self.indexing_status = "Appending to index (All Drives)...".to_string();
                        
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        self.indexing_cancel_flag = Some(cancel.clone());
                        
                        let (p_tx, p_rx) = std::sync::mpsc::channel();
                        let (d_tx, d_rx) = std::sync::mpsc::channel();
                        
                        self.progress_rx = Some(p_rx);
                        self.done_rx = Some(d_rx);
                        
                        let roots = crate::sys::get_drives();
                        let use_compressed = self.use_compressed_format;
                        
                        std::thread::spawn(move || {
                            let res = if use_compressed {
                                let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                                DbManager::append_compressed_index_multi(&gz_path, &roots, cancel, p_tx)
                            } else {
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                DbManager::append_multiple_to_sqlite(&db_path, &roots, cancel, p_tx)
                            }.map_err(|e| e.to_string());
                            let _ = d_tx.send(res);
                        });
                    }
                }

                ui.add_space(15.0);
                ui.separator();
                ui.add_space(4.0);
                if ui.button("📊 Space Hoggers Finder").clicked() {
                    self.show_space_hoggers = true;
                    self.space_hoggers_in_progress = true;
                    self.space_hoggers_error = None;
                    self.space_hoggers_results.clear();
                    
                    let (tx, rx) = std::sync::mpsc::channel();
                    self.space_hogger_rx = Some(rx);
                    
                    let use_compressed = self.use_compressed_format;
                    
                    std::thread::spawn(move || {
                        let res = if use_compressed {
                            let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                            if !gz_path.exists() {
                                Err("Compressed index file (.json.gz) does not exist. Please build the index first.".to_string())
                            } else {
                                DbManager::load_compressed_index(&gz_path)
                                    .map(|nodes| {
                                        let mut dir_sizes = std::collections::HashMap::new();
                                        for node in &nodes {
                                            if !node.is_dir {
                                                if let Some(parent) = node.path.parent() {
                                                    *dir_sizes.entry(parent.to_path_buf()).or_insert(0u64) += node.size;
                                                }
                                            }
                                        }
                                        let mut space_hoggers: Vec<(PathBuf, u64)> = dir_sizes.into_iter().collect();
                                        space_hoggers.sort_by(|a, b| b.1.cmp(&a.1));
                                        space_hoggers.truncate(50);
                                        space_hoggers
                                    })
                                    .map_err(|e| e.to_string())
                            }
                        } else {
                            let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                            if !db_path.exists() {
                                Err("SQLite index file (.db) does not exist. Please build the index first.".to_string())
                            } else {
                                DbManager::query_space_hoggers_from_sqlite(&db_path)
                                    .map_err(|e| e.to_string())
                            }
                        };
                        let _ = tx.send(res);
                    });
                }

                ui.add_space(15.0);
                ui.separator();
                ui.heading("Saved Searches");
                ui.add_space(4.0);
                // Save current search query
                if ui.button("💾 Save Current Search").on_hover_text("Save the current search query for quick access").clicked() {
                    let query = active_tab.search_query.clone();
                    if !query.is_empty() && !self.saved_searches.contains(&query) {
                        self.saved_searches.push(query);
                        Self::save_saved_searches(&self.saved_searches);
                    }
                }
                // List saved searches with click-to-run and delete
                let mut to_remove: Option<usize> = None;
                for (idx, saved) in self.saved_searches.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.selectable_label(false, format!("🔍 {saved}")).clicked() {
                            active_tab.search_query = saved.clone();
                            active_tab.system_search_active = true;
                            self.disk_index_active = false;
                        }
                        if ui.small_button("x").on_hover_text("Remove saved search").clicked() {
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

        // --- RIGHT PANEL: Previews & Disk Analyzer ---
        egui::SidePanel::right("preview_panel")
            .resizable(true)
            .default_width(220.0)
            .show(ctx, |ui| {
                let active_tab = &mut self.tabs[self.active_tab_idx];
                ui.heading("Details & Analyzer");
                ui.separator();
                ui.add_space(6.0);

                // ── Current Directory Info & Reveal ──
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

                if ui.button("🗑 Delete Directory").on_hover_text("Permanently delete the current directory and all its contents").clicked() {
                    if let Some(parent) = active_tab.current_dir.parent() {
                        self.confirm_delete_dir = Some((active_tab.current_dir.clone(), parent.to_path_buf()));
                    }
                }

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                // ── Selected Node Details ──
                if let Some(node) = &active_tab.selected_node {
                    ui.label(format!("Name: {}", node.name));
                    ui.label(format!("Path: {}", node.path.to_string_lossy()));
                    ui.label(format!("Size: {}", Self::format_size(node.size)));
                    ui.label(format!("Type: {}", if node.is_dir { "Directory" } else { "File" }));
                    ui.add_space(8.0);
                    
                    let reveal_label = if cfg!(target_os = "windows") {
                        "Reveal in Explorer"
                    } else if cfg!(target_os = "macos") {
                        "Reveal in Finder"
                    } else {
                        "Reveal in File Manager"
                    };
                    if ui.button(reveal_label).clicked() {
                        if let Err(e) = crate::sys::reveal_in_finder(&node.path) {
                            eprintln!("Reveal in finder failed: {e}");
                        }
                    }
                    ui.add_space(4.0);

                    if !node.is_dir {
                        if ui.button("Launch File").clicked() {
                            Self::launch_file(&node.path);
                        }
                    } else {
                        if ui.button("[Scan Folder]").clicked() {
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
                    
                    ui.add_space(8.0);
                    if ui.button("Delete (Destructive)").clicked() {
                        if let Err(e) = futures::executor::block_on(provider.remove(&node.path, true)) {
                            eprintln!("Failed to delete '{}': {e}", node.path.display());
                        }
                    }

                    // ── File Preview ──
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
            if active_tab.system_search_active && !active_tab.search_query.is_empty() {
                let source_name = if self.disk_index_active { "Disk Index File" } else { "System Live Crawl" };
                ui.heading(format!("Search: '{}' (via {}, Found: {})", active_tab.system_search_query, source_name, active_tab.system_search_results.len()));
            } else {
                ui.heading(format!("Contents: {}", active_tab.current_dir.to_string_lossy()));
            }
            ui.separator();
            ui.add_space(4.0);

            // Fetch file nodes
            let filtered_items: Vec<VNode> = if active_tab.system_search_active && !active_tab.search_query.is_empty() {
                if self.disk_index_active {
                    if self.use_compressed_format {
                        let path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                        if !path.exists() {
                            ui.weak("Compressed index file (.json.gz) has not been built yet.");
                            ui.weak("Please click 'Build Index' in the left sidebar to generate the search cache.");
                            Vec::new()
                        } else if self.loading_cache_in_progress {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Loading index into memory...");
                            });
                            Vec::new()
                        } else {
                            active_tab.system_search_results.clone()
                        }
                    } else {
                        let path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                        if !path.exists() {
                            ui.weak("SQLite index file (.db) has not been built yet.");
                            ui.weak("Please click 'Build Index' in the left sidebar to generate the search cache.");
                            Vec::new()
                        } else {
                            active_tab.system_search_results.clone()
                        }
                    }
                } else {
                    active_tab.system_search_results.clone()
                }
            } else {
                let parsed = ParsedQuery::parse(&active_tab.search_query);
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                let items: Vec<VNode> = active_tab.items.iter().cloned().collect();
                filter_and_rank(items, &parsed, now)
            };
            if !filtered_items.is_empty() {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let total_width = ui.available_width();
                    let min_col = 70.0_f32;
                    let col_size_w = min_col.max(total_width * 0.12);
                    let col_type_w = min_col.max(total_width * 0.10);
                    let col_actions_w = min_col.max(total_width * 0.10);
                    let col_name_w = (total_width - col_size_w - col_type_w - col_actions_w).max(min_col * 1.5);

                    egui::Grid::new("files_grid")
                        .num_columns(4)
                        .spacing([20.0, 8.0])
                        .striped(true)
                        .show(ui, |ui| {
                            ui.add_sized([col_name_w, 20.0], egui::Label::new(egui::RichText::new("Name").strong()));
                            let size_header = if self.sort_by_size {
                                if self.sort_descending { "Size ▼" } else { "Size ▲" }
                            } else {
                                "Size"
                            };
                            if ui.add_sized([col_size_w, 20.0], egui::Button::new(egui::RichText::new(size_header).strong())).clicked() {
                                if self.sort_by_size {
                                    self.sort_descending = !self.sort_descending;
                                } else {
                                    self.sort_by_size = true;
                                    self.sort_descending = true;
                                }
                            }
                            ui.add_sized([col_type_w, 20.0], egui::Label::new(egui::RichText::new("Type").strong()));
                            ui.add_sized([col_actions_w, 20.0], egui::Label::new(egui::RichText::new("Actions").strong()));
                            ui.end_row();

                            // Apply size sorting before rendering
                            let mut sorted_items: Vec<_> = filtered_items.into_iter().collect();
                            if self.sort_by_size {
                                sorted_items.sort_by(|a, b| {
                                    // Get effective size: use dir_sizes for directories, node.size for files
                                    let size_a = if a.is_dir {
                                        match self.dir_sizes.get(&a.path) {
                                            Some(DirectorySizeState::Done(s)) => *s,
                                            _ => 0,
                                        }
                                    } else {
                                        a.size
                                    };
                                    let size_b = if b.is_dir {
                                        match self.dir_sizes.get(&b.path) {
                                            Some(DirectorySizeState::Done(s)) => *s,
                                            _ => 0,
                                        }
                                    } else {
                                        b.size
                                    };
                                    if self.sort_descending {
                                        size_b.cmp(&size_a)
                                    } else {
                                        size_a.cmp(&size_b)
                                    }
                                });
                            }

                            for node in sorted_items {
                                let is_selected = active_tab.selected_node.as_ref()
                                    .map_or(false, |s| s.path == node.path);
                                
                                let prefix = if node.is_dir { "[D] " } else { "[F] " };
                                let label_text = format!("{}{}", prefix, node.name);
                                
                                let response = ui.add_sized([col_name_w, 20.0], egui::SelectableLabel::new(is_selected, &label_text));
                                if response.clicked() {
                                    active_tab.selected_node = Some(node.clone());
                                }
                                if response.double_clicked() {
                                    if node.is_dir {
                                        active_tab.system_search_active = false;
                                        self.disk_index_active = false;
                                        active_tab.search_query.clear();
                                        active_tab.current_dir = node.path.clone();
                                        active_tab.refresh(provider);
                                    } else {
                                        Self::launch_file(&node.path);
                                    }
                                }

                                if node.is_dir {
                                    let state = self.dir_sizes.get(&node.path).cloned();
                                    match state {
                                        Some(DirectorySizeState::Done(size)) => {
                                            ui.add_sized([col_size_w, 20.0], egui::Label::new(Self::format_size(size)));
                                        }
                                        Some(DirectorySizeState::Calculating) => {
                                            ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("[Calculating]").weak()));
                                        }
                                        Some(DirectorySizeState::Failed) => {
                                            ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("[Error]").color(egui::Color32::RED)));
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
                                            ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("[Calculating]").weak()));
                                        }
                                    }
                                } else {
                                    ui.add_sized([col_size_w, 20.0], egui::Label::new(Self::format_size(node.size)));
                                }

                                let type_str = if node.is_dir { "Folder".to_string() } else { "File".to_string() };
                                ui.add_sized([col_type_w, 20.0], egui::Label::new(type_str));

                                ui.allocate_ui_with_layout(
                                    egui::Vec2::new(col_actions_w, 20.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        if node.is_dir {
                                            if ui.small_button("Open").clicked() {
                                                active_tab.system_search_active = false;
                                                self.disk_index_active = false;
                                                active_tab.search_query.clear();
                                                active_tab.current_dir = node.path.clone();
                                                active_tab.refresh(provider);
                                            }
                                        } else {
                                            if ui.small_button("Open").clicked() {
                                                Self::launch_file(&node.path);
                                            }
                                        }
                                    }
                                );

                                ui.end_row();
                            }
                        });
                });
            }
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
                            if ui.button("[^] Up").clicked() {
                                if let Some(parent) = tab.current_dir.parent() {
                                    tab.current_dir = parent.to_path_buf();
                                    if let Ok(nodes) = futures::executor::block_on(provider.read_dir(&tab.current_dir)) {
                                        tab.items = nodes;
                                    }
                                    let _ = tx.send(ViewportMessage::UpdateTab(vp_id, tab.clone()));
                                }
                            }
                            
                            ui.label(format!("Path: {}", tab.current_dir.to_string_lossy()));
                            
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("[Merge Back]").clicked() {
                                    let _ = tx.send(ViewportMessage::Remerge(tab.clone()));
                                    let _ = tx.send(ViewportMessage::Close(vp_id));
                                }
                                
                                ui.label("Search:");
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
                                let total_width = ui.available_width();
                                let min_col = 70.0_f32;
                                let col_size_w = min_col.max(total_width * 0.12);
                                let col_type_w = min_col.max(total_width * 0.10);
                                let col_actions_w = min_col.max(total_width * 0.10);
                                let col_name_w = (total_width - col_size_w - col_type_w - col_actions_w).max(min_col * 1.5);

                                egui::Grid::new("detached_grid")
                                    .num_columns(4)
                                    .spacing([20.0, 8.0])
                                    .striped(true)
                                    .show(ui, |ui| {
                                        ui.add_sized([col_name_w, 20.0], egui::Label::new(egui::RichText::new("Name").strong()));
                                        ui.add_sized([col_size_w, 20.0], egui::Label::new(egui::RichText::new("Size").strong()));
                                        ui.add_sized([col_type_w, 20.0], egui::Label::new(egui::RichText::new("Type").strong()));
                                        ui.add_sized([col_actions_w, 20.0], egui::Label::new(egui::RichText::new("Actions").strong()));
                                        ui.end_row();
                                        
                                        for node in filtered {
                                            let prefix = if node.is_dir { "[D] " } else { "[F] " };
                                            let label_text = format!("{}{}", prefix, node.name);
                                            
                                            let response = ui.add_sized([col_name_w, 20.0], egui::SelectableLabel::new(false, &label_text));
                                            if response.double_clicked() {
                                                if node.is_dir {
                                                    tab.current_dir = node.path.clone();
                                                    if let Ok(nodes) = futures::executor::block_on(provider.read_dir(&tab.current_dir)) {
                                                        tab.items = nodes;
                                                    }
                                                    let _ = tx.send(ViewportMessage::UpdateTab(vp_id, tab.clone()));
                                                } else {
                                                    Self::launch_file(&node.path);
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

                                            let type_str = if node.is_dir { "Folder".to_string() } else { "File".to_string() };
                                            ui.add_sized([col_type_w, 20.0], egui::Label::new(type_str));
                                            
                                            ui.allocate_ui_with_layout(
                                                egui::Vec2::new(col_actions_w, 20.0),
                                                egui::Layout::left_to_right(egui::Align::Center),
                                                |ui| {
                                                    if node.is_dir {
                                                        if ui.small_button("Open").clicked() {
                                                            tab.current_dir = node.path.clone();
                                                            if let Ok(nodes) = futures::executor::block_on(provider.read_dir(&tab.current_dir)) {
                                                                tab.items = nodes;
                                                            }
                                                            let _ = tx.send(ViewportMessage::UpdateTab(vp_id, tab.clone()));
                                                        }
                                                    } else {
                                                        if ui.small_button("Open").clicked() {
                                                            Self::launch_file(&node.path);
                                                        }
                                                    }
                                                }
                                            );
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
            egui::Window::new("Offline Space Hogger Finder 📊")
                .open(&mut open)
                .resizable(true)
                .default_size([700.0, 450.0])
                .show(ctx, |ui| {
                    ui.label("This tool lists the largest folders using metadata from the offline search index.");
                    ui.add_space(4.0);
                    
                    if ui.button("🔄 Recalculate space usage").clicked() {
                        self.space_hoggers_in_progress = true;
                        self.space_hoggers_error = None;
                        self.space_hoggers_results.clear();
                        
                        let (tx, rx) = std::sync::mpsc::channel();
                        self.space_hogger_rx = Some(rx);
                        
                        let use_compressed = self.use_compressed_format;
                        
                        std::thread::spawn(move || {
                            let res = if use_compressed {
                                let gz_path = crate::sys::get_home_dir().join(".ferris_explorer_index.json.gz");
                                if !gz_path.exists() {
                                    Err("Compressed index file (.json.gz) does not exist. Please build the index first.".to_string())
                                } else {
                                    DbManager::load_compressed_index(&gz_path)
                                        .map(|nodes| {
                                            let mut dir_sizes = std::collections::HashMap::new();
                                            for node in &nodes {
                                                if !node.is_dir {
                                                    if let Some(parent) = node.path.parent() {
                                                        *dir_sizes.entry(parent.to_path_buf()).or_insert(0u64) += node.size;
                                                    }
                                                }
                                            }
                                            let mut space_hoggers: Vec<(PathBuf, u64)> = dir_sizes.into_iter().collect();
                                            space_hoggers.sort_by(|a, b| b.1.cmp(&a.1));
                                            space_hoggers.truncate(50);
                                            space_hoggers
                                        })
                                        .map_err(|e| e.to_string())
                                }
                            } else {
                                let db_path = crate::sys::get_home_dir().join(".ferris_explorer_index.db");
                                if !db_path.exists() {
                                    Err("SQLite index file (.db) does not exist. Please build the index first.".to_string())
                                } else {
                                    DbManager::query_space_hoggers_from_sqlite(&db_path)
                                        .map_err(|e| e.to_string())
                                }
                            };
                            let _ = tx.send(res);
                        });
                    }
                    ui.separator();
                    
                    if self.space_hoggers_in_progress {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Analyzing offline index...");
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
                                                    active_tab.system_search_active = false;
                                                    self.disk_index_active = false;
                                                    active_tab.search_query.clear();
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
    }
}
