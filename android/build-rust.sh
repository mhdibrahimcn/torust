#!/usr/bin/env bash
# Build the Rust engine (crate torust-mobile) for Android and drop it into the app:
#   android/app/src/main/jniLibs/<abi>/libtorust_mobile.so   (gitignored)
#   android/app/src/main/java/dev/mhdibrahimcn/torust/ffi/torust.kt  (UniFFI Kotlin, committed)
#
# Where it runs:
#   - On a box with cargo-ndk + the Android NDK (the Linux build box): builds in place.
#   - Anywhere else (e.g. a Mac): rsyncs the repo to $RUST_HOST (default `conceptmates`),
#     builds there and copies the results back. Never cross-compiles on the Mac.
#
#   android/build-rust.sh                 # all ABIs: arm64-v8a armeabi-v7a x86_64
#   ABIS="x86_64" android/build-rust.sh   # emulator only (faster)
#   RUST_HOST=otherbox REMOTE_DIR=~/x android/build-rust.sh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/android/app/src/main"
ABIS="${ABIS:-arm64-v8a armeabi-v7a x86_64}"
RUST_HOST="${RUST_HOST:-conceptmates}"
REMOTE_DIR="${REMOTE_DIR:-mhd_ibrahim/remote-build/torust-android/android-integ}"

install_outputs() { # <out-dir>
  local out="$1"
  rm -rf "$APP/jniLibs"
  mkdir -p "$APP/jniLibs" "$APP/java/dev/mhdibrahimcn/torust/ffi"
  cp -R "$out/jniLibs/." "$APP/jniLibs/"
  cp "$out/kotlin/dev/mhdibrahimcn/torust/ffi/torust.kt" "$APP/java/dev/mhdibrahimcn/torust/ffi/torust.kt"
  find "$APP/jniLibs" -name '*.so' -exec ls -l {} \;
}

local_build() {
  # Rust toolchain layout on the build box (harmless elsewhere).
  [ -f "$HOME/mhd_ibrahim/sdk/cargo/env" ] && {
    export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/mhd_ibrahim/sdk/rustup}" CARGO_HOME="${CARGO_HOME:-$HOME/mhd_ibrahim/sdk/cargo}"
    # shellcheck disable=SC1091
    . "$CARGO_HOME/env"
  }
  [ -z "${ANDROID_HOME:-}" ] && [ -d "$HOME/mhd_ibrahim/sdk/android" ] && export ANDROID_HOME="$HOME/mhd_ibrahim/sdk/android"
  local out="$ROOT/mobile/out"
  ABIS="$ABIS" "$ROOT/mobile/build-android.sh" "$out"
  install_outputs "$out"
}

if command -v cargo-ndk >/dev/null 2>&1 || [ -x "$HOME/mhd_ibrahim/sdk/cargo/bin/cargo-ndk" ]; then
  if [ "$(uname)" != "Darwin" ]; then local_build; exit 0; fi
fi

echo "building on $RUST_HOST:$REMOTE_DIR"
rsync -az --delete --exclude /target --exclude target/ --exclude .gradle/ --exclude build/ --exclude mobile/out/ \
  --exclude .git/ --exclude 'android/app/src/main/jniLibs/' "$ROOT/" "$RUST_HOST:$REMOTE_DIR/"
ssh "$RUST_HOST" "bash -lc 'cd $REMOTE_DIR && ABIS=\"$ABIS\" android/build-rust.sh'"
rsync -az --delete "$RUST_HOST:$REMOTE_DIR/mobile/out/" "$ROOT/mobile/out/"
install_outputs "$ROOT/mobile/out"
