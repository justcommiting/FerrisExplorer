use std::path::PathBuf;

use eframe::egui;

use crate::app::messages::DeleteUpdate;
use crate::app::persistence::{IndexStatus, SavedSearchesStore, SearchHistoryStore};
use crate::app::FerrisExplorerApp;
use crate::core::{LocalFileProvider, VNode};
use crate::db::DbManager;
use crate::search::ParsedQuery;
use crate::sys;
use crate::tab::Tab;

static VIEWPORT_COUNTER: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl FerrisExplorerApp {
    pub fn show_tab_bar(&mut self, ctx: &egui::Context, provider: &LocalFileProvider) {
        egui::TopBottomPanel::top("tab_bar").show(ctx, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                let mut tab_to_close: Option<usize> = None;
                let mut tab_to_detach: Option<usize> = None;

                for (idx, tab) in self.tabs.iter().enumerate() {
                    let name = tab
                        .current_dir
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "/".to_string());

                    let is_active = idx == self.active_tab_idx;

                    egui::Frame::none()
                        .fill(if is_active {
                            crate::ui::helpers::COLOUR_BG_ELEVATED
                        } else {
                            egui::Color32::TRANSPARENT
                        })
                        .rounding(egui::Rounding::same(6.0))
                        .inner_margin(egui::Margin::symmetric(6.0, 3.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let label = if is_active {
                                    egui::RichText::new(format!("📁 {}", name))
                                        .color(crate::ui::helpers::COLOUR_ACCENT)
                                } else {
                                    egui::RichText::new(format!("📁 {}", name))
                                };
                                if ui.selectable_label(false, label).clicked() {
                                    self.active_tab_idx = idx;
                                }
                                if ui
                                    .small_button("⤴")
                                    .on_hover_text("Detach tab into its own window")
                                    .clicked()
                                {
                                    tab_to_detach = Some(idx);
                                }
                                if self.tabs.len() > 1
                                    && ui.small_button("×").on_hover_text("Close tab").clicked()
                                {
                                    tab_to_close = Some(idx);
                                }
                            });
                        });
                    ui.add_space(4.0);
                }

                if ui.button("+").on_hover_text("New Tab").clicked() {
                    let home = sys::get_home_dir();
                    let mut new_tab = Tab::new(home);
                    new_tab.refresh(provider);
                    self.tabs.push(new_tab);
                    self.active_tab_idx = self.tabs.len() - 1;
                }

                if let Some(idx) = tab_to_close {
                    self.close_docked_tab(idx);
                }

                if let Some(idx) = tab_to_detach {
                    let tab = self.tabs.remove(idx);
                    let counter =
                        VIEWPORT_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let viewport_id =
                        egui::ViewportId::from_hash_of(format!("detached_tab_{}", counter));
                    self.detached_tabs.push((viewport_id, tab));

                    if self.tabs.is_empty() {
                        let home = sys::get_home_dir();
                        let mut new_tab = Tab::new(home);
                        new_tab.refresh(provider);
                        self.tabs.push(new_tab);
                    }
                    if self.active_tab_idx >= self.tabs.len() {
                        self.active_tab_idx = self.tabs.len() - 1;
                    }
                }
            });
        });
    }
}

