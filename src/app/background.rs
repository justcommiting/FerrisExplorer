use std::path::PathBuf;

use crate::core::{LocalFileProvider, VNode};
use crate::app::persistence::IndexStatus;
use crate::app::workers::DirectorySizeState;
use crate::app::messages::ViewportMessage;
use crate::app::FerrisExplorerApp;

impl FerrisExplorerApp {
    pub fn process_background_messages(&mut self) {
        // Viewport messages (tab merge/update/close)
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                ViewportMessage::Remerge(mut tab) => {
                    tab.refresh(&LocalFileProvider);
                    self.tabs.push(tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }
                ViewportMessage::UpdateTab(vp_id, updated_tab) => {
                    if let Some(pos) =
                        self.detached_tabs.iter().position(|(id, _)| *id == vp_id)
                    {
                        self.detached_tabs[pos].1 = updated_tab;
                    }
                }
                ViewportMessage::Close(vp_id) => {
                    self.detached_tabs.retain(|(id, _)| *id != vp_id);
                }
            }
        }

        // Progressive search results
        while let Ok((query_id, results)) = self.search_rx.try_recv() {
            let tab = &mut self.tabs[self.active_tab_idx];
            if tab.search_query == query_id {
                tab.search_results = results;
            }
        }

        // Space hogger completion
        if let Some(ref mut worker) = self.space_hogger_worker {
            if let Some(res) = worker.poll() {
                match res {
                    Ok(results) => self.space_hoggers_results = results,
                    Err(err) => self.space_hoggers_error = Some(err),
                }
            }
        }

        // Folder scanner completion
        if let Some(ref mut worker) = self.analyzer_worker {
            if let Some(res) = worker.poll() {
                let tab = &mut self.tabs[self.active_tab_idx];
                tab.analyzer_result = Some(res);
                tab.analyzing = false;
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
