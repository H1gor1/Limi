#!/usr/bin/env python3
"""Generate latest.json (schema 1) and SHA256SUMS.txt from release artifacts."""

from __future__ import annotations

import argparse
import hashlib
import json
from datetime import datetime, timezone
from pathlib import Path
from typing import Any


def sha256_file(path: Path) -> tuple[str, int]:
    digest = hashlib.sha256()
    size = 0
    with path.open("rb") as handle:
        while True:
            chunk = handle.read(1024 * 1024)
            if not chunk:
                break
            digest.update(chunk)
            size += len(chunk)
    return digest.hexdigest(), size


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate Limi release manifest.")
    parser.add_argument("--version", required=True, help="Semver release version (without v).")
    parser.add_argument("--repo", required=True, help="GitHub repository, e.g. H1gor1/Limi.")
    parser.add_argument("--tag", required=True, help="Release tag, e.g. v0.2.0.")
    parser.add_argument("--dist-dir", required=True, type=Path, help="Directory holding release assets.")
    parser.add_argument("--notes-file", type=Path, help="Optional release notes markdown file.")
    parser.add_argument(
        "--base-download-url",
        help="Override base URL for release downloads (defaults to GitHub Releases tag URL).",
    )
    args = parser.parse_args()

    dist_dir: Path = args.dist_dir
    if not dist_dir.is_dir():
        raise SystemExit(f"Distribution directory does not exist: {dist_dir}")

    version = args.version.lstrip("vV")
    base_url = (
        args.base_download_url.rstrip("/")
        if args.base_download_url
        else f"https://github.com/{args.repo}/releases/download/{args.tag}"
    )

    notes = ""
    if args.notes_file and args.notes_file.is_file():
        notes = args.notes_file.read_text(encoding="utf-8").strip()

    expected = {
        "win_installer": f"Limi-{version}-windows-x86_64-setup.exe",
        "win_update": f"limi-{version}-windows-x86_64.exe",
        "linux_appimage": f"Limi-{version}-linux-x86_64.AppImage",
        "mac_dmg": f"Limi-{version}-macos-universal.dmg",
        "mac_tar": f"Limi-{version}-macos-universal.app.tar.gz",
    }

    metadata: dict[str, tuple[str, int, str]] = {}
    missing: list[str] = []
    for key, filename in expected.items():
        path = dist_dir / filename
        if not path.is_file():
            missing.append(filename)
            continue
        sha, size = sha256_file(path)
        if size == 0:
            raise SystemExit(f"Release artifact is empty: {path}")
        metadata[key] = (sha, size, filename)

    if missing:
        raise SystemExit(f"Missing expected release artifacts in {dist_dir}: {', '.join(missing)}")

    def asset_entry(key: str, fmt: str | None = None) -> dict[str, Any]:
        sha, size, filename = metadata[key]
        entry: dict[str, Any] = {
            "url": f"{base_url}/{filename}",
            "sha256": sha,
            "size": size,
        }
        if fmt is not None:
            entry["format"] = fmt
        return entry

    manifest: dict[str, Any] = {
        "schema": 1,
        "version": version,
        "published_at": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "release_url": f"https://github.com/{args.repo}/releases/tag/{args.tag}",
        "notes": notes,
        "installers": {
            "windows-x86_64": asset_entry("win_installer"),
            "linux-x86_64": asset_entry("linux_appimage"),
            "macos-universal": asset_entry("mac_dmg"),
        },
        "updates": {
            "windows-x86_64": asset_entry("win_update", "exe"),
            "linux-x86_64": asset_entry("linux_appimage", "appimage"),
            "macos-universal": asset_entry("mac_tar", "app-tar-gz"),
        },
    }

    manifest_path = dist_dir / "latest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")

    checksum_lines = [
        f"{metadata[key][0]}  {metadata[key][2]}"
        for key in ["win_installer", "win_update", "linux_appimage", "mac_dmg", "mac_tar"]
    ]
    sums_path = dist_dir / "SHA256SUMS.txt"
    sums_path.write_text("\n".join(checksum_lines) + "\n", encoding="utf-8")

    print(f"Wrote {manifest_path} and {sums_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
