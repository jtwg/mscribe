#!/bin/bash
# Build mscribe.app from source and install it.
#
#   ./scripts/install.sh               install into ~/Applications
#   ./scripts/install.sh --dest DIR    install into DIR instead
#   ./scripts/install.sh --no-install  build dist/mscribe.app only
#
# Apps you build yourself are not marked as downloaded, so macOS opens this
# one without a Gatekeeper warning. It is signed "ad hoc" (a local signature,
# no Apple account needed), which is enough to run on this Mac.

set -euo pipefail

cd "$(dirname "$0")/.."
ROOT="$PWD"

DEST="$HOME/Applications"
INSTALL=1
while [ $# -gt 0 ]; do
    case "$1" in
        --dest) DEST="$2"; shift 2 ;;
        --no-install) INSTALL=0; shift ;;
        -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) echo "Unknown option: $1 (try --help)" >&2; exit 1 ;;
    esac
done

say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

# ---- Prerequisites -------------------------------------------------------

[ "$(uname)" = "Darwin" ] || fail "mscribe is a macOS app."
# Find Rust even when this shell's PATH doesn't include it yet: rustup's
# usual location, and Homebrew's rustup (Apple Silicon and Intel).
if ! command -v cargo >/dev/null; then
    for dir in "$HOME/.cargo/bin" /opt/homebrew/opt/rustup/bin /usr/local/opt/rustup/bin; do
        if [ -x "$dir/cargo" ]; then
            PATH="$dir:$PATH"
            break
        fi
    done
fi
command -v cargo >/dev/null || fail "Rust is not installed. Install it from https://rustup.rs, then run this again."
command -v xcrun >/dev/null && xcrun --find metal >/dev/null 2>&1 \
    || fail "Xcode's Metal compiler was not found. Install Xcode from the App Store, open it once, then run:
       sudo xcode-select --switch /Applications/Xcode.app
       xcodebuild -downloadComponent MetalToolchain"

APP_NAME="mscribe"
BUNDLE_ID=$(sed -n 's/^bundle-id *= *"\(.*\)"/\1/p' Cargo.toml)
VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
BUILD=$(git rev-list --count HEAD 2>/dev/null || echo 1)
[ -n "$BUNDLE_ID" ] && [ -n "$VERSION" ] || fail "Could not read the bundle ID or version from Cargo.toml."

# ---- Build ---------------------------------------------------------------

say "Building mscribe $VERSION (this takes a few minutes the first time)"
cargo build --release --locked

APP="$ROOT/dist/$APP_NAME.app"
say "Assembling $APP"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/release/$APP_NAME" "$APP/Contents/MacOS/$APP_NAME"
# The About window's font is built in; its license goes with it.
cp assets/fonts/OFL.txt "$APP/Contents/Resources/YoungSerif-OFL.txt"
# mscribe's help pages (Help → mscribe Help), opened read-only in the app.
cp -R help "$APP/Contents/Resources/help"

# ---- Neovim, for Vim mode ----------------------------------------------------
# From vendor/neovim (scripts/build-neovim.sh). Only what editing needs:
# mscribe never sets a file type, so syntax files, help, colour schemes,
# spelling and the like would never load.
NVIM_DIR=vendor/neovim/nvim
if [ -x "$NVIM_DIR/bin/nvim" ]; then
    mkdir -p "$APP/Contents/Helpers" "$APP/Contents/Resources/nvim/runtime"
    cp "$NVIM_DIR/bin/nvim" "$APP/Contents/Helpers/nvim"
    RUNTIME="$NVIM_DIR/share/nvim/runtime"
    for part in lua autoload; do
        cp -R "$RUNTIME/$part" "$APP/Contents/Resources/nvim/runtime/"
    done
    # Its start-up files (filetype.lua, ftplugin.vim…), and the syntax
    # loader it runs at start-up (no syntax files themselves).
    find "$RUNTIME" -maxdepth 1 -type f \( -name '*.vim' -o -name '*.lua' \) -exec cp {} "$APP/Contents/Resources/nvim/runtime/" \;
    mkdir -p "$APP/Contents/Resources/nvim/runtime/syntax"
    for f in syntax synload nosyntax; do
        cp "$RUNTIME/syntax/$f.vim" "$APP/Contents/Resources/nvim/runtime/syntax/"
    done
    # Its licence (Apache 2.0, the Vim licence, and its libraries') goes with it.
    cp assets/licenses/neovim-LICENSE.txt "$APP/Contents/Resources/nvim/LICENSE.txt"