impl FerrisExplorerApp {
    pub fn show_navigation_bar(
        &mut self,
        ctx: &egui::Context,
        _provider: &LocalFileProvider,
        triggered_search: &mut bool,
    ) {
        let mut navigate_to: Option<PathBuf> = None;
        let active_idx = self.active_tab_idx;
        let tab_id = self.tabs[active_idx].id;

        egui::TopBottomPanel::top("navigation_bar").show(ctx, |ui| {
            let tab = &mut self.tabs[self.active_tab_idx];

            ui.horizontal(|ui| {
                ui.style_mut().spacing.item_spacing.x = 4.0;

                if ui
                    .add_enabled(
                        tab.current_dir.parent().is_some(),
                        egui::Button::new("<").small(),
                    )
                    .on_hover_text("Go up one level")
                    .clicked()
                {
                    if let Some(parent) = tab.current_dir.parent() {
                        navigate_to = Some(parent.to_path_buf());
                    }
                }

                let mut build_path = PathBuf::new();
                let components: Vec<_> = tab.current_dir.components().collect();

                for (idx, comp) in components.iter().enumerate() {
                    let segment = match comp {
                        std::path::Component::RootDir => "/",
                        c => c.as_os_str().to_str().unwrap_or(""),
                    };
                    if segment.is_empty() {
                        continue;
                    }
                    if idx > 0 {
                        ui.label(">");
                    }
                    build_path.push(comp);
                    let target = build_path.clone();

                    if ui.selectable_label(false, segment).clicked() {
                        navigate_to = Some(target);
                        break;
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let search_resp = ui.add_sized(
                        [ui.available_width().max(180.0), 22.0],
                        egui::TextEdit::singleline(&mut tab.search_query)
                            .hint_text("Search  (type:pdf  size:>1mb  modified:<7d  here:)")
                            .id(egui::Id::new("search_input")),
                    );

                    if search_resp.changed() {
                        *triggered_search = true;
                    }
                    if search_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        SearchHistoryStore::push(
                            &mut self.search_history,
                            tab.search_query.clone(),
                        );
                        *triggered_search = true;
                    }

                    if search_resp.gained_focus() || search_resp.changed() {
                        self.show_history = !tab.search_query.is_empty();
                    }
                    if self.show_history && !self.search_history.is_empty() {
                        let query_lower = tab.search_query.to_lowercase();
                        let matches: Vec<&String> = self
                            .search_history
                            .iter()
                            .filter(|h| h.to_lowercase().contains(&query_lower))
                            .take(8)
                            .collect();
                        if !matches.is_empty() {
                            let popup_id = egui::Id::new("search_history_popup");
                            egui::popup::popup_below_widget(
                                ui,
                                popup_id,
                                &search_resp,
                                egui::PopupCloseBehavior::CloseOnClickOutside,
                                |ui| {
                                    ui.set_min_width(search_resp.rect.width());
                                    for hist in matches {
                                        if ui.selectable_label(false, hist.as_str()).clicked() {
                                            tab.search_query = hist.clone();
                                            *triggered_search = true;
                                            self.show_history = false;
                                            ui.close_menu();
                                        }
                                    }
                                },
                            );
                        }
                    }
                });
            });

            if !tab.search_query.is_empty() {
                let parsed = ParsedQuery::parse(&tab.search_query);
                let has_filters = parsed.ext.is_some()
                    || parsed.min_size.is_some()
                    || parsed.max_size.is_some()
                    || parsed.max_age_secs.is_some()
                    || parsed.min_age_secs.is_some()
                    || parsed.scope_current_dir;

                if has_filters {
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.style_mut().spacing.item_spacing.x = 4.0;
                        ui.label("Filters:");
                        let mut query = tab.search_query.clone();

                        if let Some(ref ext) = parsed.ext {
                            if ui.selectable_label(false, format!("{} [x]", ext)).clicked() {
                                let needle = format!("type:{ext}");
                                query = ParsedQuery::strip_filter_tokens(&query, |t| t == needle);
                            }
                        }
                        if let Some(min) = parsed.min_size {
                            let label = format!(">{} [x]", FerrisExplorerApp::format_size(min));
                            if ui.selectable_label(false, &label).clicked() {
                                query = ParsedQuery::strip_filter_tokens(&query, |t| {
                                    t.starts_with("size:>")
                                });
                            }
                        }
                        if let Some(max) = parsed.max_size {
                            let label = format!("<{} [x]", FerrisExplorerApp::format_size(max));
                            if ui.selectable_label(false, &label).clicked() {
                                query = ParsedQuery::strip_filter_tokens(&query, |t| {
                                    t.starts_with("size:<")
                                });
                            }
                        }
                        if let Some(max_age) = parsed.max_age_secs {
                            let days = max_age / 86400;
                            let label = format!("<{}d [x]", days);
                            if ui.selectable_label(false, &label).clicked() {
                                query = ParsedQuery::strip_filter_tokens(&query, |t| {
                                    t.starts_with("modified:<")
                                });
                            }
                        }
                        if let Some(min_age) = parsed.min_age_secs {
                            let days = min_age / 86400;
                            let label = format!(">{}d [x]", days);
                            if ui.selectable_label(false, &label).clicked() {
                                query = ParsedQuery::strip_filter_tokens(&query, |t| {
                                    t.starts_with("modified:>")
                                });
                            }
                        }
                        if parsed.scope_current_dir
                            && ui
                                .selectable_label(false, "here: [x]")
                                .on_hover_text("Searching current directory only")
                                .clicked()
                        {
                            query = ParsedQuery::strip_filter_tokens(&query, |t| {
                                t.starts_with("here:")
                            });
                        }

                        if query != tab.search_query {
                            tab.search_query = query;
                            *triggered_search = true;
                        }
                    });
                }
            }
        });

        if let Some(path) = navigate_to {
            self.navigate_tab(tab_id, path);
        }
    }
}

