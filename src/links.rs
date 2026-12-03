//! Resolving links and image paths in a document, relative to its folder.

use std::path::{Path, PathBuf};

/// What a clicked link points at.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// A web page, email address or other URL for the system to open.
    External(String),
    /// A heading in the current document (`#section`), as a slug.
    Anchor(String),
    /// A Markdown file to open in mscribe, with an optional heading slug.
    Markdown { path: PathBuf, anchor: Option<String> },
    /// Any other existing file, to open in its default app.
    File(PathBuf),
    /// A local path that doesn't exist.
    Missing(PathBuf),
}

/// Whether `s` starts with a URL scheme such as `https:` or `mailto:`.
fn has_scheme(s: &str) -> bool {
    let Some(colon) = s.find(':') else { return false };
    let scheme = &s[..colon];
    // A single letter is a Windows drive, not a scheme.
    scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Decode `%XX` escapes (e.g. `My%20Notes.md`). Invalid escapes are kept.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("zz"), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

/// A local path from a link: decoded, `file://` removed, relative paths
/// joined to `base` (the document's folder), `~` expanded.
fn local_path(raw: &str, base: Option<&Path>) -> Option<PathBuf> {
    let raw = raw.strip_prefix("file://").unwrap_or(raw);
    let decoded = percent_decode(raw);
    let path = if let Some(rest) = decoded.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else {
        PathBuf::from(&decoded)
    };
    if path.is_absolute() {
        Some(path)
    } else {
        Some(base?.join(path))
    }
}

/// Lexically tidy `a/./b/../c` to `a/c`, so messages show clean paths.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// GitHub-style heading slug: lower case, spaces to `-`, punctuation dropped.
pub fn slug(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            c if c.is_alphanumeric() || c == '-' || c == '_' => Some(c),
            _ => None,
        })
        .collect()
}

/// Work out what a link in a document at `base` (its folder) points at.
pub fn resolve(href: &str, base: Option<&Path>) -> LinkTarget {
    let href = href.trim();
    if let Some(anchor) = href.strip_prefix('#') {
        return LinkTarget::Anchor(percent_decode(anchor).to_lowercase());
    }
    if has_scheme(href) && !href.starts_with("file:") {
        return LinkTarget::External(href.to_owned());
    }
    let (path_part, anchor) = match href.split_once('#') {
        Some((p, a)) => (p, Some(percent_decode(a).to_lowercase())),
        None => (href, None),
    };
    // Drop a query string, which local files don't have.
    let path_part = path_part.split('?').next().unwrap_or(path_part);
    let Some(path) = local_path(path_part, base) else {
        return LinkTarget::Missing(PathBuf::from(path_part));
    };
    let path = normalize(&path);
    if !path.exists() {
        return LinkTarget::Missing(path);
    }
    if crate::library::is_markdown(&path) {
        LinkTarget::Markdown { path, anchor }
    } else {
        LinkTarget::File(path)
    }
}

/// Where an image in a document at `base` loads from: a local path, or the
/// URL unchanged for web and data images.
pub fn image_location(uri: &str, base: Option<&Path>) -> Result<PathBuf, String> {
    if has_scheme(uri) && !uri.starts_with("file:") {
        return Err(uri.to_owned());
    }
    match local_path(uri.split(['?', '#']).next().unwrap_or(uri), base) {
        Some(p) => Ok(normalize(&p)),
        None => Err(uri.to_owned()),
    }
}

/// The byte offset of the heading whose slug is `anchor`, if any.
/// Headings repeated in the document get `-1`, `-2` suffixes, as on GitHub.
pub fn find_heading(text: &str, anchor: &str) -> Option<usize> {
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    let mut offset = 0;
    let mut in_fence = false;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
        }
        if !in_fence && trimmed.starts_with('#') {
            let title = trimmed.trim_start_matches('#');
            if title.is_empty() || title.starts_with(' ') || title.starts_with('\t') {
                let title = title.trim().trim_end_matches('#').trim();
                let base = slug(title);
                let n = seen.entry(base.clone()).or_insert(0);
                let full = if *n == 0 { base.clone() } else { format!("{base}-{n}") };
                *n += 1;
                if full == anchor {
                    return Some(offset);
                }
            }
        }
        offset += line.len();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn tree() -> PathBuf {
        let root = std::env::temp_dir().join(format!("mscribe-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs/img")).unwrap();
        fs::write(root.join("docs/guide.md"), "# Guide").unwrap();
        fs::write(root.join("docs/My Notes.md"), "x").unwrap();
        fs::write(root.join("docs/spec.pdf"), "x").unwrap();
        fs::write(root.join("README.md"), "x").unwrap();
        root
    }

    #[test]
    fn external_links() {
        assert_eq!(resolve("https://example.com/a", None), LinkTarget::External("https://example.com/a".into()));
        assert_eq!(resolve("mailto:a@b.c", None), LinkTarget::External("mailto:a@b.c".into()));
    }

    #[test]
    fn anchors() {
        assert_eq!(resolve("#Open-Questions", None), LinkTarget::Anchor("open-questions".into()));
    }

    #[test]
    fn local_links() {
        let root = tree();
        let docs = root.join("docs");
        assert_eq!(resolve("guide.md", Some(&docs)), LinkTarget::Markdown { path: docs.join("guide.md"), anchor: None });
        assert_eq!(
            resolve("./guide.md#intro", Some(&docs)),
            LinkTarget::Markdown { path: docs.join("guide.md"), anchor: Some("intro".into()) }
        );
        assert_eq!(resolve("../README.md", Some(&docs)), LinkTarget::Markdown { path: root.join("README.md"), anchor: None });
        assert_eq!(resolve("My%20Notes.md", Some(&docs)), LinkTarget::Markdown { path: docs.join("My Notes.md"), anchor: None });
        assert_eq!(resolve("spec.pdf", Some(&docs)), LinkTarget::File(docs.join("spec.pdf")));
        assert_eq!(resolve("nope.md", Some(&docs)), LinkTarget::Missing(docs.join("nope.md")));
        let abs = format!("file://{}", docs.join("guide.md").display());
        assert_eq!(resolve(&abs, None), LinkTarget::Markdown { path: docs.join("guide.md"), anchor: None });
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn image_paths() {
        let base = Path::new("/notes/docs");
        assert_eq!(image_location("img/a.png", Some(base)), Ok(PathBuf::from("/notes/docs/img/a.png")));
        assert_eq!(image_location("../a%20b.png", Some(base)), Ok(PathBuf::from("/notes/a b.png")));
        assert_eq!(image_location("/abs/x.png", None), Ok(PathBuf::from("/abs/x.png")));
        assert!(image_location("https://example.com/x.png", Some(base)).is_err());
        assert!(image_location("data:image/png;base64,AAAA", Some(base)).is_err());
    }

    #[test]
    fn decoding() {
        assert_eq!(percent_decode("a%20b%2Fc"), "a b/c");
        assert_eq!(percent_decode("%C3%A9"), "é");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
    }

    #[test]
    fn slugs_and_headings() {
        assert_eq!(slug("Open questions"), "open-questions");
        assert_eq!(slug("What's new? (v2)"), "whats-new-v2");
        let doc = "# Title\n\nText\n\n## Setup\n\n```\n# not a heading\n```\n\n## Setup\n";
        assert_eq!(find_heading(doc, "title"), Some(0));
        assert_eq!(find_heading(doc, "setup"), Some(doc.find("## Setup").unwrap()));
        assert_eq!(find_heading(doc, "setup-1"), Some(doc.rfind("## Setup").unwrap()));
        assert_eq!(find_heading(doc, "not-a-heading"), None);
    }
}
