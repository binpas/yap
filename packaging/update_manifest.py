# SPDX-License-Identifier: GPL-3.0-only
"""Print update.json for the release assets in DIST_DIR. CI signs the result."""

import argparse
import hashlib
import json
from pathlib import Path
import stat
import sys


ASSETS = {
    "windows-x64": "yap-{version}-windows-x64-setup.exe",
    "linux-x86_64": "yap-{version}-x86_64.AppImage",
    "macos-universal": "yap-{version}-macos-universal.dmg",
}


def manifest(version, dist, download_url, notes_url):
    base = download_url.rstrip("/")
    files = {}
    for platform, pattern in ASSETS.items():
        name = pattern.format(version=version)
        path = dist / name
        try:
            info = path.lstat()
        except FileNotFoundError as err:
            raise ValueError(f"missing required release asset: {name}") from err
        if not stat.S_ISREG(info.st_mode) or info.st_size == 0:
            raise ValueError(f"required release asset is not a nonempty file: {name}")
        with path.open("rb") as asset:
            digest = hashlib.file_digest(asset, "sha256").hexdigest()
        files[platform] = {"url": f"{base}/{name}", "size": info.st_size, "sha256": digest}
    return {"version": version, "notes": notes_url, "files": files}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version")
    parser.add_argument("dist", type=Path, metavar="DIST_DIR")
    parser.add_argument("download_url", metavar="DOWNLOAD_URL")
    parser.add_argument("notes_url", metavar="NOTES_URL")
    args = parser.parse_args()
    try:
        release = manifest(args.version, args.dist, args.download_url, args.notes_url)
    except (ValueError, OSError) as err:
        parser.error(str(err))
    json.dump(release, sys.stdout, indent=2)
    print()


if __name__ == "__main__":
    main()
