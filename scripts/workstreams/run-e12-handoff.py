#!/usr/bin/env python3
"""Validate both E handoff patches against one archived Git commit without changing the checkout."""

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path, PurePosixPath, PureWindowsPath
import re
import shutil
import subprocess
import sys
import tarfile
import time


ROOT = Path(__file__).resolve().parents[2]
PATCHES = (
    ("scripts/workstreams/e12-route-integration.patch", "rust/ai-tutor/src/server.rs"),
    ("scripts/workstreams/e12-recording-binding.patch", "rust/ai-tutor/src/recording.rs"),
)
SUBMISSIONS = "server::activity_history::submissions::tests"
RECORDING = "server::recording::tests::v2_recording_ticket"
TESTS = (
    ("workstation", SUBMISSIONS, ["--include-ignored", "--test-threads=1"], {
        f"{SUBMISSIONS}::e12_handoff_http_unread_success_recovers_without_another_send",
        f"{SUBMISSIONS}::e12_handoff_http_question_versions_and_receipt_access_are_explicit",
        f"{SUBMISSIONS}::v2_answer_replay_and_question_history_never_request_teaching",
        f"{SUBMISSIONS}::v2_concurrent_retry_recovers_one_commit_and_one_teaching_task",
        f"{SUBMISSIONS}::v2_forget_receipt_replay_does_not_cancel_new_owner_or_restore_old_text",
        f"{SUBMISSIONS}::v2_post_handoff_failure_is_unknown_and_replay_does_not_resend",
        f"{SUBMISSIONS}::v2_preflight_and_untrusted_recording_do_not_cancel_current_work",
        f"{SUBMISSIONS}::v2_setup_failure_rolls_back_source_receipt_and_queue_before_model",
    }),
    ("recording", RECORDING, ["--test-threads=1"], {
        RECORDING + "_saves_one_answer_and_replays_after_consumption",
        RECORDING + "_rejects_a_rewritten_legacy_instance_in_the_same_generation",
    }),
)
SUMMARY = re.compile(
    r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; "
    r"(\d+) measured; (\d+) filtered out;"
)
TEST_LINE = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)(?:, .*)?$")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def time_utc():
    return datetime.now(timezone.utc).isoformat()


def reserve_output(path):
    if path.is_symlink():
        raise ValueError("The output directory cannot be a symlink")
    path.mkdir(parents=True, exist_ok=True)
    if not path.is_dir() or any(path.iterdir()):
        raise ValueError("The output directory must be new or empty")
    # Exclusive creation handles two callers observing the same empty directory.
    (path / "manifest.json").touch(exist_ok=False)
    (path / "logs").mkdir()
    return path.resolve()


