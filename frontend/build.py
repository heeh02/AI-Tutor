"""Build the release UI into a fresh directory and publish it after verification."""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import uuid

ROOT = Path(os.path.abspath(__file__)).parents[1]
sys.path.insert(0, str(ROOT / "scripts/validation"))
from release_artifacts import (ArtifactError, BINDGEN_VERSION, BUILD_MANIFEST, asset_contract,
                               check_entry, check_hash, checked_path, collect_files)
from release_source import capture_snapshot, check_unchanged, observe_tools, ui_binaries


def publish(stage, output):
    lock = output.with_name("." + output.name + ".publish.lock")
    backup = output.with_name("." + output.name + ".previous-" + uuid.uuid4().hex)
    with lock.open("xb") as handle:
        try:
            if output.exists() or output.is_symlink():
                checked_path(output, directory=True)
                if any(output.iterdir()) and not ((output / "index.html").is_file()
                        and (output / "assets/tutor_ui_bg.wasm").is_file()):
                    raise ArtifactError(f"refusing to replace an unrelated non-empty directory: {output}")
                output.rename(backup)
            try:
                stage.rename(output)
            except OSError:
                if backup.exists():
                    backup.rename(output)
                raise
            if backup.exists():
                try:
                    shutil.rmtree(backup)
                except OSError as error:
                    print(f"published UI; previous output retained at {backup}: {error}", file=sys.stderr)
        finally:
            handle.close()
            lock.unlink()


def output_directory(output):
    path = Path(os.path.abspath(output))
    existing = path
    while not os.path.lexists(existing):
        if existing == existing.parent:
            raise ArtifactError(f"output has no existing directory ancestor: {path}")
        existing = existing.parent
    # Reject redirects before expanding Windows short names. Resolve the
    # existing portion only, since the destination and its parent can be new.
    parent = checked_path(existing, directory=True).resolve(strict=True)
    return parent / path.relative_to(existing)


def build(root, output, *, release=False):
    root = checked_path(root, directory=True).resolve(strict=True)
    output = output_directory(output)
    assets = asset_contract(root)
    inputs = [root / asset.source for asset in assets.values() if asset.source]
    inputs += [root / name for name in ("frontend/build.py", "frontend/build.ps1",
               "frontend/release_assets.json", "Cargo.toml", "Cargo.lock", "target")]
    source_dirs = [root / name for name in ("rust", "scripts", "vendor", ".cargo", ".git", "models", "runtime/tools")]
    if (any(path.is_relative_to(output) for path in inputs + source_dirs)
            or any(output.is_relative_to(path) for path in source_dirs)):
        raise ArtifactError(f"output overlaps build inputs: {output}")
    before = capture_snapshot(root, require_clean=release)
    if any((root / row["path"]).is_relative_to(output) for row in before["files"]):
        raise ArtifactError(f"output overlaps build inputs: {output}")
    for parent in reversed(output.parents):
        if not parent.exists():
            parent.mkdir(exist_ok=True)
        check_entry(parent, directory=True)
    work_parent = output.parent
    if output.is_relative_to(root):
        # The ignored target directory also hides concurrent builders' temporary
        # files from Git when publishing the default frontend/dist.
        cargo_root = root / "target"
        cargo_root.mkdir(exist_ok=True)
        check_entry(cargo_root, directory=True)
        if cargo_root.stat().st_dev == output.parent.stat().st_dev:
            work_parent = cargo_root
    source_hashes = {row["path"]: row["sha256"] for row in before["files"]}
    expected = {name: source_hashes[asset.source] for name, asset in assets.items() if asset.source}
    programs = ui_binaries(root)
    tools = observe_tools(root, programs, release=release)
    environment = {**os.environ, "RUSTC": str(programs["rustc"]), "AI_TUTOR_BUILD_CARGO": str(programs["cargo"])}
    cargo = [str(programs["cargo"])]
    if os.name == "nt":
        cargo = ["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass",
                 "-File", str(root / "scripts/build-rust.ps1")]
    with tempfile.TemporaryDirectory(dir=work_parent, prefix="." + output.name + ".build-") as temp:
        # Cargo releases its target lock before wasm-bindgen reads the result.
        # The private target directory keeps concurrent builds' inputs distinct.
        target = Path(temp) / "cargo"
        arguments = ["build", "--locked", "-p", "tutor-ui", "--target-dir", str(target),
                     "--target", "wasm32-unknown-unknown", "--release"]
        if release and (record := environment.get("AI_TUTOR_UI_COMPILE_ARGUMENTS")):
            # The candidate orchestrator compares this launch to the independent
            # Windows Job receipt. Absolute paths live only in its private stage.
            record = Path(record)
            checked_path(record.parent, directory=True)
            with record.open("x", encoding="ascii") as stream:
                json.dump({"arguments": arguments}, stream)
        subprocess.run(cargo + arguments, cwd=root, check=True, env=environment)
        wasm = checked_path(target / "wasm32-unknown-unknown/release/tutor-ui.wasm")
        stage = Path(temp) / "dist"
        (stage / "assets").mkdir(parents=True)
        subprocess.run([str(programs["wasm_bindgen"]), "--target", "web", "--no-typescript", "--out-dir", str(stage / "assets"),
                        "--out-name", "tutor_ui", str(wasm)], cwd=root, check=True)
        collect_files(stage, {name: asset for name, asset in assets.items() if not asset.source})
        for name in expected:
            destination = stage / name
            destination.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(root / assets[name].source, destination)
        files = collect_files(stage, assets)
        if asset_contract(root, stage) != assets:
            raise ArtifactError("asset inventory changed during the UI build")
        for name, digest in expected.items():
            check_hash(name, digest, files[name])
        after = capture_snapshot(root, require_clean=release, staging=Path(temp))
        check_unchanged(before, after)
        if observe_tools(root, ui_binaries(root), release=release) != tools:
            raise ArtifactError("selected tools changed during the UI build")
        manifest = {"schema_version": 2, "git": before["git"], "wasm_bindgen_version": BINDGEN_VERSION,
                    "files": files, "build_mode": "release" if release else "development",
                    "source_inputs": before, "tools": tools}
        (stage / BUILD_MANIFEST).write_bytes((json.dumps(manifest, separators=(",", ":")) + "\n").encode("ascii"))
        publish(stage, output)
    return {"output": str(output), "files": len(files)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--release", action="store_true", help="require clean, content-identified Git inputs for release evidence")
    args = parser.parse_args()
    try:
        print(json.dumps(build(ROOT, args.output, release=args.release)))
    except (ArtifactError, OSError, subprocess.SubprocessError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
