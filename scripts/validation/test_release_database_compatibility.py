"""Synthetic fixture tests for the dual-release evidence checker; no fixture EXE is run."""
import copy
from contextlib import closing, redirect_stdout
import io
import json
from pathlib import Path
import sqlite3
import tempfile
import unittest
from unittest.mock import patch

import database_compatibility_smoke as smoke
from release_artifacts import ArtifactError, hash_file
from test_release_ci_export import attested_bundle
from test_release_install_smoke import synthetic_bundle


def create_plan_database(path):
    path.parent.mkdir(parents=True)
    with closing(sqlite3.connect(path)) as db:
        db.executescript("""
        CREATE TABLE learners(learner_id TEXT PRIMARY KEY, name TEXT);
        CREATE TABLE sessions(learner_id TEXT, session_id TEXT, activity_id TEXT, state TEXT, status TEXT, generation INTEGER);
        CREATE TABLE memories(learner_id TEXT, memory_id TEXT);
        CREATE TABLE provider_runs(request_id TEXT);
        CREATE TABLE experiment_comparisons(comparison_id TEXT, learner_id TEXT, session_id TEXT, submission_id TEXT,
          source_type TEXT, namespace TEXT, active INTEGER, observation_id TEXT, untested_id TEXT, pending_id TEXT,
          untested_version INTEGER, pending_version INTEGER);
        CREATE TABLE events(event_id TEXT, learner_id TEXT, session_id TEXT, source_type TEXT, content TEXT);
        CREATE TABLE education_event_meta(event_id TEXT, learner_id TEXT, session_id TEXT, namespace TEXT,
          version INTEGER, status TEXT, kind TEXT);
        INSERT INTO sessions VALUES('sim-1','session-1','act-1','{}','idle',0);
        """)
        db.execute("INSERT INTO learners VALUES('sim-1',?)", (smoke.NEW_NAME,))
        db.execute("INSERT INTO experiment_comparisons VALUES('c1','sim-1','session-1',?,'simulated','simulator',1,NULL,'e1','e2',1,1)",
                   (smoke.COMPARISON["submission_id"],))
        context = {key: smoke.COMPARISON[key] for key in ("question", "conditions", "changed_variable")}
        for eid, plan in (("e1", {"comparison_context": context, "trials": smoke.COMPARISON["trials"]}),
                          ("e2", {"pending_plan": smoke.COMPARISON["pending_plan"]})):
            content = {"comparison_id": "c1", "accepted": False, "hardware_verified": False, **plan}
            db.execute("INSERT INTO events VALUES(?,'sim-1','session-1','simulated',?)", (eid, json.dumps(content)))
            db.execute("INSERT INTO education_event_meta VALUES(?,'sim-1','session-1','simulator',1,'active','plan')", (eid,))
        db.commit()


class CandidateDatabaseTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        temp = tempfile.TemporaryDirectory(prefix="database packages ")
        cls.addClassCleanup(temp.cleanup)
        base = Path(temp.name)
        cls.current = attested_bundle(base/"current")
        cls.previous = synthetic_bundle(base/"previous", "old DB fixture", ["bin/local-speech/previous.py"], previous=True)
        cls.bundles = {"current": cls.current, "previous": cls.previous}
        cls.base = base

    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=self.base)
        self.addCleanup(temp.cleanup)
        self.work = Path(temp.name)
        self.args = ["--root", str(self.current.root), "--bundle", str(self.current.directory),
                     "--manifest-sha256", self.current.manifest_sha256, "--build-report-sha256", self.current.build_sha256,
                     "--previous-root", str(self.previous.root), "--previous-bundle", str(self.previous.directory),
                     "--previous-manifest-sha256", self.previous.manifest_sha256, "--previous-build-sha256", self.previous.build_sha256]

    def record(self):
        project = self.work/"synthetic root"
        output = self.work/"receipts"
        output.mkdir()
        path = project/"runtime/data/simulator.sqlite3"
        report = {"schema_version": 1, "test_type": "pinned_database_compatibility", "run_id": "1"*32,
                  "synthetic_fixture_only": True, "fixture_sql_writes_by_probe": False, "status": "PASS", "reason": None,
                  "releases": {role: smoke.release_identity(bundle) for role, bundle in self.bundles.items()},
                  "snapshots": {}, "stages": [], "installations": [],
                  "cleanup": {"fixture_removed": True, "owned_product_processes_reaped": True},
                  "old_learner_id": "sim-2", "new_learner_id": "sim-1", "comparison_and_plan_semantics_preserved": True}
        for label, (role, _) in smoke.STAGES.items():
            bundle = self.bundles[role]
            before = smoke.fixture_database_bytes(project)
            receipt = {"exit_code": 0, "installation": {"status": "published", "phase": "complete"},
                       "bundle": {"git": bundle.candidate["git"], "candidate_manifest_sha256": bundle.manifest_sha256,
                                  "build_report_sha256": bundle.build_sha256}}
            report["installations"].append({"stage": label, "role": role, "database_before": before, "database_after": before,
                                            "receipt": receipt, "managed_sha256": bundle.expected})
            stage = {"stage": label, "role": role, "checks_passed": True, "descriptor_bound": True, "hidden": True,
                     "pid": 391, "port": 5150, "owned_process_reaped": True, "forced_owned_process_stop": False,
                     "shutdown_http_accepted": True, "exit_code": 0, "executable_sha256": bundle.expected["bin/ai-tutor.exe"],
                     "executable_after_shutdown_sha256": bundle.expected["bin/ai-tutor.exe"],
                     "idle_checks": {"camera": "closed", "audio": "idle", "ptz": "off", "provider_available": False,
                                     "model_requests": 0, "local_voice": "disabled"}}
            if label == "new_create":
                create_plan_database(path)
                stage.update(plans_unexecuted_and_unaccepted=True, learner_id="sim-1", session_id="session-1", comparison_id="c1")
            elif role == "previous":
                with closing(sqlite3.connect(path)) as db:
                    db.execute("INSERT INTO learners VALUES('sim-2',?)", (smoke.OLD_NAME,))
                    db.commit()
                stage.update(original_learner_read=True, new_learner_id="sim-2", stable_api_write_readback=True, new_feature_api_called=False)
            else:
                stage.update(both_learners_read=True, comparison_unchanged=True, plan_uncompleted=True, slow_memories_empty=True)
            report["stages"].append(stage)
            snap = smoke.capture_archive(project, output, label, "sim-1", "session-1", report)
            report["semantic_sha256"] = snap["semantic_sha256"]
        return output, report

    def test_each_package_needs_both_independent_pins_and_different_programs(self):
        for flag in ("--manifest-sha256", "--build-report-sha256", "--previous-manifest-sha256", "--previous-build-sha256"):
            args = self.args.copy()
            args[args.index(flag)+1] = "0"*64
            with self.subTest(flag=flag), self.assertRaisesRegex(ArtifactError, "SHA-256 mismatch"):
                smoke.candidate_command(["candidate", *args, "--local-synthetic", "--output", str(self.work/"unused")])
        identity_args = self.args[:self.args.index("--previous-root")] + [
            "--previous-root", str(self.current.root), "--previous-bundle", str(self.current.directory),
            "--previous-manifest-sha256", self.current.manifest_sha256, "--previous-build-sha256", self.current.build_sha256]
        with self.assertRaisesRegex(ArtifactError, "own source checkout"):
            smoke.candidate_command(["candidate", *identity_args, "--local-synthetic", "--output", str(self.work/"unused")])
        self.assertFalse((self.work/"unused").exists())

    def test_no_windows_or_inputs_overlapping_either_release(self):
        with patch.object(smoke.platform, "system", return_value="Linux"), redirect_stdout(io.StringIO()):
            out = self.work/"evidence"
            self.assertEqual(smoke.candidate_command(["candidate", *self.args, "--local-synthetic", "--output", str(out)]), 2)
            report = json.loads((out/"report.json").read_text())
            self.assertEqual((report["status"], report["reason"], report["stages"]), ("NOT_RUN", "ENV_REQUIRED", []))
            for bad in (self.current.directory/"unused", self.previous.root/"unused"):
                with self.assertRaisesRegex(ArtifactError, "independent of both"):
                    smoke.candidate_command(["candidate", *self.args, "--local-synthetic", "--output", str(bad)])
                self.assertFalse(bad.exists())
            with self.assertRaises(FileExistsError):
                smoke.candidate_command(["candidate", *self.args, "--local-synthetic", "--output", str(out)])

    def test_relocated_receipt_reopens_three_sqlite_archives_and_projects_only_facts(self):
        output, report = self.record()
        relocated = self.work/"relocated"
        output.rename(relocated)
        path = relocated/"report.json"
        smoke.write_json(path, report)
        result = io.StringIO()
        with redirect_stdout(result):
            self.assertEqual(smoke.candidate_command(["review", *self.args, "--report", str(path), "--report-sha256", hash_file(path)]), 0)
        public = json.loads(result.getvalue())
        self.assertEqual(public["verified_sqlite_backups"], 3)
        self.assertEqual(public["preserved_unaccepted_plan_sources"], 2)
        self.assertEqual(public["report_sha256"], hash_file(path))
        self.assertNotIn(smoke.OLD_NAME, json.dumps(public))
        self.assertNotIn(str(self.work), json.dumps(public))
        with self.assertRaisesRegex(ArtifactError, "SHA-256 mismatch"):
            smoke.candidate_command(["review", *self.args, "--report", str(path), "--report-sha256", "0"*64])

    def test_proof_rejects_wrong_stage_owner_mixed_programs_and_changed_install_database(self):
        output, report = self.record()
        for table, field, value in (("stages", "role", "current"), ("stages", "forced_owned_process_stop", True),
                                    ("stages", "exit_code", False), ("installations", "managed_sha256", {}),
                                    ("installations", "database_after", {})):
            altered = copy.deepcopy(report)
            altered[table][1][field] = value
            with self.subTest(table=table, field=field), self.assertRaises(smoke.SmokeFailure):
                smoke.check_candidate_observations(altered, self.bundles, output)
        report["stages"].pop()
        with self.assertRaisesRegex(smoke.SmokeFailure, "missing_or_reordered"):
            smoke.check_candidate_observations(report, self.bundles, output)

    def test_valid_sqlite_integrity_does_not_mask_missing_previous_learner_even_if_file_is_repinned(self):
        output, report = self.record()
        path = output/"after-old-write.sqlite3"
        with closing(sqlite3.connect(path)) as db:
            db.execute("DELETE FROM learners WHERE learner_id='sim-2'")
            db.commit()
            self.assertEqual(db.execute("PRAGMA integrity_check").fetchall(), [("ok",)])
        report["snapshots"]["old_read_and_write"]["database_sha256"] = hash_file(path)
        with self.assertRaisesRegex(smoke.SmokeFailure, "does_not_match_database"):
            smoke.check_candidate_observations(report, self.bundles, output)
        raw = output/"after-old-write.json"
        altered = json.loads(raw.read_text())
        altered["profiles"] = altered["profiles"][:1]
        raw.write_text(json.dumps(altered))
        report["snapshots"]["old_read_and_write"].update(json_sha256=hash_file(raw), json_bytes=raw.stat().st_size)
        with self.assertRaisesRegex(smoke.SmokeFailure, "stored_profiles_differ"):
            smoke.check_candidate_observations(report, self.bundles, output)

    def test_rehashed_wrong_link_or_accepted_plan_is_rejected(self):
        output, report = self.record()
        snapshot = json.loads((output/"after-new-create.json").read_text())
        original = copy.deepcopy(snapshot)
        snapshot["semantic"]["comparisons"][0]["pending_id"] = "unrelated"
        with self.assertRaisesRegex(smoke.SmokeFailure, "not_linked"):
            smoke.check_profile_sources(snapshot, report, "new_create")
        event = original["semantic"]["events"][1]
        content = json.loads(event["content"])
        content["pending_plan"]["accepted"] = True
        event["content"] = json.dumps(content)
        with self.assertRaisesRegex(smoke.SmokeFailure, "pending_plan_changed"):
            smoke.check_profile_sources(original, report, "new_create")

    def test_sqlite_review_rejects_a_slow_memory_for_the_previous_profile(self):
        output, report = self.record()
        path = output/"after-new-reopen.sqlite3"
        with closing(sqlite3.connect(path)) as db:
            db.execute("INSERT INTO memories VALUES(?,?)", ("sim-2", "unexpected synthetic memory"))
            db.commit()
        report["snapshots"]["new_reopen_and_verify"]["database_sha256"] = hash_file(path)
        with self.assertRaisesRegex(smoke.SmokeFailure, "untested_plan_entered_slow_memory"):
            smoke.check_candidate_observations(report, self.bundles, output)

    def test_sqlite_review_queries_pinned_bytes_and_rejects_an_original_changed_during_review(self):
        output, report = self.record()
        source = output/"after-new-create.sqlite3"
        original_snapshot = smoke.snapshot_file
        queried = []

        def observe(path, *args, **kwargs):
            if queried:
                return original_snapshot(path, *args, **kwargs)
            pinned = report["snapshots"]["new_create"]["database_sha256"]
            self.assertEqual(hash_file(path), pinned)
            queried.append(path)
            with closing(sqlite3.connect(source)) as db:
                db.execute("PRAGMA user_version = 42")
            self.assertNotEqual(hash_file(source), pinned)
            return original_snapshot(path, *args, **kwargs)

        with patch.object(smoke, "snapshot_file", side_effect=observe), self.assertRaisesRegex(ArtifactError, "SHA-256 mismatch"):
            smoke.check_candidate_observations(report, self.bundles, output)
        self.assertEqual(len(queried), 1)
        self.assertNotEqual(queried[0], source)
        self.assertFalse(queried[0].exists())

if __name__ == "__main__":
    unittest.main()
