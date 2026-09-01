use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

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
    pub search_cancel: Option<Arc<AtomicBool>>,
    pub search_error: Option<String>,
    pub search_in_flight: bool,

    // Storage analysis state
    pub analyzing: bool,
    pub analyzer_result: Option<TreemapNode>,
    pub analyzer_target: Option<PathBuf>,
    pub analyzer_cancel: Option<Arc<AtomicBool>>,

    /// Set when `list_dir` fails so an unreadable folder is not painted as empty.
    pub listing_error: Option<String>,
    pub listing_in_progress: bool,

    /// Navigation history for Back / Forward. `nav_index` points at the
    /// currently displayed path inside `nav_stack`.
    pub nav_stack: Vec<PathBuf>,
    pub nav_index: usize,
}

impl Tab {
    /// Create a new tab rooted at `dir`, with default sort and empty search.
    pub fn new(dir: PathBuf) -> Self {
        Self {
            id: TabId::next(),
            current_dir: dir.clone(),
            items: Vec::new(),
            selected_nodes: Vec::new(),
            last_selected_path: None,
            search_query: String::new(),
            sort_column: SortColumn::Name,
            sort_direction: SortDirection::Ascending,
            search_results: Vec::new(),
            search_cancel: None,
            search_error: None,
            search_in_flight: false,
            analyzing: false,
            analyzer_result: None,
            analyzer_target: None,
            analyzer_cancel: None,
            listing_error: None,
            listing_in_progress: false,
            nav_stack: vec![dir.clone()],
            nav_index: 0,
        }
    }

    pub fn can_go_back(&self) -> bool {
        self.nav_index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.nav_index + 1 < self.nav_stack.len()
    }

    /// Record `path` as the current location, dropping any forward entries.
    pub fn record_nav(&mut self, path: PathBuf) {
        if self.nav_stack.get(self.nav_index) == Some(&path) {
            return;
        }
        if !self.nav_stack.is_empty() {
            self.nav_stack.truncate(self.nav_index + 1);
        }
        self.nav_stack.push(path);
        self.nav_index = self.nav_stack.len().saturating_sub(1);
    }

    pub fn history_back(&mut self) -> Option<PathBuf> {
        if !self.can_go_back() {
            return None;
        }
        self.nav_index -= 1;
        self.nav_stack.get(self.nav_index).cloned()
    }

    pub fn history_forward(&mut self) -> Option<PathBuf> {
        if !self.can_go_forward() {
            return None;
        }
        self.nav_index += 1;
        self.nav_stack.get(self.nav_index).cloned()
    }

    /// Returns true if the given path is in the selection.
    pub fn is_selected(&self, path: &Path) -> bool {
        self.selected_nodes.iter().any(|n| n.path == path)
    }

    /// Returns true if a search query is active for this tab.
    pub fn is_searching(&self) -> bool {
        !self.search_query.is_empty()
    }

