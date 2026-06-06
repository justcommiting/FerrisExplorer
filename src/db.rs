use rusqlite::{Connection, Result};
use std::collections::HashSet;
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
    path TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_dir_parent_name ON directories(parent_id, name);
CREATE INDEX IF NOT EXISTS idx_dir_parent ON directories(parent_id);
CREATE INDEX IF NOT EXISTS idx_dir_path ON directories(path);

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
CREATE INDEX IF NOT EXISTS idx_files_name ON files(name);
CREATE INDEX IF NOT EXISTS idx_files_metadata ON files(extension, size, modified_at);
"#;

// ── Shared filesystem walk helpers ──────────────────────────────────────────
// These eliminate ~400 lines of duplicated walk logic across 7 index functions.

/// Construct a VNode from a directory entry's metadata.
fn vnode_from_entry(
    path: &Path,
    name: &str,
    meta: &std::fs::Metadata,
    is_dir: bool,
) -> crate::core::VNode {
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

    if is_dir {
        crate::core::VNode {
            name: name.to_string(),
            path: path.to_path_buf(),
            size: 0,
            is_dir: true,
            is_symlink: meta.file_type().is_symlink(),
            modified_at: modified,
            created_at: created,
            readonly: meta.permissions().readonly(),
            mime_type: "inode/directory".to_string(),
        }
    } else {
        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
        let mime_type = match ext.as_deref() {
            Some("rs") => "text/rust".to_string(),
            Some("toml") => "text/toml".to_string(),
            Some("txt") => "text/plain".to_string(),
            Some("md") => "text/markdown".to_string(),
            Some("png") => "image/png".to_string(),
            Some("jpg") | Some("jpeg") => "image/jpeg".to_string(),
            Some("json") => "application/json".to_string(),
            _ => "application/octet-stream".to_string(),
        };
        crate::core::VNode {
            name: name.to_string(),
            path: path.to_path_buf(),
            size: meta.len(),
            is_dir: false,
            is_symlink: meta.file_type().is_symlink(),
            modified_at: modified,
            created_at: created,
            readonly: meta.permissions().readonly(),
            mime_type,
        }
    }
}

/// Should a directory be skipped (hidden, build artifacts)?
fn skip_dir(name: &str) -> bool {
    name.starts_with('.') || name == "Library" || name == "node_modules" || name == "target"
}

/// Core directory tree walker. Calls `on_node` for every file and directory found.
/// Skips hidden/bulk dirs. Checks cancel signal. Reports progress every 5000 files.
/// Returns the total number of file entries processed.
fn walk_directories<F>(
    roots: &[PathBuf],
    cancel: &std::sync::atomic::AtomicBool,
    progress_tx: &std::sync::mpsc::Sender<usize>,
    mut on_node: F,
) -> usize
where
    F: FnMut(crate::core::VNode),
{
    let mut stack: Vec<PathBuf> = roots.iter().cloned().rev().collect();
    let mut total_files = 0;

    while let Some(current_dir) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return total_files;
        }

        if let Ok(entries) = std::fs::read_dir(&current_dir) {
            for entry in entries.filter_map(|e| e.ok()) {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return total_files;
                }

                let path = entry.path();
                let name = match path.file_name().and_then(|n| n.to_str()) {
                    Some(n) => n.to_string(),
                    None => continue,
                };

                if path.is_dir() {
                    if skip_dir(&name) {
                        continue;
                    }
                    if let Ok(meta) = entry.metadata() {
                        let node = vnode_from_entry(&path, &name, &meta, true);
                        on_node(node);
                    }
                    stack.push(path);
                } else if let Ok(meta) = entry.metadata() {
                    let node = vnode_from_entry(&path, &name, &meta, false);
                    on_node(node);
                    total_files += 1;
                    if total_files % 5000 == 0 {
                        let _ = progress_tx.send(total_files);
                    }
                }
            }
        }
    }
    total_files
}

/// Serialize a Vec<VNode> to a gzip-compressed JSON file.
fn write_compressed_index(dest_path: &Path, nodes: &[crate::core::VNode]) -> std::io::Result<()> {
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let file = std::fs::File::create(dest_path)?;
    let writer = std::io::BufWriter::new(file);
    let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
    serde_json::to_writer(encoder, nodes)?;
    Ok(())
}


pub struct DbManager;

