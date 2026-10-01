use std::path::{Path, PathBuf};

use eframe::egui;

use crate::app::persistence::{FavoritesStore, SavedSearch, SavedSearchesStore};
use crate::app::FerrisExplorerApp;
use crate::commands::{self, CommandId};
use crate::core::LocalFileProvider;
use crate::ops::{self, OpKind};
use crate::sort::{SortColumn, SortDirection};
use crate::tab::Tab;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneFocus {
    Primary,
    Split,
}

#[derive(Clone, Debug)]
pub struct FileClipboard {
    pub cut: bool,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum PromptKind {
    Rename { path: PathBuf, draft: String },
    NewFolder { draft: String },
    MoveTo { draft: String },
    SaveSearch { draft: String },
}

impl FerrisExplorerApp {
    pub(crate) fn focused_tab(&self) -> &Tab {
        match self.focused_pane {
            PaneFocus::Split => self
                .split_tab
                .as_ref()
                .unwrap_or(&self.tabs[self.active_tab_idx]),
            PaneFocus::Primary => &self.tabs[self.active_tab_idx],
        }
    }

    pub(crate) fn focused_tab_mut(&mut self) -> &mut Tab {
        match (self.focused_pane, self.split_tab.as_mut()) {
            (PaneFocus::Split, Some(tab)) => tab,
            _ => &mut self.tabs[self.active_tab_idx],
        }
    }

    pub(crate) fn focused_tab_id(&self) -> crate::tab::TabId {
        self.focused_tab().id
    }

    pub(crate) fn typing_in_field(&self, ctx: &egui::Context) -> bool {
        if self.show_overlay || self.show_command_palette || self.editing_location {
            return true;
        }
        if self.prompt.is_some() {
            return true;
        }
        ctx.memory(|m| {
            m.focused().is_some_and(|id| {
                id == egui::Id::new("search_input")
                    || id == egui::Id::new("overlay_search_input")
                    || id == egui::Id::new("location_input")
                    || id == egui::Id::new("palette_input")
                    || id == egui::Id::new("prompt_input")
            })
        })
    }

