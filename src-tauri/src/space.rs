//! Space usage: folder sizes as a tree, for the treemap view.
//!
//! The index already records every folder's parent and the bytes of the files
//! directly inside it, so whole-subtree sizes come from one table scan plus a
//! bottom-up sum: no disk walk. The result is cached so drilling in and out
//! is instant. Without an index the view falls back to scanning one level.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use rusqlite::Connection;

/// How long a loaded index snapshot is reused before re-reading SQLite.
pub const CACHE_TTL: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, serde::Serialize)]
pub struct SpaceNode {
    pub name: String,
    pub path: PathBuf,
    /// Bytes in this folder and everything beneath it.
    pub size: u64,
    /// Bytes of the files directly inside this folder.
    pub direct: u64,
    pub children: Vec<SpaceNode>,
    /// Folders folded into one "N others" tile.
    pub other_count: u64,
    pub other_size: u64,
}

struct DirNode {
    path: PathBuf,
    name: String,
    direct: u64,
    total: u64,
    children: Vec<usize>,
}

pub struct SpaceIndex {
    nodes: Vec<DirNode>,
    by_key: HashMap<String, usize>,
    pub loaded_at: Instant,
}

/// Comparison key for a path: separators unified, trailing separator
/// dropped (except on a root), and case-folded on Windows.
pub fn path_key(p: &Path) -> String {
    let mut s = p.to_string_lossy().replace('/', "\\");
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.replace('\\', "/")
    }
}

impl SpaceIndex {
    pub fn load(db: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT id, parent_id, name, path, direct_size FROM directories")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .map_err(|e| e.to_string())?;

        let mut nodes = Vec::new();
        let mut parents = Vec::new();
        let mut by_id = HashMap::new();
        for row in rows.flatten() {
            let (id, parent, name, path, direct) = row;
            by_id.insert(id, nodes.len());
            parents.push(parent);
            let direct = direct.max(0) as u64;
            nodes.push(DirNode {
                path: PathBuf::from(path),
                name,
                direct,
                total: direct,
                children: Vec::new(),
            });
        }
        Ok(Self::assemble(nodes, &parents, &by_id))
    }

    fn assemble(
        mut nodes: Vec<DirNode>,
        parents: &[Option<i64>],
        by_id: &HashMap<i64, usize>,
    ) -> Self {
        let parent_idx: Vec<Option<usize>> = parents
            .iter()
            .map(|p| p.and_then(|id| by_id.get(&id).copied()))
            .collect();
        for (i, p) in parent_idx.iter().enumerate() {
            if let Some(p) = *p {
                nodes[p].children.push(i);
            }
        }
        // Post-order without recursion: a DFS order, then sum in reverse.
        let mut order = Vec::with_capacity(nodes.len());
        let mut stack: Vec<usize> = (0..nodes.len())
            .filter(|&i| parent_idx[i].is_none())
            .collect();
        while let Some(i) = stack.pop() {
            order.push(i);
            stack.extend(nodes[i].children.iter().copied());
        }
        for &i in order.iter().rev() {
            if let Some(p) = parent_idx[i] {
                nodes[p].total = nodes[p].total.saturating_add(nodes[i].total);
            }
        }
        let by_key = nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (path_key(&n.path), i))
            .collect();
        Self {
            nodes,
            by_key,
            loaded_at: Instant::now(),
        }
    }

    /// Whole-subtree size of one folder, if the index covers it.
    pub fn size_of(&self, path: &Path) -> Option<u64> {
        self.by_key
            .get(&path_key(path))
            .map(|&i| self.nodes[i].total)
    }

    pub fn tree(&self, root: &Path, depth: u8, max_children: usize) -> Option<SpaceNode> {
        let idx = *self.by_key.get(&path_key(root))?;
        Some(self.build(idx, depth, max_children))
    }

    fn build(&self, idx: usize, depth: u8, max_children: usize) -> SpaceNode {
        let n = &self.nodes[idx];
        let mut kids: Vec<usize> = n.children.clone();
        kids.sort_by_key(|&c| std::cmp::Reverse(self.nodes[c].total));
        let mut children = Vec::new();
        let (mut other_count, mut other_size) = (0u64, 0u64);
        for (rank, &c) in kids.iter().enumerate() {
            if self.nodes[c].total == 0 {
                continue;
            }
            if depth == 0 || rank >= max_children {
                other_count += 1;
                other_size = other_size.saturating_add(self.nodes[c].total);
            } else {
                children.push(self.build(c, depth - 1, (max_children / 3).max(4)));
            }
        }
        SpaceNode {
            name: if n.name.is_empty() {
                n.path.to_string_lossy().into_owned()
            } else {
                n.name.clone()
            },
            path: n.path.clone(),
            size: n.total,
            direct: n.direct,
            children,
            other_count,
            other_size,
        }
    }
}

pub type SpaceCache = std::sync::Mutex<Option<std::sync::Arc<SpaceIndex>>>;

