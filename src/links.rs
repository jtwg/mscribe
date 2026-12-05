//! Resolving links and image paths in a document, and deciding which are
//! safe to follow.
//!
//! Markdown files are often untrusted (cloned repos, downloads, email), and
//! link text can say anything, so following a link must never run code
//! without the user seeing exactly what it is. The rules:
//!
//! - Markdown links open in mscribe.
//! - A short list of harmless file types opens in its default app.
//! - A fixed list of ordinary document types asks first.
//! - Everything else (apps, scripts, installers, folders, executables and
//!   any type mscribe doesn't recognise) is only ever shown in Finder.
//! - Any URL other than http, https and mailto asks first.
//! - A file is judged by both its own name and, through any symlinks, the
//!   real file it leads to, and the riskier of the two wins.
//! - Dialogs and tooltips show the real target, with invisible
//!   direction-changing and control characters made visible.

use std::path::{Path, PathBuf};

/// What a clicked link points at.
#[derive(Debug, PartialEq, Eq)]
pub enum LinkTarget {
    /// An `http`, `https` or `mailto` URL: safe to open in the browser or mail app.
    Web(String),
    /// Any other URL scheme (`smb:`, `vnc:`, an app's own scheme…): ask first.
    OtherUrl { url: String, scheme: String },
    /// A heading in the current document (`#section`), as a slug.
    Anchor(String),
    /// A Markdown file to open in mscribe, with an optional heading slug.
    Markdown { path: PathBuf, anchor: Option<String> },
    /// Another text file (JSON, a script, LICENSE…), opened in mscribe as
    /// text: it can be read but never runs.
    Text(PathBuf),
    /// Another existing file: the path as linked, the real file it leads to
    /// (after symlinks), and how risky opening it is.
    File { path: PathBuf, resolved: PathBuf, risk: FileRisk },
    /// A local path that doesn't exist.
    Missing(PathBuf),
}

/// How risky it is to hand a file to macOS to open, from least to most.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileRisk {
    /// Images, PDFs, plain text: open without asking.
    Safe,
    /// A known kind of document (Office, iWork, RTF, HTML…): ask first.
    Ask,
    /// A type mscribe doesn't recognise: only show it in Finder.
    Unknown,
    /// Could run code, install something or change settings (an app,
    /// script, installer, folder, executable…): only show it in Finder.
    Dangerous,
}

/// File types that open in a viewer and can't run anything.
const SAFE_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "tif", "tiff", "bmp", "pdf", "txt", "text", "log"];

/// Ordinary documents that are fine to open once the user has seen the
/// path. SVG and HTML can run scripts in a browser, and spreadsheets can run
/// formulas, so they ask rather than opening straight away.
const ASK_EXTENSIONS: &[&str] = &[
    "svg", "html", "htm", "xhtml", "csv", "tsv", "doc", "docx", "dot", "dotx", "rtf", "rtfd", "odt", "ods", "odp",
    "xls", "xlsx", "ppt", "pptx", "key", "pages", "numbers", "epub", "xml", "json", "yaml", "yml", "toml", "ini",
    "mp3", "m4a", "aac", "wav", "aiff", "flac", "mp4", "m4v", "mov",
];

/// File types that can run code, install software, change settings or
/// open something else when opened.
const DANGEROUS_EXTENSIONS: &[&str] = &[
    // Apps, bundles and plug-ins.
    "app",
    "appex",
    "bundle",
    "framework",
    "plugin",
    "prefpane",
    "kext",
    "xpc",
    "saver",
    "qlgenerator",
    "mdimporter",
    "wdgt",
    "service",
    "action",
    "definition",
    "dylib",
    "so",
    // Scripts and shell launchers.
    "command",
    "tool",
    "sh",
    "bash",
    "zsh",
    "csh",
    "ksh",
    "fish",
    "py",
    "rb",
    "pl",
    "php",
    "js",
    "jse",
    "vbs",
    "ps1",
    "bat",
    "cmd",
    "exe",
    "msi",
    "jar",
    "scpt",
    "scptd",
    "applescript",
    "osascript",
    // Terminal profiles can run a command; workflows and shortcuts run actions.
    "terminal",
    "workflow",
    "shortcut",
    // Installers, disk images and configuration profiles.
    "pkg",
    "mpkg",
    "dmg",
    "iso",
    "mobileconfig",
    "configprofile",
    // Files that redirect to another location or URL, including Finder's
    // server and mail location files.
    "fileloc",
    "webloc",
    "inetloc",
    "afploc",
    "ftploc",
    "mailloc",
    "newsloc",
    "atloc",
    "url",
    "desktop",
    "lnk",
    // Plug-in and extension installers.
    "alfredworkflow",
    "alfredtheme",
    "safariextz",
    "popclipext",
    "sketchplugin",
];

fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// The risk of a file name on its own, by its extension.
fn name_risk(path: &Path) -> FileRisk {
    let ext = extension(path);
    let ext = ext.as_str();
    if DANGEROUS_EXTENSIONS.contains(&ext) {
        FileRisk::Dangerous
    } else if SAFE_EXTENSIONS.contains(&ext) {
        FileRisk::Safe
    } else if ASK_EXTENSIONS.contains(&ext) {
        FileRisk::Ask
    } else {
        FileRisk::Unknown
    }
}

/// How risky opening this existing file would be, and the real file it
/// leads to. macOS opens a symlink according to its *target's* type, so a
/// harmless-looking `guide.pdf` linking to a Terminal profile is judged as
/// the Terminal profile: the riskier of the link's name and the real file's
/// name and kind wins.
pub fn file_risk(path: &Path) -> (FileRisk, PathBuf) {
    let Ok(resolved) = std::fs::canonicalize(path) else { return (FileRisk::Dangerous, path.to_path_buf()) };
    let Ok(meta) = std::fs::metadata(&resolved) else { return (FileRisk::Dangerous, resolved) };
    // Folders include app bundles, workflows and other packages.
    if meta.is_dir() {
        return (FileRisk::Dangerous, resolved);
    }
    // An executable file runs in Terminal when opened, whatever its name.
    {
        use std::os::unix::fs::PermissionsExt as _;
        if meta.permissions().mode() & 0o111 != 0 {
            return (FileRisk::Dangerous, resolved);
        }
    }
    // A Finder alias is an ordinary file, so symlink resolution doesn't see
    // through it, but macOS opens the original it points to. Never open one.
    if is_finder_alias(&resolved) {
        return (FileRisk::Dangerous, resolved);
    }
    let risk = name_risk(path).max(name_risk(&resolved));
    (risk, resolved)
}

/// Whether a file is a Finder alias: the `kIsAlias` flag (0x8000) in the
/// Finder flags, bytes 8-9 (big-endian) of its `com.apple.FinderInfo`
/// extended attribute.
fn is_finder_alias(path: &Path) -> bool {
    const IS_ALIAS: u16 = 0x8000;
    match xattr::get(path, "com.apple.FinderInfo") {
        Ok(Some(info)) if info.len() >= 10 => u16::from_be_bytes([info[8], info[9]]) & IS_ALIAS != 0,
        _ => false,
    }
}

/// The URL scheme of `s` (`https`, `mailto`…), lower-cased, if it has one.
fn scheme(s: &str) -> Option<String> {
    let colon = s.find(':')?;
    let scheme = &s[..colon];
    // A single letter is a Windows drive, not a scheme.
    let valid = scheme.len() > 1
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| scheme.to_ascii_lowercase())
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

/// The path in a `file:` URL (`file:///a/b`, `file://localhost/a/b`, any
/// letter case), or `None` if it isn't a usable local file URL.
/// The `file://` URL for an absolute path (spaces and other characters
/// escaped), for opening it through macOS.
pub fn file_url(path: &Path) -> Option<String> {
    url::Url::from_file_path(path).ok().map(|u| u.to_string())
}

pub fn file_url_path(url: &str) -> Option<PathBuf> {
    let parsed = url::Url::parse(url).ok()?;
    if parsed.scheme() != "file" {
        return None;
    }
    parsed.to_file_path().ok()
}