else
    say "Neovim not found in vendor/neovim, so it isn't bundled: Vim mode stays off unless an nvim is in /opt/homebrew/bin or /usr/local/bin. To bundle it, run scripts/build-neovim.sh, then this script again."
fi

# ---- Icon ----------------------------------------------------------------
# Put a 1024x1024 PNG at assets/icon/mscribe.png (or a ready-made
# assets/icon/mscribe.icns) and it is used automatically.

ICON_KEY=""
if [ -f assets/icon/mscribe.icns ]; then
    cp assets/icon/mscribe.icns "$APP/Contents/Resources/mscribe.icns"
    ICON_KEY="mscribe"
elif [ -f assets/icon/mscribe.png ]; then
    ICON_TMP="$(mktemp -d)"
    trap 'rm -rf "$ICON_TMP"' EXIT
    ICONSET="$ICON_TMP/mscribe.iconset"
    mkdir -p "$ICONSET"
    for size in 16 32 128 256 512; do
        sips -z $size $size assets/icon/mscribe.png --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
        double=$((size * 2))
        sips -z $double $double assets/icon/mscribe.png --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
    done
    iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/mscribe.icns"
    ICON_KEY="mscribe"
else
    say "No icon found at assets/icon/mscribe.png; using the generic app icon"
fi

# ---- Info.plist ----------------------------------------------------------

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>$APP_NAME</string>
    <key>CFBundleDisplayName</key>
    <string>$APP_NAME</string>
    <key>CFBundleIdentifier</key>
    <string>$BUNDLE_ID</string>
    <key>CFBundleExecutable</key>
    <string>$APP_NAME</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$VERSION</string>
    <key>CFBundleVersion</key>
    <string>$BUILD</string>
    <key>CFBundleIconFile</key>
    <string>$ICON_KEY</string>
    <key>LSApplicationCategoryType</key>
    <string>public.app-category.productivity</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSHumanReadableCopyright</key>
    <string>Copyright 2026 Joshua Sibelman. FSL-1.1-MIT.</string>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Markdown Document</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>LSHandlerRank</key>
            <string>Alternate</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>net.daringfireball.markdown</string>
            </array>
        </dict>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Folder</string>
            <key>CFBundleTypeRole</key>
            <string>Viewer</string>
            <key>LSHandlerRank</key>
            <string>None</string>
            <key>LSItemContentTypes</key>
            <array>
                <string>public.folder</string>
            </array>
        </dict>
    </array>
    <key>UTImportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key>
            <string>net.daringfireball.markdown</string>
            <key>UTTypeDescription</key>
            <string>Markdown Document</string>
            <key>UTTypeConformsTo</key>
            <array>
                <string>public.plain-text</string>
            </array>
            <key>UTTypeTagSpecification</key>
            <dict>
                <key>public.filename-extension</key>
                <array>
                    <string>md</string>
                    <string>markdown</string>
                    <string>mdown</string>
                    <string>mkd</string>
                </array>
                <key>public.mime-type</key>
                <array>
                    <string>text/markdown</string>
                </array>
            </dict>
        </dict>
    </array>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null || fail "Info.plist is invalid."

# ---- Sign (ad hoc) -------------------------------------------------------

say "Signing for this Mac (ad hoc, with the hardened runtime)"
# The hardened runtime stops other code being injected into mscribe.
# Neovim first: the app's signature covers it.
if [ -f "$APP/Contents/Helpers/nvim" ]; then
    codesign --force --options runtime --entitlements assets/macos/nvim.entitlements --sign - \
        "$APP/Contents/Helpers/nvim" >/dev/null 2>&1 || fail "codesign failed (Neovim)."
fi
codesign --force --options runtime --sign - "$APP" >/dev/null 2>&1 || fail "codesign failed."

if [ "$INSTALL" = 0 ]; then
    say "Built $APP"
    exit 0
fi

# ---- Install -------------------------------------------------------------

if pgrep -x "$APP_NAME" >/dev/null; then
    say "mscribe is running; the new version takes effect the next time you open it"
fi
mkdir -p "$DEST"
TARGET="$DEST/$APP_NAME.app"
rm -rf "$TARGET"
ditto "$APP" "$TARGET"

# Tell Launch Services about the app, so Finder offers it for .md files.
LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
[ -x "$LSREGISTER" ] && "$LSREGISTER" -f "$TARGET" >/dev/null 2>&1 || true

say "Installed $TARGET"
cat <<'DONE'

Open mscribe from Launchpad, Spotlight or ~/Applications.

To open .md files with mscribe when you double-click them:
  select any .md file in Finder > File > Get Info > "Open with:" > mscribe
  > "Change All…"
DONE