/// The cached index snapshot, re-read when missing, older than
/// [`CACHE_TTL`], or when `refresh` is set.
pub fn cached(
    cache: &SpaceCache,
    db: &Path,
    refresh: bool,
) -> Result<std::sync::Arc<SpaceIndex>, String> {
    let mut guard = cache.lock().map_err(|e| e.to_string())?;
    let stale = guard
        .as_ref()
        .is_none_or(|c| refresh || c.loaded_at.elapsed() > CACHE_TTL);
    if stale {
        *guard = Some(std::sync::Arc::new(SpaceIndex::load(db)?));
    }
    Ok(guard.as_ref().expect("just filled").clone())
}

/// One level of sizes straight from the disk, for when there is no index.
pub fn scan(root: &Path, max_children: usize, cancel: &AtomicBool) -> SpaceNode {
    let scanned = crate::analyzer::StorageAnalyzer::scan_directory(root, cancel);
    let mut direct = 0u64;
    let mut dirs: Vec<SpaceNode> = Vec::new();
    for c in scanned.children.unwrap_or_default() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if c.is_dir {
            dirs.push(SpaceNode {
                name: c.name,
                path: c.path,
                size: c.size,
                direct: 0,
                children: Vec::new(),
                other_count: 0,
                other_size: 0,
            });
        } else {
            direct = direct.saturating_add(c.size);
        }
    }
    dirs.retain(|d| d.size > 0);
    dirs.sort_by_key(|d| std::cmp::Reverse(d.size));
    let rest: Vec<SpaceNode> = dirs.split_off(dirs.len().min(max_children));
    SpaceNode {
        name: scanned.name,
        path: scanned.path,
        size: scanned.size,
        direct,
        children: dirs,
        other_count: rest.len() as u64,
        other_size: rest.iter().map(|d| d.size).sum(),
    }
}

// ── Delete summary ────────────────────────────────────────────────────────

#[derive(Debug, Default, serde::Serialize)]
pub struct DeleteSummary {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    /// The walk hit its time budget; the counts are a lower bound.
    pub truncated: bool,
}

/// Count what deleting `paths` would remove, within a time budget so a huge
/// tree cannot keep the confirmation dialog waiting.
pub fn delete_summary(paths: &[PathBuf], budget: Duration) -> DeleteSummary {
    let started = Instant::now();
    let mut out = DeleteSummary::default();
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(p) = stack.pop() {
        if started.elapsed() > budget {
            out.truncated = true;
            break;
        }
        let Ok(meta) = std::fs::symlink_metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            out.dirs += 1;
            if let Ok(entries) = std::fs::read_dir(&p) {
                stack.extend(entries.flatten().map(|e| e.path()));
            }
        } else {
            out.files += 1;
            out.bytes = out.bytes.saturating_add(meta.len());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn node(path: &str, direct: u64) -> DirNode {
        DirNode {
            path: PathBuf::from(path),
            name: Path::new(path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            direct,
            total: direct,
            children: Vec::new(),
        }
    }

    fn sample() -> SpaceIndex {
        // root(1) -> a(10) -> a1(100), a2(5); root -> b(50)
        let nodes = vec![
            node("/r", 1),
            node("/r/a", 10),
            node("/r/a/a1", 100),
            node("/r/a/a2", 5),
            node("/r/b", 50),
        ];
        let parents = vec![None, Some(1), Some(2), Some(2), Some(1)];
        let by_id = (0..5).map(|i| (i as i64 + 1, i)).collect();
        SpaceIndex::assemble(nodes, &parents, &by_id)
    }

    #[test]
    fn subtree_sizes_sum_bottom_up() {
        let t = sample().tree(Path::new("/r"), 2, 10).expect("root");
        assert_eq!(t.size, 166);
        assert_eq!(t.direct, 1);
        assert_eq!(t.children[0].name, "a", "largest first");
        assert_eq!(t.children[0].size, 115);
        assert_eq!(t.children[0].children[0].size, 100);
        assert_eq!(t.children[1].size, 50);
    }

    #[test]
    fn extra_children_fold_into_others() {
        let t = sample().tree(Path::new("/r"), 1, 1).expect("root");
        assert_eq!(t.children.len(), 1);
        assert_eq!(t.other_count, 1);
        assert_eq!(t.other_size, 50);
    }

    #[test]
    fn size_of_returns_whole_subtree_totals() {
        let idx = sample();
        assert_eq!(idx.size_of(Path::new("/r/a")), Some(115));
        assert_eq!(idx.size_of(Path::new("/r/b/")), Some(50));
        assert_eq!(idx.size_of(Path::new("/elsewhere")), None);
    }

    #[test]
    fn lookup_ignores_trailing_separators() {
        assert!(sample().tree(Path::new("/r/a/"), 0, 4).is_some());
        assert!(sample().tree(Path::new("/nope"), 0, 4).is_none());
    }

    #[test]
    fn delete_summary_counts_a_tree() {
        let tmp = TempDir::new("del_summary");
        tmp.file("x/a.txt", b"12345");
        tmp.file("x/sub/b.txt", b"123");
        let s = delete_summary(&[tmp.path().join("x")], Duration::from_secs(5));
        assert_eq!((s.files, s.dirs, s.bytes, s.truncated), (2, 2, 8, false));
    }
}
