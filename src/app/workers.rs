use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use crate::analyzer::{StorageAnalyzer, TreemapNode};
use crate::db::DbManager;
use crate::sys;
use crate::tab::TabId;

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

pub struct DirSizeWorker {
    pub tx: mpsc::Sender<(PathBuf, Result<u64, String>)>,
    pub rx: mpsc::Receiver<(PathBuf, Result<u64, String>)>,
}

impl DirSizeWorker {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self { tx, rx }
    }

    pub fn spawn(&self, path: PathBuf) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let mut total: u64 = 0;
            let mut stack = vec![path.clone()];
            while let Some(dir) = stack.pop() {
                if let Ok(entries) = std::fs::read_dir(&dir) {
                    for entry in entries.flatten() {
                        if let Ok(meta) = entry.metadata() {
                            if meta.is_dir() {
                                stack.push(entry.path());
                            } else {
                                total += meta.len();
                            }
                        }
                    }
                }
            }
            let _ = tx.send((path, Ok(total)));
        });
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
                if let Err(e) = std::fs::remove_file(&db) {
                    eprintln!("Failed to remove old index: {e}");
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
    pub fn start(tab: TabId, path: PathBuf) -> Self {
        let (tx, rx) = mpsc::channel();
        let target = path.clone();
        std::thread::spawn(move || {
            let res = StorageAnalyzer::scan_directory_parallel(&path);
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
