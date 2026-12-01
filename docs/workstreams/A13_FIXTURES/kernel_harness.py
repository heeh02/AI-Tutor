#!/usr/bin/env python3
"""Compile the checked-out companion module and its real tests without linking the Workstation or devices."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
SRC = ROOT / "rust/ai-tutor/src"
REFERENCE = "companion::scene_integration_tests::s1_rust_compiler_routes_execute_in_pm_kinematic_reference"
DEPS = ("anyhow", "rand", "rusqlite", "serde", "serde_json", "sha2", "uuid")


def extract(path, pattern):
    matches = re.findall(pattern, path.read_text(), re.MULTILINE)
    if len(matches) != 1:
        raise ValueError("expected exactly one source declaration in " + path.name)
    return matches[0]


def external_declarations():
    constants = [("local_asr", "MODEL_DIRECTORY"), ("camera_pose", "DISPLAY_POSE_MAX_AGE_MS"), ("kimi", "OMNI_MODEL")]
    lines = []
    for module, name in constants:
        source = extract(SRC / (module + ".rs"),
                         r'^pub(?:\(crate\))? const ' + name + r':\s*(?:u64|&str)\s*=\s*(?:"[^"]+"|[\d_]+);')
        lines.append(f"mod {module} {{ {source} }}")
    function = extract(SRC / "store.rs", r"^pub fn s<'a>\([^\n]+\) -> &'a str \{\n[^\n]+\n\}")
    lines.append("mod store { use serde_json::Value;\n" + function + "\n}")
    return "\n".join(lines)


def inline_dep(name, spec):
    spec = {"version": spec} if isinstance(spec, str) else spec
    return name + " = { " + ", ".join(f"{k} = {json.dumps(v)}" for k, v in spec.items()) + " }"


def prepare(work):
    local = work / "rust/ai-tutor"
    local.mkdir(parents=True)
    # Existing Rust -> Node route verification uses CARGO_MANIFEST_DIR/../../docs.
    proxy = work / "docs/workstreams/A_sim_contract_check.mjs"
    proxy.parent.mkdir(parents=True)
    original = (ROOT / "docs/workstreams" / proxy.name).as_uri()
    proxy.write_text("import " + json.dumps(original) + ";\n")
    project = tomllib.loads((SRC.parent / "Cargo.toml").read_text())
    deps = [inline_dep(name, project["dependencies"][name]) for name in DEPS]
    deps.append(inline_dep("tempfile", project["dev-dependencies"]["tempfile"]))
    (local / "Cargo.toml").write_text(
        '[workspace]\n[package]\nname="a13-kernel-harness"\nversion="0.1.0"\nedition="2024"\n'
        '[lib]\npath="harness.rs"\ndoctest=false\n[dependencies]\n' + "\n".join(deps) + "\n")
    path = lambda p: json.dumps(str(p)).replace('\\\\', '/')
    (local / "harness.rs").write_text(
        '#![allow(dead_code, unused_imports)]\n' + external_declarations() + '\n'
        + '#[path=' + path(SRC / "companion/mod.rs") + '] mod companion;\n'
        + '#[cfg(test)] #[path=' + path(HERE / "kernel_clock.rs") + '] mod clock;\n'
        + '#[test] fn a13_independent_clock_edges() -> anyhow::Result<()> { clock::check() }\n')
    shutil.copyfile(ROOT / "Cargo.lock", local / "Cargo.lock")
    return local


def source_hashes():
    sources = set((SRC / "companion").glob("*.rs")) | {HERE / "kernel_clock.rs", SRC.parent / "Cargo.toml", ROOT / "Cargo.lock"}
    for source in list(sources):
        if source.suffix == ".rs":
            for rel in re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"', source.read_text()):
                sources.add((source.parent / rel).resolve())
    sources.update([ROOT / "docs/workstreams/A_sim_contract_check.mjs",
                    ROOT / "docs/workstreams/A_SIM_ACCEPTANCE_CASES.json",
                    ROOT / "scripts/simulation-lab/world.mjs", ROOT / "scripts/simulation-lab/task.mjs"])
    return {str(s.relative_to(ROOT)): hashlib.sha256(s.read_bytes()).hexdigest() for s in sorted(sources)}


def registry_packages(path):
    return {(p["name"], p["version"], p["source"], p.get("checksum"))
            for p in tomllib.loads(path.read_text())["package"] if "source" in p}


def execute(args, work, report):
    local = prepare(work)
    env = dict(os.environ, CARGO_TERM_COLOR="never", CARGO_BUILD_JOBS="1",
               CARGO_PROFILE_TEST_DEBUG="0", CARGO_PROFILE_DEV_DEBUG="0")
    if args.target_dir:
        env["CARGO_TARGET_DIR"] = str(args.target_dir.resolve())
    elif "CARGO_TARGET_DIR" not in env:
        env["CARGO_TARGET_DIR"] = str(work / "target")
    def cargo(command):
        proc = subprocess.run(["cargo", *command], cwd=local, env=env, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, timeout=args.timeout)
        return proc.returncode, proc.stdout
    # Cargo prunes the copied lock to this smaller dependency graph. Every registry package
    # still has to match the source/version/checksum already locked by the actual workstation.
    # cargo tree (without --no-deps) forces resolution for the host only, entirely offline.
    code, raw = cargo(["tree", "--offline", "--edges", "normal,build,dev"])
    report["resolve_exit"] = code
    if code:
        return "FAIL", "dependency_resolution", raw
    locked = registry_packages(local / "Cargo.lock")
    if not locked or not locked.issubset(registry_packages(ROOT / "Cargo.lock")):
        return "FAIL", "dependency_not_in_project_lock", raw
    report["pinned_registry_packages"] = len(locked)
    report["resolved_lock_sha256"] = hashlib.sha256((local / "Cargo.lock").read_bytes()).hexdigest()
    command = ["test", "--lib", "--locked", "--offline"]
    if args.ignored_reference:
        command.append(REFERENCE)
    elif args.filter:
        command.append(args.filter)
    command += ["--", "--test-threads=1", "--format", "pretty"]
    if args.ignored_reference:
        command += ["--exact", "--ignored"]
    code, raw = cargo(command)
    report["test_exit"] = code
    rows = re.findall(rb"(?m)^test ([\w:]+) \.\.\. (ok|FAILED|ignored[^\r\n]*)\s*$", raw)
    summary = re.findall(rb"(?m)^test result: (?:ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored;", raw)
    report["passed"] = [n.decode() for n, status in rows if status == b"ok"]
    report["failed"] = [n.decode() for n, status in rows if status == b"FAILED"]
    report["ignored"] = [n.decode() for n, status in rows if status.startswith(b"ignored")]
    if code:
        return "FAIL", "test_failure" if report["failed"] else "build_or_run_failure", raw
    counts = (len(report["passed"]), len(report["failed"]), len(report["ignored"]))
    if not counts[0] or counts[1] or len(summary) != 1 or tuple(map(int, summary[0])) != counts:
        return "FAIL", "missing_exact_libtest_evidence", raw
    return "PASS", None, raw


def main():
    p = argparse.ArgumentParser(description=__doc__)
    selection = p.add_mutually_exclusive_group()
    selection.add_argument("--filter", help="optional libtest substring")
    selection.add_argument("--ignored-reference", action="store_true", help="run only the exact Rust to Node kinematic route reference")
    p.add_argument("--target-dir", type=Path)
    p.add_argument("--output", required=True, type=Path, help="new report path outside the checkout")
    p.add_argument("--timeout", type=int, default=1800)
    a = p.parse_args()
    if a.output.resolve().is_relative_to(ROOT) or a.output.suffix != ".json" or a.timeout < 1:
        p.error("use an external report path and a positive timeout")
    if a.output.exists() or a.output.with_suffix(".log").exists():
        p.error("choose a fresh report and log path for each run")
    a.output.parent.mkdir(parents=True, exist_ok=True)
    with a.output.open("x") as out, a.output.with_suffix(".log").open("xb") as log:
        report = {"schema_version": "a13_real_kernel_libtest_v1", "scope": "companion_module_only",
                  "filter": REFERENCE if a.ignored_reference else a.filter, "root_lock_sha256": hashlib.sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest(),
                  "external_adapter_sha256": hashlib.sha256(external_declarations().encode()).hexdigest(),
                  "driver_sha256": hashlib.sha256(Path(__file__).read_bytes()).hexdigest()}
        report["source_sha256"] = source_hashes()
        try:
            if not shutil.which("cargo") or (a.ignored_reference and not shutil.which("node")):
                result, reason, raw = "WAIT_ENV", "missing_cargo_or_node", b""
            else:
                with tempfile.TemporaryDirectory(prefix="a13-actual-kernel-") as directory:
                    result, reason, raw = execute(a, Path(directory), report)
        except subprocess.TimeoutExpired as error:
            result, reason, raw = "FAIL", "command_timed_out", error.stdout or b""
        if (source_hashes() != report["source_sha256"]
                or report["external_adapter_sha256"] != hashlib.sha256(external_declarations().encode()).hexdigest()):
            result, reason = "FAIL", "kernel_sources_changed_during_run"
        log.write(raw)
        report.update(result=result, reason=reason, log_sha256=hashlib.sha256(raw).hexdigest())
        print(json.dumps(report, indent=2), file=out)
    print(json.dumps({"result": result, "reason": reason, "passed": len(report.get("passed", [])),
                      "failed": len(report.get("failed", [])), "ignored": len(report.get("ignored", []))}))
    return {"PASS": 0, "FAIL": 1, "WAIT_ENV": 2}[result]


if __name__ == "__main__":
    sys.exit(main())
