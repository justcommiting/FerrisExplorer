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
fn queue_dir_sizes(
    items: &[VNode],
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
    pub fn show_file_list(&mut self, ctx: &egui::Context, provider: &LocalFileProvider) {
        let active_idx = self.active_tab_idx;

        let is_searching = self.tabs[active_idx].is_searching();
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

        let mut sorted_items = self.tabs[active_idx].display_items().to_vec();
        Self::sort_items(&self.tabs[active_idx], &mut sorted_items, &self.dir_sizes);

        {
            // Disjoint field borrows: the queue is read while the cache is
            // written.
            let worker = &self.dir_size_worker;
            queue_dir_sizes(&sorted_items, &mut self.dir_sizes, |path| {
                worker.spawn(path)
            });
        }

        // Borrowed for the duration of the panel closure only; `self.dir_sizes`
        // is mutated again once the closure has returned.
        let dir_size_snapshot: &HashMap<PathBuf, DirectorySizeState> = &self.dir_sizes;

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

        egui::CentralPanel::default().show(ctx, |ui| {
            ui.label(&header_text);
            ui.separator();
            ui.add_space(2.0);

            if sorted_items.is_empty() {
                if is_searching {
                    ui.label(egui::RichText::new("No matching files found.").weak());
                } else {
                    ui.label(egui::RichText::new("This folder is empty.").weak());
                }
                return;
            }

            let total_width = ui.available_width().max(400.0);
            let raw_name = (total_width * 0.45).max(120.0);
            let raw_size = (total_width * 0.15).max(60.0);
            let raw_mod = (total_width * 0.22).max(80.0);
            let raw_kind = (total_width * 0.18).max(60.0);

            let current_modifiers = ui.ctx().input(|i| i.modifiers);

            egui_extras::TableBuilder::new(ui)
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
                )
                .sense(egui::Sense::click())
                .header(20.0, |mut header| {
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
                        ui.label(egui::RichText::new("Kind"));
                    });
                })
                // Virtualized: only the rows actually on screen are built.
                // Laying out every row meant a 10,000-entry directory ran
                // 10,000 row closures per frame.
                .body(|body| {
                    body.rows(ROW_HEIGHT, sorted_items.len(), |mut row| {
                        let node = &sorted_items[row.index()];
                        {
                            let is_selected = selected_paths.contains(&node.path);
                            row.set_selected(is_selected);

                            row.col(|ui| {
                                ui.add(egui::Label::new(&node.name).truncate());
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
                                if node.is_dir {
                                    navigate_to = Some(node.path.clone());
                                } else {
                                    launch_path = Some(node.path.clone());
                                }
                            }

                            let node_path = node.path.clone();
                            let node_is_dir = node.is_dir;
                            let node_is_also_selected = is_selected;
                            let selected_count_snapshot = selected_paths.len();
                            response.context_menu(|ui| {
                                if ui.button("Open").clicked() {
                                    if node_is_dir {
                                        navigate_to = Some(node_path.clone());
                                    } else {
                                        launch_path = Some(node_path.clone());
                                    }
                                    ui.close_menu();
                                }
                                if ui.button(FerrisExplorerApp::reveal_label()).clicked() {
                                    let _ = crate::sys::reveal_in_finder(&node_path);
                                    ui.close_menu();
                                }
                                if ui.button("Copy Path").clicked() {
                                    ui.output_mut(|o| {
                                        o.copied_text = node_path.to_string_lossy().to_string();
                                    });
                                    ui.close_menu();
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
                    let tab = &mut self.tabs[active_idx];
                    if let Some(anchor_path) = anchor {
                        let positions: Vec<usize> = sorted_items
                            .iter()
                            .enumerate()
                            .filter(|(_, n)| n.path == anchor_path || n.path == node.path)
                            .map(|(i, _)| i)
                            .collect();
                        if positions.len() >= 2 {
                            let start = *positions.iter().min().unwrap();
                            let end = *positions.iter().max().unwrap();
                            let range_nodes: Vec<VNode> = sorted_items[start..=end].to_vec();
                            let mut merged: Vec<VNode> = tab
                                .selected_nodes
                                .iter()
                                .filter(|n| {
                                    !sorted_items[start..=end].iter().any(|r| r.path == n.path)
                                })
                                .cloned()
                                .collect();
                            merged.extend(range_nodes);
                            tab.selected_nodes = merged;
                        } else {
                            tab.selected_nodes = vec![node.clone()];
                            tab.last_selected_path = Some(node.path.clone());
                        }
                    } else {
                        tab.selected_nodes = vec![node.clone()];
                        tab.last_selected_path = Some(node.path.clone());
                    }
                }
            }
        }
        if let Some(path) = navigate_to {
            self.tabs[active_idx].navigate_to(path, provider);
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
    }

    pub fn sort_items(
        tab: &crate::tab::Tab,
        items: &mut [VNode],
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

        match tab.sort_column {
            SortColumn::Name => {
                items.sort_by(|a, b| {
                    let cmp = a.name.to_lowercase().cmp(&b.name.to_lowercase());
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
            }
            SortColumn::Size => {
                items.sort_by(|a, b| {
                    let cmp = resolve_size(a).cmp(&resolve_size(b));
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
            }
            SortColumn::Modified => {
                items.sort_by(|a, b| {
                    let cmp = a.modified_at.cmp(&b.modified_at);
                    if tab.sort_direction == SortDirection::Descending {
                        cmp.reverse()
                    } else {
                        cmp
                    }
                });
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
                SortDirection::Ascending => " ^",
                SortDirection::Descending => " v",
            };
            format!("{}{}", label, arrow)
        } else {
            label.to_string()
        };

        if ui
            .add_sized(
                [width, 20.0],
                egui::Button::new(egui::RichText::new(text)).frame(false),
            )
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
}
