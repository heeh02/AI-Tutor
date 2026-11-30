"""Freeze, preflight, run and audit the v1 release acceptance matrix.

Exit 0: all required cases passed. 1: a product assertion failed. 2: required
work remains untested. 3: executor, integrity or cleanup error. A run always
creates a new directory; --previous links evidence and never imports its passes.
"""
import argparse
import ctypes
from contextlib import contextmanager
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import shutil
import signal
import string
import subprocess
import sys
import tempfile
import time
import uuid

from release_artifacts import (WASM_PATH, check_hash, checked_path, checkout_git,
                               hash_file, read_json, safe_name, verify_candidate)
import release_preflight as preflight
import release_field_observation as field


class RunnerError(ValueError):
    pass


def require(condition, detail):
    if not condition:
        raise RunnerError(detail)


def encoded(value):
    return (json.dumps(value, ensure_ascii=True, sort_keys=True, indent=2,
                       allow_nan=False) + "\n").encode("utf-8")


def digest(value):
    return hashlib.sha256(encoded(value)).hexdigest()


def new_file(path, value):
    """Publish complete bytes without replacing another run's evidence."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=path.parent) as temp:
        staged = Path(temp) / "record"
        staged.write_bytes(value if isinstance(value, bytes) else encoded(value))
        if os.name == "nt":
            staged.rename(path)
        else:
            os.link(staged, path)


def now():
    return datetime.now(timezone.utc).isoformat()


def absolute(path):
    # checked_path must see the original names to reject reparse points.
    return Path(os.path.abspath(path))


def catalog_at(path):
    catalog, sha = read_json(path)
    cases = preflight.validate_catalog(catalog)
    require(cases and any(c["required"] for c in cases), "empty catalog or no required cases")
    for case in cases:
        safe_name(case["case_id"])  # A validated ID is also a portable directory name.
    return catalog, sha, cases


def project_files(root, files):
    result = {}
    for name in sorted(set(files)):
        preflight.repo_path(name)
        path = root / name
        # Missing future owner inputs are frozen as missing. An unexpected file
        # cannot silently replace that dependency without creating a new freeze.
        result[name] = hash_file(path) if path.exists() or path.is_symlink() else None
    return result


def native_provenance(location, expected_sha, candidate, manifest_sha, root, ui=None):
    require(bool(location) == bool(expected_sha), "supply --build-report and an independently recorded --build-report-sha256 together")
    if not location:
        return {"status": "EXE_BYTES_ONLY", "source_input_attestation": "UNVERIFIED"}
    build, sha = read_json(location, expected_sha)
    exe = candidate["executable"]
    commands = build.get("commands", [])
    require(isinstance(commands, list) and all(isinstance(c, dict) and c.get("exit_code") == 0
            and isinstance(c.get("arguments"), list) for c in commands), "incomplete native build command log")
    def step(suffix, flags):
        found = [i for i, c in enumerate(commands) if any(str(a).replace("\\", "/").endswith(suffix)
                 for a in c["arguments"]) and all(flag in c["arguments"] for flag in flags)]
        require(len(found) == 1, f"native provenance lacks a unique completed {suffix} step")
        return found[0]
    native = step("/scripts/build-rust.ps1", ("build", "--locked", "--release", "--target-dir",
                                              "--target", "x86_64-pc-windows-msvc", "--bin", "ai-tutor"))
    frontend = step("/frontend/build.ps1", ("-OutputDirectory",))
    manifest = step("/scripts/validation/release_artifacts.py", ("create", "--exe", "--ui", "--manifest"))
    version = build.get("schema_version")
    require(type(version) is int and version in (1, 2) and build.get("git") == candidate["git"]
            and build.get("status") in {"built_http_not_run", "verified_http"}
            and build.get("candidate_manifest_sha256") == manifest_sha
            and build.get("build_script_sha256") == hash_file(root / "scripts/build-release-candidate.ps1")
            and build.get("native_files", {}).get(exe["name"]) == exe["sha256"]
            and native < frontend < manifest,
            "native build report does not bind this candidate, Git revision and completed build")
    result = {"status": "BUILD_REPORT_LINKED", "sha256": sha, "source_input_attestation": "LEGACY_BYTES_ONLY"}
    require(version == 2 or 'compiler_receipts' not in build, 'compiler lifecycle belongs to a v2 build report')
    if version == 2:
        from release_source import validate_snapshot, validate_tools
        snapshot = validate_snapshot(build.get("source_inputs"), git=candidate["git"], require_clean=True)
        validate_tools(build.get("tools"), windows=True)
        require(candidate.get("ui_build") == {"schema_version": 2, "build_mode": "release",
                "source_inputs_sha256": snapshot["sha256"]}, "native/UI release source input snapshots do not match")
        require(ui is not None, "v2 native provenance requires the pinned UI build manifest")
        ui_build, _ = read_json(Path(ui) / "build-manifest.json", candidate["ui_manifest_sha256"])
        shared_tools = validate_tools(ui_build.get("tools"))
        require(all(build["tools"][name] == tool for name, tool in shared_tools.items()),
                "native and UI build used different shared tools")
        source_steps = [(i, c["arguments"]) for i, c in enumerate(commands)
                        if c["arguments"] and str(c["arguments"][0]).replace("\\", "/").endswith("/scripts/validation/release_source.py")]
        require(len(source_steps) == 3 and [a[1:2] for _, a in source_steps] == [["capture"], ["check"], ["check"]]
                and source_steps[0][0] < native < frontend < source_steps[1][0] < manifest < source_steps[2][0],
                "native release did not check its captured source before and after packaging")
        for flag in ("--root", "--record", "--native-tools"):
            values = []
            for _, argv in source_steps:
                require(argv.count(flag) == 1 and argv.index(flag) + 1 < len(argv), "incomplete source comparison arguments")
                values.append(argv[argv.index(flag) + 1])
            require(len(set(values)) == 1, "source checks use different inputs or workspaces")
        require("--tool-paths" in source_steps[0][1] and "-Release" in commands[frontend]["arguments"]
                and "-PythonExecutable" in commands[frontend]["arguments"], "UI was not built with the release toolchain")
        if 'compiler_receipts' in build:
            from release_source import compiler_receipts
            roles = ('native', 'ui')
            embedded = build['compiler_receipts']
            require(isinstance(embedded, dict) and set(embedded) == set(roles), 'native and UI compiler receipts are required')
            directory = checked_path(Path(location).parent/'compiler-receipts', directory=True)
            require({p.name for p in directory.iterdir()} == {role+'.json' for role in roles}, 'unexpected compiler receipt inventory')
            require(all(checked_path(directory/(role+'.json')).stat().st_size <= 16384 for role in roles), 'oversize compiler receipt')
            observed = compiler_receipts(directory, build['tools'])
            require(encoded(observed) == encoded(embedded), 'embedded compiler receipt or SHA-256 differs from original bytes')
            require(observed['native']['receipt']['invocation_id'] != observed['ui']['receipt']['invocation_id'],
                    'native and UI reused the same compiler invocation')
            result['compiler_receipts'] = {role: observed[role]['sha256'] for role in roles}
        result.update(source_input_attestation="MATCHED", source_inputs_sha256=snapshot["sha256"])
    return result


def prior_install_spec(path):
    if not path:
        return None
    data, sha = read_json(path)
    require(set(data) == {"root", "bundle", "manifest_sha256", "build_sha256"}
            and all(isinstance(data[key], str) and data[key] for key in ("root", "bundle"))
            and all(isinstance(data[key], str) and re.fullmatch("[0-9a-f]{64}", data[key])
                    for key in ("manifest_sha256", "build_sha256")), "invalid previous installation spec")
    require(all(Path(data[key]).is_absolute() or PureWindowsPath(data[key]).is_absolute()
                for key in ("root", "bundle")), "previous install requires absolute paths")
    return {"sha256": sha, "manifest_sha256": data["manifest_sha256"], "build_sha256": data["build_sha256"]}


def frozen_state(paths, pin, build_pin=None):
    root, exe, ui, manifest, catalog = (Path(paths[k]) for k in ("root", "exe", "ui", "manifest", "catalog"))
    record = verify_candidate(root, exe, ui, manifest, expected_manifest_sha256=pin, recheck_source_inputs=True)
    require(record["git"] == checkout_git(root) and not record["git"]["dirty"],
            "central acceptance requires a clean source checkout matching the frozen UI Git revision")
    spec, catalog_sha, cases = catalog_at(catalog)
    artifacts = project_files(root, [p for c in cases for p in c["probe_files"] + c["input_files"]])
    snapshots = {}
    for case in cases:
        cid = case["case_id"]
        snapshots[cid] = {"definition": case,
                          "probes": {p: artifacts[p] for p in case["probe_files"]},
                          "inputs": {p: artifacts[p] for p in case["input_files"]}}
    return {"schema_version": 1, "kind": "acceptance_freeze", "paths": paths,
            "source_sha": record["git"]["sha"], "candidate_manifest_sha256": pin,
            "executable_sha256": record["executable"]["sha256"], "ui_manifest_sha256": record["ui_manifest_sha256"],
            "wasm_sha256": record["files"][WASM_PATH], "ui_files": record["files"],
            "catalog_version": spec["catalog_version"], "catalog_sha256": catalog_sha,
            "native_provenance": native_provenance(paths.get("build_report"), build_pin, record, pin, root, ui=ui),
            "previous_install": prior_install_spec(paths.get("previous_install")),
            "observations": field.frozen_spec(paths.get("observations"), snapshots),
            "executor_modules": {name: hash_file(Path(__file__).with_name(name))
                                 for name in ("release_acceptance.py", "release_preflight.py", "release_artifacts.py",
                                              "release_field_observation.py", "release_evidence.py", "release_source.py")},
            "case_order": [c["case_id"] for c in cases], "cases": snapshots}


def load_freeze(path, expected=None, live=True, locations=None):
    freeze, sha = read_json(path, expected)
    require(freeze.get("kind") == "acceptance_freeze" and freeze.get("schema_version") == 1,
            "invalid acceptance freeze")
    if locations:
        require(set(locations) <= set(freeze["paths"]), "unknown relocation binding")
        freeze["paths"] = {**freeze["paths"], **{k: str(absolute(v)) for k, v in locations.items()}}
    if live:
        require(frozen_state(freeze["paths"], freeze["candidate_manifest_sha256"], freeze["native_provenance"].get("sha256")) == freeze,
                "candidate, test process, probe, input, catalog or build report changed since freeze")
    return freeze, sha


def missing(case, snapshot, root, context, freeze):
    issues = list(preflight.check_requirements(case, root, context))
    absent = [p for p, h in {**snapshot["probes"], **snapshot["inputs"]}.items() if h is None]
    if absent or not case["argv"]:
        issues.append({"reason": "DEP_REQUIRED", "detail": "Unfrozen probe/input: " + ", ".join(absent)
                       if absent else "An executable probe from the case owner is required."})
    args = " ".join(case["argv"])
    if "{observation}" in args:
        entry = field.locator(freeze, case["case_id"])
        path = Path(entry["path"]) if entry else None
        if path is None or not (path.exists() or path.is_symlink()):
            issues.append({"reason": "ENV_REQUIRED", "detail": "A pinned, redacted operator field observation is required."})
        elif not any(r["reason"] == "NOT_AUTHORIZED" for r in issues):
            field.read_observation(path, entry["sha256"])
    if "{build_report" in args and freeze.get("native_provenance", {}).get("status") != "BUILD_REPORT_LINKED":
        issues.append({"reason": "ENV_REQUIRED", "detail": "Freeze the candidate's --build-report and its independently recorded --build-report-sha256."})
    if "{previous_install}" in args:
        old = freeze.get("previous_install")
        if not old:
            issues.append({"reason": "ENV_REQUIRED", "detail": "Freeze a pinned --previous-install spec for this upgrade."})
        else:
            data, _ = read_json(freeze["paths"]["previous_install"], old["sha256"])
            bundle = Path(data["bundle"])
            files = {"candidate-manifest.json": old["manifest_sha256"], "release-build.json": old["build_sha256"]}
            if not Path(data["root"]).is_dir() or not all((bundle / f).is_file() for f in files):
                issues.append({"reason": "ENV_REQUIRED", "detail": "The specified previous checkout or release bundle is absent."})
            else:
                for name, pin in files.items():
                    check_hash(name, pin, hash_file(bundle / name))
    return issues


def selection(freeze, ids):
    order = freeze["case_order"]
    wanted = order[:] if ids is None else list(ids)
    require(wanted and len(set(wanted)) == len(wanted) and set(wanted) <= set(order),
            "selection is empty, duplicated or references unknown case IDs")
    expanded = set(wanted)
    for cid in reversed(order):
        if cid in expanded:
            expanded.update(freeze["cases"][cid]["definition"].get("after", []))
    return wanted, [cid for cid in order if cid in expanded]


def context_at(path):
    return read_json(path)[0] if path else {}


def preflight_matrix(freeze, root, context, ids=None):
    _, selected = selection(freeze, ids)
    facts = preflight.inspect_environment(root, context)
    rows = []
    for cid in selected:
        snapshot = freeze["cases"][cid]
        case = snapshot["definition"]
        issues = missing(case, snapshot, root, context, freeze)
        rows.append({"case_id": cid, "required": case["required"], "available": not issues, "issues": issues})
    return {"kind": "acceptance_preflight", "schema_version": 1, "environment": facts, "cases": rows,
            "exit_code": 2 if any(row["required"] and not row["available"] for row in rows) else 0}


def command_for(case, freeze, work, run_id, context, sha):
    paths = freeze["paths"]
    values = {**paths, "case_id": case["case_id"], "run_id": run_id,
              "source_sha": freeze["source_sha"], "manifest_sha256": freeze["candidate_manifest_sha256"],
              "freeze_sha256": sha, "case_output": str(work), "probe_output": str(work / "probe"),
              "report": str(work / "probe-report.json")}
    if "{observation}" in " ".join(case["argv"]):
        entry = field.locator(freeze, case["case_id"])
        values.update(observation=entry["path"], observation_sha256=entry["sha256"],
                      case_snapshot_sha256=digest(freeze["cases"][case["case_id"]]))
    if "sha256" in freeze["native_provenance"]:
        values["build_report_sha256"] = freeze["native_provenance"]["sha256"]
    http_cases = [i for i in case.get("after", []) if freeze["cases"][i]["definition"]["result_format"] == "http_v1"]
    if len(http_cases) == 1:
        values["http_report"] = str(work.parent / http_cases[0] / "probe/report.json")
    formatter = string.Formatter()
    argv = []
    for item in case["argv"]:
        for _, name, spec, conversion in formatter.parse(item):
            if name is None:
                continue
            require(re.fullmatch(r"[a-z][a-z0-9_]*", name) and not spec and not conversion,
                    "invalid argv placeholder")
            if name not in values:
                require(name in case["requirements"].get("tools", []) or name == "python", f"unknown argv placeholder {name}")
                values[name] = preflight.resolve_tool(name, Path(paths["root"]), context)
                require(values[name], f"tool disappeared after preflight: {name}")
        argv.append(item.format_map(values))
    return argv


class WindowsJob:
    """The Python gate waits for one byte before spawning the actual argv."""
    def __init__(self):
        from ctypes import wintypes as w
        k = ctypes.WinDLL("kernel32", use_last_error=True)
        self.api = k
        functions = {"CreateJobObjectW": ([w.LPVOID, w.LPCWSTR], w.HANDLE),
                     "SetInformationJobObject": ([w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD], w.BOOL),
                     "AssignProcessToJobObject": ([w.HANDLE, w.HANDLE], w.BOOL),
                     "QueryInformationJobObject": ([w.HANDLE, ctypes.c_int, w.LPVOID, w.DWORD, w.LPVOID], w.BOOL),
                     "TerminateJobObject": ([w.HANDLE, w.UINT], w.BOOL),
                     "OpenProcess": ([w.DWORD, w.BOOL, w.DWORD], w.HANDLE),
                     "IsProcessInJob": ([w.HANDLE, w.HANDLE, ctypes.POINTER(w.BOOL)], w.BOOL),
                     "QueryFullProcessImageNameW": ([w.HANDLE, w.DWORD, w.LPWSTR, ctypes.POINTER(w.DWORD)], w.BOOL),
                     "WaitForSingleObject": ([w.HANDLE, w.DWORD], w.DWORD),
                     "GetExitCodeProcess": ([w.HANDLE, ctypes.POINTER(w.DWORD)], w.BOOL),
                     "TerminateProcess": ([w.HANDLE, w.UINT], w.BOOL),
                     "CloseHandle": ([w.HANDLE], w.BOOL)}
        for name, (args, result) in functions.items():
            getattr(k, name).argtypes, getattr(k, name).restype = args, result

        class Limits(ctypes.Structure):
            _fields_ = [("process_time", ctypes.c_longlong), ("job_time", ctypes.c_longlong),
                        ("flags", w.DWORD), ("min_working", ctypes.c_size_t), ("max_working", ctypes.c_size_t),
                        ("max_processes", w.DWORD), ("affinity", ctypes.c_size_t), ("priority", w.DWORD),
                        ("scheduling", w.DWORD)]

        class Extended(ctypes.Structure):
            _fields_ = [("limits", Limits), ("io_counters", ctypes.c_ulonglong * 6),
                        ("memory_limits", ctypes.c_size_t * 4)]

        class Accounting(ctypes.Structure):
            _fields_ = [("times", ctypes.c_longlong * 4), ("page_faults", w.DWORD), ("total", w.DWORD),
                        ("active", w.DWORD), ("terminated", w.DWORD)]

        self.accounting = Accounting
        self.handle = k.CreateJobObjectW(None, None)
        if not self.handle:
            raise ctypes.WinError(ctypes.get_last_error())
        limit = Extended()
        limit.limits.flags = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        try:
            self.check(k.SetInformationJobObject(self.handle, 9, ctypes.byref(limit), ctypes.sizeof(limit)))
        except BaseException:
            self.close()
            raise

    @staticmethod
    def check(result):
        if not result:
            raise ctypes.WinError(ctypes.get_last_error())

    def active_count(self):
        data = self.accounting()
        self.check(self.api.QueryInformationJobObject(self.handle, 1, ctypes.byref(data), ctypes.sizeof(data), None))
        return int(data.active)

    def active(self):
        return bool(self.active_count())

    def after_exit(self, allow_settling):
        first = active = self.active_count()
        grace = TREE_SETTLE_SECONDS if allow_settling else 0
        started = time.monotonic()
        while active and grace:
            remaining = started + grace - time.monotonic()
            if remaining <= 0:
                break
            time.sleep(min(.015, remaining))
            active = self.active_count()
        measured_ms = round((time.monotonic() - started) * 1000)
        tree = self.describe(active)
        tree.update(active_at_gate_exit=first, settle_grace_ms=round(grace*1000), observed_wait_ms=measured_ms)
        return active, tree

    def describe(self, active_count):
        """Sample only handles proven to still belong to this job; never read command lines."""
        from ctypes import wintypes as w
        tree = {"method": "windows_job", "active_before_cleanup": active_count, "samples": [], "samples_truncated": False}
        if not active_count:
            return tree
        class IdList(ctypes.Structure):
            _fields_ = [("assigned", w.DWORD), ("listed", w.DWORD), ("pids", ctypes.c_size_t * 128)]
        data = IdList()
        ok = self.api.QueryInformationJobObject(self.handle, 3, ctypes.byref(data), ctypes.sizeof(data), None)
        if not ok:
            tree["enumeration_error"] = ctypes.get_last_error()
        tree["samples_truncated"] = bool(data.assigned > TREE_SAMPLES or data.listed > TREE_SAMPLES or not ok)
        for pid in data.pids[:min(data.listed, TREE_SAMPLES)]:
            process = self.api.OpenProcess(0x00101000, False, pid)  # SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION
            name, state = None, "handle_unavailable"
            if process:
                try:
                    owned = w.BOOL()
                    if self.api.IsProcessInJob(process, self.handle, ctypes.byref(owned)) and owned.value:
                        wait = self.api.WaitForSingleObject(process, 0)
                        state = {0: "exited", 258: "alive"}.get(wait, "state_unavailable")
                        length = w.DWORD(32768)
                        path = ctypes.create_unicode_buffer(length.value)
                        if self.api.QueryFullProcessImageNameW(process, 0, path, ctypes.byref(length)):
                            name = PureWindowsPath(path.value).name
                    else:
                        state = "job_membership_changed"
                finally:
                    self.api.CloseHandle(process)
            tree_sample(tree, pid, name, state)
        return tree

    def close(self):
        self.api.CloseHandle(self.handle)

    def sole_member(self):
        from ctypes import wintypes as w
        class Ids(ctypes.Structure):
            _fields_ = [("assigned", w.DWORD), ("listed", w.DWORD), ("pids", ctypes.c_size_t * 2)]
        ids = Ids()
        self.check(self.api.QueryInformationJobObject(self.handle, 3, ctypes.byref(ids), ctypes.sizeof(ids), None))
        require(ids.assigned == ids.listed and ids.listed <= 1, "UNEXPECTED_JOB_MEMBERS")
        return int(ids.pids[0]) if ids.listed else None

    @contextmanager
    def owned_handle(self, pid):
        # Keep this exact kernel handle open across identification, waiting and retirement.
        process = self.api.OpenProcess(0x101001, False, pid)  # SYNCHRONIZE | QUERY_LIMITED_INFORMATION | TERMINATE
        self.check(process)
        try:
            self.check_membership(process)
            yield process
        finally:
            self.api.CloseHandle(process)

    def check_membership(self, process):
        from ctypes import wintypes as w
        owned = w.BOOL()
        self.check(self.api.IsProcessInJob(process, self.handle, ctypes.byref(owned)))
        require(owned.value, "MEMBERSHIP_CHANGED")

    def image_path(self, process):
        from ctypes import wintypes as w
        size = w.DWORD(32768)
        path = ctypes.create_unicode_buffer(size.value)
        self.check(self.api.QueryFullProcessImageNameW(process, 0, path, ctypes.byref(size)))
        return Path(path.value)

    def exited(self, process, milliseconds):
        result = self.api.WaitForSingleObject(process, milliseconds)
        require(result in (0, 258), "PROCESS_WAIT_FAILED")
        return result == 0

    def retire(self, process):
        self.check(self.api.TerminateProcess(process, COMPILER_RETIRED_EXIT))

    def exit_code(self, process):
        from ctypes import wintypes as w
        code = w.DWORD()
        self.check(self.api.GetExitCodeProcess(process, ctypes.byref(code)))
        return code.value


def group_active(pid):
    try:
        os.killpg(pid, 0)
        return True
    except ProcessLookupError:
        return False


TREE_SAMPLES = 16
TREE_SETTLE_SECONDS = 0.4

# This private lifecycle applies only to an explicit Cargo compile inside a separate Windows Job.
# A distinct nonzero exit value lets the receipt prove exactly which retirement action completed.
COMPILER_RETIRED_EXIT = 0x4352
COMPILER_WAIT_MS = 20000
COMPILER_ERRORS = {"SETUP_FAILED", "COMPILE_LAUNCH_FAILED", "UNEXPECTED_JOB_MEMBERS", "MEMBERSHIP_CHANGED",
                   "HELPER_IMAGE_MISMATCH", "HELPER_ABNORMAL_EXIT", "TOOL_IDENTITY_CHANGED", "PROCESS_WAIT_FAILED", "RETIREMENT_UNCONFIRMED",
                   "JOB_CLEANUP_UNCONFIRMED", "COMPILE_INTERRUPTED", "JOB_QUERY_FAILED"}


def compile_kind(argv):
    require(len(argv) >= 2 and Path(argv[0]).name.casefold() == 'cargo.exe' and '--' not in argv[2:],
            'expected an explicit Cargo compile without test-program arguments')
    require(not {'-h', '--help', '-V', '--version', '--list'}.intersection(argv[2:]), 'informational Cargo command is not a compile')
    if argv[1] == 'build':
        return 'build'
    require(argv[1] == 'test' and '--no-run' in argv[2:], 'actual test execution must use the normal strict supervisor')
    return 'test_no_run'


def cargo_argv_digest(arguments):
    """SHA-256 of UTF-8 compact ASCII-escaped JSON argv[1:], without an executable path or trailing newline."""
    data = json.dumps(list(arguments), ensure_ascii=True, allow_nan=False, separators=(',', ':')).encode('utf-8')
    return hashlib.sha256(data).hexdigest()


def finish_compiler_helper(job, expected_path, receipt, deadline):
    """Handle one pinned compiler worker only; the caller fails closed on every other live member."""
    pid = job.sole_member()
    if pid is None:
        require(not job.active(), 'UNEXPECTED_JOB_MEMBERS')
        receipt['disposition'] = 'absent'
        return
    require(bool(receipt['sha256']), 'HELPER_IMAGE_MISMATCH')
    with job.owned_handle(pid) as process:
        def verify_image():
            job.check_membership(process)
            actual = checked_path(job.image_path(process)).resolve()
            require(actual == expected_path and hash_file(actual) == receipt['sha256'], 'HELPER_IMAGE_MISMATCH')

        verify_image()
        receipt['pid'] = pid
        started = time.monotonic()
        natural = job.exited(process, max(0, min(COMPILER_WAIT_MS, int((deadline - started) * 1000))))
        receipt['wait_ms'] = round((time.monotonic() - started) * 1000)
        if not natural:
            # Recheck after waiting. Never terminate by an unverified PID, name or process listing.
            current = job.sole_member()
            natural = job.exited(process, 0)
            if not natural:
                require(current == pid, 'MEMBERSHIP_CHANGED')
                verify_image()
                receipt['termination_requested'] = True
                job.retire(process)
                require(job.exited(process, 3000), 'RETIREMENT_UNCONFIRMED')
        receipt['exit_code'] = job.exit_code(process)
        require(natural or receipt['exit_code'] == COMPILER_RETIRED_EXIT, 'RETIREMENT_UNCONFIRMED')
        require(not natural or receipt['exit_code'] == 0, 'HELPER_ABNORMAL_EXIT')
        receipt['disposition'] = 'natural_exit' if natural else 'compiler_helper_retired'


def checked_compile_receipt(value, *, expected_kind=None, expected_linker_sha256=None, expected_cargo_sha256=None,
                            expected_exit=None, expected_argv_sha256=None):
    """Validate the complete path-free record before embedding or publishing its digest and facts."""
    fields = {'schema_version', 'kind', 'compile_kind', 'invocation_id', 'cargo_argv_sha256', 'status', 'reason', 'cargo_sha256', 'linker_sha256',
              'cargo_exit_code', 'active_at_cargo_exit', 'active_after_cleanup', 'cleanup', 'helper'}
    require(isinstance(value, dict) and set(value) == fields and type(value['schema_version']) is int
            and value['schema_version'] == 1 and value['kind'] == 'windows_compile_lifecycle'
            and isinstance(value['invocation_id'], str) and re.fullmatch('[a-f0-9]{12}4[a-f0-9]{3}[89ab][a-f0-9]{15}', value['invocation_id'])
            and isinstance(value['cargo_argv_sha256'], str) and re.fullmatch('[a-f0-9]{64}', value['cargo_argv_sha256'])
            and value['compile_kind'] in ('build', 'test_no_run') and value['status'] in ('PASS', 'FAIL', 'ERROR'),
            'invalid compiler lifecycle envelope')
    def nullable_number(n):
        return n is None or (type(n) is int and 0 <= n <= 0xffffffff)
    def nullable_digest(d):
        return d is None or (isinstance(d, str) and re.fullmatch('[a-f0-9]{64}', d))
    helper, cleanup = value['helper'], value['cleanup']
    require(isinstance(helper, dict) and set(helper) == {'disposition','pid','sha256','wait_ms','termination_requested','exit_code'}
            and isinstance(cleanup, dict) and set(cleanup) == {'confirmed','job_termination_requested'}
            and all(type(v) is bool for v in cleanup.values()) and type(helper['termination_requested']) is bool
            and all(nullable_number(v) for v in (value['cargo_exit_code'], value['active_at_cargo_exit'],
                    value['active_after_cleanup'], helper['pid'], helper['exit_code']))
            and type(helper['wait_ms']) is int and 0 <= helper['wait_ms'] <= 0xffffffff
            and all(nullable_digest(d) for d in (value['cargo_sha256'], value['linker_sha256'], helper['sha256'])),
            'invalid compiler lifecycle fields')
    require(helper['disposition'] in ('absent', 'unverified', 'natural_exit', 'compiler_helper_retired'), 'invalid compiler helper result')
    if helper['disposition'] == 'absent':
        require(helper['pid'] is None and helper['exit_code'] is None and helper['wait_ms'] == 0
                and not helper['termination_requested'], 'unobserved helper has process actions')
    if helper['disposition'] in ('natural_exit', 'compiler_helper_retired'):
        retired = helper['disposition'] == 'compiler_helper_retired'
        require(helper['pid'] and helper['sha256'] and helper['exit_code'] is not None
                and helper['termination_requested'] == retired and helper['exit_code'] == (COMPILER_RETIRED_EXIT if retired else 0)
                and value['active_at_cargo_exit'], 'invalid compiler helper exit proof')
    require(not cleanup['confirmed'] or value['active_after_cleanup'] == 0, 'compiler Job is still active')
    if value['status'] == 'ERROR':
        require(isinstance(value['reason'], str) and value['reason'] in COMPILER_ERRORS, 'unrecognized compiler lifecycle error')
    else:
        success = value['status'] == 'PASS'
        require(value['cargo_sha256'] and value['linker_sha256'] and type(value['cargo_exit_code']) is int
                and type(value['active_at_cargo_exit']) is int and cleanup['confirmed'] and not cleanup['job_termination_requested']
                and helper['disposition'] != 'unverified' and (value['cargo_exit_code'] == 0) == success
                and value['reason'] == (None if success else 'CARGO_FAILED')
                and (success or helper['disposition'] == 'absent'), 'inconsistent compiler completion evidence')
    for key, expected in (('compile_kind',expected_kind), ('linker_sha256',expected_linker_sha256),
                          ('cargo_sha256',expected_cargo_sha256), ('cargo_exit_code',expected_exit), ('cargo_argv_sha256',expected_argv_sha256)):
        require(expected is None or value[key] == expected, 'compiler receipt differs from expected '+key)
    require(expected_exit is None or value['status'] == ('PASS' if expected_exit == 0 else 'FAIL'),
            'compiler cleanup did not complete for the expected Cargo exit')
    return value


def windows_compile(argv):
    parser = argparse.ArgumentParser(prog='_windows_compile')
    parser.add_argument('--linker', required=True, type=Path)
    parser.add_argument('--report', required=True, type=Path)
    parser.add_argument('command', nargs=argparse.REMAINDER)
    args = parser.parse_args(argv)
    require(os.name == 'nt' and args.command[:1] == ['--'], 'requires Windows and an explicit Cargo argv')
    command = args.command[1:]
    kind = compile_kind(command)
    report = args.report
    require(report.is_absolute() and not os.path.lexists(report) and Path(command[0]).is_absolute() and args.linker.is_absolute()
            and args.linker.name.casefold() == 'link.exe', 'expected new absolute receipt and selected Cargo/MSVC paths')
    report.parent.mkdir(parents=True, exist_ok=True)
    checked_path(report.parent, directory=True)
    helper = {'disposition':'unverified', 'pid':None, 'sha256':None, 'wait_ms':0, 'termination_requested':False, 'exit_code':None}
    cleanup = {'confirmed':False, 'job_termination_requested':False}
    value = {'schema_version':1, 'kind':'windows_compile_lifecycle', 'compile_kind':kind, 'invocation_id':uuid.uuid4().hex,
             'cargo_argv_sha256':cargo_argv_digest(command[1:]), 'status':'ERROR', 'reason':'SETUP_FAILED',
             'cargo_sha256':None, 'linker_sha256':None, 'cargo_exit_code':None, 'active_at_cargo_exit':None,
             'active_after_cleanup':None, 'helper':helper, 'cleanup':cleanup}
    job, gate, error = None, None, None
    try:
        from release_source import cargo_rustc_environment, selected_binary
        cargo = selected_binary(command[0], Path.cwd())
        command = [str(cargo), *command[1:]]
        linker = checked_path(args.linker).resolve()
        helper_path = linker.with_name('vctip.exe')
        value['cargo_sha256'], value['linker_sha256'] = hash_file(cargo), hash_file(linker)
        helper['sha256'] = hash_file(helper_path) if helper_path.exists() else None
        job = WindowsJob()
        with tempfile.TemporaryDirectory(dir=report.parent) as temporary:
            cargo_result = Path(temporary)/'cargo-result.json'
            gate = subprocess.Popen([sys.executable, '-B', str(Path(__file__).resolve()), '_compile_gate', str(cargo_result), *command],
                                    stdin=subprocess.PIPE, env=cargo_rustc_environment(Path.cwd()))
            job.check(job.api.AssignProcessToJobObject(job.handle, int(gate._handle)))
            gate.stdin.write(b'1')
            gate.stdin.close()
            code = gate.wait()
            require(cargo_result.is_file() and read_json(cargo_result)[0] == {'cargo_exit_code':code}, 'COMPILE_LAUNCH_FAILED')
            value['cargo_exit_code'] = code
        deadline = time.monotonic() + COMPILER_WAIT_MS/1000
        count, tree = job.after_exit(code == 0)
        value['active_at_cargo_exit'] = tree['active_at_gate_exit']
        if count:
            require(code == 0 and count == 1, 'UNEXPECTED_JOB_MEMBERS')
            finish_compiler_helper(job, helper_path, helper, deadline)
        else:
            helper['disposition'] = 'absent'
        require(hash_file(cargo) == value['cargo_sha256'] and hash_file(linker) == value['linker_sha256']
                and (hash_file(helper_path) if helper_path.exists() else None) == helper['sha256'], 'TOOL_IDENTITY_CHANGED')
    except KeyboardInterrupt:
        error = 'COMPILE_INTERRUPTED'
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        error = str(exc) if isinstance(exc, RunnerError) and str(exc) in COMPILER_ERRORS else ('JOB_QUERY_FAILED' if job else 'SETUP_FAILED')
    finally:
        try:
            if gate is not None and gate.poll() is None:
                gate.kill()  # The gate may still be waiting for permission to launch Cargo.
                gate.wait(timeout=3)
            if job:
                # A signalled helper can precede its Job accounting update. No other live process is excused.
                try:
                    if not error and helper['pid'] and job.active():
                        end = time.monotonic() + 1
                        while job.active() and time.monotonic() < end:
                            require(job.sole_member() in (None, helper['pid']), 'UNEXPECTED_JOB_MEMBERS')
                            time.sleep(.015)
                except (OSError, ValueError):
                    error = 'UNEXPECTED_JOB_MEMBERS'
                if job.active():
                    error = error or 'UNEXPECTED_JOB_MEMBERS'
                    cleanup['job_termination_requested'] = True
                    job.check(job.api.TerminateJobObject(job.handle, 1))
                    end = time.monotonic() + 3
                    while job.active() and time.monotonic() < end:
                        time.sleep(.015)
                value['active_after_cleanup'] = job.active_count()
                cleanup['confirmed'] = value['active_after_cleanup'] == 0
                if not cleanup['confirmed']:
                    error = 'JOB_CLEANUP_UNCONFIRMED'
        except (OSError, ValueError, subprocess.SubprocessError):
            error = 'JOB_CLEANUP_UNCONFIRMED'
        finally:
            if job:
                job.close()
    if error is None:
        value['status'] = 'PASS' if value['cargo_exit_code'] == 0 else 'FAIL'
        value['reason'] = None if value['status'] == 'PASS' else 'CARGO_FAILED'
    else:
        value['reason'] = error
    new_file(report, checked_compile_receipt(value))
    return 3 if error else value['cargo_exit_code']


def process_name(value):
    # An executable may choose an arbitrary title. Publish only a short basename.
    return value if isinstance(value, str) and re.fullmatch(r"[A-Za-z0-9_.+-]{1,64}", value) else None


def tree_sample(tree, pid, name, state):
    if len(tree["samples"]) < TREE_SAMPLES:
        tree["samples"].append({"pid": int(pid), "name": process_name(name), "state": state})
    else:
        tree["samples_truncated"] = True


def linux_process(pid):
    try:
        data = Path(f"/proc/{pid}/stat").read_bytes()
        prefix, values = data.rsplit(b") ", 1)
        state, parent = values.split()[:2]
        name = prefix.split(b"(", 1)[1].decode("utf-8", errors="replace")
        return int(parent), state, name
    except (FileNotFoundError, ProcessLookupError, PermissionError):
        return None, None, None


def linux_gate(control, argv):
    """A private subreaper also owns orphan grandchildren that open a new session."""
    stopping = []
    signal.signal(signal.SIGTERM, lambda *_: stopping.append(True))
    child = None
    tree = {"method": "linux_subreaper", "settle_grace_ms": round(TREE_SETTLE_SECONDS * 1000),
            "scope": "adopted_descendants", "live_at_grace_start": 0, "naturally_reaped": 0,
            "sigkill_attempts": 0, "sigkill_reaped": 0, "samples": [], "samples_truncated": False}
    info = {"confirmed": False, "forced": False, "exit_code": None, "error": None, "owned_tree": tree}
    try:
        libc = ctypes.CDLL(None, use_errno=True)
        if libc.prctl(36, 1, 0, 0, 0) != 0:  # PR_SET_CHILD_SUBREAPER
            raise OSError(ctypes.get_errno(), "could not establish owned process tree")
        children = Path(f"/proc/self/task/{os.getpid()}/children")
        def direct_children():
            if children.exists():
                return [int(pid) for pid in children.read_text().split()]
            # Some kernels omit CONFIG_PROC_CHILDREN. Only children of this
            # dedicated single-threaded reaper may be signalled or identified.
            return [int(proc.name) for proc in Path("/proc").iterdir() if proc.name.isdigit()
                    and linux_process(proc.name)[0] == os.getpid()]
        direct_children()
        child = subprocess.Popen(argv, stdin=subprocess.DEVNULL)
        info["pid"] = child.pid
        while child.poll() is None and not stopping:
            time.sleep(.025)
        if child.poll() is None:
            child.kill()
            info["forced"] = child.wait(timeout=2) == -signal.SIGKILL
        info["exit_code"] = child.wait(timeout=2)
        outstanding_kills = set()
        sampled_grace = False
        settle_until = time.monotonic() + TREE_SETTLE_SECONDS
        deadline = settle_until + 2
        while time.monotonic() < deadline:
            try:
                # Inspect the waitable child before consuming its status. A zombie
                # already stopped itself; waitpid only frees a kernel bookkeeping entry.
                while ended := os.waitid(os.P_ALL, 0, os.WEXITED | os.WNOHANG | os.WNOWAIT):
                    pid = ended.si_pid
                    _, _, name = linux_process(pid)
                    _, status = os.waitpid(pid, 0)
                    killed = pid in outstanding_kills and os.WIFSIGNALED(status) and os.WTERMSIG(status) == signal.SIGKILL
                    outstanding_kills.discard(pid)
                    if killed:
                        tree["sigkill_reaped"] += 1
                        info["forced"] = True
                    else:
                        tree["naturally_reaped"] += 1
                    tree_sample(tree, pid, name, "sigkill_reaped" if killed else "exited_reaped")
            except ChildProcessError:
                info["confirmed"] = True
                break
            if stopping or time.monotonic() >= settle_until:
                for pid in direct_children():
                    if pid in outstanding_kills:
                        continue
                    # No other thread can reap this PID, so it cannot be recycled
                    # before our wait. An exit racing kill is classified by wait status.
                    _, state, name = linux_process(pid)
                    if state in (b"Z", b"X") or os.waitid(os.P_PID, pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
                        continue
                    try:
                        os.kill(pid, signal.SIGKILL)
                        outstanding_kills.add(pid)
                        tree["sigkill_attempts"] += 1
                        tree_sample(tree, pid, name, "live_sigkill_requested")
                    except ProcessLookupError:
                        pass
            elif not sampled_grace:
                sampled_grace = True
                for pid in direct_children():
                    _, state, name = linux_process(pid)
                    if state and state not in (b"Z", b"X"):
                        tree["live_at_grace_start"] += 1
                        tree_sample(tree, pid, name, "alive_at_grace_start")
            time.sleep(.015)
        if outstanding_kills:
            info["forced"] = True
    except (OSError, ValueError, subprocess.SubprocessError) as exc:
        info["error"] = "owned_supervisor_error: " + str(exc)
        if child is None:
            info["confirmed"] = True
    new_file(control, info)

def linux_launch(argv, cwd, env, timeout, log):
    import release_evidence as logs
    control = log.parent / "process-tree.json"
    with logs.capture(log) as out:
        gate = subprocess.Popen([sys.executable, "-B", str(Path(__file__).resolve()), "_linux_child", str(control), *argv],
                                cwd=cwd, env=env, start_new_session=True, stdin=subprocess.DEVNULL, stdout=out, stderr=out)
        error = None
        try:
            gate.wait(timeout=timeout)
        except (subprocess.TimeoutExpired, KeyboardInterrupt) as exc:
            error = "run_cancelled" if isinstance(exc, KeyboardInterrupt) else "probe_timeout"
            gate.terminate()
            try:
                gate.wait(timeout=6)
            except subprocess.TimeoutExpired:
                os.killpg(gate.pid, signal.SIGKILL)
                gate.wait(timeout=3)
        try:
            data, _ = read_json(control)
            code = data.pop("exit_code")
            own_error = data.pop("error")
            if data["forced"] or not data["confirmed"]:
                own_error = own_error or "probe_left_processes_or_cleanup_unconfirmed"
            return code, data, error or own_error
        except (OSError, ValueError, KeyError):
            return None, {"confirmed": False, "forced": True}, error or "missing_owned_tree_receipt"


def launch(argv, cwd, env, timeout, log):
    import release_evidence as logs
    if sys.platform.startswith("linux"):
        return linux_launch(argv, cwd, env, timeout, log)
    cleanup = {"confirmed": False, "forced": False}
    error = None
    process, job, assigned = None, None, False
    with logs.capture(log) as out:
        try:
            if os.name == "nt":
                job = WindowsJob()
                launch_error = log.parent / "process-launch-error.json"
                gate = [sys.executable, "-B", str(Path(__file__).resolve()), "_child", str(launch_error), *argv]
                process = subprocess.Popen(gate, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=out, stderr=out)
                job.check(job.api.AssignProcessToJobObject(job.handle, int(process._handle)))
                assigned = True
                process.stdin.write(b"1")
                process.stdin.close()
            else:
                process = subprocess.Popen(argv, cwd=cwd, env=env, start_new_session=True,
                                           stdin=subprocess.DEVNULL, stdout=out, stderr=out)
            process.wait(timeout=timeout)
            if job and launch_error.exists():
                error = "probe_launch_error: " + str(read_json(launch_error)[0].get("error"))
        except subprocess.TimeoutExpired:
            error = "probe_timeout"
        except KeyboardInterrupt:
            error = "run_cancelled"
        except (OSError, ValueError, subprocess.SubprocessError) as exc:
            error = "probe_launch_error: " + str(exc)
        finally:
            if process is not None:
                try:
                    if job and not assigned:
                        process.kill()  # The gate never received permission to spawn the probe.
                        process.wait(timeout=3)
                        cleanup["confirmed"] = True
                    else:
                        active = job.active if job else lambda: group_active(process.pid)
                        if job:
                            # A normally exiting compiler/worker can still be draining after its launcher exits.
                            # Cancellation, failed argv or timeout must start cleanup immediately.
                            count, cleanup["owned_tree"] = job.after_exit(process.returncode == 0 and error is None)
                            was_active = bool(count)
                        else:
                            was_active = active()
                        if was_active:
                            cleanup["forced"] = True
                            if job:
                                job.check(job.api.TerminateJobObject(job.handle, 1))
                            else:
                                os.killpg(process.pid, signal.SIGKILL)
                        process.wait(timeout=3)
                        deadline = time.monotonic() + 1
                        while active() and time.monotonic() < deadline:
                            time.sleep(.05)
                        # A forcibly interrupted POSIX probe may have created a separate
                        # session. A Windows Job also contains those descendants.
                        cleanup["confirmed"] = not active() and not (not job and cleanup["forced"])
                    cleanup["pid" if not job or assigned else "gate_pid"] = process.pid
                except (OSError, subprocess.TimeoutExpired) as exc:
                    error = error or ("owned_tree_cleanup_error: " + str(exc))
            else:
                cleanup["confirmed"] = True
            if job:
                job.close()
    if cleanup["forced"] or not cleanup["confirmed"]:
        error = error or "probe_left_processes_or_cleanup_unconfirmed"
    code = process.returncode if process else None
    if os.name == "nt":
        new_file(log.parent / "process-tree.json", {**cleanup, "exit_code": code, "error": error})
    return code, cleanup, error


def reserve(resources, run_id, cid, directory):
    if not resources:
        return [], None
    directory.mkdir(parents=True, exist_ok=True)
    held = []
    try:
        for resource in sorted(resources):
            # One host-local lock per operator resource, including across concurrent runs.
            lock = directory / (hashlib.sha256(resource.encode()).hexdigest() + ".lock")
            try:
                handle = lock.open("x", encoding="utf-8")
            except FileExistsError:
                for acquired in held:
                    acquired.unlink()
                return [], resource
            with handle:
                handle.write(json.dumps({"run_id": run_id, "case_id": cid, "resource": resource}))
            held.append(lock)
    except BaseException:
        for acquired in held:
            acquired.unlink()
        raise
    return held, None


def release_locks(locks, run_id, cid):
    for lock in locks:
        owner = read_json(lock)[0]
        require((owner.get("run_id"), owner.get("case_id")) == (run_id, cid), "resource lock owner changed")
        lock.unlink()


def log_record(path):
    import release_evidence as logs
    return logs.file_record(path)


def evidence_digest(work, name):
    path = work / safe_name(name)
    # No output from a compiler is itself an observation. Keep empty log files
    # distinguishable from missing evidence; other v1 artifacts are non-empty.
    record = log_record(path)
    require(record["bytes"] > 0 or name.casefold().endswith(".log"), "empty evidence attachment")
    return record["sha256"]


NODE_ASSERTIONS = (
    "producer examples adapt register/plan/fresh observation/claim without crossing epochs",
    "v2 refuses the default wave mount, changed capabilities and a foreign plan identity or action",
    "extended named requests retain click action and use the same receipt path",
    "guarded start failures retain their actual cancellation reason before a started receipt",
    "each profile advertises only its named actions and mapped joint ranges",
    "both single-arm reservations seal exact sparse angles and transfer once through positive presentation",
    "same-session live data, stale hold, reconnect and demo exit preserve real pose",
)


def exit_observation(case, work, code):
    cid = case["case_id"]
    data = {"exit_code": code}
    if code != 0:
        return data
    path = work / "probe.log"
    require(log_record(path)["bytes"] > 0, "successful exit-only probe has no assertion log")
    log = path.read_text(encoding="utf-8", errors="replace")
    if cid == "f.release.python_fixtures":
        summary = re.search(r"(?m)^Ran (\d+) tests? in [^\n]+\n\s*OK(?: \(skipped=(\d+)\))?\s*\Z", log)
        require(summary and int(summary[1]) > int(summary[2] or 0), "no executed unittest assertions")
        data.update(tests=int(summary[1]), passed=int(summary[1]) - int(summary[2] or 0), skipped=int(summary[2] or 0))
    elif cid in {"b.renderer.node", "b.rig_interruption"}:
        counts = {k: int(v) for k, v in re.findall(r"(?m)^# (tests|pass|fail|cancelled|skipped|todo) (\d+)\s*$", log)}
        names = NODE_ASSERTIONS if cid == "b.rig_interruption" else NODE_ASSERTIONS[-1:]
        require(set(counts) == {"tests", "pass", "fail", "cancelled", "skipped", "todo"}
                and counts["tests"] == counts["pass"] >= len(names) and all(counts[k] == 0 for k in ("fail", "cancelled", "skipped", "todo"))
                and all(re.search(r"(?m)^ok \d+ - " + re.escape(name) + r"\s*$", log) for name in names),
                "missing, skipped or incomplete named Node assertions")
        data.update(counts)
    elif cid == "f.toolchain.fixtures":
        total = re.search(r"(?m)^(\d+) toolchain fixture checks passed\.\s*$", log)
        require(total and int(total[1]) > 0 and len(re.findall(r"(?m)^PASS .+", log)) >= int(total[1]),
                "toolchain fixture exited without its assertion count")
        data["passed"] = int(total[1])
    elif cid in {"f.install.portable", "f.windows.ntfs_transactions"}:
        total = re.search(r"(?m)^PASS (\d+) install receipts using synthetic SQLite", log)
        require(total and int(total[1]) > 0 and "PASS project ownership, staged binary/UI/voice/ASR/retrieval assets" in log,
                "installation fixture lacks its receipt count or final rollback checks")
        data["install_receipts"] = int(total[1])
        if cid == "f.windows.ntfs_transactions":
            require("PASS four Windows locked-target transaction checks." in log, "missing Windows NTFS lock assertions")
            data["locked_target_checks"] = 4
    return data


def parse_probe(case, work, binding, code, *, snapshot=None, window=None, site_identity=None, bounded=True,
                microphone_pin=None, legacy_capture=False, source_root=None):
    import release_evidence as logs
    preflight.validate_model_device_case(case)
    fmt = case["result_format"]
    if fmt == "exit_code":
        return ("PASS" if code == 0 else "FAIL", None if code == 0 else "PRODUCT_ASSERTION",
                (exit_observation(case, work, code) if bounded else {"exit_code": code}), True, {})
    path = work / ("probe/report.json" if fmt == "http_v1" else "probe-report.json")
    require(path.stat().st_size <= 16 * 1024 * 1024, "probe report is too large")
    data, sha = read_json(path)
    evidence = {str(path.relative_to(work).as_posix()): sha}
    require(type(data.get("schema_version")) is int and data["schema_version"] == 1, "invalid probe report schema")
    extra = data.get("evidence_files", {})
    require(isinstance(extra, dict) and len(extra) <= 16, "invalid probe evidence attachments")
    if fmt == "browser_v1":
        # The v1 protocol fixes the two gait frames and three page views. Audit
        # each actual file, including partial observations recorded on failure.
        names = {"left-support.png", "right-support.png", "desktop-walking.png", "desktop-whale.png", "narrow-robot.png"}
        shots = data.get("screenshots", [])
        require(isinstance(shots, list) and len(shots) <= len(names), "invalid browser screenshot list")
        if shots or data.get("status") == "PASS":
            require(data.get("artifacts_directory") == "probe", "invalid browser screenshot directory")
        seen = set()
        extra = dict(extra)
        for shot in shots:
            require(isinstance(shot, dict) and isinstance(shot.get("file"), str) and shot["file"] in names
                    and shot["file"] not in seen, "invalid or duplicate browser screenshot")
            name = shot["file"]
            rel = "probe/" + name
            require(rel not in extra or extra[rel] == shot.get("sha256"), "conflicting browser screenshot digests")
            extra[rel] = shot.get("sha256")
            seen.add(name)
        require(data.get("status") != "PASS" or seen == names, "browser PASS lacks all five screenshot receipts")
    used = {name.casefold() for name in evidence}
    for name, pin in extra.items():
        require(len(safe_name(name)) <= 255 and name.casefold() not in used
                and name.casefold() not in {"result.json", "probe.log", "process-tree.json", logs.CAPTURE_RECEIPT},
                "invalid or duplicate probe evidence path")
        check_hash(name, pin, evidence_digest(work, name))
        evidence[name] = pin
        used.add(name.casefold())
    require(data.get("candidate_manifest_sha256") == binding["candidate_manifest_sha256"],
            "probe report belongs to a different candidate")
    if fmt == "http_v1":
        require(data.get("test_type") == "release_process_http_fixture" and type(data.get("passed")) is bool
                and data.get("executable", {}).get("sha256") == binding["executable_sha256"],
                "wrong HTTP report type or executable")
        require((data.get("acceptance_run_id"), data.get("acceptance_case_id")) ==
                (binding["run_id"], binding["case_id"]), "stale HTTP run or case")
        checked_git = data.get("ui_build_git", data.get("git", {}))
        require(checked_git.get("sha") == binding["source_sha"], "HTTP report belongs to another Git revision")
        require(data.get("candidate_verified") is True and data.get("candidate_unchanged_after_run") is True
                and not str(data.get("error", "")).startswith("asset_http_hash_mismatch"),
                "HTTP artifact mismatch or incomplete candidate evidence")
        clean = (data.get("process_exit_code") == 0 and data.get("shutdown_http_accepted") is True
                 and data.get("descriptor_removed_by_process") is True and not data.get("forced_owned_process_stop"))
        passed = data["passed"]
        require((passed and code == 0) or (not passed and code == 1), "HTTP report/exit mismatch")
        if passed:
            require(clean and data.get("checks_passed") is True, "incomplete HTTP PASS receipt")
        elif not data.get("checks_passed"):
            require(data.get("error_type") in ("AssertionError", "SmokeFailure"),
                    "HTTP probe infrastructure failed before it established a product assertion")
        return ("PASS" if passed else "FAIL", None if passed else "PRODUCT_ASSERTION",
                {"http_passed": passed, "error_type": data.get("error_type")},
                clean, evidence)
    require(data.get("run_id") == binding["run_id"] and data.get("case_id") == binding["case_id"],
            "stale probe run or case ID")
    require(data.get("executable_sha256") == binding["executable_sha256"]
            and data.get("git", {}).get("sha") == binding["source_sha"], "probe reports a different exe or Git revision")
    status, reason = data.get("status"), data.get("reason")
    clean = data.get("cleanup", {}).get("confirmed")
    require(type(clean) is bool and status in {"PASS", "FAIL", "NOT_RUN"}, "invalid probe status or cleanup")
    stage = {}
    if fmt == "browser_v1":
        require(data.get("test_type") == "release_browser_webgl", "wrong browser report type")
        version = data.get("browser_diagnostic_version")
        if (case["case_id"] == "f.release.webgl" and status != "PASS"
                and reason in ("PRODUCT_ASSERTION", "ENV_REQUIRED", "EXECUTOR_ERROR")
                and type(version) is int and version == 1 and logs.webgl_stage(data.get("failure_stage"))):
            stage = {"browser_failure_stage": data["failure_stage"]}
        if status == "PASS":
            require(data.get("passed") is True and data.get("execution_layer") == "release_webgl"
                    and data.get("candidate_attributed") is True and data.get("browser", {}).get("engine") == "chromium"
                    and bool(data.get("browser", {}).get("version")), "browser PASS lacks real release WebGL evidence")
    else:
        require(fmt == "receipt_v1" and data.get("freeze_sha256") == binding["freeze_sha256"],
                "unknown or stale acceptance probe receipt")
        if any(arg in ("scripts/validation/release_contract_checks.py", "{root}/scripts/validation/release_contract_checks.py")
               for arg in case["argv"]):
            from release_contract_evidence import recheck
            stage.update(recheck(case, work, data, code, source_root=source_root))
        if "scripts/validation/release_simulation.py" in case["argv"]:
            from release_simulation import recheck_receipt
            require(all(data.get(key) == binding.get(key) for key in
                    ("case_snapshot_sha256", "ui_manifest_sha256", "build_report_sha256")), "scene receipt uses other frozen inputs")
            stage.update(recheck_receipt(case, work, data, code, source_root=source_root))
    if case["case_id"] in preflight.MODEL_DEVICE_SCOPES:
        from release_model_batch import recheck_receipt
        require(snapshot is not None and window, "missing central model/device run context")
        recheck_receipt(case["case_id"], work, data, binding, snapshot, *window, site_identity,
                        microphone_pin=microphone_pin, legacy_capture=legacy_capture)
    if reason == "EXECUTOR_ERROR":
        require(status in {"NOT_RUN", "FAIL"} and code == 3, "executor-error receipt and exit code disagree")
        return "NOT_RUN", reason, {"reported_status": status, "detail": data.get("observation"),
                                   "error_code": data.get("error_code"), **stage}, clean, evidence
    require((status == "PASS" and reason is None and code == 0) or
            (status == "FAIL" and reason == "PRODUCT_ASSERTION" and code == 1) or
            (status == "NOT_RUN" and reason in {"ENV_REQUIRED", "DEP_REQUIRED", "NOT_AUTHORIZED"} and code == 2),
            "probe result, reason and exit code disagree")
    if "observation_sha256" in binding and status in {"PASS", "FAIL"}:
        observed = data.get("observation")
        require(data.get("source") == "operator_observation" and isinstance(observed, dict)
                and observed.get("source") == "operator_observation" and observed.get("source_run_id") != binding["run_id"]
                and observed.get("source_receipt_sha256") == binding["observation_sha256"]
                and evidence.get("field-source.json") == binding["observation_sha256"]
                and isinstance(observed.get("site_cleanup_confirmed"), bool), "missing or wrong independent field evidence")
        raw, _ = field.read_observation(work / "field-source.json", binding["observation_sha256"])
        accepted, original = field.evaluate(raw, binding["case_id"], binding, binding["case_snapshot_sha256"],
                                            allow_missing_build=True)
        require((status == "PASS") == accepted and all(observed.get(k) == v for k, v in original.items()),
                "field import result disagrees with original observation")
        if "installed_sha256" in raw:
            require(observed.get("installed_sha256", {}).get("observed") == raw["installed_sha256"],
                    "installed file observation changed on import")
    return status, reason, {"status": status, "detail": data.get("observation", data.get("error_code")), **stage}, clean, evidence


def binding_for(freeze, sha, run_id, cid):
    binding = {"run_id": run_id, "case_id": cid, "freeze_sha256": sha, "source_sha": freeze["source_sha"],
            "executable_sha256": freeze["executable_sha256"],
            "candidate_manifest_sha256": freeze["candidate_manifest_sha256"],
            "case_snapshot_sha256": digest(freeze["cases"][cid])}
    if "scripts/validation/release_simulation.py" in freeze["cases"][cid]["definition"].get("argv", ()):
        binding.update(ui_manifest_sha256=freeze["ui_manifest_sha256"],
                       build_report_sha256=freeze["native_provenance"]["sha256"])
    if freeze.get("observations") and cid in freeze["observations"]["receipt_sha256"]:
        binding["observation_sha256"] = freeze["observations"]["receipt_sha256"][cid]
        binding["ui_manifest_sha256"] = freeze["ui_manifest_sha256"]
    return binding


def fresh_row(case, binding):
    return {"schema_version": 1, "binding": binding, "owner": case["owner"], "feature": case["feature"],
            "level": case["level"], "required": case["required"], "requirements": case["requirements"],
            "implementation_commit": binding["source_sha"] if case["implementation_commit"] == "candidate"
            else case["implementation_commit"],
            "expected": case["expected"], "cleanup_expected": case["cleanup"], "executed": False,
            "probe_started": False, "status": "NOT_RUN", "reason": "NOT_SELECTED", "observed": {},
            "cleanup": {"confirmed": True, "forced": False}, "evidence": {}, "runner_errors": []}


def case_environment(case, binding, context):
    """Scope a child to this run's grants. A host shell cannot supply a device or C operator slot."""
    env = {**os.environ, **{"AI_TUTOR_ACCEPTANCE_" + key.upper(): str(value) for key, value in binding.items()}}
    for name in ("AI_TUTOR_ACCEPTANCE_MODEL_BATCH", "AI_TUTOR_ACCEPTANCE_AUTHORIZATIONS",
                 "AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256", "AI_TUTOR_C_SLOT_FILE", "AI_TUTOR_C_SLOT_SHA256"):
        env.pop(name, None)
    cid = case["case_id"]
    if cid in preflight.MODEL_DEVICE_SCOPES:
        preflight.validate_model_device_case(case)
        scopes = set(case["requirements"].get("authorizations", ())).intersection(context.get("authorizations", ()))
        env["AI_TUTOR_ACCEPTANCE_AUTHORIZATIONS"] = json.dumps(sorted(scopes))
        if cid == "c.field_microphone":
            physical_pin = context.get(preflight.MICROPHONE_PIN)
            require("physical_microphone" in scopes and isinstance(physical_pin, str) and preflight.SHA256.fullmatch(physical_pin),
                    "physical capture lacks its authorization or endpoint pin")
            env["AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256"] = physical_pin
        else:
            env["AI_TUTOR_ACCEPTANCE_MODEL_BATCH"] = json.dumps(context.get("model_batch"))
    return env


