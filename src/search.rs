use std::path::PathBuf;
use crate::core::VNode;

/// A parsed search query with optional filters and a text component.
#[derive(Debug, Clone, Default)]
pub struct ParsedQuery {
    /// The raw text portion for fuzzy name matching (filters stripped).
    pub text: String,
    /// Optional extension filter: e.g. "pdf", "rs", "jpg"
    pub ext: Option<String>,
    /// Minimum file size in bytes.
    pub min_size: Option<u64>,
    /// Maximum file size in bytes.
    pub max_size: Option<u64>,
    /// Maximum age in seconds (files modified more recently than this).
    pub max_age_secs: Option<u64>,
    /// Minimum age in seconds (files modified longer ago than this).
    pub min_age_secs: Option<u64>,
    /// If true, search only the current directory without recursing into subdirs.
    pub scope_current_dir: bool,
    /// Resolved path to scope to — set by the caller when scope_current_dir is true.
    pub scope_path: Option<PathBuf>,
}

impl ParsedQuery {
    /// Parse a raw search string into structured filters + text.
    /// Supports:  type:pdf  size:>1mb  size:<500kb  modified:<30d  modified:>7d  here:
    pub fn parse(raw: &str) -> Self {
        let mut text_parts = Vec::new();
        let mut ext: Option<String> = None;
        let mut min_size: Option<u64> = None;
        let mut max_size: Option<u64> = None;
        let mut max_age_secs: Option<u64> = None;
        let mut min_age_secs: Option<u64> = None;
        let mut scope_current_dir = false;

        for token in raw.split_whitespace() {
            if let Some(val) = token.strip_prefix("type:") {
                ext = Some(val.to_lowercase());
            } else if let Some(val) = token.strip_prefix("size:>") {
                min_size = Some(parse_size(val));
            } else if let Some(val) = token.strip_prefix("size:<") {
                max_size = Some(parse_size(val));
            } else if let Some(val) = token.strip_prefix("modified:<") {
                max_age_secs = parse_duration(val).map(|s| s as u64);
            } else if let Some(val) = token.strip_prefix("modified:>") {
                min_age_secs = parse_duration(val).map(|s| s as u64);
            } else if token.strip_prefix("here:").map_or(false, |v| v.is_empty()) {
                scope_current_dir = true;
            } else {
                text_parts.push(token);
            }
        }

        ParsedQuery {
            text: text_parts.join(" "),
            ext,
            min_size,
            max_size,
            max_age_secs,
            min_age_secs,
            scope_current_dir,
            scope_path: None,
        }
    }

    /// Check if a VNode matches all filter criteria (name, extension, size, age).
    pub fn matches(&self, node: &VNode, now_secs: u64) -> bool {
        // Text fuzzy match
        if !self.text.is_empty() && !fuzzy_match(&node.name, &self.text) {
            return false;
        }
        // Extension filter
        if let Some(ref ext_filter) = self.ext {
            let node_ext = node.path.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_lowercase())
                .unwrap_or_default();
            if node_ext != *ext_filter && !(ext_filter == "folder" && node.is_dir) {
                return false;
            }
        }
        // Size filters
        if let Some(min) = self.min_size {
            if node.size < min {
                return false;
            }
        }
        if let Some(max) = self.max_size {
            if node.size > max {
                return false;
            }
        }
        // Age filters
        if let Some(max_age) = self.max_age_secs {
            if node.modified_at == 0 || now_secs.saturating_sub(node.modified_at) > max_age {
                return false;
            }
        }
        if let Some(min_age) = self.min_age_secs {
            if node.modified_at == 0 || now_secs.saturating_sub(node.modified_at) < min_age {
                return false;
            }
        }
        true
    }

    /// Returns true if there are any active filters beyond plain text.
    #[allow(dead_code)]
    pub fn has_filters(&self) -> bool {
        self.ext.is_some()
            || self.min_size.is_some()
            || self.max_size.is_some()
            || self.max_age_secs.is_some()
            || self.min_age_secs.is_some()
            || self.scope_current_dir
    }
}

