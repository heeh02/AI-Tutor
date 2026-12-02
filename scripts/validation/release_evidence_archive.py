"""Seal private acceptance originals locally and replay their audited conclusion.

This module never uploads files or reruns product/model/device operations. Keep
the archive directory private and retain its manifest digest independently.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import sys

from release_acceptance import audit_run, load_freeze, new_file
from release_artifacts import checked_path, hash_file, read_json
from release_evidence import public_index


MAX_FILES = 12000
MAX_FILE_BYTES = 128 * 1024 * 1024
MAX_TOTAL_BYTES = 1024 * 1024 * 1024
MAX_MANIFEST_BYTES = 8 * 1024 * 1024
IDENTITY = ("source_sha", "candidate_manifest_sha256", "build_report_sha256",
            "freeze_sha256", "run_sha256", "index_sha256", "run_id")


class ArchiveError(ValueError):
    pass


def require(condition, message):
    if not condition:
        raise ArchiveError(message)


def pin(value, length=64):
    return isinstance(value, str) and re.fullmatch("[0-9a-f]{%d}" % length, value) is not None


def relative_name(value):
    require(isinstance(value, str) and value and len(value) <= 1024, "Invalid archive path")
    path = PurePosixPath(value)
    require(not path.is_absolute() and path.as_posix() == value, "Noncanonical archive path")
    for part in path.parts:
        require(part not in (".", "..") and not part.endswith((".", " "))
                and not any(ord(c) < 32 or c in '\\:*?"<>|' for c in part)
                and re.fullmatch(r"CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9]", part.split(".")[0], re.I) is None,
                "Archive path is not portable")
    return value


def regular(info):
    return stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT


def signature(info):
    return (info.st_dev, info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns,
            info.st_mode, info.st_nlink, getattr(info, "st_file_attributes", 0))


def file_record(path, destination=None, *, expected_parent=None):
    """Read a bounded regular file; copy exact bytes without following links."""
    checked_path(path.parent, directory=True)
    before = path.lstat()
    require(regular(before) and before.st_nlink == 1 and before.st_size <= MAX_FILE_BYTES,
            "Archive requires bounded ordinary files without hard links")
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
    digest, size = hashlib.sha256(), 0
    with os.fdopen(os.open(path, flags), "rb") as source:
        opened = os.fstat(source.fileno())
        # CPython 3.12 on Windows exposes creation time through path lstat's
        # ctime, but change time through descriptor fstat's ctime. Compare the
        # shared identity/content fields here, then retain each API's complete
        # before/after signature (including ctime) below.
        require(regular(opened) and opened.st_nlink == 1 and os.path.samestat(opened, before)
                and opened.st_size == before.st_size and opened.st_mtime_ns == before.st_mtime_ns
                and (sys.platform == "win32" or opened.st_ctime_ns == before.st_ctime_ns),
                "File changed before opening")
        sink, parent_fd, destination_parent = None, None, None
        try:
            if destination is not None:
                destination_parent = checked_path(destination.parent, directory=True).stat()
                require(expected_parent is None or os.path.samestat(expected_parent, destination_parent),
                        "Destination directory ownership changed")
                target_flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0) | getattr(os, "O_NOFOLLOW", 0)
                if os.open in os.supports_dir_fd:
                    parent_fd = os.open(destination.parent, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) |
                                        getattr(os, "O_NOFOLLOW", 0))
                    require(os.path.samestat(destination_parent, os.fstat(parent_fd)), "Destination directory changed before opening")
                    target_fd = os.open(destination.name, target_flags, 0o600, dir_fd=parent_fd)
                else:
                    target_fd = os.open(destination, target_flags, 0o600)
                sink = os.fdopen(target_fd, "wb")
            for chunk in iter(lambda: source.read(1024 * 1024), b""):
                size += len(chunk)
                require(size <= MAX_FILE_BYTES, "File grew beyond archive limit")
                digest.update(chunk)
                if sink is not None:
                    sink.write(chunk)
            if sink is not None:
                sink.flush()
                os.fsync(sink.fileno())
                require(os.path.samestat(destination_parent, checked_path(destination.parent, directory=True).stat()),
                        "Destination directory changed while copying")
            require(signature(os.fstat(source.fileno())) == signature(opened)
                    and signature(path.lstat()) == signature(before) and size == before.st_size,
                    "File changed while reading")
        finally:
            try:
                if sink is not None:
                    sink.close()
            finally:
                if parent_fd is not None:
                    os.close(parent_fd)
    return {"bytes": size, "sha256": digest.hexdigest()}


def inventory(root):
    root = checked_path(root, directory=True)
    files, directories, names, total = {}, [], set(), 0
    pending = [root]
    while pending:
        parent = pending.pop()
        checked_path(parent, directory=True)
        for entry in sorted(parent.iterdir(), key=lambda p: p.name):
            name = relative_name(entry.relative_to(root).as_posix())
            require(name.casefold() not in names, "Case-insensitive archive path collision")
            names.add(name.casefold())
            require(len(names) <= MAX_FILES * 2, "Too many archive entries")
            info = entry.lstat()
            require(not stat.S_ISLNK(info.st_mode)
                    and not getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT,
                    "Archive contains a link or reparse point")
            if stat.S_ISDIR(info.st_mode):
                directories.append(name)
                pending.append(entry)
            else:
                require(len(files) < MAX_FILES, "Too many archive files")
                files[name] = file_record(entry)
                total += files[name]["bytes"]
                require(total <= MAX_TOTAL_BYTES, "Archive exceeds total byte limit")
    return {"directories": sorted(directories), "files": dict(sorted(files.items())), "total_bytes": total}


def audited_batch(batch, freeze_pin, run_pin, locations=None):
    """Reuse the actual frozen assertions; never trust a public PASS alone."""
    batch = checked_path(batch, directory=True).resolve(strict=True)
    require(pin(freeze_pin) and pin(run_pin), "Independent freeze and run pins are required")
    frozen, freeze_pin = load_freeze(batch/"private/freeze.json", freeze_pin, locations=locations)
    summary = audit_run(batch/"private/run", frozen, freeze_pin, run_pin)
    require(not summary["integrity_errors"], "Original evidence failed independent audit")
    projected = public_index(batch/"private/run", frozen, summary)
    stored, index_pin = read_json(batch/"public/index.json")
    require(stored == projected, "Retained public index differs from the original assertions")
    status, _ = read_json(batch/"public/status.json")
    require(status.get("kind") == "release_ci_batch" and type(status.get("schema_version")) is int
            and status["schema_version"] == 1 and status.get("catalog") in ("central", "simulation")
            and type(status.get("case_count")) is int
            and status["case_count"] == len(frozen["case_order"]) == (31 if status["catalog"] == "central" else 6)
            and type(status.get("exit_code")) is int
            and all(status.get(k) == summary[k] for k in
                    ("source_sha", "candidate_manifest_sha256", "freeze_sha256", "run_sha256", "counts", "exit_code", "outcome"))
            and status.get("index_sha256") == index_pin
            and status.get("build_report_sha256") == frozen["native_provenance"].get("sha256"),
            "Batch identity or conclusion differs from its originals")
    decisions = {}
    expected_public = {"index.json", "status.json"}
    if status["catalog"] == "central":
        import release_admission
        from release_ci_batch import POLICIES, public_admission
        from release_evidence import timestamp
        root = Path(frozen["paths"]["root"])
        program = root/"scripts/validation/release_admission.py"
        canonical_path = root/"scripts/validation/release_cases_v1.json"
        # Replay the exact policy and canonical catalog committed with this source.
        require(hash_file(program) == hash_file(Path(release_admission.__file__)), "Use the frozen admission implementation")
        for relative, path in (("scripts/validation/release_admission.py", program),
                               ("scripts/validation/release_cases_v1.json", canonical_path)):
            committed = subprocess.check_output(["git", "--no-replace-objects", "-C", str(root), "show",
                                                  frozen["source_sha"]+":"+relative], stderr=subprocess.PIPE)
            require(committed == path.read_bytes(), "Admission input differs from its committed bytes")
        canonical, catalog_pin = read_json(canonical_path, frozen["catalog_sha256"])
        for policy in POLICIES:
            name = policy+".json"
            expected_public.add(name)
            original, decision_pin = read_json(batch/"private"/name)
            evaluated = release_admission.evaluate(frozen, summary, policy, frozen["source_sha"], canonical)
            timestamp(original["evaluated_at"])
            evaluated["evaluated_at"] = original["evaluated_at"]
            evaluated.update(decision_program_sha256=hash_file(program), canonical_catalog_git_blob_sha256=catalog_pin)
            require(original == evaluated, "Original admission differs from the frozen policy and assertions")
            projected_decision = public_admission(original, decision_pin, evaluated["exit_code"], policy, projected, program)
            require(read_json(batch/"public"/name)[0] == projected_decision, "Public admission differs from its original")
            decisions[policy] = evaluated["decision"]
    require(status.get("decisions") == decisions
            and {p.name for p in (batch/"public").iterdir()} == expected_public,
            "Batch decisions or public file closure differ from the audited policies")
    identity = {k: status[k] for k in IDENTITY if k != "run_id"}
    identity["run_id"] = summary["run_id"]
    summary = {**summary, "decisions": decisions}
    return identity, summary


def create(batch, freeze_pin, run_pin, output):
    batch = checked_path(batch, directory=True).resolve(strict=True)
    requested = Path(os.path.abspath(output))
    output = checked_path(requested.parent, directory=True).resolve(strict=True)/requested.name
    require(not output.is_relative_to(batch) and not batch.is_relative_to(output), "Archive overlaps its input")
    identity, original_summary = audited_batch(batch, freeze_pin, run_pin)
    before = inventory(batch)
    output.mkdir(mode=0o700)  # Exclusive; interrupted copies never acquire archive.json.
    payload = output/"payload"
    payload.mkdir(mode=0o700)
    directory_ids = {"": payload.stat()}
    for name in sorted(before["directories"], key=lambda n: (n.count("/"), n)):
        (payload/name).mkdir(mode=0o700)
        directory_ids[name] = (payload/name).stat()
    for name, expected in before["files"].items():
        parent_name = PurePosixPath(name).parent.as_posix()
        require(file_record(batch/name, payload/name, expected_parent=directory_ids["" if parent_name == "." else parent_name]) == expected,
                "Source changed during retention")
    require(inventory(batch) == before and inventory(payload) == before, "Retention did not preserve exact originals")
    require(audited_batch(batch, freeze_pin, run_pin) == (identity, original_summary), "Batch identity changed during retention")
    require(audited_batch(payload, freeze_pin, run_pin) == (identity, original_summary),
            "Copied originals did not reproduce the source assertions and policies")
    manifest = {"schema_version": 1, "kind": "private_release_evidence_archive", "visibility": "private",
                "identity": identity, **before}
    new_file(output/"archive.json", manifest)
    archive_pin = file_record(output/"archive.json")["sha256"]
    verify(output, archive_pin)
    return {"schema_version": 1, "kind": "private_evidence_retention_receipt", "visibility": "private",
            "archive_sha256": archive_pin, "file_count": len(before["files"]), "total_bytes": before["total_bytes"],
            **identity}


def verify(archive, archive_pin):
    archive = checked_path(archive, directory=True).resolve(strict=True)
    require(pin(archive_pin), "Independent archive manifest pin is required")
    require({p.name for p in archive.iterdir()} == {"archive.json", "payload"}, "Incomplete or extended archive root")
    record = file_record(archive/"archive.json")
    require(record["bytes"] <= MAX_MANIFEST_BYTES and record["sha256"] == archive_pin, "Archive manifest pin mismatch")
    manifest, _ = read_json(archive/"archive.json", archive_pin)
    require(set(manifest) == {"schema_version", "kind", "visibility", "identity", "directories", "files", "total_bytes"}
            and type(manifest["schema_version"]) is int and manifest["schema_version"] == 1
            and manifest["kind"] == "private_release_evidence_archive" and manifest["visibility"] == "private",
            "Unknown archive schema")
    identity = manifest["identity"]
    require(isinstance(identity, dict) and set(identity) == set(IDENTITY)
            and all(pin(v, 40 if k == "source_sha" else 32 if k == "run_id" else 64) for k, v in identity.items()),
            "Invalid archive identity")
    observed = inventory(archive/"payload")
    require(type(manifest["total_bytes"]) is int
            and all(manifest[k] == observed[k] for k in observed), "Archive inventory or file digest mismatch")
    require(all(type(r.get("bytes")) is int and set(r) == {"bytes", "sha256"} for r in manifest["files"].values()),
            "Invalid archive file record")
    require(file_record(archive/"archive.json") == record
            and {p.name for p in archive.iterdir()} == {"archive.json", "payload"}, "Archive changed during verification")
    return manifest


def replay(archive, archive_pin, locations=None):
    archive = checked_path(archive, directory=True).resolve(strict=True)
    manifest = verify(archive, archive_pin)
    identity, summary = audited_batch(archive/"payload", manifest["identity"]["freeze_sha256"],
                                      manifest["identity"]["run_sha256"], locations=locations)
    require(identity == manifest["identity"], "Replayed batch identifies another candidate")
    require(verify(archive, archive_pin) == manifest, "Archive changed while replaying")
    return {"schema_version": 1, "kind": "retained_evidence_replay", "verification": "MATCHED",
            "archive_sha256": archive_pin, **identity,
            **{k: summary[k] for k in ("counts", "outcome", "exit_code", "decisions")}}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="operation", required=True)
    seal = commands.add_parser("create", help="copy private originals into a new controlled local directory")
    seal.add_argument("--batch", type=Path, required=True)
    seal.add_argument("--freeze-sha256", required=True)
    seal.add_argument("--run-sha256", required=True)
    seal.add_argument("--output", type=Path, required=True)
    check = commands.add_parser("verify", help="verify exact retained bytes; this is not product acceptance")
    review = commands.add_parser("replay", help="reopen original assertions without executing the product")
    for command in (check, review):
        command.add_argument("--archive", type=Path, required=True)
        command.add_argument("--archive-sha256", required=True)
    review.add_argument("--at", action="append", default=[], metavar="KEY=PATH")
    review.add_argument("--output", type=Path)
    try:
        args = parser.parse_args(argv)
    except SystemExit as exc:
        return 3 if exc.code == 2 else exc.code
    try:
        if args.operation == "create":
            result = create(args.batch, args.freeze_sha256, args.run_sha256, args.output)
        elif args.operation == "verify":
            manifest = verify(args.archive, args.archive_sha256)
            result = {"schema_version": 1, "kind": "private_evidence_byte_verification", "verification": "MATCHED",
                      "archive_sha256": args.archive_sha256, "file_count": len(manifest["files"])}
        else:
            locations = {}
            for item in args.at:
                key, separator, value = item.partition("=")
                require(separator and key and value and key not in locations, "Invalid or duplicate relocation binding")
                locations[key] = value
            if args.output:
                requested = Path(os.path.abspath(args.output))
                output = checked_path(requested.parent, directory=True).resolve(strict=True)/requested.name
                retained_root = checked_path(args.archive, directory=True).resolve(strict=True)
                require(not output.is_relative_to(retained_root), "Replay output overlaps retained originals")
                require(not output.exists(), "Replay output already exists")
            result = replay(args.archive, args.archive_sha256, locations)
            if args.output:
                new_file(output, result)
        print(json.dumps(result, sort_keys=True))
        return result.get("exit_code", 0)
    except (OSError, ValueError, KeyError, TypeError, AttributeError, IndexError, subprocess.SubprocessError):
        # Private filenames, raw failures and machine paths must not enter public CI logs.
        print("Private evidence retention/replay could not verify the required originals.", file=sys.stderr)
        return 3


if __name__ == "__main__":
    sys.exit(main())
