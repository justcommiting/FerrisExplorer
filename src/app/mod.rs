pub mod background;
pub mod messages;
pub mod persistence;
pub mod workers;

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::app::messages::{DeleteUpdate, ListingUpdate, OverlaySearchUpdate, ViewportMessage};
use crate::app::persistence::IndexStatus;
use crate::app::workers::{
    AnalyzerWorker, DirSizeWorker, DirectorySizeState, IndexWorker, SpaceHoggerWorker,
};
use crate::core::{LocalFileProvider, VNode};
use crate::db::DbManager;
use crate::search::{filter_and_rank, ParsedQuery, SearchUpdate};
use crate::tab::{Tab, TabId};
use crate::ui::panels::PreviewJob;

pub struct FerrisExplorerApp {
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active_tab_idx: usize,
    pub(crate) detached_tabs: Vec<(egui::ViewportId, Tab)>,

    pub(crate) tx: std::sync::mpsc::Sender<ViewportMessage>,
    pub(crate) rx: std::sync::mpsc::Receiver<ViewportMessage>,
    pub(crate) search_tx: std::sync::mpsc::Sender<SearchUpdate>,
    pub(crate) search_rx: std::sync::mpsc::Receiver<SearchUpdate>,
    pub(crate) listing_tx: std::sync::mpsc::Sender<ListingUpdate>,
    pub(crate) listing_rx: std::sync::mpsc::Receiver<ListingUpdate>,
    pub(crate) overlay_tx: std::sync::mpsc::Sender<OverlaySearchUpdate>,
    pub(crate) overlay_rx: std::sync::mpsc::Receiver<OverlaySearchUpdate>,
    pub(crate) overlay_gen: u64,
    pub(crate) delete_rx: Option<std::sync::mpsc::Receiver<DeleteUpdate>>,
    pub(crate) delete_in_progress: bool,

    pub(crate) indexing_status: String,
    pub(crate) indexing_in_progress: bool,
    pub(crate) index_worker: Option<IndexWorker>,

    pub(crate) show_space_hoggers: bool,
    pub(crate) space_hoggers_results: Vec<(PathBuf, u64)>,
    pub(crate) space_hoggers_in_progress: bool,
    pub(crate) space_hoggers_error: Option<String>,
    pub(crate) space_hogger_worker: Option<SpaceHoggerWorker>,

    pub(crate) dir_sizes: HashMap<PathBuf, DirectorySizeState>,
    pub(crate) dir_size_worker: DirSizeWorker,

    /// One entry per in-flight folder scan. A single slot meant starting a
    /// scan in a second tab silently discarded the first tab's.
    pub(crate) analyzer_workers: Vec<AnalyzerWorker>,

    pub(crate) visuals_initialized: bool,

    pub(crate) saved_searches: Vec<String>,
    pub(crate) search_history: Vec<String>,
    pub(crate) show_history: bool,

    pub(crate) confirm_delete: Option<Vec<(PathBuf, bool)>>,

    pub(crate) show_overlay: bool,
    pub(crate) overlay_query: String,
    /// The query `overlay_results` currently answers. The overlay re-queries
    /// the disk index only when this drops out of sync with `overlay_query`
    /// -- otherwise it would rerun the query (and its SQLite round trip)
    /// synchronously on every repaint, including ones with no relevant
    /// change, such as a text cursor blinking.
    pub(crate) overlay_last_query: String,
    pub(crate) overlay_results: Vec<VNode>,
    pub(crate) overlay_selected_idx: usize,
    pub(crate) overlay_in_progress: bool,

    pub(crate) preview_cache: Option<crate::ui::panels::PreviewCache>,
    pub(crate) preview_job: Option<PreviewJob>,
}

