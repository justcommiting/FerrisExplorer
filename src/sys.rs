use std::path::PathBuf;

pub fn get_platform_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "macOS"
    } else if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "linux") {
        "Linux"
    } else {
        "Unknown"
    }
}

pub fn get_home_dir() -> PathBuf {
    if cfg!(target_os = "windows") {
        std::env::var("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("C:\\"))
    } else {
        std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("/"))
    }
}

pub fn get_drives() -> Vec<PathBuf> {
    if cfg!(target_os = "windows") {
        let mut drives = Vec::new();
        for b in b'A'..=b'Z' {
            let path = format!("{}:\\", b as char);
            if std::path::Path::new(&path).exists() {
                drives.push(PathBuf::from(path));
            }
        }
        drives
    } else if cfg!(target_os = "macos") {
        let mut drives = vec![PathBuf::from("/")];
        if let Ok(entries) = std::fs::read_dir("/Volumes") {
            for entry in entries.flatten() {
                drives.push(entry.path());
            }
        }
        drives
    } else {
        // Assume Linux or other Unix
        let mut drives = vec![PathBuf::from("/")];
        
        // Scan common mount point directories
        let mnt_dirs = ["/mnt", "/media"];
        for dir in mnt_dirs {
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        drives.push(path);
                    }
                }
            }
        }
        
        // Also could include /run/media/$USER if we wanted to be exhaustive, but this covers most standard cases
        if let Ok(user) = std::env::var("USER") {
            let run_media = format!("/run/media/{}", user);
            if let Ok(entries) = std::fs::read_dir(&run_media) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.is_dir() {
                        drives.push(path);
                    }
                }
            }
        }

        drives
    }
}

pub fn reveal_in_finder(path: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer")
            .arg("/select,")
            .arg(path)
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        let parent = path.parent().unwrap_or(path);
        std::process::Command::new("xdg-open")
            .arg(parent)
            .spawn()?;
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = path;
    }
    Ok(())
}