impl FerrisExplorerApp {
    pub fn show_sidebar(&mut self, ctx: &egui::Context, _provider: &LocalFileProvider) {
        let mut navigate_to: Option<PathBuf> = None;
        let mut set_search_query: Option<String> = None;
        let mut do_start_indexing = false;
        let mut do_cancel_indexing = false;
        let mut do_start_space_hogger = false;
        let mut do_save_current_search = false;
        let mut saved_search_to_remove: Option<usize> = None;

        let active_idx = self.active_tab_idx;
        let current_search_query = self.tabs[active_idx].search_query.clone();

        egui::SidePanel::left("sidebar")
            .resizable(true)
            .default_width(160.0)
            .show(ctx, |ui| {
                ui.add_space(4.0);
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("Favourites");
                    ui.separator();
                    ui.add_space(6.0);

                    let home = sys::get_home_dir();

                    let favourites: Vec<(&str, &str, PathBuf)> = vec![
                        ("🏠", "Home", home.clone()),
                        ("📄", "Documents", home.join("Documents")),
                        ("⬇", "Downloads", home.join("Downloads")),
                        ("🖥", "Desktop", home.join("Desktop")),
                    ];

                    for (icon, label, path) in favourites {
                        if ui
                            .selectable_label(false, format!("{icon}  {label}"))
                            .clicked()
                        {
                            navigate_to = Some(path);
                        }
                    }

                    ui.add_space(10.0);
                    egui::CollapsingHeader::new("💽  Volumes")
                        .default_open(true)
                        .show(ui, |ui| {
                            for drive in sys::get_drives() {
                                let name = drive.to_string_lossy().into_owned();
                                if ui.selectable_label(false, &name).clicked() {
                                    navigate_to = Some(drive);
                                }
                            }
                        });

                    ui.add_space(10.0);
                    egui::CollapsingHeader::new("🔍  Index")
                        .default_open(true)
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(&self.indexing_status).weak().small());
                            ui.add_space(4.0);

                            if self.indexing_in_progress {
                                if ui.button("Cancel Indexing").clicked() {
                                    do_cancel_indexing = true;
                                }
                            } else if ui.button("Rebuild Index").clicked() {
                                do_start_indexing = true;
                            }
                        });

                    ui.add_space(10.0);
                    egui::CollapsingHeader::new("🛠  Tools")
                        .default_open(false)
                        .show(ui, |ui| {
                            if ui.button("Space Usage Finder").clicked() {
                                do_start_space_hogger = true;
                            }
                        });

                    ui.add_space(10.0);
                    egui::CollapsingHeader::new("⭐  Saved Searches")
                        .default_open(false)
                        .show(ui, |ui| {
                            if ui
                                .button("Save Current Search")
                                .on_hover_text("Save the current search query for quick access")
                                .clicked()
                            {
                                do_save_current_search = true;
                            }

                            for (idx, saved) in self.saved_searches.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    if ui.selectable_label(false, saved.as_str()).clicked() {
                                        set_search_query = Some(saved.clone());
                                    }
                                    if ui.small_button("×").on_hover_text("Remove").clicked() {
                                        saved_search_to_remove = Some(idx);
                                    }
                                });
                            }
                            if self.saved_searches.is_empty() {
                                ui.label(egui::RichText::new("No saved searches.").weak());
                            }
                        });
                });
            });

        if let Some(path) = navigate_to {
            let id = self.tabs[active_idx].id;
            self.navigate_tab(id, path);
        }
        if let Some(query) = set_search_query {
            self.tabs[active_idx].search_query = query;
            self.execute_search();
        }
        if do_cancel_indexing {
            if let Some(ref mut worker) = self.index_worker {
                worker.cancel();
            }
        }
        if do_start_indexing {
            self.start_indexing();
        }
        if do_start_space_hogger {
            self.start_space_hogger_scan();
        }
        if do_save_current_search {
            let query = current_search_query;
            if !query.is_empty() && !self.saved_searches.contains(&query) {
                self.saved_searches.push(query);
                SavedSearchesStore::save(&self.saved_searches);
            }
        }
        if let Some(idx) = saved_search_to_remove {
            self.saved_searches.remove(idx);
            SavedSearchesStore::save(&self.saved_searches);
        }
    }
}

