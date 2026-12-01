"""Re-open the actual named-test log before accepting a production contract receipt."""
from pathlib import Path
import re

from release_artifacts import checked_path, hash_file

ENTRY = "scripts/validation/release_contract_checks.py"
SHA = re.compile(r"[0-9a-f]{64}")
ROW = re.compile(r"(?m)^test (\S+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?\r?$")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def registered(case):
    return any(arg in (ENTRY, "{root}/" + ENTRY) for arg in case.get("argv", ()))


def recheck(case, work, report, code, definitions=None, *, source_root=None):
    """Only a complete real assertion set can become PASS; preserve a failed prefix."""
    if not registered(case) or code not in (0, 1):
        return {}
    if definitions is None:
        from release_contract_checks import CASES
        definitions = CASES
    cid = case["case_id"]
    argv = case["argv"]
    require(cid in definitions and argv.count("--case") == 1
            and argv.index("--case") + 1 < len(argv)
            and argv[argv.index("--case") + 1] in (cid, "{case_id}"), "unbound named-test case")
    require(report.get("test_type") == "named_source_tests"
            and report.get("execution_layer") == "source_libtest", "wrong named-test execution layer")
    observed = report.get("observation")
    require(isinstance(observed, dict), "missing named-test observation")
    targets = observed.get("targets")
    expected = list(definitions[cid].items())
    require(isinstance(targets, list) and 0 < len(targets) <= len(expected), "missing or extra named-test targets")
    if code == 0:
        require(len(targets) == len(expected), "PASS omitted a required test target")
    names, results = [], []
    target_failed = False
    for row, ((package, target), declared) in zip(targets, expected):
        require(isinstance(row, dict) and set(row) == {"package", "target", "artifact_sha256", "tests"}
                and (row["package"], row["target"]) == (package, target), "duplicate, reordered or foreign test target")
        require(isinstance(row["artifact_sha256"], str) and SHA.fullmatch(row["artifact_sha256"]),
                "test executable has no content identity")
        tests = row["tests"]
        require(isinstance(tests, dict) and declared and len(declared) == len(set(declared))
                and set(tests) == set(declared) and all(value in ("ok", "FAILED") for value in tests.values()),
                "missing, skipped or foreign named assertions")
        require(not target_failed, "named tests continued beyond the first failed target")
        target_failed = "FAILED" in tests.values()
        names.extend(declared)
        results.extend(tests[name] for name in declared)
    require(len(names) == len(set(names)), "ambiguous duplicate test name across targets")
    postcondition_failed = False
    if "FAILED" not in results:
        from release_contract_checks import D12, d12_directory, d12_evidence
        if cid in D12:
            require(source_root is not None and len(targets) == len(expected), "missing browser source or targets")
            directory = d12_directory(Path(work)/"probe-report.json")
            actual = d12_evidence(Path(source_root), cid, directory)
            require(actual == observed.get("browser_scenario") and actual.get("passed") is (code == 0),
                    "browser originals differ from the named-test receipt or outcome")
            for name, key in (("browser.json", "browser_sha256"), ("rust.json", "core_sha256")):
                relative = (directory/name).relative_to(work).as_posix()
                require(report.get("evidence_files", {}).get(relative) == actual[key], "unregistered browser original")
            postcondition_failed = actual["passed"] is False
    require((code == 0 and all(result == "ok" for result in results))
            or (code == 1 and ("FAILED" in results or postcondition_failed)), "exit status has no matching named assertion result")
    # Do not trust the aggregate status or a target map rewritten after execution.
    path = checked_path(Path(work) / "probe-report.log")
    require(0 < path.stat().st_size <= 16 * 1024 * 1024, "missing or oversized original named-test log")
    require(report.get("evidence_files", {}).get(path.name) == hash_file(path), "unregistered named-test log")
    raw = path.read_text(encoding="utf-8", errors="replace")
    rows = ROW.findall(raw)
    require(len(rows) == len(names) and len({name for name, _ in rows}) == len(names)
            and dict(rows) == dict(zip(names, results)), "original libtest results differ from the receipt")
    require(report.get("status") == ("PASS" if code == 0 else "FAIL")
            and report.get("reason") == (None if code == 0 else "PRODUCT_ASSERTION"), "named-test status mismatch")
    facts = {"named_assertions_rechecked": len(names), "named_test_log_sha256": hash_file(path)}
    if cid == "ab.m1.wave_stay" and code == 1 and "wave_failure" in observed:
        from release_wave_diagnostics import collect_wave_failure
        failed = [name for name, result in zip(names, results) if result == "FAILED"]
        projection, attachments = collect_wave_failure(Path(work) / "probe-report.json", failed)
        require(observed["wave_failure"] == projection
                and all(report.get("evidence_files", {}).get(name) == pin for name, pin in attachments.items()),
                "wave diagnostics differ from their registered original reports")
    return facts
