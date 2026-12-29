"""Tests of the workflows' files: every action pinned by commit, and what
they copy with scripts/copy-plain-files.sh. No network.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
COPY = REPO / "scripts" / "copy-plain-files.sh"


class Actions(unittest.TestCase):
    def test_every_action_is_a_commit_with_its_version_beside_it(self):
        files = [p for p in (REPO / ".github").rglob("*") if p.suffix in (".yml", ".yaml")]
        found = 0
        for path in files:
            for n, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
                m = re.match(r"\s*(?:- )?uses:\s*(\S.*)$", line)
                if not m or m[1].startswith("./"):
                    continue
                found += 1
                with self.subTest(where=f"{path.relative_to(REPO)}:{n}"):
                    self.assertRegex(m[1], r"^[\w.-]+/[\w./-]+@[0-9a-f]{40} # \S+$")
        self.assertGreater(found, 0)


class PlainFiles(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(os.path.realpath(tmp.name))
        self.source, self.out = self.tmp / "from", self.tmp / "to"
        for name in ("report.json", "logs/run.log", ".hidden/x", "original/binary"):
            path = self.source / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(name)
        (self.tmp / "elsewhere").mkdir()
        (self.tmp / "elsewhere" / "other").write_text("not the source's")

    def copy(self, source: Path, *tests: str) -> subprocess.CompletedProcess:
        env = {k: v for k, v in os.environ.items() if not k.startswith("SUDO_")}
        return subprocess.run(["bash", str(COPY), str(source), str(self.out), *tests],
                              env=env, capture_output=True, text=True)

    def copied(self) -> list[str]:
        return sorted(str(p.relative_to(self.out)) for p in self.out.rglob("*") if p.is_symlink() or not p.is_dir())

    def test_links_and_special_files_are_left_out(self):
        (self.source / "file-link").symlink_to(self.tmp / "elsewhere" / "other")
        (self.source / "folder-link").symlink_to(self.tmp / "elsewhere")
        os.mkfifo(self.source / "fifo")
        self.assertEqual(self.copy(self.source).returncode, 0)
        self.assertEqual(self.copied(), [".hidden/x", "logs/run.log", "original/binary", "report.json"])

    def test_only_what_the_tests_match(self):
        self.assertEqual(self.copy(self.source, "!", "-path", "./original/*").returncode, 0)
        self.assertEqual(self.copied(), [".hidden/x", "logs/run.log", "report.json"])

    def test_alternatives_stay_within_the_plain_files(self):
        (self.source / "link.log").symlink_to(self.tmp / "elsewhere" / "other")
        self.assertEqual(self.copy(self.source, "-name", "report.*", "-o", "-name", "*.log").returncode, 0)
        self.assertEqual(self.copied(), ["logs/run.log", "report.json"])

    def test_a_folder_that_is_a_link_or_below_one_is_refused(self):
        (self.tmp / "link").symlink_to(self.source)
        for source in (self.tmp / "link", self.tmp / "link" / "logs", Path("from")):
            with self.subTest(source=source):
                self.assertEqual(self.copy(source).returncode, 1)
                self.assertEqual(self.copied(), [])

    def test_a_folder_that_is_not_there_copies_nothing(self):
        self.assertEqual(self.copy(self.tmp / "absent").returncode, 0)
        self.assertEqual(self.copied(), [])


if __name__ == "__main__":
    unittest.main()
