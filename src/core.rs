use async_trait::async_trait;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use tokio::io::{AsyncRead, AsyncWrite};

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
    #[error("File not found: {0}")]
    NotFound(PathBuf),
    #[error("Permission denied: {0}")]
    PermissionDenied(PathBuf),
    #[error("IO error: {0}")]
    Io(#[from] std::io::Error),
}

#[async_trait]
pub trait FileProvider: Send + Sync {
    fn provider_id(&self) -> &str;
    async fn metadata(&self, path: &Path) -> Result<VNode, VfsError>;
    async fn read_dir(&self, path: &Path) -> Result<Vec<VNode>, VfsError>;
    async fn create_dir(&self, path: &Path, recursive: bool) -> Result<(), VfsError>;
    async fn remove(&self, path: &Path, recursive: bool) -> Result<(), VfsError>;
    async fn rename(&self, from: &Path, to: &Path) -> Result<(), VfsError>;
    async fn open_read(&self, path: &Path) -> Result<Pin<Box<dyn AsyncRead + Send>>, VfsError>;
    async fn open_write(&self, path: &Path) -> Result<Pin<Box<dyn AsyncWrite + Send>>, VfsError>;
}

pub struct LocalFileProvider;

#[async_trait]
impl FileProvider for LocalFileProvider {
    fn provider_id(&self) -> &str {
        "local"
    }

    async fn metadata(&self, path: &Path) -> Result<VNode, VfsError> {
        let meta = tokio::fs::symlink_metadata(path).await?;
        let name = path.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        
        let modified_at = meta.modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let created_at = meta.created()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);

        let mime_type = if meta.is_dir() {
            "inode/directory".to_string()
        } else {
            // Simple extension inference
            match path.extension().and_then(|e| e.to_str()) {
                Some("rs") => "text/rust".to_string(),
                Some("toml") => "text/toml".to_string(),
                Some("txt") => "text/plain".to_string(),
                Some("md") => "text/markdown".to_string(),
                Some("png") => "image/png".to_string(),
                Some("jpg") | Some("jpeg") => "image/jpeg".to_string(),
                Some("json") => "application/json".to_string(),
                _ => "application/octet-stream".to_string(),
            }
        };

        Ok(VNode {
            name,
            path: path.to_path_buf(),
            size: meta.len(),
            is_dir: meta.is_dir(),
            is_symlink: meta.file_type().is_symlink(),
            modified_at,
            created_at,
            readonly: meta.permissions().readonly(),
            mime_type,
        })
    }

    async fn read_dir(&self, path: &Path) -> Result<Vec<VNode>, VfsError> {
        let mut entries = tokio::fs::read_dir(path).await?;
        let mut results = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            if let Ok(node) = self.metadata(&entry.path()).await {
                results.push(node);
            }
        }
        Ok(results)
    }

    async fn create_dir(&self, path: &Path, recursive: bool) -> Result<(), VfsError> {
        if recursive {
            tokio::fs::create_dir_all(path).await?;
        } else {
            tokio::fs::create_dir(path).await?;
        }
        Ok(())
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

    async fn rename(&self, from: &Path, to: &Path) -> Result<(), VfsError> {
        tokio::fs::rename(from, to).await?;
        Ok(())
    }

    async fn open_read(&self, path: &Path) -> Result<Pin<Box<dyn AsyncRead + Send>>, VfsError> {
        let file = tokio::fs::File::open(path).await?;
        Ok(Box::pin(file))
    }

    async fn open_write(&self, path: &Path) -> Result<Pin<Box<dyn AsyncWrite + Send>>, VfsError> {
        let file = tokio::fs::File::create(path).await?;
        Ok(Box::pin(file))
    }
}
