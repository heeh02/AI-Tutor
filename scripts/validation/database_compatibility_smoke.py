"""Exercise new → old → new production HTTP and SQLite compatibility on synthetic data.

The candidate and review commands consume two separately pinned Windows releases.
The original --root/--output invocation replays the November historical pair.
"""
import argparse
from contextlib import closing, contextmanager
import datetime
import hashlib
import http.client
import json
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import tempfile
import time
import uuid


NEW_BINARY = "runtime/goal-releases/20261104-seventh/bin/ai-tutor.exe"
NEW_SHA256 = "99f7efefadecb1c51cd6d406a3deea833236d47791b7cdcac71d64bf74112764"
OLD_BINARY = "bin/ai-tutor.exe"
OLD_SHA256 = "16c654e1dae5fbce5431ce1df3a5b3616da655e7106ef7bb011bf5ceefbcaf1d"
NEW_NAME = "SYNTHETIC COMPAT NEW"
OLD_NAME = "SYNTHETIC COMPAT OLD"
MAX_RESPONSE_BYTES = 4 * 1024 * 1024
COMPARISON = {
    "submission_id": "synthetic-database-compat-v1",
    "question": "How could stopping thresholds be compared? Neither trial has run.",
    "changed_variable": "stopping threshold",
    "conditions": [{"name": "car, speed and wall position", "status": "not_confirmed"}],
    "trials": [
        {"label": "A", "setting": "20 cm", "status": "not_tested", "result": None, "trial_count": None},
        {"label": "B", "setting": "30 cm", "status": "not_tested", "result": None, "trial_count": None},
    ],
    "pending_plan": {"text": "Not executed: compare both thresholds after confirming conditions.", "accepted": False},
    "source_type": "learner_report",
}


class SmokeFailure(Exception):
    """Codes only; HTTP bodies, token-bearing descriptors and env are not logged."""


def require(condition, code):
    if not condition:
        raise SmokeFailure(code)


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def json_hash(value):
    return hashlib.sha256(json.dumps(value, ensure_ascii=False, sort_keys=True,
                                     separators=(",", ":")).encode("utf-8")).hexdigest()


def write_json(path, value):
    # Output is a newly created owned directory, never a production location.
    with path.open("x", encoding="utf-8") as target:
        json.dump(value, target, ensure_ascii=False, indent=2)


def isolated_environment(fixture):
    """Allowlist OS boot variables, never copy the host's provider environment."""
    env = {key: os.environ[key] for key in ("SystemRoot", "WINDIR", "SystemDrive") if key in os.environ}
    paths = {
        "USERPROFILE": fixture / "isolated-home",
        "HOME": fixture / "isolated-home",
        "KIMI_CODE_HOME": fixture / "isolated-home/.kimi-code",
        "APPDATA": fixture / "isolated-home/AppData/Roaming",
        "LOCALAPPDATA": fixture / "isolated-home/AppData/Local",
        "TEMP": fixture / "isolated-temp",
        "TMP": fixture / "isolated-temp",
        "PATH": fixture / "empty-bin",
    }
    for key, value in paths.items():
        value.mkdir(parents=True, exist_ok=True)
        env[key] = str(value)
    return env


