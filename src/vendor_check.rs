//! The vendored gpui-base must match vendor/gpui-base.sha256 exactly.
//!
//! Cargo checks the published crates against Cargo.lock's checksums, but not
//! a local `[patch]` copy, so an edit to one of its files would otherwise go
//! unnoticed. A deliberate change means regenerating the manifest with
//! scripts/vendor-manifest.sh, which shows up in review.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

fn files(dir: &Path, root: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|n| n == "target") && dir == root {
                continue; // build output from running its tests
            }
            files(&path, root, out);
        } else if path.file_name().is_some_and(|n| n != ".DS_Store") {
            // Finder's folder settings aren't part of the crate.
            out.push(path);
        }
    }
}

#[test]
fn vendored_files_are_unchanged() {
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let root = crate_dir.join("vendor/gpui-base");
    let manifest = std::fs::read_to_string(crate_dir.join("vendor/gpui-base.sha256")).unwrap();
    let expected: BTreeMap<String, String> = manifest
        .lines()
        .filter_map(|l| l.split_once("  "))
        .map(|(hash, path)| (path.trim_start_matches("./").to_string(), hash.to_string()))
        .collect();

    let mut found = Vec::new();
    files(&root, &root, &mut found);
    let actual: BTreeMap<String, String> = found
        .iter()
        .map(|p| {
            let rel = p.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
            let hash = format!("{:x}", Sha256::digest(std::fs::read(p).unwrap()));
            (rel, hash)
        })
        .collect();

    let changed: Vec<_> = actual
        .iter()
        .filter(|(path, hash)| expected.get(*path) != Some(hash))
        .map(|(path, _)| path.clone())
        .chain(expected.keys().filter(|p| !actual.contains_key(*p)).map(|p| format!("{p} (missing)")))
        .collect();
    assert!(
        changed.is_empty(),
        "vendor/gpui-base differs from vendor/gpui-base.sha256: {changed:?}. \
         If the change is deliberate, run scripts/vendor-manifest.sh and review its output."
    );
}
