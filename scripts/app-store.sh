#!/bin/bash
# Build the Mac App Store package: a universal (Apple Silicon and Intel),
# sandboxed mscribe.app, signed for distribution, inside a signed installer
# package ready to upload with Apple's Transporter app.
#
#   ./scripts/app-store.sh --profile PATH/TO/profile.provisionprofile
#
# Needs, in the login keychain: an "Apple Distribution" certificate and a
# "3rd Party Mac Developer Installer" (Mac Installer Distribution)
# certificate for the same team as the profile. Uploads nothing.
#
# Output: dist/app-store/mscribe.app and dist/app-store/mscribe-VERSION-BUILD.pkg
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"
say() { printf '\033[1m==>\033[0m %s\n' "$*"; }
fail() { printf '\033[31mError:\033[0m %s\n' "$*" >&2; exit 1; }

PROFILE=""
while [ $# -gt 0 ]; do
    case "$1" in
        --profile) PROFILE="$2"; shift 2 ;;
        -h|--help) sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
        *) fail "Unknown option: $1 (try --help)" ;;
    esac
done
[ -f "$PROFILE" ] || fail "Give the Mac App Store provisioning profile: --profile PATH"

# The oldest macOS this build supports.
MIN_MACOS="12.0"
export MACOSX_DEPLOYMENT_TARGET="$MIN_MACOS"

# Rust: the pinned toolchain, with both Mac targets.
if ! command -v cargo >/dev/null; then
    for dir in "$HOME/.cargo/bin" /opt/homebrew/opt/rustup/bin /usr/local/opt/rustup/bin; do
        [ -x "$dir/cargo" ] && { PATH="$dir:$PATH"; break; }
    done
fi
command -v rustup >/dev/null || fail "rustup is needed (https://rustup.rs)."
TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
for t in $TARGETS; do
    rustup target list --installed | grep -qx "$t" || { say "Adding the Rust target $t (once)"; rustup target add "$t"; }
done

# ---- The profile: its team and App ID must match the bundle --------------
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
security cms -D -i "$PROFILE" > "$WORK/profile.plist" || fail "Couldn't read the provisioning profile."
pb() { /usr/libexec/PlistBuddy -c "Print :$1" "$WORK/profile.plist" 2>/dev/null; }
TEAM=$(pb "TeamIdentifier:0")
APP_ID=$(pb "Entitlements:com.apple.application-identifier")
BUNDLE_ID=$(sed -n 's/^bundle-id *= *"\(.*\)"/\1/p' Cargo.toml)
[ "$APP_ID" = "$TEAM.$BUNDLE_ID" ] || fail "The profile is for $APP_ID, not $TEAM.$BUNDLE_ID."
[ "$(pb 'Platform:0')" = "OSX" ] || fail "The profile isn't a macOS profile."
pb "ProvisionedDevices" >/dev/null && fail "That's a development profile; use the Mac App Store Connect (distribution) one."
EXPIRES=$(pb "ExpirationDate")
say "Profile: $(pb Name), team $TEAM, expires $EXPIRES"

# The signing identities, by fingerprint (names can be ambiguous).
# Only the profile's team's: the keychain may hold another team's too.
APP_SIGNER=$(security find-identity -v -p codesigning | grep "\"Apple Distribution: .*($TEAM)\"" | awk '{print $2}' | head -1)
PKG_SIGNER=$(security find-identity -v | grep "\"\(3rd Party Mac Developer Installer\|Mac Installer Distribution\): .*($TEAM)\"" | awk '{print $2}' | head -1)
[ -n "$APP_SIGNER" ] || fail "No Apple Distribution certificate for team $TEAM in the keychain."
[ -n "$PKG_SIGNER" ] || fail "No Mac Installer Distribution certificate for team $TEAM in the keychain."

