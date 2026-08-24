use eframe::egui;

use crate::tab::Tab;

pub enum ViewportMessage {
    Remerge(Box<Tab>),
    Close(egui::ViewportId),
}
