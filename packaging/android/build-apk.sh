#!/usr/bin/env bash
# Build the RustyAmp Android APK (NativeActivity; no Gradle), or the Google Play app bundle.
#
#   packaging/android/build-apk.sh [--debug] [ABI...]      ABIs: arm64-v8a (default), x86_64
#   packaging/android/build-apk.sh --bundle [ABI...]       Play .aab (cargo feature "store")
#
# Needs: ANDROID_HOME (SDK with build-tools and a platform), ANDROID_NDK_HOME, cargo-ndk, a JDK, and the
# Rust targets aarch64-linux-android / x86_64-linux-android.
# Signing: ANDROID_KEYSTORE (path), ANDROID_KEYSTORE_PASSWORD and optionally ANDROID_KEY_ALIAS
# (default "rustyamp"). Without them the APK is signed with the debug key (~/.android/debug.keystore).
# --bundle also needs BUNDLETOOL (path to bundletool-all-<version>.jar) and Java's jarsigner.
# CARGO_FEATURES adds cargo features to the build (--bundle adds "store").
# Output: dist/rustyamp-android-<abi|universal>.apk, or dist/rustyamp-android.aab
set -euo pipefail
cd "$(dirname "$0")/../.."
PROFILE=release
BUNDLE=
FEATURES=${CARGO_FEATURES:-}
if [ "${1:-}" = "--debug" ]; then PROFILE=debug; shift; fi
if [ "${1:-}" = "--bundle" ]; then
  BUNDLE=1; shift
  : "${BUNDLETOOL:?set BUNDLETOOL to bundletool-all-<version>.jar}"
  FEATURES="${FEATURES:+$FEATURES,}store"