class OwnedWorkstation:
    def __init__(self, executable, fixture, env, stage):
        self.fixture, self.stage = fixture, stage
        self.descriptor = fixture / "runtime/server.json"
        self.token = None
        self.process = None
        require(not self.descriptor.exists(), "stale_fixture_descriptor_before_start")
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            self.port = listener.getsockname()[1]
        self.process = subprocess.Popen(
            [str(executable), "--root", str(fixture), "--port", str(self.port), "--no-browser"],
            cwd=fixture, env=env, creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        stage.update(pid=self.process.pid, port=self.port, hidden=os.name == "nt", descriptor_bound=False)

    def call(self, method, path, body=None):
        require(self.process.poll() is None and self.token is not None, "owned_process_not_available")
        connection = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            connection.request(method, path, json.dumps(body) if body is not None else None,
                               {"Content-Type": "application/json", "Cookie": "ai_tutor_local=" + self.token})
            response = connection.getresponse()
            raw = response.read(MAX_RESPONSE_BYTES + 1)
            require(len(raw) <= MAX_RESPONSE_BYTES, "http_response_over_limit")
            require(response.status == 200, f"http_{method}_{path}_{response.status}")
            return json.loads(raw)
        finally:
            connection.close()

    def ready(self):
        deadline = time.monotonic() + 30
        while time.monotonic() < deadline:
            require(self.process.poll() is None, "process_exited_before_ready")
            if self.token is None and self.descriptor.exists():
                try:
                    info = json.loads(self.descriptor.read_text(encoding="utf-8"))
                except (OSError, ValueError):
                    time.sleep(.05)
                    continue
                require(info.get("pid") == self.process.pid and info.get("port") == self.port,
                        "descriptor_not_owned_pid_and_port")
                token = info.get("token")
                require(isinstance(token, str) and 32 <= len(token) <= 256, "invalid_owned_descriptor_token")
                self.token = token
                self.stage["descriptor_bound"] = True
            if self.token is not None:
                try:
                    state = self.call("GET", "/api/state")
                except (ConnectionRefusedError, ConnectionResetError, TimeoutError):
                    time.sleep(.05)
                    continue
                check_idle(state, self.stage)
                return state
            time.sleep(.05)
        raise SmokeFailure("startup_deadline_exceeded")

    def stop(self):
        # Only the Popen child handle is ever terminated. No PID search, kill by
        # port, global --stop, taskkill, WSL or process-tree discovery is used.
        if self.process is None:
            return
        normal = False
        forced = False
        if self.process.poll() is None and self.token is not None:
            try:
                self.call("POST", "/api/shutdown", {})
                normal = True
            except (OSError, ValueError, http.client.HTTPException, SmokeFailure):
                pass
        try:
            self.process.wait(timeout=15)
        except subprocess.TimeoutExpired:
            forced = True
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                self.process.wait(timeout=5)
        self.stage.update(shutdown_http_accepted=normal, owned_process_reaped=True,
                          forced_owned_process_stop=forced, exit_code=self.process.returncode)
        # Do not retain even this synthetic credential after its owner exits.
        # A descriptor with any other identity is never removed or contacted.
        if self.descriptor.exists() and self.token is not None:
            try:
                info = json.loads(self.descriptor.read_text(encoding="utf-8"))
                if (info.get("pid"), info.get("port"), info.get("token")) == (self.process.pid, self.port, self.token):
                    self.descriptor.unlink()
                    self.stage["owned_credential_removed"] = True
            except (OSError, ValueError):
                self.stage["owned_credential_removal_failed"] = True
        self.token = None


@contextmanager
def workstation(executable, fixture, env, report, label):
    stage = {"stage": label, "checks_passed": False}
    report["stages"].append(stage)
    owned = OwnedWorkstation(executable, fixture, env, stage)
    try:
        state = owned.ready()
        yield owned, state, stage
        stage["checks_passed"] = True
    finally:
        owned.stop()
    require(stage.get("shutdown_http_accepted") and stage.get("exit_code") == 0
            and not stage.get("forced_owned_process_stop"), "stage_did_not_shutdown_cleanly")


def check_idle(state, stage):
    require(state["camera"]["state"] == "closed", "camera_not_closed")
    require(state["audio"]["recording"] is False, "recording_unexpected")
    require(state["audio"].get("state") == "idle", "audio_not_idle")
    require(state["ptz"]["mode"] == "off", "ptz_not_off")
    require(state["kimi"].get("available") is False, "provider_not_disabled")
    require(state["kimi"].get("running", 0) == 0 and state["kimi"]["metrics"].get("requests", 0) == 0,
            "model_request_observed")
    local = state.get("local_speech")
    if local is not None:
        require(not local.get("active") and not local.get("ready") and not local.get("warmup_completed"),
                "local_voice_became_active")
        require(local.get("phase") == "disabled", "local_voice_policy_not_disabled")
    stage["idle_checks"] = {"camera": "closed", "audio": "idle", "ptz": "off",
                            "provider_available": False, "model_requests": 0,
                            "local_voice": "disabled" if local is not None else "not_in_old_api"}


def learner_row(state, lid):
    rows = [row for row in state["learners"] if row["learner_id"] == lid]
    require(len(rows) == 1, "learner_missing_or_duplicated")
    return rows[0]


def assert_uncompleted(session):
    state = session["state"]
    require(session["status"] != "finished", "untested_session_became_finished")
    require(state.get("stage") != "completed", "untested_plan_became_completed_stage")
    require(not state.get("reported_result") and not state.get("attempts"), "untested_plan_became_observation")
    require(not state.get("pending_step"), "unaccepted_plan_became_accepted_step")
    require(not state.get("completed_steps") and not state.get("completed_experiments"), "plan_became_completion")


def snapshot_file(path, lid, sid, *, archived=False):
    """Observe an exited workstation's database or its standalone SQLite backup."""
    require(path.is_file(), "fixture_database_missing")
    query = "?mode=ro&immutable=1" if archived else "?mode=ro"
    with closing(sqlite3.connect(path.as_uri() + query, uri=True)) as db:
        db.row_factory = sqlite3.Row
        require([tuple(row) for row in db.execute("PRAGMA integrity_check")] == [("ok",)], "sqlite_integrity_failed")
        def rows(sql, args=()):
            return [dict(row) for row in db.execute(sql, args)]
        learner = rows("SELECT * FROM learners WHERE learner_id=?", (lid,))
        session = rows("SELECT * FROM sessions WHERE learner_id=? AND session_id=?", (lid, sid))
        require(len(learner) == len(session) == 1, "snapshot_identity_missing")
        state = json.loads(session[0]["state"])
        assert_uncompleted({**session[0], "state": state})
        # Neither synthetic profile performed a trial or accepted a plan.
        memories = rows("SELECT * FROM memories LIMIT 1")
        require(not memories, "untested_plan_entered_slow_memory")
        require(db.execute("SELECT count(*) FROM provider_runs").fetchone()[0] == 0, "persisted_model_run_observed")
        comparisons = rows("SELECT * FROM experiment_comparisons WHERE learner_id=? ORDER BY comparison_id", (lid,))
        events = rows("SELECT * FROM events WHERE learner_id=? ORDER BY event_id", (lid,))
        metadata = rows("SELECT * FROM education_event_meta WHERE learner_id=? ORDER BY event_id", (lid,))
        require(len(comparisons) == 1 and len(events) == len(metadata) == 2, "synthetic_source_count_changed")
        require(all(row["kind"] == "plan" and row["status"] == "active" for row in metadata), "plan_source_kind_or_status_changed")
        require(all(json.loads(row["content"]).get("accepted") is False for row in events), "plan_acceptance_changed")
        schema = rows("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name")
        semantic = {"learner": learner[0], "session_id": sid,
                    "activity_id": session[0]["activity_id"], "state": state,
                    "comparisons": comparisons, "events": events, "event_metadata": metadata,
                    "memories": memories}
        return {"semantic": semantic, "semantic_sha256": json_hash(semantic),
                "profiles": rows("SELECT learner_id,name FROM learners ORDER BY learner_id"),
                "session_status": session[0]["status"], "session_generation": session[0]["generation"],
                "schema_sha256": json_hash(schema), "schema": schema,
                "database_file_sha256": sha256(path), "sqlite_integrity": "ok"}


def database_snapshot(fixture, lid, sid):
    return snapshot_file(fixture / "runtime/data/simulator.sqlite3", lid, sid)


STAGES = {
    "new_create": ("current", "after-new-create"),
    "old_read_and_write": ("previous", "after-old-write"),
    "new_reopen_and_verify": ("current", "after-new-reopen"),
}


def exercise_profiles(launch, capture, report):
    with launch("current", "new_create") as (app, initial, stage):
        require(initial["learners"] == [], "fresh_fixture_not_empty")
        learner = app.call("POST", "/api/learners", {"name": NEW_NAME, "namespace": "simulator"})
        lid = learner["learner_id"]
        session = app.call("POST", "/api/sessions", {"learner_id": lid, "resume": True})
        sid = session["session_id"]
        comparison_path = f"/api/learners/{lid}/sessions/{sid}/comparisons"
        saved = app.call("POST", comparison_path, COMPARISON)
        require(saved["item"]["source_type"] == "simulated" and saved["item"]["hardware_verified"] is False,
                "comparison_not_simulated")
        require(saved["item"]["pending_plan"] == COMPARISON["pending_plan"], "initial_plan_changed")
        require(app.call("GET", comparison_path)["items"] == [saved["item"]], "comparison_readback_failed")
        state = app.call("GET", "/api/state")
        check_idle(state, stage)
        assert_uncompleted(state["session"])
        require(app.call("GET", f"/api/learners/{lid}/memories") == [], "unexpected_initial_slow_memory")
        stage.update(learner_id=lid, session_id=sid, comparison_id=saved["item"]["comparison_id"],
                     plans_unexecuted_and_unaccepted=True)
    baseline = capture("new_create", lid, sid)

    with launch("previous", "old_read_and_write") as (app, initial, stage):
        require(learner_row(initial, lid)["name"] == NEW_NAME, "old_could_not_read_new_learner")
        older = app.call("POST", "/api/learners", {"name": OLD_NAME, "namespace": "simulator"})
        old_lid = older["learner_id"]
        require(old_lid != lid, "old_reused_learner_id")
        state = app.call("GET", "/api/state")
        check_idle(state, stage)
        require(learner_row(state, old_lid)["name"] == OLD_NAME and learner_row(state, lid)["name"] == NEW_NAME,
                "old_shared_api_readback_failed")
        stage.update(original_learner_read=True, new_learner_id=old_lid,
                     stable_api_write_readback=True, new_feature_api_called=False)
    after_old = capture("old_read_and_write", lid, sid)
    require(after_old["semantic"] == baseline["semantic"], "old_changed_new_comparison_or_plan_data")

    with launch("current", "new_reopen_and_verify") as (app, initial, stage):
        require(learner_row(initial, lid)["name"] == NEW_NAME and learner_row(initial, old_lid)["name"] == OLD_NAME,
                "new_could_not_read_both_generations")
        resumed = app.call("POST", "/api/sessions", {"learner_id": lid, "resume": True})
        require(resumed["session_id"] == sid, "original_session_not_resumed")
        require(app.call("GET", comparison_path)["items"] == [saved["item"]], "new_comparison_projection_changed")
        state = app.call("GET", "/api/state")
        check_idle(state, stage)
        assert_uncompleted(state["session"])
        require(state["session"]["state"] == baseline["semantic"]["state"], "new_task_state_changed")
        require(app.call("GET", f"/api/learners/{lid}/memories") == [], "new_promoted_plan_to_slow_memory")
        require(app.call("GET", f"/api/learners/{old_lid}/memories") == [], "old_learner_has_unexpected_memory")
        stage.update(both_learners_read=True, comparison_unchanged=True,
                     plan_uncompleted=True, slow_memories_empty=True)
    final = capture("new_reopen_and_verify", lid, sid)
    require(final["semantic"] == baseline["semantic"], "reopen_changed_new_comparison_or_plan_data")
    report.update(comparison_and_plan_semantics_preserved=True, semantic_sha256=baseline["semantic_sha256"],
                  schema_unchanged_across_stages=baseline["schema_sha256"] == after_old["schema_sha256"] == final["schema_sha256"],
                  old_learner_id=old_lid, new_learner_id=lid)


def run(root, output):
    require(os.name == "nt", "windows_binary_smoke_requires_windows")
    require(output.is_relative_to(root / "runtime/goal-baselines/20261104"), "output_must_be_under_owned_baseline_directory")
    require(not output.exists(), "output_already_exists")
    new, old = root / NEW_BINARY, root / OLD_BINARY
    require(sha256(new) == NEW_SHA256, "frozen_new_executable_hash_mismatch")
    require(sha256(old) == OLD_SHA256, "installed_old_executable_hash_mismatch")
    output.mkdir(parents=True, exist_ok=False)
    fixture = output / "fixture"
    (fixture / "runtime").mkdir(parents=True)
    write_json(fixture / "runtime/local-speech-policy.json",
               {"protocol_version": 1, "mode": "disabled", "warmup": "disabled"})
    # There is no browser/UI acceptance in this test and no real UI assets are
    # needed for API startup. No prompts, model files or service descriptors are staged.
    (fixture / "frontend/dist").mkdir(parents=True)
    (fixture / "frontend/dist/index.html").write_text("<!doctype html><title>Synthetic compatibility fixture</title>", encoding="utf-8")
    env = isolated_environment(fixture)
    report = {"test_type": "new_old_new_database_compatibility", "passed": False,
              "binaries": {"new": {"path": NEW_BINARY, "sha256": NEW_SHA256, "frozen_test_count": 566},
                           "old": {"path": OLD_BINARY, "sha256": OLD_SHA256, "reported_installed_test_count": 261}},
              "synthetic_fixture_only": True, "production_database_opened": False,
              "production_credentials_read": False, "sql_writes_by_probe": False,
              "devices_requested": False, "model_requests_requested": False, "browser_opened": False,
              "environment": "allowlisted OS paths plus fresh empty provider home and PATH; no host credentials inherited",
              "local_speech_policy": "disabled", "stages": [],
              "scope": "startup/migrations, stable learner HTTP read/write and preservation of new comparison/plan data; not all downgrade operations"}
    try:
        def launch(role, label):
            return workstation(new if role == "current" else old, fixture, env, report, label)

        def capture(label, lid, sid):
            snapshot = database_snapshot(fixture, lid, sid)
            write_json(output / (STAGES[label][1]+".json"), snapshot)
            return snapshot

        exercise_profiles(launch, capture, report)
        require(sha256(new) == NEW_SHA256 and sha256(old) == OLD_SHA256, "input_executable_changed")
        report.update(passed=True, installed_executable_unchanged=True, frozen_new_executable_unchanged=True)
    except Exception as error:
        report.update(error_type=type(error).__name__,
                      error_code=str(error) if isinstance(error, SmokeFailure) else "unexpected_exception_no_body_logged")
    finally:
        report["checked_at"] = datetime.datetime.now(datetime.timezone.utc).isoformat()
        write_json(output / "report.json", report)
        print(json.dumps({"passed": report["passed"], "stages": len(report["stages"]),
                          "report": str(output / "report.json"), "error_code": report.get("error_code")}))
    return 0 if report["passed"] else 1


def release_identity(bundle):
    return {"git": bundle.candidate["git"], "candidate_manifest_sha256": bundle.manifest_sha256,
            "build_report_sha256": bundle.build_sha256, "executable_sha256": bundle.candidate["executable"]["sha256"],
            "source_input_attestation": bundle.source_input_attestation}


def pinned_pair(args):
    from release_install_smoke import ensure, previous_spec, verify_bundle

    current = verify_bundle(args.root, args.bundle, args.manifest_sha256, args.build_report_sha256)
    previous = previous_spec(args)
    ensure(current.source_input_attestation == "MATCHED", "Current build requires schema v2 source attestation")
    ensure(current.root.resolve() != previous.root.resolve() and current.directory.resolve() != previous.directory.resolve(),
           "Each release requires its own source checkout and bundle")
    for field in ("git", "candidate_manifest_sha256", "build_report_sha256", "executable_sha256"):
        ensure(release_identity(current)[field] != release_identity(previous)[field], "Identical release input: "+field)
    return {"current": current, "previous": previous}


def fixture_database_bytes(project):
    # Closed-program byte preservation includes any SQLite journals still on disk.
    directory = project / "runtime/data"
    if not directory.exists():
        return {}
    files = {}
    for path in directory.iterdir():
        if re.fullmatch(r"[^/]+[.]sqlite3(?:-wal|-shm|-journal)?", path.name):
            require(path.is_file() and not path.is_symlink(), "invalid_fixture_database_file")
            files[path.name] = sha256(path)
    return files


def capture_archive(project, output, label, lid, sid, report):
    from release_artifacts import hash_file

    stem = STAGES[label][1]
    source = project / "runtime/data/simulator.sqlite3"
    try:
        snapshot = snapshot_file(source, lid, sid)
    except sqlite3.DatabaseError as error:
        raise SmokeFailure("product_sqlite_snapshot_unreadable") from error
    raw, archive = output / (stem+".json"), output / (stem+".sqlite3")
    write_json(raw, snapshot)
    archive.touch(exist_ok=False)
    # SQLite backup includes committed WAL contents. The only writable connection
    # in this probe is to a new evidence file outside the installation.
    with closing(sqlite3.connect(source.as_uri()+"?mode=ro", uri=True)) as reader, closing(sqlite3.connect(archive)) as writer:
        reader.backup(writer)
    report["snapshots"][label] = {"json_sha256": hash_file(raw), "json_bytes": raw.stat().st_size,
                                  "database_sha256": hash_file(archive), "database_bytes": archive.stat().st_size}
    return snapshot


def exercise_candidate(bundles, powershell, output, report, control):
    from release_install_smoke import InstallFixture, ensure, installed_files, public_program_command

    fixture = InstallFixture.create("ai-tutor-db-compat-")
    project = fixture.path / "installed project 学习"
    report["cleanup"] = {"fixture_removed": False, "owned_product_processes_reaped": False}
    try:
        (project / "runtime").mkdir(parents=True)
        write_json(project / "runtime/local-speech-policy.json",
                   {"protocol_version": 1, "mode": "disabled", "warmup": "disabled"})
        env = isolated_environment(project)
        account = Path(env["LOCALAPPDATA"])

        @contextmanager
        def launch(role, label):
            bundle = bundles[role]
            before = fixture_database_bytes(project)
            placement = {"stage": label, "role": role, "database_before": before}
            report["installations"].append(placement)
            receipt = public_program_command(powershell, control, account, project, bundle, "install")
            placement.update(receipt=receipt, managed_sha256=installed_files(project), database_after=fixture_database_bytes(project))
            require(receipt["exit_code"] == 0 and receipt["installation"]["status"] == "published", "frozen_program_install_failed")
            require(placement["managed_sha256"] == bundle.expected, "installed_program_inventory_mismatch")
            require(placement["database_after"] == before, "program_install_changed_database_bytes")
            exe = project / "bin/ai-tutor.exe"
            with workstation(exe, project, env, report, label) as (app, initial, stage):
                stage.update(role=role, executable_sha256=sha256(exe))
                yield app, initial, stage
            require(not (project / "runtime/server.json").exists(), "owned_descriptor_still_present")
            stage["executable_after_shutdown_sha256"] = sha256(exe)
            require(stage["executable_after_shutdown_sha256"] == bundle.expected["bin/ai-tutor.exe"], "executed_program_changed")

        exercise_profiles(launch, lambda label, lid, sid: capture_archive(project, output, label, lid, sid, report), report)
    finally:
        with fixture.handles:
            stages = [row for row in report["stages"] if "pid" in row]
            reaped = all(row.get("owned_process_reaped") is True for row in stages)
            report["cleanup"]["owned_product_processes_reaped"] = reaped
            ensure(reaped, "Database process cleanup was not confirmed")
            fixture.remove()
            report["cleanup"]["fixture_removed"] = True


def check_profile_sources(snapshot, report, label):
    sem = snapshot["semantic"]
    first, older = report["new_learner_id"], report["old_learner_id"]
    require(isinstance(first, str) and first and isinstance(older, str) and older and first != older, "invalid_fixture_learners")
    expected = [{"learner_id": first, "name": NEW_NAME}]
    if label != "new_create":
        expected.append({"learner_id": older, "name": OLD_NAME})
    require(snapshot["profiles"] == sorted(expected, key=lambda row: row["learner_id"]), "stored_profiles_differ")
    creation = report["stages"][0]
    lid, sid, cid = creation["learner_id"], creation["session_id"], creation["comparison_id"]
    require(lid == first == sem["learner"]["learner_id"] and sem["session_id"] == sid
            and sem["learner"]["name"] == NEW_NAME, "stored_profile_identity_mismatch")
    comparison, = sem["comparisons"]
    require(comparison["comparison_id"] == cid and comparison["learner_id"] == lid and comparison["session_id"] == sid
            and comparison["submission_id"] == COMPARISON["submission_id"] and comparison["source_type"] == "simulated"
            and comparison["namespace"] == "simulator" and comparison["active"] == 1
            and comparison["observation_id"] is None, "invalid_active_comparison_receipt")
    events = {row["event_id"]: row for row in sem["events"]}
    meta = {row["event_id"]: row for row in sem["event_metadata"]}
    require(set(events) == set(meta) == {comparison["untested_id"], comparison["pending_id"]}
            and len(events) == 2, "plan_sources_not_linked_to_comparison")
    for kind in ("untested", "pending"):
        eid = comparison[kind+"_id"]
        event, descriptor = events[eid], meta[eid]
        content = json.loads(event["content"])
        require(event["learner_id"] == descriptor["learner_id"] == lid and event["session_id"] == descriptor["session_id"] == sid
                and descriptor["namespace"] == "simulator" and descriptor["version"] == comparison[kind+"_version"]
                and descriptor["status"] == "active" and descriptor["kind"] == "plan" and event["source_type"] == "simulated"
                and content["comparison_id"] == cid and content["accepted"] is False and content["hardware_verified"] is False,
                "stored_plan_source_binding_changed")
        if kind == "pending":
            require(content["pending_plan"] == COMPARISON["pending_plan"], "stored_pending_plan_changed")
        else:
            require(content["trials"] == COMPARISON["trials"] and content["comparison_context"] ==
                    {key: COMPARISON[key] for key in ("question", "changed_variable", "conditions")}, "stored_untested_trials_changed")


def check_candidate_observations(report, bundles, output):
    """Re-open three standalone SQLite backups; derive facts before exporting counts."""
    from release_artifacts import check_hash, checked_path, hash_file, read_json
    from release_install_smoke import copy_checked

    require(report["releases"] == {role: release_identity(bundle) for role, bundle in bundles.items()},
            "receipt_release_pins_differ")
    require(report["test_type"] == "pinned_database_compatibility" and type(report["schema_version"]) is int
            and report["schema_version"] == 1 and isinstance(report["run_id"], str)
            and re.fullmatch("[0-9a-f]{32}", report["run_id"]) and report["synthetic_fixture_only"] is True
            and report["fixture_sql_writes_by_probe"] is False, "invalid_database_receipt")
    require(all(report["cleanup"].get(key) is True for key in ("fixture_removed", "owned_product_processes_reaped")),
            "unclean_database_fixture")
    require([r["stage"] for r in report["installations"]] == list(STAGES) == [r["stage"] for r in report["stages"]]
            and set(report["snapshots"]) == set(STAGES), "missing_or_reordered_database_stages")
    baseline = prior = None
    for label, placement, stage in zip(STAGES, report["installations"], report["stages"]):
        role, stem = STAGES[label]
        bundle = bundles[role]
        pin = bundle.expected["bin/ai-tutor.exe"]
        receipt = placement["receipt"]
        require(placement["role"] == stage["role"] == role and placement["managed_sha256"] == bundle.expected
                and type(receipt["exit_code"]) is int and receipt["exit_code"] == 0
                and receipt["installation"]["status"] == "published" and receipt["installation"]["phase"] == "complete"
                and receipt["bundle"]["git"] == bundle.candidate["git"]
                and receipt["bundle"]["candidate_manifest_sha256"] == bundle.manifest_sha256
                and receipt["bundle"]["build_report_sha256"] == bundle.build_sha256, "wrong_installed_release")
        before = placement["database_before"]
        require(isinstance(before, dict) and before == placement["database_after"] and
                (before == {} if prior is None else before.get("simulator.sqlite3") == prior["database_file_sha256"]),
                "installation_database_byte_chain_broken")
        require(stage["checks_passed"] is True and stage["descriptor_bound"] is True and stage["hidden"] is True
                and type(stage["pid"]) is int and stage["pid"] > 0 and type(stage["port"]) is int and 0 < stage["port"] < 65536
                and stage["owned_process_reaped"] is True and stage["forced_owned_process_stop"] is False
                and stage["shutdown_http_accepted"] is True and type(stage["exit_code"]) is int and stage["exit_code"] == 0
                and stage["executable_sha256"] == stage["executable_after_shutdown_sha256"] == pin, "unbound_database_process")
        idle = stage["idle_checks"]
        require(idle["camera"] == "closed" and idle["audio"] == "idle" and idle["ptz"] == "off"
                and idle["provider_available"] is False and type(idle["model_requests"]) is int and idle["model_requests"] == 0
                and idle["local_voice"] in ("disabled", "not_in_old_api"), "database_smoke_not_idle")
        files = report["snapshots"][label]
        raw = checked_path(output / (stem+".json"))
        archive = checked_path(output / (stem+".sqlite3"))
        measured, _ = read_json(raw, expected_hash=files["json_sha256"])
        require(raw.stat().st_size == files["json_bytes"] and archive.stat().st_size == files["database_bytes"],
                "archived_database_size_differs")
        # SQLite opens by pathname. Query the exact copy whose bytes were verified,
        # even if another process replaces the retained original during review.
        with tempfile.TemporaryDirectory(prefix="ai-tutor-db-review-") as private:
            verified = Path(private).resolve()/"snapshot.sqlite3"
            copy_checked(archive, verified, files["database_sha256"])
            evidence = snapshot_file(verified, report["new_learner_id"], report["stages"][0]["session_id"], archived=True)
            check_hash("queried SQLite backup", files["database_sha256"], evidence["database_file_sha256"])
        check_hash("retained SQLite backup after review", files["database_sha256"], hash_file(archive))
        # SQLite's online backup writes its own file header. Compare every captured
        # logical/schema field; the original file hash links to the next install.
        require(re.fullmatch("[0-9a-f]{64}", measured["database_file_sha256"]) and
                {**evidence, "database_file_sha256": measured["database_file_sha256"]} == measured, "snapshot_does_not_match_database")
        check_profile_sources(evidence, report, label)
        if baseline is None:
            baseline = evidence["semantic"]
        require(evidence["semantic"] == baseline and evidence["semantic_sha256"] == report["semantic_sha256"],
                "cross_version_business_rows_differ")
        prior = measured
    create, older, final = report["stages"]
    require(create["plans_unexecuted_and_unaccepted"] is True and older["new_learner_id"] == report["old_learner_id"]
            and older["original_learner_read"] is True and older["stable_api_write_readback"] is True
            and older["new_feature_api_called"] is False and final["both_learners_read"] is True
            and final["comparison_unchanged"] is True and final["plan_uncompleted"] is True
            and final["slow_memories_empty"] is True and report["comparison_and_plan_semantics_preserved"] is True,
            "missing_cross_version_http_observations")
    return {"schema_version": 1, "kind": "public_database_compatibility", "status": "PASS", "run_id": report["run_id"],
            "releases": {role: release_identity(bundle) for role, bundle in bundles.items()},
            "program_installations": 3, "normal_process_exits": 3,
            "verified_sqlite_backups": 3, "synthetic_profiles_after_reopen": 2, "preserved_comparisons": 1,
            "preserved_unaccepted_plan_sources": 2, "semantic_sha256": report["semantic_sha256"], "cleanup_confirmed": True}


def candidate_command(argv):
    from release_artifacts import check_hash, checked_path, read_json
    from release_evidence import file_record
    from release_install_smoke import InstallAssertion, MissingEnvironment, ensure, verify_bundle

    command = argv[0]
    cli = argparse.ArgumentParser(description="Check separately pinned release packages with a fresh synthetic simulator SQLite database.")
    for name in ("root", "bundle", "previous-root", "previous-bundle", "previous-spec"):
        cli.add_argument("--"+name, type=Path, required=name in ("root", "bundle"))
    for name in ("manifest-sha256", "build-report-sha256", "previous-manifest-sha256", "previous-build-sha256"):
        cli.add_argument("--"+name, required=not name.startswith("previous-"))
    if command == "candidate":
        cli.add_argument("--local-synthetic", action="store_true", required=True)
        cli.add_argument("--output", required=True, type=Path)
        cli.add_argument("--powershell", type=Path)
    else:
        cli.add_argument("--report", required=True, type=Path)
        cli.add_argument("--report-sha256", required=True)
    args = cli.parse_args(argv[1:])
    bundles = pinned_pair(args)
    if command == "review":
        record, digest = read_json(args.report, expected_hash=args.report_sha256)
        require(record["status"] == "PASS" and record["reason"] is None, "successful_database_receipt_required")
        result = check_candidate_observations(record, bundles, args.report.absolute().parent)
        retained = file_record(args.report)
        check_hash("database report after review", digest, retained["sha256"])
        result.update(report_sha256=digest, report_bytes=retained["bytes"])
        print(json.dumps(result))
        return 0

    output = checked_path(args.output.absolute().parent, directory=True).resolve(strict=True) / args.output.name
    for bundle in bundles.values():
        for source in (bundle.root.resolve(), bundle.directory.resolve()):
            ensure(not output.is_relative_to(source) and not source.is_relative_to(output), "Database evidence must be independent of both releases")
    output.mkdir(exist_ok=False)
    report = {"schema_version": 1, "test_type": "pinned_database_compatibility", "run_id": uuid.uuid4().hex,
              "status": "NOT_RUN", "reason": "EXECUTOR_ERROR", "synthetic_fixture_only": True, "fixture_sql_writes_by_probe": False,
              "releases": {role: release_identity(bundle) for role, bundle in bundles.items()}, "stages": [], "installations": [],
              "snapshots": {}, "cleanup": {"fixture_created": False}}
    code = 3
    try:
        if platform.system() != "Windows" or platform.machine().casefold() not in ("amd64", "x86_64"):
            raise MissingEnvironment("windows_x64_required")
        ensure(args.powershell is None or args.powershell.is_absolute(), "Specify an absolute PowerShell executable")
        powershell = args.powershell or shutil.which("powershell.exe")
        if not powershell or not Path(powershell).is_file():
            raise MissingEnvironment("windows_powershell_required")
        try:
            exercise_candidate(bundles, powershell, output, report, Path(__file__).resolve().parents[2])
        finally:
            # Always re-open exactly the original inputs, even if the external
            # previous-spec file was moved or rewritten while the programs ran.
            for role, bundle in bundles.items():
                verify_bundle(bundle.root, bundle.directory, bundle.manifest_sha256, bundle.build_sha256, previous=role == "previous")
        check_candidate_observations(report, bundles, output)
        report.update(status="PASS", reason=None)
        code = 0
    except MissingEnvironment as error:
        report.update(reason="ENV_REQUIRED", observation=str(error))
        code = 2
    except (SmokeFailure, InstallAssertion) as error:
        report.update(status="FAIL", reason="PRODUCT_ASSERTION", observation=str(error))
        code = 1
    except (OSError, ValueError, KeyError, TypeError, sqlite3.Error, subprocess.SubprocessError) as error:
        report.update(observation=str(error))
    write_json(output / "report.json", report)
    print(json.dumps({"status": report["status"], "reason": report["reason"]}))
    return code


def main():
    if sys.argv[1:2] in (["candidate"], ["review"]):
        from release_install_smoke import MissingEnvironment
        try:
            return candidate_command(sys.argv[1:])
        except MissingEnvironment:
            print(json.dumps({"status": "NOT_RUN", "reason": "ENV_REQUIRED"}))
            return 2
        except (SmokeFailure, OSError, ValueError, KeyError, TypeError, sqlite3.Error, subprocess.SubprocessError):
            print(json.dumps({"status": "NOT_RUN", "reason": "INVALID_EVIDENCE"}))
            return 3
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--local-synthetic", action="store_true", required=True)
    args = parser.parse_args()
    return run(args.root.resolve(), args.output.resolve())


if __name__ == "__main__":
    raise SystemExit(main())
