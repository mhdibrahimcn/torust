#!/bin/sh
# Build torust.app + an unsigned .dmg from a torust-gui binary.
# usage: packaging/macos/build-dmg.sh <torust-gui binary> <version> <out.dmg>
set -eu
bin="$1"; version="$2"; out="$3"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

app="$work/dmg/torust.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/torust-gui"
chmod 755 "$app/Contents/MacOS/torust-gui"
case "$version" in
    "" | *[!0-9A-Za-z.-]*) echo "build-dmg: bad version '$version'" >&2; exit 1 ;;
esac
# CFBundleVersion must be numeric dotted (0.2.0-rc.1 -> 0.2.0); the short
# version string keeps the full tag.
build_version="${version%%-*}"
case "$build_version" in
    [0-9]*) ;;
    *) echo "build-dmg: version '$version' has no numeric part" >&2; exit 1 ;;
esac
sed -e "s/__BUILD_VERSION__/${build_version}/g" -e "s/__VERSION__/${version}/g" \
    "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
printf 'APPL????' > "$app/Contents/PkgInfo"

icns="$here/torust.icns"
if [ ! -f "$icns" ]; then
    # Fallback: build the .icns from the committed 1024 PNG.
    set_dir="$work/torust.iconset"
    mkdir -p "$set_dir"
    for s in 16 32 128 256 512; do
        sips -z "$s" "$s" "$here/../icon-1024.png" --out "$set_dir/icon_${s}x${s}.png" >/dev/null
        d=$((s * 2))
        sips -z "$d" "$d" "$here/../icon-1024.png" --out "$set_dir/icon_${s}x${s}@2x.png" >/dev/null
    done
    icns="$work/torust.icns"
    iconutil -c icns "$set_dir" -o "$icns"
fi
cp "$icns" "$app/Contents/Resources/torust.icns"

# The unpacked browser extension, ready to load (Integration panel, "Reveal").
ext="$here/../../extension"
if [ -d "$ext/src" ]; then
    for t in chrome firefox; do
        mkdir -p "$app/Contents/Resources/extension/$t"
        cp -R "$ext/src/." "$app/Contents/Resources/extension/$t/"
        cp "$ext/$t/manifest.json" "$app/Contents/Resources/extension/$t/manifest.json"
    done
fi

# Ad-hoc signature so Apple Silicon will launch it (not notarized).
codesign --force --deep --sign - "$app"

ln -s /Applications "$work/dmg/Applications"
rm -f "$out"
hdiutil create -volname "torust" -srcfolder "$work/dmg" -ov -format UDZO "$out"
echo "built $out"