fi
ABIS=("$@"); [ ${#ABIS[@]} -eq 0 ] && ABIS=(arm64-v8a)
MIN_SDK=26
TARGET_SDK=35

: "${ANDROID_HOME:?set ANDROID_HOME}"; : "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
BT=$(ls -d "$ANDROID_HOME"/build-tools/* | sort -V | tail -1)
PLATFORM=$(ls -d "$ANDROID_HOME"/platforms/android-* | sort -V | tail -1)
STRIP=$(ls "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/llvm-strip | head -1)

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
IFS=. read -r MA MI PA <<<"${VERSION%%-*}"
VCODE=$((MA * 10000 + MI * 100 + PA))

OUT=target/android-apk; rm -rf "$OUT"; mkdir -p "$OUT/lib" dist
REL=(); [ "$PROFILE" = release ] && REL=(--release)
# ffmpeg/ffprobe programs for video, live TV and streams (SKIP_FFMPEG=1 to leave them out).
if [ -z "${SKIP_FFMPEG:-}" ]; then packaging/android/build-ffmpeg.sh "${ABIS[@]}"; fi
for abi in "${ABIS[@]}"; do
  case $abi in
    arm64-v8a) triple=aarch64-linux-android ;;
    x86_64) triple=x86_64-linux-android ;;
    *) echo "unknown ABI $abi" >&2; exit 1 ;;
  esac
  FEAT=(); [ -n "$FEATURES" ] && FEAT=(--features "$FEATURES")
  cargo ndk -t "$abi" -P "$MIN_SDK" -- rustc --lib ${REL[@]+"${REL[@]}"} ${FEAT[@]+"${FEAT[@]}"} --crate-type cdylib
  mkdir -p "$OUT/lib/$abi"
  "$STRIP" --strip-unneeded -o "$OUT/lib/$abi/librustyamp.so" "target/$triple/$PROFILE/librustyamp.so"
  if [ -z "${SKIP_FFMPEG:-}" ]; then
    # Files under lib/ are installed executable in the native library folder (extractNativeLibs).
    cp target/android-ffmpeg/$abi/ffmpeg "$OUT/lib/$abi/libffmpeg.so"
    cp target/android-ffmpeg/$abi/ffprobe "$OUT/lib/$abi/libffprobe.so"
  fi
done

"$BT/aapt2" compile --dir packaging/android/res -o "$OUT/res.zip"
PROTO=(); [ -n "$BUNDLE" ] && PROTO=(--proto-format) # an app bundle keeps resources as protobuf
"$BT/aapt2" link -o "$OUT/base.apk" -I "$PLATFORM/android.jar" ${PROTO[@]+"${PROTO[@]}"} \
  --manifest packaging/android/AndroidManifest.xml \
  --min-sdk-version "$MIN_SDK" --target-sdk-version "$TARGET_SDK" \
  --version-code "$VCODE" --version-name "$VERSION" "$OUT/res.zip"
# The playback foreground service, RustyAmp's only Java class.
mkdir -p "$OUT/classes"
javac --release 11 -nowarn -classpath "$PLATFORM/android.jar" -d "$OUT/classes" packaging/android/java/io/github/rustyamp/*.java
"$BT/d8" --release --min-api "$MIN_SDK" --lib "$PLATFORM/android.jar" --output "$OUT" $(find "$OUT/classes" -name '*.class')

if [ -n "$BUNDLE" ]; then
  # Module layout: manifest/, dex/, res/, resources.pb, lib/. bundletool must not store the native
  # libraries uncompressed for in-place loading: ffmpeg and ffprobe have to be extracted to be run.
  MOD=$OUT/module; mkdir -p "$MOD/manifest" "$MOD/dex"
  (cd "$MOD" && unzip -q ../base.apk)
  mv "$MOD/AndroidManifest.xml" "$MOD/manifest/"
  cp "$OUT/classes.dex" "$MOD/dex/"
  cp -R "$OUT/lib" "$MOD/lib"
  (cd "$MOD" && zip -q -r ../base-module.zip .)
  printf '{"optimizations":{"uncompressNativeLibraries":{"enabled":false}}}\n' >"$OUT/BundleConfig.json"
  AAB=dist/rustyamp-android.aab; rm -f "$AAB"
  java -jar "$BUNDLETOOL" build-bundle --modules="$OUT/base-module.zip" --config="$OUT/BundleConfig.json" --output="$AAB"
fi

if [ -z "$BUNDLE" ]; then
  # Native libraries are extracted at install time (extractNativeLibs="true"), so they can be
  # compressed; ffmpeg and ffprobe must be real files to be run.
  (cd "$OUT" && zip -q -r base.apk lib classes.dex)
  "$BT/zipalign" -f -P 16 4 "$OUT/base.apk" "$OUT/aligned.apk"
fi

if [ -n "${ANDROID_KEYSTORE:-}" ]; then
  KS=$ANDROID_KEYSTORE; ALIAS=${ANDROID_KEY_ALIAS:-rustyamp}; PASS=${ANDROID_KEYSTORE_PASSWORD:?set ANDROID_KEYSTORE_PASSWORD}
else
  KS=$HOME/.android/debug.keystore; ALIAS=androiddebugkey; PASS=android
  if [ ! -f "$KS" ]; then
    mkdir -p "$(dirname "$KS")"
    keytool -genkeypair -keystore "$KS" -storepass android -keypass android -alias androiddebugkey \
      -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=Android Debug,O=Android,C=US" >/dev/null
  fi
  echo "note: signing with the debug key" >&2
fi
if [ -n "$BUNDLE" ]; then
  # Signed with the upload key; Google Play re-signs the APKs it serves (Play App Signing).
  jarsigner -keystore "$KS" -storepass "$PASS" -keypass "$PASS" -sigalg SHA256withRSA -digestalg SHA-256 "$AAB" "$ALIAS" >/dev/null
  jarsigner -verify "$AAB" >/dev/null
  echo "$AAB ($VERSION, versionCode $VCODE, ${ABIS[*]})"
  exit 0
fi
NAME=universal; [ ${#ABIS[@]} -eq 1 ] && NAME=${ABIS[0]/-v8a/}
APK=dist/rustyamp-android-$NAME.apk
"$BT/apksigner" sign --ks "$KS" --ks-key-alias "$ALIAS" --ks-pass "pass:$PASS" --key-pass "pass:$PASS" --out "$APK" "$OUT/aligned.apk"
"$BT/apksigner" verify "$APK"
echo "$APK ($VERSION, versionCode $VCODE)"
