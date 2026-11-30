"""Portable release-provenance checks. The endpoint fixtures do no model inference."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import socket
import sqlite3
import struct
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from types import SimpleNamespace
from unittest.mock import patch

import c_release_provenance as provenance
from c_probe_common import ProbeError, WaitEnv


COOKIE = "fixtureonly" * 6
NATIVE = os.name == "nt" or sys.platform.startswith("linux")
HTTP_CHILD = """
import http.server, pathlib, sys
class Handler(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers.get('Content-Length', '0')))
        valid = self.headers.get('Cookie') == 'ai_tutor_local=' + 'fixtureonly' * 6 and body == b'fixed'
        result = b'{"verified":true}' if valid else b'{"verified":false}'
        self.send_response(200)
        self.send_header('Content-Type', 'application/json')
        self.send_header('Content-Length', str(len(result)))
        self.end_headers()
        self.wfile.write(result)
    def log_message(self, *args):
        pass
with http.server.ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
    pathlib.Path(sys.argv[1]).write_text(str(server.server_port), encoding='ascii')
    server.serve_forever()
"""


@contextmanager
def recording_listener():
    """Observe the first bytes on a test-owned replacement connection."""
    received = []
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        listener.settimeout(3)
        def receive():
            try:
                with listener.accept()[0] as stream:
                    stream.settimeout(3)
                    received.append(stream.recv(65536))
            except OSError as exc:
                received.append(type(exc).__name__)
        recorder = threading.Thread(target=receive)
        recorder.start()
        try:
            yield listener.getsockname()[1], received
        finally:
            recorder.join(4)
            if recorder.is_alive():
                raise AssertionError("fixture recorder did not exit")


@unittest.skipUnless(NATIVE, "requires Windows IP Helper or Linux procfs")
class EstablishedPeerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.descriptor = self.root / "server.json"
        self.exe = Path(getattr(sys, "_base_executable", sys.executable)).resolve()
        self.pin = provenance._file_hash(self.exe)[1]
        self.report = {"http_samples":[]}
        address = self.root / "child-port"
        self.process = subprocess.Popen([str(self.exe), "-I", "-u", "-c", HTTP_CHILD, str(address)],
                                        stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.addCleanup(self.stop)
        deadline = time.monotonic() + 6
        while True:
            if address.exists() and address.stat().st_size:
                self.port = int(address.read_text(encoding="ascii"))
                break
            self.assertIsNone(self.process.poll(), "synthetic child exited during startup")
            self.assertLess(time.monotonic(), deadline, "synthetic child startup timeout")
            time.sleep(.01)
        self.publish(self.port)

    def stop(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=3)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=3)

    def publish(self, port, *, pid=None, token=COOKIE):
        self.descriptor.write_text(json.dumps({"implementation":"Rust", "token":token,
            "port":port, "pid":self.process.pid if pid is None else pid}), encoding="utf-8")

    def client(self, port=None, pin=None):
        return provenance.verified_client(self.descriptor, self.process, self.exe, pin or self.pin,
                                          self.port if port is None else port, self.report)

    def test_one_descriptor_read_and_every_new_socket_is_verified(self):
        client = self.client()
        # A later descriptor change does not redirect the next connection or
        # replace the credential originally read for this process handle.
        self.publish(1, pid=os.getpid(), token="replaced" * 8)
        for _ in range(2):
            self.assertTrue(client.request("fixed", "/synthetic", method="POST", body=b"fixed").ok()["verified"])
        self.assertEqual(self.report["observed"]["workstation_provenance"]["verified_connections"], 2)
        self.assertEqual([item["sent"] for item in self.report["http_samples"]], [True, True])
        self.assertNotIn(COOKIE, json.dumps(self.report))

    def test_correct_live_candidate_pid_but_different_socket_owner_receives_zero_http(self):
        with recording_listener() as (wrong_port, received):
            self.publish(wrong_port)
            bound = self.client(wrong_port)
            with self.assertRaisesRegex(ProbeError, "workstation_tcp_peer_pid_mismatch"):
                bound.request("fixed", "/synthetic", method="POST", body=b"private fixture text")
        self.assertEqual(received, [b""])
        self.assertFalse(self.report["http_samples"][0]["sent"])
        self.assertEqual(self.report["observed"]["workstation_provenance"]["verified_connections"], 0)

    def test_stopped_handle_cannot_authorize_replacement(self):
        with recording_listener() as (wrong_port, received):
            self.publish(wrong_port)
            bound = self.client(wrong_port)
            self.stop()
            with self.assertRaisesRegex(ProbeError, "owned_workstation_exited"):
                bound.request("fixed", "/synthetic", method="POST", body=b"private fixture text")
        self.assertEqual(received, [b""])

    def test_pid_port_and_executable_hash_are_all_required(self):
        with self.assertRaisesRegex(ProbeError, "running_workstation_binary_mismatch"):
            self.client(pin="0" * 64)
        self.publish(self.port, pid=os.getpid())
        with self.assertRaisesRegex(ProbeError, "owned_workstation_descriptor_mismatch"):
            self.client()
        self.publish(self.port + 1 if self.port < 65535 else self.port - 1)
        with self.assertRaisesRegex(ProbeError, "owned_workstation_descriptor_mismatch"):
            self.client()
        self.assertEqual(self.report["http_samples"], [])


class WindowsTcpTableTests(unittest.TestCase):
    @staticmethod
    def row(server, client, pid, state=5):
        return (struct.pack("<I", state) + socket.inet_aton(server[0]) + struct.pack(">Hxx", server[1])
                + socket.inet_aton(client[0]) + struct.pack(">Hxx", client[1]) + struct.pack("<I", pid))

    def test_established_server_side_exact_four_tuple(self):
        server, client = ("127.0.0.1", 18870), ("127.0.0.1", 53901)
        rows = [
            self.row(server, ("0.0.0.0", 0), 20, state=2),
            self.row(client, server, 30), self.row(server, (client[0], client[1]+1), 40),
            self.row(server, client, 50, state=11), self.row(server, client, 60),
        ]
        table = struct.pack("<I", len(rows)) + b"".join(rows)
        self.assertEqual(provenance._windows_peer_pid(table, server, client), 60)
        self.assertIsNone(provenance._windows_peer_pid(table, server, (client[0], 9)))
        self.assertEqual(provenance._windows_peer_pid(table, client, server), 30)

    def test_truncated_or_ambiguous_table_fails_closed(self):
        server, client = ("127.0.0.1", 18870), ("127.0.0.1", 53901)
        row = self.row(server, client, 990)
        for raw in (b"", struct.pack("<I", 2) + row, struct.pack("<I", 2) + row * 2):
            with self.subTest(size=len(raw)), self.assertRaises(ProbeError):
                provenance._windows_peer_pid(raw, server, client)


class RuntimeAcquisitionTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name)
        self.source = root / "candidate"
        self.installed = root / "installed"
        self.bundle = self.installed / "bin/omni-service"
        for name in provenance.SERVICE_FILES:
            for directory in (self.source / "scripts/omni-service", self.bundle):
                path = directory / name
                path.parent.mkdir(exist_ok=True, parents=True)
                path.write_bytes(("fixture " + name).encode())
        self.venv = self.installed / "runtime/omni-runtime"
        self.home = root / "acquired-base"
        self.site = self.venv / "Lib/site-packages"
        self.site.mkdir(parents=True)
        (self.venv / "Scripts").mkdir()
        (self.venv / "Scripts/python.exe").write_bytes(b"fixed synthetic launcher")
        (self.home / "Lib").mkdir(parents=True)
        (self.home / "python.exe").write_bytes(b"fixed synthetic base interpreter")
        (self.home / "Lib/site.py").write_bytes(b"fixed synthetic site")
        (self.venv / "pyvenv.cfg").write_text("home = " + str(self.home) + "\n", encoding="utf-8")
        (self.site / "engine_dependency.py").write_bytes(b"fixed synthetic package")
        self.pin = provenance.interpreter_manifest(self.venv)

    def verify(self):
        return provenance.verify_omni_bundle(
            self.source, self.installed, self.pin["interpreter_sha256"],
            runtime_manifest_sha256=self.pin["runtime_manifest_sha256"])

    def test_all_installed_programs_and_acquired_redirector_runtime_match(self):
        receipt = self.verify()
        self.assertEqual(set(receipt["programs_sha256"]), set(provenance.SERVICE_FILES))
        self.assertEqual(receipt["interpreter"], self.pin)
        self.assertEqual(self.pin["files_verified"], 5)
        self.assertEqual(self.pin["base_interpreter_sha256"], hashlib.sha256(b"fixed synthetic base interpreter").hexdigest())
        self.assertNotIn(str(self.home), json.dumps(receipt))

    def test_installed_model_implementation_missing_or_altered_rejected(self):
        model = self.bundle / "vendor/modeling_qwen2_5_omni_low_VRAM_mode.py"
        model.unlink()
        with self.assertRaisesRegex(ProbeError, "installed_omni_program_incomplete"):
            self.verify()
        model.write_bytes(b"different implementation")
        with self.assertRaisesRegex(ProbeError, "installed_omni_program_changed"):
            self.verify()

    def test_extra_importable_program_in_installed_bundle_rejected(self):
        (self.bundle / "sitecustomize.py").write_bytes(b"fixture hook")
        with self.assertRaisesRegex(ProbeError, "unfrozen_installed_omni_program"):
            self.verify()

    def test_matching_launcher_does_not_authorize_changed_base_or_site_hooks(self):
        base = self.home / "python.exe"
        original = base.read_bytes()
        base.write_bytes(b"different base executable")
        with self.assertRaisesRegex(ProbeError, "omni_runtime_manifest_mismatch"):
            self.verify()
        base.write_bytes(original)
        (self.site / "acquired.pth").write_text("import fixture_hook\n", encoding="utf-8")
        with self.assertRaisesRegex(ProbeError, "omni_runtime_manifest_mismatch"):
            self.verify()

    def test_literal_site_path_outside_inventory_and_missing_independent_pin_rejected(self):
        outside = self.home.parent / "outside"
        outside.mkdir()
        (self.site / "external.pth").write_text(str(outside) + "\n", encoding="utf-8")
        with self.assertRaisesRegex(ProbeError, "omni_runtime_external_site_path"):
            self.verify()
        with self.assertRaisesRegex(WaitEnv, "omni_acquisition_pins_required"):
            provenance.verify_omni_bundle(self.source, self.installed, self.pin["interpreter_sha256"])


class TeachingSeedTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        root = Path(temp.name).resolve()
        self.source, self.fixture = root / "candidate", root / "teaching"
        for name in provenance.TEACHING_FILES:
            for folder in (self.source, self.fixture):
                path = folder / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("fixed synthetic asset " + name, encoding="utf-8")
        inventory = self.source / "scripts/teaching-runtime-files.txt"
        inventory.parent.mkdir()
        inventory.write_text("\n".join(provenance.TEACHING_FILES) + "\n", encoding="utf-8")
        self.db = self.fixture / "runtime/data/simulator.sqlite3"
        self.db.parent.mkdir(parents=True)
        self.write_db("CREATE TABLE history(input TEXT)")
        self.pin = hashlib.sha256(self.db.read_bytes()).hexdigest()
        self.settings = {"root":str(self.fixture), "isolated":True, "learner_id":"synthetic-learner",
                         "reviewed_synthetic_only":True, "reviewed_simulator_db_sha256":self.pin}

    def write_db(self, statement):
        connection = sqlite3.connect(self.db)
        try:
            connection.execute(statement)
            connection.commit()
        finally:
            connection.close()

    def assert_prelaunch_rejected(self, code, label="direct"):
        import c_release_owner
        report = {"observation":{}, "cleanup":{"confirmed":True}}
        with patch.object(c_release_owner.subprocess, "Popen") as start:
            with self.assertRaisesRegex(ProbeError, code):
                with c_release_owner.profile({label:self.settings}, label, SimpleNamespace(root=self.source), report):
                    self.fail("fixture check admitted an unverified profile")
            start.assert_not_called()
        self.assertNotIn("product_started", report["observation"])

    def test_reviewed_seed_and_three_installed_assets_have_content_receipts(self):
        seed = provenance.verify_teaching_fixture(self.source, self.fixture, self.settings)
        self.assertEqual(seed["reviewed_simulator_db_sha256"], self.pin)
        self.assertTrue(seed["operator_reviewed_synthetic_only"] and seed["sqlite_sidecars_absent"])
        self.assertEqual(set(seed["installed_teaching_files_sha256"]), set(provenance.TEACHING_FILES))
        self.assertNotIn(str(self.fixture), json.dumps(seed))

    def test_each_teaching_profile_requires_explicit_review_and_independent_pin_before_launch(self):
        self.settings["reviewed_synthetic_only"] = False
        for label in ("denied", "permitted", "direct", "cancelled", "late"):
            with self.subTest(label=label):
                self.assert_prelaunch_rejected("independent_synthetic_teaching_seed_review_required", label)
        self.settings["reviewed_synthetic_only"] = True
        self.settings["reviewed_simulator_db_sha256"] = "not-a-digest"
        self.assert_prelaunch_rejected("independent_synthetic_teaching_seed_review_required")

    def test_altered_history_or_unmerged_sqlite_sidecars_block_process_start(self):
        for suffix in ("-wal", "-shm", "-journal"):
            sidecar = Path(str(self.db) + suffix)
            sidecar.write_bytes(b"unapproved fixture sidecar")
            with self.subTest(suffix=suffix):
                self.assert_prelaunch_rejected("simulator_seed_requires_closed_checkpoint")
            sidecar.unlink()
        self.write_db("INSERT INTO history VALUES ('unreviewed prior statement')")
        self.assert_prelaunch_rejected("reviewed_simulator_db_mismatch")

    def test_changed_prompt_or_schema_blocks_launch_with_the_correct_seed(self):
        for name in provenance.TEACHING_FILES:
            path = self.fixture / name
            original = path.read_bytes()
            path.write_bytes(b"altered teaching fixture")
            with self.subTest(asset=name):
                self.assert_prelaunch_rejected("installed_teaching_asset_mismatch")
            path.write_bytes(original)


if __name__ == "__main__":
    unittest.main()
