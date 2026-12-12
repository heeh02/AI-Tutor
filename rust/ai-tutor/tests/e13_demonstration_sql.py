"""Exercise the production demonstration keyset SQL on a synthetic SQLite index.

Run with Python 3 from any working directory. The JSON result measures SQL only.
The Rust Core, Store transaction, parent projection and HTTP have separate tests.
"""

from contextlib import closing
import hashlib
import json
from pathlib import Path
import re
import sqlite3
from time import perf_counter


STORE = Path(__file__).resolve().parents[1] / "src" / "store"
CHILD_EVENTS = 100_000
DEMOS = 100
PAGE_SIZE = 16


def source_sql(filename, pattern):
    source = (STORE / filename).read_text(encoding="utf-8")
    matches = re.findall(pattern, source, re.DOTALL)
    if len(matches) != 1:
        raise ValueError(f"expected one matching production SQL statement in {filename}")
    return matches[0]


def make_database(db, index):
    db.executescript(
        """
        CREATE TABLE events(event_id TEXT PRIMARY KEY, learner_id TEXT, session_id TEXT,
            source_type TEXT, content TEXT, created_at TEXT);
        CREATE TABLE education_event_meta(event_id TEXT PRIMARY KEY, learner_id TEXT,
            session_id TEXT, namespace TEXT, kind TEXT, version INTEGER, status TEXT);
        CREATE TABLE sessions(session_id TEXT PRIMARY KEY, learner_id TEXT);
        INSERT INTO sessions VALUES ('session','learner');
        """
    )
    db.execute(index)
    batch = CHILD_EVENTS // DEMOS
    for n in range(DEMOS):
        ids = range(n * batch, (n + 1) * batch)
        db.executemany(
            "INSERT INTO events VALUES (?, 'learner','session','learner_report','{}','t')",
            ((f"event_{i}",) for i in ids),
        )
        db.executemany(
            "INSERT INTO education_event_meta VALUES (?, 'learner','session','real','learner_statement',1,'active')",
            ((f"event_{i}",) for i in ids),
        )
        event = f"event_scene_{n}"
        db.execute(
            "INSERT INTO events VALUES (?, 'learner','session','core_scene_execution','{}','t')",
            (event,),
        )
        db.execute(
            "INSERT INTO education_event_meta VALUES (?, 'learner','session','real','companion_demonstration',1,'active')",
            (event,),
        )
    db.commit()


def measure():
    index = source_sql(
        "demonstration.rs", r"CREATE INDEX IF NOT EXISTS scene_demonstration_event_cursor[^;]+;"
    )
    query = source_sql(
        "learning_projection.rs",
        r"SELECT e\.rowid AS cursor,e\.event_id FROM events e INDEXED BY scene_demonstration_event_cursor[^\"]*?LIMIT \?4",
    )
    with closing(sqlite3.connect(":memory:")) as db:
        make_database(db, index)
        params = ("learner", "real", None, PAGE_SIZE + 1)
        plan = [row[-1] for row in db.execute("EXPLAIN QUERY PLAN " + query, params)]
        if not any("scene_demonstration_event_cursor" in detail for detail in plan):
            raise AssertionError(plan)
        if any("TEMP B-TREE" in detail for detail in plan):
            raise AssertionError(plan)
        start = perf_counter()
        before = None
        pages = 0
        visited = []
        while True:
            rows = db.execute(query, ("learner", "real", before, PAGE_SIZE + 1)).fetchall()
            pages += 1
            visited.extend(event for _, event in rows[:PAGE_SIZE])
            if len(rows) <= PAGE_SIZE:
                break
            before = rows[PAGE_SIZE - 1][0]
        elapsed_ms = (perf_counter() - start) * 1000
        if visited != [f"event_scene_{n}" for n in reversed(range(DEMOS))]:
            raise AssertionError("missing, duplicated or reordered demonstration IDs across pages")
        if db.execute("PRAGMA integrity_check").fetchone() != ("ok",):
            raise AssertionError("fixture failed SQLite integrity check")
    return {
        "sqlite_version": sqlite3.sqlite_version,
        "database": "in-memory synthetic keyset fixture",
        "other_events": CHILD_EVENTS,
        "technical_events": DEMOS,
        "page_size": PAGE_SIZE,
        "pages": pages,
        "all_unique_in_descending_order": True,
        "elapsed_ms": round(elapsed_ms, 3),
        "integrity_check": "ok",
        "query_plan": plan,
        "query_sha256": hashlib.sha256(query.encode()).hexdigest(),
        "partial_index_ddl_sha256": hashlib.sha256(index.encode()).hexdigest(),
    }


if __name__ == "__main__":
    print(json.dumps(measure(), indent=2))
