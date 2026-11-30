#!/usr/bin/env python3
"""Run named Pro A v1.2 candidate checks; exit 0 PASS, 1 FAIL, 2 NOT_RUN/incomplete."""
import argparse
import datetime as dt
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(ROOT / "scripts" / "validation"))
from release_contract_checks import libtest_rows
from release_rust_checks import environment_reason

MANIFEST = HERE / "A_V12_ACCEPTANCE_CASES.json"
NODE = "docs/workstreams/A_v12_contract_check.mjs"
FIXTURE = HERE / "A_V12_FIXTURES" / "c1_v12_golden.json"
SEQUENCE = HERE / "A_V12_FIXTURES" / "sequence_proposal_v1.json"
UTC = dt.timezone.utc


def git(*args):
    return subprocess.check_output(["git", *args], cwd=ROOT, stderr=subprocess.DEVNULL)


def source():
    head = git("rev-parse", "--verify", "HEAD").decode().strip()
    diff = git("diff", "HEAD", "--no-ext-diff", "--no-textconv", "--binary", "--")
    untracked = git("ls-files", "--others", "--exclude-standard", "-z").split(b"\0")
    digest = hashlib.sha256(head.encode() + b"\0" + diff)
    unavailable = []
    for name in filter(None, untracked):
        path = ROOT / os.fsdecode(name)
        digest.update(b"\0" + name + b"\0")
        try:
            mode = path.lstat().st_mode
            digest.update(mode.to_bytes(4, "big"))
            contents = hashlib.sha256()
            if stat.S_ISLNK(mode):
                contents.update(os.fsencode(os.readlink(path)))
            elif stat.S_ISREG(mode):
                with path.open("rb") as stream:
                    for chunk in iter(lambda: stream.read(1024 * 1024), b""):
                        contents.update(chunk)
            else:
                # A nested checkout or special file has no ordinary Git file payload.
                unavailable.append(os.fsdecode(name))
                continue
            digest.update(contents.digest())
        except OSError:
            unavailable.append(os.fsdecode(name))
    return {"commit":head, "dirty":bool(diff or any(untracked)), "worktree_sha256":digest.hexdigest(),
            "unfingerprinted":unavailable}


def command(case):
    if case["kind"] == "external":
        return None
    if case["kind"] == "node":
        return ["node", NODE]
    args = ["cargo", "test", "--locked", "-p", "ai-tutor", "--lib", case["test"], "--", "--exact"]
    if case.get("ignored"):
        args.append("--ignored")
    # The threaded pretty reporter emits an entire named row after child exit.
    return args + ["--format", "pretty", "--test-threads=2", "--show-output"]


def run(argv, timeout):
    try:
        process = subprocess.run(argv, cwd=ROOT, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                                 timeout=timeout, check=False, env=dict(os.environ, CARGO_TERM_COLOR="never"))
        return process.returncode, process.stdout
    except subprocess.TimeoutExpired as error:
        return 124, (error.stdout or b"") + f"\nTimed out after {timeout}s\n".encode()


def environment(cases):
    facts = {"system":platform.system(), "machine":platform.machine(), "python":platform.python_version()}
    programs = set()
    if any(case["kind"] == "rust" for case in cases):
        programs.update(["rustc", "cargo"])
    if any(case["kind"] == "node" or "node" in case.get("needs", []) for case in cases):
        programs.add("node")
    for name in sorted(programs):
        binary = shutil.which(name)
        if binary:
            code, raw = run([binary, "--version"], 10)
            facts[name] = {"path":binary, "exit":code, "version":raw.decode("utf-8", "replace").strip()[:256]}
        else:
            facts[name] = None
    if any("webgl" in case.get("needs", []) for case in cases):
        facts["chromium_override"] = os.environ.get("B_RENDERER_CHROMIUM_EXECUTABLE") or os.environ.get("CHROME_BIN")
    return facts


def missing(reason, **more):
    return {"result": "NOT_RUN", "reason": reason, **more}