def run_one(case, freeze, row, work, root, context, lockdir, verify_inputs):
    import release_evidence as logs
    cid, binding = case["case_id"], row["binding"]
    issues = missing(case, freeze["cases"][cid], root, context, freeze)
    if (cid in {"c.real_omni_motion", "c.real_deepseek_fallback", "c.synthetic_voice"}
            and "scripts/validation/release_model_batch.py" in case["argv"] and work.is_relative_to(root)):
        issues.append({"reason": "ENV_REQUIRED", "detail": "C6 requires a new --output outside the source checkout."})
    if issues:
        row.update(reason=issues[0]["reason"], observed={"issues": issues})
        return
    verify_inputs()
    argv = command_for(case, freeze, work, binding["run_id"], context, binding["freeze_sha256"])
    held, busy = reserve(case["resources"], binding["run_id"], cid, lockdir)
    if busy:
        row.update(reason="ENV_REQUIRED", observed={"busy_resource": busy})
        return
    try:
        env = case_environment(case, binding, context)
        env["AI_TUTOR_ACCEPTANCE_UI_MANIFEST_SHA256"] = freeze["ui_manifest_sha256"]
        overrides = context.get("tools", {})
        directories = [str(Path(overrides[k]).parent) for k in case["requirements"].get("tools", []) if k in overrides]
        if directories:
            env["PATH"] = os.pathsep.join([*dict.fromkeys(directories), env.get("PATH", "")])
        program = shutil.which(argv[0], path=env.get("PATH"))
        require(program is not None, f"case executable is unavailable: {argv[0]}")
        real_program = Path(program).resolve()
        row["launch_program"] = {"path": str(real_program), "sha256": hash_file(real_program)}
        timeout = case["timeout_seconds"]
        if cid in {"c.real_omni_motion", "c.real_deepseek_fallback", "c.synthetic_voice"} and context.get("model_batch"):
            site = context["model_batch"]
            require(checked_path(site["config"]).stat().st_size <= 65536, "oversize private C6 environment")
            config, _ = read_json(site["config"], site["config_sha256"])
            end = config.get("slot_window", {}).get("end_utc")
            if end:
                remaining = (logs.timestamp(end) - datetime.now(timezone.utc)).total_seconds()
                if remaining <= 0:
                    row.update(reason="ENV_REQUIRED", observed={"detail": "Reserved C6 slot has ended."},
                               cleanup={"confirmed": True, "forced": False}, ended_at=now())
                    return
                timeout = min(remaining, timeout)
        row.update(argv=argv, started_at=now(), timeout_seconds=timeout, cleanup={"confirmed": False, "forced": False})
        code, cleanup, error = launch(argv, root, env, timeout, work / "probe.log")
        row.update(probe_started="pid" in cleanup, exit_code=code, cleanup=cleanup, ended_at=now())
        if error:
            row.update(reason="EXECUTOR_ERROR", observed={"process_error": error})
            row["runner_errors"].append(error)
        tree_confirmed = cleanup["confirmed"]
        cleanup["process_tree_confirmed"] = tree_confirmed
        if row["probe_started"] and case["resources"] and (case["result_format"] != "exit_code" or error):
            # Resource recovery needs the structured probe's receipt as well as
            # the OS process check. A broken report cannot free a GPU/device slot.
            cleanup["confirmed"] = False
        row["log"] = logs.captured_log(work / "probe.log")
        tree_path = work / "process-tree.json"
        if tree_path.exists():
            row["process_tree_sha256"] = hash_file(tree_path)
        if case["result_format"] != "exit_code":
            raw_name = "probe/report.json" if case["result_format"] == "http_v1" else "probe-report.json"
            if (work / raw_name).exists():
                row["evidence"][raw_name] = evidence_digest(work, raw_name)
        if row["probe_started"] and code is not None and not error:
            status, reason, observed, probe_clean, evidence = parse_probe(case, work, binding, code,
                source_root=freeze["paths"]["root"], snapshot=freeze["cases"][cid], window=(logs.timestamp(row["started_at"]), logs.timestamp(row["ended_at"])),
                site_identity=preflight.model_site_identity(context.get("model_batch")),
                microphone_pin=context.get(preflight.MICROPHONE_PIN))
            row.update(status=status, reason=reason, executed=status in {"PASS", "FAIL"},
                       observed=observed, evidence=evidence)
            cleanup["confirmed"] = tree_confirmed and probe_clean
            if reason == "EXECUTOR_ERROR":
                row["probe_reported_executor_error"] = True
                error_code = observed.get("error_code")
                row["runner_errors"].append(error_code if isinstance(error_code, str) and error_code else "probe_reported_executor_error")
            if not probe_clean:
                row["runner_errors"].append("probe_cleanup_unconfirmed")
            if status == "PASS" and not cleanup["confirmed"]:
                row.update(status="NOT_RUN", reason="EXECUTOR_ERROR", executed=False)
    finally:
        if row["cleanup"]["confirmed"]:
            release_locks(held, binding["run_id"], cid)
        else:
            row["cleanup"]["held_resource_locks"] = [str(p) for p in held]