impl FerrisExplorerApp {
    fn resolve_size(&self, node: &VNode) -> u64 {
        if node.is_dir {
            match self.dir_sizes.get(&node.path) {
                Some(crate::app::workers::DirectorySizeState::Done(s)) => *s,
                _ => node.size,
            }
        } else {
            node.size
        }
    }

    pub fn show_status_bar(&self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            ui.add_space(2.0);
            let tab = &self.tabs[self.active_tab_idx];
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{} items", tab.items.len())).weak());
                ui.separator();
                let sel_count = tab.selected_nodes.len();
                if sel_count > 0 {
                    let sel_size: u64 = tab
                        .selected_nodes
                        .iter()
                        .map(|n| self.resolve_size(n))
                        .sum();
                    let sel_text = if sel_count == 1 {
                        "1 selected".to_string()
                    } else {
                        format!("{} selected", sel_count)
                    };
                    ui.label(
                        egui::RichText::new(sel_text).color(crate::ui::helpers::COLOUR_ACCENT),
                    );
                    if sel_size > 0 {
                        ui.label(format!("({})", FerrisExplorerApp::format_size(sel_size)));
                    }
                    ui.separator();
                }
                let total_size: u64 = tab.items.iter().map(|n| self.resolve_size(n)).sum();
                if total_size > 0 {
                    ui.label(FerrisExplorerApp::format_size(total_size));
                    ui.separator();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(
                            "Click to select  ·  Ctrl+Click to multi-select  ·  Shift+Click for range",
                        )
                        .weak()
                        .small(),
                    );
                    ui.separator();
                    ui.label(egui::RichText::new(&self.indexing_status).weak());
                });
            });
        });
    }
}

impl FerrisExplorerApp {
    pub fn show_delete_confirmation(&mut self, ctx: &egui::Context) {
        if let Some(ref targets) = self.confirm_delete.clone() {
            let mut open = true;
            let count = targets.len();
            let title = if count == 1 {
                if targets[0].1 {
                    "⚠ Delete Folder"
                } else {
                    "⚠ Delete File"
                }
            } else {
                "⚠ Delete Multiple Items"
            };

            egui::Window::new(title)
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    if count == 1 {
                        ui.label("Are you sure you want to permanently delete:");
                        ui.label(
                            egui::RichText::new(targets[0].0.to_string_lossy().to_string())
                                .strong(),
                        );
                        if targets[0].1 {
                            ui.label(
                                "This will delete all files and subfolders. This cannot be undone.",
                            );
                        } else {
                            ui.label("This cannot be undone.");
                        }
                    } else {
                        ui.label(format!(
                            "Are you sure you want to permanently delete {} items?",
                            count
                        ));
                        egui::ScrollArea::vertical()
                            .max_height(150.0)
                            .show(ui, |ui| {
                                for (path, _) in targets.iter() {
                                    ui.label(
                                        egui::RichText::new(path.to_string_lossy().to_string())
                                            .strong()
                                            .small(),
                                    );
                                }
                            });
                        ui.label("This cannot be undone.");
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let delete_label = if count == 1 {
                            "Delete".to_string()
                        } else {
                            format!("Delete {} items", count)
                        };
                        let delete_button = egui::Button::new(
                            egui::RichText::new(delete_label).color(egui::Color32::WHITE),
                        )
                        .fill(egui::Color32::from_rgb(178, 46, 46));
                        if ui.add(delete_button).clicked() && !self.delete_in_progress {
                            let db = IndexStatus::db_path();
                            for (path, is_dir) in targets.iter() {
                                if let Some(parent) = path.parent() {
                                    self.dir_sizes.remove(parent);
                                }
                                if *is_dir {
                                    self.dir_sizes.remove(path);
                                }
                            }
                            let tab_id = self.tabs[self.active_tab_idx].id;
                            let to_delete = targets.clone();
                            let (tx, rx) = std::sync::mpsc::channel();
                            self.delete_rx = Some(rx);
                            self.delete_in_progress = true;
                            std::thread::spawn(move || {
                                let mut first_err = None;
                                for (path, is_dir) in &to_delete {
                                    if let Err(e) = delete_path(path, *is_dir) {
                                        first_err = Some(format!("{}: {e}", path.display()));
                                        break;
                                    }
                                    if db.exists() {
                                        if let Err(e) = DbManager::delete_from_index(&db, path) {
                                            eprintln!("Failed to remove from index: {e}");
                                        }
                                    }
                                }
                                let result = match first_err {
                                    Some(e) => Err(e),
                                    None => Ok(()),
                                };
                                let _ = tx.send(DeleteUpdate {
                                    tab: tab_id,
                                    result,
                                });
                            });
                        }
                        if ui.button("Cancel").clicked() {
                            self.confirm_delete = None;
                        }
                    });
                });

            if !open {
                self.confirm_delete = None;
            }
        }
    }
}

