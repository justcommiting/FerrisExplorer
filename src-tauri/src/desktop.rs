//! Small filesystem and OS helpers that used to live on the egui app struct.

use std::path::{Path, PathBuf};

/// Expand a leading `~` to the home directory.
pub fn expand_user_path(raw: &str) -> PathBuf {
    let raw = raw.trim();
    if raw == "~" {
        return crate::sys::get_home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        return crate::sys::get_home_dir().join(rest);
    }
    PathBuf::from(raw)
}

/// Open a file with the OS default application.
pub fn launch_file(path: &Path) -> Result<(), String> {
    let result = match std::env::consts::OS {
        "macos" => std::process::Command::new("open").arg(path).spawn(),
        "windows" => std::process::Command::new("cmd")
            .args(["/C", "start", ""])
            .arg(path)
            .spawn(),
        _ => std::process::Command::new("xdg-open").arg(path).spawn(),
    };
    result
        .map(|_| ())
        .map_err(|e| format!("failed to open '{}': {e}", path.display()))
}

/// `fs::rename` replaces an existing file on Unix, so a rename onto another
/// file's name would silently destroy it. A case-only rename of the same file
/// (`a.txt` -> `A.txt` on a case-insensitive disk) is still allowed.
pub fn rename_without_clobbering(from: &Path, to: &Path) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if std::fs::symlink_metadata(to).is_ok() {
        let same = matches!(
            (std::fs::canonicalize(from), std::fs::canonicalize(to)),
            (Ok(a), Ok(b)) if a == b
        );
        if !same {
            return Err("a file with that name already exists".into());
        }
    }
    std::fs::rename(from, to).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn expand_user_path_handles_tilde() {
        let home = crate::sys::get_home_dir();
        assert_eq!(expand_user_path("~"), home);
        assert_eq!(expand_user_path("~/Documents"), home.join("Documents"));
        assert_eq!(expand_user_path("/tmp/x"), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn rename_refuses_to_replace_an_existing_file() {
        let tmp = TempDir::new("rename_clobber");
        let a = tmp.file("a.txt", b"a");
        let b = tmp.file("b.txt", b"precious");
        assert!(rename_without_clobbering(&a, &b).is_err());
        assert_eq!(std::fs::read(&b).unwrap(), b"precious");
        assert!(a.exists());
    }

    #[test]
    fn rename_to_a_free_name_works() {
        let tmp = TempDir::new("rename_ok");
        let a = tmp.file("a.txt", b"a");
        let c = tmp.path().join("c.txt");
        rename_without_clobbering(&a, &c).unwrap();
        assert!(!a.exists() && c.exists());
    }
}
