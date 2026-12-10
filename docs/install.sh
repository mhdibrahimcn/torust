#!/bin/sh
# torust installer: installs the torust terminal app (not the desktop app).
#
#   curl -fsSL https://mhdibrahimcn.github.io/torust/install.sh | sh
#
# Environment:
#   TORUST_VERSION      release tag to install, e.g. v0.1.0 (default: latest)
#   TORUST_INSTALL_DIR  install directory (default: $HOME/.local/bin)
#   TORUST_DRY_RUN=1    print what would happen, download nothing, write nothing
#   TORUST_DOWNLOAD_BASE  override the asset base URL (mirrors / testing;
#                         https:// or file://; file:// needs curl)
#
# No telemetry. Talks only to github.com / api.github.com (or your override).
set -eu

REPO="mhdibrahimcn/torust"
BIN="torust"

say() { printf 'torust: %s\n' "$*"; }
err() { printf 'torust: error: %s\n' "$*" >&2; exit 1; }

DRY_RUN="${TORUST_DRY_RUN:-0}"
INSTALL_DIR="${TORUST_INSTALL_DIR:-${HOME:?HOME is not set}/.local/bin}"

# ---- downloader --------------------------------------------------------------
if command -v curl >/dev/null 2>&1; then
    DL=curl
elif command -v wget >/dev/null 2>&1; then
    DL=wget
else
    err "need curl or wget to download torust"
fi

# fetch URL DEST   (DEST "-" = stdout)
fetch() {
    if [ "$DL" = curl ]; then
        curl --proto '=https,file' --tlsv1.2 -fsSL "$1" -o "$2"
    else
        wget --https-only --secure-protocol=TLSv1_2 -q -O "$2" "$1"
    fi
}

# ---- platform ----------------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"

case "$os" in
    Darwin) os_part="apple-darwin" ;;
    Linux) os_part="unknown-linux-gnu" ;;
    MINGW* | MSYS* | CYGWIN* | Windows_NT)
        say "Windows detected. This script installs on macOS and Linux only."
        say "Download torust-x86_64-pc-windows-msvc.zip from:"
        say "  https://github.com/${REPO}/releases/latest"
        exit 1
        ;;
    *) err "unsupported OS: $os (supported: macOS, Linux; see https://github.com/${REPO}/releases)" ;;
esac

case "$arch" in
    x86_64 | amd64) arch_part="x86_64" ;;
    arm64 | aarch64) arch_part="aarch64" ;;
    *) err "unsupported CPU architecture: $arch (supported: x86_64, arm64/aarch64)" ;;
esac

# An x86_64 shell under Rosetta on Apple Silicon: prefer the native build.
if [ "$os" = Darwin ] && [ "$arch_part" = x86_64 ]; then
    if [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then
        arch_part="aarch64"
    fi
fi

# Linux builds are glibc (built on Ubuntu 22.04): need glibc >= 2.35, no musl.
MIN_GLIBC="2.35"
libc_problem=""
if [ "$os" = Linux ]; then
    if ldd --version 2>&1 | grep -qi musl; then
        libc_problem="this Linux uses musl libc (e.g. Alpine); torust release builds need glibc ${MIN_GLIBC}+. Build from source: cargo install --git https://github.com/${REPO} torust"
    else
        glibc="$(getconf GNU_LIBC_VERSION 2>/dev/null | awk '{print $2}')"
        [ -n "$glibc" ] || glibc="$(ldd --version 2>/dev/null | head -n 1 | awk '{print $NF}')"
        case "$glibc" in
            [0-9]*.[0-9]*)
                g_major="${glibc%%.*}"; g_minor="${glibc#*.}"; g_minor="${g_minor%%[!0-9]*}"
                m_major="${MIN_GLIBC%%.*}"; m_minor="${MIN_GLIBC#*.}"
                if [ "$g_major" -lt "$m_major" ] ||
                    { [ "$g_major" -eq "$m_major" ] && [ "$g_minor" -lt "$m_minor" ]; }; then
                    libc_problem="glibc ${glibc} is too old; torust release builds need glibc ${MIN_GLIBC}+ (Ubuntu 22.04, Debian 12, RHEL 10 or newer). Build from source: cargo install --git https://github.com/${REPO} torust"
                fi
                ;;
        esac
    fi
fi

target="${arch_part}-${os_part}"
asset="${BIN}-${target}.tar.gz"