impl FerrisExplorerApp {
    pub fn new() -> Self {
        let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        let provider = LocalFileProvider;
        let mut first_tab = Tab::new(current_dir);
        first_tab.refresh(&provider);

        let (tx, rx) = std::sync::mpsc::channel();
        let (search_tx, search_rx) = std::sync::mpsc::channel();
        let (listing_tx, listing_rx) = std::sync::mpsc::channel();
        let (overlay_tx, overlay_rx) = std::sync::mpsc::channel();

        let indexing_status = IndexStatus::compute();

        Self {
            tabs: vec![first_tab],
            active_tab_idx: 0,
            detached_tabs: Vec::new(),

            tx,
            rx,
            search_tx,
            search_rx,
            listing_tx,
            listing_rx,
            overlay_tx,
            overlay_rx,
            overlay_gen: 0,
            delete_rx: None,
            delete_in_progress: false,

            indexing_status,
            indexing_in_progress: false,
            index_worker: None,

            show_space_hoggers: false,
            space_hoggers_results: Vec::new(),
            space_hoggers_in_progress: false,
            space_hoggers_error: None,
            space_hogger_worker: None,

            dir_sizes: HashMap::new(),
            dir_size_worker: DirSizeWorker::new(),

            analyzer_workers: Vec::new(),
            visuals_initialized: false,

            saved_searches: crate::app::persistence::SavedSearchesStore::load(),
            search_history: crate::app::persistence::SearchHistoryStore::load(),
            show_history: false,

            confirm_delete: None,
            show_overlay: false,
            overlay_query: String::new(),
            overlay_last_query: String::new(),
            overlay_results: Vec::new(),
            overlay_selected_idx: 0,
            overlay_in_progress: false,
            preview_cache: None,
            preview_job: None,
        }
    }
}

impl eframe::App for FerrisExplorerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_background_messages();

        if !self.visuals_initialized {
            crate::ui::helpers::apply_theme(ctx);
            self.visuals_initialized = true;
        }

        let provider = &LocalFileProvider;

        self.show_delete_confirmation(ctx);

        self.handle_keyboard_shortcuts(ctx, provider);

        let mut triggered_search = false;

        self.show_tab_bar(ctx, provider);

        self.show_navigation_bar(ctx, provider, &mut triggered_search);

        if triggered_search {
            self.execute_search();
        }

        self.show_status_bar(ctx);

        self.show_sidebar(ctx, provider);

        self.show_details_panel(ctx);

        self.show_file_list(ctx, provider);

        self.show_detached_viewports(ctx);

        self.show_space_hoggers_window(ctx);

        self.show_global_search_overlay(ctx);
    }
}

impl FerrisExplorerApp {
    pub(crate) fn handle_keyboard_shortcuts(
        &mut self,
        ctx: &egui::Context,
        _provider: &LocalFileProvider,
    ) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::P)) {
            self.show_overlay = !self.show_overlay;
            if self.show_overlay {
                self.overlay_query.clear();
                self.overlay_last_query.clear();
                self.overlay_results.clear();
                self.overlay_selected_idx = 0;
            }
        }

        if self.show_overlay
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.show_overlay = false;
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F)) {
            ctx.memory_mut(|mem| mem.request_focus(egui::Id::new("search_input")));
        }

        if self.tabs.len() > 1
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::W))
        {
            self.close_docked_tab(self.active_tab_idx);
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp)) {
            let parent = self.tabs[self.active_tab_idx]
                .current_dir
                .parent()
                .map(|p| p.to_path_buf());
            if let Some(parent) = parent {
                let id = self.tabs[self.active_tab_idx].id;
                self.navigate_tab(id, parent);
            }
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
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

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::A)) {
            self.tabs[self.active_tab_idx].select_all_visible();
        }
    }
}

