//! Command catalog for the palette and keyboard shortcuts.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommandId {
    FocusLocation,
    CommandPalette,
    FocusSearch,
    NewTab,
    CloseTab,
    SplitPane,
    SwitchTab1,
    SwitchTab2,
    SwitchTab3,
    SwitchTab4,
    SwitchTab5,
    SwitchTab6,
    SwitchTab7,
    SwitchTab8,
    SwitchTab9,
    Back,
    Forward,
    Preview,
    Open,
    Copy,
    Cut,
    Paste,
    Refresh,
    CopyPath,
    CopyRelativePath,
    CopyFilename,
    Rename,
    NewTerminal,
    Delete,
    NewFolder,
    ToggleHidden,
    ToggleDetails,
    TogglePreview,
    CalculateDirSize,
    SortByName,
    SortBySize,
    SortByModified,
    SortByKind,
    GitDiff,
    GitStatus,
    OpenRepository,
    Duplicate,
    Compress,
    SelectAll,
    GoToParent,
    SaveSearch,
    OpenInEditor,
}

#[derive(Clone, Copy, Debug)]
pub struct CommandDef {
    pub id: CommandId,
    pub label: &'static str,
    pub keywords: &'static str,
}

fn mod_key() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl+"
    }
}

pub fn shortcut_display(id: CommandId) -> String {
    let m = mod_key();
    match id {
        CommandId::FocusLocation => format!("{m}L"),
        CommandId::CommandPalette => format!("{m}K"),
        CommandId::FocusSearch => format!("{m}F"),
        CommandId::NewTab => format!("{m}T"),
        CommandId::CloseTab => format!("{m}W"),
        CommandId::SplitPane => format!("{m}D"),
        CommandId::SwitchTab1 => format!("{m}1"),
        CommandId::SwitchTab2 => format!("{m}2"),
        CommandId::SwitchTab3 => format!("{m}3"),
        CommandId::SwitchTab4 => format!("{m}4"),
        CommandId::SwitchTab5 => format!("{m}5"),
        CommandId::SwitchTab6 => format!("{m}6"),
        CommandId::SwitchTab7 => format!("{m}7"),
        CommandId::SwitchTab8 => format!("{m}8"),
        CommandId::SwitchTab9 => format!("{m}9"),
        CommandId::Back => format!("{m}["),
        CommandId::Forward => format!("{m}]"),
        CommandId::Preview => "Space".into(),
        CommandId::Open => "Enter".into(),
        CommandId::Copy => format!("{m}C"),
        CommandId::Cut => format!("{m}X"),
        CommandId::Paste => format!("{m}V"),
        CommandId::Refresh => format!("{m}R"),
        CommandId::CopyPath => format!("{m}⇧C"),
        CommandId::Rename => format!("{m}⇧R"),
        CommandId::NewTerminal => format!("{m}⇧T"),
        CommandId::Delete => format!("{m}⌫"),
        CommandId::SelectAll => format!("{m}A"),
        CommandId::GoToParent => "Alt+↑".into(),
        _ => String::new(),
    }
}

pub fn catalog() -> &'static [CommandDef] {
    &[
        CommandDef {
            id: CommandId::FocusLocation,
            label: "Go to Path",
            keywords: "location path address bar",
        },
        CommandDef {
            id: CommandId::CommandPalette,
            label: "Command Palette",
            keywords: "commands palette",
        },
        CommandDef {
            id: CommandId::FocusSearch,
            label: "Focus Search",
            keywords: "find search query",
        },
        CommandDef {
            id: CommandId::NewTab,
            label: "New Tab",
            keywords: "tab open",
        },
        CommandDef {
            id: CommandId::CloseTab,
            label: "Close Tab",
            keywords: "tab close",
        },
        CommandDef {
            id: CommandId::SplitPane,
            label: "Split Pane",
            keywords: "split dual pane columns",
        },
        CommandDef {
            id: CommandId::Back,
            label: "Back",
            keywords: "history back previous",
        },
        CommandDef {
            id: CommandId::Forward,
            label: "Forward",
            keywords: "history forward next",
        },
        CommandDef {
            id: CommandId::Preview,
            label: "Toggle Preview",
            keywords: "preview quick look",
        },
        CommandDef {
            id: CommandId::Open,
            label: "Open",
            keywords: "open launch",
        },
        CommandDef {
            id: CommandId::Copy,
            label: "Copy",
            keywords: "clipboard copy",
        },
        CommandDef {
            id: CommandId::Cut,
            label: "Cut",
            keywords: "clipboard cut",
        },
        CommandDef {
            id: CommandId::Paste,
            label: "Paste",
            keywords: "clipboard paste",
        },
        CommandDef {
            id: CommandId::Refresh,
            label: "Refresh",
            keywords: "reload refresh",
        },
        CommandDef {
            id: CommandId::CopyPath,
            label: "Copy Path",
            keywords: "clipboard path absolute",
        },
        CommandDef {
            id: CommandId::CopyRelativePath,
            label: "Copy Relative Path",
            keywords: "clipboard path relative",
        },
        CommandDef {
            id: CommandId::CopyFilename,
            label: "Copy Filename",
            keywords: "clipboard name",
        },
        CommandDef {
            id: CommandId::Rename,
            label: "Rename",
            keywords: "rename",
        },
        CommandDef {
            id: CommandId::NewTerminal,
            label: "Open Terminal",
            keywords: "terminal shell",
        },
        CommandDef {
            id: CommandId::Delete,
            label: "Delete",
            keywords: "delete remove trash",
        },
        CommandDef {
            id: CommandId::NewFolder,
            label: "New Folder",
            keywords: "mkdir folder create",
        },
        CommandDef {
            id: CommandId::ToggleHidden,
            label: "Toggle Hidden Files",
            keywords: "hidden dotfiles",
        },
        CommandDef {
            id: CommandId::ToggleDetails,
            label: "Toggle Details",
            keywords: "details inspector sidebar",
        },
        CommandDef {
            id: CommandId::TogglePreview,
            label: "Toggle Preview Panel",
            keywords: "preview panel",
        },
        CommandDef {
            id: CommandId::CalculateDirSize,
            label: "Calculate Directory Size",
            keywords: "size scan du",
        },
        CommandDef {
            id: CommandId::SortByName,
            label: "Sort by Name",
            keywords: "sort name",
        },
        CommandDef {
            id: CommandId::SortBySize,
            label: "Sort by Size",
            keywords: "sort size",
        },
        CommandDef {
            id: CommandId::SortByModified,
            label: "Sort by Modified",
            keywords: "sort date modified",
        },
        CommandDef {
            id: CommandId::SortByKind,
            label: "Sort by Type",
            keywords: "sort kind type",
        },
        CommandDef {
            id: CommandId::GitDiff,
            label: "Git Diff",
            keywords: "git diff",
        },
        CommandDef {
            id: CommandId::GitStatus,
            label: "Git Status",
            keywords: "git status",
        },
        CommandDef {
            id: CommandId::OpenRepository,
            label: "Open Repository",
            keywords: "git repo root",
        },
        CommandDef {
            id: CommandId::Duplicate,
            label: "Duplicate",
            keywords: "duplicate copy file",
        },
        CommandDef {
            id: CommandId::Compress,
            label: "Compress",
            keywords: "zip compress archive",
        },
        CommandDef {
            id: CommandId::SelectAll,
            label: "Select All",
            keywords: "select all",
        },
        CommandDef {
            id: CommandId::GoToParent,
            label: "Go to Parent",
            keywords: "up parent",
        },
        CommandDef {
            id: CommandId::SaveSearch,
            label: "Save Search",
            keywords: "saved search bookmark query",
        },
        CommandDef {
            id: CommandId::OpenInEditor,
            label: "Open in Editor",
            keywords: "editor vscode code",
        },
    ]
}

