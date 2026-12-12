"""Small HTTP transport/preflight tests, not workstation or browser acceptance."""
import argparse
from contextlib import contextmanager, redirect_stdout
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
from pathlib import Path
import tempfile
import threading
import time
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import release_http_smoke as smoke


@contextmanager
def static_server(files, media_types=None):
    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            content = files.get(self.path)
            self.send_response(200 if content is not None else 404)
            if media_types and self.path in media_types:
                self.send_header("Content-Type", media_types[self.path])
            self.end_headers()
            self.wfile.write(content if content is not None else b"missing")

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    worker = threading.Thread(target=server.serve_forever, daemon=True)
    worker.start()
    try:
        yield smoke.HttpClient(server.server_address[1], "synthetic-local-token")
    finally:
        server.shutdown()
        server.server_close()
        worker.join(timeout=2)


class ReleaseHttpEvidenceTests(unittest.TestCase):
    def test_visual_media_need_the_registered_type_as_well_as_identical_bytes(self):
        content = {"/assets/model.glb": b"glTF", "/assets/texture.png": b"image data"}
        pins = {name[1:]: hashlib.sha256(data).hexdigest() for name, data in content.items()}
        types = {"/assets/model.glb": "model/gltf-binary", "/assets/texture.png": "image/png"}
        with static_server(content, types) as client:
            smoke.verify_served_files(client, pins, {}, check_visual_media=True)
        for asset in types:
            with self.subTest(asset=asset), static_server(content, {**types, asset: "application/octet-stream"}) as client:
                observed = {}
                with self.assertRaisesRegex(smoke.SmokeFailure, "asset_media_type_mismatch"):
                    smoke.verify_served_files(client, pins, observed, check_visual_media=True)
                self.assertEqual(observed[asset[1:]]["sha256"], pins[asset[1:]])
                self.assertEqual(observed[asset[1:]]["content_type"], "application/octet-stream")
                smoke.verify_served_files(client, pins, {})  # Historical install receipts verify the original bytes.

    def test_live_http_hashes_cover_index_wasm_and_texture(self):
        contents = {"index.html": b"<html>Synthetic</html>",
                    "assets/tutor_ui_bg.wasm": b"\0asm\x01\0\0\0",
                    "assets/whale-full.png": b"synthetic texture"}
        files = {name: hashlib.sha256(content).hexdigest() for name, content in contents.items()}
        responses = {"/" if name == "index.html" else "/" + name: content
                     for name, content in contents.items()}
        observed = {}
        with static_server(responses) as client:
            smoke.verify_served_files(client, files, observed)
        self.assertEqual(set(observed), set(files))
        for name, receipt in observed.items():
            self.assertEqual(receipt["http_status"], 200)
            self.assertEqual(receipt["sha256"], files[name])
            self.assertEqual(receipt["bytes"], len(contents[name]))

    def test_changed_http_bytes_keep_both_digests_and_fail(self):
        expected = hashlib.sha256(b"reviewed bytes").hexdigest()
        observed = {}
        with static_server({"/assets/a.js": b"changed bytes"}) as client:
            with self.assertRaisesRegex(smoke.SmokeFailure, "asset_http_hash_mismatch"):
                smoke.verify_served_files(client, {"assets/a.js": expected}, observed)
        self.assertEqual(observed["assets/a.js"]["expected_sha256"], expected)
        self.assertNotEqual(observed["assets/a.js"]["sha256"], expected)

    def test_missing_http_file_records_status_and_fails(self):
        observed = {}
        with static_server({}) as client:
            with self.assertRaisesRegex(smoke.SmokeFailure, "asset_http_status"):
                smoke.verify_served_files(client, {"assets/missing.glb": "0" * 64}, observed)
        self.assertEqual(observed["assets/missing.glb"]["http_status"], 404)

    def test_streamed_wasm_larger_than_api_cap_is_accepted(self):
        wasm = b"\0asm\x01\0\0\0" + b"x" * (4 * 1024 * 1024 + 1)
        expected = hashlib.sha256(wasm).hexdigest()
        observed = {}
        with static_server({"/assets/tutor_ui_bg.wasm": wasm}) as client:
            smoke.verify_served_files(client, {"assets/tutor_ui_bg.wasm": expected}, observed)
        self.assertEqual(observed["assets/tutor_ui_bg.wasm"]["sha256"], expected)

    def test_partial_descriptor_is_retried_until_owned_identity_is_complete(self):
        with tempfile.TemporaryDirectory() as temporary:
            descriptor = Path(temporary) / "server.json"
            descriptor.write_text('{"pid":')
            process = SimpleNamespace(pid=12345, poll=lambda: None)
            info = {"pid": 12345, "port": 9876, "token": "synthetic-token"}
            writer = threading.Thread(target=lambda: (time.sleep(.08), descriptor.write_text(json.dumps(info))))
            writer.start()
            try:
                self.assertEqual(smoke.read_owned_descriptor(descriptor, process, 9876,
                                                            time.monotonic() + 2), info)
            finally:
                writer.join(timeout=2)

    def test_complete_foreign_descriptor_is_rejected_without_echoing_token(self):
        with tempfile.TemporaryDirectory() as temporary:
            descriptor = Path(temporary) / "server.json"
            descriptor.write_text(json.dumps({"pid": 999, "port": 9876, "token": "secret-not-for-report"}))
            with self.assertRaisesRegex(smoke.SmokeFailure, "descriptor_mismatch") as error:
                smoke.read_owned_descriptor(descriptor, SimpleNamespace(pid=12345, poll=lambda: None),
                                            9876, time.monotonic() + 2)
            self.assertNotIn("secret-not-for-report", str(error.exception))

    def test_missing_frozen_manifest_never_starts_process_and_writes_failure(self):
        with tempfile.TemporaryDirectory(prefix="release smoke with spaces ") as temporary:
            root = Path(temporary)
            args = argparse.Namespace(root=root, ui=root / "ui", output=root / "run",
                                      exe=None, manifest=root / "missing.json",
                                      manifest_sha256=None, no_browser=True)
            with patch.object(smoke.subprocess, "Popen") as process, redirect_stdout(io.StringIO()):
                self.assertEqual(smoke.run_smoke(args), 1)
                process.assert_not_called()
            report = json.loads((root / "run/report.json").read_text())
            self.assertFalse(report["passed"])
            self.assertFalse(report["candidate_verified"])
            self.assertFalse(report["browser_requested"])
            self.assertIn("error_type", report)

    def test_output_inside_ui_rejected_before_modifying_candidate(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            ui = root / "ui"
            ui.mkdir()
            args = argparse.Namespace(root=root, ui=ui, output=ui / "run", exe=None)
            with self.assertRaisesRegex(smoke.SmokeFailure, "outside_ui"):
                smoke.run_smoke(args)
            self.assertFalse((ui / "run").exists())

    def test_existing_run_is_not_overwritten(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            output = root / "run"
            output.mkdir()
            original = output / "report.json"
            original.write_text("original evidence")
            args = argparse.Namespace(root=root, ui=root / "ui", output=output, exe=None)
            with self.assertRaises(FileExistsError):
                smoke.run_smoke(args)
            self.assertEqual(original.read_text(), "original evidence")


if __name__ == "__main__":
    unittest.main()
