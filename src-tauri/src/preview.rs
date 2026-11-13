//! File previews for the details panel.
//!
//! Text is read line by line with hard caps so a multi-gigabyte log cannot
//! stall the backend. Images are handed to the webview as a data URL and
//! decoded there, so the backend no longer needs an image codec.

use std::path::Path;

use base64::Engine;

pub(crate) const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;
const MAX_PREVIEW_LINES: usize = 30;
const MAX_PREVIEW_TEXT_BYTES: usize = 64 * 1024;

const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "rs", "py", "js", "ts", "tsx", "jsx", "toml", "json", "md", "css", "html", "xml",
    "yaml", "yml", "sh", "bat", "ps1", "ini", "cfg", "log", "csv", "c", "h", "cpp", "go", "java",
];

#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Preview {
    None,
    Text { lines: Vec<String>, truncated: bool },
    Image { data_url: String },
}

fn image_mime(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}

fn extension_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_lowercase())
        .unwrap_or_default()
}

fn image_preview(mime: &str, bytes: &[u8]) -> Preview {
    Preview::Image {
        data_url: format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ),
    }
}

pub fn decode_preview(path: &Path) -> Preview {
    let ext = extension_of(path);

    if let Some(mime) = image_mime(&ext) {
        let too_big = std::fs::metadata(path)
            .map(|m| m.len() > MAX_PREVIEW_BYTES)
            .unwrap_or(true);
        if too_big {
            return Preview::None;
        }
        return match std::fs::read(path) {
            Ok(bytes) => image_preview(mime, &bytes),
            Err(_) => Preview::None,
        };
    }

    if !TEXT_EXTENSIONS.contains(&ext.as_str()) {
        return Preview::None;
    }

    let Ok(file) = std::fs::File::open(path) else {
        return Preview::None;
    };
    text_preview(std::io::BufReader::new(file))
}

/// The preview of an entry read out of an archive. `bytes` holds at most the
/// first `MAX_PREVIEW_BYTES` of the entry, whose full size is `size`.
pub fn decode_entry_preview(name: &Path, size: u64, bytes: &[u8]) -> Preview {
    let ext = extension_of(name);
    if let Some(mime) = image_mime(&ext) {
        if size > MAX_PREVIEW_BYTES {
            return Preview::None;
        }
        return image_preview(mime, bytes);
    }
    if !TEXT_EXTENSIONS.contains(&ext.as_str()) {
        return Preview::None;
    }
    text_preview(bytes)
}

fn text_preview(reader: impl std::io::BufRead) -> Preview {
    let mut lines = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    for line in std::io::BufRead::lines(reader) {
        let Ok(line) = line else {
            break;
        };
        bytes = bytes.saturating_add(line.len() + 1);
        if lines.len() >= MAX_PREVIEW_LINES || bytes > MAX_PREVIEW_TEXT_BYTES {
            truncated = true;
            break;
        }
        lines.push(line);
    }
    if lines.is_empty() {
        Preview::None
    } else {
        Preview::Text { lines, truncated }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    #[test]
    fn decode_preview_caps_text_at_thirty_lines() {
        let tmp = TempDir::new("preview_lines");
        let mut body = String::new();
        for i in 0..80 {
            body.push_str(&format!("line {i}\n"));
        }
        let path = tmp.file("big.log", body.as_bytes());
        match decode_preview(&path) {
            Preview::Text { lines, truncated } => {
                assert_eq!(lines.len(), 30);
                assert!(truncated);
                assert_eq!(lines[0], "line 0");
            }
            other => panic!("expected text preview, got {other:?}"),
        }
    }

    #[test]
    fn decode_preview_caps_text_by_bytes() {
        let tmp = TempDir::new("preview_bytes");
        let line = "x".repeat(8000);
        let mut body = String::new();
        for _ in 0..20 {
            body.push_str(&line);
            body.push('\n');
        }
        let path = tmp.file("wide.log", body.as_bytes());
        match decode_preview(&path) {
            Preview::Text { lines, truncated } => {
                assert!(truncated);
                assert!(lines.len() < 20);
            }
            other => panic!("expected text preview, got {other:?}"),
        }
    }

    #[test]
    fn images_become_data_urls() {
        let tmp = TempDir::new("preview_img");
        let path = tmp.file("a.png", b"\x89PNG fake");
        match decode_preview(&path) {
            Preview::Image { data_url } => assert!(data_url.starts_with("data:image/png;base64,")),
            other => panic!("expected image preview, got {other:?}"),
        }
    }

    #[test]
    fn unknown_binary_has_no_preview() {
        let tmp = TempDir::new("preview_bin");
        let path = tmp.file("a.exe", b"MZ");
        assert!(matches!(decode_preview(&path), Preview::None));
    }
}
