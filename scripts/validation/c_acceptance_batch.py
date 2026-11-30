"""Run the fixed C motion/voice acceptance matrix against an explicitly identified candidate."""
import argparse
from collections import Counter
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
import uuid

from c_probe_common import ProbeError, WaitEnv, check, parse_object, require_env, sha
from c_voice_probe import ASR_PROVIDER, ASR_REVISION, OMNI_MODEL


ROOT = Path(__file__).resolve().parents[2]
SCHEMA = "c6.acceptance.v1"
PYTHON_CASES = {
    "protocol.c3": ("scripts/validation", "test_c_layered_probe.py"),
    "protocol.voice_receipts": ("scripts/validation", "test_voice_model_chain_smoke.py"),
    "protocol.omni": ("scripts/omni-service", "test_*.py"),
    "protocol.v12_release": ("scripts/validation", "test_c_release_case.py"),
}
RUST_CASES = {
    "rust.voice_answer": "server::recording::tests",
    "rust.wav_contract": "audio::wav_pcm::tests",
    "rust.pcm_output": "audio::pcm_output::tests",
    "rust.gpu_queue": "gpu_resource_policy::resources::tests",
    "rust.workstation_gpu_queue": "server::local_speech_runtime::tests::workstation_model_queue_cancel_does_not_launch_or_release_other_resident",
    "rust.motion_routing": "foreground_provider::motion_routing::tests",
    "rust.motion_api": "server::companion_motion::tests",
    "rust.capabilities": "companion::capabilities::tests",
    "rust.omni": "foreground_provider::omni::tests",
    "rust.teaching_routing": "foreground_provider::teaching_routing::tests",
    "rust.audio_capabilities": "audio::capability_evidence_tests",
    "rust.speech_runtime": "server::local_speech_runtime::tests",
}
MOTION_CASES = {
    "motion.omni": "omni", "motion.cancel-recover": "omni", "motion.no-fallback": "fault",
    "motion.fallback": "fault", "motion.cancel-fallback": "fault", "motion.deepseek-direct": "deepseek",
}
VOICE_CASES = ("voice.asr.zh", "voice.asr.en", "voice.asr-cancel-recover.zh",
               "voice.tts.zh", "voice.tts.en", "voice.tts-cancel-recover.en")
CASES = (*PYTHON_CASES, *RUST_CASES, *MOTION_CASES, *VOICE_CASES,
         "playback.pcm", "playback.field", "evidence.model")
REMOTE = {"motion.fallback", "motion.cancel-fallback", "motion.deepseek-direct"}
LAYERS = {"product_http", "model_service_http", "native_pcm_receipt", "field_observed", "operator_attestation"}
UTC = timezone.utc


def utc():
    return datetime.now(UTC).isoformat()


def fixed_hex(value, length):
    return isinstance(value, str) and re.fullmatch(f"[0-9a-f]{{{length}}}", value) is not None


def file_digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            hasher.update(block)
    return hasher.hexdigest()


def candidate(root, expected):
    env = dict(os.environ, GIT_OPTIONAL_LOCKS="0")

    def git(*args):
        return subprocess.run(["git", "-c", "core.fsmonitor=false", "-C", str(root), *args], env=env,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                              timeout=10, check=True).stdout

    try:
        actual = git("rev-parse", "--verify", "HEAD").decode("ascii").strip()
        check(fixed_hex(actual, 40), "invalid_git_head")
        dirty = bool(git("status", "--porcelain=v1", "-z", "--untracked-files=all"))
    except (OSError, UnicodeError, subprocess.SubprocessError, ProbeError):
        return {"expected_commit": expected, "actual_commit": None, "dirty": None, "status": "UNAVAILABLE"}
    status = "MISMATCH" if actual != expected else ("DIRTY" if dirty else "MATCH")
    return {"expected_commit": expected, "actual_commit": actual, "dirty": dirty, "status": status}


def artifact(path, expected):
    observed = None
    if path is not None:
        try:
            observed = file_digest(path)
        except OSError:
            pass
    status = "UNAVAILABLE" if observed is None else (
        "UNPINNED" if expected is None else ("MATCH" if observed == expected else "MISMATCH"))
    return {"expected_sha256": expected, "observed_sha256": observed, "status": status}


def read_config(path):
    if path is None:
        return {}, None
    try:
        with path.open("rb") as stream:
            raw = stream.read(65537)
        check(len(raw) <= 65536, "configuration_too_large")
        config = parse_object(raw)
        check(config.get("schema") == "c6.environment.v1" and set(config) <= {
            "schema", "motion", "asr", "tts", "playback", "model_witness", "slot_window"},
            "invalid_configuration_schema")
        return config, None
    except OSError:
        return {}, "configuration_unavailable"
    except ProbeError:
        return {}, "configuration_invalid"


