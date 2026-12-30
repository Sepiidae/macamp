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
if [ -z "$pid" ]; then
  echo "::error::RustyAmp is not running $WAIT s after launch"
  grep -E -A20 "FATAL EXCEPTION|Fatal signal|$PKG" "$OUT/logcat.txt" | tail -n 120 || true
  exit 1
fi
if grep -E "Fatal signal|FATAL EXCEPTION|ANR in $PKG" "$OUT/logcat.txt" | grep -F -e "$PKG" -e "pid $pid" ; then
  echo "::error::RustyAmp crashed or stopped responding"
  exit 1
fi
if ! grep -E "mCurrentFocus.*$PKG" "$OUT/window.txt" >/dev/null; then
  echo "::error::RustyAmp's window doesn't have focus (a dialog or another app is in front)"
  grep -E "mCurrentFocus|mFocusedApp" "$OUT/window.txt" || true
  exit 1
fi
echo "RustyAmp is running (pid $pid) and its window has focus"