impl DbManager {
    pub fn init_db(conn: &Connection) -> Result<()> {
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    /// Indexes a single root to a brand-new SQLite database.
    pub fn index_directory_to_sqlite(
        db_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let mut conn = Connection::open(db_path)?;
        DbManager::init_db(&conn)?;

        let tx = conn.transaction()?;
        let mut dir_map = std::collections::HashMap::new();
        let mut dir_stmt = tx.prepare(
            "INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;
        let mut file_stmt = tx.prepare(
            "INSERT INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;

        // Insert root directory
        tx.execute(
            "INSERT INTO directories (parent_id, name, path) VALUES (NULL, ?, ?)",
            [root.file_name().unwrap_or_default().to_string_lossy(), root.to_string_lossy()],
        )?;
        let root_id = tx.last_insert_rowid();
        dir_map.insert(root.to_path_buf(), root_id);

        // Delegate tree walking to the shared walker
        let mut total_indexed = 0;
        {
            let dir_map = &mut dir_map;
            let dir_stmt = &mut dir_stmt;
            let file_stmt = &mut file_stmt;
            let tx = &tx;
            let root_id = root_id;

            let root_path = root.to_path_buf();
            walk_directories(&[root_path.clone()], &cancel, &progress_tx, |node| {
                if node.is_dir {
                    // Skip the root dir (already manually inserted above)
                    if node.path == root_path {
                        return;
                    }
                    if let Some(parent) = node.path.parent() {
                        let parent_id = *dir_map.get(parent).unwrap_or(&root_id);
                        let path_str = node.path.to_string_lossy().into_owned();
                        if let Err(e) = dir_stmt.execute(rusqlite::params![
                            Some(parent_id), Some(node.name), Some(path_str)
                        ]) {
                            eprintln!("DB insert dir error: {e}");
                        }
                        let dir_id = tx.last_insert_rowid();
                        dir_map.insert(node.path.clone(), dir_id);
                    }
                } else if let Some(parent) = node.path.parent() {
                    if let Some(&directory_id) = dir_map.get(parent) {
                        let ext = node.path.extension().map(|e| e.to_string_lossy().into_owned());
                        if let Err(e) = file_stmt.execute(rusqlite::params![
                            directory_id,
                            node.name,
                            node.size as i64,
                            node.modified_at as i64,
                            node.created_at as i64,
                            ext,
                        ]) {
                            eprintln!("DB insert file error: {e}");
                        }
                        total_indexed += 1;
                    }
                }
            });
        }

        dir_stmt.finalize()?;
        file_stmt.finalize()?;
        tx.commit()?;
        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    /// Queries the precomputed database index using a high-speed SQL JOIN.
    pub fn query_disk_index(
        db_path: &Path,
        parsed: &crate::search::ParsedQuery,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = Connection::open(db_path)?;

        // Build dynamic WHERE clause from parsed query filters
        let mut conditions: Vec<String> = Vec::new();
        let mut param_values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();

        // Text filter on name
        if !parsed.text.is_empty() {
            let like_val = format!("%{}%", parsed.text.replace('%', "\\%").replace('_', "\\_"));
            conditions.push("f.name LIKE ? ESCAPE '\\'".to_string());
            param_values.push(Box::new(like_val));
        }

        // Extension filter
        if let Some(ref ext) = parsed.ext {
            if ext != "folder" {
                conditions.push("f.extension = ?".to_string());
                param_values.push(Box::new(ext.clone()));
            }
        }

        // Size filters
        if let Some(min) = parsed.min_size {
            conditions.push("f.size >= ?".to_string());
            param_values.push(Box::new(min as i64));
        }
        if let Some(max) = parsed.max_size {
            conditions.push("f.size <= ?".to_string());
            param_values.push(Box::new(max as i64));
        }

        // Age filters (modified_at is stored as unix timestamp in seconds)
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

        let param_refs: Vec<&dyn rusqlite::types::ToSql> = param_values.iter().map(|p| p.as_ref()).collect();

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

        let mut results = Vec::new();
        for node in nodes_iter {
            if let Ok(n) = node {
                results.push(n);
            }
        }
        Ok(results)
    }

    #[allow(dead_code)]
    pub fn resolve_file_path(conn: &Connection, file_id: i64) -> Result<PathBuf> {
        let mut stmt = conn.prepare("SELECT directory_id, name FROM files WHERE id = ?")?;
        let (mut dir_id, file_name): (i64, String) = stmt.query_row([file_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;

        let mut path_segments = vec![file_name];
        let mut dir_stmt = conn.prepare("SELECT parent_id, name FROM directories WHERE id = ?")?;

        loop {
            let res: Option<(Option<i64>, String)> = dir_stmt
                .query_row([dir_id], |row| {
                    Ok(Some((row.get(0).ok(), row.get(1)?)))
                })
                .unwrap_or(None);

            if let Some((parent, name)) = res {
                path_segments.push(name);
                if let Some(next_id) = parent {
                    dir_id = next_id;
                } else {
                    break;
                }
            } else {
                break;
            }
        }

        path_segments.reverse();
        let mut full_path = PathBuf::new();
        for segment in path_segments {
            full_path.push(segment);
        }
        Ok(full_path)
    }

    // ── Compressed (.json.gz) index functions ──────────────────────────────

    pub fn build_compressed_index(
        dest_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        let mut nodes = Vec::new();
        let total = walk_directories(&[root.to_path_buf()], &cancel, &progress_tx, |node| {
            nodes.push(node);
        });
        write_compressed_index(dest_path, &nodes)?;
        let _ = progress_tx.send(total);
        Ok(total)
    }

    /// Loads a compressed index from disk and decompresses it back into memory.
    pub fn load_compressed_index(
        db_path: &Path,
    ) -> std::result::Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let file = std::fs::File::open(db_path)?;
        let reader = std::io::BufReader::new(file);
        let decoder = flate2::read::GzDecoder::new(reader);
        let nodes: Vec<crate::core::VNode> = serde_json::from_reader(decoder)?;
        Ok(nodes)
    }

    /// Append a single root to an existing compressed index.
    #[allow(dead_code)]
    pub fn append_compressed_index(
        dest_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        // Reuse the multi-root append with a single root
        Self::append_compressed_index_multi(dest_path, &[root.to_path_buf()], cancel, progress_tx)
    }

    /// Loads existing compressed index and appends new files/dirs from multiple roots.
    /// Deduplicates by full path so previously indexed entries are not duplicated.
    pub fn append_compressed_index_multi(
        dest_path: &Path,
        roots: &[PathBuf],
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        // Load existing nodes + build set of known paths for dedup
        let mut known_paths = HashSet::new();
        let mut nodes = if dest_path.exists() {
            let existing = Self::load_compressed_index(dest_path).unwrap_or_default();
            for node in &existing {
                known_paths.insert(node.path.clone());
            }
            existing
        } else {
            Vec::new()
        };
        let original_count = nodes.len();

        let total = walk_directories(roots, &cancel, &progress_tx, |node| {
            if known_paths.insert(node.path.clone()) {
                nodes.push(node);
            }
        });

        if nodes.len() > original_count {
            write_compressed_index(dest_path, &nodes)?;
        }
        let _ = progress_tx.send(total);
        Ok(total)
    }

    pub fn build_compressed_index_multi(
        dest_path: &Path,
        roots: &[PathBuf],
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        let mut nodes = Vec::new();
        let total = walk_directories(roots, &cancel, &progress_tx, |node| {
            nodes.push(node);
        });
        write_compressed_index(dest_path, &nodes)?;
        let _ = progress_tx.send(total);
        Ok(total)
    }

    // ── SQLite index functions ────────────────────────────────────────────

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

        let tx = conn.transaction()?;
        let mut dir_map = std::collections::HashMap::new();
        let mut dir_stmt = tx.prepare(
            "INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;
        let mut file_stmt = tx.prepare(
            "INSERT INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;
        let mut check_dir_stmt = tx.prepare(
            "SELECT id FROM directories WHERE path = ?"
        )?;

        let mut total_indexed = 0;

        for root in roots {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            let root_path_str = root.to_string_lossy().into_owned();
            let root_id = if let Ok(id) = check_dir_stmt.query_row([&root_path_str], |row| row.get::<_, i64>(0)) {
                id
            } else {
                let name = root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root_path_str.clone());
                tx.execute(
                    "INSERT INTO directories (parent_id, name, path) VALUES (NULL, ?, ?)",
                    [&name, &root_path_str],
                )?;
                tx.last_insert_rowid()
            };
            dir_map.insert(root.to_path_buf(), root_id);

            // Collect child dirs for this root so we can process them
            let mut child_stack = vec![root.to_path_buf()];

            while let Some(current_dir) = child_stack.pop() {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }

                let parent_id = *dir_map.get(&current_dir).unwrap_or(&root_id);

                if let Ok(entries) = std::fs::read_dir(&current_dir) {
                    for entry in entries.filter_map(|e| e.ok()) {
                        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }

                        let path = entry.path();
                        let name = match path.file_name().and_then(|n| n.to_str()) {
                            Some(n) => n.to_string(),
                            None => continue,
                        };

                        if path.is_dir() {
                            if skip_dir(&name) {
                                continue;
                            }
                            let path_str = path.to_string_lossy().into_owned();
                            let dir_id = if let Ok(id) = check_dir_stmt.query_row([&path_str], |row| row.get::<_, i64>(0)) {
                                id
                            } else {
                                dir_stmt.execute(rusqlite::params![Some(parent_id), Some(name), Some(path_str)])?;
                                tx.last_insert_rowid()
                            };
                            dir_map.insert(path.clone(), dir_id);
                            child_stack.push(path);
                        } else if let Ok(meta) = entry.metadata() {
                            let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                            let modified = meta.modified().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0);
                            let created = meta.created().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0);

                            file_stmt.execute(rusqlite::params![
                                parent_id,
                                name,
                                meta.len() as i64,
                                modified as i64,
                                created as i64,
                                ext,
                            ])?;

                            total_indexed += 1;
                            if total_indexed % 5000 == 0 {
                                let _ = progress_tx.send(total_indexed);
                            }
                        }
                    }
                }
            }
        }

        dir_stmt.finalize()?;
        file_stmt.finalize()?;
        check_dir_stmt.finalize()?;
        tx.commit()?;
        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    /// Appends new directories/files from multiple roots into an existing SQLite index,
    /// skipping paths that are already present (deduplication by path).
    pub fn append_multiple_to_sqlite(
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

        let tx = conn.transaction()?;
        let mut dir_map = std::collections::HashMap::new();
        let mut dir_stmt = tx.prepare(
            "INSERT OR IGNORE INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;
        let mut file_stmt = tx.prepare(
            "INSERT OR IGNORE INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;
        let mut check_dir_stmt = tx.prepare(
            "SELECT id FROM directories WHERE path = ?"
        )?;

        let mut total_indexed = 0;

        for root in roots {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            let root_path_str = root.to_string_lossy().into_owned();
            let root_id = if let Ok(id) = check_dir_stmt.query_row([&root_path_str], |row| row.get::<_, i64>(0)) {
                id
            } else {
                let name = root.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| root_path_str.clone());
                dir_stmt.execute(rusqlite::params![None::<i64>, &name, &root_path_str])?;
                tx.last_insert_rowid()
            };
            dir_map.insert(root.to_path_buf(), root_id);

            let mut child_stack = vec![root.to_path_buf()];

            while let Some(current_dir) = child_stack.pop() {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    break;
                }

                let parent_id = *dir_map.get(&current_dir).unwrap_or(&root_id);

                if let Ok(entries) = std::fs::read_dir(&current_dir) {
                    for entry in entries.filter_map(|e| e.ok()) {
                        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                            break;
                        }

                        let path = entry.path();
                        let name = match path.file_name().and_then(|n| n.to_str()) {
                            Some(n) => n.to_string(),
                            None => continue,
                        };

                        if path.is_dir() {
                            if skip_dir(&name) {
                                continue;
                            }
                            let path_str = path.to_string_lossy().into_owned();
                            let dir_id = if let Ok(id) = check_dir_stmt.query_row([&path_str], |row| row.get::<_, i64>(0)) {
                                id
                            } else {
                                dir_stmt.execute(rusqlite::params![Some(parent_id), Some(&name), Some(&path_str)])?;
                                tx.last_insert_rowid()
                            };
                            dir_map.insert(path.clone(), dir_id);
                            child_stack.push(path);
                        } else if let Ok(meta) = entry.metadata() {
                            let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                            let modified = meta.modified().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0);
                            let created = meta.created().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0);

                            file_stmt.execute(rusqlite::params![
                                parent_id,
                                name,
                                meta.len() as i64,
                                modified as i64,
                                created as i64,
                                ext,
                            ])?;

                            total_indexed += 1;
                            if total_indexed % 5000 == 0 {
                                let _ = progress_tx.send(total_indexed);
                            }
                        }
                    }
                }
            }
        }

        dir_stmt.finalize()?;
        file_stmt.finalize()?;
        check_dir_stmt.finalize()?;
        tx.commit()?;
        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    pub fn query_space_hoggers_from_sqlite(
        db_path: &Path,
    ) -> Result<Vec<(PathBuf, u64)>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = Connection::open(db_path)?;
        let mut stmt = conn.prepare(
            "SELECT d.path, SUM(f.size) as total_size
             FROM files f
             JOIN directories d ON f.directory_id = d.id
             GROUP BY d.id
             ORDER BY total_size DESC
             LIMIT 50"
        )?;

        let rows = stmt.query_map([], |row| {
            let path_str: String = row.get(0)?;
            let total_size: i64 = row.get(1)?;
            Ok((PathBuf::from(path_str), total_size as u64))
        })?;

        let mut results = Vec::new();
        for row in rows {
            if let Ok(res) = row {
                results.push(res);
            }
        }
        Ok(results)
    }
}