    /// Select every row currently shown in the file list (search hits, not
    /// the whole folder, when a query is active).
    pub fn select_all_visible(&mut self) {
        self.selected_nodes = self.display_items().to_vec();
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

    /// Clear selection, in-flight analysis, and search when the directory changes.
    fn reset_transient_state(&mut self) {
        self.selected_nodes.clear();
        self.last_selected_path = None;
        self.analyzer_result = None;
        self.analyzing = false;
        self.analyzer_target = None;
        self.cancel_search();
        self.cancel_scan();
        self.listing_error = None;
        self.listing_in_progress = true;
        self.items.clear();
    }

    /// Start an asynchronous listing: clear the current rows and wait for
    /// [`Self::apply_listing`]. Used by the UI so a slow mount does not stall
    /// the frame thread.
    pub fn begin_async_listing(&mut self) {
        self.reset_transient_state();
    }

    /// Re-read the current directory from disk, clear selection and analysis.
    pub fn refresh(&mut self, _provider: &LocalFileProvider) {
        self.reset_transient_state();
        self.load_listing_sync();
    }

    pub fn load_listing_sync(&mut self) {
        match crate::core::list_dir(&self.current_dir) {
            Ok(items) => {
                self.items = items;
                self.listing_error = None;
            }
            Err(e) => {
                self.items.clear();
                self.listing_error = Some(e.to_string());
            }
        }
        self.listing_in_progress = false;
    }

    /// Accept a background directory listing if this tab still shows `path`.
    pub fn apply_listing(&mut self, path: &Path, result: Result<Vec<VNode>, String>) -> bool {
        if self.current_dir != path {
            return false;
        }
        match result {
            Ok(items) => {
                self.items = items;
                self.listing_error = None;
            }
            Err(e) => {
                self.items.clear();
                self.listing_error = Some(e);
            }
        }
        self.listing_in_progress = false;
        true
    }

    pub fn apply_search_update(
        &mut self,
        query: &str,
        results: Vec<VNode>,
        error: Option<String>,
        complete: bool,
    ) -> bool {
        if self.search_query != query {
            return false;
        }
        self.search_results = results;
        self.search_error = error;
        if complete {
            self.search_in_flight = false;
        }
        true
    }

    /// Accept a completed folder scan only if this tab is still waiting on
    /// that target. `refresh` / `navigate_to` clear `analyzer_target` so a
    /// late result cannot paint onto a different directory.
    pub fn apply_scan_result(&mut self, target: &Path, result: TreemapNode) -> bool {
        if !self.analyzing || self.analyzer_target.as_deref() != Some(target) {
            return false;
        }
        self.analyzer_result = Some(result);
        self.analyzing = false;
        true
    }

    /// Cancel any running background search and clear results.
    pub fn cancel_search(&mut self) {
        self.search_results.clear();
        self.search_error = None;
        self.search_in_flight = false;
        if let Some(cancel) = &self.search_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.search_cancel = None;
    }

    /// Signal the in-flight folder scan (if any) to stop. Does not wait.
    pub fn cancel_scan(&mut self) {
        if let Some(cancel) = &self.analyzer_cancel {
            cancel.store(true, Ordering::Relaxed);
        }
        self.analyzer_cancel = None;
    }

    /// Cancel background work owned by this tab. Called when the tab is closed.
    /// Not implemented as `Drop`: `Tab` is cloned when a detached window merges
    /// back, and dropping the clone must not cancel the surviving tab's work.
    pub fn shutdown(&mut self) {
        self.cancel_search();
        self.cancel_scan();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::LocalFileProvider;
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };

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
    fn select_all_visible_uses_search_results_not_the_full_listing() {
        let mut tab = tab_with(3);
        tab.search_query = "f1".to_string();
        tab.search_results = vec![node("f1")];
        tab.select_all_visible();
        assert_eq!(tab.selected_nodes.len(), 1);
        assert_eq!(tab.selected_nodes[0].name, "f1");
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

        assert!(tab.apply_search_update("main", vec![node("main.rs")], None, true));
        assert_eq!(tab.search_results.len(), 1);
    }

    #[test]
    fn search_results_for_a_superseded_query_are_discarded() {
        let mut tab = tab_with(0);
        tab.search_query = "newer".to_string();
        tab.search_results = vec![node("kept.rs")];

        // A crawl for the previous query finishes after the user retyped.
        assert!(!tab.apply_search_update("older", vec![node("stale.rs")], None, true));
        assert_eq!(tab.search_results.len(), 1);
        assert_eq!(tab.search_results[0].name, "kept.rs");
    }

    #[test]
    fn scan_result_is_applied_for_the_directory_still_being_shown() {
        let target = PathBuf::from("/tmp/scanned");
        let mut tab = Tab::new(target.clone());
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
    fn scan_result_is_discarded_after_navigate_to() {
        let tmp = crate::testutil::TempDir::new("scan_nav");
        let from = tmp.dir("from");
        let to = tmp.dir("to");
        let mut tab = Tab::new(from.clone());
        tab.refresh(&LocalFileProvider);
        tab.analyzing = true;
        tab.analyzer_target = Some(from.clone());

        tab.search_query.clear();
        tab.search_results.clear();
        tab.search_error = None;
        tab.current_dir = to;
        tab.begin_async_listing();

        assert!(
            !tab.apply_scan_result(&from, treemap("from", 42)),
            "a scan for the previous directory must not land after navigating away"
        );
        assert!(tab.analyzer_result.is_none());
        assert!(!tab.analyzing);
        assert!(tab.analyzer_target.is_none());
    }

    #[test]
    fn refresh_on_a_missing_directory_records_an_error() {
        let tmp = crate::testutil::TempDir::new("missing_list");
        let mut tab = Tab::new(tmp.path().join("nope"));
        tab.refresh(&LocalFileProvider);
        assert!(tab.items.is_empty());
        assert!(tab.listing_error.is_some());
        assert!(!tab.listing_in_progress);
    }

    #[test]
    fn apply_listing_for_a_stale_path_is_discarded() {
        let mut tab = Tab::new(PathBuf::from("/tmp/now"));
        tab.listing_in_progress = true;
        assert!(!tab.apply_listing(Path::new("/tmp/old"), Ok(vec![node("stale")])));
        assert!(tab.items.is_empty());
        assert!(tab.listing_in_progress);
    }

    #[test]
    fn apply_listing_records_an_error_instead_of_an_empty_folder() {
        let mut tab = Tab::new(PathBuf::from("/tmp/now"));
        tab.listing_in_progress = true;
        assert!(tab.apply_listing(Path::new("/tmp/now"), Err("permission denied".into())));
        assert!(tab.items.is_empty());
        assert_eq!(tab.listing_error.as_deref(), Some("permission denied"));
        assert!(!tab.listing_in_progress);
    }

    #[test]
    fn shutdown_signals_search_and_scan_workers() {
        let search = Arc::new(AtomicBool::new(false));
        let scan = Arc::new(AtomicBool::new(false));
        let mut tab = tab_with(0);
        tab.search_cancel = Some(search.clone());
        tab.analyzer_cancel = Some(scan.clone());
        tab.shutdown();
        assert!(search.load(Ordering::Relaxed));
        assert!(scan.load(Ordering::Relaxed));
        assert!(tab.search_cancel.is_none());
        assert!(tab.analyzer_cancel.is_none());
    }

    #[test]
    fn navigation_history_back_and_forward() {
        let mut tab = Tab::new(PathBuf::from("/a"));
        tab.record_nav(PathBuf::from("/a/b"));
        tab.record_nav(PathBuf::from("/a/b/c"));
        assert!(tab.can_go_back());
        assert!(!tab.can_go_forward());
        assert_eq!(tab.history_back(), Some(PathBuf::from("/a/b")));
        assert_eq!(tab.history_back(), Some(PathBuf::from("/a")));
        assert!(!tab.can_go_back());
        assert_eq!(tab.history_forward(), Some(PathBuf::from("/a/b")));
        // Recording a new path drops the forward stack.
        tab.record_nav(PathBuf::from("/other"));
        assert!(!tab.can_go_forward());
        assert_eq!(
            tab.nav_stack.last().map(|p| p.as_path()),
            Some(Path::new("/other"))
        );
    }

    #[test]
    fn record_nav_ignores_the_path_already_showing() {
        let mut tab = Tab::new(PathBuf::from("/a"));
        tab.record_nav(PathBuf::from("/a"));
        assert_eq!(tab.nav_stack.len(), 1);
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