# ---- version -----------------------------------------------------------------
version="${TORUST_VERSION:-}"
if [ -z "$version" ]; then
    api="https://api.github.com/repos/${REPO}/releases/latest"
    json="$(fetch "$api" - 2>/dev/null)" || json=""
    version="$(printf '%s\n' "$json" |
        sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -z "$version" ]; then
        if [ "$DRY_RUN" = 1 ]; then
            version="<latest: lookup failed>"
        else
            err "could not get the latest release from $api (no release published, no network, or API rate limit). Set TORUST_VERSION=vX.Y.Z to skip this lookup."
        fi
    fi
fi
case "$version" in
    v* | "<latest"*) ;;
    *) version="v${version}" ;;
esac

base="${TORUST_DOWNLOAD_BASE:-https://github.com/${REPO}/releases/download/${version}}"
case "$base" in
    https://* | file://*) ;;
    *) err "TORUST_DOWNLOAD_BASE must start with https:// or file:// (got: $base)" ;;
esac
asset_url="${base}/${asset}"
sums_url="${base}/SHA256SUMS"

# ---- checksum tool -----------------------------------------------------------
if command -v sha256sum >/dev/null 2>&1; then
    sha256() { sha256sum "$1" | awk '{print $1}'; }
elif command -v shasum >/dev/null 2>&1; then
    sha256() { shasum -a 256 "$1" | awk '{print $1}'; }
else
    err "need sha256sum or shasum to verify the download"
fi

on_path=0
case ":${PATH:-}:" in
    *":${INSTALL_DIR}:"*) on_path=1 ;;
esac

if [ "$DRY_RUN" = 1 ]; then
    say "dry run, nothing will be downloaded or written"
    say "platform:    ${os} ${arch} -> ${target}"
    say "version:     ${version}"
    say "downloader:  ${DL}"
    say "download:    ${asset_url}"
    say "checksums:   ${sums_url}"
    say "install to:  ${INSTALL_DIR}/${BIN}"
    [ -z "$libc_problem" ] || say "blocked:     $libc_problem"
    [ "$on_path" = 1 ] || say "note:        ${INSTALL_DIR} is not on your PATH"
    exit 0
fi

[ -z "$libc_problem" ] || err "$libc_problem"

# ---- download + verify -------------------------------------------------------
tmp="$(mktemp -d 2>/dev/null || mktemp -d -t torust)"
staged="$INSTALL_DIR/${BIN}.tmp.$$"
trap 'rm -rf "$tmp"; rm -f "$staged"' EXIT
trap 'exit 130' INT TERM

say "installing torust ${version} for ${target}"
fetch "$asset_url" "$tmp/$asset" ||
    err "download failed: $asset_url (is ${version} published with a ${target} build?)"
fetch "$sums_url" "$tmp/SHA256SUMS" ||
    err "download failed: $sums_url"

expected="$(awk -v f="$asset" '{n=$2; sub(/^\*/, "", n); if (n == f) {print $1; exit}}' "$tmp/SHA256SUMS")"
[ -n "$expected" ] || err "SHA256SUMS has no entry for $asset"
actual="$(sha256 "$tmp/$asset")"
[ "$expected" = "$actual" ] ||
    err "checksum mismatch for $asset (expected $expected, got $actual). Not installing."
say "checksum ok"

mkdir -p "$tmp/x"
tar -xzf "$tmp/$asset" -C "$tmp/x" || err "could not unpack $asset"
src=""
for c in "$tmp/x/${BIN}-${target}/${BIN}" "$tmp/x/${BIN}"; do
    if [ -f "$c" ]; then src="$c"; break; fi
done
[ -n "$src" ] || err "archive $asset does not contain a ${BIN} binary"

# ---- install -----------------------------------------------------------------
mkdir -p "$INSTALL_DIR" || err "cannot create $INSTALL_DIR (set TORUST_INSTALL_DIR to a writable directory)"
[ -w "$INSTALL_DIR" ] || err "$INSTALL_DIR is not writable (set TORUST_INSTALL_DIR to a writable directory)"
cp "$src" "$staged" || err "could not write $staged"
chmod 755 "$staged"
mv -f "$staged" "$INSTALL_DIR/${BIN}"
say "installed $INSTALL_DIR/${BIN}"

if [ "$on_path" != 1 ]; then
    say "warning: $INSTALL_DIR is not on your PATH. Add this to your shell profile:"
    say "  export PATH=\"$INSTALL_DIR:\$PATH\""
fi
say "next step, run: torust"
