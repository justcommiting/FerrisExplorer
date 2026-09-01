use rusqlite::{Connection, Result};
use std::path::{Path, PathBuf};

/// Open a connection with foreign keys enabled. SQLite keeps them off unless
/// each connection sets the pragma, so `ON DELETE CASCADE` is otherwise a no-op.
fn open_db(path: &Path) -> Result<Connection> {
    let conn = Connection::open(path)?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    Ok(conn)
}

/// Delete the index database and its WAL/SHM siblings. A leftover WAL next to
/// a newly created file of the same name can be replayed into it.
pub fn remove_index_files(db_path: &Path) -> std::io::Result<()> {
    let base = db_path.as_os_str();
    match std::fs::remove_file(db_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = base.to_os_string();
        sidecar.push(suffix);
        match std::fs::remove_file(&sidecar) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

fn escape_like(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn scope_conditions(
    path_expr: &str,
    parsed: &crate::search::ParsedQuery,
    params: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
) -> Option<String> {
    let scope = parsed.scope_path.as_ref()?;
    let scope_str = scope.to_string_lossy().into_owned();
    if parsed.scope_current_dir {
        params.push(Box::new(scope_str));
        Some(format!("{path_expr} = ?"))
    } else {
        let like = format!("{}/%", escape_like(&scope_str));
        params.push(Box::new(scope_str));
        params.push(Box::new(like));
        Some(format!(
            "({path_expr} = ? OR {path_expr} LIKE ? ESCAPE '\\')"
        ))
    }
}

pub const SCHEMA_SQL: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
PRAGMA page_size = 4096;
PRAGMA mmap_size = 268435456;

CREATE TABLE IF NOT EXISTS directories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id INTEGER REFERENCES directories(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    direct_size INTEGER NOT NULL DEFAULT 0
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_dir_parent_name ON directories(parent_id, name);
CREATE INDEX IF NOT EXISTS idx_dir_parent ON directories(parent_id);
CREATE INDEX IF NOT EXISTS idx_dir_path ON directories(path);
CREATE INDEX IF NOT EXISTS idx_dir_size ON directories(direct_size);

CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    directory_id INTEGER NOT NULL REFERENCES directories(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_at INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    attributes INTEGER NOT NULL,
    extension TEXT
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_files_dir_name ON files(directory_id, name);
CREATE INDEX IF NOT EXISTS idx_files_directory ON files(directory_id);
CREATE INDEX IF NOT EXISTS idx_files_dir_size ON files(directory_id, size);
CREATE INDEX IF NOT EXISTS idx_files_name ON files(name);
CREATE INDEX IF NOT EXISTS idx_files_metadata ON files(extension, size, modified_at);
"#;

// ── Walk helpers ──────────────────────────────────────────────────────────────

use crate::search::is_skipped_dir as skip_dir;

enum WalkItem {
    Dir {
        path: PathBuf,
        parent_path: Option<PathBuf>,
        name: String,
    },
    File {
        dir_path: PathBuf,
        name: String,
        size: i64,
        modified: i64,
        created: i64,
        extension: Option<String>,
    },
}

fn walk_root(
    root: &Path,
    tx: &std::sync::mpsc::Sender<WalkItem>,
    cancel: &std::sync::atomic::AtomicBool,
) {
    let root_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());

    if tx
        .send(WalkItem::Dir {
            path: root.to_path_buf(),
            parent_path: None,
            name: root_name,
        })
        .is_err()
    {
        return;
    }

    let mut stack = vec![root.to_path_buf()];

    while let Some(current_dir) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }

        let entries = match std::fs::read_dir(&current_dir) {
            Ok(e) => e,
            Err(_) => continue,
        };

        for entry in entries.filter_map(|e| e.ok()) {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            let path = entry.path();
            let name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };

            let ft = match entry.file_type() {
                Ok(ft) => ft,
                Err(_) => continue,
            };

            if ft.is_dir() {
                if skip_dir(&name) {
                    continue;
                }
                if tx
                    .send(WalkItem::Dir {
                        path: path.clone(),
                        parent_path: Some(current_dir.clone()),
                        name,
                    })
                    .is_err()
                {
                    return;
                }
                stack.push(path);
            } else if ft.is_file() {
                let meta = match entry.metadata() {
                    Ok(m) => m,
                    Err(_) => continue,
                };
                let ext = path
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase());
                let modified = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let created = meta
                    .created()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                if tx
                    .send(WalkItem::File {
                        dir_path: current_dir.clone(),
                        name,
                        size: meta.len() as i64,
                        modified: modified as i64,
                        created: created as i64,
                        extension: ext,
                    })
                    .is_err()
                {
                    return;
                }
            }
        }
    }
}

