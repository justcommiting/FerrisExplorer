use eframe::egui;

use crate::tab::Tab;

pub enum ViewportMessage {
    Remerge(Tab),
    UpdateTab(egui::ViewportId, Tab),
    Close(egui::ViewportId),
}
