import asyncio
from concurrent.futures import Future
from dataclasses import dataclass, field
import io
import json
import os
import socket
import threading
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import wave
import weakref
import uvicorn

from contract import MODEL_ID
from engine import OmniEngine
from inference_lifecycle import MAX_QUEUED, WorkInterrupted
import server


TOKEN = "test-only-local-omni-authorization-token"
CHAT = "/v1/chat/completions"
SPEECH = "/v1/audio/speech"


def synthetic_wave():
    output = io.BytesIO()
    with wave.open(output, "wb") as writer:
        writer.setparams((1, 2, 24000, 0, "NONE", "not compressed"))
        writer.writeframes(b"\x00\x00" * 24)
    return output.getvalue()


@dataclass
class Step:
    fail: bool = False
    entered: asyncio.Event = field(default_factory=asyncio.Event)
    release: threading.Event = field(default_factory=threading.Event)


class BlockingEngine:
    def __init__(self):
        self.loop = asyncio.get_running_loop()
        self.calls = []
        self.active = self.peak = 0
        self.lock = threading.Lock()
        self.steps = {}
        self.wav = synthetic_wave()
        self.release_counts = []

    def step(self, label, *, blocked=False, fail=False):
        item = self.steps[label] = Step(fail=fail)
        if not blocked:
            item.release.set()
        return item

    def enter(self, label):
        step = self.steps[label]
        with self.lock:
            self.calls.append(label)
            self.active += 1
            self.peak = max(self.peak, self.active)
        try:
            self.loop.call_soon_threadsafe(step.entered.set)
            if not step.release.wait(5):
                raise AssertionError("test did not release the blocking engine")
            if step.fail:
                raise RuntimeError("synthetic engine error")
        finally:
            with self.lock:
                self.active -= 1

    def load(self):
        self.enter("load")

    def warmup(self):
        self.enter("warmup")

    def status(self):
        return {"id": MODEL_ID, "local": True}

    def release(self):
        with self.lock:
            self.release_counts.append(self.active)

    def generate(self, payload):
        label = payload["messages"][-1]["content"]
        if payload["audio_output"]:
            label = label.removeprefix("只输出“").removesuffix("”，不要添加其他内容。")
        self.enter(label)
        return {"text": label, "audio": self.wav if payload["audio_output"] else None, "finished": True}


class Exchange:
    """An actual ASGI request to the FastAPI router with a controllable disconnect."""

    def __init__(self, path, body=None, *, timeout=None, token=TOKEN, unfinished=False):
        self.inbox = asyncio.Queue()
        self.output = []
        headers = [(b"authorization", ("Bearer " + token).encode()), (b"content-type", b"application/json")]
        if timeout is not None:
            headers.append((b"x-ai-tutor-timeout-ms", str(timeout).encode()))
        scope = {"type": "http", "asgi": {"version": "3.0"}, "http_version": "1.1", "scheme": "http",
                 "method": "POST" if body is not None else "GET", "path": path, "raw_path": path.encode(),
                 "query_string": b"", "headers": headers, "client": ("127.0.0.1", 1), "server": ("test", 80)}
        self.inbox.put_nowait({"type": "http.request", "body": json.dumps(body).encode(), "more_body": unfinished})

        async def send(message):
            self.output.append(message)

        self.task = asyncio.create_task(server.app(scope, self.inbox.get, send))

    def disconnect(self):
        self.inbox.put_nowait({"type": "http.disconnect"})

    async def finish(self):
        await asyncio.wait_for(asyncio.shield(self.task), 3)
        first, *rest = self.output
        self.status = first["status"]
        self.headers = dict(first["headers"])
        self.body = b"".join(message["body"] for message in rest)
        return self

    def json(self):
        return json.loads(self.body)


