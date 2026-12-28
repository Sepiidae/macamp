#!/usr/bin/env bash
# Build MacAmp.app from a compiled binary: bundle.sh <binary> <version> <out-dir>
set -euo pipefail
BIN="$1"; VERSION="$2"; OUT="$3"
APP="$OUT/MacAmp.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/macamp"
cp "$(dirname "$0")/../../assets/icon.icns" "$APP/Contents/Resources/MacAmp.icns"
sed "s/__VERSION__/$VERSION/g" "$(dirname "$0")/Info.plist" > "$APP/Contents/Info.plist"
# Ad-hoc signature so Gatekeeper treats it as a single unit (not notarized).
codesign --force --deep --sign - "$APP" || true
echo "$APP"