impl FerrisExplorerApp {
    pub fn show_details_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::right("details_panel")
            .resizable(true)
            .default_width(220.0)
            .show(ctx, |ui| {
                let tab = &mut self.tabs[self.active_tab_idx];
                let dir_sizes = &self.dir_sizes;
                let resolve = |node: &VNode| -> u64 {
                    if node.is_dir {
                        match dir_sizes.get(&node.path) {
                            Some(crate::app::workers::DirectorySizeState::Done(s)) => *s,
                            _ => node.size,
                        }
                    } else {
                        node.size
                    }
                };

                ui.add_space(4.0);
                ui.heading("ℹ  Details");
                ui.separator();
                ui.add_space(6.0);

                let dir_name = tab
                    .current_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "/".to_string());
                ui.label(format!("Location: {}", dir_name));
                ui.label(
                    egui::RichText::new(tab.current_dir.to_string_lossy().to_string())
                        .weak()
                        .small(),
                );
                ui.label(format!("{} items", tab.items.len()));

                if ui.button(FerrisExplorerApp::reveal_label()).clicked() {
                    let _ = sys::reveal_in_finder(&tab.current_dir);
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(4.0);

                let sel_count = tab.selected_nodes.len();
                if sel_count == 0 {
                    ui.label(
                        egui::RichText::new("Select a file or folder to view details.").weak(),
                    );
                } else if sel_count > 1 {
                    ui.label(egui::RichText::new(format!("{} items selected", sel_count)).strong());
                    let total_size: u64 = tab.selected_nodes.iter().map(resolve).sum();
                    ui.label(format!(
                        "Total size: {}",
                        FerrisExplorerApp::format_size(total_size)
                    ));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Selected items:").weak().small());
                    egui::ScrollArea::vertical()
                        .max_height(120.0)
                        .show(ui, |ui| {
                            for node in &tab.selected_nodes {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "  {} {}",
                                        if node.is_dir { "📁" } else { "📄" },
                                        node.name
                                    ))
                                    .small(),
                                );
                            }
                        });
                    ui.add_space(4.0);
                    let sel_paths: Vec<(PathBuf, bool)> = tab
                        .selected_nodes
                        .iter()
                        .map(|n| (n.path.clone(), n.is_dir))
                        .collect();
                    if ui
                        .button(format!("Delete {} items", sel_count))
                        .on_hover_text("Permanently delete selected items")
                        .clicked()
                    {
                        self.confirm_delete = Some(sel_paths);
                    }
                } else if let Some(node) = tab.selected_nodes.first().cloned() {
                    ui.label(egui::RichText::new(&node.name).strong());
                    ui.label(
                        egui::RichText::new(node.path.to_string_lossy().to_string())
                            .weak()
                            .small(),
                    );
                    ui.add_space(2.0);
                    ui.label(format!(
                        "Size: {}",
                        FerrisExplorerApp::format_size(resolve(&node))
                    ));
                    ui.label(format!("Kind: {}", FerrisExplorerApp::kind_label(&node)));
                    ui.label(format!(
                        "Modified: {}",
                        FerrisExplorerApp::format_timestamp(node.modified_at)
                    ));
                    ui.add_space(4.0);

                    if ui.button(FerrisExplorerApp::reveal_label()).clicked() {
                        let _ = sys::reveal_in_finder(&node.path);
                    }
                    if !node.is_dir {
                        if ui.button("Open").clicked() {
                            FerrisExplorerApp::launch_file(&node.path);
                        }
                    } else if !tab.analyzing && ui.button("Scan Folder Size").clicked() {
                        tab.analyzing = true;
                        tab.analyzer_target = Some(node.path.clone());
                        tab.analyzer_result = None;
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        tab.analyzer_cancel = Some(cancel.clone());
                        self.analyzer_workers
                            .push(crate::app::workers::AnalyzerWorker::start(
                                tab.id,
                                node.path.clone(),
                                cancel,
                            ));
                    }

                    if !node.is_dir {
                        Self::show_file_preview(
                            &mut self.preview_cache,
                            &mut self.preview_job,
                            ui,
                            ctx,
                            &node,
                        );
                    }
                }

                ui.add_space(8.0);
                if tab.analyzing {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Scanning...");
                    });
                } else if let Some(res) = &tab.analyzer_result {
                    ui.separator();
                    ui.label(egui::RichText::new("Scan Results").strong());
                    ui.label(format!("Target: {}", res.name));
                    ui.label(format!(
                        "Total: {}",
                        FerrisExplorerApp::format_size(res.size)
                    ));
                    if let Some(children) = &res.children {
                        ui.add_space(4.0);
                        ui.label("Largest items:");
                        let mut sorted = children.clone();
                        sorted.sort_by_key(|c| std::cmp::Reverse(c.size));
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for child in sorted.iter().take(5) {
                                ui.label(format!(
                                    "  {} ({})",
                                    child.name,
                                    FerrisExplorerApp::format_size(child.size)
                                ));
                            }
                        });
                    }
                }
            });
    }

    pub fn show_file_preview(
        cache: &mut Option<PreviewCache>,
        job: &mut Option<PreviewJob>,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        node: &VNode,
    ) {
        let path = node.path.clone();
        let job_stale = job.as_ref().map(|j| j.path != path).unwrap_or(true);
        let cache_hit = cache.as_ref().is_some_and(|c| c.path == path);

        if !cache_hit && job_stale {
            *cache = None;
            *job = Some(PreviewJob::start(path.clone()));
        }

        if let Some(cache) = cache.as_mut() {
            cache.ensure_texture(ctx);
        }

        if cache.as_ref().is_some_and(|c| c.path == path) {
            let cache = cache.as_ref().unwrap();
            if let Some((texture, w, h)) = &cache.texture {
                let max_w = ui.available_width().clamp(60.0, 200.0);
                let scale = (max_w / *w as f32).min(200.0 / *h as f32).min(1.0);
                let preview_size = egui::Vec2::new(*w as f32 * scale, *h as f32 * scale);
                ui.add_space(8.0);
                ui.separator();
                ui.label(egui::RichText::new("Preview").strong());
                ui.add(egui::Image::from_texture(texture).fit_to_exact_size(preview_size));
                ui.label(format!("{} x {}", w, h));
            }

            if let PreviewDecoded::Text { lines, truncated } = &cache.decoded {
                ui.add_space(8.0);
                ui.separator();
                ui.label(egui::RichText::new("Preview (first 30 lines)").strong());
                egui::ScrollArea::vertical()
                    .max_height(150.0)
                    .show(ui, |ui| {
                        for line in lines {
                            ui.label(egui::RichText::new(line.as_str()).monospace().size(11.0));
                        }
                        if *truncated {
                            ui.label(egui::RichText::new("...").italics());
                        }
                    });
            }
        } else if job.is_some() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Loading preview...");
            });
        }
    }
}

