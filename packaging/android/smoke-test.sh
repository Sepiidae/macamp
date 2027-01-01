#!/usr/bin/env bash
# Install a RustyAmp APK on a running emulator or device, launch it and check it stays up.
#
#   packaging/android/smoke-test.sh dist/rustyamp-android-x86_64.apk
#
# SMOKE_LAUNCHES=n launches it n times (force-stopping in between): each launch from the
# portrait launcher rotates into the landscape-only app, which used to freeze it now and then.
# SMOKE_A11Y=1 also checks that TalkBack can see the controls.
# Leaves a screenshot, the logcat and (on failure) thread stacks in target/android-smoke
# (SMOKE_OUT to change).
set -euo pipefail
APK=${1:?usage: smoke-test.sh APK}
PKG=io.github.rustyamp
OUT=${SMOKE_OUT:-target/android-smoke}
WAIT=${SMOKE_WAIT:-25}
LAUNCHES=${SMOKE_LAUNCHES:-1}
mkdir -p "$OUT"

adb wait-for-device
adb install -r -g "$APK" # -g grants the media permissions, so no dialog covers the app

pid=
# Save every thread's native and Java stack so a hang shows where it is stuck.
dump_stacks() {
  [ -n "$pid" ] || return 0
  { adb shell debuggerd -b "$pid" || { adb root >/dev/null && sleep 3 && adb shell debuggerd -b "$pid"; }; } >"$OUT/stacks.txt" 2>&1 || true
  adb shell debuggerd -j "$pid" >"$OUT/java-stacks.txt" 2>&1 || true
  grep -E -A12 '^"|^ *---- pid|name: ' "$OUT/stacks.txt" | head -n 200 || true
}
fail() {
  echo "::error::launch $n: $1"
  dump_stacks
  exit 1
}

check_a11y() {
  [ "${SMOKE_A11Y:-}" = 1 ] || return 0
  # The accessibility tree, read the way an accessibility service does.
  # AccessKit builds the tree on the first query and sends it a frame later (TalkBack is told when
  # it arrives), so a one-off dump can see only the empty host view: try a few times.
  for _ in 1 2 3 4 5; do
    adb shell uiautomator dump /sdcard/ui.xml >/dev/null 2>&1 || true
    adb shell cat /sdcard/ui.xml >"$OUT/ui.xml" 2>/dev/null || true
    grep -q '"Shuffle"' "$OUT/ui.xml" && break
    sleep 2
  done
  for name in Shuffle Equalizer Playlist Skins; do
    if ! grep -q "\"$name\"" "$OUT/ui.xml"; then
      echo "::error::the accessibility tree has no \"$name\" control (see ui.xml)"
      head -c 2000 "$OUT/ui.xml"; echo
      adb logcat -d >"$OUT/logcat-a11y.txt" || true
      pid=$(adb shell pidof "$PKG" | tr -d '\r' || true); fail "TalkBack can't see the controls"
    fi
  done
  echo "Accessibility tree: $(grep -o '<node ' "$OUT/ui.xml" | wc -l | tr -d ' ') nodes"
}

for n in $(seq 1 "$LAUNCHES"); do
  adb shell am force-stop "$PKG"
  sleep 3 # back to the launcher (portrait)
  adb logcat -c
  adb shell am start -W -n "$PKG/android.app.NativeActivity"
  if [ "$n" = 1 ]; then sleep "$WAIT"; else sleep 20; fi
  adb exec-out screencap -p >"$OUT/screen.png" || true
  adb logcat -d >"$OUT/logcat.txt" || true
  adb shell dumpsys window >"$OUT/window.txt" || true
  grep -F "activity destroyed; saving and exiting" "$OUT/logcat.txt" || true

  pid=$(adb shell pidof "$PKG" | tr -d '\r' || true)
  if [ -z "$pid" ]; then
    grep -E -A20 "FATAL EXCEPTION|Fatal signal|$PKG" "$OUT/logcat.txt" | tail -n 120 || true
    fail "RustyAmp is not running after launch"
  fi
  if grep -E "Fatal signal|FATAL EXCEPTION|ANR in $PKG" "$OUT/logcat.txt" | grep -F -e "$PKG" -e "pid $pid" ; then
    fail "RustyAmp crashed or stopped responding"
  fi
  if ! grep -E "mCurrentFocus.*$PKG" "$OUT/window.txt" >/dev/null; then
    grep -E "mCurrentFocus|mFocusedApp" "$OUT/window.txt" || true
    fail "RustyAmp's window doesn't have focus (a dialog or another app is in front, or it froze)"
  fi
  echo "launch $n: RustyAmp is running (pid $pid) and its window has focus"
done

check_a11y

# Destroying the activity (Back, a relaunch) used to freeze the app. Starting it with
# NEW_TASK|CLEAR_TASK finishes the running activity and starts a new one: RustyAmp should save,
# exit and come back in a fresh process.
n=destroy
adb logcat -c
adb shell am start -W -f 0x10008000 -n "$PKG/android.app.NativeActivity"
sleep 25
adb logcat -d >"$OUT/logcat-destroy.txt" || true
adb shell dumpsys window >"$OUT/window.txt" || true
pid=$(adb shell pidof "$PKG" | tr -d '\r' || true)
grep -F "activity destroyed; saving and exiting" "$OUT/logcat-destroy.txt" || fail "RustyAmp didn't exit when its activity was destroyed"
if grep -E "ANR in $PKG" "$OUT/logcat-destroy.txt"; then fail "RustyAmp stopped responding when destroyed"; fi
[ -n "$pid" ] || fail "RustyAmp didn't start again after being destroyed"
grep -E "mCurrentFocus.*$PKG" "$OUT/window.txt" >/dev/null || fail "RustyAmp's window doesn't have focus after being destroyed"
sleep 15
adb logcat -d >"$OUT/logcat-destroy.txt" || true
adb shell dumpsys window >"$OUT/window.txt" || true
pid2=$(adb shell pidof "$PKG" | tr -d '\r' || true)
[ "$pid2" = "$pid" ] || { pid=$pid2; fail "RustyAmp didn't stay up after restarting (pid $pid, then '$pid2')"; }
grep -E "mCurrentFocus.*$PKG" "$OUT/window.txt" >/dev/null || fail "RustyAmp lost focus after restarting"
echo "destroy: RustyAmp exited cleanly and started again (pid $pid)"
check_a11y
sleep 5
pid2=$(adb shell pidof "$PKG" | tr -d '\r' || true)
[ "$pid2" = "$pid" ] || { adb logcat -d >"$OUT/logcat-a11y.txt" || true; fail "RustyAmp stopped after TalkBack read it (pid $pid, then '$pid2')"; }