/// Score a VNode against a parsed query for ranking results.
/// Higher score = better match.
pub fn rank_result(node: &VNode, query: &ParsedQuery) -> i64 {
    let mut score: i64 = 0;

    let name_lower = node.name.to_lowercase();
    let text_lower = query.text.to_lowercase();

    // Exact match (highest)
    if name_lower == text_lower {
        score += 1000;
    }
    // Prefix match (starts with)
    else if name_lower.starts_with(&text_lower) {
        score += 500;
    }
    // Word boundary match (e.g. "main" in "main.rs")
    else if name_lower.contains(&format!(" {text_lower}")) || name_lower.contains(&format!("_{text_lower}")) || name_lower.contains(&format!("-{text_lower}")) {
        score += 300;
    }
    // Substring match
    else if name_lower.contains(&text_lower) {
        score += 100;
    }

    // Boost for shorter names (less path noise)
    score -= (node.name.len() as i64) * 2;

    // Penalize deep paths (users typically search near their working dir)
    let depth = node.path.components().count() as i64;
    score -= depth * 5;

    // Boost for recent files
    if node.modified_at > 0 {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs() as i64;
        let age_days = (now - node.modified_at as i64) / 86400;
        if age_days < 1 {
            score += 200;
        } else if age_days < 7 {
            score += 100;
        } else if age_days < 30 {
            score += 50;
        }
    }

    // Boost for smaller files (faster to open/preview)
    if !node.is_dir && node.size > 0 && node.size < 100_000 {
        score += 30;
    }

    score
}

/// Sort nodes by rank score descending, then by name alphabetically.
pub fn sort_by_rank(nodes: &mut [VNode], query: &ParsedQuery) {
    nodes.sort_by(|a, b| {
        let score_a = rank_result(a, query);
        let score_b = rank_result(b, query);
        score_b.cmp(&score_a).then(a.name.cmp(&b.name))
    });
}

/// Filter a node list by the parsed query criteria.
pub fn filter_and_rank(nodes: Vec<VNode>, query: &ParsedQuery, now_secs: u64) -> Vec<VNode> {
    let mut results: Vec<VNode> = nodes.into_iter()
        .filter(|n| query.matches(n, now_secs))
        .collect();
    sort_by_rank(&mut results, query);
    results.truncate(200);
    results
}

/// Parse a human-readable size string like "1mb", "500kb", "2gb" into bytes.
fn parse_size(s: &str) -> u64 {
    let s = s.trim().to_lowercase();
    if let Some(val) = s.strip_suffix("gb") {
        val.parse::<f64>().unwrap_or(0.0) as u64 * 1_000_000_000
    } else if let Some(val) = s.strip_suffix("mb") {
        val.parse::<f64>().unwrap_or(0.0) as u64 * 1_000_000
    } else if let Some(val) = s.strip_suffix("kb") {
        val.parse::<f64>().unwrap_or(0.0) as u64 * 1_000
    } else if let Some(val) = s.strip_suffix("b") {
        val.parse::<u64>().unwrap_or(0)
    } else {
        s.parse::<u64>().unwrap_or(0)
    }
}

/// Parse a duration string like "30d", "7d", "1d" into seconds.
fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim().to_lowercase();
    if let Some(val) = s.strip_suffix('d') {
        val.parse::<u64>().ok().map(|d| d * 86400)
    } else if let Some(val) = s.strip_suffix('h') {
        val.parse::<u64>().ok().map(|h| h * 3600)
    } else {
        s.parse::<u64>().ok()
    }
}

/// Checks if a file name matches a query string using substring fuzzy matching.
pub fn fuzzy_match(name: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let query_lower = query.to_lowercase();
    let name_lower = name.to_lowercase();
    name_lower.contains(&query_lower)
}

/// Live filesystem crawler: walks directories, filters + ranks results.
pub fn walk_dir_search(
    path: PathBuf,
    query: ParsedQuery,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    tx: std::sync::mpsc::Sender<(String, Vec<VNode>)>,
    query_id: String,
) {
    let mut stack = vec![path];
    let mut results = Vec::new();
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    while let Some(current_path) = stack.pop() {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }

        if let Ok(entries) = std::fs::read_dir(&current_path) {
            for entry in entries.filter_map(|e| e.ok()) {
                if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                    return;
                }

                let path = entry.path();
                let file_name = path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();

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

                    if query.matches(&node, now_secs) {
                        results.push(node);

                        // Progressive batches of 20
                        if results.len() % 20 == 0 {
                            // Sort progressively by rank
                            let mut batch = results.clone();
                            sort_by_rank(&mut batch, &query);
                            batch.truncate(200);
                            let _ = tx.send((query_id.clone(), batch));
                        }
                        if results.len() >= 1000 {
                            let mut final_batch = results;
                            sort_by_rank(&mut final_batch, &query);
                            final_batch.truncate(200);
                            let _ = tx.send((query_id.clone(), final_batch));
                            return;
                        }
                    }
                }

                if path.is_dir() && !query.scope_current_dir {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        if !name.starts_with('.') && name != "Library" && name != "node_modules" && name != "target" {
                            stack.push(path);
                        }
                    }
                }
            }
        }
    }

    // Final check-in with ranking
    sort_by_rank(&mut results, &query);
    results.truncate(200);
    let _ = tx.send((query_id, results));
}
