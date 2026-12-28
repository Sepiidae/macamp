#!/usr/bin/env bash
# Regenerate assets/intro.mp3, RustyAmp's startup clip: make_intro.sh
# Needs docker (for espeak-ng) and ffmpeg.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
WORK="$(mktemp -d)"
docker run --rm -v "$WORK:/out" alpine:3.20 sh -c \
  "apk add -q espeak-ng >/dev/null && espeak-ng -v en-us+m3 -s 150 -p 38 -g 4 -w /out/voice.wav \"Rusty Amp. It really whips the spider's ass.\""
python3 "$ROOT/scripts/intro_mix.py" "$WORK/voice.wav" "$WORK/intro.wav"
ffmpeg -loglevel error -y -i "$WORK/intro.wav" -codec:a libmp3lame -b:a 128k \
  -metadata title="It Really Whips the Spider's Ass" -metadata artist="RustyAmp" \
  -metadata album="RustyAmp" -metadata genre="Intro" "$ROOT/assets/intro.mp3"
rm -rf "$WORK"
echo "$ROOT/assets/intro.mp3"