def audit_run(directory, freeze, sha, expected_run=None):
    """Re-open every required report, including its raw probe evidence, before counting it."""
    import release_evidence as logs
    directory = checked_path(directory, directory=True)
    run, run_sha = read_json(directory / "run.json", expected_run)
    require(run.get("kind") == "acceptance_run" and run.get("schema_version") == 1
            and run.get("freeze_sha256") == sha and run.get("source_sha") == freeze["source_sha"],
            "run belongs to a different freeze or Git revision")
    original = read_json(directory / "freeze.json", sha)[0]
    require({**original, "paths": freeze["paths"]} == freeze, "run has a different freeze snapshot")
    for field in ("environment_sha256", "start_sha256"):
        require(isinstance(run.get(field), str) and re.fullmatch("[0-9a-f]{64}", run[field]), "missing run evidence digest")
    environment, _ = read_json(directory / "environment.json", run["environment_sha256"])
    start, _ = read_json(directory / "run-start.json", run["start_sha256"])
    require(all(start.get(k) == run.get(k) for k in (
        "run_id", "source_sha", "freeze_sha256", "requested", "selected", "previous", "started_at",
        "context_sha256", "environment_sha256")), "run changed identity or selection after starting")
    run_id = run.get("run_id")
    require(isinstance(run_id, str) and re.fullmatch("[0-9a-f]{32}", run_id), "missing or invalid run ID")
    requested, selected = selection(freeze, run.get("requested", []))
    require(run.get("selected") == selected, "run selection is inconsistent")
    started, ended = logs.timestamp(run["started_at"]), logs.timestamp(run["finished_at"])
    require(started <= ended, "run ends before it starts")
    bounded = "release_evidence.py" in freeze.get("executor_modules", {})
    order = freeze["case_order"]
    errors = list(run.get("runner_errors", []))
    integrity_errors = []
    rows = []
    case_root = checked_path(directory / "cases", directory=True)
    if set(run["receipts"]) != set(order) or {p.name for p in case_root.iterdir()} != set(order):
        integrity_errors.append("missing, duplicate or foreign case records")
    for cid in order:
        case = freeze["cases"][cid]["definition"]
        binding = binding_for(freeze, sha, run_id, cid)
        try:
            work = checked_path(case_root / cid, directory=True)
            expected_sha = run["receipts"][cid]
            require(isinstance(expected_sha, str) and re.fullmatch("[0-9a-f]{64}", expected_sha),
                    "missing case receipt digest")
            row, receipt_sha = read_json(work / "result.json", expected_sha)
            require(row.get("schema_version") == 1 and row.get("binding") == binding
                    and row.get("required") is case["required"] and row.get("expected") == case["expected"]
                    and row.get("input_sha256") == freeze["cases"][cid]["inputs"]
                    and row.get("probe_sha256") == freeze["cases"][cid]["probes"],
                    "stale case, candidate, input, run or expected assertion")
            require(isinstance(row.get("runner_errors"), list) and type(row.get("executed")) is bool
                    and type(row.get("probe_started")) is bool and type(row.get("cleanup", {}).get("confirmed")) is bool, "invalid case receipt")
            if row.get("probe_started") or "log" in row:
                read_log = logs.captured_log if bounded else log_record
                require(row.get("log") == read_log(work / "probe.log"), "probe log digest mismatch")
                require(started <= logs.timestamp(row["started_at"]) <= logs.timestamp(row["ended_at"]) <= ended,
                        "case execution outside its run window")
            if bounded and case["result_format"] != "exit_code":
                report_name = "probe/report.json" if case["result_format"] == "http_v1" else "probe-report.json"
                require(not (work / report_name).exists() or report_name in row["evidence"], "late or unregistered probe report")
            if "process_tree_sha256" in row:
                tree, _ = read_json(work / "process-tree.json", row["process_tree_sha256"])
                require(tree.get("pid") == row["cleanup"].get("pid") and tree["exit_code"] == row["exit_code"]
                        and tree["confirmed"] == row["cleanup"].get("process_tree_confirmed")
                        and tree["forced"] == row["cleanup"]["forced"], "owned process tree receipt mismatch")
            status = row.get("status")
            require(status in {"PASS", "FAIL", "NOT_RUN"} and row["executed"] == (status in {"PASS", "FAIL"}),
                    "invalid case outcome")
            require((cid in selected or (status == "NOT_RUN" and row.get("reason") == "NOT_SELECTED"))
                    and (status != "NOT_RUN" or bool(row.get("reason"))), "selected case mismatch")
            known_receipt = row.get("probe_started") and row["reason"] in {"ENV_REQUIRED", "DEP_REQUIRED", "NOT_AUTHORIZED"}
            if status in {"PASS", "FAIL"} or row.get("probe_reported_executor_error") is True or known_receipt:
                require(row.get("probe_started") and type(row.get("exit_code")) is int,
                        "tested case is missing execution evidence")
                require(set(case["requirements"].get("authorizations", ())) <= set(environment.get("authorizations", ())),
                        "case executed without its recorded authorization")
                outcome, expected_reason, observation, clean, expected_evidence = parse_probe(case, work, binding, row["exit_code"],
                    source_root=freeze["paths"]["root"], snapshot=freeze["cases"][cid], window=(logs.timestamp(row["started_at"]), logs.timestamp(row["ended_at"])),
                    site_identity=environment.get("model_site"), bounded=bounded,
                    microphone_pin=environment.get(preflight.MICROPHONE_PIN),
                    legacy_capture=preflight.MICROPHONE_PIN not in environment)
                require(outcome == status and expected_reason == row["reason"] and row.get("evidence") == expected_evidence
                        and row["observed"] == observation, "case outcome, observation or report digest mismatch")
                require(status != "PASS" or (clean and row["cleanup"]["confirmed"]), "PASS without verified cleanup")
            for rel, expected in row["evidence"].items():
                check_hash(rel, expected, evidence_digest(work, rel))
            if row["reason"] == "EXECUTOR_ERROR" or not row["cleanup"]["confirmed"]:
                require(bool(row["runner_errors"]), "executor/cleanup failure omitted from errors")
            errors.extend(f"{cid}: {e}" for e in row["runner_errors"])
            rows.append({"case_id": cid, "required": case["required"], "status": status,
                         "reason": row["reason"], "receipt_sha256": receipt_sha,
                         "evidence": f"cases/{cid}/result.json"})
            if row.get("execution_mode") == "offline_observation_import":
                rows[-1].update(execution_mode="offline_observation_import", physical_action_executed_by_runner=False)
                detail = row["observed"].get("detail")
                if isinstance(detail, dict) and detail.get("source") == "operator_observation":
                    for key in ("source", "source_run_id", "observed_at", "site_cleanup_confirmed"):
                        rows[-1][key] = detail[key]
        except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
            integrity_errors.append(f"{cid}: {exc}")
            rows.append({"case_id": cid, "required": case["required"], "status": "NOT_RUN",
                         "reason": "EXECUTOR_ERROR"})
    counts = {status: sum(r["status"] == status for r in rows) for status in ("PASS", "FAIL", "NOT_RUN")}
    errors.extend(integrity_errors)
    code = (3 if errors else 1 if counts["FAIL"] else
            2 if any(r["required"] and r["status"] != "PASS" for r in rows) else 0)
    result = {"schema_version": 1, "kind": "acceptance_summary", "run_id": run_id, "run_sha256": run_sha,
            "freeze_sha256": sha, "source_sha": freeze["source_sha"], "native_provenance": freeze["native_provenance"],
            "candidate_manifest_sha256": freeze["candidate_manifest_sha256"], "executable_sha256": freeze["executable_sha256"],
            "requested": requested, "selected": selected, "cases": rows, "counts": counts,
            "previous": run.get("previous"), "runner_errors": errors, "integrity_errors": integrity_errors, "exit_code": code,
            "outcome": ("REQUIRED_PASSED", "PRODUCT_FAILED", "INCOMPLETE", "EXECUTOR_ERROR")[code]}
    stored = directory / "summary.json"
    if stored.exists():
        try:
            require(read_json(stored)[0] == result, "stored summary differs from independently audited case receipts")
        except (OSError, ValueError) as exc:
            result["runner_errors"].append(str(exc))
            result["integrity_errors"].append(str(exc))
            result.update(exit_code=3, outcome="EXECUTOR_ERROR")
    return result


