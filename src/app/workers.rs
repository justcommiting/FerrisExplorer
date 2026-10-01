use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc, Mutex,
};

use crate::analyzer::{StorageAnalyzer, TreemapNode};
use crate::db::DbManager;
use crate::sys;
use crate::tab::TabId;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};

// ── Directory-size state ──────────────────────────────────────────────────

/// The state of an asynchronous directory-size calculation for a single
/// directory entry in the file list.
#[derive(Clone, Debug, PartialEq)]
pub enum DirectorySizeState {
    Calculating,
    Done(u64),
    Failed,
}

// ── Directory-size worker ─────────────────────────────────────────────────

/// Number of concurrent directory-size scans.
///
/// These scans only fill in one column of the file list, so the pool is
/// deliberately small: the work is IO-bound, and running many recursive walks
/// at once thrashes the disk without finishing any of them sooner.
const DIR_SIZE_WORKERS: usize = 4;

/// Total size of the files beneath `path`.
///
/// Returns an error if `path` itself cannot be read, so the UI can show that
/// the size is unknown rather than displaying a confident "0 B". A
/// *subdirectory* that cannot be read is skipped, which makes the total a
/// best-effort lower bound.
fn directory_size(path: &Path) -> Result<u64, String> {
    // Probe the root separately so an unreadable directory is distinguishable
    // from an empty one.
    std::fs::read_dir(path).map_err(|e| e.to_string())?;

    let mut total: u64 = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                // `DirEntry::metadata` does not follow symlinks, so a link
                // pointing at an ancestor cannot send this into a loop.
                stack.push(entry.path());
            } else {
                total = total.saturating_add(meta.len());
            }
        }
    }
    Ok(total)
}

/// A fixed pool of threads that compute directory sizes off the UI thread.
///
/// Requests used to get a dedicated `std::thread` each, so opening a folder
/// containing a thousand subdirectories spawned a thousand threads at once.
/// Requests are now queued and served by [`DIR_SIZE_WORKERS`] long-lived
/// threads.
pub struct DirSizeWorker {
    jobs: mpsc::Sender<PathBuf>,
    pub rx: mpsc::Receiver<(PathBuf, Result<u64, String>)>,
}

impl DirSizeWorker {
    pub fn new() -> Self {
        let (job_tx, job_rx) = mpsc::channel::<PathBuf>();
        let (result_tx, result_rx) = mpsc::channel();
        let job_rx = Arc::new(Mutex::new(job_rx));

        for _ in 0..DIR_SIZE_WORKERS {
            let jobs = Arc::clone(&job_rx);
            let results = result_tx.clone();
            std::thread::spawn(move || loop {
                // Scoped so the queue lock is released before the (slow) walk.
                let job = {
                    let Ok(queue) = jobs.lock() else {
                        return; // another worker panicked mid-walk
                    };
                    queue.recv()
                };
                let Ok(path) = job else {
                    return; // queue closed: the app is shutting down
                };
                let outcome = directory_size(&path);
                if results.send((path, outcome)).is_err() {
                    return; // nobody is listening any more
                }
            });
        }

        Self {
            jobs: job_tx,
            rx: result_rx,
        }
    }

    /// Queue a directory for sizing. Returns without blocking.
    pub fn spawn(&self, path: PathBuf) {
        let _ = self.jobs.send(path);
    }
}

impl Default for DirSizeWorker {
    fn default() -> Self {
        Self::new()
    }
}

// ── Index worker ──────────────────────────────────────────────────────────

pub struct IndexWorker {
    pub cancel: Option<Arc<AtomicBool>>,
    pub progress_rx: Option<mpsc::Receiver<usize>>,
    pub done_rx: Option<mpsc::Receiver<Result<usize, String>>>,
}

impl IndexWorker {
    pub fn start(db_path: &Path) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (p_tx, p_rx) = mpsc::channel();
        let (d_tx, d_rx) = mpsc::channel();

        let cancel_clone = cancel.clone();
        let db = db_path.to_path_buf();
        let roots = sys::get_drives();

        std::thread::spawn(move || {
            if db.exists() {
                if let Err(e) = crate::db::remove_index_files(&db) {
                    let _ = d_tx.send(Err(format!("Failed to remove old index: {e}")));
                    return;
                }
            }
            let res = DbManager::index_multiple_to_sqlite(&db, &roots, cancel_clone, p_tx)
                .map_err(|e| e.to_string());
            let _ = d_tx.send(res);
        });

