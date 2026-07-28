use std::path::{Path, PathBuf};

use crate::analyzer::TreemapNode;
use crate::core::{LocalFileProvider, VNode};
use crate::sort::{SortColumn, SortDirection};

/// Stable identity for a tab.
///
/// Background work (searching, folder scanning) finishes long after it was
/// requested, by which time the user may have switched, reordered, closed or
/// detached tabs. Results carry the id of the tab that asked for them so they
/// can be routed back to it rather than to whichever tab is active on arrival.
/// The id survives cloning, so a detached tab keeps its identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TabId(u64);

impl TabId {
    fn next() -> Self {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        TabId(COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// Represents one open tab in the explorer, holding the current directory,
/// its listed items, selection state, search state, and analysis state.
#[derive(Clone, Debug)]
pub struct Tab {
    pub id: TabId,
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
            id: TabId::next(),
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

    /// Accept a batch of background search results if they still answer the
    /// query this tab is showing. Returns whether they were applied.
    ///
    /// A crawl keeps running after the user edits the query, so late batches
    /// for a superseded query must be discarded rather than displayed.
    pub fn apply_search_results(&mut self, query: &str, results: Vec<VNode>) -> bool {
        if self.search_query != query {
            return false;
        }
        self.search_results = results;
        true
    }

    /// Accept a completed folder scan if this tab is still pointed at the
    /// directory that was scanned. Returns whether it was applied.
    pub fn apply_scan_result(&mut self, target: &Path, result: TreemapNode) -> bool {
        if self.analyzer_target.as_deref() != Some(target) {
            return false;
        }
        self.analyzer_result = Some(result);
        self.analyzing = false;
        true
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

    fn treemap(name: &str, size: u64) -> TreemapNode {
        TreemapNode {
            name: name.to_string(),
            path: PathBuf::from("/tmp").join(name),
            size,
            is_dir: true,
            children: None,
        }
    }

    #[test]
    fn tab_ids_are_unique_and_survive_cloning() {
        let a = Tab::new(PathBuf::from("/tmp"));
        let b = Tab::new(PathBuf::from("/tmp"));
        assert_ne!(a.id, b.id);
        // A detached tab is a clone, and must keep its identity so results
        // still route back to it.
        assert_eq!(a.clone().id, a.id);
    }

    #[test]
    fn search_results_are_applied_when_they_answer_the_current_query() {
        let mut tab = tab_with(0);
        tab.search_query = "main".to_string();

        assert!(tab.apply_search_results("main", vec![node("main.rs")]));
        assert_eq!(tab.search_results.len(), 1);
    }

    #[test]
    fn search_results_for_a_superseded_query_are_discarded() {
        let mut tab = tab_with(0);
        tab.search_query = "newer".to_string();
        tab.search_results = vec![node("kept.rs")];

        // A crawl for the previous query finishes after the user retyped.
        assert!(!tab.apply_search_results("older", vec![node("stale.rs")]));
        assert_eq!(tab.search_results.len(), 1);
        assert_eq!(tab.search_results[0].name, "kept.rs");
    }

    #[test]
    fn scan_result_is_applied_for_the_directory_still_being_shown() {
        let mut tab = tab_with(0);
        let target = PathBuf::from("/tmp/scanned");
        tab.analyzing = true;
        tab.analyzer_target = Some(target.clone());

        assert!(tab.apply_scan_result(&target, treemap("scanned", 42)));
        assert!(!tab.analyzing);
        assert_eq!(tab.analyzer_result.expect("result").size, 42);
    }

    #[test]
    fn scan_result_for_a_different_directory_is_discarded() {
        let mut tab = tab_with(0);
        tab.analyzing = true;
        tab.analyzer_target = Some(PathBuf::from("/tmp/now_showing"));

        // The scan the user started before navigating away finally lands.
        assert!(!tab.apply_scan_result(Path::new("/tmp/old"), treemap("old", 42)));
        assert!(tab.analyzer_result.is_none());
        // Still waiting on the scan it actually cares about.
        assert!(tab.analyzing);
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