def check_case(case, timeout):
    cmd = command(case)
    if not cmd:
        return missing(case["boundary"], rerun=case["rerun"]), b""
    for tool in {cmd[0], *(item for item in case.get("needs", []) if item == "node")}:
        if shutil.which(tool) is None:
            return missing(f"{tool} unavailable on PATH"), b""
    preflight = {}
    if "webgl" in case.get("needs", []):
        code, probe = run(["node", NODE, "--probe-webgl"], 30)
        if code == 2:
            return missing("Chromium, Playwright or WebGL2 unavailable", preflight_exit=code), probe
        if code:
            return {"result":"FAIL", "reason":"Browser preflight failed", "preflight_exit":code}, probe
        try:
            preflight = json.loads(probe)
            if not isinstance(preflight, dict) or not all(isinstance(preflight.get(key), str)
                                                         and preflight[key].strip() for key in ("browser", "renderer")):
                raise ValueError("missing Chromium version or WebGL renderer")
        except (ValueError, UnicodeError) as error:
            return {"result":"FAIL", "reason":f"Invalid browser preflight report: {error}", "preflight_exit":code}, probe
    code, output = run(cmd, timeout)
    text = output.decode("utf-8", "replace")
    result = {"command":cmd, "child_exit":code, **({"webgl":preflight} if preflight else {})}
    if case["kind"] == "rust" and code and not re.search(r"(?m)^running [0-9]+ tests?$", text):
        reason = environment_reason(text)
        if "alsa.pc" in text and "not found" in text:
            reason = "ALSA development files unavailable"
        if "rustup could not choose a version of cargo" in text:
            reason = "Cargo shim has no available toolchain"
        if reason:
            return missing(reason, **result), output
    if code:
        return {**result, "result":"FAIL", "reason":"Child returned a failure"}, output
    try:
        if case["kind"] == "rust":
            named, failures = libtest_rows([case["test"]], text, code)
            if failures:
                raise ValueError("Failed named tests: " + repr(failures))
            result["verified_names"] = list(named)
        else:
            report = json.loads(text)
            f = json.loads(FIXTURE.read_bytes())
            groups = [("identity", f["identity_cases"]), ("binding", f["binding_cases"]),
                      ("number", f["numbers"]), ("nonfinite", f["nonfinite_cases"]), ("plan", f["plan_cases"]),
                      ("sequence-nodes", json.loads(SEQUENCE.read_bytes())["cases"]),
                      ("pose", f["pose_cases"]), ("age", f["age_cases"]), ("property", [f["ulp_neighborhood"]])]
            expected = [f"{section}/{row['id']}" for section, rows in groups for row in rows]
            if (not all(rows for _, rows in groups) or len(set(expected)) != len(expected)
                    or report["passed"] != expected or report["fixture_version"] != f["fixture_version"]
                    or report["fixture_sha256"] != hashlib.sha256(FIXTURE.read_bytes()).hexdigest()
                    or report["sequence_sha256"] != hashlib.sha256(SEQUENCE.read_bytes()).hexdigest()):
                raise ValueError("Node fixture coverage or fingerprint disagrees with this checkout")
            result["verified_names"] = report["passed"]
    except (ValueError, KeyError, TypeError) as error:
        return {**result, "result":"FAIL", "reason":str(error)}, output
    return {**result, "result":"PASS"}, output


