use std::path::PathBuf;

use eframe::egui;

use crate::app::messages::ViewportMessage;
use crate::app::FerrisExplorerApp;
use crate::core::VNode;
use crate::search::fuzzy_match;
use crate::ui::helpers::{COLOUR_OVERLAY_BG, COLOUR_OVERLAY_BORDER, COLOUR_SELECTED_ROW};

impl FerrisExplorerApp {
    pub fn show_detached_viewports(&mut self, ctx: &egui::Context) {
        let tx = self.tx.clone();
        let mut listings_needed = Vec::new();

        // Callback runs synchronously, so the tab can be borrowed in place.
        for (vp_id, tab) in &mut self.detached_tabs {
            let vp_id = *vp_id;
            let tx = tx.clone();
            let mut navigate_to: Option<PathBuf> = None;
            let mut launch_path: Option<PathBuf> = None;

            ctx.show_viewport_immediate(
                vp_id,
                egui::ViewportBuilder::default()
                    .with_title(format!(
                        "FerrisExplorer - {}",
                        tab.current_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "/".to_string())
                    ))
                    .with_inner_size([800.0, 500.0]),
                |ctx, _| {
                    crate::ui::helpers::apply_theme(ctx);

                    egui::TopBottomPanel::top("detached_top").show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(tab.current_dir.to_string_lossy().to_string());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.button("Merge Back").clicked() {
                                        let _ = tx
                                            .send(ViewportMessage::Remerge(Box::new(tab.clone())));
                                        let _ = tx.send(ViewportMessage::Close(vp_id));
                                    }
                                    ui.add(
                                        egui::TextEdit::singleline(&mut tab.search_query)
                                            .desired_width(120.0),
                                    );
                                },
                            );
                        });
                    });

                    egui::CentralPanel::default().show(ctx, |ui| {
                        let filtered: Vec<&VNode> = tab
                            .items
                            .iter()
                            .filter(|n| fuzzy_match(&n.name, &tab.search_query))
                            .collect();

                        if filtered.is_empty() {
                            ui.label(egui::RichText::new("No files found.").weak());
                        } else {
                            let avail = ui.available_width().max(300.0);
                            let col_name = (avail * 0.55).max(120.0);
                            let col_size = (avail * 0.20).max(60.0);
                            let col_mod = (avail * 0.25).max(80.0);

                            egui_extras::TableBuilder::new(ui)
                                .striped(true)
                                .resizable(true)
                                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                                .column(
                                    egui_extras::Column::initial(col_name)
                                        .at_least(100.0)
                                        .clip(true),
                                )
                                .column(
                                    egui_extras::Column::initial(col_size)
                                        .at_least(60.0)
                                        .clip(true),
                                )
                                .column(
                                    egui_extras::Column::initial(col_mod)
                                        .at_least(80.0)
                                        .clip(true),
                                )
                                .header(20.0, |mut header| {
                                    header.col(|ui| {
                                        ui.strong("Name");
                                    });
                                    header.col(|ui| {
                                        ui.strong("Size");
                                    });
                                    header.col(|ui| {
                                        ui.strong("Modified");
                                    });
                                })
                                .body(|body| {
                                    body.rows(20.0, filtered.len(), |mut row| {
                                        let node = filtered[row.index()];
                                        row.col(|ui| {
                                            let resp = ui.selectable_label(false, &node.name);
                                            if resp.double_clicked() {
                                                if crate::core::is_navigable_directory(node) {
                                                    navigate_to = Some(node.path.clone());
                                                } else {
                                                    launch_path = Some(node.path.clone());
                                                }
                                            }
                                        });
                                        row.col(|ui| {
                                            let size_str = if node.is_dir {
                                                if node.size > 0 {
                                                    FerrisExplorerApp::format_size(node.size)
                                                } else {
                                                    "--".to_string()
                                                }
                                            } else {
                                                FerrisExplorerApp::format_size(node.size)
                                            };
                                            ui.label(size_str);
                                        });
                                        row.col(|ui| {
                                            ui.label(FerrisExplorerApp::format_timestamp(
                                                node.modified_at,
                                            ));
                                        });
                                    });
                                });
                        }
                    });

                    if ctx.input(|i| i.viewport().close_requested()) {
                        let _ = tx.send(ViewportMessage::Close(vp_id));
                    }
                },
            );

            if let Some(path) = navigate_to {
                tab.search_query.clear();
                tab.search_results.clear();
                tab.search_error = None;
                tab.current_dir = path;
                tab.begin_async_listing();
                listings_needed.push(tab.id);
            }
            if let Some(path) = launch_path {
                FerrisExplorerApp::launch_file(&path);
            }
        }
        for id in listings_needed {
            self.schedule_listing(id);
        }
    }
}

