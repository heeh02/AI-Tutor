#!/usr/bin/env python3
"""Fault-inject the A acceptance report, using synthetic tool output and temporary files."""
import argparse
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch


DEFAULT_RUNNER = Path(__file__).resolve().parent.parent / "A_v12_acceptance.py"


def require(condition, explanation):
    if not condition:
        raise AssertionError(explanation)


def load_runner(path):
    spec = importlib.util.spec_from_file_location("a12_acceptance_runner", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def verify(api, runner, temp):
    cases = {case["id"]: case for case in json.loads(api.MANIFEST.read_bytes())["cases"]}
    passed, unavailable = [], {}

    def check_raw(case_id, code, raw):
        with patch.object(api, "run", return_value=(code, raw)), patch.object(api.shutil, "which", return_value="test-program"):
            record, evidence = api.check_case(cases[case_id], 2)
        require(evidence == raw, "Original tool bytes changed")
        return record

    bad_preflights = {
        "bad-utf8": b"\xff",
        "non-json": b"warning before json\n{}",
        "missing-version": b'{"renderer":"ANGLE"}',
        "null-renderer": b'{"browser":"158","renderer":null}',
        "wrong-type": b"[]",
    }
    for name, raw in bad_preflights.items():
        failure = check_raw("A12-WEBGL", 0, raw)
        require(failure["result"] == "FAIL" and failure["preflight_exit"] == 0, name)
        passed.append("invalid-preflight-" + name)
    require(check_raw("A12-WEBGL", 2, b"driver unavailable")["result"] == "NOT_RUN", "missing WebGL")
    passed.append("missing-webgl-not-run")

    exact = cases["A12-CAS"]["test"]
    rejected = [
        ("zero-filter-rejected", 0, "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored\n"),
        ("ignored-filter-rejected", 0, f"test {exact} ... ignored\n"),
        ("child-failure-retained", 101, f"running 1 test\ntest {exact} ... FAILED\n"),
    ]
    for name, code, stdout in rejected:
        result = check_raw("A12-CAS", code, stdout.encode())
        require(result["result"] == "FAIL" and result["child_exit"] == code, name)
        passed.append(name)

    checkout = temp / "synthetic-checkout"
    checkout.mkdir()
    sample = checkout / "probe"
    sample.write_bytes(b"payload")

    def fake_git(*args):
        return {"rev-parse": b"1" * 40, "diff": b"", "ls-files": b"probe\0"}[args[0]]

    with patch.object(api, "ROOT", checkout), patch.object(api, "git", side_effect=fake_git):
        # Windows exposes its read-only bit; POSIX also exposes the executable mode.
        mode_a, mode_b = (0o444, 0o644) if os.name == "nt" else (0o644, 0o755)
        sample.chmod(mode_a)
        plain = api.source()["worktree_sha256"]
        sample.chmod(mode_b)
        changed = api.source()["worktree_sha256"]
        require(plain != changed, "Untracked permissions absent from fingerprint")
        passed.append("untracked-mode-bound")
        sample.unlink()
        try:
            sample.symlink_to("payload")
        except (OSError, NotImplementedError) as error:
            unavailable["untracked-link-type-and-target-bound"] = str(error)
        else:
            symbolic = api.source()["worktree_sha256"]
            require(symbolic not in (plain, changed), "Link target bytes collided with regular file bytes")
            passed.append("untracked-link-type-and-target-bound")
            sample.unlink()
        sample.mkdir()
        require(api.source()["unfingerprinted"] == ["probe"], "Unfingerprinted directory treated as complete")
        passed.append("nested-checkout-incomplete")

    victim = checkout / "source.rs"
    original = b"preserve exact source bytes\n"
    victim.write_bytes(original)
    output = temp / "evidence.json"
    try:
        os.link(victim, output)
    except (OSError, NotImplementedError) as error:
        unavailable["outside-output-hard-link-preserves-source"] = str(error)
    aliases = {"direct": victim}
    link = temp / "external-link"
    try:
        link.symlink_to(victim)
    except (OSError, NotImplementedError) as error:
        unavailable["checkout-output-blocked-symlink"] = str(error)
    else:
        aliases["symlink"] = link

    source = {"commit":"1"*40, "dirty":False, "worktree_sha256":"2"*64, "unfingerprinted":[]}
    raw = b"malformed Chrome JSON\n"

    def invoke(target):
        with patch.object(sys, "argv", [str(runner), "--case", "A12-WEBGL", "--output", str(target)]):
            return api.main()

    with contextlib.ExitStack() as stack:
        stack.enter_context(patch.object(api, "ROOT", checkout))
        stack.enter_context(patch.object(api, "environment", return_value={}))
        stack.enter_context(patch.object(api, "source", return_value=source))
        stack.enter_context(patch.object(api.shutil, "which", return_value="test-program"))
        stack.enter_context(patch.object(api, "run", return_value=(0, raw)))
        for name, target in aliases.items():
            with contextlib.redirect_stderr(io.StringIO()):
                try:
                    invoke(target)
                except SystemExit as error:
                    require(error.code == 2, "Invalid output must fail argument parsing")
                else:
                    raise AssertionError("Source path accepted as evidence output")
            require(victim.read_bytes() == original, "Input overwritten")
            passed.append("checkout-output-blocked-" + name)
        with contextlib.redirect_stdout(io.StringIO()):
            require(invoke(output) == 1, "Malformed preflight exit lost")
        result = json.loads(output.read_bytes())
        case = result["cases"][0]
        require(result["result"] == case["result"] == "FAIL" and result["candidate_stable"], "Incorrect final report")
        require(case["preflight_exit"] == 0 and (temp / case["log"]).read_bytes() == raw, "Original preflight log missing")
        passed.append("invalid-preflight-json-log-and-final-exit")
        if "outside-output-hard-link-preserves-source" not in unavailable:
            require(victim.read_bytes() == original and not output.samefile(victim), "External hard link overwrote source inode")
            passed.append("outside-output-hard-link-preserves-source")
    return {"result":"INCOMPLETE" if unavailable else "PASS", "count":len(passed), "checks":passed, "not_run":unavailable}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runner", type=Path, default=DEFAULT_RUNNER)
    runner = parser.parse_args().runner.resolve()
    api = load_runner(runner)
    temp_parent = Path(tempfile.gettempdir()).resolve()
    if temp_parent.is_relative_to(api.ROOT):
        temp_parent = api.ROOT.parent
    with tempfile.TemporaryDirectory(prefix="a12-runner-fault-", dir=temp_parent) as location:
        report = verify(api, runner, Path(location))
    print(json.dumps(report, ensure_ascii=False))
    return 0 if report["result"] == "PASS" else 2


if __name__ == "__main__":
    sys.exit(main())
