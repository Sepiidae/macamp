#!/usr/bin/env python3
"""Write latest.json, the update manifest the app checks.

    manifest.py <version> <dist-dir> <download-base-url> [notes-file] > latest.json

Keys match update::platform_key() in src/update.rs.
"""
import datetime, hashlib, json, os, sys

version, dist, base = sys.argv[1], sys.argv[2], sys.argv[3].rstrip("/")
notes = open(sys.argv[4]).read() if len(sys.argv) > 4 and os.path.exists(sys.argv[4]) else ""

ASSETS = {
    "windows-x86_64-msi": "rustyamp-windows-x86_64.msi",
    "macos-aarch64-dmg": "rustyamp-macos-arm64.dmg",
    "macos-x86_64-dmg": "rustyamp-macos-x86_64.dmg",
    "linux-x86_64-deb": "rustyamp-linux-x86_64.deb",
    "linux-x86_64-rpm": "rustyamp-el9-x86_64.rpm",
    "linux-x86_64-tar": "rustyamp-linux-x86_64.tar.gz",
    "android-aarch64-apk": "rustyamp-android-arm64.apk",
    "android-x86_64-apk": "rustyamp-android-x86_64.apk",
}

def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()

platforms = {}
for key, name in ASSETS.items():
    path = os.path.join(dist, name)
    if os.path.exists(path):
        platforms[key] = {"url": f"{base}/{name}", "sha256": sha256(path)}
    else:
        print(f"manifest: {name} missing, {key} left out", file=sys.stderr)

json.dump({
    "version": version.lstrip("v"),
    "notes": notes,
    "pub_date": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
    "platforms": platforms,
}, sys.stdout, indent=2)
print()
