//! Asynchronous file operations: copy, move, delete, duplicate, compress.
//! All work runs off the UI thread; progress is pushed over an mpsc channel.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub enum OpKind {
    Copy,
    Move,
    Delete,
    Duplicate,
    Compress,
}

#[derive(Clone, Debug)]
pub struct OpProgress {
    pub id: u64,
    #[allow(dead_code)]
    pub kind: OpKind,
    pub message: String,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub error: Option<String>,
    pub done: bool,
    pub bytes_per_sec: u64,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Ordering::Relaxed)
}

/// Reject names that would escape the destination directory.
pub fn safe_child(dir: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("empty name".into());
    }
    if name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("name must not contain a path separator".into());
    }
    if name == "." || name == ".." {
        return Err("invalid name".into());
    }
    Ok(dir.join(name))
}

/// Unique sibling path: `name copy.ext`, then `name copy 2.ext`, …
pub fn unique_sibling(path: &Path) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let candidate = parent.join(format!("{stem} copy{ext}"));
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..10_000 {
        let candidate = parent.join(format!("{stem} copy {n}{ext}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem} copy {ext}"))
}

pub fn copy_recursive(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    on_file: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    if dst.starts_with(src) && dst != src {
        return Err("cannot copy a directory into itself".into());
    }
    let meta = std::fs::symlink_metadata(src).map_err(|e| e.to_string())?;
    if meta.file_type().is_symlink() {
        copy_symlink(src, dst)?;
        on_file(meta.len());
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dst).map_err(|e| e.to_string())?;
        for entry in std::fs::read_dir(src).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let name = entry.file_name();
            copy_recursive(&entry.path(), &dst.join(name), cancel, on_file)?;
        }
        Ok(())
    } else {
        copy_file(src, dst, cancel, on_file)
    }
}

fn copy_symlink(src: &Path, dst: &Path) -> Result<(), String> {
    let target = std::fs::read_link(src).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&target, dst).map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        let _ = target;
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = target;
        std::fs::copy(src, dst)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

fn copy_file(
    src: &Path,
    dst: &Path,
    cancel: &AtomicBool,
    on_file: &mut dyn FnMut(u64),
) -> Result<(), String> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let mut inf = std::fs::File::open(src).map_err(|e| e.to_string())?;
    let mut out = std::fs::File::create(dst).map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(dst);
            return Err("cancelled".into());
        }
        let n = inf.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        on_file(n as u64);
    }
    Ok(())
}

pub fn move_path(src: &Path, dst: &Path, cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("cancelled".into());
    }
    match std::fs::rename(src, dst) {
        Ok(()) => Ok(()),
        Err(_) => {
            // Cross-device: copy then delete.
            let mut sink = |_n| {};
            copy_recursive(src, dst, cancel, &mut sink)?;
            delete_path(src)
        }
    }
}

pub fn delete_path(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if meta.is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    } else {
        std::fs::remove_file(path).map_err(|e| e.to_string())
    }
}

pub fn compress(src: &Path, dest_zip: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let status = std::process::Command::new("ditto")
            .args(["-c", "-k", "--keepParent"])
            .arg(src)
            .arg(dest_zip)
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("ditto failed".into())
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let status = std::process::Command::new("zip")
            .args(["-r", "-q"])
            .arg(dest_zip)
            .arg(src.file_name().unwrap_or_default())
            .current_dir(src.parent().unwrap_or_else(|| Path::new(".")))
            .status()
            .map_err(|e| e.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err("zip failed".into())
        }
    }
}

pub fn spawn_copy(
    id: u64,
    sources: Vec<PathBuf>,
    dest_dir: PathBuf,
    cut: bool,
    cancel: Arc<AtomicBool>,
    tx: Sender<OpProgress>,
) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let kind = if cut { OpKind::Move } else { OpKind::Copy };
        let mut bytes_done = 0u64;
        let files_total = sources.len() as u64;
        let mut files_done = 0u64;
        let bytes_total = estimate_total(&sources);

        let send = |bytes_done: u64, files_done: u64, error: Option<String>, done: bool| {
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            let _ = tx.send(OpProgress {
                id,
                kind,
                message: if done {
                    if error.is_some() {
                        "Failed".into()
                    } else if cut {
                        "Moved".into()
                    } else {
                        "Copied".into()
                    }
                } else if cut {
                    "Moving...".into()
                } else {
                    "Copying...".into()
                },
                bytes_done,
                bytes_total,
                files_done,
                files_total,
                error,
                done,
                bytes_per_sec: (bytes_done as f64 / elapsed) as u64,
            });
        };

        send(0, 0, None, false);
        let mut first_err = None;
        for src in &sources {
            if cancel.load(Ordering::Relaxed) {
                first_err = Some("cancelled".into());
                break;
            }
            let name = src.file_name().unwrap_or_default();
            let dst = dest_dir.join(name);
            if dst == *src {
                files_done += 1;
                continue;
            }
            let dest = if dst.exists() {
                unique_sibling(&dst)
            } else {
                dst
            };
            let result = if cut {
                move_path(src, &dest, &cancel)
            } else {
                copy_recursive(src, &dest, &cancel, &mut |n| {
                    bytes_done = bytes_done.saturating_add(n);
                    send(bytes_done, files_done, None, false);
                })
            };
            if let Err(e) = result {
                first_err = Some(format!("{}: {e}", src.display()));
                break;
            }
            files_done += 1;
            send(bytes_done, files_done, None, false);
        }
        send(bytes_done, files_done, first_err, true);
    });
}

