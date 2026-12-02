"""Prepare only standalone SQL used by the E13 tests on an in-memory published fixture copy."""
from pathlib import Path
import argparse
import hashlib
import json
import re
import sqlite3
import sys

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("--output", type=Path, required=True)
args = parser.parse_args()
repo = Path(__file__).resolve().parents[3]
src = repo / "rust/ai-tutor/src/store/demonstration.rs"
tests = repo / "rust/ai-tutor/tests"
original = tests / "support/e13_recovery_fixtures/after-withdrawal.sqlite3"
disk = sqlite3.connect(f"{original.as_uri()}?mode=ro&immutable=1", uri=True)
db = sqlite3.connect(":memory:")
disk.backup(db)
disk.close()
migration = src.read_text().split("fn migrate_demonstrations", 1)[1]
ddl, = re.findall(r'execute_batch\("([^"]+)"\)\?', migration, re.S)[:1]
db.executescript(ddl)
db.execute("CREATE TEMP TABLE scale_inputs(n INTEGER PRIMARY KEY)")
db.execute("CREATE TEMP TRIGGER fault_during_upgrade BEFORE INSERT ON events BEGIN SELECT 1; END")
result = []
unescape = {"n":"\n", "t":"\t", "r":"\r", "\"":"\"", "\\":"\\"}
for path in sorted(tests.glob("e13_*.rs")) + sorted((tests / "support").glob("e13_*.rs")):
    body = path.read_text()
    for match in re.finditer(r'"((?:[^"\\]|\\.)*)"', body, re.S):
        sql = re.sub(r'\\(["\\rnt])', lambda m: unescape[m[1]], match[1]).strip()
        if not re.match(r"(?:SELECT |INSERT |UPDATE |PRAGMA |EXPLAIN QUERY PLAN |CREATE |DELETE )", sql):
            continue
        fragments = []
        pending = ""
        for char in sql:
            pending += char
            if char == ";" and sqlite3.complete_statement(pending):
                fragments.append(pending)
                pending = ""
        if pending.strip():
            fragments.append(pending)
        for fragment in fragments:
            statement = "EXPLAIN " + fragment.strip().removeprefix("EXPLAIN QUERY PLAN ")
            row = {"source":path.relative_to(repo).as_posix(), "line":body.count("\n",0,match.start())+1, "sql_sha256":hashlib.sha256(fragment.encode()).hexdigest()}
            try:
                try:
                    db.execute(statement)
                except sqlite3.ProgrammingError as error:
                    count = re.search(r"uses (\d+)",str(error))
                    if not count:
                        raise
                    db.execute(statement, [None] * int(count[1]))
                row["result"] = "prepared"
            except sqlite3.Error as error:
                row["result"] = "error"
                row["detail"] = str(error)
            result.append(row)
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
passed = sum(row["result"]=="prepared" for row in result)
out = {"scope":"SQLite EXPLAIN only; holder preconditions/process/HTTP/Rust typing unexecuted",
       "sqlite":sqlite3.sqlite_version, "fixture_sha256":digest(original),
       "added_schema_from":str(src.relative_to(repo)), "added_schema_sha256":hashlib.sha256(ddl.encode()).hexdigest(),
       "test_support_files":{str(f.relative_to(repo)): digest(f) for f in [*tests.glob("e13_*.rs"),*(tests/"support").glob("e13_*.rs")]},
       "tested":len(result),"prepared":passed, "statements":result}
target=args.output
target.parent.mkdir(parents=True,exist_ok=True)
target.write_text(json.dumps(out,ensure_ascii=False,indent=2)+"\n")
print(f"{passed} / {len(result)} static SQL statements prepared; fixture {digest(original)}")
for r in result:
    if r["result"]!="prepared":
        print(r)
sys.exit(0 if passed==len(result) else 1)

