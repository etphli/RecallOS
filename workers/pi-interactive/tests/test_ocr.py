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


def printout(pages, image=None):
    def stream(attributes, data):
        return b"<< " + attributes + f" /Length {len(data)} >>\nstream\n".encode() + data + b"\nendstream"

    images = [] if image is None else [
        stream(b"/Type /XObject /Subtype /Image /Width 600 /Height 200 "
               b"/ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode", image),
    ]
    first_content = 3 + len(images)
    first_page = first_content + len(pages)
    kids = " ".join(f"{first_page + i} 0 R" for i in range(len(pages)))
    return make_pdf([
        b"<< /Type /Catalog /Pages 2 0 R >>",
        f"<< /Type /Pages /Kids [{kids}] /Count {len(pages)} >>".encode(),
        *images,
        *(stream(b"", content) for _, content in pages),
        *(b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 600 200] "
          b"/Resources " + resources + f" /Contents {first_content + i} 0 R >>".encode()
          for i, (resources, _) in enumerate(pages)),
    ])


POPPLER_TOOLS = ("pdfinfo", "pdfimages", "pdftoppm", "pdftotext")


@unittest.skipUnless(os.environ.get("RECALLOS_TEST_WORKER") and os.environ.get("RECALLOS_TEST_HUB"),
                     "set RECALLOS_TEST_WORKER and RECALLOS_TEST_HUB to the built binaries")
@unittest.skipUnless(all(shutil.which(tool) for tool in (*POPPLER_TOOLS, "tesseract")),
                     "install Poppler and Tesseract with English data")