def executable_for_pid(pid):
    if type(pid) is not int or not 0 < pid <= 0xffffffff:
        return None
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes as w
        kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.OpenProcess.argtypes, kernel.OpenProcess.restype = [w.DWORD, w.BOOL, w.DWORD], w.HANDLE
        kernel.QueryFullProcessImageNameW.argtypes = [w.HANDLE, w.DWORD, w.LPWSTR, ctypes.POINTER(w.DWORD)]
        kernel.CloseHandle.argtypes = [w.HANDLE]
        handle = kernel.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
        if handle:
            try:
                size = w.DWORD(32768)
                buf = ctypes.create_unicode_buffer(size.value)
                if kernel.QueryFullProcessImageNameW(handle, 0, buf, ctypes.byref(size)):
                    return Path(buf.value)
            finally:
                kernel.CloseHandle(handle)
    elif sys.platform.startswith("linux"):
        return Path("/proc") / str(pid) / "exe"
    return None


def same_workstation_binary(descriptor, binary, expected_sha):
    try:
        with descriptor.open("rb") as stream:
            raw = stream.read(8193)
        if len(raw) > 8192:
            return False
        image = executable_for_pid(parse_object(raw).get("pid"))
        return image is not None and (image.samefile(binary) or file_digest(image) == expected_sha)
    except (OSError, ProbeError):
        return False


def windows_remote_supported():
    return sys.platform == "win32"


class WindowsJob:
    """Only the bootstrap and children it launches enter this private job."""
    def __init__(self):
        import ctypes
        from ctypes import wintypes as w
        kernel = self.kernel = ctypes.WinDLL("kernel32", use_last_error=True)
        kernel.CreateJobObjectW.argtypes, kernel.CreateJobObjectW.restype = [w.LPVOID, w.LPCWSTR], w.HANDLE
        kernel.AssignProcessToJobObject.argtypes = [w.HANDLE, w.HANDLE]
        kernel.TerminateJobObject.argtypes = [w.HANDLE, w.UINT]
        kernel.CloseHandle.argtypes = [w.HANDLE]
        self.handle = kernel.CreateJobObjectW(None, None)
        if not self.handle:
            raise OSError("private_job_creation_failed")

    def attach(self, process):
        # The bootstrap is blocked in stdin until assignment has succeeded.
        if not self.kernel.AssignProcessToJobObject(self.handle, int(process._handle)):
            raise OSError("private_job_assignment_failed")

    def terminate(self):
        return bool(self.kernel.TerminateJobObject(self.handle, 1))

    def close(self):
        self.kernel.CloseHandle(self.handle)


@dataclass
class Result:
    code: int | None
    output: bytes
    timed_out: bool = False
    cleanup: str = "runner_exited"
    truncated: bool = False