def previous_record(path, pin, selected, new_source_sha):
    if not path:
        return None
    old_freeze, old_sha = load_freeze(path / "freeze.json", live=False)
    old = audit_run(path, old_freeze, old_sha, pin)
    # Broken artifacts must never serve as a prior failure anchor. Genuine probe
    # timeouts and cleanup errors still have an intact, explicitly untested receipt.
    require(not old["integrity_errors"], "previous run has missing or corrupt evidence")
    return {"run_id": old["run_id"], "run_sha256": old["run_sha256"], "freeze_sha256": old_sha,
            "source_sha": old["source_sha"], "retest_source_sha": new_source_sha,
            "candidate_manifest_sha256": old["candidate_manifest_sha256"],
            "case_records": [r for r in old["cases"] if r["status"] == "FAIL" or r["case_id"] in selected]}


def run_matrix(path, pin, output, ids, context, prior=None, prior_sha=None, lockdir=None, locations=None):
    freeze, sha = load_freeze(path, pin, locations=locations)
    wanted, selected = selection(freeze, ids)
    root = Path(freeze["paths"]["root"])
    output = absolute(output)
    require(not output.is_relative_to(Path(freeze["paths"]["ui"])), "run output cannot be inside the UI")
    previous = previous_record(prior, prior_sha, selected, freeze["source_sha"])
    output.mkdir(mode=0o700, parents=True, exist_ok=False)
    checked_path(output, directory=True)
    (output / "cases").mkdir()
    frozen_bytes = Path(path).read_bytes()
    check_hash(path, sha, hashlib.sha256(frozen_bytes).hexdigest())
    new_file(output / "freeze.json", frozen_bytes)
    run_id = uuid.uuid4().hex
    run = {"schema_version": 1, "kind": "acceptance_run", "run_id": run_id,
           "source_sha": freeze["source_sha"], "freeze_sha256": sha, "requested": wanted,
           "selected": selected, "previous": previous, "started_at": now(),
           "context_sha256": digest(context), "receipts": {}, "runner_errors": []}
    new_file(output / "environment.json", preflight.inspect_environment(root, context))
    run["environment_sha256"] = hash_file(output / "environment.json")
    new_file(output / "run-start.json", run)
    run["start_sha256"] = hash_file(output / "run-start.json")
    lockdir = Path(lockdir or (Path(tempfile.gettempdir()) / "ai-tutor-acceptance-reservations-v1"))
    done, blocked, stop = {}, set(), None
    for cid in freeze["case_order"]:
        snapshot = freeze["cases"][cid]
        case = snapshot["definition"]
        row = fresh_row(case, binding_for(freeze, sha, run_id, cid))
        row.update(input_sha256=snapshot["inputs"], probe_sha256=snapshot["probes"])
        if "{observation}" in " ".join(case["argv"]):
            row.update(execution_mode="offline_observation_import", physical_action_executed_by_runner=False)
        work = output / "cases" / cid
        work.mkdir()
        if cid in selected:
            try:
                unmet = [i for i in case.get("after", []) if done.get(i) != "PASS"]
                if stop or "*" in blocked or blocked.intersection(case["resources"]):
                    row.update(reason="CANCELLED" if stop == "run_cancelled" else "CLEANUP_UNCONFIRMED",
                               observed={"detail": stop or "A conflicting earlier case has unconfirmed cleanup."})
                elif unmet:
                    row.update(reason="DEP_REQUIRED", observed={"unpassed_prerequisites": unmet})
                else:
                    run_one(case, freeze, row, work, root, context, lockdir,
                            lambda: load_freeze(path, sha, locations=locations))
            except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as exc:
                row.update(reason="EXECUTOR_ERROR")
                row["runner_errors"].append(str(exc))
            except KeyboardInterrupt:
                row.update(reason="EXECUTOR_ERROR")
                row["runner_errors"].append("run_cancelled")
            if not row["cleanup"]["confirmed"]:
                blocked.update(case["resources"] or ["*"])
            detail = row["observed"].get("detail")
            if isinstance(detail, dict) and detail.get("source") == "operator_observation" and detail.get("site_cleanup_confirmed") is False:
                blocked.update(field.SITE_RESOURCES.get(cid, ()))
            if "run_cancelled" in row["runner_errors"]:
                stop = "run_cancelled"
        if previous:
            row["previous_records"] = [r for r in previous["case_records"] if r["case_id"] == cid]
        done[cid] = row["status"] if not row["runner_errors"] else "ERROR"
        report_path = work / "result.json"
        new_file(report_path, row)
        run["receipts"][cid] = hash_file(report_path)
    try:
        load_freeze(path, sha, locations=locations)
    except (OSError, ValueError, KeyError, TypeError, AttributeError) as exc:
        run["runner_errors"].append(f"post-run candidate, probes or source changed: {exc}")
    run["finished_at"] = now()
    new_file(output / "run.json", run)
    summary = audit_run(output, freeze, sha)
    new_file(output / "summary.json", summary)
    return summary


