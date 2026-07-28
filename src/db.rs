use rusqlite::{Connection, Result};
use std::path::{Path, PathBuf};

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
CREATE INDEX IF NOT EXISTS idx_files_directory ON files(directory_id);
CREATE INDEX IF NOT EXISTS idx_files_dir_size ON files(directory_id, size);
CREATE INDEX IF NOT EXISTS idx_files_name ON files(name);
CREATE INDEX IF NOT EXISTS idx_files_metadata ON files(extension, size, modified_at);
"#;

// ── Shared filesystem walk helpers ──────────────────────────────────────────

fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name == "Library" || name == "node_modules" || name == "target"
}

// ── Walk helpers ──────────────────────────────────────────────────────────────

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
                let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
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
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    pub fn query_disk_index(
        db_path: &Path,
        parsed: &crate::search::ParsedQuery,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = Connection::open(db_path)?;

        let mut conditions: Vec<String> = Vec::new();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        if !parsed.text.is_empty() {
            let like_val = format!("%{}%", parsed.text.replace('%', "\\%").replace('_', "\\_"));
            conditions.push("f.name LIKE ? ESCAPE '\\'".to_string());
            param_values.push(Box::new(like_val));
        }

        if let Some(ref ext) = parsed.ext {
            if ext != "folder" {
                conditions.push("f.extension = ?".to_string());
                param_values.push(Box::new(ext.clone()));
            }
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

        if parsed.scope_current_dir {
            if let Some(ref scope) = parsed.scope_path {
                conditions.push("d.path = ?".to_string());
                param_values.push(Box::new(scope.to_string_lossy().into_owned()));
            }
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
             WHERE {}
             LIMIT 500",
            where_clause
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

        let results = nodes_iter.flatten().collect();
        Ok(results)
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

        let mut conn = Connection::open(db_path)?;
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
        let mut dir_stmt =
            db_tx.prepare("INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?)")?;
        let mut file_stmt = db_tx.prepare(
            "INSERT INTO files (directory_id, name, size, modified_at, created_at, attributes, extension) \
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
                    dir_stmt.execute(rusqlite::params![parent_id, name, path_str])?;
                    let id = db_tx.last_insert_rowid();
                    dir_map.insert(path, id);
                    dir_sizes.insert(id, 0);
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
                        file_stmt.execute(rusqlite::params![
                            dir_id, name, size, modified, created, extension,
                        ])?;
                        *dir_sizes.entry(dir_id).or_insert(0) += size;
                        total_indexed += 1;
                        if total_indexed.is_multiple_of(5000) {
                            let _ = progress_tx.send(total_indexed);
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

        // Write precomputed direct-file sizes so space-hogger queries need no aggregation.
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
        let conn = Connection::open(db_path)?;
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
    /// For directories, deletes the directory entry and cascades to all child files/dirs.
    pub fn delete_from_index(
        db_path: &Path,
        target_path: &Path,
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        let conn = Connection::open(db_path)?;
        let path_str = target_path.to_string_lossy();

        // Check if it matches a directory entry
        let dir_result: Result<i64> = conn.query_row(
            "SELECT id FROM directories WHERE path = ?1",
            [&path_str.as_ref()],
            |row| row.get(0),
        );

        if let Ok(dir_id) = dir_result {
            // Delete all files in this directory (cascades via FK, but do it explicitly)
            conn.execute("DELETE FROM files WHERE directory_id = ?1", [dir_id])?;
            // Delete the directory (cascades to child dirs)
            conn.execute("DELETE FROM directories WHERE id = ?1", [dir_id])?;
        } else {
            // It's a file - find parent directory and delete the file entry
            if let Some(parent) = target_path.parent() {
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
                    conn.execute(
                        "DELETE FROM files WHERE directory_id = ?1 AND name = ?2",
                        rusqlite::params![parent_id, file_name.as_ref()],
                    )?;
                }
            }
        }
        Ok(())
    }
}
