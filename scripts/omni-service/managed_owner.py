"""Private workstation bootstrap. The interpreter waits before binding or importing the model service."""

import argparse
import asyncio
import errno
import json
import os
import socket
import sys
import threading
import uuid


MAX_FRAME = 1024
BOOTSTRAP_SECONDS = 10


def read_frame(source):
    line = source.readline(MAX_FRAME + 1)
    if not line:
        return None
    if len(line) > MAX_FRAME or not line.endswith(b"\n"):
        raise ValueError("invalid_owner_frame")
    obj = json.loads(line)
    if not isinstance(obj, dict) or type(obj.get("schema_version")) is not int or obj["schema_version"] != 1:
        raise ValueError("invalid_owner_version")
    return obj


def start_controls(source, instance, loop, bootstrap, stop, confirm):
    def notify(callback):
        try:
            loop.call_soon_threadsafe(callback)
        except RuntimeError:
            pass  # The owning event loop has already exited.

    def read_controls():
        try:
            identity = read_frame(source)
            challenge = identity.get("challenge") if identity and identity.get("instance_id") == instance and identity.get("op") == "identify" else None
            if not isinstance(challenge, str) or len(challenge) != 32 or any(c not in "0123456789abcdef" for c in challenge):
                notify(lambda: None if bootstrap.done() else bootstrap.set_result(None))
                return
            confirm(challenge)
            first = read_frame(source)
            token = first.get("bearer_token") if first and first.get("instance_id") == instance and first.get("op") == "start" else None
            if not isinstance(token, str) or not 32 <= len(token) <= 128 or not all(33 <= ord(c) <= 126 for c in token):
                token = None
            notify(lambda: None if bootstrap.done() else bootstrap.set_result(token))
            if token is None:
                return
            while True:
                command = read_frame(source)
                if command is None or command.get("instance_id") == instance:
                    break  # This instance's stop, invalid control, or owner EOF all close admission.
                # A late control for another instance cannot stop the current one.
        except (OSError, UnicodeError, ValueError):
            notify(lambda: None if bootstrap.done() else bootstrap.set_result(None))
        finally:
            notify(stop.set)

    # Use an unbuffered OS input in main. A pending pipe read cannot keep Python
    # alive or leave a buffered-stdin lock held during interpreter finalization.
    threading.Thread(target=read_controls, name="omni-owner-input", daemon=True).start()


def bind_listener(port):
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        if os.name == "nt":
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_EXCLUSIVEADDRUSE, 1)
        else:
            listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        listener.bind(("127.0.0.1", port))
        listener.listen(64)
        return listener
    except BaseException:
        listener.close()
        raise


async def serve(instance, listener, stop):
    # The parent has established ownership of the actual interpreter and this
    # interpreter holds the listener before either FastAPI or the model imports.
    if sys.flags.no_site:
        # The workstation starts with -S so a venv .pth hook cannot create
        # workers before assignment. Enable the installed venv after the gate.
        import site
        site.main()
    from server import app
    import uvicorn
    app.state.owner_instance = instance
    app.state.owner_stopping = stop.is_set()
    host = uvicorn.Server(uvicorn.Config(app, log_level="warning", access_log=False,
                                         timeout_graceful_shutdown=2))

    async def stop_service():
        await stop.wait()
        app.state.owner_stopping = True
        lifecycle = getattr(app.state, "lifecycle", None)
        if lifecycle is not None:
            lifecycle.begin_close()
            app.state.model.update(phase="stopping", ready=False)
        # Uvicorn returns before its lifespan shutdown if should_exit is already
        # set during startup. Reach the serving loop, then request graceful exit.
        while not host.started:
            await asyncio.sleep(0.01)
        host.should_exit = True

    watcher = asyncio.create_task(stop_service())
    try:
        await host.serve(sockets=[listener])
    finally:
        watcher.cancel()
        await asyncio.gather(watcher, return_exceptions=True)


async def run(instance, port, source, emit, serve_app=serve):
    loop = asyncio.get_running_loop()
    bootstrap = loop.create_future()
    stop = asyncio.Event()

    def event(name, **details):
        emit({"schema_version": 1, "instance_id": instance, "event": name, **details})

    event("awaiting_owner", interpreter_pid=os.getpid())
    start_controls(source, instance, loop, bootstrap, stop,
                   lambda nonce: event("identity_confirmed", interpreter_pid=os.getpid(), challenge=nonce))
    try:
        token = await asyncio.wait_for(bootstrap, BOOTSTRAP_SECONDS)
    except asyncio.TimeoutError:
        return 2
    if token is None or stop.is_set():
        return 1
    try:
        listener = bind_listener(port)
    except OSError as error:
        in_use = error.errno == errno.EADDRINUSE or getattr(error, "winerror", None) == 10048
        event("bind_failed", reason="port_in_use" if in_use else "bind_failed")
        return 2
    with listener:
        os.environ["AI_TUTOR_OMNI_TOKEN"] = token
        event("bound", port=listener.getsockname()[1])
        await serve_app(instance, listener, stop)
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--instance", required=True)
    parser.add_argument("--port", type=int, required=True)
    args = parser.parse_args()
    if uuid.UUID(args.instance).hex != args.instance or not 1024 <= args.port <= 65535:
        parser.error("invalid managed Omni instance or port")

    def emit(value):
        print(json.dumps(value, separators=(",", ":")), flush=True)
        if value["event"] == "bound":
            # Keep the protocol pipe free of all subsequent third-party model output.
            with open(os.devnull, "wb") as sink:
                os.dup2(sink.fileno(), sys.stdout.fileno())

    source = open(sys.stdin.fileno(), "rb", buffering=0, closefd=False)
    return asyncio.run(run(args.instance, args.port, source, emit))


if __name__ == "__main__":
    raise SystemExit(main())