pub struct DbManager;

impl DbManager {
    pub fn init_db(conn: &Connection) -> Result<()> {
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    /// Candidate rows pulled from the index before in-process ranking.
    /// Larger than `MAX_VISIBLE_RESULTS` so `filter_and_rank` can pick the best.
    const INDEX_CANDIDATE_LIMIT: i64 = 2000;

    pub fn query_disk_index(
        db_path: &Path,
        parsed: &crate::search::ParsedQuery,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = open_db(db_path)?;
        let mut results = Vec::new();
        let want_folders = parsed.ext.as_deref() == Some("folder");
        let want_files = !want_folders;
        let want_dirs = parsed.ext.is_none() || want_folders;

        if want_files {
            results.extend(Self::query_indexed_files(&conn, parsed)?);
        }
        if want_dirs {
            results.extend(Self::query_indexed_dirs(&conn, parsed)?);
        }
        Ok(results)
    }

    fn query_indexed_files(
        conn: &Connection,
        parsed: &crate::search::ParsedQuery,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let mut conditions: Vec<String> = Vec::new();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if !parsed.text.is_empty() {
            let like_val = format!("%{}%", escape_like(&parsed.text));
            conditions.push("f.name LIKE ? ESCAPE '\\'".to_string());
            param_values.push(Box::new(like_val));
        }

        if let Some(ref ext) = parsed.ext {
            conditions.push("LOWER(f.extension) = ?".to_string());
            param_values.push(Box::new(ext.to_ascii_lowercase()));
        }

        if let Some(min) = parsed.min_size {
            conditions.push("f.size >= ?".to_string());
            param_values.push(Box::new(min as i64));
        }
        if let Some(max) = parsed.max_size {
            conditions.push("f.size <= ?".to_string());
            param_values.push(Box::new(max as i64));
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;

        if let Some(max_age) = parsed.max_age_secs {
            conditions.push("f.modified_at >= ?".to_string());
            param_values.push(Box::new(now - max_age as i64));
        }
        if let Some(min_age) = parsed.min_age_secs {
            conditions.push("f.modified_at <= ?".to_string());
            param_values.push(Box::new(now - min_age as i64));
        }

        if let Some(clause) = scope_conditions("d.path", parsed, &mut param_values) {
            conditions.push(clause);
        }

        let where_clause = if conditions.is_empty() {
            "1=1".to_string()
        } else {
            conditions.join(" AND ")
        };

        let sql = format!(
            "SELECT f.name, f.size, f.modified_at, f.created_at, d.path
             FROM files f
             JOIN directories d ON f.directory_id = d.id
             WHERE {where_clause}
             ORDER BY f.modified_at DESC
             LIMIT {}",
            Self::INDEX_CANDIDATE_LIMIT
        );

        let mut stmt = conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            param_values.iter().map(|p| p.as_ref()).collect();

        let nodes_iter = stmt.query_map(param_refs.as_slice(), |row| {
            let name: String = row.get(0)?;
            let size: i64 = row.get(1)?;
            let modified: i64 = row.get(2)?;
            let created: i64 = row.get(3)?;
            let parent_path: String = row.get(4)?;
            let full_path = PathBuf::from(parent_path).join(&name);
            Ok(crate::core::VNode {
                name,
                path: full_path,
                size: size as u64,
                is_dir: false,
                is_symlink: false,
                modified_at: modified as u64,
                created_at: created as u64,
                readonly: false,
                mime_type: "application/octet-stream".to_string(),
            })
        })?;

        Ok(nodes_iter.flatten().collect())
    }

    fn query_indexed_dirs(
        conn: &Connection,
        parsed: &crate::search::ParsedQuery,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let mut conditions: Vec<String> = Vec::new();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if !parsed.text.is_empty() {
            let like_val = format!("%{}%", escape_like(&parsed.text));
            conditions.push("d.name LIKE ? ESCAPE '\\'".to_string());
            param_values.push(Box::new(like_val));
        }

        if let Some(min) = parsed.min_size {
            conditions.push("d.direct_size >= ?".to_string());
            param_values.push(Box::new(min as i64));
        }
        if let Some(max) = parsed.max_size {
            conditions.push("d.direct_size <= ?".to_string());
            param_values.push(Box::new(max as i64));
        }

        if parsed.max_age_secs.is_some() || parsed.min_age_secs.is_some() {
            // Directories have no stored mtime; they cannot satisfy an age filter.
            return Ok(Vec::new());
        }

        if let Some(clause) = scope_conditions("d.path", parsed, &mut param_values) {
            conditions.push(clause);
        }

        let where_clause = if conditions.is_empty() {
            "1=1".to_string()
        } else {
            conditions.join(" AND ")
        };

        let sql = format!(
            "SELECT d.name, d.direct_size, d.path
             FROM directories d
             WHERE {where_clause}
             ORDER BY d.direct_size DESC
             LIMIT {}",
            Self::INDEX_CANDIDATE_LIMIT
        );

        let mut stmt = conn.prepare(&sql)?;
        let param_refs: Vec<&dyn rusqlite::types::ToSql> =
            param_values.iter().map(|p| p.as_ref()).collect();

        let nodes_iter = stmt.query_map(param_refs.as_slice(), |row| {
            let name: String = row.get(0)?;
            let size: i64 = row.get(1)?;
            let path: String = row.get(2)?;
            Ok(crate::core::VNode {
                name,
                path: PathBuf::from(path),
                size: size as u64,
                is_dir: true,
                is_symlink: false,
                modified_at: 0,
                created_at: 0,
                readonly: false,
                mime_type: "inode/directory".to_string(),
            })
        })?;

        Ok(nodes_iter.flatten().collect())
    }

    pub fn index_multiple_to_sqlite(
        db_path: &Path,
        roots: &[PathBuf],
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let mut conn = open_db(db_path)?;
        DbManager::init_db(&conn)?;

        // Spawn one walk thread per root so drives are traversed in parallel.
        let (item_tx, item_rx) = std::sync::mpsc::channel::<WalkItem>();
        let handles: Vec<_> = roots
            .iter()
            .map(|root| {
                let root = root.clone();
                let tx = item_tx.clone();
                let cancel = cancel.clone();
                std::thread::spawn(move || walk_root(&root, &tx, &cancel))
            })
            .collect();
        drop(item_tx); // channel closes once all walk threads finish

        // Single writer: drain the channel and insert into SQLite.
        let db_tx = conn.transaction()?;
        // Overlapping roots (e.g. `/` and `/Volumes/Macintosh HD`) can insert
        // the same (parent, name); upsert instead of failing the unique index.
        let mut dir_stmt = db_tx.prepare(
            "INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?) \
             ON CONFLICT(parent_id, name) DO UPDATE SET path = excluded.path \
             RETURNING id",
        )?;
        // Same overlap one level down: `OR IGNORE` plus UNIQUE(directory_id, name)
        // so a file reached twice is not double-counted.
        let mut file_stmt = db_tx.prepare(
            "INSERT OR IGNORE INTO files (directory_id, name, size, modified_at, created_at, attributes, extension) \
             VALUES (?, ?, ?, ?, ?, 0, ?)",
        )?;

        let mut dir_map: std::collections::HashMap<PathBuf, i64> = std::collections::HashMap::new();
        let mut dir_sizes: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
        let mut total_indexed: usize = 0;

        for item in item_rx {
            match item {
                WalkItem::Dir {
                    path,
                    parent_path,
                    name,
                } => {
                    let parent_id: Option<i64> =
                        parent_path.as_ref().and_then(|p| dir_map.get(p)).copied();
                    let path_str = path.to_string_lossy().into_owned();
                    let id: i64 = dir_stmt
                        .query_row(rusqlite::params![parent_id, name, path_str], |row| {
                            row.get(0)
                        })?;
                    // First write wins: overlapping root walks can emit the
                    // same path twice (NULL parent_id is not unique).
                    dir_map.entry(path).or_insert(id);
                    dir_sizes.entry(id).or_insert(0);
                }
                WalkItem::File {
                    dir_path,
                    name,
                    size,
                    modified,
                    created,
                    extension,
                } => {
                    if let Some(&dir_id) = dir_map.get(&dir_path) {
                        let inserted = file_stmt.execute(rusqlite::params![
                            dir_id, name, size, modified, created, extension,
                        ])?;
                        // `execute` returns the row count actually changed,
                        // so a row skipped by `OR IGNORE` (already indexed
                        // under this directory) does not double-count its
                        // size or the progress total.
                        if inserted > 0 {
                            *dir_sizes.entry(dir_id).or_insert(0) += size;
                            total_indexed += 1;
                            if total_indexed.is_multiple_of(5000) {
                                let _ = progress_tx.send(total_indexed);
                            }
                        }
                    }
                }
            }
        }

        for handle in handles {
            let _ = handle.join();
        }

        dir_stmt.finalize()?;
        file_stmt.finalize()?;

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            drop(db_tx);
            let _ = remove_index_files(db_path);
            return Err("Indexing cancelled".into());
        }

        let mut size_stmt = db_tx.prepare("UPDATE directories SET direct_size = ? WHERE id = ?")?;
        for (dir_id, total_size) in &dir_sizes {
            size_stmt.execute(rusqlite::params![total_size, dir_id])?;
        }
        size_stmt.finalize()?;

        db_tx.commit()?;
        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    pub fn query_space_hoggers_from_sqlite(
        db_path: &Path,
    ) -> Result<Vec<(PathBuf, u64)>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = open_db(db_path)?;
        let mut stmt = conn.prepare(
            "SELECT path, direct_size FROM directories
             WHERE direct_size > 0
             ORDER BY direct_size DESC
             LIMIT 50",
        )?;

        let rows = stmt.query_map([], |row| {
            let path_str: String = row.get(0)?;
            let direct_size: i64 = row.get(1)?;
            Ok((PathBuf::from(path_str), direct_size as u64))
        })?;

        let results = rows.flatten().collect();
        Ok(results)
    }

    /// Remove a path (file or directory) from the SQLite index.
    /// Nested directory rows and their files are deleted too; file deletes
    /// decrement the parent directory's `direct_size`.
    pub fn delete_from_index(
        db_path: &Path,
        target_path: &Path,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let conn = open_db(db_path)?;
        let path_str = target_path.to_string_lossy();

        let dir_result: Result<i64> = conn.query_row(
            "SELECT id FROM directories WHERE path = ?1",
            [&path_str.as_ref()],
            |row| row.get(0),
        );

        if dir_result.is_ok() {
            let like = format!("{}/%", escape_like(&path_str));
            conn.execute(
                "DELETE FROM files WHERE directory_id IN (
                     SELECT id FROM directories WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'
                 )",
                rusqlite::params![path_str.as_ref(), like],
            )?;
            conn.execute(
                "DELETE FROM directories WHERE path = ?1 OR path LIKE ?2 ESCAPE '\\'",
                rusqlite::params![path_str.as_ref(), like],
            )?;
        } else if let Some(parent) = target_path.parent() {
            let parent_str = parent.to_string_lossy();
            if let Ok(parent_id) = conn.query_row::<i64, _, _>(
                "SELECT id FROM directories WHERE path = ?1",
                [&parent_str.as_ref()],
                |row| row.get(0),
            ) {
                let file_name = target_path
                    .file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default();
                let size: i64 = conn
                    .query_row(
                        "SELECT size FROM files WHERE directory_id = ?1 AND name = ?2",
                        rusqlite::params![parent_id, file_name.as_ref()],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                conn.execute(
                    "DELETE FROM files WHERE directory_id = ?1 AND name = ?2",
                    rusqlite::params![parent_id, file_name.as_ref()],
                )?;
                if size > 0 {
                    conn.execute(
                        "UPDATE directories SET direct_size = MAX(0, direct_size - ?1) WHERE id = ?2",
                        rusqlite::params![size, parent_id],
                    )?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn indexing_the_same_root_twice_does_not_violate_the_unique_constraint() {
        // Regression: two independently walked roots that reach the same
        // logical directory tree (as happens on macOS, where `/Volumes`
        // usually contains an entry that is the boot volume mounted a
        // second time) used to crash the whole index build with
        // "UNIQUE constraint failed: directories.parent_id, directories.name"
        // the moment both walks inserted the same (parent, name) pair.
        let tmp = TempDir::new("db_overlap");
        tmp.file("a.txt", b"hello");
        tmp.file("sub/b.txt", b"world");
        tmp.dir("sub/empty");

        // Kept outside the indexed tree -- see the sibling file-count test
        // for why.
        let db_dir = TempDir::new("db_overlap_db");
        let db_path = db_dir.path().join("index.db");
        let roots = vec![tmp.path().to_path_buf(), tmp.path().to_path_buf()];
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, _rx) = std::sync::mpsc::channel();

        let result = DbManager::index_multiple_to_sqlite(&db_path, &roots, cancel, tx);
        assert!(
            result.is_ok(),
            "indexing overlapping roots failed: {result:?}"
        );

        // No directory row exists twice under the same *non-root* parent.
        // (Two root rows sharing a name are fine: SQLite's unique index
        // treats each NULL `parent_id` as distinct from every other, same as
        // the constraint that was violated for real, non-null parents.)
        let conn = Connection::open(&db_path).expect("open");
        let dupes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM (
                     SELECT parent_id, name, COUNT(*) c FROM directories
                     WHERE parent_id IS NOT NULL
                     GROUP BY parent_id, name HAVING c > 1
                 )",
                [],
                |row| row.get(0),
            )
            .expect("query");
        assert_eq!(dupes, 0);
    }

    #[test]
    fn indexing_the_same_root_twice_does_not_double_count_files() {
        // Regression: the directory upsert above stopped the crash, but
        // `files` had no equivalent dedup, so a file reached through both
        // overlapping walks was inserted twice under the same (now-shared)
        // directory id -- doubling both the file count and every size total
        // derived from it (the index, and the space-hogger scan).
        let tmp = TempDir::new("db_overlap_files");
        tmp.file("a.txt", &[0u8; 100]);
        tmp.file("sub/b.txt", &[0u8; 250]);
        // The db (plus its `-wal`/`-shm` siblings) must live outside the
        // tree being indexed, or the walk would pick up SQLite's own files
        // as extra, spuriously "unindexed-until-now" entries.
        let db_dir = TempDir::new("db_overlap_files_db");
        let db_path = db_dir.path().join("index.db");
        let roots = vec![tmp.path().to_path_buf(), tmp.path().to_path_buf()];
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, _rx) = std::sync::mpsc::channel();

        let indexed = DbManager::index_multiple_to_sqlite(&db_path, &roots, cancel, tx)
            .expect("indexing overlapping roots");
        assert_eq!(indexed, 2, "each real file must be counted exactly once");

        let conn = Connection::open(&db_path).expect("open");
        let file_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
            .expect("query");
        assert_eq!(file_count, 2);

        let total_size: i64 = conn
            .query_row("SELECT COALESCE(SUM(size), 0) FROM files", [], |row| {
                row.get(0)
            })
            .expect("query");
        assert_eq!(total_size, 350, "sizes must not be doubled");
    }

    fn index_into(tmp: &TempDir, db_dir: &TempDir) -> PathBuf {
        let db_path = db_dir.path().join("index.db");
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, _rx) = std::sync::mpsc::channel();
        DbManager::index_multiple_to_sqlite(&db_path, &[tmp.path().to_path_buf()], cancel, tx)
            .expect("index");
        db_path
    }

    #[test]
    fn query_disk_index_finds_directories_and_type_folder() {
        let tmp = TempDir::new("db_query_dirs");
        tmp.file("notes.txt", b"hi");
        tmp.dir("src");
        tmp.file("src/main.rs", b"fn main() {}");
        let db_dir = TempDir::new("db_query_dirs_db");
        let db_path = index_into(&tmp, &db_dir);

        let folders = DbManager::query_disk_index(
            &db_path,
            &crate::search::ParsedQuery::parse("type:folder"),
        )
        .expect("query");
        assert!(
            folders.iter().any(|n| n.is_dir && n.name == "src"),
            "type:folder must return indexed directories, got {folders:?}"
        );
        assert!(folders.iter().all(|n| n.is_dir));

        let named =
            DbManager::query_disk_index(&db_path, &crate::search::ParsedQuery::parse("src"))
                .expect("query");
        assert!(
            named.iter().any(|n| n.is_dir && n.name == "src"),
            "a name search must hit directories, got {named:?}"
        );
    }

    #[test]
    fn query_disk_index_matches_mixed_case_extensions() {
        let tmp = TempDir::new("db_query_ext");
        tmp.file("Report.PDF", b"%PDF");
        let db_dir = TempDir::new("db_query_ext_db");
        let db_path = index_into(&tmp, &db_dir);

        let hits =
            DbManager::query_disk_index(&db_path, &crate::search::ParsedQuery::parse("type:pdf"))
                .expect("query");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "Report.PDF");
        assert!(!hits[0].is_dir);
    }

