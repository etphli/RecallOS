import http.server
import json
import os
from pathlib import Path
from tempfile import TemporaryDirectory
from threading import Thread
import subprocess
import sys
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import workspace


class WorkspaceTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.session = workspace.Workspace(self.root / "workspace", self.root / "run")
        self.session.downloads.mkdir(parents=True, mode=0o700)
        self.config = self.root / "notes.json"
        self.config.write_text(json.dumps({
            "source": {"type": "onenote_export", "import_id": "fixture-page"},
        }))
        unlocked = patch.object(self.session, "is_unlocked", return_value=True)
        self.unlocked = unlocked.start()
        self.addCleanup(unlocked.stop)

    def test_import_hands_off_only_selected_file_with_stable_identity(self):
        filename = "Math notes.md"
        (self.session.downloads / filename).write_text("# Synthetic notes")
        (self.session.downloads / "unselected.md").write_text("Do not ingest")
        snapshots = []

        def run(command, *, check):
            self.assertTrue(check)
            self.assertEqual(command[0:2], ["/fixture/worker", "run"])
            self.assertEqual(command[3], "--once")
            config_path = command[2]
            source = json.loads(config_path.read_text())["source"]
            staged_file = Path(source["path"])
            self.assertEqual(source["import_id"], "fixture-page")
            self.assertEqual(staged_file.name, filename)
            self.assertEqual(staged_file.read_text(), "# Synthetic notes")
            self.assertEqual(list(staged_file.parent.iterdir()), [staged_file])
            self.assertTrue(staged_file.is_relative_to(self.session.clear))
            snapshots.append(config_path.parent)
            raise subprocess.CalledProcessError(1, command)

        with patch("workspace.subprocess.run", side_effect=run):
            with self.assertRaises(subprocess.CalledProcessError):
                self.session.import_download(self.config, filename, "/fixture/worker")
        self.assertEqual(len(snapshots), 1)
        self.assertFalse(snapshots[0].exists())
        self.assertTrue((self.session.downloads / filename).exists())
        self.assertNotIn("path", json.loads(self.config.read_text())["source"])

    def test_locked_workspace_refuses_import_and_creates_no_export(self):
        self.unlocked.return_value = False
        with self.assertRaisesRegex(workspace.WorkspaceError, "Unlock"):
            self.session.import_download(self.config, "note.md", "unused-worker")
        self.assertEqual(list(self.session.clear.glob("import-*")), [])

    def test_rejects_non_export_paths_and_incomplete_downloads(self):
        (self.session.downloads / "linked.md").symlink_to(self.config)
        os.mkfifo(self.session.downloads / "pipe.md")
        (self.session.downloads / "empty.md").touch()
        with (self.session.downloads / "large.md").open("wb") as large:
            large.truncate(workspace.MAX_EXPORT_BYTES + 1)
        for filename in ("../note.md", "/tmp/note.md", "page.pdf.crdownload", "file.one",
                         "linked.md", "pipe.md", "empty.md", "large.md"):
            with self.subTest(filename=filename):
                with patch("workspace.subprocess.run") as worker_run:
                    with self.assertRaises((workspace.WorkspaceError, OSError)):
                        self.session.import_download(self.config, filename, "unused-worker")
                    worker_run.assert_not_called()
                    self.assertEqual(list(self.session.clear.glob("import-*")), [])

    def test_failed_service_stop_leaves_vault_mounted(self):
        with patch("workspace.systemctl", side_effect=subprocess.CalledProcessError(1, "stop")):
            with self.assertRaises(subprocess.CalledProcessError):
                self.session.lock()
        self.unlocked.assert_not_called()

    @unittest.skipUnless(os.environ.get("RECALLOS_TEST_WORKER"), "set RECALLOS_TEST_WORKER to the built worker")
    def test_outlook_and_onenote_exports_reach_real_worker(self):
        records = []

        class Hub(http.server.BaseHTTPRequestHandler):
            def log_message(self, *_):
                pass

            def reply(self, body):
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.end_headers()
                self.wfile.write(json.dumps(body).encode())

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if body["action"] == "poll":
                    return self.reply({"domain_id": "school", "run_id": "fixture-run"})
                if body.get("run_id") != "fixture-run":
                    return self.send_error(409)
                if body["action"] == "finish":
                    return self.reply({"acknowledged": True})
                if body["action"] != "ingest":
                    return self.send_error(400)
                records.extend(body["records"])
                self.reply({"results": [
                    {"source_id": record["external_id"], "node_id": "fixture", "status": "created"}
                    for record in body["records"]
                ]})

        with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Hub) as hub:
            thread = Thread(target=hub.serve_forever)
            thread.start()
            try:
                worker = os.environ["RECALLOS_TEST_WORKER"]
                token = self.root / "token"
                token.write_text("synthetic-token")
                for kind, filename, payload in [
                    ("outlook_export", "fixture.eml",
                     "Subject: Fixture message\r\nMessage-ID: <fixture@example.invalid>\r\n\r\nSynthetic mail"),
                    ("onenote_export", "fixture.md", "# Synthetic notes"),
                ]:
                    (self.session.downloads / filename).write_text(payload)
                    self.config.write_text(json.dumps({
                        "hub": f"http://127.0.0.1:{hub.server_port}",
                        "hub_token_file": str(token),
                        "domain": "school",
                        "device": "pi-fixture",
                        "state_dir": str(self.session.clear / kind),
                        "source": {"type": kind, "import_id": "fixture-page"},
                    }))
                    self.session.import_download(self.config, filename, worker)
            finally:
                hub.shutdown()
                thread.join()
        self.assertEqual([(record["connector"], record["external_id"], record["raw_text"]) for record in records], [
            ("outlook", "eml:<fixture@example.invalid>", "Synthetic mail"),
            ("onenote", "export:fixture-page", "# Synthetic notes"),
        ])
        self.assertEqual({record["domain_id"] for record in records}, {"school"})
        self.assertEqual(list(self.session.clear.glob("import-*")), [])


if __name__ == "__main__":
    unittest.main()
