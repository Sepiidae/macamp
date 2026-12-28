#!/usr/bin/env bash
# Build an installer package from MacAmp.app: pkg.sh <MacAmp.app> <version> <out.pkg>
# Installs to /Applications and links /usr/local/bin/macamp for the CLI and MCP server.
set -euo pipefail
APP="$1"; VERSION="$2"; OUT="$3"
HERE="$(cd "$(dirname "$0")" && pwd)"
WORK="$(mktemp -d)"
mkdir -p "$WORK/root/Applications"
ditto --norsrc --noextattr --noqtn "$APP" "$WORK/root/Applications/MacAmp.app"
pkgbuild --root "$WORK/root" \
  --identifier io.github.macamp \
  --version "$VERSION" \
  --install-location / \
  --scripts "$HERE/scripts" \
  "$WORK/MacAmp-component.pkg"
productbuild --package "$WORK/MacAmp-component.pkg" "$OUT"
rm -rf "$WORK"
echo "$OUT"
