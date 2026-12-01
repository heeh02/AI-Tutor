"""Event-loop-owned admission for a single blocking Omni engine."""

import asyncio
from collections import deque
from concurrent.futures import Future, ThreadPoolExecutor
from dataclasses import dataclass
from functools import partial
from itertools import count
import time
import uuid

MAX_QUEUED = 8


class WorkInterrupted(Exception):
    def __init__(self, reason):
        super().__init__(reason)
        self.reason = reason


@dataclass
class _Work:
    id: int
    operation: str
    turn: asyncio.Future
    interrupted: asyncio.Future
    call_id: str | None = None
    phase: str = "queued"
    thread_future: Future | None = None


class InferenceLifecycle:
    def __init__(self, instance_id=None, observe_work=None):
        self.instance_id = instance_id or uuid.uuid4().hex
        self.closing = False
        self._executor = ThreadPoolExecutor(max_workers=1, thread_name_prefix="omni-engine")
        self._waiting = {}  # FIFO in insertion order. Only the head can acquire a free lane.
        self._body_reads = set()
        self._active = None
        self._idle = asyncio.Event()
        self._idle.set()
        self._work_ids = count(1)
        self._sequences = count(1)
        self._started = time.monotonic()
        self._events = deque(maxlen=64)
        self._observe_work = observe_work

    def _record(self, work, event, **detail):
        private = event in ("queued", "engine_started")
        if private and self._observe_work is None:
            return
        entry = {
            "seq": next(self._sequences), "work_id": work.id, "operation": work.operation,
            "event": event, "elapsed_ms": round((time.monotonic() - self._started) * 1000), **detail,
        }
        if not private:
            self._events.append(entry)  # Preserve the existing /v1/models event vocabulary.
        if self._observe_work is not None:
            if work.call_id is not None:
                entry = {**entry, "call_id": work.call_id}
            try:
                self._observe_work(entry)
            except OSError:
                self._observe_work = None  # A gone observer cannot decide worker ownership.

    def snapshot(self):
        work = self._active
        return {
            "schema_version": 1, "instance_id": self.instance_id, "queued": len(self._waiting),
            "active": None if work is None else {
                "work_id": work.id, "operation": work.operation,
                "caller_cancelled": work.interrupted.done(),
            },
            "events": list(self._events),
        }

    def _offer_turn(self):
        if not self.closing and self._active is None and self._waiting:
            first = next(iter(self._waiting.values()))
            if not first.turn.done():
                first.turn.set_result(None)

    async def read_request(self, read_body, deadline):
        # Reserve space before reading or decoding large JSON/media. After this
        # returns, the route normalizes and enters run() without yielding.
        if self.closing:
            raise WorkInterrupted("shutdown")
        occupied = len(self._body_reads) + len(self._waiting) + int(self._active is not None)
        if occupied >= MAX_QUEUED + 1:
            raise WorkInterrupted("busy")
        remaining = deadline - asyncio.get_running_loop().time()
        if remaining <= 0:
            raise WorkInterrupted("deadline")
        read = asyncio.create_task(read_body())
        self._body_reads.add(read)
        try:
            return await asyncio.wait_for(read, remaining)
        except asyncio.TimeoutError:
            raise WorkInterrupted("deadline") from None
        except asyncio.CancelledError:
            if self.closing:
                raise WorkInterrupted("shutdown") from None
            raise
        finally:
            self._body_reads.discard(read)

    def _abandon(self, work, reason):
        if work.interrupted.done():
            return
        work.interrupted.set_result(reason)
        phase = work.phase
        if work.thread_future is not None:
            # Only a pending dispatch can be revoked. A running synchronous call
            # keeps its lane until _retire observes actual exit.
            if work.thread_future.cancel():
                phase = "dispatch_pending"
            elif work.thread_future.done():
                phase = "exited"
        self._record(work, "caller_cancelled", reason=reason, phase=phase)
        if self._waiting.pop(work.id, None) is not None:
            self._offer_turn()

    async def _watch_disconnect(self, work, wait_disconnect):
        try:
            await wait_disconnect()
        except asyncio.CancelledError:
            return
        except OSError:
            pass  # The receive channel is already gone.
        except Exception:
            self._abandon(work, "receive_failed")
            return
        self._abandon(work, "disconnect")

    async def _wait_for(self, work, signal, deadline):
        loop = asyncio.get_running_loop()
        timeout = None if deadline is None else max(0, deadline - loop.time())
        done, _ = await asyncio.wait((signal, work.interrupted), timeout=timeout,
                                     return_when=asyncio.FIRST_COMPLETED)
        if self.closing:
            self._abandon(work, "shutdown")
        elif not done or (deadline is not None and loop.time() >= deadline):
            self._abandon(work, "deadline")
        if work.interrupted.done():
            raise WorkInterrupted(work.interrupted.result())

    def _retire(self, work, finished):
        if finished.cancelled():
            self._record(work, "admission_revoked", reason="before_engine_entry")
        else:
            reason = "failed" if finished.exception() is not None else "returned"
            self._record(work, "engine_exited", reason=reason)
        work.phase = "exited"
        work.thread_future = None
        self._active = None
        self._idle.set()
        self._offer_turn()

    async def run(self, operation, function, *, wait_disconnect=None, deadline=None, call_id=None):
        if self.closing:
            raise WorkInterrupted("shutdown")
        if len(self._waiting) >= MAX_QUEUED:
            raise WorkInterrupted("busy")
        loop = asyncio.get_running_loop()
        work = _Work(next(self._work_ids), operation, loop.create_future(), loop.create_future(), call_id)
        self._waiting[work.id] = work
        self._record(work, "queued")
        self._offer_turn()
        watcher = (loop.create_task(self._watch_disconnect(work, wait_disconnect))
                   if wait_disconnect is not None else None)
        try:
            await self._wait_for(work, work.turn, deadline)
            observe_entry = self._observe_work is not None

            def invoke():
                if observe_entry:
                    loop.call_soon_threadsafe(self._record, work, "engine_started")
                return function()

            work.thread_future = self._executor.submit(invoke)
            self._waiting.pop(work.id)
            finished = asyncio.wrap_future(work.thread_future)
            self._active = work
            self._idle.clear()
            work.phase = "running"
            self._record(work, "admitted")
            # Only the private worker future retires the lane. asyncio.wait never
            # propagates a caller cancellation into this completion notification.
            finished.add_done_callback(partial(self._retire, work))
            await self._wait_for(work, finished, deadline)
            return finished.result()
        except asyncio.CancelledError:
            self._abandon(work, "task_cancelled")
            raise
        finally:
            if self._waiting.pop(work.id, None) is not None:
                self._offer_turn()
            if watcher is not None:
                watcher.cancel()

    def begin_close(self):
        if self.closing:
            return
        self.closing = True
        for read in self._body_reads:
            read.cancel()
        for work in list(self._waiting.values()):
            self._abandon(work, "shutdown")
        if self._active is not None:
            self._abandon(self._active, "shutdown")
        # Close submissions immediately, including if this shutdown waiter is cancelled.
        self._executor.shutdown(wait=False)

    async def close(self):
        self.begin_close()
        await self._idle.wait()
        self._executor.shutdown(wait=True)
