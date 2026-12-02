"""Synthetic pipe/socket acceptance and a stdlib child for the Rust owner tests."""
import asyncio
import base64
import io
from itertools import count
import json
import os
from pathlib import Path
import socket
import ssl
import subprocess
import sys
import tempfile
import textwrap
import threading
import unittest
import uuid

import managed_owner as owner

TEST_TOKEN = "synthetic-omni-owner-authorization"


def synthetic_port():
    with socket.socket() as free:
        free.bind(("127.0.0.1", 0))
        return free.getsockname()[1]


async def fixture(mode, instance, port):
    # All Rust modes use the real owned bootstrap and TLS, with synthetic model responses.
    mode, _, proof_path = mode.partition("=")
    async def serve(app_instance, listener, stop, tls, *, observe_work=None):
        from inference_lifecycle import InferenceLifecycle, WorkInterrupted
        lifecycle = InferenceLifecycle(instance, observe_work) if mode == "observed-work" else None
        if mode == "wire" and os.name == "posix":
            # Read the actual process descriptor selected by the Rust owner.
            assert os.path.samestat(os.fstat(2), os.stat(os.devnull))
        if mode == "hang":
            await asyncio.Event().wait()
            return
        if mode == "descendant":
            # Windows-only Job fixture. The worker outlives the cooperative
            # interpreter. The owning Job must account for and retire it.
            assert os.name == "nt"
            child = subprocess.Popen([sys.executable, "-S", "-c", "import time; time.sleep(20)"],
                                     stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            await stop.wait()
            assert child.poll() is None
            return

        entered, answered = asyncio.Event(), asyncio.Event()

        connections = count(1)
        clients = set()

        async def respond(reader, writer):
            connection = next(connections)
            clients.add(writer)
            try:
                while True:
                    headers = (await reader.readuntil(b"\r\n\r\n")).decode("ascii").split("\r\n")
                    fields = dict(line.lower().split(": ", 1) for line in headers[1:] if line)
                    if mode == "exit-before-body" and headers[0].startswith("POST /v1/chat/completions "):
                        os._exit(24)  # An authenticated session received headers; the test still holds all body bytes.
                    size = int(fields.get("content-length", "0"))
                    body = await reader.readexactly(size)
                    authorized = fields.get("authorization") == "bearer " + os.environ["AI_TUTOR_OMNI_TOKEN"].lower()
                    reply_id = "0" * 32 if mode == "stale" else instance
                    is_models = headers[0].startswith("GET /v1/models ")
                    is_speech = headers[0].startswith("POST /v1/audio/speech ")
                    if is_models:
                        result = {"object": "list", "data": [{"id": "qwen2_5_omni", "local": True}],
                                  "x_ai_tutor": {"runtime": {"schema_version": 1, "instance_id": reply_id,
                                      "active": {"work_id": 1, "operation": "chat", "caller_cancelled": False} if entered.is_set() else None,
                                      "queued": 0, "events": []}}}
                    else:
                        entered.set()
                        if lifecycle is not None:
                            from time import monotonic, sleep
                            def work():
                                if b"hold-observed-work" in body:
                                    deadline = monotonic() + 10
                                    while not Path(proof_path).is_file() and monotonic() < deadline:
                                        sleep(.01)
                            try:
                                await lifecycle.run("speech" if is_speech else "chat", work, call_id=fields.get("x-ai-tutor-omni-call"),
                                                    wait_disconnect=lambda: reader.read(1))
                            except WorkInterrupted:
                                break
                        if mode in {"drop-after-body", "hold-after-body"}:
                            assert authorized and b"test-missing-reply" in body
                            with Path(proof_path).open("ab") as proof:
                                proof.write(b"POST\n")
                            if mode == "hold-after-body":
                                await stop.wait()
                            break
                        if mode == "exit-during-request":
                            # A short-lived fixture holds only this already accepted
                            # socket. The model owner exits while the HTTP read is
                            # still pending, isolating OS exit from a TCP EOF race.
                            assert os.name == "posix"
                            descriptor = writer.get_extra_info("socket").fileno()
                            code = ("import socket,sys; s=socket.socket(fileno=int(sys.argv[1])); "
                                    "s.settimeout(4); s.recv(1); s.close()")
                            subprocess.Popen([sys.executable, "-S", "-c", code, str(descriptor)],
                                             pass_fds=(descriptor,), stdin=subprocess.DEVNULL,
                                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
                            os._exit(23)
                        if mode == "late-stop":
                            await asyncio.wait_for(stop.wait(), 8)
                        if mode == "stale-answer":
                            reply_id = "0" * 32
                        if mode == "retire-listener":
                            host.close()
                        result = {"model": "qwen2_5_omni", "x_ai_tutor": {"local_inference": True},
                                  "choices": [{"finish_reason": "stop", "message": {"content": "synthetic"}}]}
                        if mode == "pool":
                            result["fixture_connection"] = connection
                        if mode == "oversize-teaching":
                            result["choices"][0]["message"]["content"] = "x" * (512 * 1024)
                        if mode == "bad-wav":
                            result["choices"][0]["message"]["audio"] = {
                                "format": "wav", "sample_rate": 24000, "transcript": "synthetic",
                                "data": base64.b64encode(b"RIFF" + bytes(4) + b"WAVE" + bytes(32)).decode()}
                    data = json.dumps(result).encode()
                    status = "200 OK" if authorized else "401 Unauthorized"
                    extra = ""
                    if lifecycle is not None and is_speech and authorized:
                        import wave
                        stream = io.BytesIO()
                        with wave.open(stream, "wb") as wav:
                            wav.setparams((1, 2, 24000, 0, "NONE", ""))
                            wav.writeframes(b"\x01\x00" * 480)
                        data = stream.getvalue()
                        extra = ("Content-Type: audio/wav\r\nX-Speech-Validation: model_text_match_only\r\n"
                                 f"X-Speech-Speed: {json.loads(body).get('speed', 1.0)}\r\n")
                    if mode == "model-failed" and authorized:
                        status, extra = "503 Service Unavailable", "X-AI-Tutor-Omni-Phase: error\r\n"
                    if mode == "http499" and not is_models:
                        status = "499 Client Closed Request"
                    if not is_models:
                        answered.set()
                    keep_alive = mode in {"pool", "record-proof"} and b"close-pool" not in body
                    connection_header = "keep-alive" if keep_alive else "close"
                    writer.write((f"HTTP/1.1 {status}\r\nContent-Length: {len(data)}\r\nConnection: {connection_header}\r\n"
                                  f"X-AI-Tutor-Omni-Instance: {reply_id}\r\n{extra}\r\n").encode() + data)
                    await writer.drain()
                    if not keep_alive:
                        break
            except (OSError, asyncio.IncompleteReadError):
                pass
            finally:
                clients.discard(writer)
                writer.close()

        host = await asyncio.start_server(respond, sock=listener, ssl=tls)
        async with host:
            await stop.wait()
            if lifecycle is not None:
                lifecycle.begin_close()
                await lifecycle.close()
            if mode == "hold-stop":
                await asyncio.Event().wait()
            if mode == "late-stop" and entered.is_set():
                await asyncio.wait_for(answered.wait(), 1)
            for client in clients:
                client.close()

    def emit(value):
        if value["event"] == "awaiting_owner":
            assert "server" not in sys.modules and "torch" not in sys.modules
        if mode == "wrong-proof" and value["event"] == "identity_confirmed":
            value["challenge"] = "wrong"
        if mode == "record-proof" and value["event"] == "identity_confirmed":
            Path(proof_path).write_text(value["challenge"], encoding="ascii")
        if mode == "replay-proof" and value["event"] == "identity_confirmed":
            value["challenge"] = Path(proof_path).read_text(encoding="ascii")
        if mode == "legacy" and value["event"] == "bound":
            value.pop("transport")
        if mode == "old-observer" and value["event"] == "bound":
            value.pop("work_observation", None)
        if mode == "bad-anchor" and value["event"] == "bound":
            value["ca_der"] = "aW52YWxpZA=="
        print(json.dumps(value), flush=True)

    if mode == "short-gate":
        owner.BOOTSTRAP_SECONDS = 0.15
    source = open(sys.stdin.fileno(), "rb", buffering=0, closefd=False)
    return await owner.run(instance, port, source, emit, serve)


def replacement(port):
    """An unrelated TLS sink on a recycled port. Count decrypted bytes and report no contents."""
    import site
    site.main()
    tls, _ = owner.owner_tls(uuid.uuid4().hex)
    print(json.dumps({"event": "prepared"}), flush=True)
    source = open(sys.stdin.fileno(), "rb", buffering=0, closefd=False)
    if source.readline().strip() != b"bind":
        return
    done = threading.Event()

    def wait_for_cleanup():
        source.readline()  # The test owns this independent fixture through its private pipe.
        done.set()

    threading.Thread(target=wait_for_cleanup, daemon=True).start()
    with owner.bind_listener(port) as listener:
        listener.settimeout(0.1)
        print(json.dumps({"event": "listening"}), flush=True)
        while not done.is_set():
            try:
                connection, _ = listener.accept()
            except TimeoutError:
                continue
            count_bytes = 0
            authorized_session = False
            first_record = "empty"
            with connection:
                connection.settimeout(3)
                try:
                    prefix = connection.recv(5, socket.MSG_PEEK)
                    if prefix.startswith(b"\x16\x03"):
                        first_record = "tls_handshake"
                        with tls.wrap_socket(connection, server_side=True) as session:
                            authorized_session = True
                            count_bytes = len(session.recv(32768))
                    elif prefix:
                        first_record = "plaintext"
                        count_bytes = len(connection.recv(32768))
                except OSError:
                    pass
            print(json.dumps({"event": "connection", "tls_established": authorized_session,
                              "first_record": first_record, "http_bytes": count_bytes}), flush=True)


class OwnerTests(unittest.IsolatedAsyncioTestCase):
    async def spawn(self, mode="asgi", port=None):
        self.port = port or synthetic_port()
        self.instance = uuid.uuid4().hex
        scripts = Path(__file__).resolve().parent
        env = os.environ.copy()
        if mode == "asgi":
            # Execute the exact managed entry and its -S activation policy. A test
            # site hook records activation and substitutes only the model object.
            folder = tempfile.TemporaryDirectory()
            self.addCleanup(folder.cleanup)
            self.site_marker = Path(folder.name) / "site-activated"
            (Path(folder.name) / "sitecustomize.py").write_text(textwrap.dedent('''
                from pathlib import Path
                import os
                import stat
                # The activated native libraries must see a device on stdin.
                # The owner's control pipe still accepts stop after activation.
                assert stat.S_ISCHR(os.fstat(0).st_mode)
                import server
                class ReadyEngine:
                    def __init__(self, root): pass
                    def load(self): pass
                    warmup = release = load
                    def status(self): return {"id": "qwen2_5_omni", "local": True}
                server.OmniEngine = ReadyEngine
                Path(os.environ["C5_SYNTHETIC_SITE_MARKER"]).touch()
            '''), encoding="utf-8")
            env["PYTHONPATH"] = os.pathsep.join([folder.name, str(scripts), env.get("PYTHONPATH", "")])
            env["C5_SYNTHETIC_SITE_MARKER"] = str(self.site_marker)
            args = [str(scripts / "managed_owner.py"), "--instance", self.instance, "--port", str(self.port)]
        else:
            args = [str(Path(__file__).resolve()), "--fixture", mode, self.instance, str(self.port)]
        self.child = await asyncio.create_subprocess_exec(
            sys.executable, "-S", "-u", *args, env=env,
            stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.DEVNULL)
        self.addAsyncCleanup(self.cleanup_child)
        first = await self.event()
        self.interpreter_pid = first["interpreter_pid"]
        self.assertIs(type(self.interpreter_pid), int)
        self.assertGreater(self.interpreter_pid, 0)
        self.assertEqual(first, {"schema_version": 1, "instance_id": self.instance,
                                 "event": "awaiting_owner", "interpreter_pid": self.interpreter_pid})

    async def cleanup_child(self):
        if self.child.returncode is None:
            self.child.stdin.close()
            try:
                await asyncio.wait_for(self.child.wait(), 2)
            except asyncio.TimeoutError:
                self.child.kill()
                await self.child.wait()

    async def event(self):
        data = await asyncio.wait_for(self.child.stdout.readline(), 3)
        return json.loads(data)

    async def send(self, op, *, instance=None, **detail):
        frame = {"schema_version": 1, "instance_id": instance or self.instance, "op": op, **detail}
        self.child.stdin.write(json.dumps(frame).encode() + b"\n")
        await self.child.stdin.drain()

    async def start_tls(self):
        await self.send("start", bearer_token=TEST_TOKEN, transport=owner.TRANSPORT)
        bound = await self.event()
        self.assertEqual((bound["event"], bound["transport"], bound["port"], bound["instance_id"]),
                         ("bound", owner.TRANSPORT, self.port, self.instance))
        self.assertLessEqual(len(json.dumps(bound).encode()) + 1, owner.MAX_FRAME)
        context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        context.minimum_version = ssl.TLSVersion.TLSv1_3
        context.load_verify_locations(cadata=base64.b64decode(bound["ca_der"], validate=True))
        return context

    async def identify(self):
        nonce = uuid.uuid4().hex
        await self.send("identify", challenge=nonce)
        self.assertEqual(await self.event(), {"schema_version": 1, "instance_id": self.instance,
                         "event": "identity_confirmed", "interpreter_pid": self.interpreter_pid, "challenge": nonce})

    async def test_gated_interpreter_then_real_http_and_correct_instance_shutdown(self):
        await self.spawn()
        self.assertFalse(self.site_marker.exists())
        with self.assertRaises(ConnectionRefusedError):
            await asyncio.open_connection("127.0.0.1", self.port)
        await self.identify()
        self.assertFalse(self.site_marker.exists())
        with self.assertRaises(ConnectionRefusedError):
            await asyncio.open_connection("127.0.0.1", self.port)
        tls = await self.start_tls()
        await self.send("stop", instance=uuid.uuid4().hex)
        async def request_models():
            while True:
                if self.child.returncode is not None:
                    self.fail(f"Managed interpreter exited before HTTP readiness (exit {self.child.returncode})")
                try:
                    reader, writer = await asyncio.open_connection("127.0.0.1", self.port, ssl=tls)
                except ConnectionRefusedError:
                    await asyncio.sleep(0.01)
                    continue
                try:
                    self.assertEqual(writer.get_extra_info("ssl_object").version(), "TLSv1.3")
                    writer.write((f"GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n"
                                  f"Authorization: Bearer {TEST_TOKEN}\r\n\r\n").encode())
                    await writer.drain()
                    reply = await reader.read()
                finally:
                    writer.close()
                    await writer.wait_closed()
                if reply.startswith(b"HTTP/1.1 200 "):
                    return reply
                self.assertTrue(reply.startswith(b"HTTP/1.1 503 "), "Unexpected status during ASGI readiness")
                self.assertIn(b"x-ai-tutor-omni-instance: " + self.instance.encode(),
                              reply.split(b"\r\n\r\n", 1)[0].lower())
                await asyncio.sleep(0.01)
        reply = await asyncio.wait_for(request_models(), 5)
        headers, body = reply.split(b"\r\n\r\n", 1)
        self.assertIn(b"x-ai-tutor-omni-instance: " + self.instance.encode(), headers.lower())
        self.assertEqual(json.loads(body)["x_ai_tutor"]["runtime"]["instance_id"], self.instance)
        self.assertTrue(self.site_marker.exists())
        await self.send("stop")
        self.assertEqual(await asyncio.wait_for(self.child.wait(), 4), 0)
        with self.assertRaises(ConnectionRefusedError):
            await asyncio.open_connection("127.0.0.1", self.port)

    async def test_wrong_instance_cannot_bootstrap_or_open_port(self):
        await self.spawn()
        await self.send("identify", instance=uuid.uuid4().hex, challenge=uuid.uuid4().hex)
        self.assertNotEqual(await asyncio.wait_for(self.child.wait(), 2), 0)
        with self.assertRaises(ConnectionRefusedError):
            await asyncio.open_connection("127.0.0.1", self.port)

    async def test_plaintext_protocol_request_fails_closed_before_listener_or_site(self):
        await self.spawn()
        await self.identify()
        await self.send("start", bearer_token=TEST_TOKEN)
        self.assertNotEqual(await asyncio.wait_for(self.child.wait(), 2), 0)
        self.assertFalse(self.site_marker.exists())
        with self.assertRaises(ConnectionRefusedError):
            await asyncio.open_connection("127.0.0.1", self.port)

    async def test_old_trust_anchor_rejected_on_new_owner_at_same_port(self):
        await self.spawn(mode="wire-tls")
        await self.identify()
        first = await self.start_tls()
        await self.send("stop")
        self.assertEqual(await asyncio.wait_for(self.child.wait(), 3), 0)
        old_instance = self.instance
        await self.spawn(mode="wire-tls", port=self.port)
        await self.identify()
        current = await self.start_tls()
        self.assertNotEqual(self.instance, old_instance)
        with self.assertRaises(ssl.SSLCertVerificationError):
            await asyncio.open_connection("127.0.0.1", self.port, ssl=first)
        _, writer = await asyncio.open_connection("127.0.0.1", self.port, ssl=current)
        writer.close()
        await writer.wait_closed()

    async def test_silent_owner_expires_at_gate_without_loading(self):
        await self.spawn(mode="short-gate")
        self.assertEqual(await asyncio.wait_for(self.child.wait(), 2), 2)
        self.assertEqual(await self.child.stdout.read(), b"")

    async def test_owner_eof_after_identity_prevents_start(self):
        await self.spawn()
        await self.identify()
        self.child.stdin.close()
        self.assertNotEqual(await asyncio.wait_for(self.child.wait(), 2), 0)
        self.assertEqual(await self.child.stdout.read(), b"")

    def test_control_reader_rejects_oversize_truncated_and_wrong_version(self):
        for line in (b"{" + b" " * 1024 + b"}\n", b"{}", b'{"schema_version":true}\n', b"[]\n"):
            with self.assertRaises(ValueError):
                owner.read_frame(io.BytesIO(line))


if __name__ == "__main__" and len(sys.argv) == 5 and sys.argv[1] == "--fixture":
    raise SystemExit(asyncio.run(fixture(sys.argv[2], sys.argv[3], int(sys.argv[4]))))
if __name__ == "__main__" and len(sys.argv) == 3 and sys.argv[1] == "--replacement":
    replacement(int(sys.argv[2]))
