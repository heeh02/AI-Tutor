#!/usr/bin/env python3
"""Manage ordinary teaching fallback using the local workstation operator account."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import re
import sys
import stat
import tempfile
import time
import uuid

VERSION = "teaching_fallback_permission_v1"
PURPOSE = "ordinary_teaching_omni_to_deepseek"
IDENTIFIER = re.compile(r"[A-Za-z0-9_.-]{1,128}")
MAX_BYTES = 32 * 1024


def integer(value, maximum):
    return type(value) is int and 0 < value <= maximum


def validate(doc):
    fields = {"version", "purpose", "revision", "grants"}
    if not isinstance(doc, dict) or set(doc) not in (fields, fields | {"operator_events"}):
        raise ValueError("invalid_document")
    if (doc["version"] != VERSION or doc["purpose"] != PURPOSE
            or not integer(doc["revision"], 2**64 - 1)
            or not isinstance(doc["grants"], list) or len(doc["grants"]) > 32):
        raise ValueError("invalid_document")
    events = doc.get("operator_events", [])
    if not isinstance(events, list) or len(events) > 16:
        raise ValueError("invalid_operator_events")
    previous = 0
    for event in events:
        event_fields = {"revision", "at_unix_ms", "kind", "affected_grants"}
        if not isinstance(event, dict) or set(event) not in (event_fields, event_fields | {"grant_id"}):
            raise ValueError("invalid_operator_event")
        if not integer(event["revision"], doc["revision"]) or event["revision"] <= previous or not integer(event["at_unix_ms"], 2**63 - 1):
            raise ValueError("invalid_operator_event")
        affected = event["affected_grants"]
        if type(affected) is not int or not 0 <= affected <= 32:
            raise ValueError("invalid_operator_event")
        if event["kind"] == "clear":
            if event.get("grant_id") is not None:
                raise ValueError("invalid_operator_event")
        elif event["kind"] not in {"grant", "revoke"} or affected != 1 or uuid.UUID(event.get("grant_id")).int == 0:
            raise ValueError("invalid_operator_event")
        previous = event["revision"]
    if events and previous != doc["revision"]:
        raise ValueError("invalid_operator_event_revision")
    ids, scopes = set(), set()
    for grant in doc["grants"]:
        if not isinstance(grant, dict) or set(grant) != {"grant_id", "scope", "expires_at_unix_ms"}:
            raise ValueError("invalid_grant")
        guid = uuid.UUID(grant["grant_id"])
        if guid.int == 0 or guid in ids or not integer(grant["expires_at_unix_ms"], 2**63 - 1):
            raise ValueError("invalid_grant")
        scope = grant["scope"]
        fields = {"kind", "namespace", "learner_id", "session_id"}
        if not isinstance(scope, dict) or scope.get("kind") not in {"session", "request"}:
            raise ValueError("invalid_scope")
        if scope["kind"] == "request":
            fields |= {"request_id", "generation"}
            if not integer(scope.get("generation"), 2**64 - 1):
                raise ValueError("invalid_generation")
        if set(scope) != fields or scope["namespace"] not in {"real", "simulator"}:
            raise ValueError("invalid_scope")
        for key in fields & {"learner_id", "session_id", "request_id"}:
            if not isinstance(scope[key], str) or not IDENTIFIER.fullmatch(scope[key]):
                raise ValueError("invalid_scope_identifier")
        scope_key = tuple(sorted(scope.items()))
        if scope_key in scopes:
            raise ValueError("duplicate_scope")
        ids.add(guid)
        scopes.add(scope_key)


def unique_fields(fields):
    obj = {}
    for key, value in fields:
        if key in obj:
            raise ValueError("duplicate_field")
        obj[key] = value
    return obj


def read(path):
    try:
        if not stat.S_ISREG(path.lstat().st_mode):
            raise ValueError("invalid_document_file")
        with path.open("rb") as stream:
            raw = stream.read(MAX_BYTES + 1)
    except FileNotFoundError:
        return {"version": VERSION, "purpose": PURPOSE, "revision": 0, "grants": []}
    if len(raw) > MAX_BYTES:
        raise ValueError("document_too_large")
    doc = json.loads(raw, object_pairs_hook=unique_fields)
    validate(doc)
    return doc


@contextlib.contextmanager
def writer_lock(path):
    # A permanent inode and an OS-released lock survive a killed writer.
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.with_suffix(".lock").open("a+b") as lock:
        if os.name == "nt":
            import msvcrt
            # The first byte (even past EOF) intersects Rust File::try_lock_shared.
            lock.seek(0)
            msvcrt.locking(lock.fileno(), msvcrt.LK_LOCK, 1)
        else:
            import fcntl
            fcntl.flock(lock.fileno(), fcntl.LOCK_EX)
        yield


def replace(path, doc):
    validate(doc)
    data = (json.dumps(doc, ensure_ascii=True, separators=(",", ":")) + "\n").encode()
    if len(data) > MAX_BYTES:
        raise ValueError("document_too_large")
    fd, temporary = tempfile.mkstemp(dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        if os.name != "nt":
            directory = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
            try:
                os.fsync(directory)
            finally:
                os.close(directory)
    finally:
        Path(temporary).unlink(missing_ok=True)


def run(args):
    path = args.root / "runtime" / "teaching-fallback-permission.json"
    if args.command == "show":
        doc = read(path)
        return {"version": doc["version"], "revision": doc["revision"],
                "uses_startup_environment": doc["revision"] == 0, "operator_events": doc.get("operator_events", []),
                "grants": [{"grant_id": g["grant_id"], "kind": g["scope"]["kind"],
                            "expires_at_unix_ms": g["expires_at_unix_ms"]} for g in doc["grants"]]}
    with writer_lock(path):
        doc = read(path)
        if args.expect_revision != doc["revision"]:
            raise ValueError("stale_revision")
        new_id = None
        affected = 1
        if args.command == "grant":
            # Expired grants grant no authority. Retiring them also allows the
            # same scope to be granted again and frees the bounded inventory.
            now_ms = time.time_ns() // 1_000_000
            doc["grants"] = [g for g in doc["grants"] if g["expires_at_unix_ms"] > now_ms]
            if (args.request_id is None) != (args.generation is None):
                raise ValueError("request_and_generation_required_together")
            if args.ttl_seconds <= 0:
                raise ValueError("expiry_required")
            scope = {"kind": "session", "namespace": args.namespace, "learner_id": args.learner_id,
                     "session_id": args.session_id}
            if args.request_id is not None:
                scope.update(kind="request", request_id=args.request_id, generation=args.generation)
            new_id = str(uuid.uuid4())
            doc["grants"].append({"grant_id": new_id, "scope": scope,
                                  "expires_at_unix_ms": time.time_ns() // 1_000_000 + 1000 * args.ttl_seconds})
        elif args.command == "revoke":
            kept = [g for g in doc["grants"] if g["grant_id"] != args.grant_id]
            if len(kept) == len(doc["grants"]):
                raise ValueError("grant_missing")
            doc["grants"] = kept
        else:
            affected = len(doc["grants"])
            doc["grants"] = []
        doc["revision"] += 1
        event = {"revision": doc["revision"], "at_unix_ms": time.time_ns() // 1_000_000,
                 "kind": args.command, "affected_grants": affected,
                 "grant_id": args.grant_id if args.command == "revoke" else new_id}
        doc["operator_events"] = [*doc.get("operator_events", []), event][-16:]
        replace(path, doc)
        return {"version": VERSION, "revision": doc["revision"], "grant_id": new_id,
                "configured_grants": len(doc["grants"])}


def arguments(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True, help="workstation installation root")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("show")
    grant = commands.add_parser("grant")
    revoke = commands.add_parser("revoke")
    for command in (grant, revoke, commands.add_parser("clear")):
        command.add_argument("--expect-revision", type=int, required=True)
    grant.add_argument("--namespace", choices=["real", "simulator"], required=True)
    grant.add_argument("--learner-id", required=True)
    grant.add_argument("--session-id", required=True)
    grant.add_argument("--request-id")
    grant.add_argument("--generation", type=int)
    grant.add_argument("--ttl-seconds", type=int, required=True)
    revoke.add_argument("--grant-id", required=True)
    return parser.parse_args(argv)


if __name__ == "__main__":
    try:
        print(json.dumps(run(arguments())))
    except (ValueError, TypeError, AttributeError, OSError) as error:
        # Neither filesystem paths/identities nor arbitrary field values are diagnostics.
        code = str(error)
        print(json.dumps({"error": code if re.fullmatch(r"[a-z_]+", code) else "permission_command_failed"}), file=sys.stderr)
        sys.exit(1)
