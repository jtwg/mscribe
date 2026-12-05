#!/bin/bash
# Build a sandboxed copy of mscribe for testing, as the App Store build will
# run, and open it next to the normal one.
#
#   ./scripts/sandbox-test.sh [SIGNING-IDENTITY]
#
# It's signed with an Apple Development certificate (the first one found, or
# the one given) and the App Store entitlements, under a separate bundle ID,
# dev.mscribe.mscribe.sandboxtest, so macOS keeps it apart from the installed
# mscribe: its settings, folders and windows live in its own container,
# ~/Library/Containers/dev.mscribe.mscribe.sandboxtest.
set -euo pipefail
cd "$(dirname "$0")/.."
say() { printf '\033[1m==>\033[0m %s\n' "$*"; }

IDENTITY="${1:-$(security find-identity -v -p codesigning | sed -n 's/.*) \([0-9A-F]\{40\}\) "Apple Development.*/\1/p' | tail -1)}"
[ -n "$IDENTITY" ] || { echo "No Apple Development certificate found." >&2; exit 1; }

./scripts/install.sh --no-install
APP=dist/mscribe-sandbox-test.app
rm -rf "$APP"
cp -R dist/mscribe.app "$APP"
/usr/libexec/PlistBuddy -c "Set :CFBundleIdentifier dev.mscribe.mscribe.sandboxtest" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleDisplayName mscribe (sandbox test)" "$APP/Contents/Info.plist"

say "Signing with the App Store entitlements"
codesign --force --options runtime --timestamp=none \
    --entitlements assets/macos/mscribe.entitlements \
    --sign "$IDENTITY" "$APP"
codesign --verify --strict "$APP"
codesign -d --entitlements - --xml "$APP" 2>/dev/null | plutil -p - | sed 's/^/    /'

say "Opening $APP"
open -n "$APP"
