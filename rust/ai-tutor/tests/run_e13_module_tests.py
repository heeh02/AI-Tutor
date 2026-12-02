#!/usr/bin/env python3
"""Run unchanged product learning, context and scene modules under the product lock.

The temporary crate keeps Rust's normal module paths and relative include files.
Its crate root omits the Workstation, renderer and unrelated native-device owners.
There are no substitute implementations. Use the normal product build for HTTP.
"""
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

MODULES = (
    "audio", "camera_pose", "companion", "context", "final_asr", "gpu_resource_policy",
    "kimi", "local_asr", "memory_embedding", "memory_worker", "pending_step", "store", "tutor",
)
E13 = (
    "e13_submission_recovery", "e13_store_crash", "e13_legacy_migration", "e13_restore",
    "e13_forget_recovery", "e13_memory_scope", "e13_source_withdrawal",
    "e13_demonstration", "e13_demonstration_lineage",
)
OLDER = (
    "activity_continuation", "answer_sources_v2", "context_constraints",
    "context_retrieval", "context_session_relations", "e12_context_consistency", "e12_migration",
    "e12_scale", "forget_receipts", "learner_answer", "learning_projection_v2", "memory_worker",
    "question_lifecycle", "request_context", "selective_forget", "submission_receipts",
    "withdrawal_races",
)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def locked_set(content):
    return {(p["name"], p["version"], p.get("checksum"), p.get("source"))
            for p in tomllib.loads(content.decode("utf-8"))["package"]}


def link(source, target):
    target.symlink_to(source, target_is_directory=source.is_dir())


def prepare(repo, root, selected):
    product = repo / "rust" / "ai-tutor"
    src = root / "rust" / "ai-tutor" / "src"
    src.mkdir(parents=True)
    for entry in (product / "src").iterdir():
        if entry.name != "lib.rs":
            link(entry, src / entry.name)
    for folder in ("prompts", "models", "scripts", "docs"):
        link(repo / folder, root / folder)
    link(product / "tests", src.parent / "tests")
    # For standalone .rs files, normal mod declarations preserve resolution of
    # store/*.rs, audio/*.rs and their siblings. An explicit mod.rs path preserves
    # the companion subdirectory and its relative include_str! dependencies.
    declared = (product / "src" / "lib.rs").read_text(encoding="utf-8").splitlines()
    lines = [line for line in declared if line.removeprefix("pub ").removeprefix("mod ").removesuffix(";") in MODULES]
    if len(lines) != len(MODULES):
        raise RuntimeError("Production crate's module declarations changed")
    generated = "\n".join(lines).replace("pub mod companion;", '#[path = "companion/mod.rs"]\npub mod companion;')
    (src / "lib.rs").write_text(generated+"\n", encoding="utf-8")

    # Keep the original dependency entries, features and target-specific sections.
    # Only target selection and the temporary workspace paths change.
    raw = (product / "Cargo.toml").read_text(encoding="utf-8")
    package = raw.split("[[bin]]", 1)[0].replace(
        "[package]", "[package]\nautobins = false\nautotests = false\nautobenches = false\nautoexamples = false", 1)
    manifest = [package, "[lib]", 'path = "src/lib.rs"', "test = false", "doctest = false"]
    for test in selected:
        source = (product / "tests" / (test + ".rs")).resolve(strict=True)
        manifest += ["", "[[test]]", 'name = '+json.dumps(test), "path = "+json.dumps(str(source))]
    (src.parent / "Cargo.toml").write_text("\n".join(manifest)+"\n", encoding="utf-8")
    workspace = (repo / "Cargo.toml").read_text(encoding="utf-8").replace(
        'members = ["rust/ai-tutor", "rust/tutor-ui"]', 'members = ["rust/ai-tutor"]')
    if 'members = ["rust/ai-tutor", "rust/tutor-ui"]' in workspace or tomllib.loads(workspace)["workspace"]["members"] != ["rust/ai-tutor"]:
        raise RuntimeError("Workspace structure changed")
    (root / "Cargo.toml").write_text(workspace, encoding="utf-8")
    link(repo / "vendor", root / "vendor")
    lock = (repo / "Cargo.lock").read_bytes()
    (root / "Cargo.lock").write_bytes(lock)
    return src.parent / "Cargo.toml", lock


