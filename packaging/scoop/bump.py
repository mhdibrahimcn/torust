#!/usr/bin/env python3
"""Write bucket/torust.json (the Scoop manifest) for one release.

    python3 packaging/scoop/bump.py 0.5.0 path/to/SHA256SUMS

Users add the bucket once and update with Scoop:

    scoop bucket add torust https://github.com/mhdibrahimcn/torust
    scoop install torust/torust
    scoop update torust

The release workflow runs this after publishing and commits the result.
"""
import json
import pathlib
import sys

REPO = "mhdibrahimcn/torust"
# (zip, folder inside it) in install order; the desktop app first.
ZIPS = [
    ("torust-gui-x86_64-pc-windows-msvc.zip", "torust-gui-x86_64-pc-windows-msvc"),
    ("torust-x86_64-pc-windows-msvc.zip", "torust-x86_64-pc-windows-msvc"),
]


def sums(path: pathlib.Path) -> dict[str, str]:
    out = {}
    for line in path.read_text().splitlines():
        parts = line.split(None, 1)
        if len(parts) == 2:
            out[parts[1].lstrip("*").strip()] = parts[0].lower()
    return out


def manifest(version: str, hashes: dict[str, str]) -> dict:
    url = f"https://github.com/{REPO}/releases/download/v{version}/"
    missing = [z for z, _ in ZIPS if z not in hashes]
    if missing:
        sys.exit(f"SHA256SUMS has no entry for {', '.join(missing)}")
    auto = f"https://github.com/{REPO}/releases/download/v$version/"
    return {
        "version": version,
        "description": "Torrent search and downloads, plus fast direct downloads: desktop app and terminal app.",
        "homepage": f"https://github.com/{REPO}",
        "license": "MIT",
        "notes": "Run 'torust-gui' or open torust from the Start menu; 'torust' is the terminal app.",
        "architecture": {
            "64bit": {
                "url": [url + z for z, _ in ZIPS],
                "hash": [hashes[z] for z, _ in ZIPS],
                "extract_dir": [d for _, d in ZIPS],
            }
        },
        "bin": ["torust.exe", "torust-gui.exe"],
        "shortcuts": [["torust-gui.exe", "torust"]],
        "checkver": "github",
        "autoupdate": {
            "architecture": {
                "64bit": {
                    "url": [auto + z for z, _ in ZIPS],
                    "hash": {"url": auto + "SHA256SUMS"},
                }
            }
        },
    }


def main() -> None:
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    version = sys.argv[1].removeprefix("v")
    out = pathlib.Path(__file__).resolve().parents[2] / "bucket" / "torust.json"
    out.write_text(json.dumps(manifest(version, sums(pathlib.Path(sys.argv[2]))), indent=4) + "\n")
    print(f"wrote {out} for {version}")


if __name__ == "__main__":
    main()
