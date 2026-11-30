"""Synthetic pipe/socket acceptance and a stdlib child for the Rust owner tests."""
import asyncio
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import textwrap
import unittest
import uuid

import managed_owner as owner

TEST_TOKEN = "synthetic-omni-owner-authorization"


def synthetic_port():
    with socket.socket() as free:
        free.bind(("127.0.0.1", 0))
        return free.getsockname()[1]


async def fixture(mode, instance, port):
    # Rust tests only invoke the stdlib modes; no model service imports precede
    # the real bootstrap, identity challenge and exclusive loopback bind.
    async def serve(app_instance, listener, stop):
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

        async def respond(reader, writer):
            try:
                headers = (await reader.readuntil(b"\r\n\r\n")).decode("ascii").split("\r\n")
                fields = dict(line.lower().split(": ", 1) for line in headers[1:] if line)
                size = int(fields.get("content-length", "0"))
                if size:
                    await reader.readexactly(size)
                authorized = fields.get("authorization") == "bearer " + os.environ["AI_TUTOR_OMNI_TOKEN"].lower()
                reply_id = "0" * 32 if mode == "stale" else instance
                is_models = headers[0].startswith("GET /v1/models ")
                if is_models:
                    result = {"object": "list", "data": [{"id": "qwen2_5_omni", "local": True}],
                              "x_ai_tutor": {"runtime": {"schema_version": 1, "instance_id": reply_id,
                                  "active": {"work_id": 1, "operation": "chat", "caller_cancelled": False} if entered.is_set() else None,
                                  "queued": 0, "events": []}}}
                else:
                    entered.set()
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
                    result = {"model": "qwen2_5_omni", "x_ai_tutor": {"local_inference": True},
                              "choices": [{"finish_reason": "stop", "message": {"content": "synthetic"}}]}
                data = json.dumps(result).encode()
                status = "200 OK" if authorized else "401 Unauthorized"
                extra = ""
                if mode == "model-failed" and authorized:
                    status, extra = "503 Service Unavailable", "X-AI-Tutor-Omni-Phase: error\r\n"
                if mode == "http499" and not is_models:
                    status = "499 Client Closed Request"
                if not is_models:
                    answered.set()
                writer.write((f"HTTP/1.1 {status}\r\nContent-Length: {len(data)}\r\nConnection: close\r\n"
                              f"X-AI-Tutor-Omni-Instance: {reply_id}\r\n{extra}\r\n").encode() + data)
                await writer.drain()
            except (OSError, asyncio.IncompleteReadError):
                pass
            finally:
                writer.close()

        host = await asyncio.start_server(respond, sock=listener)
        async with host:
            await stop.wait()
            if mode == "late-stop" and entered.is_set():
                await asyncio.wait_for(answered.wait(), 1)

    def emit(value):
        if value["event"] == "awaiting_owner":
            assert "server" not in sys.modules and "torch" not in sys.modules
        if mode == "wrong-proof" and value["event"] == "identity_confirmed":
            value["challenge"] = "wrong"
        print(json.dumps(value), flush=True)

    if mode == "short-gate":
        owner.BOOTSTRAP_SECONDS = 0.15
    source = open(sys.stdin.fileno(), "rb", buffering=0, closefd=False)
    return await owner.run(instance, port, source, emit, serve)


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
        await self.send("start", bearer_token=TEST_TOKEN)
        self.assertEqual((await self.event())["event"], "bound")
        await self.send("stop", instance=uuid.uuid4().hex)
        async def request_models():
            while True:
                reader, writer = await asyncio.open_connection("127.0.0.1", self.port)
                writer.write((f"GET /v1/models HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n"
                              f"Authorization: Bearer {TEST_TOKEN}\r\n\r\n").encode())
                await writer.drain()
                reply = await reader.read()
                writer.close()
                await writer.wait_closed()
                if reply.startswith(b"HTTP/1.1 200"):
                    return reply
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
