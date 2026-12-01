"""Exercise E's demonstration-link withdrawal SELECT against its actual SQLite table definition."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shlex
import sqlite3
import subprocess
import sys


REVISION = "aae0ecb366429d3b68c5210fdd7d113cdc7641b1"
RUST_PATH = "rust/ai-tutor/src/store/demonstration.rs"
DOC_PATH = "docs/workstreams/e13_demonstration_contract.md"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def git_bytes(repo, *args):
    return subprocess.check_output(["git", "-C", str(repo), *args])


def exact_match(regex, content):
    matches = re.findall(regex, content, re.S)
    if len(matches) != 1:
        raise ValueError(f"Expected one match for {regex!r}, got {len(matches)}")
    return matches[0]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, required=True)
    parser.add_argument("--revision", default=REVISION)
    args = parser.parse_args()
    repo = args.repo.resolve()
    commit = git_bytes(repo, "rev-parse", "--verify", args.revision + "^{commit}").decode().strip()
    source = git_bytes(repo, "show", f"{commit}:{RUST_PATH}")
    document = git_bytes(repo, "show", f"{commit}:{DOC_PATH}")
    code = source.decode()
    ddl = exact_match(r"CREATE TABLE IF NOT EXISTS scene_demonstration_links\(.*?\);", code)
    query = exact_match(
        r"SELECT \* FROM scene_demonstration_links WHERE namespace=\?1.*?"
        r"ORDER BY event_id,question_event_id,hint_turn_id,hint_sequence",
        code,
    )
    fixture = exact_match(r'```json\s*(\{\s*"event_id": "event_scene_.*?\})\s*```', document.decode())
    segment = json.loads(fixture)
    whole = {**segment, "hint_turn_id": "whole", "hint_sequence": -1,
             "preceding_answer_id": None, "preceding_answer_version": None}
    bound = {**whole, "hint_turn_id": "", "hint_generation": None, "hint_digest": None}
    rows = [bound, whole, segment]
    columns = list(segment)
    db = sqlite3.connect(":memory:")
    db.row_factory = sqlite3.Row
    try:
        db.executescript(ddl)
        actual_columns = [row["name"] for row in db.execute("PRAGMA table_info(scene_demonstration_links)")]
        require(len(actual_columns) == 14 and set(columns) == set(actual_columns), "Unexpected production column set")
        db.executemany(
            "INSERT INTO scene_demonstration_links (" + ",".join(columns) + ") VALUES ("
            + ",".join("?" for _ in columns) + ")",
            [[row[col] for col in columns] for row in rows],
        )
        checks = {}

        def verify(name, bindings, expected):
            actual = [dict(row) for row in db.execute(query, bindings)]
            require(actual == expected, f"{name}: actual rows {actual!r}, expected {expected!r}")
            checks[name] = {"bindings": list(bindings), "returned_count": len(actual), "returned_rows": actual}

        common = (segment["namespace"], segment["learner_id"])
        by_query_order = sorted(rows, key=lambda r: (r["event_id"], r["question_event_id"], r["hint_turn_id"], r["hint_sequence"]))
        verify("withdraw_question", (*common, segment["question_event_id"], "[]"), by_query_order)
        verify("withdraw_prior_answer", (*common, segment["preceding_answer_id"], "[]"), [segment])
        verify("withdraw_displayed_segment", (*common, None, json.dumps([segment["hint_turn_id"]])), [segment])
        verify("other_learner", (common[0], "other", segment["question_event_id"], "[]"), [])
        verify("other_namespace", ("real", common[1], segment["question_event_id"], "[]"), [])
        integrity = db.execute("PRAGMA integrity_check").fetchone()[0]
        require(integrity == "ok", str(integrity))
    finally:
        db.close()

    command = ["python3", str(Path(__file__).resolve()), "--repo", str(repo), "--revision", commit]
    print(json.dumps({
        "schema_version": 1,
        "check": "SQLite compatibility of E's demonstration_links withdrawal query",
        "coverage": "One E table, one production SELECT, one published synthetic segment and two derived synthetic rows",
        "evidence_type": "in_memory_sqlite",
        "result": "PASS",
        "command": shlex.join(command),
        "source_commit": commit,
        "sqlite_version": sqlite3.sqlite_version,
        "python_version": sys.version.split()[0],
        "script_sha256": sha(Path(__file__).read_bytes()),
        "sources": [
            {"path": RUST_PATH, "git_blob": git_bytes(repo, "rev-parse", f"{commit}:{RUST_PATH}").decode().strip(), "sha256": sha(source)},
            {"path": DOC_PATH, "git_blob": git_bytes(repo, "rev-parse", f"{commit}:{DOC_PATH}").decode().strip(), "sha256": sha(document)},
        ],
        "schema": {"sha256": sha(ddl.encode()), "sql": ddl, "columns": actual_columns},
        "select": {"sha256": sha(query.encode()), "sql": query},
        "segment_fixture": {"sha256": sha(fixture.encode()), "json_source": fixture, "row": segment},
        "inserted_rows_sha256": sha(json.dumps(rows, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()),
        "checks": checks,
        "integrity_check": integrity,
    }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
