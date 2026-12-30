#!/usr/bin/env bash
# Cross-compile the ffmpeg and ffprobe programs for Android with the NDK.
#
#   packaging/android/build-ffmpeg.sh [ABI...]        ABIs: arm64-v8a (default), x86_64
#
# The APK ships them as lib/<abi>/libffmpeg.so and libffprobe.so: Android installs files under
# lib/ into the app's native library directory with execute permission, which is where RustyAmp
# looks for them (RUSTYAMP_TOOLS_DIR). Output: target/android-ffmpeg/<abi>/{ffmpeg,ffprobe}.
#
# The build is LGPL-only (no --enable-gpl, no external libraries). No TLS library, so https://
# inputs aren't supported; LAN sources (HDHomeRun, DLNA) and http:// streams are.
set -euo pipefail
cd "$(dirname "$0")/../.."
VERSION=9.1
SHA256=1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433
API=26
ABIS=("$@"); [ ${#ABIS[@]} -eq 0 ] && ABIS=(arm64-v8a)
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME}"
TC=$(ls -d "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/* | head -1)

WORK=target/android-ffmpeg
mkdir -p "$WORK"
TARBALL=$WORK/ffmpeg-$VERSION.tar.xz
if [ ! -f "$TARBALL" ]; then
  curl -fsSL -o "$TARBALL.part" "https://ffmpeg.org/releases/ffmpeg-$VERSION.tar.xz"
  mv "$TARBALL.part" "$TARBALL"
fi
if command -v sha256sum >/dev/null; then sum=$(sha256sum "$TARBALL" | cut -d' ' -f1); else sum=$(shasum -a 256 "$TARBALL" | cut -d' ' -f1); fi
[ "$sum" = "$SHA256" ] || { echo "checksum mismatch for $TARBALL" >&2; exit 1; }

for abi in "${ABIS[@]}"; do
  case $abi in
    arm64-v8a) arch=aarch64; triple=aarch64-linux-android; cpu=armv8-a ;;
    x86_64) arch=x86_64; triple=x86_64-linux-android; cpu=x86-64 ;;
    *) echo "unknown ABI $abi" >&2; exit 1 ;;
  esac
  out=$WORK/$abi
  if [ -x "$out/ffmpeg" ] && [ -x "$out/ffprobe" ] && [ "$(cat "$out/.version" 2>/dev/null)" = "$VERSION" ]; then
    echo "ffmpeg $VERSION for $abi is up to date"; continue
  fi
  src=$WORK/src-$abi
  rm -rf "$src"; mkdir -p "$src"
  tar -xJf "$TARBALL" -C "$src" --strip-components 1
  extra=()
  [ "$arch" = x86_64 ] && extra+=(--disable-asm) # avoids needing nasm on the build machine
  (
    cd "$src"
    ./configure \
      --target-os=android --arch="$arch" --cpu="$cpu" --enable-cross-compile \
      --cc="$TC/bin/${triple}${API}-clang" --cxx="$TC/bin/${triple}${API}-clang++" \
      --ar="$TC/bin/llvm-ar" --nm="$TC/bin/llvm-nm" --ranlib="$TC/bin/llvm-ranlib" \
      --strip="$TC/bin/llvm-strip" --sysroot="$TC/sysroot" \
      --enable-pic --enable-static --disable-shared \
      --disable-doc --disable-debug --disable-ffplay --disable-avdevice \
      --disable-vulkan --disable-mediafoundation --disable-autodetect \
      --enable-network --enable-jni --enable-mediacodec \
      "${extra[@]+"${extra[@]}"}" \
      --extra-ldflags="-Wl,-z,max-page-size=16384" >/dev/null
    make -j"$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)" ffmpeg ffprobe >/dev/null
  )
  mkdir -p "$out"
  "$TC/bin/llvm-strip" -o "$out/ffmpeg" "$src/ffmpeg"
  "$TC/bin/llvm-strip" -o "$out/ffprobe" "$src/ffprobe"
  echo "$VERSION" > "$out/.version"
  rm -rf "$src"
  echo "built ffmpeg $VERSION for $abi"
done