impl FerrisExplorerApp {
    pub fn show_space_hoggers_window(&mut self, ctx: &egui::Context) {
        if !self.show_space_hoggers {
            return;
        }

        let mut open = true;

        egui::Window::new("Space Usage Finder")
            .open(&mut open)
            .resizable(true)
            .default_size([700.0, 450.0])
            .show(ctx, |ui| {
                ui.label("Largest folders in the search index.");
                ui.add_space(4.0);

                if !self.space_hoggers_in_progress && ui.button("Recalculate").clicked() {
                    self.start_space_hogger_scan();
                }
                ui.separator();

                if self.space_hoggers_in_progress {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Analysing index...");
                    });
                } else if let Some(err) = &self.space_hoggers_error {
                    ui.colored_label(egui::Color32::RED, format!("Error: {}", err));
                } else if self.space_hoggers_results.is_empty() {
                    ui.label("No data. Ensure your index is built and click Recalculate.");
                } else {
                    ui.label("Top space-consuming directories:");
                    ui.add_space(4.0);

                    let total_w = ui.available_width();
                    let min_col = 70.0_f32;
                    let col_size_w = min_col.max(total_w * 0.12);
                    let col_act_w = min_col.max(total_w * 0.10);
                    let col_path_w = (total_w - col_size_w - col_act_w).max(min_col * 3.0);

                    egui_extras::TableBuilder::new(ui)
                        .striped(true)
                        .resizable(true)
                        .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                        .column(
                            egui_extras::Column::initial(col_path_w)
                                .at_least(100.0)
                                .clip(true),
                        )
                        .column(
                            egui_extras::Column::initial(col_size_w)
                                .at_least(60.0)
                                .clip(true),
                        )
                        .column(
                            egui_extras::Column::initial(col_act_w)
                                .at_least(60.0)
                                .clip(true),
                        )
                        .header(20.0, |mut header| {
                            header.col(|ui| {
                                ui.strong("Directory Path");
                            });
                            header.col(|ui| {
                                ui.strong("Size");
                            });
                            header.col(|ui| {
                                ui.strong("Action");
                            });
                        })
                        .body(|mut body| {
                            let results = self.space_hoggers_results.clone();
                            for (path, size) in results {
                                body.row(20.0, |mut row| {
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(path.to_string_lossy().to_string())
                                                .truncate(),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.label(FerrisExplorerApp::format_size(size));
                                    });
                                    row.col(|ui| {
                                        if ui.small_button("Go To").clicked() {
                                            let id = self.tabs[self.active_tab_idx].id;
                                            self.navigate_tab(id, path.clone());
                                        }
                                    });
                                });
                            }
                        });
                }
            });

        self.show_space_hoggers = open;
    }
}

