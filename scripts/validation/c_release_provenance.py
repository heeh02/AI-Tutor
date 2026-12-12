"""Bind C release evidence to a held candidate process and its acquired Omni runtime.

The acquisition command only reads files. Capture its output independently when
accepting the runtime and place its two pins in the frozen release-slot file:

    python scripts/validation/c_release_provenance.py --omni-runtime <venv>
    python scripts/validation/c_release_provenance.py --reviewed-teaching-root <closed-fixture>
"""
import argparse
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import socket
import stat
import struct
import sys
import threading
import time

from c_probe_common import Loopback, ProbeError, check, parse_object, require_env


SERVICE_FILES = (
    "server.py", "engine.py", "contract.py", "inference_lifecycle.py", "managed_owner.py",
    "vendor/__init__.py", "vendor/modeling_qwen2_5_omni_low_VRAM_mode.py",
    "vendor/source.json", "vendor/QWEN_LICENSE",
)
TEACHING_FILES = (
    "prompts/tutor-agent.md", "prompts/tutor_core.md",
    "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json",
)
_HASH = re.compile(r"[a-f0-9]{64}\Z")
_LOOPBACK = "127.0.0.1"
_TABLE_LIMIT = 64 * 1024 * 1024


def _pin(value):
    return isinstance(value, str) and _HASH.fullmatch(value) is not None


def _file_hash(path):
    with path.open("rb") as entry:
        before = os.fstat(entry.fileno())
        check(stat.S_ISREG(before.st_mode), "provenance_regular_file_required")
        digest = hashlib.file_digest(entry, "sha256").hexdigest()
        after = os.fstat(entry.fileno())
    check((before.st_size, before.st_mtime_ns) == (after.st_size, after.st_mtime_ns),
          "provenance_file_changed_during_read")
    return after.st_size, digest


def _process_image(process):
    # Always use the already retained child handle. No release path opens a
    # process for mutation, or relies only on a numeric PID returned in JSON.
    if os.name == "nt":
        import ctypes
        from ctypes import wintypes as w
        fn = ctypes.WinDLL("kernel32", use_last_error=True).QueryFullProcessImageNameW
        fn.argtypes = [w.HANDLE, w.DWORD, w.LPWSTR, ctypes.POINTER(w.DWORD)]
        fn.restype = w.BOOL
        capacity = w.DWORD(32768)
        name = ctypes.create_unicode_buffer(capacity.value)
        check(fn(int(process._handle), 0, name, ctypes.byref(capacity)), "workstation_image_query_failed")
        return Path(name.value)
    if sys.platform.startswith("linux"):
        return Path("/proc") / str(process.pid) / "exe"
    require_env(False, "workstation_peer_verification_platform_required")


def _windows_table():
    import ctypes
    from ctypes import wintypes as w
    fn = ctypes.WinDLL("iphlpapi", use_last_error=True).GetExtendedTcpTable
    fn.argtypes = [ctypes.c_void_p, ctypes.POINTER(w.DWORD), w.BOOL, w.ULONG, ctypes.c_int, w.ULONG]
    fn.restype = w.DWORD
    # AF_INET, TCP_TABLE_OWNER_PID_ALL. Retry resize races without an
    # unbounded allocation if unrelated host connections are changing.
    size, buffer = w.DWORD(0), None
    for _ in range(5):
        result = fn(buffer, ctypes.byref(size), False, socket.AF_INET, 5, 0)
        if result == 0 and buffer is not None:
            return buffer.raw[:size.value]
        check(result in (0, 122) and 4 <= size.value <= _TABLE_LIMIT, "workstation_tcp_table_unavailable")
        buffer = ctypes.create_string_buffer(size.value)
    raise ProbeError("workstation_tcp_table_unavailable")


def _windows_peer_pid(table, server, client):
    # MIB_TCPROW_OWNER_PID stores IPv4 and the first two port bytes in network
    # order. PID and state are little-endian DWORDs. Match the server half of
    # this ESTABLISHED connection, including the client's ephemeral port.
    check(len(table) >= 4, "workstation_tcp_table_invalid")
    count, = struct.unpack_from("<I", table)
    check(4 + count * 24 <= len(table), "workstation_tcp_table_invalid")
    expected = (socket.inet_aton(server[0]), server[1], socket.inet_aton(client[0]), client[1])
    matched = None
    for offset in range(4, 4 + 24 * count, 24):
        state, = struct.unpack_from("<I", table, offset)
        if state != 5:
            continue
        row = (table[offset+4:offset+8], struct.unpack_from(">H", table, offset+8)[0],
               table[offset+12:offset+16], struct.unpack_from(">H", table, offset+16)[0])
        if row == expected:
            check(matched is None, "workstation_tcp_peer_ambiguous")
            matched, = struct.unpack_from("<I", table, offset+20)
    return matched