impl FerrisExplorerApp {
    pub(crate) fn execute_search(&mut self) {
        let tab = &mut self.tabs[self.active_tab_idx];
        tab.cancel_search();

        if tab.search_query.is_empty() {
            return;
        }

        let db = IndexStatus::db_path();
        let mut parsed = ParsedQuery::parse(&tab.search_query);
        // Main-bar search is always scoped to the current folder tree. The
        // global overlay is the entry point for a whole-index query.
        parsed.scope_path = Some(tab.current_dir.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        tab.search_cancel = Some(cancel.clone());
        let tab_id = tab.id;
        let tx = self.search_tx.clone();
        let query_id = tab.search_query.clone();

        let index_ready = db.exists() && !self.indexing_in_progress;
        if index_ready {
            std::thread::spawn(move || {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let outcome = DbManager::query_disk_index(&db, &parsed);
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }
                let update = match outcome {
                    Ok(res) => SearchUpdate {
                        tab: tab_id,
                        query: query_id,
                        results: filter_and_rank(res, &parsed, now),
                        error: None,
                    },
                    Err(e) => SearchUpdate {
                        tab: tab_id,
                        query: query_id,
                        results: Vec::new(),
                        error: Some(e.to_string()),
                    },
                };
                let _ = tx.send(update);
            });
        } else {
            let root = tab.current_dir.clone();
            std::thread::spawn(move || {
                crate::search::walk_dir_search(root, parsed, cancel, tx, tab_id, query_id);
            });
        }
    }

    pub(crate) fn schedule_listing(&mut self, tab_id: TabId) {
        let Some(tab) = self.tab_by_id_mut(tab_id) else {
            return;
        };
        let path = tab.current_dir.clone();
        let tx = self.listing_tx.clone();
        std::thread::spawn(move || {
            let result = crate::core::list_dir(&path).map_err(|e| e.to_string());
            let _ = tx.send(ListingUpdate {
                tab: tab_id,
                path,
                result,
            });
        });
    }

    pub(crate) fn navigate_tab(&mut self, tab_id: TabId, path: std::path::PathBuf) {
        if let Some(tab) = self.tab_by_id_mut(tab_id) {
            tab.search_query.clear();
            tab.search_results.clear();
            tab.search_error = None;
            tab.current_dir = path;
            tab.begin_async_listing();
        }
        self.schedule_listing(tab_id);
    }

    pub(crate) fn close_docked_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.tabs[idx].shutdown();
        self.tabs.remove(idx);
        if self.active_tab_idx >= self.tabs.len() {
            self.active_tab_idx = self.tabs.len().saturating_sub(1);
        }
    }

    pub(crate) fn evict_unused_dir_sizes(&mut self) {
        let mut live = std::collections::HashSet::new();
        for tab in self
            .tabs
            .iter()
            .chain(self.detached_tabs.iter().map(|(_, t)| t))
        {
            for node in tab.items.iter().chain(tab.search_results.iter()) {
                if node.is_dir {
                    live.insert(node.path.clone());
                }
            }
        }
        self.dir_sizes.retain(|path, _| live.contains(path));
    }

    pub(crate) fn request_overlay_search(&mut self) {
        self.overlay_gen = self.overlay_gen.wrapping_add(1);
        let gen = self.overlay_gen;
        let query = self.overlay_query.clone();
        self.overlay_in_progress = !query.is_empty();
        if query.is_empty() {
            self.overlay_results.clear();
            return;
        }
        let db = IndexStatus::db_path();
        let tx = self.overlay_tx.clone();
        std::thread::spawn(move || {
            let parsed = ParsedQuery::parse(&query);
            let results = if db.exists() {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs();
                DbManager::query_disk_index(&db, &parsed)
                    .map(|res| filter_and_rank(res, &parsed, now))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let _ = tx.send(OverlaySearchUpdate {
                gen,
                query,
                results,
            });
        });
    }

    /// Look up a tab by id across both docked and detached tabs.
    pub(crate) fn tab_by_id_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs
            .iter_mut()
            .chain(self.detached_tabs.iter_mut().map(|(_, tab)| tab))
            .find(|tab| tab.id == id)
    }
}

impl FerrisExplorerApp {
    pub(crate) fn start_indexing(&mut self) {
        self.indexing_in_progress = true;
        self.indexing_status = "Starting indexer...".to_string();

        let db = IndexStatus::db_path();
        self.index_worker = Some(IndexWorker::start(&db));
    }

    pub(crate) fn start_space_hogger_scan(&mut self) {
        self.show_space_hoggers = true;
        self.space_hoggers_in_progress = true;
        self.space_hoggers_error = None;
        self.space_hoggers_results.clear();

        self.space_hogger_worker = Some(SpaceHoggerWorker::start());
    }
}