    pub fn dispatch(&mut self, cmd: CommandId, ctx: &egui::Context) {
        match cmd {
            CommandId::FocusLocation => {
                self.editing_location = true;
                self.location_text = self
                    .focused_tab()
                    .current_dir
                    .to_string_lossy()
                    .into_owned();
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("location_input")));
            }
            CommandId::CommandPalette => {
                self.show_command_palette = !self.show_command_palette;
                self.palette_query.clear();
                self.palette_selected = 0;
                self.show_overlay = false;
            }
            CommandId::FocusSearch => {
                ctx.memory_mut(|m| m.request_focus(egui::Id::new("search_input")));
            }
            CommandId::NewTab => {
                let dir = self.tabs[self.active_tab_idx].current_dir.clone();
                let mut tab = Tab::new(dir);
                tab.begin_async_listing();
                let id = tab.id;
                self.tabs.push(tab);
                self.active_tab_idx = self.tabs.len() - 1;
                self.schedule_listing(id);
            }
            CommandId::CloseTab => {
                if self.tabs.len() > 1 {
                    self.close_docked_tab(self.active_tab_idx);
                }
            }
            CommandId::SplitPane => self.toggle_split(),
            CommandId::Back => {
                let id = self.focused_tab_id();
                if let Some(path) = self.focused_tab_mut().history_back() {
                    self.navigate_tab_inner(id, path, false);
                }
            }
            CommandId::Forward => {
                let id = self.focused_tab_id();
                if let Some(path) = self.focused_tab_mut().history_forward() {
                    self.navigate_tab_inner(id, path, false);
                }
            }
            CommandId::Preview => {
                self.show_preview_overlay = !self.show_preview_overlay;
            }
            CommandId::TogglePreview => {
                self.show_preview_overlay = !self.show_preview_overlay;
            }
            CommandId::Open => self.open_selection(),
            CommandId::Copy => self.set_clipboard(false),
            CommandId::Cut => self.set_clipboard(true),
            CommandId::Paste => self.paste_clipboard(),
            CommandId::Refresh => {
                let id = self.focused_tab_id();
                if let Some(tab) = self.tab_by_id_mut(id) {
                    tab.begin_async_listing();
                }
                self.schedule_listing(id);
                self.request_git_status();
            }
            CommandId::CopyPath => {
                self.copy_text(ctx, |n, _| n.path.to_string_lossy().into_owned())
            }
            CommandId::CopyRelativePath => {
                let root = self.focused_tab().current_dir.clone();
                self.copy_text(ctx, move |n, _| {
                    n.path
                        .strip_prefix(&root)
                        .unwrap_or(&n.path)
                        .to_string_lossy()
                        .into_owned()
                });
            }
            CommandId::CopyFilename => self.copy_text(ctx, |n, _| n.name.clone()),
            CommandId::Rename => {
                if let Some(node) = self.focused_tab().selected_nodes.first() {
                    self.prompt = Some(PromptKind::Rename {
                        path: node.path.clone(),
                        draft: node.name.clone(),
                    });
                }
            }
            CommandId::NewTerminal => {
                let dir = self.focused_tab().current_dir.clone();
                ops::open_terminal(&dir);
            }
            CommandId::Delete => {
                let tab = self.focused_tab();
                if !tab.selected_nodes.is_empty() {
                    self.confirm_delete = Some(
                        tab.selected_nodes
                            .iter()
                            .map(|n| (n.path.clone(), n.is_dir))
                            .collect(),
                    );
                }
            }
            CommandId::NewFolder => {
                self.prompt = Some(PromptKind::NewFolder {
                    draft: "untitled folder".into(),
                });
            }
            CommandId::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
            }
            CommandId::ToggleDetails => {
                self.show_details = !self.show_details;
            }
            CommandId::CalculateDirSize => {
                let tab = self.focused_tab_mut();
                if tab.analyzing {
                    return;
                }
                let target = tab
                    .selected_nodes
                    .first()
                    .filter(|n| n.is_dir)
                    .map(|n| n.path.clone())
                    .unwrap_or_else(|| tab.current_dir.clone());
                tab.analyzing = true;
                tab.analyzer_target = Some(target.clone());
                tab.analyzer_result = None;
                let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                tab.analyzer_cancel = Some(cancel.clone());
                let id = tab.id;
                self.analyzer_workers
                    .push(crate::app::workers::AnalyzerWorker::start(
                        id, target, cancel,
                    ));
            }
            CommandId::SortByName => self.set_sort(SortColumn::Name),
            CommandId::SortBySize => self.set_sort(SortColumn::Size),
            CommandId::SortByModified => self.set_sort(SortColumn::Modified),
            CommandId::SortByKind => self.set_sort(SortColumn::Kind),
            CommandId::GitDiff => {
                if let Some(node) = self.focused_tab().selected_nodes.first() {
                    let _ = crate::git::open_diff(&node.path);
                }
            }
            CommandId::GitStatus => {
                let dir = self.focused_tab().current_dir.clone();
                self.tabs[self.active_tab_idx].search_query = "git:modified".into();
                self.execute_search();
                let _ = dir;
            }
            CommandId::OpenRepository => {
                if let Some(root) = crate::git::discover_root(&self.focused_tab().current_dir) {
                    let id = self.focused_tab_id();
                    self.navigate_tab(id, root);
                }
            }
            CommandId::Duplicate => self.duplicate_selection(),
            CommandId::Compress => self.compress_selection(),
            CommandId::SelectAll => {
                self.focused_tab_mut().select_all_visible();
            }
            CommandId::GoToParent => {
                if let Some(parent) = self.focused_tab().current_dir.parent() {
                    let parent = parent.to_path_buf();
                    let id = self.focused_tab_id();
                    self.navigate_tab(id, parent);
                }
            }
            CommandId::SaveSearch => {
                let q = self.focused_tab().search_query.clone();
                if !q.is_empty() {
                    self.prompt = Some(PromptKind::SaveSearch { draft: q });
                }
            }
            CommandId::OpenInEditor => {
                if let Some(node) = self.focused_tab().selected_nodes.first() {
                    ops::open_in_editor(&node.path);
                }
            }
            CommandId::SwitchTab1
            | CommandId::SwitchTab2
            | CommandId::SwitchTab3
            | CommandId::SwitchTab4
            | CommandId::SwitchTab5
            | CommandId::SwitchTab6
            | CommandId::SwitchTab7
            | CommandId::SwitchTab8
            | CommandId::SwitchTab9 => {
                if let Some(idx) = commands::tab_index(cmd) {
                    if idx < self.tabs.len() {
                        self.active_tab_idx = idx;
                        self.focused_pane = PaneFocus::Primary;
                    }
                }
            }
        }
    }

    fn set_sort(&mut self, col: SortColumn) {
        let tab = self.focused_tab_mut();
        if tab.sort_column == col {
            tab.sort_direction = match tab.sort_direction {
                SortDirection::Ascending => SortDirection::Descending,
                SortDirection::Descending => SortDirection::Ascending,
            };
        } else {
            tab.sort_column = col;
            tab.sort_direction = SortDirection::Ascending;
        }
    }

    fn set_clipboard(&mut self, cut: bool) {
        let paths: Vec<PathBuf> = self
            .focused_tab()
            .selected_nodes
            .iter()
            .map(|n| n.path.clone())
            .collect();
        if !paths.is_empty() {
            self.clipboard = Some(FileClipboard { cut, paths });
        }
    }

    fn copy_text(
        &mut self,
        ctx: &egui::Context,
        fmt: impl Fn(&crate::core::VNode, &Path) -> String,
    ) {
        let root = self.focused_tab().current_dir.clone();
        let text = self
            .focused_tab()
            .selected_nodes
            .iter()
            .map(|n| fmt(n, &root))
            .collect::<Vec<_>>()
            .join("\n");
        if !text.is_empty() {
            ctx.copy_text(text);
        }
    }

    fn paste_clipboard(&mut self) {
        let Some(clip) = self.clipboard.clone() else {
            return;
        };
        let dest = self.focused_tab().current_dir.clone();
        let id = ops::next_id();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        ops::spawn_copy(id, clip.paths, dest, clip.cut, cancel, self.op_tx.clone());
        if clip.cut {
            self.clipboard = None;
        }
    }

    fn open_selection(&mut self) {
        let nodes = self.focused_tab().selected_nodes.clone();
        if nodes.is_empty() {
            return;
        }
        if nodes.len() == 1 && crate::core::is_navigable_directory(&nodes[0]) {
            let id = self.focused_tab_id();
            self.navigate_tab(id, nodes[0].path.clone());
            return;
        }
        for n in &nodes {
            if crate::core::is_navigable_directory(n) {
                let id = self.focused_tab_id();
                self.navigate_tab(id, n.path.clone());
            } else {
                FerrisExplorerApp::launch_file(&n.path);
            }
        }
    }

    fn duplicate_selection(&mut self) {
        let sources: Vec<PathBuf> = self
            .focused_tab()
            .selected_nodes
            .iter()
            .map(|n| n.path.clone())
            .collect();
        if sources.is_empty() {
            return;
        }
        let dest_dir = self.focused_tab().current_dir.clone();
        let id = ops::next_id();
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tx = self.op_tx.clone();
        std::thread::spawn(move || {
            let mut first_err = None;
            let started = std::time::Instant::now();
            for src in &sources {
                let dest = ops::unique_sibling(src);
                let mut bytes = 0u64;
                if let Err(e) = ops::copy_recursive(src, &dest, &cancel, &mut |n| bytes += n) {
                    first_err = Some(e);
                    break;
                }
                let _ = dest_dir;
            }
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            let _ = tx.send(crate::ops::OpProgress {
                id,
                kind: OpKind::Duplicate,
                message: if first_err.is_some() {
                    "Duplicate failed".into()
                } else {
                    "Duplicated".into()
                },
                bytes_done: 0,
                bytes_total: 0,
                files_done: sources.len() as u64,
                files_total: sources.len() as u64,
                error: first_err,
                done: true,
                bytes_per_sec: (0.0 / elapsed) as u64,
            });
        });
    }

    fn compress_selection(&mut self) {
        let Some(node) = self.focused_tab().selected_nodes.first() else {
            return;
        };
        let src = node.path.clone();
        let dest = {
            let parent = src.parent().unwrap_or_else(|| Path::new("."));
            let stem = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "archive".into());
            parent.join(format!("{stem}.zip"))
        };
        let dest = if dest.exists() {
            ops::unique_sibling(&dest)
        } else {
            dest
        };
        let id = ops::next_id();
        let tx = self.op_tx.clone();
        std::thread::spawn(move || {
            let result = ops::compress(&src, &dest);
            let _ = tx.send(crate::ops::OpProgress {
                id,
                kind: OpKind::Compress,
                message: if result.is_ok() {
                    "Compressed".into()
                } else {
                    "Compress failed".into()
                },
                bytes_done: 0,
                bytes_total: 0,
                files_done: 1,
                files_total: 1,
                error: result.err(),
                done: true,
                bytes_per_sec: 0,
            });
        });
    }

    pub(crate) fn toggle_split(&mut self) {
        if self.split_tab.is_some() {
            if let Some(mut tab) = self.split_tab.take() {
                tab.shutdown();
            }
            self.focused_pane = PaneFocus::Primary;
            return;
        }
        let dir = self.tabs[self.active_tab_idx].current_dir.clone();
        let mut tab = Tab::new(dir);
        tab.begin_async_listing();
        let id = tab.id;
        self.split_tab = Some(tab);
        self.focused_pane = PaneFocus::Split;
        self.schedule_listing(id);
    }

    pub(crate) fn add_favorite(&mut self, path: PathBuf) {
        if !self.favorites.contains(&path) {
            self.favorites.push(path);
            FavoritesStore::save(&self.favorites);
        }
    }

    pub(crate) fn remove_favorite(&mut self, path: &Path) {
        self.favorites.retain(|p| p != path);
        FavoritesStore::save(&self.favorites);
    }

    pub(crate) fn save_named_search(&mut self, name: String, query: String) {
        if query.is_empty() {
            return;
        }
        if let Some(existing) = self.saved_searches.iter_mut().find(|s| s.name == name) {
            existing.query = query;
        } else {
            self.saved_searches.push(SavedSearch { name, query });
        }
        SavedSearchesStore::save(&self.saved_searches);
    }

    /// Surface a failure in the operations list instead of swallowing it.
    fn report_op_error(&self, message: &str, error: String) {
        let _ = self.op_tx.send(crate::ops::OpProgress {
            id: ops::next_id(),
            kind: OpKind::Move,
            message: message.into(),
            bytes_done: 0,
            bytes_total: 0,
            files_done: 0,
            files_total: 1,
            error: Some(error),
            done: true,
            bytes_per_sec: 0,
        });
    }

    pub(crate) fn submit_prompt(&mut self) {
        let Some(prompt) = self.prompt.take() else {
            return;
        };
        match prompt {
            PromptKind::Rename { path, draft } => {
                let parent = path.parent().unwrap_or_else(|| Path::new("."));
                if let Ok(dest) = ops::safe_child(parent, &draft) {
                    if let Err(e) = rename_without_clobbering(&path, &dest) {
                        self.report_op_error("Rename failed", format!("{}: {e}", path.display()));
                    }
                    let id = self.focused_tab_id();
                    if let Some(tab) = self.tab_by_id_mut(id) {
                        tab.begin_async_listing();
                    }
                    self.schedule_listing(id);
                }
            }
            PromptKind::NewFolder { draft } => {
                let dir = self.focused_tab().current_dir.clone();
                if let Ok(dest) = ops::safe_child(&dir, &draft) {
                    if let Err(e) = std::fs::create_dir(&dest) {
                        self.report_op_error(
                            "New folder failed",
                            format!("{}: {e}", dest.display()),
                        );
                    }
                    let id = self.focused_tab_id();
                    if let Some(tab) = self.tab_by_id_mut(id) {
                        tab.begin_async_listing();
                    }
                    self.schedule_listing(id);
                }
            }
            PromptKind::MoveTo { draft } => {
                let dest_dir = expand_user_path(&draft);
                let sources: Vec<PathBuf> = self
                    .focused_tab()
                    .selected_nodes
                    .iter()
                    .map(|n| n.path.clone())
                    .collect();
                if dest_dir.is_dir() && !sources.is_empty() {
                    let id = ops::next_id();
                    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                    ops::spawn_copy(id, sources, dest_dir, true, cancel, self.op_tx.clone());
                }
            }
            PromptKind::SaveSearch { draft } => {
                let query = self.focused_tab().search_query.clone();
                let name = if draft.is_empty() {
                    query.clone()
                } else {
                    draft
                };
                self.save_named_search(name, query);
            }
        }
    }

    pub(crate) fn request_git_status(&mut self) {
        let dir = self.focused_tab().current_dir.clone();
        let tx = self.git_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::git::query(&dir));
        });
    }

    pub(crate) fn sync_watches(&self) {
        let mut dirs: Vec<PathBuf> = self.tabs.iter().map(|t| t.current_dir.clone()).collect();
        if let Some(tab) = &self.split_tab {
            dirs.push(tab.current_dir.clone());
        }
        dirs.sort();
        dirs.dedup();
        self.watcher.watch_dirs(dirs);
    }
}

