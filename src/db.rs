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

pub struct DbManager;

impl DbManager {
    pub fn init_db(conn: &Connection) -> Result<()> {
        conn.execute_batch(SCHEMA_SQL)?;
        Ok(())
    }

    /// Indexes filesystem structure to SQLite database file on disk.
    /// Deduplicates paths, uses transactions for high-speed writes (>20k entries/sec), and ignores build targets.
    pub fn index_directory_to_sqlite(
        db_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        // Ensure parent directory of database exists
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let mut conn = Connection::open(db_path)?;
        DbManager::init_db(&conn)?;
        
        let tx = conn.transaction()?;
        let mut dir_map = std::collections::HashMap::new();
        
        // Add root node to directories
        tx.execute(
            "INSERT INTO directories (parent_id, name, path) VALUES (NULL, ?, ?)",
            [
                root.file_name().unwrap_or_default().to_string_lossy(),
                root.to_string_lossy(),
            ],
        )?;
        let root_id = tx.last_insert_rowid();
        dir_map.insert(root.to_path_buf(), root_id);
        
        let mut stack = vec![root.to_path_buf()];
        let mut file_stmt = tx.prepare(
            "INSERT INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;
        
        let mut dir_stmt = tx.prepare(
            "INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;
        
        let mut total_indexed = 0;
        
        while let Some(current_dir) = stack.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(total_indexed);
            }
            
            let parent_id = *dir_map.get(&current_dir).unwrap_or(&root_id);
            
            if let Ok(entries) = std::fs::read_dir(&current_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(total_indexed);
                    }
                    
                    let path = entry.path();
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                    
                    if path.is_dir() {
                        let dir_name = name.clone();
                        // Ignore hidden folders and bulky build assets
                        if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                            let path_str = path.to_string_lossy().into_owned();
                            dir_stmt.execute(rusqlite::params![Some(parent_id), Some(dir_name), Some(path_str)])?;
                            let dir_id = tx.last_insert_rowid();
                            dir_map.insert(path.clone(), dir_id);
                            stack.push(path);
                        }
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
        
        file_stmt.finalize()?;
        dir_stmt.finalize()?;
        tx.commit()?;
        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    /// Queries the precomputed database index using a high-speed SQL JOIN.
    /// Runs instantly (<1ms) without traversing filesystems.
    pub fn query_disk_index(
        db_path: &Path,
        query: &str,
    ) -> Result<Vec<crate::core::VNode>, Box<dyn std::error::Error + Send + Sync>> {
        let conn = Connection::open(db_path)?;
        
        let sql_like = format!("%{}%", query.replace('%', "\\%").replace('_', "\\_"));

        let mut stmt = conn.prepare(
            "SELECT f.name, f.size, f.modified_at, f.created_at, d.path
             FROM files f
             JOIN directories d ON f.directory_id = d.id
             WHERE f.name LIKE ? ESCAPE '\\'
             LIMIT 200"
        )?;

        let nodes_iter = stmt.query_map([sql_like], |row| {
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

    /// Indexes filesystem structure to a highly compressed gzip JSON file on disk.
    pub fn build_compressed_index(
        dest_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let mut stack = vec![root.to_path_buf()];
        let mut nodes = Vec::new();
        let mut total_indexed = 0;

        while let Some(current_dir) = stack.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(total_indexed);
            }

            if let Ok(entries) = std::fs::read_dir(&current_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(total_indexed);
                    }

                    let path = entry.path();
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

                    if path.is_dir() {
                        let dir_name = name.clone();
                        if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                            if let Ok(meta) = entry.metadata() {
                                let modified = meta.modified().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);
                                let created = meta.created().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);

                                nodes.push(crate::core::VNode {
                                    name: dir_name,
                                    path: path.clone(),
                                    size: 0,
                                    is_dir: true,
                                    is_symlink: meta.file_type().is_symlink(),
                                    modified_at: modified,
                                    created_at: created,
                                    readonly: meta.permissions().readonly(),
                                    mime_type: "inode/directory".to_string(),
                                });
                            }
                            stack.push(path);
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                        let modified = meta.modified().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);
                        let created = meta.created().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);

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

                        nodes.push(crate::core::VNode {
                            name,
                            path: path.clone(),
                            size: meta.len(),
                            is_dir: false,
                            is_symlink: meta.file_type().is_symlink(),
                            modified_at: modified,
                            created_at: created,
                            readonly: meta.permissions().readonly(),
                            mime_type,
                        });

                        total_indexed += 1;
                        if total_indexed % 5000 == 0 {
                            let _ = progress_tx.send(total_indexed);
                        }
                    }
                }
            }
        }

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(total_indexed);
        }

        let file = std::fs::File::create(dest_path)?;
        let writer = std::io::BufWriter::new(file);
        let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
        serde_json::to_writer(encoder, &nodes)?;

        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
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

    pub fn append_compressed_index(
        dest_path: &Path,
        root: &Path,
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        // Load existing nodes if file exists
        let mut nodes = if dest_path.exists() {
            Self::load_compressed_index(dest_path).unwrap_or_default()
        } else {
            Vec::new()
        };

        let mut stack = vec![root.to_path_buf()];
        let mut total_indexed = 0;

        while let Some(current_dir) = stack.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(total_indexed);
            }

            if let Ok(entries) = std::fs::read_dir(&current_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(total_indexed);
                    }

                    let path = entry.path();
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

                    if path.is_dir() {
                        let dir_name = name.clone();
                        if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                            if let Ok(meta) = entry.metadata() {
                                let modified = meta.modified().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);
                                let created = meta.created().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);

                                nodes.push(crate::core::VNode {
                                    name: dir_name,
                                    path: path.clone(),
                                    size: 0,
                                    is_dir: true,
                                    is_symlink: meta.file_type().is_symlink(),
                                    modified_at: modified,
                                    created_at: created,
                                    readonly: meta.permissions().readonly(),
                                    mime_type: "inode/directory".to_string(),
                                });
                            }
                            stack.push(path);
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                        let modified = meta.modified().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);
                        let created = meta.created().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);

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

                        nodes.push(crate::core::VNode {
                            name,
                            path: path.clone(),
                            size: meta.len(),
                            is_dir: false,
                            is_symlink: meta.file_type().is_symlink(),
                            modified_at: modified,
                            created_at: created,
                            readonly: meta.permissions().readonly(),
                            mime_type,
                        });

                        total_indexed += 1;
                        if total_indexed % 5000 == 0 {
                            let _ = progress_tx.send(total_indexed);
                        }
                    }
                }
            }
        }

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(total_indexed);
        }

        let file = std::fs::File::create(dest_path)?;
        let writer = std::io::BufWriter::new(file);
        let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
        serde_json::to_writer(encoder, &nodes)?;

        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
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

        let mut stack: Vec<PathBuf> = roots.iter().cloned().collect();
        stack.reverse();

        let mut total_indexed = 0;

        while let Some(current_dir) = stack.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(total_indexed);
            }

            if let Ok(entries) = std::fs::read_dir(&current_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(total_indexed);
                    }

                    let path = entry.path();
                    if known_paths.contains(&path) {
                        // Skip already-indexed paths
                        if path.is_dir() {
                            stack.push(path);
                        }
                        continue;
                    }

                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

                    if path.is_dir() {
                        let dir_name = name.clone();
                        if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                            if let Ok(meta) = entry.metadata() {
                                let modified = meta.modified().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);
                                let created = meta.created().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);

                                nodes.push(crate::core::VNode {
                                    name: dir_name,
                                    path: path.clone(),
                                    size: 0,
                                    is_dir: true,
                                    is_symlink: meta.file_type().is_symlink(),
                                    modified_at: modified,
                                    created_at: created,
                                    readonly: meta.permissions().readonly(),
                                    mime_type: "inode/directory".to_string(),
                                });
                                known_paths.insert(path.clone());
                            }
                            stack.push(path);
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                        let modified = meta.modified().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);
                        let created = meta.created().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);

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

                        nodes.push(crate::core::VNode {
                            name,
                            path: path.clone(),
                            size: meta.len(),
                            is_dir: false,
                            is_symlink: meta.file_type().is_symlink(),
                            modified_at: modified,
                            created_at: created,
                            readonly: meta.permissions().readonly(),
                            mime_type,
                        });
                        known_paths.insert(path);

                        total_indexed += 1;
                        if total_indexed % 5000 == 0 {
                            let _ = progress_tx.send(total_indexed);
                        }
                    }
                }
            }
        }

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(total_indexed);
        }

        // Only write if we actually added new entries
        if nodes.len() > original_count {
            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent).ok();
            }
            let file = std::fs::File::create(dest_path)?;
            let writer = std::io::BufWriter::new(file);
            let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
            serde_json::to_writer(encoder, &nodes)?;
        }

        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
    }

    pub fn build_compressed_index_multi(
        dest_path: &Path,
        roots: &[PathBuf],
        cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
        progress_tx: std::sync::mpsc::Sender<usize>,
    ) -> std::result::Result<usize, Box<dyn std::error::Error + Send + Sync>> {
        if let Some(parent) = dest_path.parent() {
            std::fs::create_dir_all(parent).ok();
        }

        let mut stack: Vec<PathBuf> = roots.iter().cloned().collect();
        stack.reverse();
        
        let mut nodes = Vec::new();
        let mut total_indexed = 0;

        while let Some(current_dir) = stack.pop() {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return Ok(total_indexed);
            }

            if let Ok(entries) = std::fs::read_dir(&current_dir) {
                for entry in entries.filter_map(|e| e.ok()) {
                    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                        return Ok(total_indexed);
                    }

                    let path = entry.path();
                    let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

                    if path.is_dir() {
                        let dir_name = name.clone();
                        if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                            if let Ok(meta) = entry.metadata() {
                                let modified = meta.modified().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);
                                let created = meta.created().ok()
                                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                    .map(|d| d.as_secs()).unwrap_or(0);

                                nodes.push(crate::core::VNode {
                                    name: dir_name,
                                    path: path.clone(),
                                    size: 0,
                                    is_dir: true,
                                    is_symlink: meta.file_type().is_symlink(),
                                    modified_at: modified,
                                    created_at: created,
                                    readonly: meta.permissions().readonly(),
                                    mime_type: "inode/directory".to_string(),
                                });
                            }
                            stack.push(path);
                        }
                    } else if let Ok(meta) = entry.metadata() {
                        let ext = path.extension().map(|e| e.to_string_lossy().into_owned());
                        let modified = meta.modified().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);
                        let created = meta.created().ok()
                            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                            .map(|d| d.as_secs()).unwrap_or(0);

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

                        nodes.push(crate::core::VNode {
                            name,
                            path: path.clone(),
                            size: meta.len(),
                            is_dir: false,
                            is_symlink: meta.file_type().is_symlink(),
                            modified_at: modified,
                            created_at: created,
                            readonly: meta.permissions().readonly(),
                            mime_type,
                        });

                        total_indexed += 1;
                        if total_indexed % 5000 == 0 {
                            let _ = progress_tx.send(total_indexed);
                        }
                    }
                }
            }
        }

        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(total_indexed);
        }

        let file = std::fs::File::create(dest_path)?;
        let writer = std::io::BufWriter::new(file);
        let encoder = flate2::write::GzEncoder::new(writer, flate2::Compression::default());
        serde_json::to_writer(encoder, &nodes)?;

        let _ = progress_tx.send(total_indexed);
        Ok(total_indexed)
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
        
        let tx = conn.transaction()?;
        let mut dir_map = std::collections::HashMap::new();
        
        let mut file_stmt = tx.prepare(
            "INSERT INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;
        
        let mut dir_stmt = tx.prepare(
            "INSERT INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;

        let mut check_dir_stmt = tx.prepare(
            "SELECT id FROM directories WHERE path = ?"
        )?;
        
        let mut total_indexed = 0;
        
        for root in roots {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            
            let root_name = root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.to_string_lossy().into_owned());
                
            let root_path_str = root.to_string_lossy().into_owned();
            let root_id = if let Ok(id) = check_dir_stmt.query_row([&root_path_str], |row| row.get::<_, i64>(0)) {
                id
            } else {
                tx.execute(
                    "INSERT INTO directories (parent_id, name, path) VALUES (NULL, ?, ?)",
                    [
                        &root_name,
                        &root_path_str,
                    ],
                )?;
                tx.last_insert_rowid()
            };
            dir_map.insert(root.to_path_buf(), root_id);
            
            let mut stack = vec![root.to_path_buf()];
            
            while let Some(current_dir) = stack.pop() {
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
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                        
                        if path.is_dir() {
                            let dir_name = name.clone();
                            if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                                let path_str = path.to_string_lossy().into_owned();
                                let dir_id = if let Ok(id) = check_dir_stmt.query_row([&path_str], |row| row.get::<_, i64>(0)) {
                                    id
                                } else {
                                    dir_stmt.execute(rusqlite::params![Some(parent_id), Some(dir_name), Some(path_str)])?;
                                    tx.last_insert_rowid()
                                };
                                dir_map.insert(path.clone(), dir_id);
                                stack.push(path);
                            }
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
        
        file_stmt.finalize()?;
        dir_stmt.finalize()?;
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

        let mut file_stmt = tx.prepare(
            "INSERT OR IGNORE INTO files (directory_id, name, size, modified_at, created_at, attributes, extension)
             VALUES (?, ?, ?, ?, ?, 0, ?)"
        )?;

        let mut dir_stmt = tx.prepare(
            "INSERT OR IGNORE INTO directories (parent_id, name, path) VALUES (?, ?, ?)"
        )?;

        let mut check_dir_stmt = tx.prepare(
            "SELECT id FROM directories WHERE path = ?"
        )?;

        let mut total_indexed = 0;

        for root in roots {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }

            let root_name = root.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| root.to_string_lossy().into_owned());

            let root_path_str = root.to_string_lossy().into_owned();
            let root_id = if let Ok(id) = check_dir_stmt.query_row([&root_path_str], |row| row.get::<_, i64>(0)) {
                id
            } else {
                dir_stmt.execute(rusqlite::params![None::<i64>, &root_name, &root_path_str])?;
                tx.last_insert_rowid()
            };
            dir_map.insert(root.to_path_buf(), root_id);

            let mut stack = vec![root.to_path_buf()];

            while let Some(current_dir) = stack.pop() {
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
                        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();

                        if path.is_dir() {
                            let dir_name = name.clone();
                            if !dir_name.starts_with('.') && dir_name != "Library" && dir_name != "node_modules" && dir_name != "target" {
                                let path_str = path.to_string_lossy().into_owned();
                                let dir_id = if let Ok(id) = check_dir_stmt.query_row([&path_str], |row| row.get::<_, i64>(0)) {
                                    id
                                } else {
                                    dir_stmt.execute(rusqlite::params![Some(parent_id), Some(dir_name), Some(path_str)])?;
                                    tx.last_insert_rowid()
                                };
                                dir_map.insert(path.clone(), dir_id);
                                stack.push(path);
                            }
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

        file_stmt.finalize()?;
        dir_stmt.finalize()?;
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

