#!/usr/bin/env bash
# Install a RustyAmp APK on a running emulator or device, launch it and check it stays up.
#
#   packaging/android/smoke-test.sh dist/rustyamp-android-x86_64.apk
#
# Leaves a screenshot and the logcat in target/android-smoke (SMOKE_OUT to change).
set -euo pipefail
APK=${1:?usage: smoke-test.sh APK}
PKG=io.github.rustyamp
OUT=${SMOKE_OUT:-target/android-smoke}
mkdir -p "$OUT"

adb wait-for-device
adb install -r -g "$APK" # -g grants the media permissions, so no dialog covers the app
adb logcat -c
adb shell am start -W -n "$PKG/android.app.NativeActivity"
WAIT=${SMOKE_WAIT:-25}
sleep "$WAIT"
adb exec-out screencap -p >"$OUT/screen.png" || true
adb logcat -d >"$OUT/logcat.txt" || true
adb shell dumpsys window >"$OUT/window.txt" || true

pid=$(adb shell pidof "$PKG" | tr -d '\r' || true)
# On failure, save every thread's native and Java stack so a hang shows where it is stuck.
dump_stacks() {
  [ -n "$pid" ] || return 0
  { adb shell debuggerd -b "$pid" || { adb root >/dev/null && sleep 3 && adb shell debuggerd -b "$pid"; }; } >"$OUT/stacks.txt" 2>&1 || true
  adb shell debuggerd -j "$pid" >"$OUT/java-stacks.txt" 2>&1 || true
  grep -E -A12 '^"|^ *---- pid|name: ' "$OUT/stacks.txt" | head -n 200 || true
}
if [ -z "$pid" ]; then
  echo "::error::RustyAmp is not running $WAIT s after launch"
  grep -E -A20 "FATAL EXCEPTION|Fatal signal|$PKG" "$OUT/logcat.txt" | tail -n 120 || true
  exit 1
fi
if grep -E "Fatal signal|FATAL EXCEPTION|ANR in $PKG" "$OUT/logcat.txt" | grep -F -e "$PKG" -e "pid $pid" ; then
  echo "::error::RustyAmp crashed or stopped responding"
  dump_stacks
  exit 1
fi
if ! grep -E "mCurrentFocus.*$PKG" "$OUT/window.txt" >/dev/null; then
  echo "::error::RustyAmp's window doesn't have focus (a dialog or another app is in front)"
  grep -E "mCurrentFocus|mFocusedApp" "$OUT/window.txt" || true
  dump_stacks
  exit 1
fi
# SMOKE_A11Y=1: TalkBack sees the controls (AccessKit's tree, read the way an accessibility
# service does).
if [ "${SMOKE_A11Y:-}" = 1 ]; then
  adb shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true
  adb shell cat /sdcard/ui.xml >"$OUT/ui.xml" 2>/dev/null || true
  for name in Shuffle Equalizer Playlist Skins; do
    if ! grep -q "\"$name\"" "$OUT/ui.xml"; then
      echo "::error::the accessibility tree has no \"$name\" control (see ui.xml)"
      head -c 2000 "$OUT/ui.xml"; echo
      exit 1
    fi
  done
  echo "Accessibility tree: $(grep -o '<node ' "$OUT/ui.xml" | wc -l | tr -d ' ') nodes"
fi
echo "RustyAmp is running (pid $pid) and its window has focus"
