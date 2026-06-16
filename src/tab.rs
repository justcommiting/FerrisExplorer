use std::path::PathBuf;

use eframe::egui;

use crate::analyzer::TreemapNode;
use crate::core::{FileProvider, LocalFileProvider, VNode};

/// Which column the file list is sorted by.
#[derive(Clone, Debug, PartialEq)]
pub enum SortColumn {
    Name,
    Size,
    Modified,
}

/// Sort direction for the file list columns.
#[derive(Clone, Debug, PartialEq)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// The state of an asynchronous directory-size calculation.
#[derive(Clone, Debug, PartialEq)]
pub enum DirectorySizeState {
    Calculating,
    Done(u64),
    Failed,
}

/// Represents one open tab in the explorer, holding the current directory,
/// its listed items, selection state, search state, and analysis state.
#[derive(Clone, Debug)]
pub struct Tab {
    pub current_dir: PathBuf,
    pub items: Vec<VNode>,
    /// The set of currently selected items (multi-selection).
    pub selected_nodes: Vec<VNode>,
    /// The last item clicked without Shift (anchor for shift-range selection).
    pub last_selected_path: Option<PathBuf>,
    pub search_query: String,

    // Sort state
    pub sort_column: SortColumn,
    pub sort_direction: SortDirection,

    // Search state
    pub search_results: Vec<VNode>,
    pub search_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,

    // Storage analysis state
    pub analyzing: bool,
    pub analyzer_result: Option<TreemapNode>,
    pub analyzer_target: Option<PathBuf>,
}

impl Tab {
    /// Create a new tab rooted at `dir`, with default sort and empty search.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            current_dir: dir,
            items: Vec::new(),
            selected_nodes: Vec::new(),
            last_selected_path: None,
            search_query: String::new(),
            sort_column: SortColumn::Name,
            sort_direction: SortDirection::Ascending,
            search_results: Vec::new(),
            search_cancel: None,
            analyzing: false,
            analyzer_result: None,
            analyzer_target: None,
        }
    }

    /// Returns true if the given path is in the selection.
    pub fn is_selected(&self, path: &PathBuf) -> bool {
        self.selected_nodes.iter().any(|n| &n.path == path)
    }

    /// Returns the single selected node if exactly one is selected.
    pub fn single_selected(&self) -> Option<&VNode> {
        if self.selected_nodes.len() == 1 {
            self.selected_nodes.first()
        } else {
            None
        }
    }

    /// Re-read the current directory from disk, clear selection and analysis.
    pub fn refresh(&mut self, provider: &LocalFileProvider) {
        match futures::executor::block_on(provider.read_dir(&self.current_dir)) {
            Ok(nodes) => self.items = nodes,
            Err(_) => self.items = Vec::new(),
        }
        self.selected_nodes.clear();
        self.last_selected_path = None;
        self.analyzer_result = None;
        self.analyzing = false;

        // Cancel any in-flight search when the directory changes.
        self.cancel_search();
    }

    /// Cancel any running background search and clear results.
    pub fn cancel_search(&mut self) {
        self.search_results.clear();
        if let Some(cancel) = &self.search_cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.search_cancel = None;
    }

    /// Navigate to a new directory: update path, clear search, and refresh.
    pub fn navigate_to(&mut self, path: PathBuf, provider: &LocalFileProvider) {
        self.search_query.clear();
        self.search_results.clear();
        self.current_dir = path;
        self.refresh(provider);
    }
}

/// Messages sent between the main window and detached tab viewports.
pub enum ViewportMessage {
    Remerge(Tab),
    UpdateTab(egui::ViewportId, Tab),
    Close(egui::ViewportId),
}
