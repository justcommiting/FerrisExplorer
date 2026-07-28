use rayon::prelude::*;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(serde::Serialize, Clone, Debug)]
pub struct TreemapNode {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub is_dir: bool,
    pub children: Option<Vec<TreemapNode>>,
}

pub struct StorageAnalyzer;

impl StorageAnalyzer {
    pub fn scan_directory_parallel(path: &Path) -> TreemapNode {
        let metadata = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(_) => {
                return TreemapNode {
                    name: path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned(),
                    path: path.to_path_buf(),
                    size: 0,
                    is_dir: path.is_dir(),
                    children: None,
                }
            }
        };

        if metadata.is_dir() {
            let read_dir = fs::read_dir(path);
            let mut children: Vec<TreemapNode> = Vec::new();

            if let Ok(entries) = read_dir {
                children = entries
                    .par_bridge()
                    .filter_map(|entry| entry.ok())
                    .map(|entry| Self::scan_directory_parallel(&entry.path()))
                    .collect();
            }

            let total_size: u64 = children.iter().map(|c| c.size).sum();

            TreemapNode {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                path: path.to_path_buf(),
                size: total_size,
                is_dir: true,
                children: Some(children),
            }
        } else {
            TreemapNode {
                name: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                path: path.to_path_buf(),
                size: metadata.len(),
                is_dir: false,
                children: None,
            }
        }
    }
}
