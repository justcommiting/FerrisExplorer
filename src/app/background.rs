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
                    if let Some(pos) = self.detached_tabs.iter().position(|(id, _)| *id == vp_id) {
                        self.detached_tabs[pos].1.shutdown();
                        self.detached_tabs.remove(pos);
                    }
                }
            }
        }

        while let Ok(update) = self.search_rx.try_recv() {
            if let Some(tab) = self.tab_by_id_mut(update.tab) {
                tab.apply_search_update(
                    &update.query,
                    update.results,
                    update.error,
                    update.complete,
                );
            }
        }

        while let Ok(update) = self.listing_rx.try_recv() {
            if let Some(tab) = self.tab_by_id_mut(update.tab) {
                tab.apply_listing(&update.path, update.result);
            }
        }

        while let Ok(update) = self.overlay_rx.try_recv() {
            if update.gen == self.overlay_gen && update.query == self.overlay_query {
                self.overlay_results = update.results;
                self.overlay_in_progress = false;
            }
        }

        let delete_done = self.delete_rx.as_ref().and_then(|rx| rx.try_recv().ok());
        if let Some(update) = delete_done {
            self.delete_in_progress = false;
            self.delete_rx = None;
            self.confirm_delete = None;
            if let Err(e) = update.result {
                eprintln!("Delete failed: {e}");
            }
            if let Some(tab) = self.tab_by_id_mut(update.tab) {
                tab.selected_nodes.clear();
                tab.last_selected_path = None;
                tab.begin_async_listing();
            }
            self.schedule_listing(update.tab);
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
                        Self::update_node_size(&mut tab.selected_nodes, &path, size);
                    }
                    if let Some(tab) = &mut self.split_tab {
                        Self::update_node_size(&mut tab.items, &path, size);
                        Self::update_node_size(&mut tab.search_results, &path, size);
                        Self::update_node_size(&mut tab.selected_nodes, &path, size);
                    }
                    for (_, tab) in &mut self.detached_tabs {
                        Self::update_node_size(&mut tab.items, &path, size);
                        Self::update_node_size(&mut tab.selected_nodes, &path, size);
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
        let index_done = self.index_worker.as_mut().and_then(|w| w.poll_done());
        if let Some(res) = index_done {
            let ok = res.is_ok();
            match res {
                Ok(count) => {
                    let db = IndexStatus::db_path();
                    let size_str = std::fs::metadata(&db)
                        .map(|m| format!("{} KB", m.len() / 1024))
                        .unwrap_or_default();
                    self.indexing_status = format!("Index ✓ ({} files, {})", count, size_str);
                }
                Err(err) => {
                    self.indexing_status = format!("Index failed: {}", err);
                }
            }
            self.indexing_in_progress = false;
            self.index_worker = None;
            if ok {
                self.start_index_live();
            }
        }

        if let Some(ref mut maintainer) = self.index_maintainer {
            if let Some(ev) = maintainer.poll_status() {
                self.indexing_status = ev.message;
                self.index_syncing = ev.syncing;
            }
        }

        let preview_done = self.preview_job.as_ref().and_then(|job| {
            job.rx
                .try_recv()
                .ok()
                .map(|decoded| (job.path.clone(), decoded))
        });
        if let Some((path, decoded)) = preview_done {
            self.preview_job = None;
            self.preview_cache = Some(crate::ui::panels::PreviewCache::from_decoded(path, decoded));
        }

        while let Ok(info) = self.git_rx.try_recv() {
            self.git_info = info;
        }

        while let Ok(progress) = self.op_rx.try_recv() {
            if let Some(existing) = self.operations.iter_mut().find(|o| o.id == progress.id) {
                *existing = progress.clone();
            } else {
                self.operations.push(progress.clone());
            }
            if progress.done {
                if progress.error.is_none() {
                    let id = self.focused_tab_id();
                    if let Some(tab) = self.tab_by_id_mut(id) {
                        tab.begin_async_listing();
                    }
                    self.schedule_listing(id);
                    if let Some(split) = self.split_tab.as_ref().map(|t| t.id) {
                        if split != id {
                            if let Some(tab) = self.tab_by_id_mut(split) {
                                tab.begin_async_listing();
                            }
                            self.schedule_listing(split);
                        }
                    }
                }
                self.operations.retain(|o| !o.done || o.id == progress.id);
                self.operations.retain(|o| !o.done || o.error.is_some());
            }
        }

        let mut watched = Vec::new();
        while let Ok(dir) = self.watcher.rx.try_recv() {
            watched.push(dir);
        }
        if !watched.is_empty() {
            watched.sort();
            watched.dedup();
            let db = crate::app::persistence::IndexStatus::db_path();
            for dir in &watched {
                self.dir_sizes.remove(dir);
                if db.exists() {
                    let db = db.clone();
                    let dir = dir.clone();
                    std::thread::spawn(move || {
                        let _ = crate::db::DbManager::refresh_directory(&db, &dir);
                    });
                }
                let mut ids = Vec::new();
                for tab in self.tabs.iter().chain(self.split_tab.iter()) {
                    if tab.current_dir == *dir {
                        ids.push(tab.id);
                    }
                }
                for id in ids {
                    if let Some(tab) = self.tab_by_id_mut(id) {
                        tab.begin_async_listing();
                    }
                    self.schedule_listing(id);
                }
            }
        }

        self.evict_unused_dir_sizes();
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
