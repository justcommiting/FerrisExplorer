use std::path::PathBuf;
use crate::core::VNode;

pub struct QueryCompiler;

impl QueryCompiler {
    /// Checks if a file name matches a query string using subsequence fuzzy matching.
    /// Example: Query "cargo" matches "crates/ferris-core/Cargo.toml"
    pub fn fuzzy_match(name: &str, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }

        let query_lower = query.to_lowercase();
        let name_lower = name.to_lowercase();

        name_lower.contains(&query_lower)
    }
}

/// Asynchronous filesystem crawler search function.
/// Traverses directory trees, checks cancel signals, and streams results.
pub fn walk_dir_search(
    path: PathBuf,
    query: String,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tx: std::sync::mpsc::Sender<(String, Vec<VNode>)>,
    query_id: String,
) {
    let mut stack = vec![path];
    let mut results = Vec::new();

    while let Some(current_path) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }

        let read_res = std::fs::read_dir(&current_path);
        if let Ok(entries) = read_res {
            for entry in entries.filter_map(|e| e.ok()) {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }

                let path = entry.path();
                let file_name = path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();

                if QueryCompiler::fuzzy_match(&file_name, &query) {
                    if let Ok(meta) = entry.metadata() {
                        let node = VNode {
                            name: file_name,
                            path: path.clone(),
                            size: meta.len(),
                            is_dir: meta.is_dir(),
                            is_symlink: meta.file_type().is_symlink(),
                            modified_at: meta.modified().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0),
                            created_at: meta.created().ok()
                                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                .map(|d| d.as_secs()).unwrap_or(0),
                            readonly: meta.permissions().readonly(),
                            mime_type: if meta.is_dir() { "inode/directory".to_string() } else { "application/octet-stream".to_string() },
                        };
                        results.push(node);

                        // Progressive batches of 20
                        if results.len() % 20 == 0 {
                            let _ = tx.send((query_id.clone(), results.clone()));
                        }
                        if results.len() >= 200 {
                            let _ = tx.send((query_id.clone(), results));
                            return;
                        }
                    }
                }

                if path.is_dir() {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if !name.starts_with('.') && name != "Library" && name != "node_modules" && name != "target" {
                            stack.push(path);
                        }
                    }
                }
            }
        }
    }

    // Final check-in
    let _ = tx.send((query_id, results));
}
