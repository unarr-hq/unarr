"""Tests of the fixture scripts' `ui` (scripts/<app>-fixture.sh): an
original extracted for an older pin is not taken for the pinned one. Made-up
tarballs in a cache and a tree of their own; no network, no original.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import hashlib
import io
import os
import shutil
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
ASSETS = {"sonarr": "Sonarr.main.{}.linux-x64.tar.gz", "radarr": "Radarr.master.{}.linux-core-x64.tar.gz",
          "lidarr": "Lidarr.master.{}.linux-core-x64.tar.gz", "prowlarr": "Prowlarr.master.{}.linux-core-x64.tar.gz"}


class TheOriginalOfThePin(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.cache = self.tmp / "cache"
        self.cache.mkdir()
        (self.tmp / "scripts").mkdir()
        shutil.copytree(REPO / "upstream", self.tmp / "upstream", ignore=shutil.ignore_patterns("*.md"))

    def release(self, app: str, version: str, *more: str) -> str:
        """The release's tarball in the cache; its SHA-256."""
        path, name = self.cache / ASSETS[app].format(version), app.capitalize()
        with tarfile.open(path, "w:gz") as tar:
            for member in (name, "UI/index.html", *more):
                data = f"{version} {member}".encode()
                info = tarfile.TarInfo(f"{name}/{member}")
                info.size, info.mode = len(data), 0o755
                tar.addfile(info, io.BytesIO(data))
        return hashlib.sha256(path.read_bytes()).hexdigest()

    def ui(self, app: str, version: str, sha: str) -> None:
        script = self.tmp / "scripts" / f"{app}-fixture.sh"
        shutil.copy(REPO / "scripts" / script.name, script)
        env = {k: v for k, v in os.environ.items() if k != "UNARR_NO_ORIGINAL"}
        env.update({"UNARR_CACHE": str(self.cache), f"{app.upper()}_VERSION": version, f"{app.upper()}_SHA256": sha})
        done = subprocess.run(["bash", str(script), "ui"], env=env, capture_output=True, text=True)
        self.assertEqual(done.returncode, 0, done.stderr)

    def test_a_new_version_replaces_the_old_and_the_same_is_kept(self):
        for app in ASSETS:
            with self.subTest(app=app):
                folder = self.cache / app.capitalize()
                binary = folder / app.capitalize()
                self.ui(app, "1.0.0.1", self.release(app, "1.0.0.1", "old-only"))
                self.assertEqual(binary.read_text(), f"1.0.0.1 {app.capitalize()}")
                self.ui(app, "1.0.0.2", self.release(app, "1.0.0.2"))
                self.assertEqual(binary.read_text(), f"1.0.0.2 {app.capitalize()}")
                self.assertFalse((folder / "old-only").exists())
                page = self.tmp / "crates/unarr-api/ui" / app / "index.html"
                self.assertEqual(page.read_text(), "1.0.0.2 UI/index.html")
                # The same version again: nothing is extracted.
                binary.write_text("kept")
                self.ui(app, "1.0.0.2", "0" * 64)
                self.assertEqual(binary.read_text(), "kept")
                # An original with no stamp may be any version's.
                (folder / ".unarr-version").unlink()
                self.ui(app, "1.0.0.2", self.release(app, "1.0.0.2"))
                self.assertEqual(binary.read_text(), f"1.0.0.2 {app.capitalize()}")


if __name__ == "__main__":
    unittest.main()
