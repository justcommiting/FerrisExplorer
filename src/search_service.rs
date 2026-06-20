use std::path::Path;

use crate::core::VNode;
use crate::db::DbManager;
use crate::search::{filter_and_rank, ParsedQuery};

#[allow(dead_code)]
pub struct SearchService;

#[allow(dead_code)]
impl SearchService {
    fn now_secs() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs()
    }

    pub fn filter_indexed(
        db_path: &Path,
        query_str: &str,
    ) -> Option<Vec<VNode>> {
        let parsed = ParsedQuery::parse(query_str);
        let now = Self::now_secs();
        if let Ok(res) = DbManager::query_disk_index(db_path, &parsed) {
            Some(filter_and_rank(res, &parsed, now))
        } else {
            None
        }
    }

    pub fn filter_local(items: Vec<VNode>, query_str: &str) -> Vec<VNode> {
        let parsed = ParsedQuery::parse(query_str);
        let now = Self::now_secs();
        filter_and_rank(items, &parsed, now)
    }
}
