#!/usr/bin/env python3
"""Export a committed PICO client and its hash-pinned companion model to a new Gradle root."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import subprocess
import tempfile


EXPORTER_VERSION = 1
EXPORTER_PATH = "scripts/export_pico_release.py"
PIN_PATH = "models/companion/whale-child.json"
PROJECT_PREFIX = "apps/pico/"
MODEL_FILE = "whale-child.glb"
MODEL_DIRECTORY = "app/src/main/assets/companion/"
PROVENANCE = "release-provenance.json"


def git(repo, *args):
    result = subprocess.run(["git", "-C", repo, *args], capture_output=True)
    if result.returncode:
        raise ValueError(result.stderr.decode(errors="replace").strip())
    return result.stdout


def digest(data):
    return hashlib.sha256(data).hexdigest()


def project_file(path):
    """Keep build inputs, notices and usage instructions. Fail on unexpected tracked files."""
    parts = PurePosixPath(path).parts
    if any(part.lower() in {".git", "..", "build", "local.properties", ".env"} for part in parts):
        return False
    if path in {
        ".gitignore", "README.md", "THIRD_PARTY.md", "LICENSE-Apache-2.0.txt",
        "gradlew", "gradlew.bat", "build.gradle.kts", "settings.gradle.kts", "gradle.properties",
        "gradle/wrapper/gradle-wrapper.jar", "gradle/wrapper/gradle-wrapper.properties",
        "app/build.gradle.kts",
    }:
        return True
    return (parts[:3] == ("app", "src", "main")
            and not any(part.startswith(".") for part in parts)
            and Path(path).suffix.lower() in {".xml", ".kt", ".java", ".glsl", ".webp", ".png"})


def export(repo, ref, assets, destination):
    commit = git(repo, "rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode().strip()
    exporter = git(repo, "show", f"{commit}:{EXPORTER_PATH}")
    if exporter != Path(__file__).read_bytes():
        raise ValueError(f"run the exporter from source commit {commit}")
    if os.path.lexists(destination):
        raise ValueError(f"output already exists: {destination}")

    spec_bytes = git(repo, "show", f"{commit}:{PIN_PATH}")
    spec = json.loads(spec_bytes)
    if spec["file"] != "models/companion/" + MODEL_FILE:
        raise ValueError(f"{PIN_PATH} does not describe the expected application model")
    asset_path = assets / MODEL_FILE
    data = asset_path.read_bytes()
    if digest(data) != spec["file_sha256"]:
        raise ValueError(f"companion SHA-256 mismatch: {asset_path}")

    destination.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=destination.parent, prefix=".pico-export-") as temp:
        stage = Path(temp) / "project"
        stage.mkdir()
        files = {}

        def add(path, content, mode="100644"):
            target = stage / path
            target.parent.mkdir(parents=True, exist_ok=True)
            with target.open("xb") as output:
                output.write(content)
            target.chmod(0o755 if mode == "100755" else 0o644)
            files[path] = {"mode": mode, "sha256": digest(content)}

        listing = git(repo, "ls-tree", "-rz", commit, "--", PROJECT_PREFIX)
        for entry in listing.split(b"\0"):
            if not entry:
                continue
            header, name = entry.decode().split("\t", 1)
            mode, kind, oid = header.split()
            path = name.removeprefix(PROJECT_PREFIX)
            if mode not in {"100644", "100755"} or kind != "blob" or not project_file(path):
                raise ValueError(f"unexpected Gradle delivery input: {name}")
            add(path, git(repo, "cat-file", "blob", oid), mode)

        add("LICENSE", git(repo, "show", f"{commit}:LICENSE"))
        add(MODEL_DIRECTORY + MODEL_FILE, data)
        add(MODEL_DIRECTORY + "ATTRIBUTION.md",
            git(repo, "show", f"{commit}:models/companion/ATTRIBUTION.md"))
        manifest = {
            "source_commit": commit,
            "source_directory": PROJECT_PREFIX.rstrip("/"),
            "exporter": {"path": EXPORTER_PATH, "version": EXPORTER_VERSION, "sha256": digest(exporter)},
            "model_pin": {"path": PIN_PATH, "sha256": digest(spec_bytes)},
            "files": files,
        }
        (stage / PROVENANCE).write_bytes(
            (json.dumps(manifest, indent=2, sort_keys=True, ensure_ascii=False) + "\n").encode()
        )
        stage.rename(destination)
    return commit


def main():
    repo = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path, help="new delivery directory")
    parser.add_argument("--source", default="HEAD", help="source Git commit or ref (default HEAD)")
    parser.add_argument("--assets", type=Path, default=repo / "models/companion",
                        help="directory containing the prepared, pinned whale-child.glb")
    args = parser.parse_args()
    try:
        commit = export(repo, args.source, args.assets, args.destination)
    except (OSError, ValueError, KeyError) as error:
        parser.exit(1, f"PICO export failed: {error}\n")
    print(f"Exported {commit} to {args.destination}")


if __name__ == "__main__":
    main()