        Self {
            cancel: Some(cancel),
            progress_rx: Some(p_rx),
            done_rx: Some(d_rx),
        }
    }

    pub fn cancel(&self) {
        if let Some(ref flag) = self.cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn poll_progress(&mut self) -> Option<usize> {
        self.progress_rx.as_ref().and_then(|rx| rx.try_recv().ok())
    }

    pub fn poll_done(&mut self) -> Option<Result<usize, String>> {
        if let Some(rx) = &self.done_rx {
            if let Ok(res) = rx.try_recv() {
                self.done_rx = None;
                self.progress_rx = None;
                self.cancel = None;
                return Some(res);
            }
        }
        None
    }
}

// ── Live index maintainer ─────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct IndexLiveStatus {
    pub message: String,
    pub syncing: bool,
}

/// Catch-up + recursive watch so a one-time index stays current.
pub struct IndexMaintainer {
    pub cancel: Option<Arc<AtomicBool>>,
    pub status_rx: Option<mpsc::Receiver<IndexLiveStatus>>,
}

impl IndexMaintainer {
    pub fn start_live(db_path: &Path) -> Self {
        let cancel = Arc::new(AtomicBool::new(false));
        let (status_tx, status_rx) = mpsc::channel();
        let db = db_path.to_path_buf();
        let cancel_thread = cancel.clone();
        std::thread::spawn(move || {
            run_index_maintainer(db, cancel_thread, status_tx);
        });
        Self {
            cancel: Some(cancel),
            status_rx: Some(status_rx),
        }
    }

    pub fn cancel(&self) {
        if let Some(ref flag) = self.cancel {
            flag.store(true, Ordering::Relaxed);
        }
    }

    pub fn poll_status(&mut self) -> Option<IndexLiveStatus> {
        self.status_rx.as_ref().and_then(|rx| {
            let mut last = None;
            while let Ok(ev) = rx.try_recv() {
                last = Some(ev);
            }
            last
        })
    }
}

impl Drop for IndexMaintainer {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn index_watch_roots() -> Vec<PathBuf> {
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        sys::get_drives()
    } else {
        let mut roots = vec![sys::get_home_dir()];
        for drive in sys::get_drives() {
            if drive != Path::new("/") {
                roots.push(drive);
            }
        }
        roots
    }
}