def inventory(repo, selected):
    # This input inventory intentionally includes the entire Rust source tree.
    # MODULES records the actual crate-root selection; inventory presence alone
    # is not evidence that conditional code, a device, or HTTP was exercised.
    product = repo / "rust" / "ai-tutor"
    files = set((product / "src").rglob("*.rs"))
    files.update(product / "tests" / (test + ".rs") for test in selected)
    files.update((product / "tests" / "support").rglob("*.rs"))
    # Source-relative literal includes bind data to Rust at compile time, e.g.
    # the versioned kinematic room used by all three demonstration tests.
    includes = re.compile(r'\binclude(?:_str|_bytes)?!\s*\(\s*"([^"\\]+)"\s*\)')
    for source in sorted(files):
        for target in includes.findall(source.read_text(encoding="utf-8")):
            files.add((source.parent / target).resolve(strict=True))
    fixtures = product / "tests" / "support" / "e13_recovery_fixtures"
    files.update(fixtures.glob("*.sqlite3"))
    files.update((fixtures / "expected.json", fixtures / ".gitattributes"))
    files.update([repo / "Cargo.toml", repo / "Cargo.lock", product / "Cargo.toml",
                  repo / "docs/workstreams/e12_evidence/fixture-files.json",
                  repo / "prompts/memory_consolidation.md", repo / "scripts/final-asr/qwen-model.json",
                  repo / "models/qwen-omni/download-manifest.json", Path(__file__).resolve()])
    return {str(path.relative_to(repo)):sha(path) for path in sorted(files)}


def cli():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tests", nargs="*", help="Defaults to the E13 module integration targets")
    parser.add_argument("--manifest", type=Path, help="Write input fingerprints, scope, arguments and exit status")
    parser.add_argument("--prepare-only", action="store_true", help="Verify the module layout without invoking Cargo")
    parser.add_argument("--test-threads", type=int, default=1)
    parser.add_argument("--nocapture", action="store_true")
    parser.add_argument("--ignored", action="store_true")
    args=parser.parse_args()
    selected = args.tests or E13
    if len(set(selected)) != len(selected) or any(t not in E13+OLDER for t in selected) or args.test_threads<1:
        parser.error("Choose distinct learning-module targets and a positive test thread count")
    repo = Path(__file__).resolve().parents[3]
    inputs = inventory(repo, selected)
    evidence = {"scope":"isolated_product_modules", "modules":MODULES, "tests":selected,
                "product_http":False, "inventory_includes_uncompiled_sources":True,
                "inputs":inputs, "input_set_sha256":hashlib.sha256(json.dumps(inputs,sort_keys=True).encode()).hexdigest()}
    status = 1
    try:
        with tempfile.TemporaryDirectory(prefix="ai-tutor-e13-modules-") as tmp:
            root=Path(tmp)
            manifest, lock=prepare(repo, root, selected)
            evidence["generated_crate_root"]=(manifest.parent / "src" / "lib.rs").read_text(encoding="utf-8")
            print(f"E13 module roots: {', '.join(MODULES)}\nTargets: {', '.join(selected)}\nInput set SHA-256: {evidence['input_set_sha256']}", flush=True)
            if args.prepare_only:
                evidence["result"]="prepared"
                status=0
            else:
                cargo=shutil.which("cargo")
                if not cargo:
                    raise RuntimeError("cargo is unavailable")
                base=["--offline", "--manifest-path", str(manifest)]
                subprocess.run([cargo,"metadata",*base,"--format-version","1"],cwd=repo,
                               stdout=subprocess.DEVNULL, check=True)
                remaining=locked_set((root / "Cargo.lock").read_bytes())
                if remaining - locked_set(lock):
                    raise RuntimeError("The disposable workspace changed an original dependency")
                build=[cargo,"test",*base,"--locked","--no-fail-fast","--target-dir",
                       os.environ.get("CARGO_TARGET_DIR",str(repo / "target"))]
                for name in selected:
                    build+=["--test",name]
                build+=["--",f"--test-threads={args.test_threads}"]
                if args.nocapture: build.append("--nocapture")
                if args.ignored: build.append("--ignored")
                evidence["command"]=[arg.replace(str(root),"<temporary-workspace>") for arg in build]
                status=subprocess.run(build,cwd=repo,check=False).returncode
                evidence["cargo_exit_code"]=status
                evidence["result"]="passed" if status==0 else "command_failed"
            if inventory(repo, selected)!=inputs:
                raise RuntimeError("Inputs changed during this run; repeat on a fixed snapshot")
        return status
    except Exception as error:
        status=1
        evidence["result"]="runner_error"
        evidence["error"]=str(error)
        raise
    finally:
        evidence["exit_code"]=status
        if args.manifest:
            args.manifest.parent.mkdir(parents=True,exist_ok=True)
            args.manifest.write_text(json.dumps(evidence,ensure_ascii=False,indent=2)+"\n",encoding="utf-8")


if __name__ == "__main__":
    sys.exit(cli())
