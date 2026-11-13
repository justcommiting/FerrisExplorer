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

const MAX_SHELL_HISTORY: usize = 20;

/// Commands run with Run Command on Selection, newest first.
pub struct ShellHistoryStore;

impl ShellHistoryStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_shell_history.json")
    }

    pub fn load() -> Vec<String> {
        std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|c| serde_json::from_str(&c).ok())
            .unwrap_or_default()
    }

    pub fn push(history: &mut Vec<String>, command: String) {
        remember(history, command, MAX_SHELL_HISTORY);
        if let Ok(json) = serde_json::to_string(history) {
            if let Err(e) = write_atomic(&Self::path(), json.as_bytes()) {
                eprintln!("Failed to save command history: {e}");
            }
        }
    }
}

/// Put `entry` first, dropping any older copy, and keep at most `max` entries.
/// Blank entries are ignored.
fn remember(history: &mut Vec<String>, entry: String, max: usize) {
    if entry.trim().is_empty() {
        return;
    }
    history.retain(|h| *h != entry);
    history.insert(0, entry);
    history.truncate(max);
}

/// Folders kept in the frecency store. The lowest-scoring ones are dropped first.
const FRECENCY_CAP: usize = 500;
/// A visit loses half its weight after this long without a repeat.
const FRECENCY_HALF_LIFE_SECS: f64 = 7.0 * 24.0 * 3600.0;
/// Entries that have decayed below this weight are dropped on the next visit.
const FRECENCY_FLOOR: f64 = 0.01;
/// Most folders the jump list returns.
const JUMP_LIMIT: usize = 50;

/// Seconds since the Unix epoch, for visit times.
pub fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn one() -> f64 {
    1.0
}

/// A folder the user has visited. `count` is decayed to the time of `last`.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FrecencyEntry {
    pub path: String,
    #[serde(default = "one")]
    pub count: f64,
    /// Unix seconds of the last visit.
    #[serde(default)]
    pub last: u64,
}

impl FrecencyEntry {
    /// Visit weight as of `now`: frequency multiplied by a half-life decay.
    pub fn score(&self, now: u64) -> f64 {
        let age = now.saturating_sub(self.last) as f64;
        self.count * 0.5f64.powf(age / FRECENCY_HALF_LIFE_SECS)
    }
}

/// Note a visit to `path` at `now`. Decays the list and keeps it under the cap.
pub fn record_visit(entries: &mut Vec<FrecencyEntry>, path: &str, now: u64) {
    match entries.iter_mut().find(|e| e.path == path) {
        Some(e) => {
            e.count = e.score(now) + 1.0;
            e.last = now;
        }
        None => entries.push(FrecencyEntry {
            path: path.to_string(),
            count: 1.0,
            last: now,
        }),
    }
    entries.retain(|e| e.score(now) >= FRECENCY_FLOOR);
    if entries.len() > FRECENCY_CAP {
        entries.sort_by(|a, b| {
            b.score(now)
                .total_cmp(&a.score(now))
                .then_with(|| a.path.cmp(&b.path))
        });
        entries.truncate(FRECENCY_CAP);
    }
}

/// Read the frecency file. A missing or unreadable file is empty, and a file
/// written before entries had counts or times is read as one visit each.
pub fn parse_frecency(raw: &str) -> Vec<FrecencyEntry> {
    if let Ok(v) = serde_json::from_str::<Vec<FrecencyEntry>>(raw) {
        return v;
    }
    if let Ok(paths) = serde_json::from_str::<Vec<String>>(raw) {
        return paths
            .into_iter()
            .map(|path| FrecencyEntry {
                path,
                count: 1.0,
                last: 0,
            })
            .collect();
    }
    Vec::new()
}

/// zoxide-style match: each fragment must appear in the path, in order, and
/// the last one must appear in the final path component. Case-insensitive.
pub fn frecency_matches(path: &str, fragments: &[String]) -> bool {
    let lower = path.to_lowercase();
    let base_start = lower.rfind(['/', '\\']).map_or(0, |i| i + 1);
    let mut pos = 0;
    for (i, frag) in fragments.iter().enumerate() {
        let from = if i + 1 == fragments.len() {
            pos.max(base_start)
        } else {
            pos
        };
        match lower.get(from..).and_then(|rest| rest.find(frag.as_str())) {
            Some(at) => pos = from + at + frag.len(),
            None => return false,
        }
    }
    true
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct JumpHit {
    pub path: String,
    pub score: f64,
}

/// Folders matching `query`, best first. An empty query lists everything.
pub fn rank_jumps(entries: &[FrecencyEntry], query: &str, now: u64) -> Vec<JumpHit> {
    let fragments: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut hits: Vec<JumpHit> = entries
        .iter()
        .filter(|e| frecency_matches(&e.path, &fragments))
        .map(|e| JumpHit {
            path: e.path.clone(),
            score: e.score(now),
        })
        .collect();
    hits.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| a.path.cmp(&b.path))
    });
    hits.truncate(JUMP_LIMIT);
    hits
}