/// Ranked, keyboard-navigable command search. Empty query returns the full
/// catalog in definition order.
pub fn search_commands(query: &str) -> Vec<&'static CommandDef> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return catalog().iter().collect();
    }
    let mut scored: Vec<(i32, &CommandDef)> = catalog()
        .iter()
        .filter_map(|cmd| score_command(cmd, &q).map(|s| (s, cmd)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(b.1.label)));
    scored.into_iter().map(|(_, c)| c).collect()
}

fn score_command(cmd: &CommandDef, q: &str) -> Option<i32> {
    let label = cmd.label.to_lowercase();
    let keywords = cmd.keywords.to_lowercase();
    if label == q {
        return Some(1000);
    }
    if label.starts_with(q) {
        return Some(800);
    }
    if label.contains(q) {
        return Some(500);
    }
    if keywords
        .split_whitespace()
        .any(|w| w.starts_with(q) || w == q)
    {
        return Some(300);
    }
    if keywords.contains(q) {
        return Some(100);
    }
    // Subsequence fuzzy: every char of q appears in order in the label.
    if fuzzy_subseq(&label, q) {
        return Some(50);
    }
    None
}

fn fuzzy_subseq(hay: &str, needle: &str) -> bool {
    let mut it = hay.chars();
    for c in needle.chars() {
        if !it.any(|h| h == c) {
            return false;
        }
    }
    true
}

pub fn tab_command(n: u8) -> Option<CommandId> {
    match n {
        1 => Some(CommandId::SwitchTab1),
        2 => Some(CommandId::SwitchTab2),
        3 => Some(CommandId::SwitchTab3),
        4 => Some(CommandId::SwitchTab4),
        5 => Some(CommandId::SwitchTab5),
        6 => Some(CommandId::SwitchTab6),
        7 => Some(CommandId::SwitchTab7),
        8 => Some(CommandId::SwitchTab8),
        9 => Some(CommandId::SwitchTab9),
        _ => None,
    }
}

pub fn tab_index(id: CommandId) -> Option<usize> {
    match id {
        CommandId::SwitchTab1 => Some(0),
        CommandId::SwitchTab2 => Some(1),
        CommandId::SwitchTab3 => Some(2),
        CommandId::SwitchTab4 => Some(3),
        CommandId::SwitchTab5 => Some(4),
        CommandId::SwitchTab6 => Some(5),
        CommandId::SwitchTab7 => Some(6),
        CommandId::SwitchTab8 => Some(7),
        CommandId::SwitchTab9 => Some(8),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_query_returns_every_command() {
        assert_eq!(search_commands("").len(), catalog().len());
        assert!(!catalog().is_empty());
    }

    #[test]
    fn search_ranks_prefix_above_substring() {
        let hits = search_commands("copy");
        assert_eq!(hits[0].id, CommandId::Copy);
        assert!(hits.iter().any(|c| c.id == CommandId::CopyPath));
        assert!(hits.iter().any(|c| c.id == CommandId::CopyFilename));
    }

    #[test]
    fn search_matches_keywords() {
        let hits = search_commands("dotfiles");
        assert_eq!(hits[0].id, CommandId::ToggleHidden);
    }

    #[test]
    fn search_fuzzy_subsequence() {
        let hits = search_commands("tglhid");
        assert_eq!(hits[0].id, CommandId::ToggleHidden);
    }

    #[test]
    fn unknown_query_is_empty() {
        assert!(search_commands("xyzzy-no-such").is_empty());
    }

    #[test]
    fn tab_helpers_round_trip() {
        for n in 1..=9 {
            let id = tab_command(n).unwrap();
            assert_eq!(tab_index(id), Some(n as usize - 1));
        }
    }
}
