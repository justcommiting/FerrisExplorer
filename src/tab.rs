use std::path::{Path, PathBuf};

use crate::analyzer::TreemapNode;
use crate::core::{LocalFileProvider, VNode};
use crate::sort::{SortColumn, SortDirection};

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
    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected_nodes.iter().any(|n| n.path == path)
    }

    /// Returns true if a search query is active for this tab.
    pub fn is_searching(&self) -> bool {
        !self.search_query.is_empty()
    }

    /// The rows the file list should render: the search results when a query
    /// is active, otherwise the complete directory listing.
    ///
    /// The directory listing is returned in full — it must not be passed
    /// through the search ranker, which caps results at 200 and would hide
    /// entries in large directories.
    pub fn display_items(&self) -> &[VNode] {
        if self.is_searching() {
            &self.search_results
        } else {
            &self.items
        }
    }

    /// Returns the single selected node if exactly one is selected.
    #[allow(dead_code)]
    pub fn single_selected(&self) -> Option<&VNode> {
        if self.selected_nodes.len() == 1 {
            self.selected_nodes.first()
        } else {
            None
        }
    }

    /// Re-read the current directory from disk, clear selection and analysis.
    ///
    /// `provider` is accepted so call sites keep reading as provider-driven,
    /// but the local listing runs synchronously: this is called from the UI
    /// thread, so spinning up an executor to await it bought nothing.
    pub fn refresh(&mut self, _provider: &LocalFileProvider) {
        self.items = crate::core::list_dir(&self.current_dir).unwrap_or_default();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str) -> VNode {
        VNode {
            name: name.to_string(),
            path: PathBuf::from("/tmp").join(name),
            size: 0,
            is_dir: false,
            is_symlink: false,
            modified_at: 0,
            created_at: 0,
            readonly: false,
            mime_type: String::new(),
        }
    }

    fn tab_with(items: usize) -> Tab {
        let mut tab = Tab::new(PathBuf::from("/tmp"));
        tab.items = (0..items).map(|i| node(&format!("f{i}"))).collect();
        tab
    }

    #[test]
    fn display_items_never_truncates_a_directory_listing() {
        // Regression: the listing used to be pushed through `filter_and_rank`,
        // whose 200-result cap silently hid entries in large directories.
        let tab = tab_with(500);
        assert_eq!(tab.display_items().len(), 500);
    }

    #[test]
    fn display_items_switches_to_search_results_when_querying() {
        let mut tab = tab_with(3);
        assert_eq!(tab.display_items().len(), 3);

        tab.search_query = "f1".to_string();
        tab.search_results = vec![node("f1")];
        assert!(tab.is_searching());
        assert_eq!(tab.display_items().len(), 1);
        assert_eq!(tab.display_items()[0].name, "f1");
    }

    #[test]
    fn display_items_shows_no_results_for_a_query_that_matched_nothing() {
        let mut tab = tab_with(3);
        tab.search_query = "nothing".to_string();
        assert!(tab.display_items().is_empty());
    }

    #[test]
    fn is_selected_matches_by_path() {
        let mut tab = tab_with(2);
        tab.selected_nodes = vec![node("f0")];
        assert!(tab.is_selected(&PathBuf::from("/tmp/f0")));
        assert!(!tab.is_selected(&PathBuf::from("/tmp/f1")));
    }

    #[test]
    fn cancel_search_clears_results_and_signals_the_worker() {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut tab = tab_with(1);
        tab.search_results = vec![node("f0")];
        tab.search_cancel = Some(flag.clone());

        tab.cancel_search();

        assert!(tab.search_results.is_empty());
        assert!(tab.search_cancel.is_none());
        assert!(flag.load(std::sync::atomic::Ordering::Relaxed));
    }
}