def options():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    freeze = commands.add_parser("freeze")
    for name in ("exe", "ui", "manifest", "output"):
        freeze.add_argument("--" + name, type=Path, required=True)
    freeze.add_argument("--root", type=Path, default=Path.cwd())
    freeze.add_argument("--catalog", type=Path)
    freeze.add_argument("--manifest-sha256", required=True)
    freeze.add_argument("--build-report", type=Path, help="release-build.json from the candidate build")
    freeze.add_argument("--build-report-sha256", help="publisher's independently recorded SHA-256 of release-build.json")
    freeze.add_argument("--previous-install", type=Path, help="previous installation source/bundle and two independent hashes")
    freeze.add_argument("--observations", type=Path, help="spec with pinned, redacted field observation files (optional)")
    before = commands.add_parser("preflight")
    choice = before.add_mutually_exclusive_group(required=True)
    choice.add_argument("--freeze", type=Path)
    choice.add_argument("--catalog", type=Path, help="read-only preview before candidate assets are available")
    before.add_argument("--root", type=Path, default=Path.cwd())
    before.add_argument("--output", type=Path, help="new optional preflight report")
    run = commands.add_parser("run")
    run.add_argument("--freeze", type=Path, required=True)
    run.add_argument("--output", type=Path, required=True)
    run.add_argument("--previous", type=Path, help="previous run directory; does not count old passes")
    run.add_argument("--previous-run-sha256")
    for cmd in (before, run):
        cmd.add_argument("--context", type=Path, help="operator authorization and occupancy JSON")
        cmd.add_argument("--case", action="append", dest="ids", help="case ID, repeat for additional cases")
    summary = commands.add_parser("summarize")
    summary.add_argument("--freeze", type=Path, required=True)
    summary.add_argument("--run", type=Path, required=True)
    summary.add_argument("--run-sha256")
    export = commands.add_parser("export", help="write an allowlisted public evidence index after a pinned audit")
    export.add_argument("--freeze", type=Path, required=True)
    export.add_argument("--run", type=Path, required=True)
    export.add_argument("--run-sha256", required=True)
    export.add_argument("--output", type=Path, required=True)
    for cmd in (before, run, summary, export):
        cmd.add_argument("--freeze-sha256", required=cmd is export, help="independently recorded acceptance freeze hash")
        cmd.add_argument("--at", action="append", default=[], metavar="KEY=PATH",
                         help="relocate identical root/exe/ui/manifest/catalog/build_report onto this host")
    return parser