    #[test]
    fn query_disk_index_scopes_to_a_subtree() {
        let tmp = TempDir::new("db_query_scope");
        tmp.file("root.txt", b"root");
        tmp.file("sub/nested.txt", b"nest");
        let db_dir = TempDir::new("db_query_scope_db");
        let db_path = index_into(&tmp, &db_dir);

        let mut parsed = crate::search::ParsedQuery::parse("txt");
        parsed.scope_path = Some(tmp.path().join("sub"));
        let hits = DbManager::query_disk_index(&db_path, &parsed).expect("query");
        assert_eq!(hits.len(), 1, "got {hits:?}");
        assert_eq!(hits[0].name, "nested.txt");
    }

    #[test]
    fn delete_from_index_removes_nested_directories_and_files() {
        let tmp = TempDir::new("db_del_tree");
        tmp.file("keep.txt", b"k");
        tmp.file("gone/a.txt", b"a");
        tmp.file("gone/deep/b.txt", b"b");
        let db_dir = TempDir::new("db_del_tree_db");
        let db_path = index_into(&tmp, &db_dir);

        DbManager::delete_from_index(&db_path, &tmp.path().join("gone")).expect("delete");

        let leftovers =
            DbManager::query_disk_index(&db_path, &crate::search::ParsedQuery::parse(""))
                .expect("query");
        let names: Vec<&str> = leftovers.iter().map(|n| n.name.as_str()).collect();
        assert!(
            !names
                .iter()
                .any(|n| *n == "a.txt" || *n == "b.txt" || *n == "gone" || *n == "deep"),
            "nested rows must be gone, got {names:?}"
        );
        assert!(names.contains(&"keep.txt"), "unrelated file must remain");
    }

