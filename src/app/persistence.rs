use std::path::PathBuf;

use crate::sys;

const MAX_SEARCH_HISTORY: usize = 30;

pub struct SavedSearchesStore;

impl SavedSearchesStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_saved_searches.json")
    }

    pub fn load() -> Vec<String> {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    pub fn save(searches: &[String]) {
        if let Ok(json) = serde_json::to_string(searches) {
            if let Err(e) = std::fs::write(Self::path(), &json) {
                eprintln!("Failed to save searches: {e}");
            }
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
            if let Err(e) = std::fs::write(Self::path(), &json) {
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
                format!("Index ready ({} KB)", meta.len() / 1024)
            } else {
                "Index ready".to_string()
            }
        } else {
            "Not indexed".to_string()
        }
    }
}
