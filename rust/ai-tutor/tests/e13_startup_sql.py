#!/usr/bin/env python3
"""Run the generating-session and four outbox recovery SQL updates from both Rust sources."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import sqlite3
import subprocess
import tempfile

BASE = "c0080c3546347cd624f2402351d6fff5d70ee2f3"
STORE = "rust/ai-tutor/src/store.rs"
RECEIPTS = "rust/ai-tutor/src/store/submission_receipts.rs"
BASE_HASH = {
    STORE: "b125ef86cb80cfe34cfdd7ade657308b9c51077c7543d9330ac85f7714141de0",
    RECEIPTS: "32933ce6b3248d96a7e3b176a5090f07dc2359c152ed1612264aa36df9435ece",
}
FIXTURE_HASH = "b078f0021c9fd377ab28306bc5f931cc421a4e25c4c741a1a55ab284509576e3"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def load_source(repo, baseline_root, old, path):
    if old and baseline_root is None:
        data = subprocess.check_output(["git", "show", f"{BASE}:{path}"], cwd=repo)
    else:
        data = ((baseline_root if old else repo) / path).read_bytes()
    # A platform checkout may convert line endings. Git object IDs and this
    # source comparison use the published LF text, while SQLite bytes are exact.
    data = data.replace(b"\r\n", b"\n")
    if old and digest(data) != BASE_HASH[path]:
        raise ValueError(f"wrong baseline bytes for {path}")
    return data.decode("utf-8")


def statements(store, receipts, old):
    if old:
        matches = re.findall(r"UPDATE sessions SET status='idle',generation=generation\+1 WHERE status='generating';", store)
    else:
        if "store.recover_interrupted_session_generations()?;" not in store:
            raise ValueError("startup does not call the session recovery helper")
        body = receipts.split("fn recover_interrupted_session_generations", 1)[1].split("pub fn recover_teaching_outbox", 1)[0]
        matches = re.findall(r'"(UPDATE sessions SET.*?)",', body, re.S)
    if len(matches) != 1:
        raise ValueError("expected exactly one generating-session recovery statement")
    body = receipts.split("pub fn recover_teaching_outbox", 1)[1].split("pub(super) fn submission_forget_impact", 1)[0]
    transitions = re.findall(r'let\s+\w+\s*=\s*self\.db\.execute\(\s*"(UPDATE teaching_outbox_v2.*?)",', body, re.S)
    if len(transitions) != 4:
        raise ValueError("expected all four product outbox transitions")
    return matches + transitions


def check_one(fixture, sql, old, status, stale):
    with tempfile.TemporaryDirectory(prefix="e13-sql-boundary-") as tmp:
        target = Path(tmp) / "copy.sqlite3"
        shutil.copyfile(fixture, target)
        db = sqlite3.connect(target)
        try:
            db.executescript("""
                UPDATE sessions SET generation=1,status='generating' WHERE session_id='fixture-session';
                INSERT INTO events VALUES('cut-e','fixture-learner','fixture-session','learner_report','{"text":"synthetic cut"}','fixture');
                UPDATE education_event_meta SET kind='learner_statement' WHERE event_id='cut-e';
                INSERT INTO turns VALUES('cut-t','fixture-learner','fixture-session','cut-r',1,'user','synthetic cut','shown','["cut-e"]','fixture');
                INSERT INTO submission_receipts_v2 VALUES('cut-s','cut-r','real','fixture-learner',0,'fixture-session','fixture-activity',
                    'cut-n','turn',printf('%064d',0),0,1,'cut-e',1,'cut-t',NULL,'accepted');
                INSERT INTO teaching_outbox_v2 VALUES('cut-r',0,'pending',NULL,1);
            """)
            if status == "claimed":
                db.execute("UPDATE teaching_outbox_v2 SET status='claimed',claim_token='fixture-claim',version=version+1")
            if stale:
                db.execute("UPDATE sessions SET generation=2,status='idle' WHERE session_id='fixture-session'")
            dispatchable = db.execute("SELECT count(*) FROM teaching_dispatchable_v2").fetchone()[0]
            if dispatchable != int(not stale):
                raise ValueError("fixture does not represent requested eligibility")
            db.commit()
            observed = []
            for _ in range(2):
                with db:
                    for statement in sql:
                        db.execute(statement)
                generation, session = db.execute("SELECT generation,status FROM sessions").fetchone()
                outbox, version, token = db.execute("SELECT status,version,claim_token FROM teaching_outbox_v2").fetchone()
                integrity = db.execute("PRAGMA integrity_check").fetchone()[0]
                observed.append({"generation":generation,"session":session,"outbox":outbox,"version":version,"integrity":integrity})
                expected_version = 1 + int(status=="claimed") + int(stale or old or status=="claimed")
                expected_state = "cancelled" if stale or old else "pending"
                if (generation,session,outbox,version,token,integrity) != (
                    2 if stale or old else 1,"idle",expected_state,expected_version,None,"ok"
                ):
                    raise AssertionError(observed)
            if observed[0] != observed[1]:
                raise AssertionError("second startup changed the first durable result")
            return {"initial":status, "stale":stale,"startups":observed}
        finally:
            db.close()


def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline-root",type=Path, help="Existing fixed-baseline export; otherwise read the local Git object")
    parser.add_argument("--output",type=Path, help="Optional JSON evidence file")
    args=parser.parse_args()
    repo=Path(__file__).resolve().parents[3]
    fixture=repo / "rust/ai-tutor/tests/support/e13_recovery_fixtures/after-withdrawal.sqlite3"
    if digest(fixture.read_bytes()) != FIXTURE_HASH:
        raise ValueError("wrong archived SQLite fixture bytes")
    report={"scope":"extracted_startup_sql","baseline":BASE,"sqlite":sqlite3.sqlite_version,"fixture_sha256":FIXTURE_HASH,"versions":{}}
    for old in [True,False]:
        source = {pth:load_source(repo,args.baseline_root,old,pth) for pth in [STORE,RECEIPTS]}
        sql=statements(source[STORE],source[RECEIPTS],old)
        report["versions"]["baseline" if old else "candidate"]={
            "source_sha256":{path:digest(body.encode()) for path,body in source.items()},
            "statement_sha256":[digest(statement.encode()) for statement in sql],
            "cases":[check_one(fixture,sql,old,status,stale) for status in ["pending","claimed"] for stale in [False,True]],
        }
    if digest(fixture.read_bytes()) != FIXTURE_HASH:
        raise ValueError("archived SQLite fixture changed")
    report["result"]="pass"
    output=json.dumps(report,ensure_ascii=False,indent=2)
    if args.output:
        args.output.parent.mkdir(parents=True,exist_ok=True)
        args.output.write_text(output+"\n",encoding="utf-8")
    print(output)


if __name__ == "__main__":
    main()
