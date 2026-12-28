#!/usr/bin/env bash
# Build a drag-to-install disk image: dmg.sh <RustyAmp.app> <out.dmg>
# The image holds RustyAmp.app and a link to /Applications to drop it on.
set -euo pipefail
APP="$1"; OUT="$2"
WORK="$(mktemp -d)"
STAGE="$WORK/RustyAmp"
mkdir -p "$STAGE"
ditto --norsrc --noextattr --noqtn "$APP" "$STAGE/RustyAmp.app"
ln -s /Applications "$STAGE/Applications"
rm -f "$OUT"
hdiutil create -volname RustyAmp -srcfolder "$STAGE" -fs HFS+ -format UDZO -imagekey zlib-level=9 -ov "$OUT" >/dev/null
rm -rf "$WORK"
echo "$OUT"