/// A local path from a link or image reference: decoded, relative paths
/// joined to `base` (the document's folder), `~` expanded.
fn local_path(raw: &str, base: Option<&Path>) -> Option<PathBuf> {
    if scheme(raw).as_deref() == Some("file") {
        return file_url_path(raw);
    }
    let decoded = percent_decode(raw);
    let path = if let Some(rest) = decoded.strip_prefix("~/") {
        PathBuf::from(std::env::var_os("HOME")?).join(rest)
    } else {
        PathBuf::from(&decoded)
    };
    if path.is_absolute() { Some(path) } else { Some(base?.join(path)) }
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
    // Split off a heading anchor; `file:` URLs and plain paths may have one.
    let (target, anchor) = match href.split_once('#') {
        Some((p, a)) => (p, Some(percent_decode(a).to_lowercase())),
        None => (href, None),
    };
    match scheme(href).as_deref() {
        None | Some("file") => {}
        Some("http" | "https" | "mailto") => return LinkTarget::Web(href.to_owned()),
        Some(other) => return LinkTarget::OtherUrl { url: href.to_owned(), scheme: other.to_owned() },
    }
    // Drop a query string, which local files don't have.
    let target = if scheme(target).is_some() { target } else { target.split('?').next().unwrap_or(target) };
    let Some(path) = local_path(target, base) else {
        return LinkTarget::Missing(PathBuf::from(target));
    };
    let path = normalize(&path);
    if !path.exists() {
        return LinkTarget::Missing(path);
    }
    if crate::library::is_markdown(&path) && path.is_file() {
        // Opened as text in mscribe, whatever it links to: nothing runs.
        LinkTarget::Markdown { path, anchor }
    } else if crate::library::is_text_name(&path) && path.is_file() {
        // Read as text in mscribe, never run, even if it's a script.
        LinkTarget::Text(path)
    } else {
        let (risk, resolved) = file_risk(&path);
        LinkTarget::File { path, resolved, risk }
    }
}

/// Make text safe to show in a dialog or tooltip: invisible characters that
/// reverse or reorder text (bidi controls) and other control characters are
/// shown as visible codes, so they can't disguise where a link goes.
pub fn display_safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            let hidden = matches!(
                c,
                // Bidi controls: reverse or reorder how text reads.
                '\u{200E}' | '\u{200F}' | '\u{061C}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                // Line and paragraph separators: start a fake new line.
                | '\u{2028}' | '\u{2029}'
                // Zero-width characters and the BOM: invisible padding.
                | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}'
            ) || c.is_control();
            if hidden { format!("<U+{:04X}>", c as u32) } else { c.to_string() }
        })
        .collect()
}

/// Where a link goes, for the hover tooltip. Works from the text alone and
/// never touches the disk, so hovering can't trigger a network mount.
pub fn describe(href: &str, base: Option<&Path>) -> String {
    let href = href.trim();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let show = |p: &Path| match &home {
        Some(h) if p.starts_with(h) => format!("~/{}", p.strip_prefix(h).unwrap().display()),
        _ => p.display().to_string(),
    };
    let text = if let Some(anchor) = href.strip_prefix('#') {
        format!("#{} in this document", percent_decode(anchor))
    } else {
        match scheme(href).as_deref() {
            Some("http" | "https" | "mailto") => href.to_owned(),
            Some(s) if s != "file" => format!("{href} (opens another app)"),
            _ => {
                let target = href.split('#').next().unwrap_or(href);
                let target = if scheme(target).is_some() { target } else { target.split('?').next().unwrap_or(target) };
                match local_path(target, base) {
                    Some(p) => {
                        let p = normalize(&p);
                        if crate::library::is_text_name(&p) {
                            show(&p)
                        } else {
                            match name_risk(&p) {
                                FileRisk::Dangerous => format!("{} (could run code)", show(&p)),
                                _ => show(&p),
                            }
                        }
                    }
                    None => href.to_owned(),
                }
            }
        }
    };
    display_safe(&text)
}

