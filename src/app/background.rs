use std::path::PathBuf;

use crate::app::messages::ViewportMessage;
use crate::app::persistence::IndexStatus;
use crate::app::workers::DirectorySizeState;
use crate::app::FerrisExplorerApp;
use crate::core::{LocalFileProvider, VNode};

impl FerrisExplorerApp {
    pub fn process_background_messages(&mut self) {
        // Viewport messages (tab merge/update/close)
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                ViewportMessage::Remerge(mut tab) => {
                    tab.refresh(&LocalFileProvider);
                    self.tabs.push(*tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }
                ViewportMessage::Close(vp_id) => {
                    self.detached_tabs.retain(|(id, _)| *id != vp_id);
                }
            }
        }

        // Progressive search results, delivered to the tab that asked for them.
        while let Ok(update) = self.search_rx.try_recv() {
            if let Some(tab) = self.tab_by_id_mut(update.tab) {
                tab.apply_search_results(&update.query, update.results);
            }
        }

        // Space hogger completion
        if let Some(ref mut worker) = self.space_hogger_worker {
            if let Some(res) = worker.poll() {
                match res {
                    Ok(results) => self.space_hoggers_results = results,
                    Err(err) => self.space_hoggers_error = Some(err),
                }
                self.space_hoggers_in_progress = false;
            }
        }

        // Folder scanner completion, delivered to the tab that started the scan.
        let mut finished_scans = Vec::new();
        self.analyzer_workers
            .retain_mut(|worker| match worker.poll() {
                Some(result) => {
                    finished_scans.push((worker.tab, worker.target.clone(), result));
                    false
                }
                None => true,
            });
        for (tab_id, target, result) in finished_scans {
            if let Some(tab) = self.tab_by_id_mut(tab_id) {
                tab.apply_scan_result(&target, result);
            }
        }

        // Directory size results
        while let Ok((path, res)) = self.dir_size_worker.rx.try_recv() {
            match res {
                Ok(size) => {
                    self.dir_sizes
                        .insert(path.clone(), DirectorySizeState::Done(size));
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
        if let Some(ref mut worker) = self.index_worker {
            while let Some(count) = worker.poll_progress() {
                self.indexing_status = format!("Indexing: {} files...", count);
            }
        }

        // Indexer completion
        if let Some(ref mut worker) = self.index_worker {
            if let Some(res) = worker.poll_done() {
                match res {
                    Ok(count) => {
                        let db = IndexStatus::db_path();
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
                self.indexing_in_progress = false;
                self.index_worker = None;
            }
        }
    }

    fn update_node_size(nodes: &mut [VNode], path: &PathBuf, size: u64) {
        for node in nodes.iter_mut() {
            if node.is_dir && node.path == *path {
                node.size = size;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::app::workers::SpaceHoggerWorker;
    use crate::app::FerrisExplorerApp;
    use std::sync::mpsc;

    /// `start_space_hogger_scan` sets `space_hoggers_in_progress = true` so
    /// the overlay shows "Analysing index...". Nothing else in the codebase
    /// ever set it back to `false`, so once a scan completed the overlay was
    /// stuck showing the spinner forever, even though `space_hoggers_results`
    /// (or `_error`) had already been populated.
    #[test]
    fn space_hogger_completion_clears_the_in_progress_flag() {
        let mut app = FerrisExplorerApp::new();
        app.space_hoggers_in_progress = true;

        let (tx, rx) = mpsc::channel();
        tx.send(Ok(vec![])).unwrap();
        app.space_hogger_worker = Some(SpaceHoggerWorker { rx: Some(rx) });

        app.process_background_messages();

        assert!(!app.space_hoggers_in_progress);
    }

    #[test]
    fn space_hogger_error_also_clears_the_in_progress_flag() {
        let mut app = FerrisExplorerApp::new();
        app.space_hoggers_in_progress = true;

        let (tx, rx) = mpsc::channel();
        tx.send(Err("no index".to_string())).unwrap();
        app.space_hogger_worker = Some(SpaceHoggerWorker { rx: Some(rx) });

        app.process_background_messages();

        assert!(!app.space_hoggers_in_progress);
    }
}