pub fn expand_user_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return crate::sys::get_home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return crate::sys::get_home_dir().join(rest);
    }
    PathBuf::from(raw)
}

impl FerrisExplorerApp {
    pub(crate) fn handle_keyboard_shortcuts(
        &mut self,
        ctx: &egui::Context,
        _provider: &LocalFileProvider,
    ) {
        let cmd = egui::Modifiers::COMMAND;
        let cmd_shift = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
        let typing = self.typing_in_field(ctx);

        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::K)) {
            self.dispatch(CommandId::CommandPalette, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::P)) {
            self.show_overlay = !self.show_overlay;
            if self.show_overlay {
                self.show_command_palette = false;
                self.overlay_query.clear();
                self.overlay_last_query.clear();
                self.overlay_results.clear();
                self.overlay_selected_idx = 0;
            }
        }
        if self.show_overlay
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.show_overlay = false;
        }
        if self.show_command_palette
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.show_command_palette = false;
        }
        if self.show_preview_overlay
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.show_preview_overlay = false;
        }
        if self.editing_location
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.editing_location = false;
        }
        if self.prompt.is_some()
            && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.prompt = None;
        }

        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::L)) {
            self.dispatch(CommandId::FocusLocation, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::F)) {
            self.dispatch(CommandId::FocusSearch, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::T)) {
            self.dispatch(CommandId::NewTab, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::W)) {
            self.dispatch(CommandId::CloseTab, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::D)) {
            self.dispatch(CommandId::SplitPane, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::OpenBracket)) {
            self.dispatch(CommandId::Back, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::CloseBracket)) {
            self.dispatch(CommandId::Forward, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::R)) {
            self.dispatch(CommandId::Refresh, ctx);
        }

        for (key, n) in [
            (egui::Key::Num1, 1u8),
            (egui::Key::Num2, 2),
            (egui::Key::Num3, 3),
            (egui::Key::Num4, 4),
            (egui::Key::Num5, 5),
            (egui::Key::Num6, 6),
            (egui::Key::Num7, 7),
            (egui::Key::Num8, 8),
            (egui::Key::Num9, 9),
        ] {
            if ctx.input_mut(|i| i.consume_key(cmd, key)) {
                if let Some(id) = commands::tab_command(n) {
                    self.dispatch(id, ctx);
                }
            }
        }

        if ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::C)) {
            self.dispatch(CommandId::CopyPath, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::R)) {
            self.dispatch(CommandId::Rename, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd_shift, egui::Key::T)) {
            self.dispatch(CommandId::NewTerminal, ctx);
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::ALT, egui::Key::ArrowUp)) {
            self.dispatch(CommandId::GoToParent, ctx);
        }

        if typing {
            return;
        }

        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::C)) {
            self.dispatch(CommandId::Copy, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::X)) {
            self.dispatch(CommandId::Cut, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::V)) {
            self.dispatch(CommandId::Paste, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::A)) {
            self.dispatch(CommandId::SelectAll, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(cmd, egui::Key::Backspace))
            || ctx.input_mut(|i| i.consume_key(cmd, egui::Key::Delete))
        {
            self.dispatch(CommandId::Delete, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)) {
            self.dispatch(CommandId::Delete, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Space)) {
            self.dispatch(CommandId::Preview, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)) {
            self.dispatch(CommandId::Open, ctx);
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F2)) {
            self.dispatch(CommandId::Rename, ctx);
        }
    }
}