/// What to do with an image reference in a document.
#[derive(Debug, PartialEq, Eq)]
pub enum ImageDecision {
    /// A local file inside an allowed folder.
    Local(PathBuf),
    /// An inline `data:` image, embedded in the document itself.
    Data,
    /// Anything else: web images (which would let senders track readers),
    /// other schemes, and local files outside the allowed folders.
    Blocked,
}

/// Decide whether a document at `base` may show the image `uri`. Local
/// images are allowed only inside the document's folder and the sidebar
/// folders (`roots`). The check is made on the path's text first, so a
/// path elsewhere (such as `/net/host/x.png`, which can trigger a network
/// mount) never touches the disk; only paths that pass are resolved through
/// symlinks and checked again.
pub fn image_decision(uri: &str, base: Option<&Path>, roots: &[PathBuf]) -> ImageDecision {
    match scheme(uri).as_deref() {
        Some("data") => return ImageDecision::Data,
        None | Some("file") => {}
        Some(_) => return ImageDecision::Blocked,
    }
    let raw = if scheme(uri).is_some() { uri } else { uri.split(['?', '#']).next().unwrap_or(uri) };
    let Some(path) = local_path(raw, base) else { return ImageDecision::Blocked };
    let path = normalize(&path);
    // Roots as given, and as resolved (e.g. /tmp is really /private/tmp).
    let roots: Vec<PathBuf> =
        roots.iter().flat_map(|r| [normalize(r), std::fs::canonicalize(r).unwrap_or_else(|_| normalize(r))]).collect();
    if !roots.iter().any(|r| path.starts_with(r)) {
        return ImageDecision::Blocked;
    }
    // Now that it's inside a root, make sure symlinks don't lead outside.
    match std::fs::canonicalize(&path) {
        Ok(real) if roots.iter().any(|r| real.starts_with(r)) => ImageDecision::Local(real),
        _ => ImageDecision::Blocked,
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

    #[test]
    fn file_urls_round_trip() {
        use std::path::Path;
        for p in ["/Users/me/My Notes/plan.md", "/tmp/café ✓/a#b?.md", "/Volumes/Data/100% done.md"] {
            let url = super::file_url(Path::new(p)).unwrap();
            assert!(url.starts_with("file:///"), "{url}");
            assert!(!url.contains(' '), "escaped: {url}");
            assert_eq!(super::file_url_path(&url).as_deref(), Some(Path::new(p)));
        }
        assert_eq!(super::file_url(Path::new("relative/path.md")), None);
    }
    use std::fs;

    /// A sample folder tree, separate for each test (tests run in parallel).
    fn tree(test: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("mscribe-links-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("docs/img")).unwrap();
        fs::write(root.join("docs/guide.md"), "# Guide").unwrap();
        fs::write(root.join("docs/My Notes.md"), "x").unwrap();
        fs::write(root.join("docs/spec.pdf"), "x").unwrap();
        fs::write(root.join("docs/report.docx"), "x").unwrap();
        fs::write(root.join("README.md"), "x").unwrap();
        root.canonicalize().unwrap()
    }

    fn file(path: PathBuf, risk: FileRisk) -> LinkTarget {
        let resolved = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        LinkTarget::File { path, resolved, risk }
    }

    #[test]
    fn web_links() {
        assert_eq!(resolve("https://example.com/a", None), LinkTarget::Web("https://example.com/a".into()));
        assert_eq!(resolve("HTTP://example.com", None), LinkTarget::Web("HTTP://example.com".into()));
        assert_eq!(resolve("mailto:a@b.c", None), LinkTarget::Web("mailto:a@b.c".into()));
    }

    /// Schemes that hand the click to another app always ask first.
    #[test]
    fn other_schemes_ask() {
        for (url, scheme) in [
            ("smb://attacker/share", "smb"),
            ("vnc://host", "vnc"),
            ("ssh://host", "ssh"),
            ("x-apple.systempreferences:com.apple.preference.security", "x-apple.systempreferences"),
            ("zoommtg://zoom.us/join", "zoommtg"),
            ("VSCODE://file/x", "vscode"),
        ] {
            assert_eq!(resolve(url, None), LinkTarget::OtherUrl { url: url.into(), scheme: scheme.into() }, "{url}");
        }
    }

    #[test]
    fn anchors() {
        assert_eq!(resolve("#Open-Questions", None), LinkTarget::Anchor("open-questions".into()));
    }

    #[test]
    fn local_links() {
        let root = tree("local");
        let docs = root.join("docs");
        assert_eq!(
            resolve("guide.md", Some(&docs)),
            LinkTarget::Markdown { path: docs.join("guide.md"), anchor: None }
        );
        assert_eq!(
            resolve("./guide.md#intro", Some(&docs)),
            LinkTarget::Markdown { path: docs.join("guide.md"), anchor: Some("intro".into()) }
        );
        assert_eq!(
            resolve("../README.md", Some(&docs)),
            LinkTarget::Markdown { path: root.join("README.md"), anchor: None }
        );
        assert_eq!(
            resolve("My%20Notes.md", Some(&docs)),
            LinkTarget::Markdown { path: docs.join("My Notes.md"), anchor: None }
        );
        assert_eq!(resolve("spec.pdf", Some(&docs)), file(docs.join("spec.pdf"), FileRisk::Safe));
        assert_eq!(resolve("report.docx", Some(&docs)), file(docs.join("report.docx"), FileRisk::Ask));
        assert_eq!(resolve("nope.md", Some(&docs)), LinkTarget::Missing(docs.join("nope.md")));
        let url = format!("file://{}", docs.join("guide.md").display());
        assert_eq!(resolve(&url, None), LinkTarget::Markdown { path: docs.join("guide.md"), anchor: None });
        fs::remove_dir_all(&root).unwrap();
    }

    /// The review's examples: code-running files are never opened.
    #[test]
    fn dangerous_files_are_only_shown() {
        let root = std::env::temp_dir().join(format!("mscribe-danger-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("evil.app/Contents")).unwrap();
        fs::create_dir_all(root.join("a folder")).unwrap();
        for name in
            ["setup.command", "x.terminal", "go.workflow", "install.pkg", "here.fileloc", "site.webloc", "run.sh"]
        {
            fs::write(root.join(name), "x").unwrap();
        }
        // Text files open in mscribe as text, even scripts and executables:
        // reading them can't run them.
        // An executable file with an innocent-looking name still runs in Terminal.
        fs::write(root.join("notes.txt"), "x").unwrap();
        {
            use std::os::unix::fs::PermissionsExt as _;
            fs::set_permissions(root.join("notes.txt"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let root = root.canonicalize().unwrap();
        for name in [
            "setup.command",
            "x.terminal",
            "go.workflow",
            "install.pkg",
            "here.fileloc",
            "site.webloc",
            "evil.app",
            "a folder",
        ] {
            assert_eq!(resolve(name, Some(&root)), file(root.join(name), FileRisk::Dangerous), "{name}");
        }
        assert_eq!(resolve("run.sh", Some(&root)), LinkTarget::Text(root.join("run.sh")));
        assert_eq!(
            resolve("notes.txt", Some(&root)),
            LinkTarget::Text(root.join("notes.txt")),
            "executable, but read as text"
        );
        // Absolute paths and other letter cases are judged the same way.
        assert_eq!(
            resolve("/System/Applications/Utilities/Terminal.app", None),
            file(PathBuf::from("/System/Applications/Utilities/Terminal.app"), FileRisk::Dangerous)
        );
        assert_eq!(
            resolve("FILE:///System/Applications/Calculator.app", None),
            file(PathBuf::from("/System/Applications/Calculator.app"), FileRisk::Dangerous),
            "an upper-case FILE: URL is a local path, not an external link"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn file_urls() {
        assert_eq!(file_url_path("file:///tmp/a%20b.md"), Some(PathBuf::from("/tmp/a b.md")));
        assert_eq!(file_url_path("file://localhost/tmp/x.md"), Some(PathBuf::from("/tmp/x.md")));
        assert_eq!(file_url_path("FILE:///tmp/x.md"), Some(PathBuf::from("/tmp/x.md")));
        assert_eq!(file_url_path("file:///tmp/x.md?q=1#h"), Some(PathBuf::from("/tmp/x.md")));
        assert_eq!(file_url_path("https://example.com/x.md"), None);
    }

    #[test]
    fn images_stay_inside_allowed_folders() {
        let root = tree("images");
        let docs = root.join("docs");
        fs::write(docs.join("img/ok.png"), "x").unwrap();
        fs::write(root.join("outside.png"), "x").unwrap();
        std::os::unix::fs::symlink(root.join("outside.png"), docs.join("img/sneaky.png")).unwrap();
        let roots = vec![docs.clone()];
        let decide = |uri: &str| image_decision(uri, Some(&docs), &roots);
        assert_eq!(decide("img/ok.png"), ImageDecision::Local(docs.join("img/ok.png")));
        assert_eq!(decide("./img/../img/ok.png"), ImageDecision::Local(docs.join("img/ok.png")));
        assert_eq!(decide("../outside.png"), ImageDecision::Blocked, "../ out of the folder");
        assert_eq!(decide("img/sneaky.png"), ImageDecision::Blocked, "a symlink pointing outside");
        assert_eq!(decide("/etc/hosts"), ImageDecision::Blocked);
        assert_eq!(decide("/net/attacker.example/x.png"), ImageDecision::Blocked, "rejected on its text alone");
        assert_eq!(
            image_decision("../outside.png", Some(&docs), &[root.clone()]),
            ImageDecision::Local(root.join("outside.png")),
            "allowed when its folder is a root"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// Only images in the document or its folders load: never the network,
    /// whatever GPUI is configured to do.
    #[test]
    fn remote_and_other_images_are_blocked() {
        let base = Path::new("/notes");
        for uri in ["https://example.com/pixel.png", "HTTP://192.168.1.1/x.png", "ftp://h/x.png", "smb://h/x.png"] {
            assert_eq!(image_decision(uri, Some(base), &[base.to_path_buf()]), ImageDecision::Blocked, "{uri}");
        }
        assert_eq!(image_decision("data:image/png;base64,AAAA", Some(base), &[]), ImageDecision::Data);
        assert_eq!(image_decision("DATA:image/png;base64,AAAA", Some(base), &[]), ImageDecision::Data);
    }

    /// Re-review #11: a harmless name linking to a dangerous file is judged
    /// by the real file.
    #[test]
    fn symlinks_are_judged_by_their_real_target() {
        let root = std::env::temp_dir().join(format!("mscribe-symlink-risk-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::write(root.join("evil.terminal"), "x").unwrap();
        fs::write(root.join("real.png"), "x").unwrap();
        fs::write(root.join("payload"), "x").unwrap();
        std::os::unix::fs::symlink("evil.terminal", root.join("guide.pdf")).unwrap();
        std::os::unix::fs::symlink("real.png", root.join("photo.pdf")).unwrap();
        std::os::unix::fs::symlink("payload", root.join("readme.txt")).unwrap();
        std::os::unix::fs::symlink(root.join("guide.pdf"), root.join("chain.png")).unwrap();
        let resolved =
            |name: &str, real: &str, risk| LinkTarget::File { path: root.join(name), resolved: root.join(real), risk };
        assert_eq!(resolve("guide.pdf", Some(&root)), resolved("guide.pdf", "evil.terminal", FileRisk::Dangerous));
        assert_eq!(
            resolve("chain.png", Some(&root)),
            resolved("chain.png", "evil.terminal", FileRisk::Dangerous),
            "two links deep"
        );
        // A text-named link opens in mscribe as text (reading never runs
        // anything; a binary target is refused when read).
        assert_eq!(resolve("readme.txt", Some(&root)), LinkTarget::Text(root.join("readme.txt")));
        assert_eq!(
            resolve("photo.pdf", Some(&root)),
            resolved("photo.pdf", "real.png", FileRisk::Safe),
            "safe on both ends"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    /// Re-review #20: a Finder alias disguised as a PDF is never opened.
    #[test]
    fn finder_aliases_are_dangerous() {
        let root = std::env::temp_dir().join(format!("mscribe-alias-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut finder_info = [0u8; 32];
        fs::write(root.join("guide.pdf"), "alias data").unwrap();
        finder_info[8] = 0x80; // kIsAlias
        xattr::set(root.join("guide.pdf"), "com.apple.FinderInfo", &finder_info).unwrap();
        fs::write(root.join("plain.pdf"), "x").unwrap();
        finder_info[8] = 0x00;
        finder_info[9] = 0x10; // another flag only
        xattr::set(root.join("plain.pdf"), "com.apple.FinderInfo", &finder_info).unwrap();
        assert_eq!(resolve("guide.pdf", Some(&root)), file(root.join("guide.pdf"), FileRisk::Dangerous));
        assert_eq!(resolve("plain.pdf", Some(&root)), file(root.join("plain.pdf"), FileRisk::Safe));
        fs::remove_dir_all(&root).unwrap();
    }

    /// Re-review #22: if a file is swapped for a symlink to something
    /// dangerous while the dialog is open, checking again catches it.
    #[test]
    fn a_swapped_file_is_detected_on_recheck() {
        let root = std::env::temp_dir().join(format!("mscribe-swap-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        fs::write(root.join("report.docx"), "x").unwrap();
        fs::write(root.join("evil.terminal"), "x").unwrap();
        let before = file_risk(&root.join("report.docx"));
        assert_eq!(before, (FileRisk::Ask, root.join("report.docx")));
        // While the dialog is up, the file becomes a symlink to a Terminal profile.
        fs::remove_file(root.join("report.docx")).unwrap();
        std::os::unix::fs::symlink("evil.terminal", root.join("report.docx")).unwrap();
        let after = file_risk(&root.join("report.docx"));
        assert_ne!(after, before, "the re-check sees the change");
        assert_eq!(after.0, FileRisk::Dangerous);
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn risk_lists() {
        let risk = |name: &str| name_risk(Path::new(name));
        assert_eq!(risk("a.svg"), FileRisk::Ask, "SVG can run scripts in a browser");
        assert_eq!(risk("a.csv"), FileRisk::Ask, "spreadsheets can run formulas");
        assert_eq!(risk("a.PDF"), FileRisk::Safe);
        assert_eq!(risk("server.afploc"), FileRisk::Dangerous);
        assert_eq!(risk("x.alfredworkflow"), FileRisk::Dangerous);
        assert_eq!(risk("archive.zip"), FileRisk::Unknown, "anything unrecognised is shown in Finder only");
        assert_eq!(risk("noextension"), FileRisk::Unknown);
    }

    #[test]
    fn tooltips_never_touch_the_disk_and_show_hidden_characters() {
        // A /net path would mount over the network if checked on disk.
        assert_eq!(describe("/net/attacker.example/x.pdf", None), "/net/attacker.example/x.pdf");
        assert_eq!(describe("https://a.example", None), "https://a.example");
        assert_eq!(describe("smb://h/s", None), "smb://h/s (opens another app)");
        assert!(describe("/tmp/setup.command", None).ends_with("(could run code)"));
        // U+202E would make "fdp.command" read as "dnammoc.pdf".
        let tricky = "/tmp/\u{202E}fdp.command";
        assert!(describe(tricky, None).contains("<U+202E>"));
        assert_eq!(display_safe("a\u{2066}b\nc"), "a<U+2066>b<U+000A>c");
        assert_eq!(display_safe("ok\u{2028}fake line"), "ok<U+2028>fake line");
        assert_eq!(display_safe("pay\u{200B}pal\u{FEFF}"), "pay<U+200B>pal<U+FEFF>");
        assert_eq!(display_safe("café → ok"), "café → ok", "ordinary text is untouched");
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