def _linux_peer_pid(pid, server, client):
    def address(endpoint):
        # proc reports IPv4 address words in native order and ports as host integers.
        raw = int.from_bytes(socket.inet_aton(endpoint[0]), sys.byteorder)
        return f"{raw:08X}:{endpoint[1]:04X}"
    local, remote = address(server), address(client)
    with Path("/proc/net/tcp").open(encoding="ascii") as table:
        for line in table:
            fields = line.split()
            if len(fields) > 9 and fields[1:4] == [local, remote, "01"]:
                # An unaccepted connection can temporarily have inode zero.
                if fields[9] == "0":
                    return None
                inode = "socket:[" + fields[9] + "]"
                for fd in (Path("/proc") / str(pid) / "fd").iterdir():
                    try:
                        if os.readlink(fd) == inode:
                            return pid
                    except FileNotFoundError:
                        continue
                return 0
    return None


class _BoundConnection(http.client.HTTPConnection):
    def __init__(self, host, port, *, timeout, verify):
        super().__init__(host, port, timeout=timeout)
        self._verify = verify

    def connect(self):
        # HTTPConnection may call connect again over its lifetime. Every
        # invocation must verify that particular socket before returning to send().
        super().connect()
        try:
            self._verify(self.sock, self.timeout)
        except BaseException:
            self.close()
            raise


def verified_client(descriptor, process, exe, expected_sha256, expected_port, report):
    """Return a Loopback bound to a live Popen and exactly one descriptor read."""
    check(_pin(expected_sha256) and type(expected_port) is int and 1 <= expected_port <= 65535,
          "workstation_candidate_pin_invalid")
    check(process.poll() is None, "owned_workstation_exited")
    try:
        with Path(descriptor).open("rb") as stream:
            raw = stream.read(8193)
        check(0 < len(raw) <= 8192, "workstation_descriptor_size_invalid")
        record = parse_object(raw)
        check(type(record.get("pid")) is int and record["pid"] == process.pid and
              type(record.get("port")) is int and record["port"] == expected_port and
              record.get("implementation") == "Rust", "owned_workstation_descriptor_mismatch")
        token = record.get("token")
        check(isinstance(token, str) and re.fullmatch(r"[A-Za-z0-9_.-]{32,512}", token),
              "workstation_cookie_unusable")
        image = _process_image(process)
        check(image.samefile(exe) and _file_hash(image)[1] == expected_sha256,
              "running_workstation_binary_mismatch")
        check(process.poll() is None, "owned_workstation_exited")
    except OSError:
        raise ProbeError("owned_workstation_provenance_unavailable") from None

    evidence = {"candidate_sha256":expected_sha256, "descriptor_pid_port_matched":True,
                "verified_connections":0, "peer_check":"established_server_socket_owner"}
    report.setdefault("observed", {})["workstation_provenance"] = evidence
    lock = threading.Lock()

    def verify(sock, timeout):
        server, client = sock.getpeername(), sock.getsockname()
        check(server == (_LOOPBACK, expected_port) and client[0] == _LOOPBACK,
              "workstation_tcp_endpoint_mismatch")
        # A server can accept slightly after connect() returns. The connecting
        # socket remains open and contains zero HTTP bytes throughout this wait.
        deadline = time.monotonic() + min(float(timeout), 1.0)
        while True:
            check(process.poll() is None, "owned_workstation_exited")
            try:
                pid = (_windows_peer_pid(_windows_table(), server, client) if os.name == "nt"
                       else _linux_peer_pid(process.pid, server, client))
            except OSError:
                raise ProbeError("workstation_tcp_owner_unavailable") from None
            if pid is not None:
                check(pid == process.pid, "workstation_tcp_peer_pid_mismatch")
                check(process.poll() is None, "owned_workstation_exited")
                with lock:
                    evidence["verified_connections"] += 1
                return
            check(time.monotonic() < deadline, "workstation_established_peer_unconfirmed")
            time.sleep(.01)

    def connect(host, port, *, timeout):
        return _BoundConnection(host, port, timeout=timeout, verify=verify)

    return Loopback(expected_port, {"Cookie":"ai_tutor_local=" + token}, report, connection_factory=connect)


