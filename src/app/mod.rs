pub mod actions;
pub mod background;
pub mod messages;
pub mod persistence;
pub mod workers;

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::app::actions::{FileClipboard, PaneFocus, PromptKind};
use crate::app::messages::{DeleteUpdate, ListingUpdate, OverlaySearchUpdate, ViewportMessage};
use crate::app::persistence::{FavoritesStore, IndexStatus, SavedSearch};
use crate::app::workers::{
    AnalyzerWorker, DirSizeWorker, DirectorySizeState, IndexMaintainer, IndexWorker,
    SpaceHoggerWorker,
};
use crate::core::{LocalFileProvider, VNode};
use crate::git::GitInfo;
use crate::ops::OpProgress;
use crate::search::{ParsedQuery, SearchUpdate};
use crate::tab::{Tab, TabId};
use crate::ui::panels::PreviewJob;
use crate::watch::DirWatcher;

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
    pub(crate) index_syncing: bool,
    pub(crate) index_worker: Option<IndexWorker>,
    pub(crate) index_maintainer: Option<IndexMaintainer>,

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

    pub(crate) saved_searches: Vec<SavedSearch>,
    pub(crate) search_history: Vec<String>,
    pub(crate) show_history: bool,
    pub(crate) favorites: Vec<PathBuf>,

    pub(crate) confirm_delete: Option<Vec<(PathBuf, bool)>>,

    pub(crate) show_details: bool,
    pub(crate) show_hidden: bool,
    pub(crate) show_preview_overlay: bool,
    pub(crate) show_command_palette: bool,
    pub(crate) palette_query: String,
    pub(crate) palette_selected: usize,

    pub(crate) split_tab: Option<Tab>,
    pub(crate) focused_pane: PaneFocus,

    pub(crate) editing_location: bool,
    pub(crate) location_text: String,
    pub(crate) prompt: Option<PromptKind>,
    pub(crate) clipboard: Option<FileClipboard>,

    pub(crate) operations: Vec<OpProgress>,
    pub(crate) op_tx: std::sync::mpsc::Sender<OpProgress>,
    pub(crate) op_rx: std::sync::mpsc::Receiver<OpProgress>,

    pub(crate) git_info: Option<GitInfo>,
    pub(crate) git_tx: std::sync::mpsc::Sender<Option<GitInfo>>,
    pub(crate) git_rx: std::sync::mpsc::Receiver<Option<GitInfo>>,

    pub(crate) watcher: DirWatcher,
    pub(crate) watches_dirty: bool,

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
        let (op_tx, op_rx) = std::sync::mpsc::channel();
        let (git_tx, git_rx) = std::sync::mpsc::channel();

        let indexing_status = IndexStatus::compute();

        let mut app = Self {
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
            index_syncing: false,
            index_worker: None,
            index_maintainer: None,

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
            favorites: FavoritesStore::load(),

            confirm_delete: None,
            show_details: true,
            show_hidden: false,
            show_preview_overlay: false,
            show_command_palette: false,
            palette_query: String::new(),
            palette_selected: 0,

            split_tab: None,
            focused_pane: PaneFocus::Primary,

            editing_location: false,
            location_text: String::new(),
            prompt: None,
            clipboard: None,

            operations: Vec::new(),
            op_tx,
            op_rx,

            git_info: None,
            git_tx,
            git_rx,

            watcher: DirWatcher::new(),
            watches_dirty: true,

            show_overlay: false,
            overlay_query: String::new(),
            overlay_last_query: String::new(),
            overlay_results: Vec::new(),
            overlay_selected_idx: 0,
            overlay_in_progress: false,
            preview_cache: None,
            preview_job: None,
        };
        app.request_git_status();
        app
    }
}

impl eframe::App for FerrisExplorerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_background_messages();

        if self.index_maintainer.is_none()
            && !self.indexing_in_progress
            && crate::app::persistence::IndexStatus::db_path().exists()
        {
            self.start_index_live();
        }

        if !self.visuals_initialized {
            crate::ui::helpers::apply_theme(ctx);
            self.visuals_initialized = true;
        }

        let provider = &LocalFileProvider;

        self.show_delete_confirmation(ctx);

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for path in dropped {
            if path.is_dir() {
                self.add_favorite(path);
            }
        }

        self.handle_keyboard_shortcuts(ctx, provider);

        let mut triggered_search = false;

        self.show_tab_bar(ctx, provider);

        self.show_navigation_bar(ctx, provider, &mut triggered_search);

        if triggered_search {
            self.execute_search();
        }

        self.show_status_bar(ctx);

        self.show_sidebar(ctx, provider);

        self.show_split_pane(ctx);

        if self.show_details {
            self.show_details_panel(ctx);
        }

        self.show_file_list(ctx, provider);

        self.show_detached_viewports(ctx);

        self.show_space_hoggers_window(ctx);

        self.show_global_search_overlay(ctx);
        self.show_command_palette(ctx);
        self.show_preview_overlay(ctx);
        self.show_prompt(ctx);

        if self.watches_dirty {
            self.sync_watches();
            self.watches_dirty = false;
        }

        if self.needs_repaint() {
            ctx.request_repaint();
        }
    }
}

