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
sed "s/__VERSION__/${version}/g" "$here/Info.plist" > "$app/Contents/Info.plist"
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

# Ad-hoc signature so Apple Silicon will launch it (not notarized).
codesign --force --deep --sign - "$app"

ln -s /Applications "$work/dmg/Applications"
rm -f "$out"
hdiutil create -volname "torust" -srcfolder "$work/dmg" -ov -format UDZO "$out"
echo "built $out"