class LifecycleTests(unittest.IsolatedAsyncioTestCase):
    async def asyncSetUp(self):
        self.engine = BlockingEngine()
        self.engine.step("load")
        self.engine.step("warmup")
        for replacement in (patch.dict(os.environ, {"AI_TUTOR_OMNI_TOKEN": TOKEN}),
                            patch.object(server, "OmniEngine", return_value=self.engine)):
            replacement.start()
            self.addCleanup(replacement.stop)
        self.exchanges = []
        self.context = server.app.router.lifespan_context(server.app)
        self.exit_task = None

    async def start(self, wait_ready=True):
        await self.context.__aenter__()
        if wait_ready:
            await self.until(lambda: server.app.state.model["ready"])

    def close(self):
        if self.exit_task is None:
            self.exit_task = asyncio.create_task(self.context.__aexit__(None, None, None))
        return self.exit_task

    async def asyncTearDown(self):
        for step in self.engine.steps.values():
            step.release.set()
        for exchange in self.exchanges:
            if not exchange.task.done():
                exchange.task.cancel()
        await asyncio.gather(*(exchange.task for exchange in self.exchanges), return_exceptions=True)
        await asyncio.wait_for(self.close(), 3)

    async def until(self, predicate):
        async def wait():
            while not predicate():
                await asyncio.sleep(0.001)
        await asyncio.wait_for(wait(), 3)

    def status(self):
        return server.app.state.lifecycle.snapshot()

    def request(self, path, body=None, **options):
        exchange = Exchange(path, body, **options)
        self.exchanges.append(exchange)
        return exchange

    def generate(self, path, label, **options):
        if path == CHAT:
            body = {"model": MODEL_ID, "messages": [{"role": "user", "content": label}]}
        else:
            body = {"model": MODEL_ID, "input": label, "voice": "Chelsie", "response_format": "wav"}
        return self.request(path, body, **options)

    async def hold(self, operation="old-text", path=CHAT, **options):
        step = self.engine.step(operation, blocked=True)
        exchange = self.generate(path, operation, **options)
        await asyncio.wait_for(step.entered.wait(), 3)
        return exchange, step

    def assert_retired_before_next(self, first, second):
        events = self.status()["events"]
        self.assertLess(next(e["seq"] for e in events if e["work_id"] == first and e["event"] == "engine_exited"),
                        next(e["seq"] for e in events if e["work_id"] == second and e["event"] == "admitted"))
        self.assertEqual(self.engine.peak, 1)

    async def test_cross_endpoint_success_keeps_json_wav_and_private_observation(self):
        await self.start()
        first, gate = await self.hold()
        first_id = self.status()["active"]["work_id"]
        self.engine.step("new-speech")
        second = self.generate(SPEECH, "new-speech")
        await self.until(lambda: self.status()["queued"] == 1)
        observed = (await self.request("/v1/models").finish()).json()
        runtime = observed["x_ai_tutor"]["runtime"]
        self.assertEqual(observed["data"][0]["id"], MODEL_ID)
        self.assertEqual(runtime["active"], {"operation": "chat", "work_id": first_id, "caller_cancelled": False})
        self.assertNotIn("old-text", json.dumps(runtime))
        self.assertEqual((await self.request("/v1/models", token="wrong").finish()).status, 401)
        health = (await self.request("/health", token="").finish()).json()
        self.assertEqual(health, {"phase": "ready", "ready": True, "error": None, "model": MODEL_ID, "local": True})
        gate.release.set()
        chat = (await first.finish()).json()
        self.assertTrue(chat["x_ai_tutor"]["local_inference"])
        self.assertEqual(chat["choices"], [{"index": 0, "message": {"role": "assistant", "content": "old-text"}, "finish_reason": "stop"}])
        speech = await second.finish()
        self.assertEqual(speech.body, self.engine.wav)
        self.assertEqual(speech.headers[b"x-speech-sample-rate"], b"24000")
        self.assertEqual(speech.headers[b"x-speech-validation"], b"model_text_match_only")
        new_id = next(e["work_id"] for e in self.status()["events"] if e["operation"] == "speech")
        self.assert_retired_before_next(first_id, new_id)

    async def test_queued_task_cancel_and_disconnect_never_enter_engine(self):
        await self.start()
        old, gate = await self.hold()
        for reason in ("task_cancelled", "disconnect"):
            self.engine.step(reason)
            queued = self.generate(SPEECH, reason)
            await self.until(lambda: self.status()["queued"] == 1)
            if reason == "disconnect":
                queued.disconnect()
                response = await queued.finish()
                self.assertEqual((response.status, response.json()["error"]["code"]), (499, "client_disconnected"))
            else:
                queued.task.cancel()
                with self.assertRaises(asyncio.CancelledError):
                    await queued.task
            self.assertEqual(self.status()["queued"], 0)
        gate.release.set()
        await old.finish()
        events = self.status()["events"]
        cancelled = [e for e in events if e["event"] == "caller_cancelled"]
        self.assertEqual([(e["reason"], e["phase"]) for e in cancelled], [("task_cancelled", "queued"), ("disconnect", "queued")])
        for item in cancelled:
            self.assertEqual([e["event"] for e in events if e["work_id"] == item["work_id"]], ["caller_cancelled"])
        self.assertEqual(self.engine.calls, ["load", "warmup", "old-text"])

    async def running_cancel(self, reason):
        await self.start()
        old, gate = await self.hold("stale-speech", SPEECH)
        old_id = self.status()["active"]["work_id"]
        if reason == "disconnect":
            old.disconnect()
            self.assertEqual((await old.finish()).status, 499)
            self.assertNotIn(b"RIFF", old.body)
        else:
            old.task.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await old.task
            self.assertEqual(old.output, [])
        self.assertEqual(self.status()["active"], {"operation": "speech", "work_id": old_id, "caller_cancelled": True})
        self.engine.step("current-text")
        new = self.generate(CHAT, "current-text")
        await self.until(lambda: self.status()["queued"] == 1)
        self.assertNotIn("current-text", self.engine.calls)
        gate.release.set()
        answer = (await new.finish()).json()["choices"][0]["message"]
        self.assertEqual(answer, {"role": "assistant", "content": "current-text"})
        events = self.status()["events"]
        self.assertEqual([(e["event"], e.get("reason")) for e in events if e["work_id"] == old_id],
                         [("admitted", None), ("caller_cancelled", reason), ("engine_exited", "returned")])
        self.assert_retired_before_next(old_id, events[-1]["work_id"])

    async def test_running_task_cancel_discards_late_speech(self):
        await self.running_cancel("task_cancelled")

    async def test_speech_pace_is_validated_and_passed_to_the_owned_engine(self):
        await self.start()
        with patch.object(self.engine, "generate", return_value={"text": "hello", "audio": self.engine.wav,
                                                                "finished": True}) as generate:
            invalid = await Exchange(SPEECH, {"input": "hello", "speed": False}).finish()
            self.assertEqual(invalid.status, 400)
            generate.assert_not_called()
            success = await Exchange(SPEECH, {"input": "hello", "speed": 0.85}).finish()
            self.assertEqual(success.status, 200)
            self.assertEqual(success.headers[b"x-speech-speed"], b"0.85")
            self.assertEqual(generate.call_args.args[0]["speech_speed"], 0.85)
            self.assertEqual(generate.call_args.args[0]["verbatim_text"], "hello")

    async def test_running_asgi_disconnect_discards_late_speech(self):
        await self.running_cancel("disconnect")

    async def test_budget_includes_queue_and_running_work(self):
        await self.start()
        old, gate = await self.hold(timeout=250)
        self.engine.step("expires-in-queue")
        queued = self.generate(SPEECH, "expires-in-queue", timeout=30)
        for request in (queued, old):
            response = await request.finish()
            self.assertEqual((response.status, response.json()["error"]["code"]), (504, "deadline_exceeded"))
        self.assertNotIn("expires-in-queue", self.engine.calls)
        self.assertTrue(self.status()["active"]["caller_cancelled"])
        self.engine.step("current-text")
        new = self.generate(CHAT, "current-text")
        await self.until(lambda: self.status()["queued"] == 1)
        self.assertNotIn("current-text", self.engine.calls)
        gate.release.set()
        self.assertEqual((await new.finish()).json()["choices"][0]["message"]["content"], "current-text")
        expired = [e["phase"] for e in self.status()["events"] if e.get("reason") == "deadline"]
        self.assertEqual(expired, ["queued", "running"])
        self.assertEqual(self.engine.peak, 1)

    async def test_invalid_and_zero_budgets_do_not_dispatch(self):
        await self.start()
        for value in ("-1", "3.4", "300001", "invalid"):
            response = await self.generate(CHAT, "reject", timeout=value).finish()
            self.assertEqual((response.status, response.json()["error"]["code"]), (400, "invalid_timeout"))
        self.assertEqual((await self.generate(SPEECH, "reject", timeout=0).finish()).status, 504)
        self.assertEqual(self.engine.calls, ["load", "warmup"])

    async def test_bounded_queue_declines_excess_work_without_engine_entry(self):
        await self.start()
        old, gate = await self.hold()
        queued = [self.generate(SPEECH, f"queued-{i}") for i in range(MAX_QUEUED)]
        await self.until(lambda: self.status()["queued"] == MAX_QUEUED)
        overflow = await self.generate(CHAT, "overflow").finish()
        self.assertEqual((overflow.status, overflow.json()["error"]["code"]), (503, "service_busy"))
        for request in queued:
            request.disconnect()
        await asyncio.gather(*(request.finish() for request in queued))
        gate.release.set()
        await old.finish()
        self.assertEqual(self.engine.calls, ["load", "warmup", "old-text"])

    async def test_slow_request_bodies_share_the_queue_bound_and_shutdown_cancels_reads(self):
        await self.start()
        running, gate = await self.hold()
        reads = [self.generate(CHAT, "unfinished", unfinished=True) for _ in range(MAX_QUEUED)]
        await self.until(lambda: len(server.app.state.lifecycle._body_reads) == MAX_QUEUED)
        excess = await self.generate(SPEECH, "excess").finish()
        self.assertEqual((excess.status, excess.json()["error"]["code"]), (503, "service_busy"))
        reads[0].disconnect()
        self.assertEqual((await reads[0].finish()).status, 499)
        self.engine.step("fits")
        waiting = self.generate(CHAT, "fits")
        await self.until(lambda: self.status()["queued"] == 1)
        self.close()
        for exchange in [running, waiting, *reads[1:]]:
            stopped = await exchange.finish()
            self.assertEqual((stopped.status, stopped.json()["error"]["code"]), (503, "service_stopping"))
        self.assertEqual(self.status()["active"]["operation"], "chat")
        self.assertTrue(self.status()["active"]["caller_cancelled"])
        self.assertFalse(self.exit_task.done())
        gate.release.set()
        await self.exit_task
        self.assertEqual(self.engine.calls, ["load", "warmup", "old-text"])
        self.assertEqual(len(server.app.state.lifecycle._body_reads), 0)

    async def test_dispatch_or_receive_failure_does_not_strand_next_waiter(self):
        await self.start()
        runtime = server.app.state.lifecycle
        invoked = []

        async def broken_monitor():
            raise RuntimeError("synthetic monitor failure")

        with self.assertRaises(WorkInterrupted) as stopped:
            await runtime.run("chat", lambda: invoked.append("unobservable"), wait_disconnect=broken_monitor)
        self.assertEqual(stopped.exception.reason, "receive_failed")
        submit = runtime._executor.submit
        first = True

        def fail_once(function):
            nonlocal first
            if first:
                first = False
                raise RuntimeError("synthetic dispatch failure")
            return submit(function)

        with patch.object(runtime._executor, "submit", side_effect=fail_once):
            failed, ok = await asyncio.wait_for(asyncio.gather(
                runtime.run("chat", lambda: invoked.append("not-submitted")),
                runtime.run("speech", lambda: invoked.append("next")), return_exceptions=True), 3)
        self.assertIsInstance(failed, RuntimeError)
        self.assertIsNone(ok)
        self.assertEqual(invoked, ["next"])
        self.assertEqual((self.status()["queued"], self.status()["active"]), (0, None))

    async def test_abandoning_a_pending_dispatch_does_not_report_an_engine_exit(self):
        await self.start()
        runtime = server.app.state.lifecycle
        pending = Future()
        with patch.object(runtime._executor, "submit", return_value=pending):
            caller = asyncio.create_task(runtime.run("speech", lambda: self.fail("engine entered")))
            await self.until(lambda: self.status()["active"] is not None)
            work_id = self.status()["active"]["work_id"]
            caller.cancel()
            with self.assertRaises(asyncio.CancelledError):
                await caller
            await self.until(lambda: self.status()["active"] is None)
        self.assertTrue(pending.cancelled())
        observed = [e for e in self.status()["events"] if e["work_id"] == work_id]
        self.assertEqual([e["event"] for e in observed], ["admitted", "caller_cancelled", "admission_revoked"])
        self.assertEqual(observed[1]["phase"], "dispatch_pending")

    async def test_engine_exception_releases_lane_and_preserves_generic_error(self):
        await self.start()
        self.engine.step("fails", fail=True)
        with self.assertLogs(server.LOG, level="ERROR"):
            failure = await self.generate(CHAT, "fails").finish()
        self.assertEqual((failure.status, failure.json()["error"]["code"]), (500, "inference_failed"))
        self.engine.step("recovers")
        self.assertEqual((await self.generate(SPEECH, "recovers").finish()).body, self.engine.wav)
        events = self.status()["events"]
        failed = next(e for e in events if e.get("reason") == "failed")
        self.assert_retired_before_next(failed["work_id"], events[-1]["work_id"])

    async def test_shutdown_waits_for_owned_work_and_rejects_queued_and_new_requests(self):
        await self.start()
        old, gate = await self.hold()
        queued = self.generate(SPEECH, "never")
        await self.until(lambda: self.status()["queued"] == 1)
        external = asyncio.get_running_loop().create_future()
        self.close()
        for request in (old, queued):
            response = await request.finish()
            self.assertEqual((response.status, response.json()["error"]["code"]), (503, "service_stopping"))
        self.assertEqual((await self.generate(CHAT, "new").finish()).status, 503)
        self.assertEqual(self.status()["active"]["operation"], "chat")
        self.assertEqual(server.app.state.model["phase"], "stopping")
        self.assertFalse(self.exit_task.done())
        gate.release.set()
        await self.exit_task
        self.assertIsNone(self.status()["active"])
        self.assertEqual(server.app.state.model["phase"], "stopped")
        self.assertFalse(external.done())
        self.assertEqual(self.engine.calls, ["load", "warmup", "old-text"])
        self.assertEqual(self.engine.release_counts, [0])

    async def shutdown_during_startup(self, stage):
        gate = self.engine.step(stage, blocked=True)
        await self.start(wait_ready=False)
        await asyncio.wait_for(gate.entered.wait(), 3)
        self.close()
        await self.until(lambda: self.status()["active"]["caller_cancelled"])
        self.assertFalse(self.exit_task.done())
        self.assertEqual((server.app.state.model["phase"], server.app.state.model["ready"]), ("stopping", False))
        self.assertFalse(any(e["event"] == "engine_exited" and e["operation"] == stage for e in self.status()["events"]))
        gate.release.set()
        await self.exit_task
        self.assertEqual((server.app.state.model["phase"], server.app.state.model["ready"]), ("stopped", False))
        self.assertEqual(self.status()["events"][-1]["event"], "engine_exited")
        self.assertEqual(self.engine.calls, ["load"] if stage == "load" else ["load", "warmup"])
        self.assertEqual(self.engine.release_counts, [0])

    async def test_shutdown_during_load_keeps_lane_and_skips_warmup(self):
        await self.shutdown_during_startup("load")

    async def test_shutdown_during_warmup_never_publishes_ready(self):
        await self.shutdown_during_startup("warmup")

    async def test_failed_startup_releases_partial_model_before_reporting_error(self):
        self.engine.step("warmup", fail=True)
        with self.assertLogs(server.LOG, level="ERROR"):
            await self.start(wait_ready=False)
            await self.until(lambda: server.app.state.model["phase"] == "error")
        self.assertEqual(self.engine.release_counts, [0])
        self.assertEqual((await self.generate(CHAT, "never").finish()).status, 503)
        self.assertEqual(self.engine.calls, ["load", "warmup"])

    async def test_cancelled_shutdown_waiter_does_not_report_stopped_while_load_runs(self):
        gate = self.engine.step("load", blocked=True)
        await self.start(wait_ready=False)
        await asyncio.wait_for(gate.entered.wait(), 3)
        outer = self.close()
        await self.until(lambda: server.app.state.model["phase"] == "stopping")
        outer.cancel()
        with self.assertRaises(asyncio.CancelledError):
            await outer
        self.exit_task = server.app.state.shutdown_task
        self.assertFalse(self.exit_task.done())
        self.assertEqual(self.engine.release_counts, [])
        gate.release.set()
        await asyncio.wait_for(asyncio.shield(self.exit_task), 3)
        self.assertEqual(server.app.state.model["phase"], "stopped")
        self.assertEqual(self.engine.release_counts, [0])

    async def test_loopback_tcp_close_invalidates_old_result_before_next_http_reply(self):
        await self.start()
        listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        listener.bind(("127.0.0.1", 0))
        listener.listen(8)
        port = listener.getsockname()[1]
        host = uvicorn.Server(uvicorn.Config(server.app, lifespan="off", ws="none", http="h11", log_config=None, access_log=False))
        serving = asyncio.create_task(host.serve(sockets=[listener]))
        connections = []

        async def post(path, body):
            reader, writer = await asyncio.open_connection("127.0.0.1", port)
            connections.append(writer)
            data = json.dumps(body).encode()
            headers = (f"POST {path} HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer {TOKEN}\r\n"
                       f"Content-Type: application/json\r\nContent-Length: {len(data)}\r\nConnection: close\r\n\r\n")
            writer.write(headers.encode() + data)
            await writer.drain()
            return reader, writer

        gate = self.engine.step("tcp-stale", blocked=True)
        self.engine.step("tcp-current")
        try:
            await self.until(lambda: host.started)
            _, first = await post(SPEECH, {"input": "tcp-stale"})
            await asyncio.wait_for(gate.entered.wait(), 3)
            old_id = self.status()["active"]["work_id"]
            first.close()
            await first.wait_closed()
            await self.until(lambda: self.status()["active"]["caller_cancelled"])
            reader, _ = await post(CHAT, {"model": MODEL_ID, "messages": [{"role": "user", "content": "tcp-current"}]})
            await self.until(lambda: self.status()["queued"] == 1)
            gate.release.set()
            reply = await asyncio.wait_for(reader.read(), 3)
            headers, body = reply.split(b"\r\n\r\n", 1)
            self.assertTrue(headers.startswith(b"HTTP/1.1 200"))
            self.assertEqual(json.loads(body)["choices"][0]["message"]["content"], "tcp-current")
            self.assertNotIn(b"tcp-stale", body)
            events = self.status()["events"]
            self.assertEqual([e.get("reason") for e in events if e["work_id"] == old_id], [None, "disconnect", "returned"])
            self.assert_retired_before_next(old_id, events[-1]["work_id"])
        finally:
            gate.release.set()
            for writer in connections:
                writer.close()
                await writer.wait_closed()
            host.should_exit = True
            await asyncio.wait_for(serving, 3)
            listener.close()


class EngineCleanupTests(unittest.TestCase):
    def test_failed_generation_releases_tensor_references_before_cache_cleanup(self):
        class Tensor:
            pass

        observations = []
        reference = None

        def inner():
            nonlocal reference
            tensor = Tensor()
            reference = weakref.ref(tensor)
            raise ValueError("synthetic decode failure")

        def fail(request):
            try:
                inner()
            except ValueError as cause:
                if request["explicit_cause"]:
                    raise RuntimeError("synthetic wrapper") from cause
                raise RuntimeError("synthetic wrapper")

        engine = OmniEngine(".")
        engine.model = engine.processor = object()
        engine.torch = SimpleNamespace(cuda=SimpleNamespace(empty_cache=lambda: observations.append(reference() is None)))
        with patch.object(engine, "_generate", fail):
            for explicit in (False, True):
                with self.subTest(explicit=explicit), self.assertRaises(RuntimeError):
                    engine.generate({"explicit_cause": explicit})
        self.assertEqual(observations, [True, True])
