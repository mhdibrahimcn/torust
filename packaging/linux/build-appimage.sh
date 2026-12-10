#!/bin/sh
# Build torust-gui-x86_64.AppImage from a torust-gui binary with linuxdeploy.
# usage: packaging/linux/build-appimage.sh <torust-gui binary> <out.AppImage>
set -eu
bin="$1"; out="$2"
here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# Pinned release + checksum (never the moving `continuous` tag): this binary
# assembles the shipped AppImage.
LD_TAG="1-alpha-20251107-1"
LD_SHA256="c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d"
ld="$work/linuxdeploy-x86_64.AppImage"
curl --proto '=https' --tlsv1.2 -fsSL -o "$ld" \
    "https://github.com/linuxdeploy/linuxdeploy/releases/download/${LD_TAG}/linuxdeploy-x86_64.AppImage"
echo "${LD_SHA256}  $ld" | sha256sum -c -
chmod +x "$ld"

appdir="$work/AppDir"
mkdir -p "$appdir/usr/bin"
cp "$bin" "$appdir/usr/bin/torust-gui"
chmod 755 "$appdir/usr/bin/torust-gui"

# No FUSE on CI runners: run linuxdeploy extracted.
export APPIMAGE_EXTRACT_AND_RUN=1
export ARCH=x86_64
export LDAI_OUTPUT="$out"
export OUTPUT="$out"
"$ld" --appdir "$appdir" \
    --executable "$appdir/usr/bin/torust-gui" \
    --desktop-file "$here/torust.desktop" \
    --icon-file "$here/torust.png" \
    --output appimage
test -f "$out"
chmod +x "$out"
echo "built $out"
