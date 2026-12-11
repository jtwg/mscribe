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
rm -rf "$DIR/nvim"
LOG="$ROOT/$DIR/build.log"
: >"$LOG"

# Build for one architecture (arm64, x86_64) into $WORK/nvim-ARCH, from
# its own copy of the source.
build() {
    local arch=$1
    local src="$WORK/$arch/neovim-$VERSION"
    mkdir -p "$WORK/$arch"
    tar -xzf "$DIR/$FILE" -C "$WORK/$arch"

    # mscribe's changes (vendor/neovim-patches/README.md).
    rm -rf "$src/src/xdiff"
    mkdir "$src/src/xdiff"
    cp vendor/neovim-patches/xdiff/xdiff.h vendor/neovim-patches/xdiff/xdiff_stub.c "$src/src/xdiff/"
    grep -q '^set(NVIM_VERSION_PRERELEASE "")' "$src/CMakeLists.txt" || {
        echo "Error: Neovim's version line has changed; update this script." >&2
        exit 1
    }
    sed -i '' 's/^set(NVIM_VERSION_PRERELEASE "")/set(NVIM_VERSION_PRERELEASE "-mscribe")/' "$src/CMakeLists.txt"

    # Each architecture built on it (Intel under Rosetta), as its build
    # runs what it builds; the architecture set throughout, as an Intel
    # CMake otherwise builds the dependencies for Intel.
    local flags="-DCMAKE_OSX_ARCHITECTURES=$arch -DCMAKE_SYSTEM_PROCESSOR=$arch -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0"
    echo "Building Neovim $VERSION for $arch (a few minutes; log in $DIR/build.log)"
    (
        cd "$src"
        # TARGET_FLAGS for LuaJIT, whose own makefile otherwise builds for
        # the Mac's architecture.
        export MACOSX_DEPLOYMENT_TARGET=12.0 CMAKE_OSX_ARCHITECTURES=$arch TARGET_FLAGS="-arch $arch"
        arch -$arch make CMAKE_BUILD_TYPE=Release CMAKE_INSTALL_PREFIX="$WORK/nvim-$arch" \
            CMAKE_EXTRA_FLAGS="-DENABLE_UNIBILIUM=OFF -DENABLE_LIBINTL=OFF $flags" \
            DEPS_CMAKE_FLAGS="-DUSE_BUNDLED_UNIBILIUM=OFF -DUSE_BUNDLED_GETTEXT=OFF -DUSE_BUNDLED_LIBICONV=OFF $flags"
        arch -$arch make install
    ) >>"$LOG" 2>&1 || { echo "Error: the $arch build failed; see $DIR/build.log" >&2; exit 1; }
}

# For Apple silicon and Intel Macs, as mscribe is, on the oldest macOS it
# runs on. Intel's is built under Rosetta; without it, Apple silicon's only
# (enough for a build to use yourself, not for the App Store).
ARCHS="arm64"
if arch -x86_64 /usr/bin/true 2>/dev/null; then
    ARCHS="arm64 x86_64"
else
    echo "Note: Rosetta isn't installed, so this Neovim is for Apple silicon only"
    echo "      (softwareupdate --install-rosetta, then run this again, for Intel too)."
fi
for arch in $ARCHS; do
    build $arch
done

# One program for both; the runtime files are the same.
cp -R "$WORK/nvim-arm64" "$DIR/nvim"
NVIM="$DIR/nvim/bin/nvim"
if [ "$ARCHS" != arm64 ]; then
    lipo -create -output "$NVIM" "$WORK/nvim-arm64/bin/nvim" "$WORK/nvim-x86_64/bin/nvim"
    diff -rq "$WORK/nvim-arm64/share" "$WORK/nvim-x86_64/share" >/dev/null || {
        echo "Error: the two builds' runtime files differ." >&2
        exit 1
    }
fi

# Check the result: its architectures, no LGPL code, and it says it's ours.
for arch in $ARCHS; do
    lipo "$NVIM" -verify_arch $arch || { echo "Error: $NVIM has no $arch." >&2; exit 1; }
done
for arch in $ARCHS; do
    if nm -arch $arch "$NVIM" | grep -qE ' _(unibi_|xdl_(prepare|emit|do_|merge|recs))'; then
        echo "Error: $NVIM ($arch) still has unibilium or xdiff in it." >&2
        exit 1
    fi
    arch -$arch "$NVIM" --version | head -1 | grep -q "v$VERSION-mscribe" || {
        echo "Error: $NVIM ($arch) doesn't run, or isn't marked as mscribe's." >&2
        exit 1
    }
done
echo "Neovim v$VERSION-mscribe ($ARCHS) is in $DIR/nvim"
