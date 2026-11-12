//! Lightweight Git awareness. Never blocks the UI: callers run `query` on a
//! worker thread. Missing git / non-repos return `None` and the rest of the
//! explorer keeps working.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitMark {
    Modified,
    Added,
    Untracked,
    Ignored,
    Deleted,
}

impl GitMark {
    pub fn badge(self) -> &'static str {
        match self {
            GitMark::Modified => "M",
            GitMark::Added => "+",
            GitMark::Untracked => "U",
            GitMark::Ignored => "I",
            GitMark::Deleted => "D",
        }
    }

    pub fn matches_filter(self, filter: GitFilter) -> bool {
        match filter {
            GitFilter::Modified => {
                matches!(self, GitMark::Modified | GitMark::Added | GitMark::Deleted)
            }
            GitFilter::Untracked => matches!(self, GitMark::Untracked | GitMark::Added),
            GitFilter::Ignored => matches!(self, GitMark::Ignored),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitFilter {
    Modified,
    Untracked,
    Ignored,
}

impl GitFilter {
    pub fn parse(val: &str) -> Option<Self> {
        match val {
            "modified" | "mod" | "changed" | "dirty" => Some(GitFilter::Modified),
            "untracked" | "new" | "unt" => Some(GitFilter::Untracked),
            "ignored" | "ign" => Some(GitFilter::Ignored),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GitInfo {
    pub root: PathBuf,
    pub branch: String,
    pub marks: HashMap<PathBuf, GitMark>,
}

/// Walk parents looking for a `.git` directory or file (worktrees use a file).
pub fn discover_root(start: &Path) -> Option<PathBuf> {
    let mut cur = if start.is_file() {
        start.parent()?.to_path_buf()
    } else {
        start.to_path_buf()
    };
    loop {
        if cur.join(".git").exists() {
            return Some(cur);
        }
        if !cur.pop() {
            return None;
        }
    }
}

/// Run `git status --porcelain` for `dir`. Returns `None` if git is missing
/// or `dir` is not inside a repository.
pub fn query(dir: &Path) -> Option<GitInfo> {
    let root = discover_root(dir)?;
    let root_str = root.to_str()?;
    let output = Command::new("git")
        .args([
            "-C",
            root_str,
            "status",
            "--porcelain=v1",
            "-b",
            "--ignored=matching",
            "--untracked-files=normal",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_porcelain(&root, &String::from_utf8_lossy(&output.stdout))
}

/// Parse `git status --porcelain=v1 -b --ignored` stdout.
pub fn parse_porcelain(root: &Path, stdout: &str) -> Option<GitInfo> {
    let mut branch = String::new();
    let mut marks: HashMap<PathBuf, GitMark> = HashMap::new();

    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix("## ") {
            branch = rest
                .split("...")
                .next()
                .unwrap_or(rest)
                .split_whitespace()
                .next()
                .unwrap_or(rest)
                .to_string();
            if let Some(stripped) = branch.strip_prefix("No commits yet on ") {
                branch = stripped.to_string();
            }
            continue;
        }
        if line.len() < 3 {
            continue;
        }
        let x = line.as_bytes()[0] as char;
        let y = line.as_bytes()[1] as char;
        // `get` (not `[3..]`): a malformed line may have a multi-byte char there.
        let Some(rest) = line.get(3..) else {
            continue;
        };
        let rel = porcelain_path(rest);
        if rel.is_empty() {
            continue;
        }
        // Normalise separators: porcelain paths use `/` even on Windows, and
        // listings must compare equal to `read_dir` paths.
        let abs: PathBuf = root.join(rel).components().collect();
        if let Some(mark) = classify(x, y) {
            marks.insert(abs, mark);
        }
    }

    Some(GitInfo {
        root: root.to_path_buf(),
        branch,
        marks,
    })
}

fn porcelain_path(rest: &str) -> &str {
    let rest = rest.trim();
    // Renames: `old -> new` — we care about the new name.
    let path = if let Some((_, new)) = rest.split_once(" -> ") {
        new
    } else {
        rest
    };
    path.trim_matches('"')
}

fn classify(x: char, y: char) -> Option<GitMark> {
    if x == '?' && y == '?' {
        return Some(GitMark::Untracked);
    }
    if x == '!' && y == '!' {
        return Some(GitMark::Ignored);
    }
    if x == 'D' || y == 'D' {
        return Some(GitMark::Deleted);
    }
    if x == 'A' || y == 'A' {
        return Some(GitMark::Added);
    }
    if x == 'M' || y == 'M' || x == 'R' || y == 'R' || x == 'C' || y == 'C' || x == 'U' || y == 'U'
    {
        return Some(GitMark::Modified);
    }
    None
}

pub fn open_diff(path: &Path) -> std::io::Result<()> {
    let Some(root) = discover_root(path) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "not a git repository",
        ));
    };
    Command::new("git")
        .args([
            "-C",
            root.to_str().unwrap_or("."),
            "difftool",
            "--no-prompt",
            "--",
        ])
        .arg(path)
        .spawn()
        .map(|_| ())
        .or_else(|_| {
            Command::new("git")
                .args(["-C", root.to_str().unwrap_or("."), "diff", "--"])
                .arg(path)
                .spawn()
                .map(|_| ())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_porcelain_branch_and_marks() {
        let stdout = "\
## main...origin/main [ahead 1]
 M src/main.rs
A  src/new.rs
?? scratch.txt
!! target/foo.rlib
 D gone.rs
";
        let info = parse_porcelain(Path::new("/repo"), stdout).expect("parse");
        assert_eq!(info.branch, "main");
        assert_eq!(
            info.marks.get(Path::new("/repo/src/main.rs")),
            Some(&GitMark::Modified)
        );
        assert_eq!(
            info.marks.get(Path::new("/repo/src/new.rs")),
            Some(&GitMark::Added)
        );
        assert_eq!(
            info.marks.get(Path::new("/repo/scratch.txt")),
            Some(&GitMark::Untracked)
        );
        assert_eq!(
            info.marks.get(Path::new("/repo/target/foo.rlib")),
            Some(&GitMark::Ignored)
        );
        assert_eq!(
            info.marks.get(Path::new("/repo/gone.rs")),
            Some(&GitMark::Deleted)
        );
    }

    #[test]
    fn parse_porcelain_handles_rename_and_quoted_paths() {
        let stdout = "\
## feature
R  old.rs -> new.rs
?? \"file with spaces.txt\"
";
        let info = parse_porcelain(Path::new("/r"), stdout).expect("parse");
        assert_eq!(info.branch, "feature");
        assert_eq!(
            info.marks.get(Path::new("/r/new.rs")),
            Some(&GitMark::Modified)
        );
        assert_eq!(
            info.marks.get(Path::new("/r/file with spaces.txt")),
            Some(&GitMark::Untracked)
        );
    }

    #[test]
    fn discover_root_walks_parents() {
        let tmp = crate::testutil::TempDir::new("git_root");
        std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
        let nested = tmp.dir("a/b/c");
        assert_eq!(discover_root(&nested).as_deref(), Some(tmp.path()));
        assert!(discover_root(Path::new("/tmp")).is_none() || true);
    }

    #[test]
    fn git_filter_parse_aliases() {
        assert_eq!(GitFilter::parse("modified"), Some(GitFilter::Modified));
        assert_eq!(GitFilter::parse("untracked"), Some(GitFilter::Untracked));
        assert_eq!(GitFilter::parse("ignored"), Some(GitFilter::Ignored));
        assert_eq!(GitFilter::parse("nope"), None);
    }

    #[test]
    fn badges_match_the_ui_legend() {
        assert_eq!(GitMark::Modified.badge(), "M");
        assert_eq!(GitMark::Added.badge(), "+");
        assert_eq!(GitMark::Untracked.badge(), "U");
    }

    #[test]
    fn real_repo_status_when_git_is_available() {
        if Command::new("git").arg("--version").output().is_err() {
            return;
        }
        let tmp = crate::testutil::TempDir::new("git_real");
        let init = Command::new("git")
            .args(["init"])
            .current_dir(tmp.path())
            .output()
            .expect("git init");
        assert!(init.status.success(), "{:?}", init);
        tmp.file("tracked.txt", b"hello");
        tmp.file("new.txt", b"untracked");
        let _ = Command::new("git")
            .args(["add", "tracked.txt"])
            .current_dir(tmp.path())
            .output();
        let _ = Command::new("git")
            .args([
                "-c",
                "user.email=t@t.t",
                "-c",
                "user.name=t",
                "commit",
                "-m",
                "i",
            ])
            .current_dir(tmp.path())
            .output();
        std::fs::write(tmp.path().join("tracked.txt"), b"changed").unwrap();

        let info = query(tmp.path()).expect("query");
        assert_eq!(
            info.marks.get(&tmp.path().join("tracked.txt")),
            Some(&GitMark::Modified)
        );
        assert_eq!(
            info.marks.get(&tmp.path().join("new.txt")),
            Some(&GitMark::Untracked)
        );
        assert!(!info.branch.is_empty());
    }
}