def main(argv=None):
    import release_evidence as logs
    args = options().parse_args(argv)
    try:
        locations = {}
        for item in getattr(args, "at", []):
            key, sep, value = item.partition("=")
            require(sep and key and value and key not in locations, "invalid or duplicate --at binding")
            locations[key] = value
        if args.operation == "freeze":
            root = absolute(args.root)
            paths = {k: str(absolute(getattr(args, k))) for k in ("exe", "ui", "manifest")}
            paths.update(root=str(root), catalog=str(absolute(args.catalog or root / "scripts/validation/release_cases_v1.json")))
            if args.build_report:
                paths["build_report"] = str(absolute(args.build_report))
            if args.previous_install:
                paths["previous_install"] = str(absolute(args.previous_install))
            if args.observations:
                paths["observations"] = str(absolute(args.observations))
            freeze = frozen_state(paths, args.manifest_sha256, args.build_report_sha256)
            if args.observations:
                field.validate_present_records(freeze)
            require(not absolute(args.output).is_relative_to(Path(paths["ui"])), "freeze output cannot be inside the UI")
            new_file(args.output, freeze)
            result = {"freeze": str(args.output), "freeze_sha256": hash_file(args.output),
                      "source_sha": freeze["source_sha"], "cases": len(freeze["case_order"]), "exit_code": 0}
        elif args.operation == "preflight":
            if args.freeze:
                freeze, _ = load_freeze(args.freeze, args.freeze_sha256, locations=locations)
                root = Path(freeze["paths"]["root"])
            else:
                require(not args.freeze_sha256 and not locations, "freeze SHA and --at require --freeze")
                root = absolute(args.root)
                _, _, cases = catalog_at(args.catalog)
                freeze = {"case_order": [c["case_id"] for c in cases],
                          "cases": {c["case_id"]: {"definition": c, "probes": project_files(root, c["probe_files"]),
                                    "inputs": project_files(root, c["input_files"])} for c in cases}}
            result = preflight_matrix(freeze, root, context_at(args.context), args.ids)
            if args.output:
                new_file(args.output, result)
        elif args.operation == "run":
            require(not args.previous_run_sha256 or args.previous, "previous run SHA requires --previous")
            result = run_matrix(args.freeze, args.freeze_sha256, args.output, args.ids, context_at(args.context),
                                args.previous, args.previous_run_sha256, locations=locations)
        else:
            freeze, sha = load_freeze(args.freeze, args.freeze_sha256, locations=locations)
            result = audit_run(args.run, freeze, sha, args.run_sha256)
            if args.operation == "export":
                index = logs.public_index(args.run, freeze, result)
                payload = encoded(index)
                require(len(payload) <= logs.PUBLIC_LIMIT, "public evidence index exceeds 1 MiB")
                new_file(args.output, payload)
                result = {"kind": index["kind"], "index_sha256": hash_file(args.output),
                          "outcome": index["outcome"], "exit_code": index["exit_code"]}
        print(json.dumps(result, ensure_ascii=True, indent=2))
        return result["exit_code"]
    except (OSError, ValueError, KeyError, TypeError, AttributeError, subprocess.SubprocessError) as exc:
        print(json.dumps({"kind": "acceptance_error", "outcome": "EXECUTOR_ERROR", "exit_code": 3,
                          "runner_errors": [str(exc)]}, ensure_ascii=True))
        return 3


