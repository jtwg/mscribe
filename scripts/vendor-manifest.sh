#!/bin/bash
# Regenerate vendor/gpui-base.sha256, the list of SHA-256 hashes the
# vendored_files_are_unchanged test checks vendor/gpui-base against, and
# show how the vendored copy differs from the published crate (only the
# files listed in vendor/README.md should).
#
# Run after a deliberate change to vendor/gpui-base, and review the result.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' vendor/gpui-base/Cargo.toml | head -1)
# Build output and Finder's .DS_Store files aren't part of the crate.
( cd vendor/gpui-base && find . -type f -not -path './target/*' -not -name .DS_Store | LC_ALL=C sort | xargs shasum -a 256 ) \
  > vendor/gpui-base.sha256
echo "Wrote vendor/gpui-base.sha256 ($(wc -l < vendor/gpui-base.sha256 | tr -d ' ') files)."
published=$(ls -d ~/.cargo/registry/src/*/gpui-base-"$version" 2>/dev/null | head -1 || true)
if [ -n "$published" ]; then
  echo "Files that differ from the published gpui-base $version:"
  diff -rq --exclude target --exclude .DS_Store "$published" vendor/gpui-base | sed 's/^/  /' || true
else
  echo "(The published gpui-base $version isn't in ~/.cargo; run cargo fetch to compare.)"
fi
