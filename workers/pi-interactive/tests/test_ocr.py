import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch
from urllib.request import Request, urlopen

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import workspace


def make_pdf(objects):
    pdf = bytearray(b"%PDF-1.4\n")
    offsets = [b"0000000000 65535 f \n"]
    for index, obj in enumerate(objects, start=1):
        offsets.append(f"{len(pdf):010} 00000 n \n".encode())
        pdf.extend(f"{index} 0 obj\n".encode() + obj + b"\nendobj\n")
    xref = len(pdf)
    count = len(offsets)
    pdf.extend(f"xref\n0 {count}\n".encode() + b"".join(offsets))
    pdf.extend(f"trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode())
    return bytes(pdf)


def printout(resources, content, images=(), pages=1):
    def stream(attributes, data):
        return b"<< " + attributes + f" /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"

    first_page = 4 + len(images)
    kids = " ".join(f"{first_page + i} 0 R" for i in range(pages))
    page = (b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 200] "
            b"/Resources " + resources + b" /Contents 3 0 R >>")
    return make_pdf([
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {pages} >>".encode(),
        stream(b"", content),
        *(stream(b"/Type /XObject /Subtype /Image /Width 600 /Height 200 "
                 b"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", image) for image in images),
        *([page] * pages),
    ])


@unittest.skipUnless(os.environ.get("RECALLOS_TEST_WORKER") and os.environ.get("RECALLOS_TEST_HUB"),
                     "set RECALLOS_TEST_WORKER and RECALLOS_TEST_HUB to the built binaries")
@unittest.skipUnless(all(shutil.which(tool) for tool in ("pdfinfo", "pdftoppm", "pdftotext", "tesseract")),
                     "install Poppler and Tesseract with English data")
class OcrTests(unittest.TestCase):
    def test_selected_scans_are_searchable_in_real_hub(self):
        text = b"ZIRCON WORKSHEET"
        searchable = printout(
            b"<< /Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >> >>",
            b"BT /F1 40 Tf 45 95 Td (" + text + b") Tj ET",
        )
        rasters = {
            kind: subprocess.run(["pdftoppm", "-r", "72", "-singlefile", "-" + kind, "-"],
                                 input=searchable, stdout=subprocess.PIPE, check=True, timeout=15).stdout
            for kind in ("jpeg", "png")
        }
        scan_resources = b"<< /XObject << /Printout 4 0 R >> >>"
        scan_content = b"q 600 0 0 200 0 0 cm /Printout Do Q"
        scanned = printout(scan_resources, scan_content, (rasters["jpeg"],), pages=2)
        self.assertFalse(subprocess.run(["pdftotext", "-", "-"], input=scanned, check=True,
                                        stdout=subprocess.PIPE, timeout=15).stdout.strip())

        worker = os.environ["RECALLOS_TEST_WORKER"]
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            hub_command = [os.environ["RECALLOS_TEST_HUB"], "--database", str(root / "graph.sqlite")]
            admin = json.loads(subprocess.check_output(
                hub_command + ["client", "create", "--name", "ocr-fixture-admin", "--admin"], timeout=10,
            ))["token"]
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]

            def call(path, body=None):
                request = Request(f"http://127.0.0.1:{port}{path}", headers={
                    "Authorization": f"Bearer {admin}", "Content-Type": "application/json",
                }, data=None if body is None else json.dumps(body).encode())
                with urlopen(request, timeout=5) as response:
                    return json.load(response)

            with subprocess.Popen(hub_command + ["serve", "--bind", f"127.0.0.1:{port}"]) as hub:
                try:
                    for _ in range(100):
                        try:
                            call("/health")
                            break
                        except OSError:
                            if hub.poll() is not None:
                                break
                            time.sleep(0.05)
                    token = call("/v1/access/clients", {
                        "name": "ocr-fixture-worker", "allowed_domains": ["school"],
                        "write_policy": "auto_with_undo",
                    })["token"]
                    session = workspace.Workspace(root / "workspace", root / "runtime")
                    session.downloads.mkdir(parents=True, mode=0o700)
                    (session.downloads / "unselected.txt").write_text("Unselected fixture")
                    token_path = root / "worker-token"
                    token_path.touch(mode=0o600)
                    token_path.write_text(token)
                    config = root / "notes.json"

                    def import_file(filename, payload):
                        (session.downloads / filename).write_bytes(payload)
                        config.write_text(json.dumps({
                            "hub": f"http://127.0.0.1:{port}", "hub_token_file": str(token_path),
                            "domain": "school", "device": "ocr-fixture", "state_dir": str(root / "state"),
                            "source": {"type": "onenote_export", "import_id": filename},
                        }))
                        run = subprocess.run
                        with patch.object(session, "is_unlocked", return_value=True), patch(
                            "workspace.subprocess.run",
                            side_effect=lambda *args, **kwargs: run(*args, **kwargs, capture_output=True, timeout=70),
                        ):
                            session.import_download(config, filename, worker)

                    # No OCR commands can resolve on this PATH. Text-layer imports still work.
                    empty_path = root / "empty-path"
                    empty_path.mkdir()
                    with patch.dict(os.environ, {"PATH": str(empty_path)}):
                        import_file("searchable.pdf", searchable)
                        with self.assertRaises(subprocess.CalledProcessError) as missing:
                            import_file("scan.pdf", scanned)
                        self.assertIn(b"install poppler-utils", missing.exception.stderr)
                        with self.assertRaises(subprocess.CalledProcessError) as missing:
                            import_file("scan.png", rasters["png"])
                        self.assertIn(b"install tesseract-ocr", missing.exception.stderr)

                    long_scan = printout(scan_resources, scan_content, (rasters["jpeg"],), pages=9)
                    with self.assertRaises(subprocess.CalledProcessError) as too_long:
                        import_file("too-long.pdf", long_scan)
                    self.assertIn(b"at most 8 pages", too_long.exception.stderr)

                    import_file("scan.pdf", scanned)
                    import_file("scan.png", rasters["png"])
                    import_file("scan.jpeg", rasters["jpeg"])
                    import_file("scan.pdf", scanned)
                    with patch.dict(os.environ, {"PATH": str(empty_path)}):
                        with self.assertRaises(subprocess.CalledProcessError):
                            import_file("scan.pdf", scanned)

                    results = call("/v1/search?q=zircon&domains=school")["results"]
                    self.assertEqual(len(results), 4)
                    self.assertEqual(len(call("/v1/graph?domains=school")["nodes"]), 4)
                    expected = {"export:" + filename: count for filename, count in (
                        ("searchable.pdf", 1), ("scan.pdf", 2), ("scan.png", 1), ("scan.jpeg", 1),
                    )}
                    for result in results:
                        self.assertEqual(result["node"]["domain_id"], "school")
                        source, = call("/v1/nodes/" + result["node"]["id"])["sources"]
                        self.assertEqual(source["connector"], "onenote")
                        self.assertEqual(source["raw_text"].count(text.decode()), expected.pop(source["external_id"]))
                    self.assertFalse(expected)
                    self.assertEqual(list(session.clear.glob("import-*")), [])
                finally:
                    if hub.poll() is None:
                        hub.terminate()
                    hub.wait(timeout=5)