impl FerrisExplorerApp {
    pub fn show_global_search_overlay(&mut self, ctx: &egui::Context) {
        if !self.show_overlay {
            return;
        }

        let screen = ctx.screen_rect();
        let overlay_w = screen.width() * 0.6;
        let overlay_h = screen.height() * 0.7;

        egui::Area::new(egui::Id::new("overlay_backdrop"))
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.painter().rect_filled(
                    screen,
                    egui::Rounding::ZERO,
                    egui::Color32::from_black_alpha(180),
                );
            });

        let overlay_rect =
            egui::Rect::from_center_size(screen.center(), egui::Vec2::new(overlay_w, overlay_h));

        egui::Area::new(egui::Id::new("search_overlay"))
            .fixed_pos(overlay_rect.min)
            .interactable(true)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(COLOUR_OVERLAY_BG)
                    .stroke(egui::Stroke::new(1.0_f32, COLOUR_OVERLAY_BORDER))
                    .show(ui, |ui| {
                        ui.set_min_size(egui::Vec2::new(overlay_w, overlay_h));

                        ui.add_space(12.0);
                        let search_resp = ui.add_sized(
                            [overlay_w - 24.0, 36.0],
                            egui::TextEdit::singleline(&mut self.overlay_query)
                                .hint_text("Search all files and folders...")
                                .font(egui::TextStyle::Body)
                                .desired_width(f32::INFINITY)
                                .id(egui::Id::new("overlay_search_input")),
                        );
                        ctx.memory_mut(|mem| {
                            mem.request_focus(egui::Id::new("overlay_search_input"))
                        });

                        if self.overlay_query != self.overlay_last_query {
                            self.overlay_last_query.clone_from(&self.overlay_query);
                            self.request_overlay_search();
                        }

                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(4.0);

                        let count = self.overlay_results.len();

                        if self.overlay_query.is_empty() {
                            ui.label(egui::RichText::new("Recent searches:").strong());
                            ui.add_space(4.0);
                            for hist in self.search_history.iter().take(8) {
                                if ui.selectable_label(false, hist.as_str()).clicked() {
                                    self.overlay_query = hist.clone();
                                }
                            }
                            if self.search_history.is_empty() {
                                ui.label(
                                    egui::RichText::new(
                                        "No recent searches. Start typing to search indexed files.",
                                    )
                                    .weak(),
                                );
                            }
                        } else if self.overlay_in_progress && count == 0 {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Searching...");
                            });
                        } else if count == 0 {
                            ui.label(egui::RichText::new("No results found.").weak());
                        } else {
                            ui.label(format!("{} results", count));
                            ui.add_space(4.0);

                            if self.overlay_selected_idx >= count {
                                self.overlay_selected_idx = count.saturating_sub(1);
                            }
                            if search_resp.changed() {
                                self.overlay_selected_idx = 0;
                            }

                            if ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                            }) {
                                self.overlay_selected_idx =
                                    (self.overlay_selected_idx + 1).min(count - 1);
                            }
                            if ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                            }) {
                                self.overlay_selected_idx =
                                    self.overlay_selected_idx.saturating_sub(1);
                            }
                            let mut overlay_go: Option<(bool, PathBuf)> = None;
                            if ctx.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                            }) {
                                if let Some(node) =
                                    self.overlay_results.get(self.overlay_selected_idx)
                                {
                                    overlay_go = Some((
                                        crate::core::is_navigable_directory(node),
                                        node.path.clone(),
                                    ));
                                    self.show_overlay = false;
                                }
                            }

                            let result_h = (overlay_h - 160.0).max(100.0);
                            egui::ScrollArea::vertical()
                                .max_height(result_h)
                                .show(ui, |ui| {
                                    for (idx, node) in self.overlay_results.iter().enumerate() {
                                        let is_sel = idx == self.overlay_selected_idx;

                                        let row_rect = egui::Rect::from_min_size(
                                            ui.cursor().min,
                                            egui::Vec2::new(overlay_w - 24.0, 28.0),
                                        );
                                        let bg = if is_sel {
                                            COLOUR_SELECTED_ROW
                                        } else {
                                            egui::Color32::TRANSPARENT
                                        };
                                        ui.painter().rect_filled(
                                            row_rect,
                                            egui::Rounding::same(4.0),
                                            bg,
                                        );

                                        ui.horizontal(|ui| {
                                            ui.set_height(28.0);
                                            let label = format!(
                                                "{}  --  {}  --  {}",
                                                node.name,
                                                FerrisExplorerApp::format_size(node.size),
                                                node.path.to_string_lossy(),
                                            );
                                            if ui.selectable_label(is_sel, &label).clicked() {
                                                overlay_go = Some((
                                                    crate::core::is_navigable_directory(node),
                                                    node.path.clone(),
                                                ));
                                                self.overlay_selected_idx = idx;
                                                self.show_overlay = false;
                                            }
                                        });
                                    }
                                });

                            if let Some((navigable, path)) = overlay_go {
                                if navigable {
                                    let id = self.tabs[self.active_tab_idx].id;
                                    self.navigate_tab(id, path);
                                } else {
                                    FerrisExplorerApp::launch_file(&path);
                                }
                            }
                        }

                        ui.add_space(8.0);
                    });
            });
    }
}
