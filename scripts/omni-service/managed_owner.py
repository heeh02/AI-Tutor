"""Private workstation bootstrap. The interpreter waits before binding or importing the model service."""

import argparse
import asyncio
import base64
from datetime import datetime, timedelta, timezone
import errno
import ipaddress
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import sys
import tempfile
import threading
import uuid


MAX_FRAME = 1024
BOOTSTRAP_SECONDS = 10
TRANSPORT = "omni_tls_v2"
WORK_OBSERVATION = "omni_owner_lifecycle_v1"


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
            token = (first.get("bearer_token") if first and first.get("instance_id") == instance
                     and first.get("op") == "start" and first.get("transport") == TRANSPORT else None)
            if not isinstance(token, str) or not 32 <= len(token) <= 128 or not all(33 <= ord(c) <= 126 for c in token):
                token = None
            grant = ((token, first.get("work_observation") == WORK_OBSERVATION)
                     if token is not None else None)
            notify(lambda: None if bootstrap.done() else bootstrap.set_result(grant))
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


def owner_tls(instance):
    """One in-memory trust domain per owned process. Only the public CA leaves this function."""
    from cryptography import x509
    from cryptography.hazmat.primitives import hashes, serialization
    from cryptography.hazmat.primitives.asymmetric import ec
    from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

    now = datetime.now(timezone.utc)
    validity = (x509.CertificateBuilder().not_valid_before(now - timedelta(minutes=5))
                .not_valid_after(now + timedelta(days=365)))
    ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Omni " + instance)])
    ca_key = ec.generate_private_key(ec.SECP256R1())
    ca = (validity.subject_name(ca_name).issuer_name(ca_name).public_key(ca_key.public_key())
          .serial_number(x509.random_serial_number())
          .add_extension(x509.BasicConstraints(ca=True, path_length=0), critical=True)
          .sign(ca_key, hashes.SHA256()))
    leaf_key = ec.generate_private_key(ec.SECP256R1())
    leaf = (validity.subject_name(x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Omni loopback")]))
            .issuer_name(ca_name).public_key(leaf_key.public_key()).serial_number(x509.random_serial_number())
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .add_extension(x509.SubjectAlternativeName([x509.IPAddress(ipaddress.IPv4Address("127.0.0.1"))]),
                           critical=False)
            .add_extension(x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]), critical=False)
            .sign(ca_key, hashes.SHA256()))
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.minimum_version = ssl.TLSVersion.TLSv1_3
    context.num_tickets = 0
    context.set_alpn_protocols(["http/1.1"])
    # CPython loads certificate chains by path on both Windows and Unix.
    # Any remnant after a hard kill contains only an encrypted leaf key.
    password = secrets.token_hex(32).encode("ascii")
    with tempfile.TemporaryDirectory(prefix="ai-tutor-omni-tls-") as folder:
        chain = Path(folder) / "chain.pem"
        chain.write_bytes(leaf.public_bytes(serialization.Encoding.PEM) +
                          leaf_key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.PKCS8,
                                                 serialization.BestAvailableEncryption(password)))
        context.load_cert_chain(chain, password=password)
    return context, base64.b64encode(ca.public_bytes(serialization.Encoding.DER)).decode("ascii")


async def serve(instance, listener, stop, tls, *, observe_work=None):
    from server import app
    import uvicorn
    app.state.owner_instance = instance
    app.state.owner_stopping = stop.is_set()
    app.state.owner_observe_work = observe_work
    config = uvicorn.Config(app, log_level="warning", access_log=False, timeout_graceful_shutdown=2)
    config.load()
    # Both the packaged Uvicorn and newer versions pass Config.ssl to create_server.
    # The key file has already been removed; the context owns the live key.
    config.ssl = tls
    host = uvicorn.Server(config)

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
        grant = await asyncio.wait_for(bootstrap, BOOTSTRAP_SECONDS)
    except asyncio.TimeoutError:
        return 2
    if grant is None or stop.is_set():
        return 1
    token, observe = grant
    try:
        listener = bind_listener(port)
    except OSError as error:
        in_use = error.errno == errno.EADDRINUSE or getattr(error, "winerror", None) == 10048
        event("bind_failed", reason="port_in_use" if in_use else "bind_failed")
        return 2
    with listener:
        if sys.flags.no_site:
            # Job assignment and exclusive bind precede venv .pth hooks and imports.
            import site
            site.main()
        try:
            tls, public_ca = owner_tls(instance)
        except Exception:
            event("transport_failed")
            return 2
        os.environ["AI_TUTOR_OMNI_TOKEN"] = token
        optional = {"work_observation": WORK_OBSERVATION} if observe else {}
        event("bound", port=listener.getsockname()[1], transport=TRANSPORT, ca_der=public_ca, **optional)
        if observe:
            await serve_app(instance, listener, stop, tls,
                            observe_work=lambda work: event("work_observed", work=work))
        else:
            await serve_app(instance, listener, stop, tls)
    return 0


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--instance", required=True)
    parser.add_argument("--port", type=int, required=True)
    args = parser.parse_args()
    if uuid.UUID(args.instance).hex != args.instance or not 1024 <= args.port <= 65535:
        parser.error("invalid managed Omni instance or port")

    with os.fdopen(os.dup(sys.stdout.fileno()), "w", encoding="ascii") as protocol:
        # Isolate the private pipe before any venv hooks or third-party imports.
        with open(os.devnull, "wb") as sink:
            os.dup2(sink.fileno(), sys.stdout.fileno())

        def emit(value):
            print(json.dumps(value, separators=(",", ":")), file=protocol, flush=True)

        # The control reader can block for the entire model lifetime. Keep it
        # off fd 0: on Windows, native extensions inspect the CRT stdin handle
        # during import and can deadlock behind a pending read on that fd.
        with os.fdopen(os.dup(sys.stdin.fileno()), "rb", buffering=0) as source:
            with open(os.devnull, "rb") as empty:
                os.dup2(empty.fileno(), sys.stdin.fileno())
            return asyncio.run(run(args.instance, args.port, source, emit))


if __name__ == "__main__":
    raise SystemExit(main())