    #[test]
    fn delete_from_index_decrements_directory_direct_size() {
        let tmp = TempDir::new("db_del_size");
        tmp.file("a.bin", &[0u8; 100]);
        tmp.file("b.bin", &[0u8; 50]);
        let db_dir = TempDir::new("db_del_size_db");
        let db_path = index_into(&tmp, &db_dir);

        let before = DbManager::query_space_hoggers_from_sqlite(&db_path).expect("hoggers");
        let root_size = before
            .iter()
            .find(|(p, _)| p == tmp.path())
            .map(|(_, s)| *s)
            .expect("root in hoggers");
        assert_eq!(root_size, 150);

        DbManager::delete_from_index(&db_path, &tmp.path().join("a.bin")).expect("delete");

        let after = DbManager::query_space_hoggers_from_sqlite(&db_path).expect("hoggers");
        let root_size = after
            .iter()
            .find(|(p, _)| p == tmp.path())
            .map(|(_, s)| *s)
            .expect("root in hoggers");
        assert_eq!(root_size, 50);
    }

    #[test]
    fn cancelled_index_does_not_commit() {
        let tmp = TempDir::new("db_cancel");
        tmp.file("a.txt", b"hello");
        let db_dir = TempDir::new("db_cancel_db");
        let db_path = db_dir.path().join("index.db");
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let (tx, _rx) = std::sync::mpsc::channel();
        let result =
            DbManager::index_multiple_to_sqlite(&db_path, &[tmp.path().to_path_buf()], cancel, tx);
        assert!(result.is_err(), "cancelled index must not report success");
        // The transaction is rolled back; an empty-or-missing files table is fine,
        // a committed file row is not.
        if db_path.exists() {
            let conn = Connection::open(&db_path).expect("open");
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
                .unwrap_or(0);
            assert_eq!(count, 0, "cancelled rebuild must not commit file rows");
        }
    }

    #[test]
    fn remove_index_files_deletes_wal_and_shm() {
        let tmp = TempDir::new("db_wal");
        let db = tmp.path().join("index.db");
        std::fs::write(&db, b"db").unwrap();
        std::fs::write(tmp.path().join("index.db-wal"), b"wal").unwrap();
        std::fs::write(tmp.path().join("index.db-shm"), b"shm").unwrap();
        remove_index_files(&db).expect("remove");
        assert!(!db.exists());
        assert!(!tmp.path().join("index.db-wal").exists());
        assert!(!tmp.path().join("index.db-shm").exists());
    }
}