fn delete_path(path: &std::path::Path, is_dir: bool) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() {
        if is_dir {
            std::fs::remove_dir_all(path).map_err(|e| e.to_string())
        } else {
            std::fs::remove_dir(path).map_err(|e| e.to_string())
        }
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PREVIEW_PIXELS: u64 = 12_000_000;
const MAX_PREVIEW_TEXT_BYTES: usize = 64 * 1024;

pub enum PreviewDecoded {
    None,
    Text {
        lines: Vec<String>,
        truncated: bool,
    },
    Image {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
}

pub struct PreviewJob {
    pub path: PathBuf,
    pub rx: std::sync::mpsc::Receiver<PreviewDecoded>,
}

impl PreviewJob {
    pub fn start(path: PathBuf) -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let job_path = path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(decode_preview(&job_path));
        });
        Self { path, rx }
    }
}

fn decode_preview(path: &std::path::Path) -> PreviewDecoded {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default();

    if matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp"
    ) {
        let too_big = std::fs::metadata(path)
            .map(|m| m.len() > MAX_PREVIEW_BYTES)
            .unwrap_or(true);
        if too_big {
            return PreviewDecoded::None;
        }
        return image::open(path)
            .ok()
            .and_then(|img| {
                let (w, h) = (img.width(), img.height());
                if (w as u64).saturating_mul(h as u64) > MAX_PREVIEW_PIXELS {
                    return None;
                }
                let rgba = img.to_rgba8();
                Some(PreviewDecoded::Image {
                    width: w,
                    height: h,
                    pixels: rgba.into_raw(),
                })
            })
            .unwrap_or(PreviewDecoded::None);
    }

    let text_extensions = [
        "txt", "rs", "py", "js", "ts", "toml", "json", "md", "css", "html", "xml", "yaml", "yml",
        "sh", "bat", "ini", "cfg", "log", "csv",
    ];
    if !text_extensions.contains(&ext.as_str()) {
        return PreviewDecoded::None;
    }

    let Ok(file) = std::fs::File::open(path) else {
        return PreviewDecoded::None;
    };
    let reader = std::io::BufReader::new(file);
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    for line in std::io::BufRead::lines(reader) {
        let Ok(line) = line else {
            break;
        };
        bytes = bytes.saturating_add(line.len() + 1);
        if lines.len() >= 30 || bytes > MAX_PREVIEW_TEXT_BYTES {
            truncated = true;
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        PreviewDecoded::None
    } else {
        PreviewDecoded::Text { lines, truncated }
    }
}