/// `fs::rename` replaces an existing file on Unix, so a rename onto another
/// file's name would silently destroy it. A case-only rename of the same file
/// (`a.txt` -> `A.txt` on a case-insensitive disk) is still allowed.
fn rename_without_clobbering(from: &Path, to: &Path) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if std::fs::symlink_metadata(to).is_ok() {
        let same = matches!(
            (std::fs::canonicalize(from), std::fs::canonicalize(to)),
            (Ok(a), Ok(b)) if a == b
        );
        if !same {
            return Err("a file with that name already exists".into());
        }
    }
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn expand_user_path_handles_tilde() {
        let home = crate::sys::get_home_dir();
        assert_eq!(expand_user_path("~"), home);
        assert_eq!(expand_user_path("~/Documents"), home.join("Documents"));
        assert_eq!(expand_user_path("/tmp/x"), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn rename_refuses_to_replace_an_existing_file() {
        let tmp = TempDir::new("rename_clobber");
        let a = tmp.file("a.txt", b"a");
        let b = tmp.file("b.txt", b"precious");
        assert!(rename_without_clobbering(&a, &b).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"precious");
        assert!(a.exists());
    }

    #[test]
    fn rename_to_a_free_name_works() {
        let tmp = TempDir::new("rename_ok");
        let a = tmp.file("a.txt", b"a");
        let c = tmp.path().join("c.txt");
        rename_without_clobbering(&a, &c).unwrap();
        assert!(!a.exists() && c.exists());
    }
}
