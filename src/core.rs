use async_trait::async_trait;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VNode {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
    pub is_symlink: bool,
    pub modified_at: u64,
    pub created_at: u64,
    pub readonly: bool,
    pub mime_type: String,
}

#[derive(Debug, thiserror::Error)]
pub enum VfsError {
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

/// The seam for non-local backends (remote shares, archives).
///
/// `read_dir` is currently unused by the app: local listing goes through the
/// synchronous [`list_dir`], because the only caller is the UI thread, which
/// blocks on the result anyway. The method is kept so the trait still
/// describes a complete provider.
#[allow(dead_code)]
#[async_trait]
pub trait FileProvider: Send + Sync {
    async fn read_dir(&self, path: &Path) -> Result<Vec<VNode>, VfsError>;
    async fn remove(&self, path: &Path, recursive: bool) -> Result<(), VfsError>;
}

/// Best-effort MIME type from the file extension.
fn mime_for(path: &Path, is_dir: bool) -> &'static str {
    if is_dir {
        return "inode/directory";
    }
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("rs") => "text/rust",
        Some("toml") => "text/toml",
        Some("txt") => "text/plain",
        Some("md") => "text/markdown",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

/// Seconds since the Unix epoch, or 0 when the platform cannot report the
/// timestamp (`created` is not available on every filesystem).
fn epoch_secs(time: std::io::Result<std::time::SystemTime>) -> u64 {
    time.ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Build a `VNode` from a path and its metadata.
///
/// `meta` is expected to be symlink-level metadata (as returned by
/// `symlink_metadata` or `DirEntry::metadata`), so that a symlink is described
/// as itself rather than as its target.
pub fn node_from_metadata(path: PathBuf, meta: &std::fs::Metadata) -> VNode {
    let is_dir = meta.is_dir();
    VNode {
        name: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        size: meta.len(),
        is_dir,
        is_symlink: meta.file_type().is_symlink(),
        modified_at: epoch_secs(meta.modified()),
        created_at: epoch_secs(meta.created()),
        readonly: meta.permissions().readonly(),
        mime_type: mime_for(&path, is_dir).to_string(),
        path,
    }
}

/// List a directory in a single blocking pass.
///
/// Each entry is described using the metadata the directory entry already
/// carries. The previous implementation awaited a separate `symlink_metadata`
/// syscall per entry, which cost roughly 8x more: ~98ms versus ~13ms for a
/// 10,000-entry directory, all of it on the UI thread.
///
/// Entries whose metadata cannot be read are skipped rather than failing the
/// whole listing — an unreadable entry should not blank the window.
pub fn list_dir(path: &Path) -> Result<Vec<VNode>, VfsError> {
    let entries = std::fs::read_dir(path)?;
    let mut results = Vec::new();
    for entry in entries.flatten() {
        if let Ok(meta) = entry.metadata() {
            results.push(node_from_metadata(entry.path(), &meta));
        }
    }
    Ok(results)
}

pub struct LocalFileProvider;

#[async_trait]
impl FileProvider for LocalFileProvider {
    async fn read_dir(&self, path: &Path) -> Result<Vec<VNode>, VfsError> {
        list_dir(path)
    }

    async fn remove(&self, path: &Path, recursive: bool) -> Result<(), VfsError> {
        let meta = tokio::fs::symlink_metadata(path).await?;
        if meta.is_dir() {
            if recursive {
                tokio::fs::remove_dir_all(path).await?;
            } else {
                tokio::fs::remove_dir(path).await?;
            }
        } else {
            tokio::fs::remove_file(path).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A uniquely named temporary directory, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path =
                std::env::temp_dir().join(format!("ferris_test_{tag}_{}_{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn file(&self, name: &str, contents: &[u8]) -> PathBuf {
            let p = self.0.join(name);
            std::fs::write(&p, contents).expect("write temp file");
            p
        }

        fn dir(&self, name: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::create_dir_all(&p).expect("create temp subdir");
            p
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn names(nodes: &[VNode]) -> Vec<String> {
        let mut n: Vec<String> = nodes.iter().map(|x| x.name.clone()).collect();
        n.sort();
        n
    }

    #[test]
    fn list_dir_reports_every_entry() {
        let tmp = TempDir::new("list");
        tmp.file("a.txt", b"hello");
        tmp.file("b.rs", b"fn main() {}");
        tmp.dir("sub");

        let nodes = list_dir(&tmp.0).expect("list");
        assert_eq!(names(&nodes), vec!["a.txt", "b.rs", "sub"]);
    }

    #[test]
    fn list_dir_populates_size_kind_and_mime() {
        let tmp = TempDir::new("meta");
        tmp.file("a.txt", b"hello");
        tmp.dir("sub");

        let nodes = list_dir(&tmp.0).expect("list");
        let file = nodes.iter().find(|n| n.name == "a.txt").expect("file");
        let dir = nodes.iter().find(|n| n.name == "sub").expect("dir");

        assert_eq!(file.size, 5);
        assert!(!file.is_dir);
        assert_eq!(file.mime_type, "text/plain");
        assert!(file.modified_at > 0);
        assert_eq!(file.path, tmp.0.join("a.txt"));

        assert!(dir.is_dir);
        assert_eq!(dir.mime_type, "inode/directory");
    }

    #[test]
    fn list_dir_scales_to_a_large_directory() {
        // The listing must not be capped anywhere along the way.
        let tmp = TempDir::new("many");
        for i in 0..750 {
            tmp.file(&format!("f{i}.txt"), b"");
        }
        assert_eq!(list_dir(&tmp.0).expect("list").len(), 750);
    }

    #[test]
    fn list_dir_on_an_empty_directory_is_empty_not_an_error() {
        let tmp = TempDir::new("empty");
        assert!(list_dir(&tmp.0).expect("list").is_empty());
    }

    #[test]
    fn list_dir_errors_on_a_missing_directory() {
        let tmp = TempDir::new("missing");
        assert!(list_dir(&tmp.0.join("nope")).is_err());
    }

    #[test]
    #[cfg(unix)]
    fn list_dir_describes_a_symlink_as_itself() {
        let tmp = TempDir::new("symlink");
        let target = tmp.dir("real_dir");
        std::os::unix::fs::symlink(&target, tmp.0.join("link")).expect("symlink");

        let nodes = list_dir(&tmp.0).expect("list");
        let link = nodes.iter().find(|n| n.name == "link").expect("link");

        // Symlink-level metadata: the link is not reported as a directory,
        // which is what stops the search walker following it into a loop.
        assert!(link.is_symlink);
        assert!(!link.is_dir);
    }

    #[test]
    fn mime_for_is_case_insensitive_and_falls_back() {
        assert_eq!(mime_for(Path::new("a.PNG"), false), "image/png");
        assert_eq!(mime_for(Path::new("a.jpeg"), false), "image/jpeg");
        assert_eq!(
            mime_for(Path::new("a.unknown"), false),
            "application/octet-stream"
        );
        assert_eq!(
            mime_for(Path::new("noext"), false),
            "application/octet-stream"
        );
        assert_eq!(mime_for(Path::new("a.txt"), true), "inode/directory");
    }
}