pub struct FrecencyStore;

impl FrecencyStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_frecency.json")
    }

    pub fn load() -> Vec<FrecencyEntry> {
        std::fs::read_to_string(Self::path())
            .map(|raw| parse_frecency(&raw))
            .unwrap_or_default()
    }

    pub fn record(path: &str, now: u64) {
        let mut entries = Self::load();
        record_visit(&mut entries, path, now);
        if let Ok(json) = serde_json::to_string(&entries) {
            if let Err(e) = write_atomic(&Self::path(), json.as_bytes()) {
                eprintln!("Failed to save folder visits: {e}");
            }
        }
    }
}

/// Keyboard preferences. Missing or unreadable settings use the defaults.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct KeyPrefs {
    #[serde(default)]
    pub vim_mode: bool,
}

pub struct KeyPrefsStore;

impl KeyPrefsStore {
    fn path() -> PathBuf {
        sys::get_home_dir().join(".ferris_explorer_keys.json")
    }

    pub fn load() -> KeyPrefs {
        std::fs::read_to_string(Self::path())
            .map(|raw| serde_json::from_str(&raw).unwrap_or_default())
            .unwrap_or_default()
    }

    pub fn save(prefs: &KeyPrefs) {
        if let Ok(json) = serde_json::to_string_pretty(prefs) {
            if let Err(e) = write_atomic(&Self::path(), json.as_bytes()) {
                eprintln!("Failed to save key preferences: {e}");
            }
        }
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
    fn shell_history_is_newest_first_unique_and_capped() {
        let mut h = Vec::new();
        for i in 0..25 {
            remember(&mut h, format!("cmd {i}"), MAX_SHELL_HISTORY);
        }
        assert_eq!(h.len(), MAX_SHELL_HISTORY);
        assert_eq!(h[0], "cmd 24");
        assert_eq!(h[19], "cmd 5");

        // Running an old command again moves it to the front, without a duplicate.
        remember(&mut h, "cmd 10".into(), MAX_SHELL_HISTORY);
        assert_eq!(h[0], "cmd 10");
        assert_eq!(h.iter().filter(|c| *c == "cmd 10").count(), 1);
        assert_eq!(h.len(), MAX_SHELL_HISTORY);

        remember(&mut h, "   ".into(), MAX_SHELL_HISTORY);
        assert_eq!(h[0], "cmd 10", "blank entries are ignored");
    }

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

    const DAY: u64 = 24 * 3600;

    fn frags(q: &str) -> Vec<String> {
        q.split_whitespace().map(str::to_lowercase).collect()
    }

    #[test]
    fn frecency_records_a_visit_once_per_folder_and_counts_repeats() {
        let mut e = Vec::new();
        record_visit(&mut e, "/a", 1000);
        record_visit(&mut e, "/b", 1000);
        record_visit(&mut e, "/a", 1000);
        assert_eq!(e.len(), 2);
        let a = e.iter().find(|x| x.path == "/a").unwrap();
        assert!((a.count - 2.0).abs() < 1e-9);
        assert_eq!(a.last, 1000);
    }

    #[test]
    fn frecency_ranks_frequent_and_recent_folders_first() {
        let mut e = Vec::new();
        for _ in 0..5 {
            record_visit(&mut e, "/old-but-busy", 1000);
        }
        record_visit(&mut e, "/once-just-now", 1000 + 10 * DAY);
        // Five visits decayed over ten days (about 1.9) still beat one fresh visit (1.0).
        let hits = rank_jumps(&e, "", 1000 + 10 * DAY);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].path, "/old-but-busy");
        assert!(hits[0].score > hits[1].score);
        // With equal counts, the more recent visit ranks first.
        let even = vec![
            FrecencyEntry {
                path: "/older".into(),
                count: 2.0,
                last: 0,
            },
            FrecencyEntry {
                path: "/newer".into(),
                count: 2.0,
                last: DAY,
            },
        ];
        assert_eq!(rank_jumps(&even, "", DAY)[0].path, "/newer");
    }

    #[test]
    fn frecency_score_halves_each_half_life() {
        let e = FrecencyEntry {
            path: "/x".into(),
            count: 4.0,
            last: 0,
        };
        let half = FRECENCY_HALF_LIFE_SECS as u64;
        assert!((e.score(0) - 4.0).abs() < 1e-9);
        assert!((e.score(half) - 2.0).abs() < 1e-9);
        assert!((e.score(2 * half) - 1.0).abs() < 1e-9);
    }

    #[test]
    fn frecency_drops_entries_that_have_decayed_away() {
        let mut e = vec![FrecencyEntry {
            path: "/stale".into(),
            count: 1.0,
            last: 0,
        }];
        record_visit(&mut e, "/new", 400 * DAY);
        assert_eq!(
            e.iter().map(|x| x.path.as_str()).collect::<Vec<_>>(),
            vec!["/new"]
        );
    }

    #[test]
    fn frecency_is_capped_and_keeps_the_best_scores() {
        let mut e = Vec::new();
        for i in 0..FRECENCY_CAP + 20 {
            record_visit(&mut e, &format!("/d{i}"), 1000 + i as u64);
        }
        assert_eq!(e.len(), FRECENCY_CAP);
        // The newest visits outscore the oldest ones that were dropped.
        assert!(e
            .iter()
            .any(|x| x.path == format!("/d{}", FRECENCY_CAP + 19)));
        assert!(!e.iter().any(|x| x.path == "/d0"));
    }

    #[test]
    fn missing_or_garbage_frecency_file_is_empty() {
        assert!(parse_frecency("").is_empty());
        assert!(parse_frecency("{not json").is_empty());
    }

    #[test]
    fn old_frecency_file_of_bare_paths_loads_as_one_visit_each() {
        let e = parse_frecency(r#"["/a","/b"]"#);
        assert_eq!(e.len(), 2);
        assert_eq!(
            e[0],
            FrecencyEntry {
                path: "/a".into(),
                count: 1.0,
                last: 0
            }
        );
    }

    #[test]
    fn frecency_entry_missing_fields_takes_defaults() {
        let e = parse_frecency(r#"[{"path":"/a"}]"#);
        assert_eq!(
            e,
            vec![FrecencyEntry {
                path: "/a".into(),
                count: 1.0,
                last: 0
            }]
        );
    }

    #[test]
    fn jump_matches_fragments_in_order_with_last_in_the_folder_name() {
        let p = "/Users/x/projects/FerrisExplorer";
        assert!(frecency_matches(p, &frags("proj fer")));
        assert!(frecency_matches(p, &frags("users projects ferris")));
        assert!(frecency_matches(p, &frags("ferris")));
        assert!(!frecency_matches(p, &frags("fer proj")), "order matters");
        assert!(!frecency_matches(p, &frags("proj zz")));
        // The last fragment must be in the folder name, not a parent.
        assert!(!frecency_matches(p, &frags("proj")));
        assert!(!frecency_matches(p, &frags("users zz")));
        assert!(frecency_matches(p, &frags("")));
    }

    #[test]
    fn jump_query_is_case_insensitive_and_ignores_extra_spaces() {
        let p = "/Users/x/projects/FerrisExplorer";
        assert!(frecency_matches(p, &frags("  PROJ   FER ")));
    }

    #[test]
    fn rank_jumps_filters_then_orders_by_score() {
        let e = vec![
            FrecencyEntry {
                path: "/a/work/proj-one".into(),
                count: 1.0,
                last: 100,
            },
            FrecencyEntry {
                path: "/a/work/proj-two".into(),
                count: 3.0,
                last: 100,
            },
            FrecencyEntry {
                path: "/a/music".into(),
                count: 9.0,
                last: 100,
            },
        ];
        let hits = rank_jumps(&e, "proj", 100);
        let paths: Vec<&str> = hits.iter().map(|h| h.path.as_str()).collect();
        assert_eq!(paths, vec!["/a/work/proj-two", "/a/work/proj-one"]);
    }

    #[test]
    fn key_prefs_default_to_vim_off_when_missing_or_old() {
        assert!(!KeyPrefs::default().vim_mode);
        assert_eq!(
            serde_json::from_str::<KeyPrefs>("{}").unwrap(),
            KeyPrefs::default()
        );
        assert!(
            serde_json::from_str::<KeyPrefs>(r#"{"vim_mode":true}"#)
                .unwrap()
                .vim_mode
        );
    }
}
