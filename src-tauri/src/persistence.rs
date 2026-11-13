use std::path::PathBuf;

use crate::sys;

/// Write via a temp file and rename so a crash or full disk mid-write can't
/// leave a truncated settings file behind.
fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

const MAX_SEARCH_HISTORY: usize = 30;

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct SavedSearch {
    pub name: String,
    pub query: String,
    /// Pinned searches are listed in the sidebar as smart folders.
    /// Settings written before this field existed load as unpinned.
    #[serde(default)]
    pub pinned: bool,
}

impl SavedSearch {
    pub fn new(name: impl Into<String>, query: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            query: query.into(),
            pinned: false,
        }
    }
}

pub struct SavedSearchesStore;

impl SavedSearchesStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_saved_searches.json")
    }

    pub fn defaults() -> Vec<SavedSearch> {
        vec![
            SavedSearch::new("Large files", "size:>1gb"),
            SavedSearch::new("Recently modified", "modified:<24h"),
            SavedSearch::new("Rust files", "ext:rs"),
            SavedSearch::new("TODOs", "content:\"TODO\""),
            SavedSearch::new("Git changes", "git:modified"),
        ]
    }

    pub fn load() -> Vec<SavedSearch> {
        let Some(raw) = std::fs::read_to_string(Self::path()).ok() else {
            return Self::defaults();
        };
        if let Ok(v) = serde_json::from_str::<Vec<SavedSearch>>(&raw) {
            if v.is_empty() {
                return Self::defaults();
            }
            return v;
        }
        if let Ok(v) = serde_json::from_str::<Vec<String>>(&raw) {
            return v
                .into_iter()
                .map(|q| SavedSearch::new(q.clone(), q))
                .collect();
        }
        Self::defaults()
    }

    pub fn save(searches: &[SavedSearch]) {
        if let Ok(json) = serde_json::to_string_pretty(searches) {
            if let Err(e) = write_atomic(&Self::path(), json.as_bytes()) {
                eprintln!("Failed to save searches: {e}");
            }
        }
    }
}

pub struct FavoritesStore;

impl FavoritesStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_favorites.json")
    }

    pub fn load() -> Vec<PathBuf> {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    pub fn save(paths: &[PathBuf]) {
        if let Ok(json) = serde_json::to_string_pretty(paths) {
            let _ = write_atomic(&Self::path(), json.as_bytes());
        }
    }
}

pub struct SearchHistoryStore;

impl SearchHistoryStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_search_history.json")
    }

    pub fn load() -> Vec<String> {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    fn save(history: &[String]) {
        if let Ok(json) = serde_json::to_string(history) {
            if let Err(e) = write_atomic(&Self::path(), json.as_bytes()) {
                eprintln!("Failed to save search history: {e}");
            }
        }
    }

    pub fn push(history: &mut Vec<String>, query: String) {
        if query.is_empty() {
            return;
        }
        if let Some(pos) = history.iter().position(|h| *h == query) {
            history.remove(pos);
        }
        history.insert(0, query);
        history.truncate(MAX_SEARCH_HISTORY);
        Self::save(history);
    }
}

pub struct IndexStatus;

impl IndexStatus {
    pub fn db_path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_index.db")
    }

    pub fn compute() -> String {
        let db = Self::db_path();
        if db.exists() {
            if let Ok(meta) = std::fs::metadata(&db) {
                let kb = meta.len() / 1024;
                if kb == 0 {
                    "Index ✓".to_string()
                } else {
                    format!("Index ✓ ({} KB)", kb)
                }
            } else {
                "Index ✓".to_string()
            }
        } else {
            "Not indexed".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_search_defaults_cover_the_headline_queries() {
        let d = SavedSearchesStore::defaults();
        assert!(d.iter().any(|s| s.query == "size:>1gb"));
        assert!(d.iter().any(|s| s.query == "ext:rs"));
        assert!(d.iter().any(|s| s.query.contains("TODO")));
        assert!(d.iter().any(|s| s.query == "git:modified"));
    }

    #[test]
    fn saved_search_from_before_pinning_loads_unpinned() {
        let old: Vec<SavedSearch> =
            serde_json::from_str(r#"[{"name":"Rust files","query":"ext:rs"}]"#).unwrap();
        assert_eq!(old, vec![SavedSearch::new("Rust files", "ext:rs")]);
        assert!(!old[0].pinned);
    }

    #[test]
    fn pinned_saved_search_round_trips() {
        let mut s = SavedSearch::new("Big", "size:>1gb");
        s.pinned = true;
        let json = serde_json::to_string(&[s.clone()]).unwrap();
        let back: Vec<SavedSearch> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, vec![s]);
    }
}
