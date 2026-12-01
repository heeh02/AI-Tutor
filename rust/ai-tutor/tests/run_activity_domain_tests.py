#!/usr/bin/env python3
"""Run selected Store integration test sources against the real product library.

Requires Python 3.11+, Cargo and the product's native build prerequisites.
The temporary harness changes no product manifest, lockfile or source.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

TESTS = (
    "activity_continuation", "education_provenance", "product_workflow",
    "context_retrieval", "scoped_semantic_context", "memory_activity",
    "memory_embeddings", "semantic_preference_priority", "education_memory",
    "memory_pending_grounding",
    "learner_answer", "selective_forget", "memory_support_levels",
    "memory_jobs", "memory_worker",
    "request_context",
    "submission_receipts", "answer_sources_v2", "question_lifecycle",
    "forget_receipts", "withdrawal_races", "e12_context_consistency",
    "learning_projection_v2", "e12_migration", "e12_scale",
    "e13_submission_recovery", "e13_crash_recovery", "e13_legacy_migration",
    "e13_restore", "e13_forget_recovery", "e13_memory_scope",
    "e13_source_withdrawal", "e13_demonstration", "e13_demonstration_lineage",
    "e13_status_http", "e13_demonstration_http", "e13_store_crash",
)
DEPENDENCIES = ("anyhow", "axum", "chrono", "http", "reqwest", "rusqlite", "serde_json", "sha2", "tempfile", "tokio", "tower")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tests", nargs="*")
    parser.add_argument("--test-threads", type=int, default=3)
    parser.add_argument("--prepare-only", action="store_true")
    parser.add_argument("--ignored", action="store_true", help="run only the selected targets' ignored tests")
    parser.add_argument("--nocapture", action="store_true", help="print test output, including scale measurements")
    args = parser.parse_args()
    selected = args.tests or TESTS
    if any(name not in TESTS for name in selected) or args.test_threads < 1:
        parser.error("Choose a listed E test target and a positive thread count.")
    repo = Path(__file__).resolve().parents[3]
    lock_bytes = (repo / "Cargo.lock").read_bytes()
    packages = tomllib.loads(lock_bytes.decode())["package"]
    product = next(p for p in packages if p["name"] == "ai-tutor")
    declared = {entry.split()[0]: entry.split()[1:2] for entry in product["dependencies"]}
    versions = {}
    for name in DEPENDENCIES:
        matches = [p["version"] for p in packages if p["name"] == name]
        # The lock may contain an older transitive version (notably http 0.2).
        # Use the exact version named by the product root, never the newest cache.
        if len(matches) > 1 and declared.get(name):
            matches = [version for version in matches if version == declared[name][0]]
        if len(matches) != 1:
            raise RuntimeError(f"Expected one locked version for {name}: {matches}")
        versions[name] = matches[0]
    quote = lambda value: json.dumps(str(value))
    with tempfile.TemporaryDirectory(prefix="ai-tutor-e-activity-") as directory:
        root = Path(directory)
        manifest = [
            '[package]', 'name = "ai-tutor-e-activity-validation"', 'version = "0.0.0"',
            'edition = "2024"', 'autobins = false', '', '[workspace]', '', '[dependencies]',
            f'ai-tutor = {{ path = {quote(repo / "rust/ai-tutor")} }}',
        ]
        for name, version in versions.items():
            features = {"axum": ["ws", "macros"], "tokio": ["full", "test-util"],
                        "tower": ["util"], "rusqlite": ["bundled"],
                        "reqwest": ["json", "rustls-tls", "stream"]}.get(name)
            extra = f", features = {json.dumps(features)}" if features else ""
            if name == "reqwest":
                extra += ", default-features = false"
            manifest.append(f'{name} = {{ version = "={version}"{extra} }}')
        manifest += [
            '', '[patch.crates-io]',
            f'nokhwa-bindings-windows = {{ path = {quote(repo / "vendor/nokhwa-bindings-windows")} }}',
        ]
        for name in selected:
            manifest += ['', '[[test]]', f'name = "{name}"',
                         f'path = {quote(repo / "rust/ai-tutor/tests" / (name + ".rs"))}']
        (root / "Cargo.toml").write_text("\n".join(manifest) + "\n")
        (root / "Cargo.lock").write_bytes(lock_bytes)
        cargo = shutil.which("cargo")
        if not cargo:
            raise RuntimeError("cargo must be available in PATH")
        base = [cargo, "--offline", "--manifest-path", str(root / "Cargo.toml")]
        rustc_info = subprocess.check_output(["rustc", "-vV"], text=True)
        host = next(line.split(": ", 1)[1] for line in rustc_info.splitlines() if line.startswith("host: "))
        # Resolve the new root while preserving the copied dependency lock;
        # generate-lockfile would instead upgrade transitive cached versions.
        subprocess.run([base[0], "metadata", *base[1:], "--format-version", "1", "--filter-platform", host],
                       check=True, stdout=subprocess.DEVNULL)
        baseline = {(p["name"], p["version"], p.get("source"), p.get("checksum")) for p in packages}
        resolved = tomllib.loads((root / "Cargo.lock").read_text())["package"]
        changed = [(p["name"], p["version"]) for p in resolved
                   if p["name"] != "ai-tutor-e-activity-validation"
                   and (p["name"], p["version"], p.get("source"), p.get("checksum")) not in baseline]
        if changed:
            raise RuntimeError(f"Harness would change locked dependencies: {changed}")
        if (repo / "Cargo.lock").read_bytes() != lock_bytes:
            raise RuntimeError("Product lockfile changed during setup")
        print("E validation: actual library + original tests; product lockfile unchanged.", flush=True)
        if args.prepare_only:
            return 0
        command = [base[0], "test", *base[1:], "--locked", "--no-fail-fast", "--tests", "--target-dir",
                   os.environ.get("CARGO_TARGET_DIR", str(repo / "target")), "--",
                   f"--test-threads={args.test_threads}"]
        if args.ignored:
            command.append("--ignored")
        if args.nocapture:
            command.append("--nocapture")
        return subprocess.run(command, cwd=repo, check=False).returncode


if __name__ == "__main__":
    raise SystemExit(main())
