use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;

use crate::app::workers::DirectorySizeState;
use crate::app::FerrisExplorerApp;
use crate::core::{LocalFileProvider, VNode};
use crate::sort::{SortColumn, SortDirection};
use crate::ui::helpers::ROW_HEIGHT;

/// Request a size for every directory in `items` that does not have one yet.
///
/// This runs over the whole listing rather than over the painted rows: the
/// table is virtualized, so driving it from the paint loop would leave
/// off-screen directories permanently unsized and sorting by size would never
/// settle. Marking each directory `Calculating` is what keeps it from being
/// re-queued on every subsequent frame.
fn queue_dir_sizes<'a>(
    items: impl IntoIterator<Item = &'a VNode>,
    dir_sizes: &mut HashMap<PathBuf, DirectorySizeState>,
    mut enqueue: impl FnMut(PathBuf),
) {
    for node in items {
        if node.is_dir && !dir_sizes.contains_key(&node.path) {
            dir_sizes.insert(node.path.clone(), DirectorySizeState::Calculating);
            enqueue(node.path.clone());
        }
    }
}

impl FerrisExplorerApp {
    pub fn show_file_list(&mut self, ctx: &egui::Context, _provider: &LocalFileProvider) {
        let active_idx = self.active_tab_idx;

        let is_searching = self.tabs[active_idx].is_searching();
        let listing_in_progress = self.tabs[active_idx].listing_in_progress;
        let listing_error = self.tabs[active_idx].listing_error.clone();
        let search_error = self.tabs[active_idx].search_error.clone();
        let header_text = if is_searching {
            format!(
                "Search: '{}' -- {} results",
                self.tabs[active_idx].search_query,
                self.tabs[active_idx].search_results.len()
            )
        } else {
            self.tabs[active_idx]
                .current_dir
                .to_string_lossy()
                .to_string()
        };

        let sort_col = self.tabs[active_idx].sort_column.clone();
        let sort_dir = self.tabs[active_idx].sort_direction.clone();

        let show_hidden = self.show_hidden;
        let mut sorted_items: Vec<&VNode> = self.tabs[active_idx]
            .display_items()
            .iter()
            .filter(|n| show_hidden || !n.name.starts_with('.'))
            .collect();
        Self::sort_items(&self.tabs[active_idx], &mut sorted_items, &self.dir_sizes);

        {
            // Disjoint field borrows: the queue is read while the cache is
            // written.
            let worker = &self.dir_size_worker;
            queue_dir_sizes(sorted_items.iter().copied(), &mut self.dir_sizes, |path| {
                worker.spawn(path)
            });
        }

        // Borrowed for the duration of the panel closure only; `self.dir_sizes`
        // is mutated again once the closure has returned.
        let dir_size_snapshot: &HashMap<PathBuf, DirectorySizeState> = &self.dir_sizes;
        let git_badges: HashMap<PathBuf, &'static str> = self
            .git_info
            .as_ref()
            .map(|g| {
                g.marks
                    .iter()
                    .map(|(p, m)| (p.clone(), m.badge()))
                    .collect()
            })
            .unwrap_or_default();

        let selected_paths: std::collections::HashSet<PathBuf> = self.tabs[active_idx]
            .selected_nodes
            .iter()
            .map(|n| n.path.clone())
            .collect();
        let last_selected_path = self.tabs[active_idx].last_selected_path.clone();

        enum SelectAction {
            Single(VNode),
            Toggle(VNode),
            Range(VNode),
        }
        let mut select_action: Option<SelectAction> = None;
        let mut navigate_to: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;
        let mut new_sort_col: Option<SortColumn> = None;

        let mut confirm_delete: Option<Vec<(PathBuf, bool)>> = None;
        let mut ctx_copy: Option<(bool, PathBuf)> = None;
        let mut ctx_paste = false;
        let mut ctx_rename: Option<PathBuf> = None;
        let mut ctx_move = false;
        let mut ctx_duplicate: Option<PathBuf> = None;
        let mut ctx_compress: Option<PathBuf> = None;
        let mut ctx_scan: Option<PathBuf> = None;
        let mut ctx_favorite: Option<PathBuf> = None;
        let current_dir_snapshot = self.tabs[active_idx].current_dir.clone();
        let git_has_repo = self.git_info.is_some();

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.add_space(2.0);
            ui.label(egui::RichText::new(&header_text).strong());
            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            if sorted_items.is_empty() {
                if listing_in_progress {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Loading...");
                    });
                } else if let Some(err) = &listing_error {
                    ui.colored_label(egui::Color32::RED, format!("Cannot read folder: {err}"));
                } else if is_searching {
                    if let Some(err) = &search_error {
                        ui.colored_label(egui::Color32::RED, format!("Search failed: {err}"));
                    } else {
                        ui.label(egui::RichText::new("No matching files found.").weak());
                    }
                } else {
                    ui.label(egui::RichText::new("This folder is empty.").weak());
                }
                return;
            }

            let show_location = is_searching;
            let total_width = ui.available_width().max(400.0);
            let raw_name = if show_location {
                (total_width * 0.32).max(100.0)
            } else {
                (total_width * 0.45).max(120.0)
            };
            let raw_size = (total_width * 0.12).max(60.0);
            let raw_mod = (total_width * 0.18).max(80.0);
            let raw_kind = (total_width * 0.14).max(60.0);
            let raw_loc = (total_width * 0.24).max(80.0);

            let current_modifiers = ui.ctx().input(|i| i.modifiers);

            let mut table = egui_extras::TableBuilder::new(ui)
                .striped(true)
                .resizable(true)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(
                    egui_extras::Column::initial(raw_name)
                        .at_least(100.0)
                        .clip(true),
                )
                .column(
                    egui_extras::Column::initial(raw_size)
                        .at_least(60.0)
                        .clip(true),
                )
                .column(
                    egui_extras::Column::initial(raw_mod)
                        .at_least(80.0)
                        .clip(true),
                )
                .column(
                    egui_extras::Column::initial(raw_kind)
                        .at_least(60.0)
                        .clip(true),
                );
            if show_location {
                table = table.column(
                    egui_extras::Column::initial(raw_loc)
                        .at_least(80.0)
                        .clip(true),
                );
            }
            table
                .sense(egui::Sense::click())
                .header(26.0, |mut header| {
                    header.col(|ui| {
                        if let Some(col) = FerrisExplorerApp::column_header(
                            ui,
                            "Name",
                            ui.available_width(),
                            &sort_col,
                            &sort_dir,
                            SortColumn::Name,
                        ) {
                            new_sort_col = Some(col);
                        }
                    });
                    header.col(|ui| {
                        if let Some(col) = FerrisExplorerApp::column_header(
                            ui,
                            "Size",
                            ui.available_width(),
                            &sort_col,
                            &sort_dir,
                            SortColumn::Size,
                        ) {
                            new_sort_col = Some(col);
                        }
                    });
                    header.col(|ui| {
                        if let Some(col) = FerrisExplorerApp::column_header(
                            ui,
                            "Modified",
                            ui.available_width(),
                            &sort_col,
                            &sort_dir,
                            SortColumn::Modified,
                        ) {
                            new_sort_col = Some(col);
                        }
                    });
                    header.col(|ui| {
                        if let Some(col) = FerrisExplorerApp::column_header(
                            ui,
                            "Kind",
                            ui.available_width(),
                            &sort_col,
                            &sort_dir,
                            SortColumn::Kind,
                        ) {
                            new_sort_col = Some(col);
                        }
                    });
                    if show_location {
                        header.col(|ui| {
                            ui.label(egui::RichText::new("Location").strong());
                        });
                    }
                })
                .body(|body| {
                    body.rows(ROW_HEIGHT, sorted_items.len(), |mut row| {
                        let node = sorted_items[row.index()];
                        {
                            let is_selected = selected_paths.contains(&node.path);
                            row.set_selected(is_selected);

                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    ui.label(FerrisExplorerApp::kind_icon(node));
                                    ui.add(egui::Label::new(&node.name).truncate());
                                    if let Some(badge) = git_badges.get(&node.path) {
                                        ui.label(
                                            egui::RichText::new(*badge)
                                                .small()
                                                .color(crate::ui::helpers::COLOUR_ACCENT)
                                                .strong(),
                                        );
                                    }
                                });
                            });

                            row.col(|ui| {
                                let text = if node.is_dir {
                                    match dir_size_snapshot.get(&node.path) {
                                        Some(DirectorySizeState::Done(size)) => {
                                            egui::RichText::new(FerrisExplorerApp::format_size(
                                                *size,
                                            ))
                                        }
                                        Some(DirectorySizeState::Failed) => {
                                            egui::RichText::new("--").weak()
                                        }
                                        // Queued or not yet requested.
                                        _ => egui::RichText::new("...").weak(),
                                    }
                                } else {
                                    egui::RichText::new(FerrisExplorerApp::format_size(node.size))
                                };
                                ui.add(egui::Label::new(text).truncate());
                            });

                            row.col(|ui| {
                                ui.add(
                                    egui::Label::new(FerrisExplorerApp::format_timestamp(
                                        node.modified_at,
                                    ))
                                    .truncate(),
                                );
                            });

                            row.col(|ui| {
                                ui.add(
                                    egui::Label::new(FerrisExplorerApp::kind_label(node))
                                        .truncate(),
                                );
                            });

                            if show_location {
                                row.col(|ui| {
                                    let loc = node
                                        .path
                                        .parent()
                                        .map(|p| p.to_string_lossy().into_owned())
                                        .unwrap_or_default();
                                    ui.add(egui::Label::new(loc).truncate());
                                });
                            }

                            let response = row.response();
                            if response.clicked() {
                                let modifiers = current_modifiers;
                                if modifiers.ctrl || modifiers.mac_cmd {
                                    select_action = Some(SelectAction::Toggle(node.clone()));
                                } else if modifiers.shift {
                                    select_action = Some(SelectAction::Range(node.clone()));
                                } else {
                                    select_action = Some(SelectAction::Single(node.clone()));
                                }
                            }
                            if response.double_clicked() {
                                if crate::core::is_navigable_directory(node) {
                                    navigate_to = Some(node.path.clone());
                                } else {
                                    launch_path = Some(node.path.clone());
                                }
                            }

                            let node_path = node.path.clone();
                            let node_is_dir = node.is_dir;
                            let node_navigable = crate::core::is_navigable_directory(node);
                            let node_is_also_selected = is_selected;
                            let selected_count_snapshot = selected_paths.len();
                            response.context_menu(|ui| {
                                if ui.button("Open").clicked() {
                                    if node_navigable {
                                        navigate_to = Some(node_path.clone());
                                    } else {
                                        launch_path = Some(node_path.clone());
                                    }
                                    ui.close_menu();
                                }
                                if ui.button("Open in Editor").clicked() {
                                    crate::ops::open_in_editor(&node_path);
                                    ui.close_menu();
                                }
                                if ui.button(FerrisExplorerApp::reveal_label()).clicked() {
                                    let _ = crate::sys::reveal_in_finder(&node_path);
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Copy").clicked() {
                                    ctx_copy = Some((false, node_path.clone()));
                                    ui.close_menu();
                                }
                                if ui.button("Cut").clicked() {
                                    ctx_copy = Some((true, node_path.clone()));
                                    ui.close_menu();
                                }
                                if ui.button("Paste").clicked() {
                                    ctx_paste = true;
                                    ui.close_menu();
                                }
                                if ui.button("Rename").clicked() {
                                    ctx_rename = Some(node_path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Move To…").clicked() {
                                    ctx_move = true;
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Copy Path").clicked() {
                                    ui.output_mut(|o| {
                                        o.copied_text = node_path.to_string_lossy().to_string();
                                    });
                                    ui.close_menu();
                                }
                                if ui.button("Copy Relative Path").clicked() {
                                    let rel = node_path
                                        .strip_prefix(&current_dir_snapshot)
                                        .unwrap_or(&node_path);
                                    ui.output_mut(|o| {
                                        o.copied_text = rel.to_string_lossy().to_string();
                                    });
                                    ui.close_menu();
                                }
                                if ui.button("Copy Filename").clicked() {
                                    ui.output_mut(|o| {
                                        o.copied_text = node_path
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_default();
                                    });
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Open in Terminal").clicked() {
                                    let dir = if node_is_dir {
                                        node_path.clone()
                                    } else {
                                        node_path
                                            .parent()
                                            .map(|p| p.to_path_buf())
                                            .unwrap_or_else(|| node_path.clone())
                                    };
                                    crate::ops::open_terminal(&dir);
                                    ui.close_menu();
                                }
                                ui.separator();
                                if ui.button("Duplicate").clicked() {
                                    ctx_duplicate = Some(node_path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Compress").clicked() {
                                    ctx_compress = Some(node_path.clone());
                                    ui.close_menu();
                                }
                                if node_is_dir && ui.button("Calculate Size").clicked() {
                                    ctx_scan = Some(node_path.clone());
                                    ui.close_menu();
                                }
                                if ui.button("Add to Favorites").clicked() {
                                    ctx_favorite = Some(node_path.clone());
                                    ui.close_menu();
                                }
                                if git_has_repo {
                                    ui.separator();
                                    if ui.button("Git Diff").clicked() {
                                        let _ = crate::git::open_diff(&node_path);
                                        ui.close_menu();
                                    }
                                    if ui.button("Open Repository").clicked() {
                                        if let Some(root) = crate::git::discover_root(&node_path) {
                                            navigate_to = Some(root);
                                        }
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                let del_label =
                                    if node_is_also_selected && selected_count_snapshot > 1 {
                                        format!("Delete {} selected items", selected_count_snapshot)
                                    } else {
                                        "Delete".to_string()
                                    };
                                if ui.button(del_label).clicked() {
                                    confirm_delete = Some(vec![(node_path.clone(), node_is_dir)]);
                                    ui.close_menu();
                                }
                            });
                        }
                    });
                });
        });

        if let Some(action) = select_action {
            match action {
                SelectAction::Single(node) => {
                    let tab = &mut self.tabs[active_idx];
                    tab.selected_nodes = vec![node.clone()];
                    tab.last_selected_path = Some(node.path.clone());
                }
                SelectAction::Toggle(node) => {
                    let tab = &mut self.tabs[active_idx];
                    if tab.is_selected(&node.path) {
                        tab.selected_nodes.retain(|n| n.path != node.path);
                    } else {
                        tab.selected_nodes.push(node.clone());
                        tab.last_selected_path = Some(node.path.clone());
                    }
                }
                SelectAction::Range(node) => {
                    let anchor = last_selected_path.clone();
                    // Every read of `sorted_items` (which borrows
                    // `self.tabs[active_idx]`) happens before the mutable
                    // borrow below is taken.
                    let range: Option<Vec<VNode>> = anchor.and_then(|anchor_path| {
                        let positions: Vec<usize> = sorted_items
                            .iter()
                            .enumerate()
                            .filter(|(_, n)| n.path == anchor_path || n.path == node.path)
                            .map(|(i, _)| i)
                            .collect();
                        if positions.len() < 2 {
                            return None;
                        }
                        let start = *positions.iter().min().unwrap();
                        let end = *positions.iter().max().unwrap();
                        Some(
                            sorted_items[start..=end]
                                .iter()
                                .map(|n| (*n).clone())
                                .collect(),
                        )
                    });

                    let tab = &mut self.tabs[active_idx];
                    if let Some(range_nodes) = range {
                        let range_paths: std::collections::HashSet<&PathBuf> =
                            range_nodes.iter().map(|n| &n.path).collect();
                        let mut merged: Vec<VNode> = tab
                            .selected_nodes
                            .iter()
                            .filter(|n| !range_paths.contains(&n.path))
                            .cloned()
                            .collect();
                        merged.extend(range_nodes);
                        tab.selected_nodes = merged;
                    } else {
                        tab.selected_nodes = vec![node.clone()];
                        tab.last_selected_path = Some(node.path.clone());
                    }
                }
            }
        }
        if let Some(path) = navigate_to {
            let id = self.tabs[active_idx].id;
            self.navigate_tab(id, path);
        }
        if let Some(path) = launch_path {
            FerrisExplorerApp::launch_file(&path);
        }
        if let Some(col) = new_sort_col {
            if self.tabs[active_idx].sort_column == col {
                self.tabs[active_idx].sort_direction = match self.tabs[active_idx].sort_direction {
                    SortDirection::Ascending => SortDirection::Descending,
                    SortDirection::Descending => SortDirection::Ascending,
                };
            } else {
                self.tabs[active_idx].sort_column = col;
                self.tabs[active_idx].sort_direction = SortDirection::Ascending;
            }
        }
        if let Some(ref mut del_targets) = confirm_delete {
            if del_targets.len() == 1 {
                let del_path = del_targets[0].0.clone();
                if selected_paths.contains(&del_path) && selected_paths.len() > 1 {
                    *del_targets = self.tabs[active_idx]
                        .selected_nodes
                        .iter()
                        .map(|n| (n.path.clone(), n.is_dir))
                        .collect();
                }
            }
            self.confirm_delete = Some(del_targets.clone());
        }
        if let Some((cut, path)) = ctx_copy {
            let paths = if selected_paths.contains(&path) && selected_paths.len() > 1 {
                self.tabs[active_idx]
                    .selected_nodes
                    .iter()
                    .map(|n| n.path.clone())
                    .collect()
            } else {
                vec![path]
            };
            self.clipboard = Some(crate::app::actions::FileClipboard { cut, paths });
        }
        if ctx_paste {
            self.dispatch(crate::commands::CommandId::Paste, ctx);
        }
        if let Some(path) = ctx_rename {
            let draft = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            self.prompt = Some(crate::app::actions::PromptKind::Rename { path, draft });
        }
        if ctx_move {
            self.prompt = Some(crate::app::actions::PromptKind::MoveTo {
                draft: String::new(),
            });
        }
        if let Some(path) = ctx_duplicate {
            self.tabs[active_idx]
                .selected_nodes
                .retain(|n| n.path == path);
            if self.tabs[active_idx].selected_nodes.is_empty() {
                if let Some(node) = self.tabs[active_idx]
                    .items
                    .iter()
                    .find(|n| n.path == path)
                    .cloned()
                {
                    self.tabs[active_idx].selected_nodes = vec![node];
                }
            }
            self.dispatch(crate::commands::CommandId::Duplicate, ctx);
        }
        if let Some(_path) = ctx_compress {
            self.dispatch(crate::commands::CommandId::Compress, ctx);
        }
        if let Some(path) = ctx_scan {
            let tab = &mut self.tabs[active_idx];
            if !tab.analyzing {
                tab.analyzing = true;
                tab.analyzer_target = Some(path.clone());
                tab.analyzer_result = None;
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                tab.analyzer_cancel = Some(cancel.clone());
                let id = tab.id;
                self.analyzer_workers
                    .push(crate::app::workers::AnalyzerWorker::start(id, path, cancel));
            }
        }
        if let Some(path) = ctx_favorite {
            self.add_favorite(path);
        }
    }

    pub fn show_split_pane(&mut self, ctx: &egui::Context) {
        if self.split_tab.is_none() {
            return;
        }

        let show_hidden = self.show_hidden;
        let (title, listing_in_progress, items_owned, selected_paths, sort_tab) = {
            let tab = self.split_tab.as_ref().unwrap();
            let title = tab
                .current_dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| tab.current_dir.to_string_lossy().into_owned());
            let items_owned: Vec<VNode> = tab
                .display_items()
                .iter()
                .filter(|n| show_hidden || !n.name.starts_with('.'))
                .cloned()
                .collect();
            let selected_paths: std::collections::HashSet<PathBuf> =
                tab.selected_nodes.iter().map(|n| n.path.clone()).collect();
            (
                title,
                tab.listing_in_progress,
                items_owned,
                selected_paths,
                tab.clone(),
            )
        };
        let mut sorted: Vec<&VNode> = items_owned.iter().collect();
        Self::sort_items(&sort_tab, &mut sorted, &self.dir_sizes);

        let mut navigate_to: Option<PathBuf> = None;
        let mut launch_path: Option<PathBuf> = None;
        let mut close_split = false;
        let mut focus_split = false;
        let mut select: Option<VNode> = None;
        let dir_sizes = &self.dir_sizes;

        egui::SidePanel::right("split_pane")
            .resizable(true)
            .default_width(320.0)
            .min_width(180.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&title).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("×").on_hover_text("Close split").clicked() {
                            close_split = true;
                        }
                    });
                });
                ui.separator();

                if ui.ui_contains_pointer() && ui.input(|i| i.pointer.any_click()) {
                    focus_split = true;
                }

                if sorted.is_empty() {
                    if listing_in_progress {
                        ui.spinner();
                    } else {
                        ui.label(egui::RichText::new("Empty").weak());
                    }
                    return;
                }

                egui_extras::TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                    .column(egui_extras::Column::remainder().clip(true))
                    .column(egui_extras::Column::initial(70.0).clip(true))
                    .header(22.0, |mut header| {
                        header.col(|ui| {
                            ui.strong("Name");
                        });
                        header.col(|ui| {
                            ui.strong("Size");
                        });
                    })
                    .body(|body| {
                        body.rows(ROW_HEIGHT, sorted.len(), |mut row| {
                            let node = sorted[row.index()];
                            row.set_selected(selected_paths.contains(&node.path));
                            row.col(|ui| {
                                ui.horizontal(|ui| {
                                    ui.label(FerrisExplorerApp::kind_icon(node));
                                    ui.add(egui::Label::new(&node.name).truncate());
                                });
                            });
                            row.col(|ui| {
                                let text = if node.is_dir {
                                    match dir_sizes.get(&node.path) {
                                        Some(DirectorySizeState::Done(s)) => {
                                            FerrisExplorerApp::format_size(*s)
                                        }
                                        _ => "…".into(),
                                    }
                                } else {
                                    FerrisExplorerApp::format_size(node.size)
                                };
                                ui.add(egui::Label::new(text).truncate());
                            });
                            let response = row.response();
                            if response.clicked() {
                                select = Some(node.clone());
                                focus_split = true;
                            }
                            if response.double_clicked() {
                                if crate::core::is_navigable_directory(node) {
                                    navigate_to = Some(node.path.clone());
                                } else {
                                    launch_path = Some(node.path.clone());
                                }
                            }
                        });
                    });
            });

        if close_split {
            self.toggle_split();
            return;
        }
        if focus_split {
            self.focused_pane = crate::app::actions::PaneFocus::Split;
        }
        if let Some(node) = select {
            if let Some(tab) = self.split_tab.as_mut() {
                tab.selected_nodes = vec![node.clone()];
                tab.last_selected_path = Some(node.path);
            }
        }
        if let Some(path) = navigate_to {
            if let Some(id) = self.split_tab.as_ref().map(|t| t.id) {
                self.navigate_tab(id, path);
            }
        }
        if let Some(path) = launch_path {
            FerrisExplorerApp::launch_file(&path);
        }
    }

    pub fn sort_items(
        tab: &crate::tab::Tab,
        items: &mut [&VNode],
        dir_sizes: &HashMap<PathBuf, DirectorySizeState>,
    ) {
        let resolve_size = |node: &VNode| -> u64 {
            if node.is_dir {
                match dir_sizes.get(&node.path) {
                    Some(DirectorySizeState::Done(s)) => *s,
                    _ => node.size,
                }
            } else {
                node.size
            }
        };
        // `Reverse` flips the *comparison*, not the array, so elements that
        // compare equal (e.g. several directories still "Calculating", or
        // files written in the same second) keep their original relative
        // order in both directions -- reversing the sorted slice instead
        // would reverse ties too.
        let descending = tab.sort_direction == SortDirection::Descending;
        use std::cmp::Reverse;

        match (&tab.sort_column, descending) {
            (SortColumn::Name, false) => items.sort_by_cached_key(|n| n.name.to_lowercase()),
            (SortColumn::Name, true) => {
                items.sort_by_cached_key(|n| Reverse(n.name.to_lowercase()))
            }
            (SortColumn::Size, false) => items.sort_by_key(|n| resolve_size(n)),
            (SortColumn::Size, true) => items.sort_by_key(|n| Reverse(resolve_size(n))),
            (SortColumn::Modified, false) => items.sort_by_key(|n| n.modified_at),
            (SortColumn::Modified, true) => items.sort_by_key(|n| Reverse(n.modified_at)),
            (SortColumn::Kind, false) => {
                items.sort_by_cached_key(|n| FerrisExplorerApp::kind_label(n).to_string())
            }
            (SortColumn::Kind, true) => {
                items.sort_by_cached_key(|n| Reverse(FerrisExplorerApp::kind_label(n).to_string()))
            }
        }
    }

    pub fn column_header(
        ui: &mut egui::Ui,
        label: &str,
        width: f32,
        current_col: &SortColumn,
        current_dir: &SortDirection,
        this_col: SortColumn,
    ) -> Option<SortColumn> {
        let text = if *current_col == this_col {
            let arrow = match current_dir {
                SortDirection::Ascending => " 🔼",
                SortDirection::Descending => " 🔽",
            };
            egui::RichText::new(format!("{}{}", label, arrow))
                .strong()
                .color(crate::ui::helpers::COLOUR_ACCENT)
        } else {
            egui::RichText::new(label).strong()
        };

        if ui
            .add_sized([width, 22.0], egui::Button::new(text).frame(false))
            .clicked()
        {
            Some(this_col)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, is_dir: bool) -> VNode {
        VNode {
            name: name.to_string(),
            path: PathBuf::from("/tmp").join(name),
            size: 0,
            is_dir,
            is_symlink: false,
            modified_at: 0,
            created_at: 0,
            readonly: false,
            mime_type: String::new(),
        }
    }

    #[test]
    fn queues_every_directory_in_the_listing_not_just_visible_rows() {
        // The table is virtualized, so this must cover the whole listing --
        // far more entries than could ever be on screen at once.
        let items: Vec<VNode> = (0..500)
            .map(|i| node(&format!("d{i}"), i % 2 == 0))
            .collect();
        let mut cache = HashMap::new();
        let mut queued = Vec::new();

        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));

        assert_eq!(queued.len(), 250, "one request per directory");
        assert_eq!(cache.len(), 250, "files must not be cached");
        assert!(cache
            .values()
            .all(|s| *s == DirectorySizeState::Calculating));
    }

    #[test]
    fn does_not_requeue_on_later_frames() {
        // show_file_list runs every frame; without the Calculating marker this
        // would re-queue the whole listing 60 times a second.
        let items = vec![node("a", true), node("b", true)];
        let mut cache = HashMap::new();
        let mut queued = Vec::new();

        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));
        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));
        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));

        assert_eq!(queued.len(), 2);
    }

    #[test]
    fn does_not_requeue_settled_or_failed_directories() {
        let items = vec![
            node("done", true),
            node("failed", true),
            node("fresh", true),
        ];
        let mut cache = HashMap::new();
        cache.insert(PathBuf::from("/tmp/done"), DirectorySizeState::Done(123));
        cache.insert(PathBuf::from("/tmp/failed"), DirectorySizeState::Failed);
        let mut queued = Vec::new();

        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));

        assert_eq!(queued, vec![PathBuf::from("/tmp/fresh")]);
        // A completed size is not discarded by the pass.
        assert_eq!(
            cache[&PathBuf::from("/tmp/done")],
            DirectorySizeState::Done(123)
        );
    }

    #[test]
    fn queues_nothing_for_a_listing_of_only_files() {
        let items = vec![node("a.txt", false), node("b.rs", false)];
        let mut cache = HashMap::new();
        let mut queued = Vec::new();

        queue_dir_sizes(&items, &mut cache, |p| queued.push(p));

        assert!(queued.is_empty());
        assert!(cache.is_empty());
    }

    // ── sort_items ────────────────────────────────────────────────────────

    fn tab_sorted(col: SortColumn, dir: SortDirection) -> crate::tab::Tab {
        let mut tab = crate::tab::Tab::new(PathBuf::from("/tmp"));
        tab.sort_column = col;
        tab.sort_direction = dir;
        tab
    }

    fn names<'a>(items: &'a [&VNode]) -> Vec<&'a str> {
        items.iter().map(|n| n.name.as_str()).collect()
    }

    #[test]
    fn sort_items_by_name_is_case_insensitive_in_both_directions() {
        let items = [
            node("banana", false),
            node("Apple", false),
            node("cherry", false),
        ];
        let refs: Vec<&VNode> = items.iter().collect();
        let dir_sizes = HashMap::new();

        let mut asc = refs.clone();
        let tab = tab_sorted(SortColumn::Name, SortDirection::Ascending);
        FerrisExplorerApp::sort_items(&tab, &mut asc, &dir_sizes);
        assert_eq!(names(&asc), vec!["Apple", "banana", "cherry"]);

        let mut desc = refs;
        let tab = tab_sorted(SortColumn::Name, SortDirection::Descending);
        FerrisExplorerApp::sort_items(&tab, &mut desc, &dir_sizes);
        assert_eq!(names(&desc), vec!["cherry", "banana", "Apple"]);
    }

    #[test]
    fn sort_items_keeps_original_order_for_ties_in_both_directions() {
        // Regression: sorting ascending and then reversing the whole slice
        // (rather than reversing the comparison) would flip the relative
        // order of equal-size entries when sorting descending.
        let mut a = node("a", false);
        a.size = 10;
        let mut b = node("b", false);
        b.size = 10;
        let mut c = node("c", false);
        c.size = 10;
        let items = [a, b, c];
        let refs: Vec<&VNode> = items.iter().collect();
        let dir_sizes = HashMap::new();

        let mut asc = refs.clone();
        let tab = tab_sorted(SortColumn::Size, SortDirection::Ascending);
        FerrisExplorerApp::sort_items(&tab, &mut asc, &dir_sizes);
        assert_eq!(names(&asc), vec!["a", "b", "c"]);

        let mut desc = refs;
        let tab = tab_sorted(SortColumn::Size, SortDirection::Descending);
        FerrisExplorerApp::sort_items(&tab, &mut desc, &dir_sizes);
        assert_eq!(
            names(&desc),
            vec!["a", "b", "c"],
            "equal sizes must keep their original order regardless of direction"
        );
    }

    #[test]
    fn sort_items_by_kind_groups_types() {
        let items = [
            node("a.rs", false),
            node("b.txt", false),
            node("c.rs", false),
        ];
        let refs: Vec<&VNode> = items.iter().collect();
        let dir_sizes = HashMap::new();
        let mut sorted = refs;
        let tab = tab_sorted(SortColumn::Kind, SortDirection::Ascending);
        FerrisExplorerApp::sort_items(&tab, &mut sorted, &dir_sizes);
        let kinds: Vec<_> = sorted
            .iter()
            .map(|n| FerrisExplorerApp::kind_label(n))
            .collect();
        assert_eq!(kinds, vec!["Rust Source", "Rust Source", "Text"]);
    }
}
