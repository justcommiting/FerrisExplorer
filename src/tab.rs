use eframe::egui;
use std::path::PathBuf;
use crate::core::{LocalFileProvider, FileProvider, VNode};
use crate::analyzer::TreemapNode;

#[derive(Clone, Debug, PartialEq)]
pub enum DirectorySizeState {
    Calculating,
    Done(u64),
    Failed,
}

#[derive(Clone, Debug)]
pub struct Tab {
    pub current_dir: PathBuf,
    pub items: Vec<VNode>,
    pub selected_node: Option<VNode>,
    pub search_query: String,
    pub analyzing: bool,
    pub analyzer_result: Option<TreemapNode>,
    pub analyzer_target: Option<PathBuf>,

    // System Search State
    pub system_search_active: bool,
    pub system_search_query: String,
    pub system_search_results: Vec<VNode>,
    pub system_search_cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
}

impl Tab {
    pub fn refresh(&mut self, provider: &LocalFileProvider) {
        if let Ok(nodes) = futures::executor::block_on(provider.read_dir(&self.current_dir)) {
            self.items = nodes;
        } else {
            self.items = Vec::new();
        }
        self.selected_node = None;
        self.analyzer_result = None;
        self.analyzing = false;

        // Clear search states on folder change
        self.system_search_active = false;
        self.system_search_results.clear();
        if let Some(cancel) = &self.system_search_cancel {
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.system_search_cancel = None;
    }
}

pub enum ViewportMessage {
    Remerge(Tab),
    UpdateTab(egui::ViewportId, Tab),
    Close(egui::ViewportId),
}