impl FerrisExplorerApp {
    fn needs_repaint(&self) -> bool {
        self.indexing_in_progress
            || self.index_syncing
            || self.space_hoggers_in_progress
            || self.delete_in_progress
            || self.overlay_in_progress
            || self.preview_job.is_some()
            || self
                .tabs
                .iter()
                .any(|t| t.listing_in_progress || t.analyzing || t.search_in_flight)
            || self
                .split_tab
                .as_ref()
                .is_some_and(|t| t.listing_in_progress || t.analyzing || t.search_in_flight)
            || self.operations.iter().any(|o| !o.done)
    }

    pub(crate) fn execute_search(&mut self) {
        let tab = &mut self.tabs[self.active_tab_idx];
        tab.cancel_search();

        if tab.search_query.is_empty() {
            return;
        }

        let db = IndexStatus::db_path();
        let mut parsed = ParsedQuery::parse(&tab.search_query);
        // Filter-only queries (`ext:rs`, `size:>1gb`, saved searches) run
        // against the whole index. Free text and `here:` stay in this tree.
        if !parsed.is_index_wide() {
            parsed.scope_path = Some(tab.current_dir.clone());
        }

        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        tab.search_cancel = Some(cancel.clone());
        tab.search_in_flight = true;
        let tab_id = tab.id;
        let tx = self.search_tx.clone();
        let query_id = tab.search_query.clone();

        let index_ready = db.exists() && !self.indexing_in_progress;
        let db_opt = if db.exists() { Some(db) } else { None };
        std::thread::spawn(move || {
            crate::search::run_search(parsed, db_opt, index_ready, cancel, tx, tab_id, query_id);
        });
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
        self.navigate_tab_inner(tab_id, path, true);
    }

    pub(crate) fn navigate_tab_inner(
        &mut self,
        tab_id: TabId,
        path: std::path::PathBuf,
        record_history: bool,
    ) {
        if let Some(tab) = self.tab_by_id_mut(tab_id) {
            tab.search_query.clear();
            tab.search_results.clear();
            tab.search_error = None;
            tab.current_dir = path.clone();
            if record_history {
                tab.record_nav(path);
            }
            tab.begin_async_listing();
        }
        self.schedule_listing(tab_id);
        self.watches_dirty = true;
        self.request_git_status();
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
            .chain(self.split_tab.iter())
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
                crate::db::DbManager::query_disk_index(&db, &parsed)
                    .map(|res| crate::search::filter_and_rank(res, &parsed, now))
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

    /// Look up a tab by id across docked, split, and detached tabs.
    pub(crate) fn tab_by_id_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        if let Some(tab) = self.split_tab.as_mut() {
            if tab.id == id {
                return Some(tab);
            }
        }
        self.tabs
            .iter_mut()
            .chain(self.detached_tabs.iter_mut().map(|(_, tab)| tab))
            .find(|tab| tab.id == id)
    }
}

impl FerrisExplorerApp {
    pub(crate) fn start_indexing(&mut self) {
        self.stop_index_live();
        self.indexing_in_progress = true;
        self.index_syncing = false;
        self.indexing_status = "Starting indexer...".to_string();

        let db = IndexStatus::db_path();
        self.index_worker = Some(IndexWorker::start(&db));
    }

    pub(crate) fn start_index_live(&mut self) {
        if self.indexing_in_progress {
            return;
        }
        let db = IndexStatus::db_path();
        if !db.exists() {
            return;
        }
        self.stop_index_live();
        self.index_syncing = true;
        self.indexing_status = "Syncing index…".to_string();
        self.index_maintainer = Some(IndexMaintainer::start_live(&db));
    }

    pub(crate) fn stop_index_live(&mut self) {
        if let Some(ref worker) = self.index_maintainer {
            worker.cancel();
        }
        self.index_maintainer = None;
        self.index_syncing = false;
    }

    pub(crate) fn start_space_hogger_scan(&mut self) {
        self.show_space_hoggers = true;
        self.space_hoggers_in_progress = true;
        self.space_hoggers_error = None;
        self.space_hoggers_results.clear();

        self.space_hogger_worker = Some(SpaceHoggerWorker::start());
    }
}
