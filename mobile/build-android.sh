#!/usr/bin/env bash
# Cross-compile torust-mobile for Android and generate the Kotlin bindings.
# Run on the Linux build box (needs rustup Android targets, cargo-ndk, NDK).
#
#   mobile/build-android.sh [out-dir]        (default: mobile/out)
#
# Produces <out>/jniLibs/<abi>/libtorust_mobile.so and <out>/kotlin/.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="${1:-mobile/out}"
API="${ANDROID_API:-26}"
ABIS=(${ABIS:-arm64-v8a armeabi-v7a x86_64})

if [ -z "${ANDROID_NDK_HOME:-}" ] && [ -n "${ANDROID_HOME:-}" ]; then
  ANDROID_NDK_HOME="$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)"
  export ANDROID_NDK_HOME
fi

targs=()
for a in "${ABIS[@]}"; do targs+=(-t "$a"); done
cargo ndk "${targs[@]}" -P "$API" -o "$OUT/jniLibs" build --release -p torust-mobile --lib

# Bindings come from the library's embedded metadata. The release .so files
# are stripped, so read it from an unstripped host build of the same code.
cargo build -p torust-mobile --lib
lib="target/debug/libtorust_mobile.so"
[ -f "$lib" ] || lib="target/debug/libtorust_mobile.dylib"
rm -rf "$OUT/kotlin"
cargo run -p torust-mobile --features bindgen --bin uniffi-bindgen -- \
  generate --library "$lib" --language kotlin --out-dir "$OUT/kotlin" --no-format

ls -l "$OUT"/jniLibs/*/libtorust_mobile.so
find "$OUT/kotlin" -name '*.kt'