pub struct PreviewCache {
    pub path: PathBuf,
    pub decoded: PreviewDecoded,
    texture: Option<(egui::TextureHandle, u32, u32)>,
}

impl PreviewCache {
    pub fn from_decoded(path: PathBuf, decoded: PreviewDecoded) -> Self {
        Self {
            path,
            decoded,
            texture: None,
        }
    }

    fn ensure_texture(&mut self, ctx: &egui::Context) {
        if self.texture.is_some() {
            return;
        }
        if let PreviewDecoded::Image {
            width,
            height,
            pixels,
        } = &self.decoded
        {
            let color_img = egui::ColorImage::from_rgba_unmultiplied(
                [*width as usize, *height as usize],
                pixels,
            );
            let texture = ctx.load_texture("preview_img", color_img, Default::default());
            self.texture = Some((texture, *width, *height));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn decode_preview_caps_text_at_thirty_lines() {
        let tmp = TempDir::new("preview_lines");
        let mut body = String::new();
        for i in 0..80 {
            body.push_str(&format!("line {i}\n"));
        }
        let path = tmp.file("big.log", body.as_bytes());
        match decode_preview(&path) {
            PreviewDecoded::Text { lines, truncated } => {
                assert_eq!(lines.len(), 30);
                assert!(truncated);
                assert_eq!(lines[0], "line 0");
            }
            _ => panic!("expected text preview"),
        }
    }

    #[test]
    fn decode_preview_caps_text_by_bytes() {
        let tmp = TempDir::new("preview_bytes");
        let line = "x".repeat(8000);
        let mut body = String::new();
        for _ in 0..20 {
            body.push_str(&line);
            body.push('\n');
        }
        let path = tmp.file("wide.log", body.as_bytes());
        match decode_preview(&path) {
            PreviewDecoded::Text { lines, truncated } => {
                assert!(truncated);
                assert!(lines.len() < 20);
            }
            _ => panic!("expected text preview"),
        }
    }
}
