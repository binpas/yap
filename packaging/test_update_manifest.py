# SPDX-License-Identifier: GPL-3.0-only

import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


class UpdateManifestTests(unittest.TestCase):
    version = "1.2.3"
    downloads = "https://example.test/releases/download/v1.2.3"
    notes = "https://example.test/releases/tag/v1.2.3"
    assets = {
        "windows-x64": ("yap-1.2.3-windows-x64-setup.exe", b"installer\x00\xff"),
        "linux-x86_64": ("yap-1.2.3-x86_64.AppImage", b"appimage\x01"),
        "macos-universal": ("yap-1.2.3-macos-universal.dmg", b"disk image\x02\xff\x00"),
    }

    def setUp(self):
        self.dist = Path(self.enterContext(tempfile.TemporaryDirectory()))
        for name, data in self.assets.values():
            (self.dist / name).write_bytes(data)

    def generate(self):
        return subprocess.run(
            [sys.executable, str(Path(__file__).with_name("update_manifest.py")),
             self.version, str(self.dist), self.downloads + "/", self.notes],
            capture_output=True, text=True,
        )

    def test_metadata_for_exact_release_assets(self):
        (self.dist / "yap-1.2.3-windows-x64.zip").write_bytes(b"portable")
        (self.dist / "yap-1.2.2-x86_64.AppImage").write_bytes(b"old")
        result = self.generate()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout), {
            "version": self.version,
            "notes": self.notes,
            "files": {
                platform: {"url": f"{self.downloads}/{name}", "size": len(data),
                           "sha256": hashlib.sha256(data).hexdigest()}
                for platform, (name, data) in self.assets.items()
            },
        })

    def test_missing_asset_errors_even_if_other_versions_and_formats_exist(self):
        (self.dist / "yap-1.2.3-windows-x64.zip").write_bytes(b"portable")
        for name, data in self.assets.values():
            with self.subTest(name=name):
                required = self.dist / name
                required.rename(self.dist / name.replace("1.2.3", "1.2.2"))
                result = self.generate()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn(f"missing required release asset: {name}", result.stderr)
                required.write_bytes(data)

    def test_rejects_empty_asset(self):
        for name, data in self.assets.values():
            with self.subTest(name=name):
                required = self.dist / name
                required.write_bytes(b"")
                result = self.generate()
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(result.stdout, "")
                self.assertIn(f"required release asset is not a nonempty file: {name}", result.stderr)
                required.write_bytes(data)


if __name__ == "__main__":
    unittest.main()
