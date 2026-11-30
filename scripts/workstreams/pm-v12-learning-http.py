"""Probe answer and forget recovery through a built Core's authenticated HTTP API."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from datetime import datetime, timezone
import hashlib
import http.client
import json
import os
from pathlib import Path
import socket
import sqlite3
import subprocess
import tempfile
from threading import Barrier
import time


LEARNING = "/api/learning/"
ANSWERS = LEARNING + "answers"
STATUS = LEARNING + "submissions/status"
QUESTIONS = LEARNING + "questions"


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def encoded(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":")).encode()


def digest(path):
    with path.open("rb") as source:
        result = hashlib.sha256()
        for block in iter(lambda: source.read(1 << 20), b""):
            result.update(block)
        return result.hexdigest()


def wait_for(predicate, description, timeout=6):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        result = predicate()
        if result:
            return result
        time.sleep(0.03)
    raise RuntimeError("Timed out waiting for " + description)


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(encoded(value) + b"\n")


def run_probe(name, script, probe):
    parser = argparse.ArgumentParser(description=name)
    parser.add_argument("--exe", required=True, type=Path, help="Native production ai-tutor executable")
    parser.add_argument("--root", required=True, type=Path, help="Candidate source checkout or exported source")
    parser.add_argument("--output", required=True, type=Path, help="JSON evidence file")
    args = parser.parse_args()
    binary = args.exe.resolve(strict=True)
    source = args.root.resolve(strict=True)
    output = args.output.resolve()
    require(binary.is_file(), "Core executable must be a file")
    require((source / "rust/ai-tutor/Cargo.toml").is_file(), "Expected an AI Tutor source root")
    require(output != binary, "Evidence output must differ from the executable")
    output.parent.mkdir(parents=True, exist_ok=True)
    report = {
        "test": name, "passed": False, "started_utc": datetime.now(timezone.utc).isoformat(),
        "binary_sha256": digest(binary), "probe_sha256": digest(Path(script)),
        "helper_sha256": digest(Path(__file__)), "namespace": "simulator",
        "authenticated_loopback": True, "sql_writes_by_probe": False, "clean_shutdowns": 0,
        "checks": {},
    }
    try:
        with tempfile.TemporaryDirectory(prefix="ai-tutor-pm-http-") as scratch:
            probe(binary, source, Path(scratch), report)
        report["passed"] = True
    except Exception as error:
        report["failure"] = str(error)
        raise
    finally:
        report["finished_utc"] = datetime.now(timezone.utc).isoformat()
        with tempfile.NamedTemporaryFile("w", encoding="utf-8", dir=output.parent, delete=False) as tmp:
            json.dump(report, tmp, ensure_ascii=False, indent=2)
            tmp.write("\n")
        os.replace(tmp.name, output)
        print(f"{'PASS' if report['passed'] else 'FAIL'} {name} ({output})")


def isolated_environment(root):
    # The Windows DeepSeek adapter reads only LOCALAPPDATA/AI Tutor/secrets. Give
    # this process an empty private profile, including when testing a scoped grant.
    keep = ("PATH", "LD_LIBRARY_PATH", "DYLD_LIBRARY_PATH", "SystemRoot", "WINDIR",
            "COMSPEC", "PATHEXT", "LANG", "LC_ALL")
    env = {key: os.environ[key] for key in keep if key in os.environ}
    for key, relative in (("LOCALAPPDATA", "local"), ("APPDATA", "roaming"),
                          ("TMPDIR", "tmp"), ("TEMP", "tmp"), ("TMP", "tmp")):
        path = root / "process-environment" / relative
        path.mkdir(parents=True, exist_ok=True)
        env[key] = str(path)
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    return env


class Core:
    """One owned child, its matching descriptor, and local HTTP calls."""

    def __init__(self, binary, root, report):
        self.binary, self.root, self.report = binary, root, report
        self.token = None
        with socket.socket() as port:
            port.bind(("127.0.0.1", 0))
            self.port = port.getsockname()[1]

    def __enter__(self):
        self.process = subprocess.Popen(
            [str(self.binary), "--root", str(self.root), "--port", str(self.port), "--no-browser"],
            cwd=self.root, env=isolated_environment(self.root), stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )

        def ready():
            require(self.process.poll() is None, "Core exited before it published its descriptor")
            try:
                descriptor = json.loads((self.root / "runtime/server.json").read_bytes())
                if descriptor.get("pid") != self.process.pid:
                    return False
                require(descriptor["port"] == self.port, "Descriptor port differs from owned process")
                self.token = descriptor["token"]
                return self.state()
            except (FileNotFoundError, ValueError, ConnectionError, http.client.HTTPException):
                return False

        try:
            wait_for(ready, "Core startup", timeout=30)
            return self
        except BaseException:
            self.terminate_owned_child()
            raise

    def terminate_owned_child(self):
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=4)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=4)

    def __exit__(self, exc_type, exc, trace):
        try:
            self.post("/api/shutdown", {})
            require(self.process.wait(timeout=12) == 0, "Core returned an unsuccessful exit code")
            self.report["clean_shutdowns"] += 1
        finally:
            self.terminate_owned_child()

    def request(self, method, path, payload=None):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=7)
        try:
            body = encoded(payload) if payload is not None else None
            conn.request(method, path, body, {"Content-Type": "application/json",
                                             "Cookie": "ai_tutor_local=" + self.token})
            return conn
        except BaseException:
            conn.close()
            raise

    def read(self, conn, path, expected=200):
        with closing(conn):
            response = conn.getresponse()
            raw = response.read(4 * 1024 * 1024 + 1)
            require(len(raw) <= 4 * 1024 * 1024, "Response exceeded the probe bound")
            data = json.loads(raw)
            require(response.status == expected,
                    f"{path} returned HTTP {response.status}, expected {expected}: {data}")
            return data

    def state(self):
        return self.read(self.request("GET", "/api/state"), "/api/state")

    def post(self, path, payload, expected=200):
        return self.read(self.request("POST", path, payload), path, expected)


def database(root):
    path = root / "runtime/data/simulator.sqlite3"
    return closing(sqlite3.connect(path.as_uri() + "?mode=ro", uri=True))


def scalar(db, sql, args=()):
    return db.execute(sql, args).fetchone()[0]


def new_session(app):
    learner = app.post("/api/learners", {"name": "SYNTHETIC HTTP", "namespace": "simulator", "language": "en"})
    session = app.post("/api/sessions", {"learner_id": learner["learner_id"], "resume": False})
    return {
        "namespace": "simulator", "learner_id": learner["learner_id"], "learner_epoch": learner["epoch"],
        "session_id": session["session_id"], "activity_id": session["activity_id"], "generation": session["generation"],
    }


def resume(app, identity):
    session = app.post("/api/sessions", {"learner_id": identity["learner_id"], "resume": True})
    require(session["session_id"] == identity["session_id"], "Core selected a different session")
    return dict(identity, generation=session["generation"])


def disable_speech(root):
    write_json(root / "runtime/local-speech-policy.json", {"protocol_version": 1, "mode": "disabled", "warmup": "disabled"})


def submit_without_reading(app, root, path, body, sql, key):
    # Observe a committed row while the client has not read any response bytes.
    # Closing that socket forces the client to recover from a genuinely unread response.
    with closing(app.request("POST", path, body)), database(root) as db:
        wait_for(lambda: scalar(db, sql, (key,)) == 1, "durable commit before discarding the HTTP response")


def learning_probe(binary, source, root, report):
    checks = report["checks"]
    evidence_source = source / "rust/ai-tutor/src/store/submission_receipts.rs"
    report["submission_source_sha256"] = digest(evidence_source)
    disable_speech(root)
    with Core(binary, root, report) as app:
        caps = app.state()["capabilities"]
        require(caps["learning_answers"]["voice_input_contract"] == "voice_answer_v1"
                and caps["learning_answers"]["voice_submission_contract"] == "learning_submission_v2"
                and caps["submission_recovery"]["contract_version"] == "learning_submission_v2",
                "Question recording and durable submission capabilities were not advertised together")
        checks["question_voice_submission_contract"] = "learning_submission_v2"
        identity = new_session(app)
        base = {"schema_version": 2, "identity": identity}

        def question(operation):
            item = app.post(QUESTIONS, dict(base, operation=operation))["question"]
            return {"event_id": item["event_id"], "event_version": item["event_version"]}

        def answer(target, nonce, text):
            return dict(base, client_submission_id=nonce, input_origin={"kind": "typed"}, text=text,
                        question=target, revision={"kind": "initial"}, hint=None)

        first_question = question({"kind": "publish", "text": "What is one half plus one third?"})
        first = answer(first_question, "core-lost-1", "  五分之二? 🐳\n")
        lookup = dict(base, client_submission_id=first["client_submission_id"])
        require(app.post(STATUS, lookup)["status"] == "not_found", "Unexpected existing receipt")
        submit_without_reading(app, root, ANSWERS, first,
                               "SELECT count(*) FROM submission_receipts_v2 WHERE client_submission_id=?",
                               first["client_submission_id"])
        saved = app.post(STATUS, lookup)
        require(saved["status"] == "accepted" and saved["replayed"]
                and saved["payload_digest"] == hashlib.sha256(encoded(first)).hexdigest()
                and saved["teaching"]["state"] == "not_requested", "Unexpected recovered receipt")
        require(all(key not in saved for key in ("text", "transcript", "claim_token")), "Unexpected status content")
        require(app.post(ANSWERS, first) == saved, "Retry did not recover the same event, request and turn")
        checks["unread_answer_response"] = "same receipt and original Unicode body digest"

        conflict = app.post(ANSWERS, dict(first, text=first["text"] + "!"), 409)
        require(conflict["code"] == "submission_payload_conflict", "Unexpected nonce conflict code")
        receipt = {"kind": "confirmed_transcript", "receipt_id": "no-such-recording"}
        app.post(ANSWERS, dict(first, client_submission_id="spoof", input_origin=dict(receipt, transcript="invented")), 400)
        missing = app.post(ANSWERS, dict(first, client_submission_id="unbound", input_origin=receipt), 409)
        require(missing["code"] == "recording_receipt_unavailable", "Missing recording was not rejected")
        checks["rejections"] = [conflict["code"], "client_transcript_http_400", missing["code"]]
        attempts = app.post(QUESTIONS + "/detail", dict(base, question=first_question))["attempts"]
        require(len(attempts) == 1 and attempts[0]["answer_text"] == first["text"]
                and attempts[0]["assessment"] == "ungraded", "Stored answer differs from submitted text")

        second_question = question({"kind": "replace", "question": first_question, "text": "What is three halves?"})
        second = answer(second_question, "core-concurrent-2", "one and a half")
        start = Barrier(2)

        def race():
            start.wait(timeout=5)
            return app.post(ANSWERS, second)

        with ThreadPoolExecutor(max_workers=2) as pool:
            futures = [pool.submit(race) for _ in range(2)]
            replies = [future.result() for future in futures]
        require(sorted(row["replayed"] for row in replies) == [False, True]
                and replies[0]["submission_id"] == replies[1]["submission_id"], "Concurrent submission duplicated")
        checks["concurrent_posts"] = {"fresh": 1, "replayed": 1}

        third_question = question({"kind": "replace", "question": second_question, "text": "Is three greater than two?"})
        legacy = dict(contract_version="voice_answer_v1", identity=identity, request_id="core-v1-review",
                      question=third_question, text="yes", input={"kind": "reviewed_text"}, revision={"kind": "initial"}, hint=None)
        fact = app.post(ANSWERS, legacy)
        require(fact["input_source"] == "reviewed_text" and "asr_edit" not in fact
                and fact["answer_text"] == legacy["text"], "Reviewed text incorrectly labeled as ASR")
        legacy_status = app.post(STATUS, dict(base, client_submission_id=legacy["request_id"]))
        require(legacy_status["payload_digest"] == hashlib.sha256(encoded(legacy)).hexdigest()
                and legacy_status["event_id"] == fact["event_id"], "Legacy fact does not match the shared ledger")
        require(app.post(ANSWERS, dict(legacy, text="different"), 409)["code"] == "voice_answer_nonce_conflict",
                "Legacy nonce conflict was not preserved")
        checks["legacy_v1"] = "reviewed text shares the v2 ledger and preserves its original wire digest"
        with database(root) as db:
            counts = {table: scalar(db, "SELECT count(*) FROM " + table)
                      for table in ("submission_receipts_v2", "learner_answer_records", "teaching_outbox_v2", "provider_runs")}
            counts["user_turns"] = scalar(db, "SELECT count(*) FROM turns WHERE role='user'")
            counts["live_answer_facts"] = scalar(db, "SELECT count(*) FROM submission_live_fact_v2")
        require(counts == {"submission_receipts_v2": 3, "learner_answer_records": 3, "teaching_outbox_v2": 0,
                           "provider_runs": 0, "user_turns": 3, "live_answer_facts": 3}, str(counts))
        checks["before_restart_sqlite"] = counts

    with Core(binary, root, report) as app:
        current = resume(app, identity)
        require(app.post(STATUS, lookup) == saved and app.post(ANSWERS, legacy) == fact,
                "Durable v2 receipt or v1 fact changed after restart")
        checks["restarted_process"] = "identical v2 receipt and v1 fact"
        target = {"identity": current, "mode": "withdraw_source", "target_id": saved["event_id"]}
        preview = app.post(LEARNING + "forget/preview", target)
        forget = dict(target, schema_version=2, confirmation_id="core-forget-one", preview_digest=preview["preview_digest"])
        require(app.post(LEARNING + "forget/status", forget)["status"] == "not_found", "Unexpected forget confirmation")
        submit_without_reading(app, root, LEARNING + "forget/commit", forget,
                               "SELECT count(*) FROM forget_confirmation_receipts_v2 WHERE confirmation_id=?",
                               forget["confirmation_id"])
        confirmed = app.post(LEARNING + "forget/status", forget)
        require(confirmed["committed"] and confirmed["replayed"] and confirmed["status"] == "committed"
                and app.post(LEARNING + "forget/commit", forget) == confirmed, "Forget confirmation replay failed")
        revoked = app.post(STATUS, lookup)
        require(revoked["submission_id"] == saved["submission_id"] and revoked["status"] == "revoked",
                "Withdrawn submission was not revoked")
        require(app.post(STATUS, dict(base, client_submission_id=second["client_submission_id"]))["status"] == "accepted",
                "Independent answer was withdrawn")
        with database(root) as db:
            require(scalar(db, "SELECT count(*) FROM events WHERE event_id=?", (saved["event_id"],)) == 0
                    and scalar(db, "SELECT count(*) FROM turns WHERE turn_id=?", (saved["turn_id"],)) == 0,
                    "The withdrawn answer still has a source or turn")
            counts = {table: scalar(db, "SELECT count(*) FROM " + table)
                      for table in ("submission_receipts_v2", "learner_answer_records", "teaching_outbox_v2",
                                    "provider_runs", "forget_confirmation_receipts_v2")}
        require(counts == {"submission_receipts_v2": 3, "learner_answer_records": 2, "teaching_outbox_v2": 0,
                           "provider_runs": 0, "forget_confirmation_receipts_v2": 1}, str(counts))
        checks["after_withdrawal_sqlite"] = counts
        checks["unread_forget_confirmation"] = "one confirmation, source and turn removed, independent answer accepted"


if __name__ == "__main__":
    run_probe("v1.2_learning_http_recovery", __file__, learning_probe)