if __name__ == "__main__":
    if sys.argv[1:2] == ["_compile_gate"]:
        if sys.stdin.buffer.read(1) != b"1":
            raise SystemExit(125)
        try:
            cargo_exit = subprocess.call(sys.argv[3:], stdin=subprocess.DEVNULL)
            new_file(sys.argv[2], {"cargo_exit_code": cargo_exit})
        except (OSError, ValueError):
            raise SystemExit(125)
        raise SystemExit(cargo_exit)
    if sys.argv[1:2] == ["_windows_compile"]:
        try:
            raise SystemExit(windows_compile(sys.argv[2:]))
        except (OSError, ValueError) as exc:
            print(f"Compiler lifecycle setup failed: {exc}", file=sys.stderr)
            raise SystemExit(3)
    if sys.argv[1:2] == ["_linux_child"]:
        linux_gate(sys.argv[2], sys.argv[3:])
        raise SystemExit(0)
    if sys.argv[1:2] == ["_child"]:
        # A Windows Job owns this gate before it can create any descendants.
        if sys.stdin.buffer.read(1) != b"1":
            raise SystemExit(125)
        try:
            child_code = subprocess.call(sys.argv[3:], stdin=subprocess.DEVNULL)
        except OSError as exc:
            new_file(sys.argv[2], {"error": str(exc)})
            child_code = 125
        raise SystemExit(child_code)
    def interrupt(signum, frame):
        raise KeyboardInterrupt
    signal.signal(signal.SIGTERM, interrupt)
    if hasattr(signal, "SIGBREAK"):
        signal.signal(signal.SIGBREAK, interrupt)
    raise SystemExit(main())
