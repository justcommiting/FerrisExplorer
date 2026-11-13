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

/// Most matching lines shown in the details panel.
pub const CONTENT_MATCH_LIMIT: usize = 20;
/// Characters of context kept on each side of a match.
const CONTENT_CONTEXT_CHARS: usize = 40;
/// Characters of extracted text shown for a document.
const EXCERPT_CHARS: usize = 600;

/// One matching line: the text around the match, with the match split out so
/// the frontend can highlight it.
#[derive(Debug, serde::Serialize, PartialEq, Eq)]
pub struct Snippet {
    /// 1-based line number in the extracted text.
    pub line: usize,
    pub before: String,
    pub matched: String,
    pub after: String,
}

#[derive(Debug, serde::Serialize)]
pub struct ContentMatches {
    /// Lines that contain the needle, across the whole file.
    pub matching_lines: usize,
    /// The first `CONTENT_MATCH_LIMIT` of them, in file order.
    pub snippets: Vec<Snippet>,
    /// Start of the extracted text. Set for documents only.
    pub excerpt: Option<String>,
}

/// Where a `content:` search matched inside `path`.
pub fn content_matches(path: &Path, needle: &str) -> Result<ContentMatches, String> {
    let text = crate::extract::text_for_search(path, &|| false)?;
    let mut out = ContentMatches {
        matching_lines: 0,
        snippets: Vec::new(),
        excerpt: crate::extract::is_document(path).then(|| excerpt(&text)),
    };
    if needle.is_empty() {
        return Ok(out);
    }
    for (index, line) in text.lines().enumerate() {
        let Some((start, end)) = crate::extract::find_ci(line, needle) else {
            continue;
        };
        out.matching_lines += 1;
        if out.snippets.len() < CONTENT_MATCH_LIMIT {
            out.snippets.push(Snippet {
                line: index + 1,
                before: last_chars(&line[..start], CONTENT_CONTEXT_CHARS).to_string(),
                matched: line[start..end].to_string(),
                after: first_chars(&line[end..], CONTENT_CONTEXT_CHARS).to_string(),
            });
        }
    }
    Ok(out)
}

/// The first lines of the extracted text, cut back to a whole line where possible.
fn excerpt(text: &str) -> String {
    let head = first_chars(text, EXCERPT_CHARS);
    let shown = if head.len() < text.len() {
        head.rfind('\n').map_or(head, |i| &head[..i])
    } else {
        head
    };
    shown.trim_end().to_string()
}

/// The first `n` characters of `s`, cut on a character boundary.
fn first_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// The last `n` characters of `s`, cut on a character boundary.
fn last_chars(s: &str, n: usize) -> &str {
    if n == 0 {
        return "";
    }
    match s.char_indices().rev().nth(n - 1) {
        Some((i, _)) => &s[i..],
        None => s,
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

    #[test]
    fn content_matches_gives_a_context_window_around_each_match() {
        let tmp = TempDir::new("content_window");
        let line = format!("{}Needle{}", "a".repeat(100), "z".repeat(100));
        let path = tmp.file("notes.txt", format!("first\n{line}\n").as_bytes());
        let found = content_matches(&path, "needle").unwrap();
        assert_eq!(found.matching_lines, 1);
        assert_eq!(found.snippets.len(), 1);
        let snip = &found.snippets[0];
        assert_eq!(snip.line, 2);
        assert_eq!(snip.matched, "Needle");
        assert_eq!(snip.before, "a".repeat(40));
        assert_eq!(snip.after, "z".repeat(40));
        assert!(found.excerpt.is_none(), "plain text has no excerpt");
    }

    #[test]
    fn content_matches_context_respects_multibyte_characters() {
        let tmp = TempDir::new("content_utf8");
        let line = format!("{}café{}", "é".repeat(50), "ü".repeat(50));
        let path = tmp.file("u.txt", format!("{line}\n").as_bytes());
        let found = content_matches(&path, "CAFÉ").unwrap();
        let snip = &found.snippets[0];
        assert_eq!(snip.matched, "café");
        assert_eq!(snip.before.chars().count(), 40);
        assert_eq!(snip.after.chars().count(), 40);
    }

    #[test]
    fn content_matches_caps_snippets_but_counts_every_line() {
        let tmp = TempDir::new("content_cap");
        let body: String = (0..30).map(|i| format!("row {i} needle\n")).collect();
        let path = tmp.file("many.txt", body.as_bytes());
        let found = content_matches(&path, "needle").unwrap();
        assert_eq!(found.matching_lines, 30);
        assert_eq!(found.snippets.len(), CONTENT_MATCH_LIMIT);
        assert_eq!(found.snippets[0].line, 1);
    }

    #[test]
    fn content_matches_reads_a_docx_and_returns_an_excerpt() {
        let tmp = TempDir::new("content_docx_preview");
        let path = crate::extract::fixtures::docx(
            &tmp,
            "report.docx",
            "<w:p><w:r><w:t>Intro paragraph</w:t></w:r></w:p>\
             <w:p><w:r><w:t>The Budget grows in Q3</w:t></w:r></w:p>",
        );
        let found = content_matches(&path, "budget").unwrap();
        assert_eq!(found.matching_lines, 1);
        assert_eq!(found.snippets[0].line, 2);
        assert_eq!(found.snippets[0].matched, "Budget");
        let excerpt = found.excerpt.expect("documents carry an excerpt");
        assert!(excerpt.starts_with("Intro paragraph"), "{excerpt:?}");
    }

    #[test]
    fn content_matches_with_empty_needle_has_no_snippets() {
        let tmp = TempDir::new("content_empty");
        let path = tmp.file("e.txt", b"anything\n");
        let found = content_matches(&path, "").unwrap();
        assert_eq!(found.matching_lines, 0);
        assert!(found.snippets.is_empty());
    }
}