def main():
    manifest = json.loads(MANIFEST.read_bytes())
    cases = manifest["cases"]
    ids = [case["id"] for case in cases]
    if not ids or len(set(ids)) != len(ids):
        raise ValueError("Acceptance manifest requires unique nonempty IDs")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--list", action="store_true", help="list known cases without running them")
    selection = parser.add_mutually_exclusive_group()
    selection.add_argument("--case", action="append", choices=ids, help="run only selected case; repeatable")
    selection.add_argument("--software", action="store_true", help="include all executable cases, including real Chromium")
    parser.add_argument("--expected-commit", help="require a clean checkout at this full SHA")
    parser.add_argument("--timeout", type=int, default=1800, help="per-command timeout in seconds")
    parser.add_argument("--output", type=Path, help="save JSON and sibling per-case logs")
    args = parser.parse_args()
    if args.timeout <= 0 or (args.expected_commit and not re.fullmatch(r"[a-fA-F0-9]{40}", args.expected_commit)):
        parser.error("A timeout must be positive and a candidate SHA must have 40 hexadecimal digits")
    if args.output and args.output.resolve().is_relative_to(ROOT):
        parser.error("Choose an evidence output outside this checkout")
    if args.list:
        for case in cases:
            print(case["id"], json.dumps(command(case) or case["rerun"], ensure_ascii=False))
        return 0
    chosen = [case for case in cases if (not args.case or case["id"] in args.case)
              and (not args.software or case["kind"] != "external")]
    if not chosen:
        parser.error("No acceptance cases selected")
    facts = environment(chosen)
    start = source()
    started_at = dt.datetime.now(UTC)
    unavailable = None
    if start["unfingerprinted"]:
        unavailable = "Source fingerprint incomplete"
    elif args.expected_commit and (start["dirty"] or start["commit"] != args.expected_commit.lower()):
        unavailable = "Requested clean candidate unavailable"
    records, logs = [], {}
    for case in chosen:
        when = time.monotonic()
        outcome, raw = (missing(unavailable), b"") if unavailable else check_case(case, args.timeout)
        name = case["id"]
        records.append({"id":name, "boundary":case["boundary"], **outcome,
                        "seconds":round(time.monotonic()-when, 3), "output_sha256":hashlib.sha256(raw).hexdigest()})
        logs[name] = raw
    finish = source()
    failures = any(row["result"] == "FAIL" for row in records)
    stable = start == finish and not finish["unfingerprinted"]
    incomplete = not stable or any(row["result"] == "NOT_RUN" for row in records)
    status = "FAIL" if failures else "INCOMPLETE" if incomplete else "PASS"
    report = {"schema_version":"pro_a_v12_acceptance_result_v1", "result":status, "candidate":start,
              "source_after":finish, "candidate_stable":stable, "expected_commit":args.expected_commit,
              "provenance":"Candidate checkout and named test output. Release binaries and distribution assets require separate digests.",
              "environment":facts, "started_at":started_at.isoformat(), "finished_at":dt.datetime.now(UTC).isoformat(),
              "fixture_sha256":hashlib.sha256(FIXTURE.read_bytes()).hexdigest(),
              "sequence_sha256":hashlib.sha256(SEQUENCE.read_bytes()).hexdigest(),
              "manifest_sha256":hashlib.sha256(MANIFEST.read_bytes()).hexdigest(), "cases":records}
    if args.output:
        output = args.output.resolve()
        output.parent.mkdir(parents=True, exist_ok=True)
        log_dir = output.parent / (output.stem + "-logs-" + started_at.strftime("%Y%m%dT%H%M%S%fZ"))
        log_dir.mkdir()
        for row in records:
            log = log_dir / (row["id"] + ".log")
            log.write_bytes(logs[row["id"]])
            row["log"] = str(log.relative_to(output.parent))
        # Replacing a directory entry keeps a pre-existing hard link from overwriting a source inode.
        staged = tempfile.NamedTemporaryFile(dir=output.parent, delete=False, mode="w", encoding="utf-8")
        staged_path = Path(staged.name)
        try:
            with staged:
                staged.write(json.dumps(report, ensure_ascii=False, indent=2) + "\n")
            staged_path.replace(output)
        finally:
            staged_path.unlink(missing_ok=True)
        print(json.dumps({"result":status, "candidate":start["commit"], "output":str(output),
                          "cases":{row["id"]:row["result"] for row in records}}))
    else:
        for row in records:
            if row["result"] == "FAIL":
                row["output_tail"] = logs[row["id"]].decode("utf-8", "replace")[-4500:]
        print(json.dumps(report, ensure_ascii=False, indent=2))
    return 1 if failures else 2 if incomplete else 0


if __name__ == "__main__":
    sys.exit(main())