def save_manifest(output, manifest):
    temp = output / "manifest.tmp"
    temp.write_text(json.dumps(manifest, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    temp.replace(output / "manifest.json")


def run(output, manifest, name, argv, cwd, env):
    log = output / "logs" / f"{name}.log"
    row = {"name": name, "argv": argv, "cwd": str(cwd), "log": log.relative_to(output).as_posix(),
           "started_at": time_utc(), "exit_code": None}
    manifest["commands"].append(row)
    save_manifest(output, manifest)
    start = time.monotonic()
    with log.open("xb") as stream:
        try:
            row["exit_code"] = subprocess.run(
                argv, cwd=cwd, env=env, stdout=stream, stderr=subprocess.STDOUT, check=False,
            ).returncode
        except OSError as error:
            row["launch_error"] = str(error)
            stream.write((str(error) + "\n").encode("utf-8"))
    row["elapsed_seconds"] = round(time.monotonic() - start, 3)
    row["log_sha256"] = sha256(log)
    save_manifest(output, manifest)
    return row


def require_command(row):
    if row["exit_code"] != 0:
        raise ValueError(f"{row['name']} did not succeed; see {row['log']}")


def resolve_git(output, manifest, name, expression, repo, env):
    row = run(output, manifest, name,
              ["git", "rev-parse", "--verify", "--end-of-options", expression], repo, env)
    require_command(row)
    value = (output / row["log"]).read_text(encoding="ascii").strip()
    if not re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", value):
        raise ValueError(f"{name} did not return an exact Git object ID")
    return value


def extract_archive(archive, source):
    source.mkdir()
    files = 0
    with tarfile.open(archive, "r:") as tar:
        for entry in tar:
            path = PurePosixPath(entry.name)
            if (not path.parts or path.is_absolute() or ".." in path.parts or "\\" in entry.name
                    or any(part.lower() == ".git" or PureWindowsPath(part).drive for part in path.parts)):
                raise ValueError(f"Unsafe archive path {entry.name!r}")
            target = source.joinpath(*path.parts)
            if not target.resolve().is_relative_to(source):
                raise ValueError(f"Archive path escapes source: {entry.name!r}")
            if entry.isdir():
                target.mkdir(parents=True, exist_ok=True)
            elif entry.isfile():
                target.parent.mkdir(parents=True, exist_ok=True)
                with tar.extractfile(entry) as data, target.open("xb") as dest:
                    shutil.copyfileobj(data, dest)
                target.chmod(0o755 if entry.mode & 0o111 else 0o644)
                files += 1
            else:
                raise ValueError(f"Unsupported archive member {entry.name!r}; expected regular file or directory")
    return files


def check_patch_target(patch, target_file):
    # The two owner handoffs use ordinary unified diffs with one existing Rust file.
    # Reject extra headers, renames and binary changes before invoking git apply.
    lines = patch.read_bytes().splitlines()
    target = target_file.encode("ascii")
    if lines[:2] != [b"--- a/" + target, b"+++ b/" + target] or len(lines) < 3:
        raise ValueError(f"{patch.name} must only update {target_file}")
    for line in lines[2:]:
        if line.startswith((b"--- ", b"+++ ")) or not line.startswith(
            (b"@@ ", b" ", b"+", b"-", b"\\ No newline at end of file")
        ):
            raise ValueError(f"{patch.name} contains another file or unsupported patch metadata")


def source_fingerprint(source):
    digest = hashlib.sha256()
    files = 0
    for path in sorted(source.rglob("*")):
        if path.is_symlink():
            raise ValueError(f"Unexpected symlink in handoff source: {path.relative_to(source)}")
        if path.is_dir():
            continue
        if not path.is_file():
            raise ValueError(f"Unexpected special file in handoff source: {path.relative_to(source)}")
        # NUL delimiters also disambiguate filenames containing tabs or newlines.
        digest.update(os.fsencode(path.relative_to(source).as_posix()) + b"\0")
        digest.update(b"x\0" if path.stat().st_mode & 0o111 else b"f\0")
        digest.update(bytes.fromhex(sha256(path)))
        files += 1
    return {"sha256": digest.hexdigest(), "files": files}


def check_tests(log, exit_code, test_filter, required):
    rows = {}
    summaries = []
    duplicates = []
    with log.open(encoding="utf-8", errors="replace") as stream:
        for line in stream:
            line = line.rstrip("\r\n")
            match = TEST_LINE.fullmatch(line)
            if match:
                name, status = match.groups()
                if name in rows:
                    duplicates.append(name)
                rows[name] = status
            summary = SUMMARY.match(line)
            if summary:
                outcome, *counts = summary.groups()
                summaries.append({"outcome": outcome, **dict(zip(
                    ("passed", "failed", "ignored", "measured", "filtered_out"), map(int, counts)
                ))})
    counts = summaries[0] if len(summaries) == 1 else {}
    missing = sorted(required.difference(name for name, outcome in rows.items() if outcome == "ok"))
    passed = (exit_code == 0 and counts.get("outcome") == "ok" and counts.get("passed", 0) > 0
              and counts.get("passed") == len(rows) and not counts.get("failed") and not counts.get("ignored")
              and not duplicates and not missing and all(name.startswith(test_filter) and status == "ok"
                                                       for name, status in rows.items()))
    return {"status": "PASS" if passed else "FAIL", "summary": counts, "summary_records": len(summaries),
            "named_tests": rows, "missing_required": missing, "duplicate_names": duplicates}


def validate(args, output):
    repo = args.repo.resolve()
    source = output / "source"
    archive = output / "source.tar"
    env = os.environ.copy()
    # An inherited worktree/index override could redirect git apply out of the extracted source.
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR", "GIT_CEILING_DIRECTORIES"):
        env.pop(key, None)
    configured_target = env.get("CARGO_TARGET_DIR")
    target = Path(configured_target).expanduser().resolve() if configured_target else output / "target"
    env["CARGO_TARGET_DIR"] = str(target)
    manifest = {"schema_version": 1, "status": "PREPARING", "started_at": time_utc(),
                "revision": args.revision, "repository": str(repo), "source": "source", "archive": "source.tar",
                "prepare_only": args.prepare_only, "cargo_target_dir": str(target), "patches": [], "commands": [],
                "tools": {"python": {"path": sys.executable, "version": sys.version}},
                "tests": {name: {"status": "NOT_RUN", "filter": test_filter}
                          for name, test_filter, _, _ in TESTS}}
    try:
        for name, executable in (("git", "git"), ("cargo", "cargo"), ("rustc", env.get("RUSTC") or "rustc")):
            row = run(output, manifest, f"version-{name}", [executable, "--version"], repo, env)
            version = (output / row["log"]).read_text(encoding="utf-8", errors="replace").strip()
            manifest["tools"][name] = {"path": shutil.which(executable, path=env.get("PATH")),
                                       "version": version if row["exit_code"] == 0 else None,
                                       "exit_code": row["exit_code"]}
        commit = resolve_git(output, manifest, "resolve-commit", args.revision + "^{commit}", repo, env)
        manifest["commit"] = commit
        manifest["tree"] = resolve_git(output, manifest, "resolve-tree", commit + "^{tree}", repo, env)
        require_command(run(output, manifest, "archive",
                            ["git", "archive", "--format=tar", "--output", str(archive), commit], repo, env))
        manifest["archive_sha256"] = sha256(archive)
        manifest["archive_files"] = extract_archive(archive, source)
        manifest["cargo_lock_sha256"] = sha256(source / "Cargo.lock")
        # The archive has no .git. Stop discovery at the isolated root even if the chosen output
        # happens to sit in a different checkout. git apply can check/apply stand-alone patches.
        env["GIT_CEILING_DIRECTORIES"] = str(output)
        for rel, target_file in PATCHES:
            patch = source / rel
            name = patch.stem
            record = {"file": rel, "sha256": sha256(patch), "target": target_file,
                      "before_sha256": sha256(source / target_file)}
            manifest["patches"].append(record)
            check_patch_target(patch, target_file)
            for label, options in (("check", ["--check"]), ("apply", [])):
                command = ["git", "apply", "--whitespace=nowarn", f"--include={target_file}", *options, str(patch)]
                require_command(run(output, manifest, f"{name}-{label}", command, source, env))
            record["after_sha256"] = sha256(source / target_file)
            if record["after_sha256"] == record["before_sha256"]:
                raise ValueError(f"Patch did not change its target {target_file}")
        manifest["source_inputs_before"] = source_fingerprint(source)
        if args.prepare_only:
            manifest["status"] = "PREPARED"
        else:
            manifest["status"] = "TESTING"
            for name, test_filter, options, required in TESTS:
                argv = ["cargo", "test", "--offline", "--locked", "-p", "ai-tutor", "--lib", test_filter, "--", *options]
                row = run(output, manifest, name, argv, source, env)
                report = check_tests(output / row["log"], row["exit_code"], test_filter, required)
                manifest["tests"][name].update(report, log=row["log"], exit_code=row["exit_code"])
                save_manifest(output, manifest)
            if sha256(source / "Cargo.lock") != manifest["cargo_lock_sha256"]:
                raise ValueError("The archived Cargo.lock changed during validation")
            manifest["status"] = "PASS" if all(row["status"] == "PASS" for row in manifest["tests"].values()) else "FAIL"
        manifest["source_inputs_after"] = source_fingerprint(source)
        if manifest["source_inputs_after"] != manifest["source_inputs_before"]:
            raise ValueError("The isolated source inputs changed during validation")
    except (OSError, ValueError, tarfile.TarError) as error:
        manifest.update(status="FAIL", error=str(error))
    finally:
        manifest["finished_at"] = time_utc()
        save_manifest(output, manifest)
    print(f"{manifest['status']} {output / 'manifest.json'}")
    if manifest.get("error"):
        print(manifest["error"], file=sys.stderr)
    return 0 if manifest["status"] in ("PASS", "PREPARED") else 1


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=ROOT, help="Git checkout to archive")
    parser.add_argument("--revision", default="HEAD", help="Commit or ref to resolve once")
    parser.add_argument("--output", type=Path, required=True, help="New or empty directory retained with the manifest and logs")
    parser.add_argument("--prepare-only", action="store_true", help="Archive and check/apply both patches without running Cargo")
    args = parser.parse_args()
    try:
        output = reserve_output(args.output)
    except (OSError, ValueError) as error:
        parser.exit(2, f"{error}\n")
    return validate(args, output)


if __name__ == "__main__":
    sys.exit(main())
