"""Test of scripts/record-golden.py from its command line: the user the
original runs as is written `root`, also when a list logs in with a name of
its own. A stub answers; no network, no original.
Run with `make test-scripts` (part of `make check`)."""

from __future__ import annotations

import contextlib
import http.server
import importlib.util
import io
import json
import sys
import tempfile
import threading
import types
import unittest
from pathlib import Path
from unittest import mock

REPO = Path(__file__).resolve().parent.parent.parent
spec = importlib.util.spec_from_file_location("record_golden_login", REPO / "scripts" / "record-golden.py")
recorder = importlib.util.module_from_spec(spec)
sys.modules[spec.name] = recorder
spec.loader.exec_module(recorder)


def failure(user: str) -> list[dict]:
    return [{"errorMessage": f"Folder '/x/' is not writable by user '{user}'",
             "formattedMessagePlaceholderValues": {"path": "/x/", "user": user}}]


class Stub(http.server.BaseHTTPRequestHandler):
    def answer(self):
        self.rfile.read(int(self.headers.get("Content-Length") or 0))
        body = json.dumps(failure("recorder")).encode()
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = answer

    def log_message(self, *args):
        pass


class TheUserOfTheOriginal(unittest.TestCase):
    def test_it_is_root_in_a_recording_that_logs_in(self):
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Stub)
        self.addCleanup(server.server_close)
        self.addCleanup(server.shutdown)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        with tempfile.TemporaryDirectory() as tmp:
            requests = Path(tmp) / "requests.txt"
            requests.write_text("rootfolder-add POST /api/v3/rootfolder\n")
            argv = ["record-golden.py", "--base-url", f"http://127.0.0.1:{server.server_port}", "--api-key", "x",
                    "--requests", str(requests), "--out", tmp, "--login", "unarr:fixture"]
            with mock.patch.object(sys, "argv", argv), contextlib.redirect_stderr(io.StringIO()), \
                    mock.patch.object(recorder.pwd, "getpwuid", lambda uid: types.SimpleNamespace(pw_name="recorder")):
                recorder.main()
            golden = json.loads((Path(tmp) / "rootfolder-add.json").read_text())
        self.assertEqual(golden["body"], failure("root"))


if __name__ == "__main__":
    unittest.main()