def _cfg_home(venv):
    with (venv / "pyvenv.cfg").open("rb") as entry:
        raw = entry.read(16385)
    check(0 < len(raw) <= 16384, "omni_venv_configuration_invalid")
    values = {}
    for line in raw.decode("utf-8-sig").splitlines():
        if "=" not in line:
            continue
        name, value = (part.strip() for part in line.split("=", 1))
        name = name.lower()
        check(name not in values, "omni_venv_configuration_invalid")
        values[name] = value
    home = Path(values.get("home", ""))
    check(home.is_absolute() and home.is_dir(), "omni_base_interpreter_required")
    return home.resolve(strict=True)


def _entries(path, roots, ancestors=frozenset()):
    real = path.resolve(strict=True)
    check(any(real.is_relative_to(root) for root in roots), "omni_runtime_link_outside_inventory")
    if real.is_dir():
        check(real not in ancestors and len(ancestors) < 96, "omni_runtime_directory_cycle")
        for child in sorted(path.iterdir(), key=lambda item:item.name):
            yield from _entries(child, roots, ancestors | {real})
    else:
        check(real.is_file(), "omni_runtime_regular_file_required")
        yield path


def _site_paths(path, roots):
    # .pth directives are themselves hashed. Resolve literal additions to the
    # import path so a pinned file cannot authenticate an unmeasured external tree.
    pth = path.suffix.lower()
    if pth != "._pth" and not (pth == ".pth" and path.parent.name.lower() == "site-packages"):
        return
    with path.open("rb") as file:
        raw = file.read(1024 * 1024 + 1)
    check(len(raw) <= 1024 * 1024, "omni_runtime_site_config_too_large")
    for line in raw.decode("utf-8-sig").splitlines():
        entry = line.strip()
        if not entry or entry.startswith(("#", "import ", "import\t")):
            continue
        target = (path.parent / entry).resolve()
        if target.exists():
            check(any(target.is_relative_to(root) for root in roots), "omni_runtime_external_site_path")


def interpreter_manifest(omni_runtime):
    """Fingerprint the acquired Windows venv and the base CPython import/runtime files."""
    try:
        venv = Path(omni_runtime).resolve(strict=True)
        launcher = venv / "Scripts/python.exe"
        home = _cfg_home(venv)
        base = home / "python.exe"
        require_env(launcher.is_file() and base.is_file() and (home / "Lib").is_dir(),
                    "omni_acquired_interpreter_required")
        roots = (venv, home)
        digest = hashlib.sha256(b"c_v12.omni_runtime_acquisition.v1\0")
        count = size = 0

        def inventory(label, root, entry):
            nonlocal count, size
            for path in _entries(entry, roots):
                count += 1
                check(count <= 500000, "omni_runtime_inventory_too_large")
                _site_paths(path, roots)
                length, pin = _file_hash(path)
                size += length
                relative = path.relative_to(root).as_posix()
                row = json.dumps([label, relative, length, pin], ensure_ascii=False, separators=(",", ":"))
                digest.update(row.encode("utf-8") + b"\n")

        # Include every file in these two acquired runtime roots. In particular
        # a .pth entry can reference a directory under the base other than Lib.
        # Root directory names are excluded from digest rows; pyvenv.cfg itself
        # is measured and pins the actual redirector configuration.
        inventory("venv", venv, venv)
        inventory("base", home, home)
        return {"schema":"c_v12.omni_runtime_acquisition.v1", "runtime_manifest_sha256":digest.hexdigest(),
                "interpreter_sha256":_file_hash(launcher)[1], "base_interpreter_sha256":_file_hash(base)[1],
                "files_verified":count, "bytes_verified":size}
    except (OSError, UnicodeError, RuntimeError):
        raise ProbeError("omni_interpreter_inventory_unavailable") from None


