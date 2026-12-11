#!/bin/bash
# Fetch the Neovim that mscribe bundles for its Vim mode (vendor/neovim/).
#
#   ./scripts/fetch-neovim.sh
#
# The official release for Apple silicon, at a pinned version, checked
# against its SHA-256 before it's unpacked. install.sh copies it into the
# app; without it, mscribe's Vim mode uses an `nvim` on the PATH, if any.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=v0.13.0
FILE=nvim-macos-arm64.tar.gz
SHA256=e7370c530d093f0e3091fb49a0251f541bfa2dcadc09f39acc78521e0f011c47
DIR=vendor/neovim

mkdir -p "$DIR"
if [ ! -f "$DIR/$FILE" ]; then
    echo "Downloading Neovim $VERSION"
    curl -fsSL -o "$DIR/$FILE.part" "https://github.com/neovim/neovim/releases/download/$VERSION/$FILE"
    mv "$DIR/$FILE.part" "$DIR/$FILE"
fi
echo "$SHA256  $DIR/$FILE" | shasum -a 256 -c - >/dev/null || {
    echo "Error: $DIR/$FILE doesn't match the published SHA-256; deleted it." >&2
    rm -f "$DIR/$FILE"
    exit 1
}
rm -rf "$DIR/nvim-macos-arm64"
tar -xzf "$DIR/$FILE" -C "$DIR"
echo "$VERSION" > "$DIR/VERSION"
echo "Neovim $VERSION is in $DIR/nvim-macos-arm64"