fn run_index_maintainer(
    db: PathBuf,
    cancel: Arc<AtomicBool>,
    status_tx: mpsc::Sender<IndexLiveStatus>,
) {
    let send = |message: String, syncing: bool| {
        let _ = status_tx.send(IndexLiveStatus { message, syncing });
    };

    if !db.exists() {
        send("Not indexed".into(), false);
        return;
    }

    send("Syncing index…".into(), true);
    let roots = index_watch_roots();
    let (p_tx, p_rx) = mpsc::channel();
    let cancel_sync = cancel.clone();
    let db_sync = db.clone();
    let roots_sync = roots.clone();
    let handle = std::thread::spawn(move || {
        DbManager::sync_roots(&db_sync, &roots_sync, &cancel_sync, &p_tx)
    });
    while !handle.is_finished() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        while let Ok(n) = p_rx.try_recv() {
            send(format!("Syncing index… {n} folders"), true);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let sync_result = handle.join();
    while let Ok(n) = p_rx.try_recv() {
        send(format!("Syncing index… {n} folders"), true);
    }
    if cancel.load(Ordering::Relaxed) {
        return;
    }
    match sync_result {
        Ok(Ok(_)) => {}
        Ok(Err(e)) if crate::db::is_corruption(e.as_ref()) => {
            eprintln!("index is damaged ({e}); moving it aside");
            if let Err(e) = crate::db::quarantine_index(&db) {
                eprintln!("could not quarantine damaged index: {e}");
            }
            send("Index damaged — use Rebuild Index".into(), false);
            return;
        }
        Ok(Err(e)) => {
            eprintln!("index sync failed: {e}");
            send("Index sync failed — results may be stale".into(), false);
            return;
        }
        Err(_) => {
            send("Index sync crashed — results may be stale".into(), false);
            return;
        }
    }

    send("Index ✓ live".into(), false);

    let (raw_tx, raw_rx) = mpsc::channel::<notify::Result<notify::Event>>();
    let mut watcher = match RecommendedWatcher::new(raw_tx, notify::Config::default()) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("index watcher unavailable: {e}");
            return;
        }
    };
    for root in &roots {
        if let Err(e) = watcher.watch(root, RecursiveMode::Recursive) {
            eprintln!("index watch {}: {e}", root.display());
        }
    }

    let mut pending: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut last = std::time::Instant::now();
    const DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(400);
    const PERIODIC: std::time::Duration = std::time::Duration::from_secs(300);
    let mut last_periodic = std::time::Instant::now();

    while !cancel.load(Ordering::Relaxed) {
        let timeout = if pending.is_empty() {
            std::time::Duration::from_millis(500)
        } else {
            DEBOUNCE.saturating_sub(last.elapsed())
        };
        match raw_rx.recv_timeout(timeout) {
            Ok(Ok(event)) => {
                for path in event.paths {
                    if crate::db::ignored_index_path(&path) {
                        continue;
                    }
                    pending.insert(path);
                    last = std::time::Instant::now();
                }
            }
            Ok(Err(_)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if !pending.is_empty() && last.elapsed() >= DEBOUNCE {
            let batch: Vec<PathBuf> = pending.drain().collect();
            let mut dirs: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
            for path in batch {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !path.exists() || path.is_dir() {
                    let _ = DbManager::apply_fs_change(&db, &path);
                } else if let Some(parent) = path.parent() {
                    dirs.insert(parent.to_path_buf());
                }
            }
            for dir in dirs {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let _ = DbManager::apply_fs_change(&db, &dir);
            }
        }

        if last_periodic.elapsed() >= PERIODIC {
            last_periodic = std::time::Instant::now();
            let cancel_flag = cancel.clone();
            let (tx, _rx) = mpsc::channel();
            let _ = DbManager::sync_roots(&db, &roots, &cancel_flag, &tx);
        }
    }

    drop(watcher);
}

// ── Space Hogger worker ───────────────────────────────────────────────────

/// The ranked list of largest directories produced by a space-hogger scan.
pub type SpaceHoggerResult = Result<Vec<(PathBuf, u64)>, String>;

pub struct SpaceHoggerWorker {
    pub rx: Option<mpsc::Receiver<SpaceHoggerResult>>,
}

impl SpaceHoggerWorker {
    pub fn start() -> Self {
        let (tx, rx) = mpsc::channel();

        std::thread::spawn(move || {
            let db = sys::get_home_dir().join(".ferris_explorer_index.db");
            if !db.exists() {
                let _ = tx.send(Err(
                    "No index found. Please build the index first.".to_string()
                ));
            } else {
                let res =
                    DbManager::query_space_hoggers_from_sqlite(&db).map_err(|e| e.to_string());
                let _ = tx.send(res);
            }
        });

        Self { rx: Some(rx) }
    }

    pub fn poll(&mut self) -> Option<SpaceHoggerResult> {
        if let Some(rx) = &self.rx {
            if let Ok(res) = rx.try_recv() {
                self.rx = None;
                return Some(res);
            }
        }
        None
    }
}

// ── Folder analyzer worker ────────────────────────────────────────────────

pub struct AnalyzerWorker {
    /// The tab that requested the scan, so the result goes back to it rather
    /// than to whichever tab happens to be active when the scan finishes.
    pub tab: TabId,
    /// The directory being scanned, so a result can be discarded if the tab
    /// has since been pointed somewhere else.
    pub target: PathBuf,
    pub rx: Option<mpsc::Receiver<TreemapNode>>,
}

impl AnalyzerWorker {
    pub fn start(tab: TabId, path: PathBuf, cancel: Arc<AtomicBool>) -> Self {
        let (tx, rx) = mpsc::channel();
        let target = path.clone();
        std::thread::spawn(move || {
            let res = StorageAnalyzer::scan_directory(&path, &cancel);
            let _ = tx.send(res);
        });
        Self {
            tab,
            target,
            rx: Some(rx),
        }
    }

    pub fn poll(&mut self) -> Option<TreemapNode> {
        if let Some(rx) = &self.rx {
            if let Ok(res) = rx.try_recv() {
                self.rx = None;
                return Some(res);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    /// Drain `count` results from the pool, failing rather than hanging.
    fn collect(worker: &DirSizeWorker, count: usize) -> HashMap<PathBuf, Result<u64, String>> {
        let mut out = HashMap::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while out.len() < count {
            assert!(
                Instant::now() < deadline,
                "timed out after {} results",
                out.len()
            );
            match worker.rx.recv_timeout(Duration::from_millis(250)) {
                Ok((path, res)) => {
                    out.insert(path, res);
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => panic!("pool disconnected"),
            }
        }
        out
    }

    #[test]
    fn directory_size_sums_nested_files() {
        let tmp = TempDir::new("dirsize");
        tmp.file("a.bin", &[0u8; 100]);
        tmp.file("sub/b.bin", &[0u8; 250]);
        tmp.file("sub/deep/c.bin", &[0u8; 400]);
        tmp.dir("empty");

        assert_eq!(directory_size(tmp.path()), Ok(750));
    }

    #[test]
    fn directory_size_of_an_empty_directory_is_zero() {
        let tmp = TempDir::new("dirsize_empty");
        assert_eq!(directory_size(tmp.path()), Ok(0));
    }

    #[test]
    fn directory_size_reports_an_unreadable_root_as_an_error() {
        // Regression: the previous implementation always reported Ok, so
        // DirectorySizeState::Failed was unreachable and an unreadable folder
        // displayed a confident "0 B".
        let tmp = TempDir::new("dirsize_missing");
        assert!(directory_size(&tmp.path().join("does_not_exist")).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn directory_size_skips_an_unreadable_subdirectory() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = TempDir::new("dirsize_perm");
        tmp.file("visible.bin", &[0u8; 64]);
        let locked = tmp.dir("locked");
        std::fs::write(locked.join("hidden.bin"), [0u8; 1000]).expect("write");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).expect("chmod");

        let total = directory_size(tmp.path());

        // Restore before asserting so cleanup always works.
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));

        // Best-effort lower bound: the unreadable subtree is skipped, not fatal.
        assert_eq!(total, Ok(64));
    }

    #[test]
    #[cfg(unix)]
    fn directory_size_does_not_follow_symlinks_into_a_loop() {
        let tmp = TempDir::new("dirsize_loop");
        tmp.file("a.bin", &[0u8; 4096]);
        let sub = tmp.dir("sub");
        // A link pointing back at an ancestor would make a follow-symlinks
        // walk recurse until it ran out of stack or wall clock.
        std::os::unix::fs::symlink(tmp.path(), sub.join("loop")).expect("symlink");

        // Reaching this assertion at all is most of the point: the walk
        // terminates. The link itself is counted as its own small entry (the
        // length of the target path, as `du` does), so the total is the real
        // file plus a little -- not the tree counted over and over.
        let total = directory_size(tmp.path()).expect("size");
        assert!(
            (4096..4096 + 1024).contains(&total),
            "expected roughly one 4 KiB file, got {total} -- the link was followed"
        );
    }

    #[test]
    fn pool_serves_far_more_requests_than_it_has_threads() {
        // The point of the pool: this used to be one OS thread per request.
        let tmp = TempDir::new("dirsize_pool");
        let mut expected = Vec::new();
        for i in 0..64 {
            let dir = tmp.dir(&format!("d{i}"));
            std::fs::write(dir.join("f.bin"), vec![0u8; i]).expect("write");
            expected.push((dir, i as u64));
        }

        let worker = DirSizeWorker::new();
        for (dir, _) in &expected {
            worker.spawn(dir.clone());
        }

        let results = collect(&worker, expected.len());
        for (dir, size) in expected {
            assert_eq!(results.get(&dir), Some(&Ok(size)), "for {}", dir.display());
        }
    }

    #[test]
    fn pool_reports_failures_without_dropping_later_work() {
        let tmp = TempDir::new("dirsize_mixed");
        let good = tmp.dir("good");
        std::fs::write(good.join("f.bin"), [0u8; 10]).expect("write");
        let missing = tmp.path().join("missing");

        let worker = DirSizeWorker::new();
        worker.spawn(missing.clone());
        worker.spawn(good.clone());

        let results = collect(&worker, 2);
        assert!(results[&missing].is_err());
        assert_eq!(results[&good], Ok(10));
    }
}