fn estimate_total(sources: &[PathBuf]) -> u64 {
    let mut total = 0u64;
    for src in sources {
        total = total.saturating_add(quick_size(src));
    }
    total
}

fn quick_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return 0;
    };
    if meta.is_dir() {
        0
    } else {
        meta.len()
    }
}

pub fn open_terminal(dir: &Path) {
    let result = {
        #[cfg(target_os = "macos")]
        {
            std::process::Command::new("open")
                .args(["-a", "Terminal"])
                .arg(dir)
                .spawn()
        }
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new("wt")
                .args(["-d"])
                .arg(dir)
                .spawn()
                .or_else(|_| {
                    std::process::Command::new("cmd")
                        .args(["/K", "cd", "/d"])
                        .arg(dir)
                        .spawn()
                })
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            std::process::Command::new("x-terminal-emulator")
                .arg("--working-directory")
                .arg(dir)
                .spawn()
                .or_else(|_| {
                    std::process::Command::new("gnome-terminal")
                        .arg(format!("--working-directory={}", dir.display()))
                        .spawn()
                })
                .or_else(|_| {
                    std::process::Command::new("xterm")
                        .arg("-e")
                        .arg(format!("cd '{}' && exec $SHELL", dir.display()))
                        .spawn()
                })
        }
    };
    if let Err(e) = result {
        eprintln!("Failed to open terminal: {e}");
    }
}

pub fn open_in_editor(path: &Path) {
    if let Ok(editor) = std::env::var("EDITOR") {
        if !editor.is_empty()
            && std::process::Command::new(&editor)
                .arg(path)
                .spawn()
                .is_ok()
        {
            return;
        }
    }
    if let Ok(visual) = std::env::var("VISUAL") {
        if !visual.is_empty()
            && std::process::Command::new(&visual)
                .arg(path)
                .spawn()
                .is_ok()
        {
            return;
        }
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .args(["-t"])
            .arg(path)
            .spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("notepad").arg(path).spawn();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn safe_child_rejects_traversal() {
        let dir = Path::new("/tmp/dest");
        assert!(safe_child(dir, "../etc/passwd").is_err());
        assert!(safe_child(dir, "a/b").is_err());
        assert!(safe_child(dir, "..").is_err());
        assert!(safe_child(dir, "").is_err());
        assert_eq!(safe_child(dir, "ok.txt").unwrap(), dir.join("ok.txt"));
    }

    #[test]
    fn unique_sibling_adds_copy_suffix() {
        let tmp = TempDir::new("ops_unique");
        let src = tmp.file("notes.txt", b"hi");
        let first = unique_sibling(&src);
        assert_eq!(first.file_name().unwrap(), "notes copy.txt");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_sibling(&src);
        assert_eq!(second.file_name().unwrap(), "notes copy 2.txt");
    }

    #[test]
    fn copy_recursive_copies_nested_tree() {
        let tmp = TempDir::new("ops_copy");
        tmp.file("src/a.txt", b"hello");
        tmp.file("src/sub/b.txt", b"world");
        let dest = tmp.path().join("dest");
        let cancel = AtomicBool::new(false);
        let mut bytes = 0u64;
        copy_recursive(&tmp.path().join("src"), &dest, &cancel, &mut |n| bytes += n).unwrap();
        assert_eq!(
            std::fs::read_to_string(dest.join("a.txt")).unwrap(),
            "hello"
        );
        assert_eq!(
            std::fs::read_to_string(dest.join("sub/b.txt")).unwrap(),
            "world"
        );
        assert_eq!(bytes, 10);
    }

    #[test]
    fn copy_into_self_is_rejected() {
        let tmp = TempDir::new("ops_self");
        tmp.file("src/a.txt", b"x");
        let src = tmp.path().join("src");
        let dest = src.join("nested");
        let cancel = AtomicBool::new(false);
        let mut sink = |_| {};
        assert!(copy_recursive(&src, &dest, &cancel, &mut sink).is_err());
    }

    #[test]
    fn cancel_stops_copy() {
        let tmp = TempDir::new("ops_cancel");
        tmp.file("src/a.txt", b"hello");
        let cancel = AtomicBool::new(true);
        let mut sink = |_| {};
        assert_eq!(
            copy_recursive(
                &tmp.path().join("src"),
                &tmp.path().join("dest"),
                &cancel,
                &mut sink
            ),
            Err("cancelled".into())
        );
    }

    #[test]
    fn move_path_renames_when_possible() {
        let tmp = TempDir::new("ops_move");
        let src = tmp.file("a.txt", b"data");
        let dst = tmp.path().join("b.txt");
        move_path(&src, &dst, &AtomicBool::new(false)).unwrap();
        assert!(!src.exists());
        assert_eq!(std::fs::read(&dst).unwrap(), b"data");
    }
}
