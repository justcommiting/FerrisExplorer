pub mod background;
pub mod messages;
pub mod persistence;
pub mod workers;

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::app::messages::ViewportMessage;
use crate::app::persistence::IndexStatus;
use crate::app::workers::{
    AnalyzerWorker, DirSizeWorker, DirectorySizeState, IndexWorker, SpaceHoggerWorker,
};
use crate::core::{LocalFileProvider, VNode};
use crate::db::DbManager;
use crate::search::{filter_and_rank, ParsedQuery, SearchUpdate};
use crate::tab::{Tab, TabId};

pub struct FerrisExplorerApp {
    pub(crate) tabs: Vec<Tab>,
    pub(crate) active_tab_idx: usize,
    pub(crate) detached_tabs: Vec<(egui::ViewportId, Tab)>,

    pub(crate) tx: std::sync::mpsc::Sender<ViewportMessage>,
    pub(crate) rx: std::sync::mpsc::Receiver<ViewportMessage>,
    pub(crate) search_tx: std::sync::mpsc::Sender<SearchUpdate>,
    pub(crate) search_rx: std::sync::mpsc::Receiver<SearchUpdate>,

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

    /// Decoded texture / text lines for the currently selected file in the
    /// details panel, keyed by path. `show_file_preview` used to decode the
    /// image and re-read the text file from scratch on every frame the
    /// selection was held.
    pub(crate) preview_cache: Option<crate::ui::panels::PreviewCache>,
}

impl FerrisExplorerApp {
    pub fn new() -> Self {
        let current_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));

        let provider = LocalFileProvider;
        let mut first_tab = Tab::new(current_dir);
        first_tab.refresh(&provider);

        let (tx, rx) = std::sync::mpsc::channel();
        let (search_tx, search_rx) = std::sync::mpsc::channel();

        let indexing_status = IndexStatus::compute();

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
            preview_cache: None,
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
        provider: &LocalFileProvider,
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
            self.tabs.remove(self.active_tab_idx);
            if self.active_tab_idx >= self.tabs.len() {
                self.active_tab_idx = self.tabs.len() - 1;
            }
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp)) {
            let tab = &mut self.tabs[self.active_tab_idx];
            if let Some(parent) = tab.current_dir.parent() {
                tab.navigate_to(parent.to_path_buf(), provider);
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
            let tab = &mut self.tabs[self.active_tab_idx];
            tab.selected_nodes = tab.items.clone();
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
        if parsed.scope_current_dir {
            parsed.scope_path = Some(tab.current_dir.clone());
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        if db.exists() {
            // Run off the UI thread, same as the no-index walk below: this
            // used to call `query_disk_index` inline here, blocking the
            // render thread on a SQLite round trip on *every keystroke*
            // (`show_navigation_bar` triggers a search on every `changed()`
            // event). `SearchUpdate`/`apply_search_results` already discard
            // a result that lands after the query has moved on, so a
            // fast-typing user just gets the last keystroke's answer rather
            // than stalling on every one of them.
            let tab_id = tab.id;
            let tx = self.search_tx.clone();
            let query_id = tab.search_query.clone();
            std::thread::spawn(move || {
                if let Ok(res) = DbManager::query_disk_index(&db, &parsed) {
                    let results = filter_and_rank(res, &parsed, now);
                    let _ = tx.send(SearchUpdate {
                        tab: tab_id,
                        query: query_id,
                        results,
                    });
                }
            });
        } else {
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            tab.search_cancel = Some(cancel.clone());
            let root = tab.current_dir.clone();
            let tab_id = tab.id;
            let tx = self.search_tx.clone();
            let query_id = tab.search_query.clone();
            std::thread::spawn(move || {
                crate::search::walk_dir_search(root, parsed, cancel, tx, tab_id, query_id);
            });
        }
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
