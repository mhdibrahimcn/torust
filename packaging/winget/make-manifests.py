#!/usr/bin/env python3
"""Write the winget manifests (schema 1.10) for one release.

    python3 packaging/winget/make-manifests.py 0.5.0 path/to/SHA256SUMS 2026-12-12 out/

Makes out/manifests/m/mhdibrahimcn/torust/<version>/ with the version,
installer and en-US locale files, the layout microsoft/winget-pkgs expects.
The first version goes to winget-pkgs as a pull request by hand; after that
the release workflow's winget job sends each new version (needs the
WINGET_TOKEN secret).
"""
import pathlib
import sys

ID = "mhdibrahimcn.torust"
REPO = "mhdibrahimcn/torust"
SCHEMA = "1.10.0"
# packaging/windows/torust.iss AppId + Inno's suffix.
PRODUCT_CODE = "{6F1D2C3A-8B7E-4F5A-9C21-7D3E0B9A4C55}_is1"


def head(kind: str) -> str:
    return (
        f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{kind}.{SCHEMA}.schema.json\n"
        f"PackageIdentifier: {ID}\n"
    )


def main() -> None:
    if len(sys.argv) != 5:
        sys.exit(__doc__)
    version = sys.argv[1].removeprefix("v")
    setup = f"torust-setup-{version}-x64.exe"
    sha = None
    for line in pathlib.Path(sys.argv[2]).read_text().splitlines():
        parts = line.split(None, 1)
        if len(parts) == 2 and parts[1].lstrip("*").strip() == setup:
            sha = parts[0].upper()
    if not sha:
        sys.exit(f"SHA256SUMS has no entry for {setup}")
    date = sys.argv[3]
    out = pathlib.Path(sys.argv[4]) / "manifests" / "m" / "mhdibrahimcn" / "torust" / version
    out.mkdir(parents=True, exist_ok=True)
    tail = f"ManifestType: {{}}\nManifestVersion: {SCHEMA}\n"

    (out / f"{ID}.yaml").write_text(
        head("version") + f"PackageVersion: {version}\nDefaultLocale: en-US\n" + tail.format("version")
    )
    (out / f"{ID}.installer.yaml").write_text(
        head("installer")
        + f"PackageVersion: {version}\n"
        + "InstallerType: inno\n"
        + "Scope: user\n"
        + "InstallModes:\n- interactive\n- silent\n- silentWithProgress\n"
        + "UpgradeBehavior: install\n"
        + "Commands:\n- torust\n"
        + "Protocols:\n- magnet\n- torust\n"
        + "FileExtensions:\n- torrent\n"
        + f"ProductCode: '{PRODUCT_CODE}'\n"
        + f"ReleaseDate: {date}\n"
        + "Installers:\n"
        + "- Architecture: x64\n"
        + f"  InstallerUrl: https://github.com/{REPO}/releases/download/v{version}/{setup}\n"
        + f"  InstallerSha256: {sha}\n"
        + tail.format("installer")
    )
    (out / f"{ID}.locale.en-US.yaml").write_text(
        head("defaultLocale")
        + f"PackageVersion: {version}\n"
        + "PackageLocale: en-US\n"
        + "Publisher: mhdibrahimcn\n"
        + f"PublisherUrl: https://github.com/mhdibrahimcn\n"
        + f"PublisherSupportUrl: https://github.com/{REPO}/issues\n"
        + "PackageName: torust\n"
        + f"PackageUrl: https://github.com/{REPO}\n"
        + "License: MIT\n"
        + f"LicenseUrl: https://github.com/{REPO}/blob/main/LICENSE\n"
        + "ShortDescription: Torrent search and downloads, plus fast direct downloads.\n"
        + "Description: |-\n"
        + "  torust searches several torrent sources at once and downloads what you pick, and\n"
        + "  downloads direct links over many connections. Desktop app plus the torust terminal app.\n"
        + "Moniker: torust\n"
        + "Tags:\n- bittorrent\n- torrent\n- download-manager\n- magnet\n- rust\n"
        + f"ReleaseNotesUrl: https://github.com/{REPO}/releases/tag/v{version}\n"
        + tail.format("defaultLocale")
    )
    print(f"wrote {out}")


if __name__ == "__main__":
    main()
