#!/bin/sh
# Copy the shared source into each browser target and zip them into dist/.
#   sh extension/build.sh            # build chrome + firefox
#   sh extension/build.sh chrome     # one target
# Each target keeps only its manifest.json in git; everything else comes from src/.
set -eu

here=$(cd "$(dirname "$0")" && pwd)
src="$here/src"
dist="$here/dist"
targets=${*:-chrome firefox}

command -v zip >/dev/null 2>&1 || { echo "build.sh: zip not found" >&2; exit 1; }
mkdir -p "$dist"

for t in $targets; do
  dir="$here/$t"
  [ -f "$dir/manifest.json" ] || { echo "build.sh: no $t/manifest.json" >&2; exit 1; }

  # Clear old copies, keep the manifest.
  find "$dir" -mindepth 1 ! -name manifest.json -exec rm -rf {} + 2>/dev/null || true
  cp -R "$src"/. "$dir"/

  version=$(sed -n 's/^[[:space:]]*"version":[[:space:]]*"\([^"]*\)".*/\1/p' "$dir/manifest.json" | head -n 1)
  out="$dist/torust-$t-$version.zip"
  rm -f "$out"
  (cd "$dir" && zip -qr -X "$out" . -x '.*' -x '*/.*')
  echo "built $t -> ${out#"$here"/}"
done