class OcrTests(unittest.TestCase):
    def test_selected_scans_are_searchable_in_real_hub(self):
        text = b"ZIRCON WORKSHEET"
        font = b"/Font << /F1 << /Type /Font /Subtype /Type1 /BaseFont /Helvetica >> >>"
        text_resources = b"<< " + font + b" >>"
        text_page = (text_resources, b"BT /F1 40 Tf 45 95 Td (" + text + b") Tj ET")
        searchable = printout([text_page])
        rasters = {
            kind: subprocess.run(["pdftoppm", "-r", "72", "-singlefile", "-" + kind, "-"],
                                 input=searchable, stdout=subprocess.PIPE, check=True, timeout=15).stdout
            for kind in ("jpeg", "png")
        }
        image = b"/XObject << /Printout 3 0 R >>"
        scan_page = (b"<< " + image + b" >>", b"q 600 0 0 200 0 0 cm /Printout Do Q")
        scanned = printout([scan_page] * 2, rasters["jpeg"])
        self.assertFalse(subprocess.run(["pdftotext", "-", "-"], input=scanned, check=True,
                                        stdout=subprocess.PIPE, timeout=15).stdout.strip())
        header = b"BOTANY CLASS NOTES"
        header_content = b"BT /F1 28 Tf 45 155 Td (" + header + b") Tj ET"
        mixed_page_resources = b"<< " + font + b" " + image + b" >>"
        hybrid_page = (mixed_page_resources, b"q 540 0 0 120 30 0 cm /Printout Do Q " + header_content)
        mixed_page = printout([hybrid_page], rasters["jpeg"])
        mixed_pages = printout([(text_resources, header_content), scan_page], rasters["jpeg"])
        replacement_text = b"AMBER HANDOUT"
        replacement_pdf = printout([(text_resources, text_page[1].replace(text, replacement_text))])
        replacement_image = subprocess.check_output(
            ["pdftoppm", "-r", "72", "-singlefile", "-jpeg", "-"], input=replacement_pdf, timeout=15,
        )
        replacement = printout([(text_resources, header_content), scan_page], replacement_image)
        appendix = b"APPENDIX ON PAGE NINE"
        appendix_page = (hybrid_page[0], hybrid_page[1].replace(header, appendix))
        long_mixed = printout([hybrid_page] + [(b"<< >>", b"")] * 7 + [appendix_page],
                              rasters["jpeg"])
        for pdf in (mixed_page, mixed_pages):
            self.assertEqual(subprocess.run(["pdftotext", "-", "-"], input=pdf, check=True,
                                            stdout=subprocess.PIPE, timeout=15).stdout.strip(), header)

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

            def call(path, body=None, bearer=admin):
                request = Request(f"http://127.0.0.1:{port}{path}", headers={
                    "Authorization": f"Bearer {bearer}", "Content-Type": "application/json",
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
                        completed = []

                        def capture_worker(*args, **kwargs):
                            completed.append(run(*args, **kwargs, capture_output=True, timeout=70))

                        with patch.object(session, "is_unlocked", return_value=True), patch(
                            "workspace.subprocess.run", side_effect=capture_worker,
                        ):
                            session.import_download(config, filename, worker)
                        return completed[0].stderr.decode()

                    def last_run():
                        worker_status, = call("/v1/connectors")["workers"]
                        return worker_status["last_run"]

                    def assert_partial(stderr, guidance):
                        run = last_run()
                        self.assertEqual(run["status"], "connected")
                        self.assertIn("Partial PDF import", stderr)
                        self.assertIn(guidance, stderr)
                        self.assertIn("Partial PDF import", run["message"])
                        self.assertIn(guidance, run["message"])

                    def find_source(query, filename):
                        for result in call(f"/v1/search?q={query}&domains=school")["results"]:
                            source, = call("/v1/nodes/" + result["node"]["id"])["sources"]
                            if source["external_id"] == "export:" + filename:
                                return source
                        return None

                    # No OCR commands can resolve on this PATH. Text-layer imports still work.
                    empty_path = root / "empty-path"
                    empty_path.mkdir()
                    with patch.dict(os.environ, {"PATH": str(empty_path)}):
                        import_file("searchable.pdf", searchable)
                        import_file("no-poppler.pdf", mixed_page)
                        import_file("mixed-page.pdf", mixed_page)
                        with self.assertRaises(subprocess.CalledProcessError) as missing:
                            import_file("scan.pdf", scanned)
                        self.assertIn(b"install poppler-utils", missing.exception.stderr)
                        with self.assertRaises(subprocess.CalledProcessError) as missing:
                            import_file("scan.png", rasters["png"])
                        self.assertIn(b"install tesseract-ocr", missing.exception.stderr)

                    poppler_path = root / "only-poppler"
                    poppler_path.mkdir()
                    for tool in POPPLER_TOOLS:
                        (poppler_path / tool).symlink_to(Path(shutil.which(tool)).resolve())
                    with patch.dict(os.environ, {"PATH": str(poppler_path)}):
                        import_file("no-tesseract.pdf", mixed_page)
                        with self.assertRaises(subprocess.CalledProcessError) as missing:
                            import_file("scan.pdf", scanned)
                        self.assertIn(b"install tesseract-ocr", missing.exception.stderr)

                    long_scan = printout([scan_page] * 9, rasters["jpeg"])
                    with self.assertRaises(subprocess.CalledProcessError) as too_long:
                        import_file("too-long.pdf", long_scan)
                    self.assertIn(b"at most 8 pages", too_long.exception.stderr)
                    import_file("long-mixed.pdf", long_mixed)

                    import_file("text-only.pdf", searchable)
                    import_file("scan.pdf", scanned)
                    import_file("scan.png", rasters["png"])
                    import_file("scan.jpeg", rasters["jpeg"])
                    import_file("mixed-page.pdf", mixed_page)
                    import_file("mixed-pages.pdf", mixed_pages)
                    import_file("scan.pdf", scanned)
                    with patch.dict(os.environ, {"PATH": str(empty_path)}):
                        assert_partial(import_file("mixed-page.pdf", mixed_page), "install poppler-utils")
                        with self.assertRaises(subprocess.CalledProcessError):
                            import_file("scan.pdf", scanned)

                    results = call("/v1/search?q=zircon&domains=school")["results"]
                    expected = {"export:" + filename: count for filename, count in (
                        ("searchable.pdf", 1), ("text-only.pdf", 1),
                        ("scan.pdf", 2), ("scan.png", 1), ("scan.jpeg", 1),
                        ("mixed-page.pdf", 1), ("mixed-pages.pdf", 1), ("long-mixed.pdf", 1),
                    )}
                    for result in results:
                        self.assertEqual(result["node"]["domain_id"], "school")
                        source, = call("/v1/nodes/" + result["node"]["id"])["sources"]
                        self.assertEqual(source["connector"], "onenote")
                        self.assertEqual(source["raw_text"].count(text.decode()), expected.pop(source["external_id"]))
                        if source["external_id"] == "export:long-mixed.pdf":
                            self.assertIn(appendix.decode(), source["raw_text"])
                    self.assertFalse(expected)
                    self.assertEqual(len(call("/v1/graph?domains=school")["nodes"]), 10)
                    results = call("/v1/search?q=botany&domains=school")["results"]
                    expected = {"export:" + filename for filename in (
                        "mixed-page.pdf", "mixed-pages.pdf", "no-poppler.pdf", "no-tesseract.pdf",
                        "long-mixed.pdf",
                    )}
                    for result in results:
                        source, = call("/v1/nodes/" + result["node"]["id"])["sources"]
                        self.assertEqual(source["raw_text"].count(header.decode()), 1)
                        expected.remove(source["external_id"])
                    self.assertFalse(expected)

                    original = find_source("zircon", "mixed-pages.pdf")
                    with patch.dict(os.environ, {"PATH": str(poppler_path)}):
                        assert_partial(import_file("mixed-pages.pdf", mixed_pages), "install tesseract-ocr")
                        self.assertEqual(find_source("zircon", "mixed-pages.pdf"), original)
                        assert_partial(import_file("mixed-pages.pdf", replacement), "install tesseract-ocr")
                    self.assertIsNone(find_source("zircon", "mixed-pages.pdf"))
                    self.assertIsNone(find_source("amber", "mixed-pages.pdf"))
                    partial = find_source("botany", "mixed-pages.pdf")
                    self.assertEqual(partial["id"], original["id"])
                    self.assertEqual(partial["raw_text"].strip(), header.decode())

                    import_file("mixed-pages.pdf", replacement)
                    self.assertIsNone(last_run()["message"])
                    recovered = find_source("amber", "mixed-pages.pdf")
                    self.assertEqual(recovered["id"], original["id"])
                    self.assertIn(replacement_text.decode(), recovered["raw_text"])

                    # Seed the source shape written before PDF fingerprints existed.
                    call("/v1/ingest", {"records": [{
                        "connector": "onenote", "external_id": "export:legacy.pdf",
                        "device_id": "ocr-fixture", "domain_id": "school",
                        "kind": "note", "title": "legacy", "content_hash": "legacy-pdf",
                        "raw_text": (header + b"\n\n" + text).decode(),
                    }]}, bearer=token)
                    legacy = find_source("zircon", "legacy.pdf")
                    self.assertNotIn("pdf_ocr", legacy["metadata"])
                    with patch.dict(os.environ, {"PATH": str(poppler_path)}):
                        for payload in (mixed_pages, replacement):
                            stderr = import_file("legacy.pdf", payload)
                            self.assertEqual(find_source("zircon", "legacy.pdf"), legacy)
                            self.assertIn("Reimport with working OCR", stderr)
                            self.assertIn("Reimport with working OCR", last_run()["message"])

                    import_file("legacy.pdf", replacement)
                    self.assertIsNone(last_run()["message"])
                    self.assertIsNone(find_source("zircon", "legacy.pdf"))
                    upgraded = find_source("amber", "legacy.pdf")
                    self.assertEqual(upgraded["id"], legacy["id"])
                    self.assertTrue(upgraded["metadata"]["pdf_ocr"]["complete"])
                    self.assertEqual(list(session.clear.glob("import-*")), [])
                finally:
                    if hub.poll() is None:
                        hub.terminate()
                    hub.wait(timeout=5)
