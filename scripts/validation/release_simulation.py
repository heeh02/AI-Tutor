"""Run the supplemental SIM layers and publish bounded, source-bound engineering evidence."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import uuid

from release_acceptance import launch, new_file
from release_artifacts import checked_path, checkout_git, hash_file, read_json
from release_evidence import captured_log, file_record
from release_preflight import validate_catalog

CATALOG = "scripts/validation/release_simulation_cases_v1.json"
HOST = "scripts/validation/release_simulation_replay.mjs"
LAB = "scripts/simulation-lab/"
PM_TESTS = [LAB + name + ".test.mjs" for name in ("world", "task", "acceptance")]
LAYERS = ("headless", "core", "webgl", "scripted_model", "real_model", "device")
SHA = re.compile("[0-9a-f]{64}")
EXPECTED_SCENARIOS = {"moved_target": "completed", "detour": "completed", "closed_route": "blocked",
                      "removed_target": "target_missing", "stopped": "stopped", "stale_gesture": "completed",
                      "missing_gesture": "budget_exhausted"}


class Observation(Exception):
    def __init__(self, status, reason, code, detail):
        super().__init__(detail)
        self.status, self.reason, self.code, self.detail = status, reason, code, detail


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(value):
    return hashlib.sha256(json.dumps(value, ensure_ascii=True, sort_keys=True,
                                     separators=(",", ":")).encode("ascii")).hexdigest()


def catalog(root):
    record, _ = read_json(root / CATALOG)
    cases = validate_catalog(record)
    require(record["catalog_version"] == "f-simulation-v1" and [c["level"] for c in cases] == list(LAYERS)
            and all(c["case_id"] == "sim."+c["level"] and c["argv"] and c["required"] for c in cases),
            "invalid simulation catalog")
    return {case["level"]: case for case in cases}


def source_state(root, cases, selected, expected):
    git = checkout_git(root)
    require(git and not git["dirty"] and (not expected or git["sha"] == expected),
            "a clean source checkout matching the requested revision is required")
    names = sorted({name for level in selected for field in ("input_files", "probe_files") for name in cases[level][field]})
    listing = subprocess.check_output(["git", "-C", str(root), "ls-files", "-v", "--stage", "-z", "--", *names])
    indexed = {}
    for raw in listing.split(b"\0"):
        if raw:
            header, relative = raw.split(b"\t", 1)
            flag, mode, oid, stage = header.decode("ascii").split()
            require(flag == "H" and stage == "0" and mode in ("100644", "100755"), "hidden or ambiguous source input")
            indexed[relative.decode("utf-8")] = oid
    observed, missing = {}, []
    for name in names:
        path = root/name
        if name not in indexed and not os.path.lexists(path):
            missing.append(name)
            continue
        require(name in indexed, "uncommitted simulation dependency")
        checked_path(path)
        actual_blob = subprocess.check_output(["git", "-C", str(root), "hash-object", "--path="+name, "--", name],
                                              text=True).strip()
        require(actual_blob == indexed[name], "worktree input differs from the committed Git blob")
        observed[name] = {"git_blob": actual_blob, "sha256": hash_file(path)}
    # An externally invoked controller must match the implementation registered in the selected checkout.
    require(observed["scripts/validation/release_simulation.py"]["sha256"] == hash_file(Path(__file__)),
            "simulation controller source mismatch")
    return {"git": git, "inputs": observed, "inputs_sha256": digest(observed), "missing": missing}


def candidate_binding(args, source, run_id):
    provided = [args.manifest, args.manifest_sha256, args.build_report, args.build_report_sha256]
    if not any(provided):
        require(not args.report, "a central receipt requires a pinned candidate")
        return None
    require(all(provided) and args.manifest.name == "candidate-manifest.json"
            and args.build_report.absolute() == args.manifest.absolute().with_name("release-build.json"),
            "candidate verification requires both formal manifests and independent SHA-256 values")
    from release_install_smoke import verify_bundle
    bundle = verify_bundle(args.root, args.manifest.parent, args.manifest_sha256, args.build_report_sha256)
    require(bundle.source_input_attestation == "MATCHED" and bundle.candidate["git"] == source["git"],
            "candidate source attestation differs from the simulation checkout")
    identity = {"candidate_manifest_sha256": bundle.manifest_sha256, "build_report_sha256": bundle.build_sha256,
                "executable_sha256": bundle.candidate["executable"]["sha256"], "ui_manifest_sha256": bundle.candidate["ui_manifest_sha256"]}
    if args.report:
        require(args.layer in LAYERS, "a central receipt must identify one layer")
        def bound(name):
            return os.environ.get("AI_TUTOR_ACCEPTANCE_"+name.upper())
        same = {key: value for key, value in identity.items() if key != "build_report_sha256"}
        require(all(bound(key) == value for key, value in same.items()) and bound("source_sha") == source["git"]["sha"]
                and bound("run_id") == run_id and bound("case_id") == "sim."+args.layer, "foreign central candidate binding")
        for key in ("freeze_sha256", "case_snapshot_sha256"):
            require(SHA.fullmatch(bound(key) or ""), "incomplete central freeze binding")
            identity[key] = bound(key)
    return identity


def tap_inventory(root):
    names = []
    for name in PM_TESTS:
        names += re.findall(r"(?m)^test\('([^'\r\n]+)',", (root/name).read_text(encoding="utf-8"))
    require(len(names) == len(set(names)) and len(names) >= 20, "PM tests lack their named S1 assertions")
    return set(names)


def check_tap(raw, code, expected):
    counts = dict((name, int(value)) for name, value in re.findall(
        r"(?m)^# (tests|pass|fail|cancelled|skipped|todo) (\d+)\s*$", raw))
    rows = re.findall(r"(?m)^(ok|not ok) \d+ - ([^\r\n]+?)\s*$", raw)
    failing = {name for result, name in rows if result == "not ok"}
    if code and failing.intersection(expected):
        raise Observation("FAIL", "PRODUCT_ASSERTION", 1, "headless_named_test_failed")
    require(code == 0 and set(counts) == {"tests", "pass", "fail", "cancelled", "skipped", "todo"}
            and counts["tests"] == counts["pass"] == len(expected) == len(rows) and not failing
            and {name for _, name in rows} == expected and all(counts[k] == 0 for k in ("fail", "cancelled", "skipped", "todo")),
            "missing, skipped or unexpected PM assertions")
    return counts


def headless(root, output, source, binding, artifacts, commands):
    if binding["missing"]:
        raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "pm_lab_or_registered_input_missing")
    located = shutil.which("node")
    if not located:
        raise Observation("NOT_RUN", "ENV_REQUIRED", 2, "node_unavailable")
    node = checked_path(Path(located).resolve())
    node_pin = hash_file(node)
    env = {key: value for key, value in os.environ.items() if key not in
           {"NODE_OPTIONS", "NODE_PATH", "NODE_V8_COVERAGE", "NODE_COMPILE_CACHE", "NODE_TEST_CONTEXT"}}
    env.update(NO_COLOR="1", NODE_DISABLE_COLORS="1")
    def call(name, argv):
        work = output/name
        work.mkdir()
        log = work/"output.log"
        code, cleanup, error = launch([str(node), *map(str, argv)], root, env, 40, log)
        command = {"operation": name, "argv_sha256": digest(list(map(str, argv))), "node_sha256": node_pin,
                   "exit_code": code, "cleanup_confirmed": cleanup["confirmed"]}
        commands.append(command)
        detail = captured_log(log)
        artifacts[name+"/output.log"] = detail["stored_sha256"]
        artifacts[name+"/probe-log-capture.json"] = detail["capture_receipt_sha256"]
        command.update(source_bytes=detail["source_bytes"], log_sha256=detail["source_sha256"])
        require(not error and cleanup["confirmed"] and not cleanup["forced"] and detail["kind"] == "full"
                and detail["source_bytes"] > 0, "incomplete owned Node execution")
        return code, log.read_text(encoding="utf-8")

    binding_path = output/"binding.json"
    new_file(binding_path, binding)
    artifacts["binding.json"] = hash_file(binding_path)
    code, raw = call("pm-tests", ["--test", "--test-reporter=tap", *PM_TESTS])
    counts = check_tap(raw, code, tap_inventory(root))
    host = root/HOST
    trace = output/"trace.json"
    replay = output/"replay.json"
    def measurement(name, argv, path):
        code, raw = call(name, [host, name, "--binding", binding_path, "--output", path, *argv])
        result = json.loads(raw)
        if code == 1 and result == {"status":"FAIL", "reason":"PRODUCT_ASSERTION"}:
            raise Observation("FAIL", "PRODUCT_ASSERTION", 1, "headless_reference_or_replay_assertion")
        if code == 2 and result == {"status":"NOT_RUN", "reason":"DEP_REQUIRED"}:
            raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "reference_dependency_unavailable")
        require(code == 0 and result.get("status") == "PASS" and result.get("layer") == "headless"
                and result.get("operation") == name, "invalid fresh process result")
        observed = file_record(path)
        require(0 < observed["bytes"] <= 4*1024*1024 and observed["sha256"] == result.get("output_sha256"),
                "trace or replay output hash differs from the process receipt")
        artifacts[path.name] = observed["sha256"]
        return result["scenarios"]
    original = measurement("record", [], trace)
    repeated = measurement("replay", ["--trace", trace, "--trace-sha256", artifacts["trace.json"]], replay)
    proof, _ = read_json(replay, artifacts["replay.json"])
    require(original == repeated == proof.get("scenarios") and proof.get("trace_sha256") == artifacts["trace.json"]
            and proof.get("kind") == "pm_kinematic_lab_replay" and proof["provenance"]["binding_sha256"] == artifacts["binding.json"],
            "record and replay refer to different observations")
    provenance = proof["provenance"]
    require(isinstance(provenance["node_version"], str) and re.fullmatch(r"v[0-9]+(?:\.[0-9]+){2}", provenance["node_version"])
            and provenance["engine_sha256"] == [source["inputs"][LAB+n]["sha256"] for n in ("world.mjs", "task.mjs")]
            and provenance["host_sha256"] == source["inputs"][HOST]["sha256"]
            and isinstance(provenance["fixtures_sha256"], str) and SHA.fullmatch(provenance["fixtures_sha256"]),
            "replay engine, runtime or host identity differs from the inspected source")
    require(len(repeated) == len(EXPECTED_SCENARIOS) and {s["id"]:s["status"] for s in repeated} == EXPECTED_SCENARIOS
            and all(set(row) == {"id", "status", "task_ticks", "world_ticks", "frames", "world_calls", "replans"} for row in repeated)
            and all(type(row.get(k)) is int and row[k] >= 0 for row in repeated
                    for k in ("task_ticks", "world_ticks", "frames", "world_calls", "replans"))
            and all(row["frames"] > 0 for row in repeated), "incomplete scenario observations")
    require(hash_file(node) == node_pin, "Node changed during replay")
    return {"pm_tests": counts, "node_version": proof["provenance"]["node_version"], "node_sha256": node_pin,
            "engine_sha256": proof["provenance"]["engine_sha256"], "fixtures_sha256": proof["provenance"]["fixtures_sha256"],
            "trace_sha256": artifacts["trace.json"], "replay_sha256": artifacts["replay.json"], "scenarios": repeated}


def run(args):
    root, output = args.root.absolute(), Path(os.path.abspath(args.output))
    args.root = root
    checked_path(output.parent, directory=True)
    require(not output.is_relative_to(root) or output.is_relative_to(root/"target"), "keep run output outside source or under target")
    require(not os.path.lexists(output) and not root.is_relative_to(output), "simulation run output must be new")
    if args.report:
        args.report = Path(os.path.abspath(args.report))
        require(args.report.parent == output.parent and not os.path.lexists(args.report) and args.report != output,
                "central report must be a new sibling of the case evidence directory")
    cases = catalog(root)
    selected = list(LAYERS) if args.layer == "all" else [args.layer]
    source = source_state(root, cases, selected, args.expect_source)
    run_id = os.environ.get("AI_TUTOR_ACCEPTANCE_RUN_ID", "") if args.report else uuid.uuid4().hex
    require(re.fullmatch("[0-9a-f]{32}", run_id), "invalid simulation run identity")
    candidate = candidate_binding(args, source, run_id)
    binding = {"schema_version": 1, "run_id": run_id, "source_sha": source["git"]["sha"], "inputs_sha256": source["inputs_sha256"],
               "missing": source["missing"], "candidate": candidate}
    output.mkdir(mode=0o700)
    artifacts, commands, results = {}, [], []
    new_file(output/"source-inputs.json", source)
    artifacts["source-inputs.json"] = hash_file(output/"source-inputs.json")
    for level, case in cases.items():
        entry = {"case_id": case["case_id"], "layer": level, "owner": case["owner"], "status": "NOT_RUN", "reason": "NOT_SELECTED",
                 "executed": False, "missing_contracts": case["requirements"].get("dependencies", [])}
        if level in selected:
            if level not in ("headless","core","webgl"):
                entry.update(reason="DEP_REQUIRED", detail="production_probe_contract_unavailable")
            else:
                try:
                    local_missing = sorted(set(source["missing"]).intersection(case["probe_files"]+case["input_files"]))
                    if local_missing:
                        raise Observation("NOT_RUN", "DEP_REQUIRED", 2, "registered_layer_input_missing")
                    if level == "headless":
                        observed = headless(root, output, source, {**binding, "missing":[]}, artifacts, commands)
                    else:
                        from release_scene_probe import ProbeIssue, run_scene_layer
                        try:
                            observed = run_scene_layer(level, args, output, source, binding, artifacts, commands)
                        except ProbeIssue as issue:
                            status = "FAIL" if issue.reason == "PRODUCT_ASSERTION" else "NOT_RUN"
                            code = {"PRODUCT_ASSERTION":1, "ENV_REQUIRED":2, "EXECUTOR_ERROR":3}[issue.reason]
                            raise Observation(status, issue.reason, code, issue.code) from issue
                    entry.update(status="PASS", reason=None, executed=True, observation=observed)
                except Observation as caught:
                    entry.update(status=caught.status, reason=caught.reason, executed=caught.status == "FAIL", detail=caught.detail)
                except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
                    entry.update(reason="EXECUTOR_ERROR", detail="invalid_or_incomplete_observation")
        results.append(entry)
    require(source_state(root, cases, selected, args.expect_source) == source
            and candidate_binding(args, source, run_id) == candidate, "source or candidate changed during replay")
    require(all(file_record(output/path)["sha256"] == pin for path, pin in artifacts.items()), "run evidence changed before publication")
    chosen = [row for row in results if row["layer"] in selected]
    code = (3 if any(r["reason"] == "EXECUTOR_ERROR" for r in chosen) else 1 if any(r["status"] == "FAIL" for r in chosen)
            else 2 if any(r["status"] == "NOT_RUN" for r in chosen) else 0)
    ran_candidate = any(c.get("process_image_verified") is True for c in commands)
    scope = "candidate_scene_layers" if ran_candidate else "pm_reference_lab" if selected == ["headless"] else "selected_layers"
    summary = {"schema_version": 1, "kind": "simulation_engineering_evidence", "execution_scope": scope,
               "run_id": run_id, "source_sha": binding["source_sha"], "inputs_sha256": source["inputs_sha256"], "candidate": candidate,
               "candidate_executed": ran_candidate, "release_admission": False, "status": ("PASS", "FAIL", "INCOMPLETE", "EXECUTOR_ERROR")[code],
               "exit_code": code, "selected_layers": selected, "layers": results, "commands": commands, "evidence_sha256": artifacts}
    new_file(output/"public-summary.json", summary)
    if args.report:
        row = chosen[0]
        new_file(args.report, {"schema_version": 1, "test_type": "release_simulation_supplement",
                 "run_id": run_id, "case_id": row["case_id"], **candidate, "git": source["git"], "status": row["status"],
                 "reason": row["reason"], "observation": {"layer": row["layer"], "detail": row.get("detail"),
                 "candidate_executed": ran_candidate, "release_admission": False},
                 "cleanup": {"confirmed": all(c["cleanup_confirmed"] for c in commands)},
                 "evidence_files": {output.name+"/"+key: pin for key, pin in
                                    {**artifacts, "public-summary.json":hash_file(output/"public-summary.json")}.items()}})
    return summary


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--root", required=True, type=Path)
    cli.add_argument("--output", required=True, type=Path)
    cli.add_argument("--layer", choices=("all", *LAYERS), default="headless")
    cli.add_argument("--expect-source")
    cli.add_argument("--chromium", type=Path, help="Chromium executable for the production Scene webgl layer")
    for arg in ("manifest", "build-report", "report"):
        cli.add_argument("--"+arg, type=Path)
    for arg in ("manifest-sha256", "build-report-sha256"):
        cli.add_argument("--"+arg)
    try:
        result = run(cli.parse_args(argv))
        print(json.dumps({"status": result["status"], "source_sha": result["source_sha"], "exit_code": result["exit_code"]}))
        return result["exit_code"]
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError):
        print(json.dumps({"status":"NOT_RUN", "reason":"EXECUTOR_ERROR", "exit_code":3}))
        return 3


if __name__ == "__main__":
    sys.exit(main())