# ---- Build: both architectures, then one universal binary -----------------
say "Building for Apple Silicon and Intel (macOS $MIN_MACOS and later)"
for t in $TARGETS; do
    # With the tip jar (Apple's In-App Purchase), which only this version has.
    cargo build --release --locked --features tip-jar --target "$t"
done
# Assemble the bundle (icon, Info.plist, document types) with the usual script.
./scripts/install.sh --no-install >/dev/null
OUT="$ROOT/dist/app-store"
APP="$OUT/mscribe.app"
rm -rf "$OUT"
mkdir -p "$OUT"
cp -R dist/mscribe.app "$APP"
lipo -create -output "$APP/Contents/MacOS/mscribe" \
    target/aarch64-apple-darwin/release/mscribe target/x86_64-apple-darwin/release/mscribe
lipo -info "$APP/Contents/MacOS/mscribe"

# ---- Info.plist: what the App Store requires ------------------------------
PLIST="$APP/Contents/Info.plist"
setplist() { /usr/libexec/PlistBuddy -c "Delete :$1" "$PLIST" 2>/dev/null || true; /usr/libexec/PlistBuddy -c "Add :$1 $2 $3" "$PLIST"; }
setplist LSMinimumSystemVersion string "$MIN_MACOS"
# mscribe uses no encryption beyond what macOS provides (export compliance).
setplist ITSAppUsesNonExemptEncryption bool false
VERSION=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$PLIST")
BUILD=$(/usr/libexec/PlistBuddy -c "Print :CFBundleVersion" "$PLIST")

# ---- Sign ------------------------------------------------------------------
cp "$PROFILE" "$APP/Contents/embedded.provisionprofile"
# A profile downloaded in a browser is marked as quarantined, which the App
# Store refuses anywhere in the app (error 91109). Some marks are macOS's own
# and can't be removed; the package is checked for this one below.
xattr -cr "$APP" 2>/dev/null || true
# The App Store entitlements, plus the App ID and team the profile names.
ENT="$WORK/mscribe.entitlements"
cp assets/macos/mscribe.entitlements "$ENT"
/usr/libexec/PlistBuddy -c "Add :com.apple.application-identifier string $APP_ID" "$ENT"
/usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $TEAM" "$ENT"
say "Signing mscribe $VERSION ($BUILD) for the App Store"
# Neovim (Vim mode) first, inside mscribe's sandbox; the app's signature covers it.
NVIM="$APP/Contents/Helpers/nvim"
[ -f "$NVIM" ] || fail "The app has no Neovim, for Vim mode: run scripts/build-neovim.sh first."
"$NVIM" --version | head -1 | grep -q -- '-mscribe$' \
    || fail "The app's Neovim isn't the one scripts/build-neovim.sh builds (without its LGPL libraries)."
lipo "$NVIM" -verify_arch arm64 x86_64 \
    || fail "Neovim isn't for both Apple silicon and Intel: run scripts/build-neovim.sh with Rosetta installed."
codesign --force --timestamp --options runtime --entitlements assets/macos/nvim-app-store.entitlements \
    --sign "$APP_SIGNER" "$NVIM"
codesign --force --timestamp --options runtime --entitlements "$ENT" --sign "$APP_SIGNER" "$APP"
codesign --verify --strict --deep "$APP"

# ---- Package ---------------------------------------------------------------
PKG="$OUT/mscribe-$VERSION-$BUILD.pkg"
say "Packaging $PKG"
productbuild --component "$APP" /Applications --sign "$PKG_SIGNER" "$PKG" >/dev/null
pkgutil --check-signature "$PKG" | sed -n '1,4p'
pkgutil --expand-full "$PKG" "$WORK/package"
MARKS=$(xattr -r "$WORK/package")
if grep -q 'com\.apple\.quarantine' <<< "$MARKS"; then
    rm -f "$PKG"
    fail "The package has quarantined files, which the App Store refuses."
fi

say "Done: $PKG"
echo "    Check it, then upload it with Apple's Transporter app (free on the Mac App Store)."
