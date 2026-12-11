#!/bin/bash
# Build the Neovim that mscribe bundles for its Vim mode (vendor/neovim/nvim).
#
#   ./scripts/build-neovim.sh
#
# Neovim's release source, at a pinned version and checked against its
# SHA-256, built without its two LGPL libraries (vendor/neovim-patches):
# unibilium (terminal support, switched off) and xdiff (diff mode, replaced
# by a stub). Its version reads v0.13.0-mscribe. Needs CMake and Xcode's
# command-line tools; Neovim's build downloads its other dependencies, each
# checked against a SHA-256 Neovim pins. install.sh copies the result into
# the app; without it, mscribe's Vim mode uses an `nvim` on the PATH, if any.
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT=$PWD

VERSION=0.13.0
FILE=neovim-v$VERSION.tar.gz
SHA256=1f2ca24d1286b611400d6db83edf46d98d67c0a52fa67d17929d5af3436e55e3
DIR=vendor/neovim

command -v cmake >/dev/null || { echo "Error: needs CMake (brew install cmake)." >&2; exit 1; }
mkdir -p "$DIR"
if [ ! -f "$DIR/$FILE" ]; then
    echo "Downloading Neovim $VERSION's source"
    curl -fsSL -o "$DIR/$FILE.part" "https://github.com/neovim/neovim/archive/refs/tags/v$VERSION.tar.gz"
    mv "$DIR/$FILE.part" "$DIR/$FILE"
fi
echo "$SHA256  $DIR/$FILE" | shasum -a 256 -c - >/dev/null || {
    echo "Error: $DIR/$FILE doesn't match the pinned SHA-256; deleted it." >&2
    rm -f "$DIR/$FILE"
    exit 1
}
# Built in a temporary folder: Neovim's makefile can't take a path with
# spaces in it.
WORK=$(mktemp -d -t mscribe-neovim)
trap 'rm -rf "$WORK"' EXIT
SRC=$WORK/neovim-$VERSION
rm -rf "$DIR/nvim"
tar -xzf "$DIR/$FILE" -C "$WORK"

# mscribe's changes (vendor/neovim-patches/README.md).
rm -rf "$SRC/src/xdiff"
mkdir "$SRC/src/xdiff"
cp vendor/neovim-patches/xdiff/xdiff.h vendor/neovim-patches/xdiff/xdiff_stub.c "$SRC/src/xdiff/"
grep -q '^set(NVIM_VERSION_PRERELEASE "")' "$SRC/CMakeLists.txt" || {
    echo "Error: Neovim's version line has changed; update this script." >&2
    exit 1
}
sed -i '' 's/^set(NVIM_VERSION_PRERELEASE "")/set(NVIM_VERSION_PRERELEASE "-mscribe")/' "$SRC/CMakeLists.txt"

# For Apple silicon, even with an Intel CMake (whose dependency builds
# otherwise come out Intel), on the oldest macOS mscribe runs on.
export MACOSX_DEPLOYMENT_TARGET=12.0 CMAKE_OSX_ARCHITECTURES=arm64
ARCH="-DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_SYSTEM_PROCESSOR=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0"
LOG="$ROOT/$DIR/build.log"
echo "Building Neovim $VERSION (a few minutes; log in $DIR/build.log)"
(
    cd "$SRC"
    arch -arm64 make CMAKE_BUILD_TYPE=Release CMAKE_INSTALL_PREFIX="$WORK/nvim" \
        CMAKE_EXTRA_FLAGS="-DENABLE_UNIBILIUM=OFF -DENABLE_LIBINTL=OFF $ARCH" \
        DEPS_CMAKE_FLAGS="-DUSE_BUNDLED_UNIBILIUM=OFF -DUSE_BUNDLED_GETTEXT=OFF -DUSE_BUNDLED_LIBICONV=OFF $ARCH"
    arch -arm64 make install
) >"$LOG" 2>&1 || { echo "Error: the build failed; see $DIR/build.log" >&2; exit 1; }

cp -R "$WORK/nvim" "$DIR/nvim"

# Check the result: Apple silicon, no LGPL code, and it says it's ours.
NVIM="$DIR/nvim/bin/nvim"
[ "$(lipo -archs "$NVIM")" = arm64 ] || { echo "Error: $NVIM isn't for Apple silicon." >&2; exit 1; }
if nm "$NVIM" | grep -qE ' _(unibi_|xdl_(prepare|emit|do_|merge|recs))'; then
    echo "Error: $NVIM still has unibilium or xdiff in it." >&2
    exit 1
fi
"$NVIM" --version | head -1 | grep -q "v$VERSION-mscribe" || { echo "Error: $NVIM's version isn't marked as mscribe's." >&2; exit 1; }
echo "Neovim v$VERSION-mscribe is in $DIR/nvim"
