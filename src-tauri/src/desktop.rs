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

/// True when `a` and `b` are the same directory entry under two spellings of
/// one name, so renaming `a` to `b` only changes its case. Symlinks are never
/// followed: a symlink to `b` and a hard link to `b` are different entries.
pub(crate) fn is_same_entry(a: &Path, b: &Path) -> bool {
    let (Some(a_name), Some(b_name)) = (a.file_name(), b.file_name()) else {
        return false;
    };
    if a_name.to_string_lossy().to_lowercase() != b_name.to_string_lossy().to_lowercase() {
        return false;
    }
    // Only the parent is canonicalized: it is a directory, so following links
    // there is harmless, and it makes `a` and `b` comparable.
    let parent = |p: &Path| {
        let dir = match p.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        std::fs::canonicalize(dir).ok()
    };
    match (parent(a), parent(b)) {
        (Some(x), Some(y)) if x == y => {}
        _ => return false,
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    // Windows: a case-insensitive name in the same folder is the same entry.
    // Names that differ only by case cannot be two files on that filesystem.
    #[cfg(not(unix))]
    {
        true
    }
}

/// `fs::rename` replaces an existing file on Unix, so a rename onto another
/// file's name would silently destroy it. A case-only rename of the same file
/// (`a.txt` -> `A.txt` on a case-insensitive disk) is still allowed.
pub fn rename_without_clobbering(from: &Path, to: &Path) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if std::fs::symlink_metadata(to).is_ok() && !is_same_entry(from, to) {
        return Err("a file with that name already exists".into());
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

    /// Whether the temp folder ignores case, probed with a real file.
    fn case_insensitive(dir: &Path) -> bool {
        std::fs::write(dir.join("ci_probe.txt"), b"x").unwrap();
        dir.join("CI_PROBE.TXT").exists()
    }

    #[test]
    fn a_case_only_rename_of_the_same_file_works() {
        let tmp = TempDir::new("rename_case");
        if !case_insensitive(tmp.path()) {
            eprintln!("skipped: temp dir is case-sensitive");
            return;
        }
        let a = tmp.file("a.txt", b"a");
        let upper = tmp.path().join("A.txt");
        rename_without_clobbering(&a, &upper).unwrap();
        assert_eq!(std::fs::read(&upper).unwrap(), b"a");
        assert!(names_of(tmp.path()).contains(&"A.txt".to_string()));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_renamed_onto_its_target_is_refused() {
        let tmp = TempDir::new("rename_symlink");
        let t = tmp.file("t.txt", b"precious");
        let l = tmp.path().join("l");
        std::os::unix::fs::symlink(&t, &l).unwrap();
        assert!(rename_without_clobbering(&l, &t).is_err());
        assert_eq!(std::fs::read(&t).unwrap(), b"precious");
        assert!(std::fs::symlink_metadata(&l)
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[cfg(unix)]
    #[test]
    fn a_hard_link_renamed_onto_its_target_is_refused() {
        let tmp = TempDir::new("rename_hardlink");
        let t = tmp.file("t.txt", b"precious");
        let h = tmp.path().join("h.txt");
        std::fs::hard_link(&t, &h).unwrap();
        assert!(rename_without_clobbering(&h, &t).is_err());
        assert_eq!(std::fs::read(&t).unwrap(), b"precious");
        assert!(h.exists());
    }

    fn names_of(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    }
}