def verify_omni_bundle(source_root, installed_root, interpreter_sha256, *, runtime_manifest_sha256=None):
    """Check the actual installed service and independently pinned interpreter acquisition."""
    require_env(_pin(interpreter_sha256) and _pin(runtime_manifest_sha256), "omni_acquisition_pins_required")
    source = Path(source_root) / "scripts/omni-service"
    installed = Path(installed_root) / "bin/omni-service"
    require_env(installed.is_dir(), "installed_omni_program_bundle_required")
    pins = {}
    try:
        expected = set(SERVICE_FILES)
        for name in SERVICE_FILES:
            left, right = source / name, installed / name
            check(left.is_file(), "candidate_omni_source_file_missing")
            check(right.is_file(), "installed_omni_program_incomplete")
            pin = _file_hash(left)[1]
            check(_file_hash(right)[1] == pin, "installed_omni_program_changed")
            pins[name] = pin
        # The cold fixture stages the release files into a new directory. A
        # second importable package, .pyd or bytecode here could shadow them.
        real = installed.resolve(strict=True)
        actual = {p.relative_to(installed).as_posix() for p in _entries(installed, (real,))}
        check(actual == expected, "unfrozen_installed_omni_program")
        runtime = interpreter_manifest(Path(installed_root) / "runtime/omni-runtime")
        check(runtime["interpreter_sha256"] == interpreter_sha256, "omni_launcher_hash_mismatch")
        check(runtime["runtime_manifest_sha256"] == runtime_manifest_sha256, "omni_runtime_manifest_mismatch")
    except OSError:
        raise ProbeError("installed_omni_program_unreadable") from None
    return {"programs_sha256":pins, "interpreter":runtime}


def simulator_seed_sha256(installed_root):
    """Read a closed simulator seed. The operator reviews its contents independently."""
    require_env(Path(installed_root).is_dir(), "reviewed_simulator_seed_required")
    root = Path(installed_root).resolve(strict=True)
    database = root / "runtime/data/simulator.sqlite3"
    require_env(database.is_file(), "reviewed_simulator_seed_required")
    try:
        real = database.resolve(strict=True)
        check(real == database and database.stat().st_nlink == 1, "simulator_seed_requires_private_copy")

        def no_sidecars():
            check(all(not os.path.lexists(str(database) + suffix) for suffix in ("-wal", "-shm", "-journal")),
                  "simulator_seed_requires_closed_checkpoint")

        no_sidecars()
        with database.open("rb") as entry:
            check(entry.read(16) == b"SQLite format 3\0", "simulator_seed_invalid_database")
        digest = _file_hash(database)[1]
        no_sidecars()
        return digest
    except OSError:
        raise ProbeError("simulator_seed_unreadable") from None


def verify_teaching_fixture(source_root, installed_root, settings):
    from release_artifacts import ArtifactError, teaching_file_names
    expected = settings.get("reviewed_simulator_db_sha256")
    require_env(settings.get("reviewed_synthetic_only") is True and _pin(expected),
                "independent_synthetic_teaching_seed_review_required")
    try:
        names = teaching_file_names(source_root)
        operator = {"scripts/senior-teacher-session.py", "scripts/validation/c_teaching_permission.py"}
        check(set(names) in (set(TEACHING_FILES), set(TEACHING_FILES) | operator,
                             set(TEACHING_FILES) | operator | {"Parent-Tutor.cmd"}), "candidate_teaching_file_inventory_invalid")
        hashes = {}
        for name in names:
            source, installed = Path(source_root) / name, Path(installed_root) / name
            check(source.is_file() and installed.is_file(), "installed_teaching_asset_missing")
            pin = _file_hash(source)[1]
            check(_file_hash(installed)[1] == pin, "installed_teaching_asset_mismatch")
            hashes[name] = pin
        observed = simulator_seed_sha256(installed_root)
        check(observed == expected, "reviewed_simulator_db_mismatch")
    except (OSError, ArtifactError):
        raise ProbeError("teaching_fixture_provenance_unavailable") from None
    return {"operator_reviewed_synthetic_only":True, "reviewed_simulator_db_sha256":observed,
            "sqlite_sidecars_absent":True, "installed_teaching_files_sha256":hashes}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--omni-runtime", type=Path)
    mode.add_argument("--reviewed-teaching-root", type=Path)
    try:
        args = parser.parse_args()
        value = (interpreter_manifest(args.omni_runtime) if args.omni_runtime is not None
                 else {"reviewed_simulator_db_sha256":simulator_seed_sha256(args.reviewed_teaching_root)})
        print(json.dumps(value, sort_keys=True))
    except ProbeError as error:
        print(json.dumps({"error_code":str(error)}), file=sys.stderr)
        sys.exit(1)