def command(argv, root, timeout):
    """Capture a bounded tail for parsing. Child text is never emitted into the batch report."""
    process, job = None, None
    cleanup = "runner_exited"
    timed_out = False
    with tempfile.TemporaryFile() as log:
        try:
            if os.name == "nt":
                job = WindowsJob()
                gate = ("import subprocess,sys;ok=sys.stdin.buffer.read(1)==b'1';"
                        "sys.exit(subprocess.call(sys.argv[1:],stdin=subprocess.DEVNULL) if ok else 125)")
                process = subprocess.Popen([sys.executable, "-c", gate, *argv], cwd=root, shell=False,
                                           stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT)
                job.attach(process)
                process.stdin.write(b"1")
                process.stdin.close()
            else:
                process = subprocess.Popen(argv, cwd=root, shell=False, stdin=subprocess.DEVNULL,
                                           stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            if os.name == "posix":
                # Keep the leader waitable until after killpg. Its reserved PID
                # prevents this group ID from being recycled for a different job.
                deadline = time.monotonic() + timeout
                while not os.waitid(os.P_PID, process.pid, os.WEXITED | os.WNOHANG | os.WNOWAIT):
                    remaining = deadline - time.monotonic()
                    if remaining <= 0:
                        timed_out = True
                        break
                    time.sleep(min(.025, remaining))
            else:
                try:
                    process.wait(timeout=timeout)
                except subprocess.TimeoutExpired:
                    timed_out = True
        finally:
            if process is not None:
                if job is not None:
                    killed = job.terminate()  # Also retires owned helpers left behind by a completed runner.
                    if process.poll() is None and not killed:
                        process.kill()  # This exact bootstrap, still blocked if assignment failed.
                    cleanup = "owned_job_termination_requested" if killed else "owned_job_unconfirmed"
                    if process.stdin is not None and not process.stdin.closed:
                        process.stdin.close()
                else:
                    try:
                        os.killpg(process.pid, signal.SIGKILL)
                        cleanup = "owned_group_termination_requested"
                    except ProcessLookupError:
                        pass
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    cleanup = "owned_runner_exit_unconfirmed"
            if job is not None:
                job.close()
        length = log.seek(0, os.SEEK_END)
        limit = 256 * 1024
        log.seek(max(0, length - limit))
        return Result(process.returncode, log.read(limit), timed_out, cleanup, length > limit)


def cli():
    class SafeParser(argparse.ArgumentParser):
        def error(self, _message):
            self.exit(2, "invalid_batch_arguments; use --help\n")
    parser = SafeParser(description=__doc__)
    parser.add_argument("--candidate", required=True, help="Full 40-character candidate Git commit")
    parser.add_argument("--output-dir", required=True, type=Path, help="Evidence directory outside this checkout")
    parser.add_argument("--release-binary", type=Path, help="Candidate product executable, read-only")
    parser.add_argument("--release-sha256", help="Expected release digest from F's independent candidate record")
    runner = parser.add_mutually_exclusive_group()
    runner.add_argument("--rust-binary", type=Path, help="Prebuilt Rust library test executable")
    runner.add_argument("--cargo", action="store_true", help="Run specific filters with offline, locked Cargo")
    parser.add_argument("--rust-sha256", help="Expected digest of the prebuilt Rust test executable")
    parser.add_argument("--config", type=Path, help="Local endpoint/evidence mapping, schema c6.environment.v1")
    parser.add_argument("--live", action="store_true", help="Run explicitly configured product/model endpoints")
    parser.add_argument("--allow-remote", action="store_true", help="Authorize selected synthetic DeepSeek cases")
    parser.add_argument("--slot", help="Anonymous F slot label")
    parser.add_argument("--operator", help="Anonymous operator alias")
    parser.add_argument("--only", action="append", choices=CASES, help="Select a case; may repeat")
    return parser


def scope(case):
    return case.split(".", 1)[0]


def endpoint_group(case):
    if case in MOTION_CASES:
        return "workstation." + MOTION_CASES[case]
    if case in VOICE_CASES:
        return case.split(".")[1].split("-")[0]
    return None


def test_counts(case, result):
    text = result.output.decode("utf-8", errors="replace")
    if case in RUST_CASES:
        match = re.search(r"(?m)^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
                          r"(\d+) measured; (\d+) filtered out;", text)
        check(match is not None, "rust_test_result_missing")
        status, *counts = match.groups()
        parsed = dict(zip(("passed", "failed", "ignored", "measured", "filtered"), map(int, counts)))
        passed = result.code == 0 and status == "ok" and parsed["passed"] > 0 and not parsed["failed"]
        if passed and case == "rust.omni" and os.name == "posix":
            check("::cancelled_stop_waiter_retains_cleanup_and_only_escalates_after_grace ... ok" in text,
                  "candidate_c5_owner_test_missing")
        return parsed, passed
    ran = re.search(r"(?m)^Ran (\d+) tests? in [\d.]+s\r?$", text)
    terminal = re.search(r"(?m)^(OK|FAILED)(?: \(([^)\n]*)\))?\r?$", text)
    check(ran is not None and terminal is not None, "python_test_result_missing")
    total = int(ran.group(1))
    counts = {k: int(v) for k, v in re.findall(r"(failures|errors|skipped|expected failures|unexpected successes)=(\d+)",
                                                terminal.group(2) or "")}
    failed = counts.get("failures", 0) + counts.get("errors", 0) + counts.get("unexpected successes", 0)
    skipped = counts.get("skipped", 0)
    passed = total - failed - skipped - counts.get("expected failures", 0)
    return {"ran": total, "passed": passed, "failed": failed, "skipped": skipped}, (
        result.code == 0 and terminal.group(1) == "OK" and passed > 0 and not failed)


def cfg_section(config, key):
    section = config.get(key)
    require_env(isinstance(section, dict), key + "_configuration_required")
    return section


def cfg_path(section, key, base):
    value = section.get(key)
    require_env(isinstance(value, str) and value, "configured_" + key + "_required")
    return (base / value).resolve()


def bounded_int(section, key, lower, upper):
    value = section.get(key)
    require_env(type(value) is int and lower <= value <= upper, "configured_" + key + "_required")
    return value


def slot_window(config):
    value = config.get("slot_window")
    if value is None:
        return None
    check(isinstance(value, dict), "invalid_slot_window")
    try:
        start, end = (datetime.fromisoformat(value[key].replace("Z", "+00:00")) for key in ("start_utc", "end_utc"))
        check(start.tzinfo is not None and end.tzinfo is not None and start < end, "invalid_slot_window")
        return {"start_utc": start.astimezone(UTC).isoformat(), "end_utc": end.astimezone(UTC).isoformat()}
    except (KeyError, AttributeError, ValueError, OverflowError):
        raise ProbeError("invalid_slot_window") from None


def cargo_binary(state, root, run_command):
    preparation = state["cargo_preparation"]
    if not preparation["attempted"]:
        require_env(shutil.which("cargo"), "offline_cargo_required")
        preparation.update(attempted=True, status="FAIL", reason="cargo_preparation_failed")
        started = time.monotonic()
        try:
            build = run_command(["cargo", "test", "--offline", "--locked", "-p", "ai-tutor", "--lib",
                                 "--no-run", "--message-format=json"], root, 900)
            preparation.update(exit_code=build.code, runner_cleanup=build.cleanup)
            if build.timed_out:
                preparation["reason"] = "cargo_build_timeout"
            elif build.code == 0:
                for line in build.output.splitlines():
                    try:
                        value = json.loads(line)
                    except (UnicodeError, ValueError):
                        continue
                    if (isinstance(value, dict) and value.get("reason") == "compiler-artifact"
                            and value.get("target", {}).get("name") == "ai_tutor"
                            and value.get("profile", {}).get("test") is True and value.get("executable")):
                        binary = Path(value["executable"])
                        if binary.is_file():
                            state["cargo_binary"] = binary
                            preparation.update(status="PASS", reason=None, test_binary_sha256=file_digest(binary))
                            break
            elif any(marker in build.output for marker in (b"no matching package named",
                     b"attempting to make an HTTP request, but --offline", b"Unable to find libclang",
                     b"Package alsa was not found", b"alsa.pc needs to be installed")):
                preparation.update(status="WAIT_ENV", reason="offline_build_prerequisites_missing")
        except OSError:
            preparation.update(status="WAIT_ENV", reason="cargo_or_build_artifact_unavailable")
        finally:
            preparation["elapsed_ms"] = round(1000 * (time.monotonic() - started), 3)
    if preparation["status"] != "PASS":
        error = WaitEnv if preparation["status"] == "WAIT_ENV" else ProbeError
        raise error(preparation["reason"])
    return str(state["cargo_binary"])


def run_case(case, args, root, state, row, run_command=command):
    group, config = scope(case), state["config"]
    endpoint = endpoint_group(case)
    if endpoint in state["unavailable_endpoints"]:
        reason, earlier = state["unavailable_endpoints"][endpoint]
        row["blocked_by_case_run_id"] = earlier
        raise WaitEnv(reason)
    base = args.config.resolve().parent if args.config else root
    common = [sys.executable, str(root / "scripts/validation/c_layered_probe.py")]
    if case in PYTHON_CASES:
        row["artifact_binding"] = "tests_in_observed_working_tree"
        if case == "protocol.omni":
            require_env(all(importlib.util.find_spec(m) for m in ("fastapi", "uvicorn", "numpy", "soundfile", "librosa", "PIL")),
                        "omni_test_python_dependencies_required")
        directory, pattern = PYTHON_CASES[case]
        argv = [sys.executable, "-m", "unittest", "discover", "-s", directory, "-p", pattern, "-v"]
        timeout = 120
    elif case in RUST_CASES:
        target = RUST_CASES[case]
        if args.rust_binary:
            row["artifact_binding"] = "operator_pinned_library_test_executable"
            check(state["rust"]["status"] != "MISMATCH", "rust_test_binary_digest_mismatch")
            require_env(state["rust"]["status"] == "MATCH", "verified_rust_test_binary_required")
            argv = [str(args.rust_binary.resolve()), target, "--test-threads=1"]
        else:
            row["artifact_binding"] = "offline_cargo_compilation_of_observed_tree"
            require_env(args.cargo, "configured_rust_runner_required")
            argv = [cargo_binary(state, root, run_command), target, "--test-threads=1"]
        timeout = 120
    else:
        if group in ("motion", "voice"):
            require_env(args.live, "explicit_live_run_required")
            require_env(state["code"]["status"] == "MATCH", "clean_matching_candidate_required_for_live_call")
            require_env(state["release"]["status"] == "MATCH", "pinned_release_binary_required_for_live_call")
            require_env(args.slot and args.operator, "exclusive_slot_and_operator_required")
            if state["window"]:
                require_env(state["window"]["start_utc"] <= utc() <= state["window"]["end_utc"],
                            "outside_configured_slot_window")
        require_env(state["config_error"] is None, state["config_error"] or "configuration_required")
        if group == "motion":
            require_env(case not in REMOTE or args.allow_remote, "explicit_remote_authorization_required")
            require_env(case not in REMOTE or windows_remote_supported(), "windows_dpapi_runtime_required")
            profile = cfg_section(cfg_section(config, "motion"), MOTION_CASES[case])
            descriptor = cfg_path(profile, "descriptor", base)
            require_env(profile.get("learner_id") and isinstance(profile["learner_id"], str),
                        "synthetic_simulator_learner_required")
            require_env(same_workstation_binary(descriptor, args.release_binary, state["release"]["observed_sha256"]),
                        "workstation_pid_and_release_binary_not_bound")
            row["artifact_binding"] = "descriptor_pid_executable_matches_release_digest"
            argv = [*common, "motion", "--case", case.split(".")[1], "--server-descriptor", str(descriptor),
                    "--learner-id", profile["learner_id"]]
            if MOTION_CASES[case] == "fault":
                require_env(profile.get("local_fault") in ("injected", "natural"), "local_fault_origin_required")
                argv.extend(["--local-fault", profile["local_fault"]])
            if case in REMOTE:
                argv.append("--remote-authorized")
            timeout = 215 if "cancel-" in case else 112
        elif group == "voice":
            _, operation, language = case.split(".")
            family = operation.split("-")[0]
            service = cfg_section(config, family)
            port = bounded_int(service, "port", 1, 65535)
            argv = [*common, "voice", "--case", operation, "--lang", language, "--" + family + "-port", str(port)]
            if family == "asr":
                require_env(os.environ.get("AI_TUTOR_C3_ASR_TOKEN"), "asr_private_credential_required")
                require_env(fixed_hex(service.get("instance"), 32), "asr_instance_required")
                first = bounded_int(service, "first_generation", 0, 2**64 - 4)
                offset = ("voice.asr.zh", "voice.asr.en", "voice.asr-cancel-recover.zh").index(case)
                argv.extend(["--asr-instance", service["instance"], "--generation", str(first + offset)])
            else:
                require_env(os.environ.get("AI_TUTOR_C3_TTS_TOKEN"), "tts_private_credential_required")
            row["artifact_binding"] = "model_service_endpoint_supplied_by_slot_owner"
            timeout = 280 if "cancel-" in operation else 140
        elif group == "playback":
            section = cfg_section(config, "playback")
            seq = bounded_int(section, "sequence", 1, 2**63 - 1)
            argv = [*common, "playback", "--playback-report", str(cfg_path(section, "report", base)), "--sequence", str(seq)]
            if case == "playback.field":
                require_env(args.operator and section.get("heard") in ("whole_phrase", "part_of_phrase",
                            "unintelligible", "no_sound") and isinstance(section.get("observed_utc"), str),
                            "actual_operator_listening_observation_required")
                argv.extend(["--heard", section["heard"], "--observer-code", args.operator,
                             "--observed-utc", section["observed_utc"]])
            row["artifact_binding"] = "imported_native_bridge_receipt"
            timeout = 15
        else:
            section = cfg_section(config, "model_witness")
            argv = [*common, "correlate", "--wire-report", str(cfg_path(section, "wire", base)), "--witness",
                    str(cfg_path(section, "witness", base)), "--source-receipt", str(cfg_path(section, "source", base))]
            row["artifact_binding"] = "operator_attestation_only"
            timeout = 15
    row.update(timeout_seconds=timeout)
    result = run_command(argv, root, timeout)
    row.update(executed=True, exit_code=result.code, runner_cleanup=result.cleanup,
               source_output_sha256=sha(result.output) if not result.truncated else None)
    if result.timed_out:
        raise ProbeError("owned_runner_timeout")
    check(result.cleanup not in ("owned_job_unconfirmed", "owned_runner_exit_unconfirmed"), "owned_runner_cleanup_unconfirmed")
    if group in ("protocol", "rust"):
        row["counts"], passed = test_counts(case, result)
        check(passed, "testing_assertions_failed_or_no_tests_ran")
        return "PASS"
    check(not result.truncated, "source_report_output_too_large")
    record = parse_object(result.output)
    status = record.get("status")
    check(record.get("schema") == "c3.probe.v1" and record.get("layer") in LAYERS
          and status in ("PASS", "WAIT_ENV", "FAIL", "RECORDED")
          and result.code == {"PASS": 0, "RECORDED": 0, "WAIT_ENV": 2, "FAIL": 1}[status],
          "invalid_probe_exit_or_schema")
    check(status not in ("RECORDED", "PASS") or (case == "playback.field") == (status == "RECORDED"),
          "human_and_machine_result_type_mismatch")
    row["source"] = source_summary(case, record, sha(result.output), state)
    if status == "PASS" and group in ("motion", "voice") and case != "motion.no-fallback":
        wire = correlation_wire(record, row["source"])
        filename = row["case_run_id"] + ".wire.json"
        path = state["directory"] / filename
        try:
            write_json(path, wire)
            row["source"]["wire_projection"] = {"file": filename, "sha256": file_digest(path)}
        except OSError:
            raise ProbeError("wire_projection_storage_failed") from None
    if record.get("reason"):
        # C3 emits fixed codes internally. Never pass opaque tool text through.
        row["source"]["reason_sha256"] = sha(str(record["reason"]).encode())
        public_codes = {"loopback_service_not_listening", "local_authentication_or_origin_rejected",
                        "service_not_ready", "isolated_workstation_provider_selection_mismatch",
                        "motion_provider_unavailable", "isolated_asr_not_warm", "isolated_asr_already_busy",
                        "isolated_omni_already_busy", "omni_runtime_event_observation_unavailable",
                        "local_evidence_file_unavailable", "http_transport_interrupted",
                        "motion_cancel_did_not_fence_old_request", "asr_fixture_transcript_or_language_mismatch",
                        "named_wave_requested_duration_mismatch"}
        reason = record["reason"]
        row["reason"] = reason if isinstance(reason, str) and reason in public_codes else "source_" + status.lower()
        if status == "WAIT_ENV" and endpoint and row["reason"] in {
            "loopback_service_not_listening", "local_authentication_or_origin_rejected", "service_not_ready",
            "isolated_workstation_provider_selection_mismatch", "isolated_asr_not_warm", "isolated_asr_already_busy"}:
            state["unavailable_endpoints"][endpoint] = (row["reason"], row["case_run_id"])
    return status


def correlation_wire(record, source):
    """Allow a later C3 witness to join this exact sample without repeating the model call."""
    area, case, observed = record["area"], record["case"], record["observed"]
    fixture = dict(source["input_digests"])
    model = {"status": "WAIT_ENV", "provider": record.get("model_evidence", {}).get("provider")}
    fields = {}
    if area == "motion":
        fixture["fixture"] = "named_wave_stay_v1"
        rid = observed["result"].get("request_id")
        check(record["input"].get("fixture") == fixture["fixture"] and model["provider"] in ("qwen_omni", "deepseek_flash") and isinstance(rid, str)
              and re.fullmatch(r"c3-[0-9a-f]{32}", rid) and "sha256" in fixture,
              "missing_motion_wire_correlation")
        fields["result"] = {"request_id": rid}
    else:
        fixture["language"] = record["input"]["language"]
        fixture["fixture"] = fixture["language"] + "_short"
        check(record["input"].get("fixture") == fixture["fixture"] and "text_sha256" in fixture, "missing_voice_fixture_digest")
        if case.startswith("asr"):
            rid = observed["final"].get("request_id")
            check(model["provider"] == ASR_PROVIDER and record["model_evidence"].get("model_version") == ASR_REVISION
                  and "wav_sha256" in fixture and isinstance(rid, str) and str(uuid.UUID(rid)) == rid
                  and fixed_hex(observed.get("asr_instance"), 32), "missing_asr_wire_correlation")
            model["model_version"] = ASR_REVISION
            fields.update(final={"request_id": rid}, asr_instance=observed["asr_instance"])
        else:
            check(model["provider"] == OMNI_MODEL and fixed_hex(source.get("returned_wav_sha256"), 64),
                  "missing_tts_wire_correlation")
            fields["waveform"] = {"sha256": source["returned_wav_sha256"]}
            if case == "tts-cancel-recover":
                instance = observed.get("exclusive_slot_events", {}).get("instance_id")
                check(fixed_hex(instance, 32), "missing_tts_slot_instance")
                fields["exclusive_slot_events"] = {"instance_id": instance}
    return {"schema": "c3.probe.v1", "projection": "c6.correlation-wire.v1", "run_id": source["run_id"],
            "source_report_sha256": source["report_sha256"], "area": area, "case": case,
            "layer": source["layer"], "status": "PASS", "input": fixture, "observed": fields, "model_evidence": model}


def source_summary(case, record, digest, state):
    group = scope(case)
    area, layer = {
        "motion": ("motion", "product_http"), "voice": ("voice", "model_service_http"),
        "playback": ("playback", "field_observed" if case == "playback.field" else "native_pcm_receipt"),
        "evidence": ("correlate", "operator_attestation"),
    }[group]
    check(record.get("area") == area and record.get("layer") == layer, "source_probe_layer_mismatch")
    if group in ("motion", "voice"):
        check(record.get("case") == case.split(".")[1], "source_probe_scenario_mismatch")
    run_id = record.get("run_id")
    check(isinstance(run_id, str) and str(uuid.UUID(run_id)) == run_id, "source_run_id_invalid")
    input_data, observed = record.get("input", {}), record.get("observed", {})
    summary = {"schema": "c3.probe.v1", "run_id": run_id, "layer": layer, "report_sha256": digest,
               "input_digests": {k: v for k, v in input_data.items()
                                 if k in ("sha256", "wav_sha256", "pcm_sha256", "text_sha256", "bridge_report_sha256")
                                 and fixed_hex(v, 64)}}
    if group == "voice":
        check(input_data.get("language") == case.split(".")[2], "source_probe_language_mismatch")
    if group == "motion" and record["status"] == "PASS":
        candidate_plan = observed.get("result") or {}
        if candidate_plan.get("provider") in ("qwen_omni", "deepseek_flash"):
            summary["provider"] = candidate_plan["provider"]
        if candidate_plan.get("execution_status") == "planned_only" and candidate_plan.get("executed") is False:
            summary["plan_delivery"] = "planned_only"
        for key, prefix in (("context_snapshot_id", "ctx_"), ("world_revision", "world_")):
            value = candidate_plan.get(key)
            if isinstance(value, str) and re.fullmatch(prefix + "[a-f0-9]{64}", value):
                summary[key] = value
        if candidate_plan.get("fallback_reason") in ("motion_provider_unavailable", "motion_provider_failed", "motion_invalid_output"):
            summary["fallback_reason"] = candidate_plan["fallback_reason"]
        summary["upstream_counts_observed_by_http"] = False
    if group == "voice":
        final, output = observed.get("final", {}), observed.get("waveform", {})
        if fixed_hex(final.get("normalized_text_sha256"), 64):
            summary.update(final_sha256=final["normalized_text_sha256"],
                           final_matches_reference=final.get("matches_fixture_normalized") is True)
        if fixed_hex(output.get("sha256"), 64):
            summary.update(returned_wav_sha256=output["sha256"], format="audio/wav")
        if type(output.get("frames_received_by_probe")) is int:
            summary["received_frames"] = output["frames_received_by_probe"]
    if group == "playback" and record["status"] in ("PASS", "RECORDED"):
        summary["native_pcm_observed"] = observed.get("native_engine") == "qwen_pcm"
        heard = record.get("field_observation", {}).get("operator_observed")
        if heard in ("whole_phrase", "part_of_phrase", "unintelligible", "no_sound"):
            summary["operator_heard"] = heard
    if group == "evidence" and record["status"] == "PASS":
        check(observed.get("candidate_commit") == state["code"]["expected_commit"]
              and fixed_hex(observed.get("candidate_binary_sha256"), 64), "attestation_commit_mismatch")
        require_env(state["release"]["status"] == "MATCH", "pinned_release_required_to_join_attestation")
        check(observed["candidate_binary_sha256"] == state["release"]["observed_sha256"],
              "attestation_release_digest_mismatch")
        check(record.get("model_evidence", {}).get("status") == "OPERATOR_ATTESTED_ONLY",
              "source_attestation_status_mismatch")
        summary.update(attestation="OPERATOR_ATTESTED_ONLY", wire_sha256=observed["wire_sha256"])
        check(fixed_hex(summary["wire_sha256"], 64), "attestation_wire_digest_invalid")
    return summary


def write_json(path, value, *, update=False):
    data = json.dumps(value, ensure_ascii=True, indent=2, allow_nan=False) + "\n"
    if update:
        staged = path.with_suffix(".next")
        staged.write_text(data, encoding="utf-8")
        os.replace(staged, path)
    else:
        with path.open("x", encoding="utf-8") as stream:
            stream.write(data)


def check_inputs(args, root):
    check(fixed_hex(args.candidate, 40), "candidate_must_be_full_lowercase_git_sha")
    check(args.output_dir.resolve() != root and root not in args.output_dir.resolve().parents,
          "evidence_directory_must_be_outside_checkout")
    for digest in (args.release_sha256, args.rust_sha256):
        check(digest is None or fixed_hex(digest, 64), "expected_binary_digest_must_be_64_hex")
    for label in (args.slot, args.operator):
        check(label is None or re.fullmatch("[A-Za-z0-9_.-]{1,64}", label), "invalid_anonymous_slot_or_operator")


def run_batch(args, root=ROOT, *, run_command=command):
    root = root.resolve()
    check_inputs(args, root)
    code = candidate(root, args.candidate)
    release = artifact(args.release_binary, args.release_sha256)
    rust = artifact(args.rust_binary, args.rust_sha256)
    config, config_error = read_config(args.config)
    try:
        window = slot_window(config)
    except ProbeError:
        window, config_error = None, "invalid_slot_window"
    preparation = {"attempted": False, "status": "NOT_RUN"}
    state = {"code": code, "release": release, "rust": rust, "config": config, "cargo_preparation": preparation,
             "unavailable_endpoints": {},
             "config_error": config_error, "window": window}
    batch_id = str(uuid.uuid4())
    directory = args.output_dir.resolve() / batch_id
    directory.mkdir(parents=True, exist_ok=False)
    state["directory"] = directory
    selected = set(args.only or CASES)
    rows = [{"case": case, "case_run_id": str(uuid.uuid4()), "status": "NOT_RUN",
             "reason": "pending" if case in selected else "outside_selected_cases",
             "executed": False, "elapsed_ms": None} for case in CASES]
    report = {"schema": SCHEMA, "batch_run_id": batch_id, "started_utc": utc(), "finished_utc": None,
              "os": platform.system(), "architecture": platform.machine(), "python_version": platform.python_version(),
              "candidate_before": code, "release_before": release, "rust_test_binary": rust, "cargo_preparation": preparation,
              "release_to_commit_provenance": "operator_supplied_pair_without_build_signature",
              "slot_label_sha256": sha(args.slot.encode()) if args.slot else None,
              "operator_alias_sha256": sha(args.operator.encode()) if args.operator else None,
              "slot_window": window, "live_authorized": args.live, "remote_authorized": args.allow_remote,
              "status": "IN_PROGRESS", "cases": rows}
    summary_path = directory / "summary.json"
    write_json(summary_path, report)
    for row in rows:
        case = row["case"]
        if case not in selected:
            continue
        started = time.monotonic()
        row.update(reason=None, started_utc=utc())
        interrupted = False
        try:
            row["status"] = run_case(case, args, root, state, row, run_command)
        except WaitEnv as error:
            row.update(status="WAIT_ENV", reason=str(error))
        except ProbeError as error:
            row.update(status="FAIL", reason=str(error))
        except (OSError, subprocess.SubprocessError):
            row.update(status="WAIT_ENV", reason="local_runner_or_source_unavailable")
        except (KeyError, TypeError, ValueError, AttributeError, OverflowError):
            row.update(status="FAIL", reason="invalid_source_or_configuration_shape")
        except KeyboardInterrupt:
            row.update(status="FAIL", reason="operator_interrupted")
            interrupted = True
        row["elapsed_ms"] = round((time.monotonic() - started) * 1000, 3)
        write_json(directory / (row["case_run_id"] + ".json"), {"batch_run_id": batch_id, **row})
        write_json(summary_path, report, update=True)
        if interrupted:
            for remaining in rows:
                if remaining["reason"] == "pending":
                    remaining["reason"] = "operator_interrupted_batch"
            break
    after = candidate(root, args.candidate)
    release_after = artifact(args.release_binary, args.release_sha256)
    rust_after = artifact(args.rust_binary, args.rust_sha256)
    fixed = code["status"] == after["status"] == release["status"] == release_after["status"] == "MATCH"
    report.update(candidate_after=after, release_after=release_after, rust_test_binary_after=rust_after, finished_utc=utc(),
                  fixed_candidate_materials="MATCHED" if fixed else "UNVERIFIED",
                  counts=dict(Counter(r["status"] for r in rows)))
    mismatched = "MISMATCH" in (code["status"], after["status"], release["status"], release_after["status"],
                                  rust["status"], rust_after["status"])
    if mismatched or report["counts"].get("FAIL", 0):
        report["status"], exit_code = "FAIL", 1
    elif not fixed or report["counts"].get("WAIT_ENV", 0):
        report["status"], exit_code = "PARTIAL_WAIT_ENV", 2
    else:
        report["status"], exit_code = "SELECTED_CASES_COMPLETE", 0
    write_json(summary_path, report, update=True)
    return report, exit_code


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["release"]:
        import c_release_case
        return c_release_case.main(argv[1:])
    if argv == ["manifest-patch"]:
        import c_release_case
        print(c_release_case.manifest_patch(ROOT), end="")
        return 0
    args = cli().parse_args(argv)
    try:
        report, code = run_batch(args)
    except ProbeError as error:
        print(json.dumps({"status": "FAIL", "reason": str(error)}))
        return 1
    except OSError:
        print(json.dumps({"status": "FAIL", "reason": "evidence_storage_unavailable"}))
        return 1
    print(json.dumps({k: report[k] for k in ("batch_run_id", "status", "fixed_candidate_materials", "counts")}))
    return code


if __name__ == "__main__":
    raise SystemExit(main())
