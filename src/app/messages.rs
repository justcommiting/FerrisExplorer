use std::path::PathBuf;

use eframe::egui;

use crate::core::VNode;
use crate::tab::{Tab, TabId};

pub enum ViewportMessage {
    Remerge(Box<Tab>),
    Close(egui::ViewportId),
}

pub struct ListingUpdate {
    pub tab: TabId,
    pub path: PathBuf,
    pub result: Result<Vec<VNode>, String>,
}

pub struct OverlaySearchUpdate {
    pub gen: u64,
    pub query: String,
    pub results: Vec<VNode>,
}

pub struct DeleteUpdate {
    pub tab: TabId,
    pub result: Result<(), String>,
}
