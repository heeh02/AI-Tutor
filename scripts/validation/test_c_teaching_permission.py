import json
import importlib.util
from pathlib import Path
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from unittest.mock import patch

import c_teaching_permission as cli

helper = importlib.util.spec_from_file_location("parent_session", Path(__file__).parents[1] / "senior-teacher-session.py")
parent_session = importlib.util.module_from_spec(helper)
helper.loader.exec_module(parent_session)


class OperatorPermissionTest(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)

    def run_command(self, *args):
        return cli.run(cli.arguments(["--root", str(self.root), *args]))

    def grant(self, revision, *extra):
        return self.run_command("grant", "--expect-revision", str(revision), "--namespace", "simulator",
                                "--learner-id", "l1", "--session-id", "s1", "--ttl-seconds", "3600", *extra)

    def test_explicit_revision_and_exact_revoke_survive_restart(self):
        self.assertTrue(self.run_command("show")["uses_startup_environment"])
        session = self.grant(0)
        request = self.grant(1, "--request-id", "r1", "--generation", "3")
        self.assertNotIn("learner_id", json.dumps(self.run_command("show")))
        with self.assertRaisesRegex(ValueError, "stale_revision"):
            self.run_command("clear", "--expect-revision", "1")
        self.run_command("revoke", "--expect-revision", "2", "--grant-id", session["grant_id"])
        self.assertEqual(self.run_command("show")["grants"][0]["grant_id"], request["grant_id"])
        self.run_command("clear", "--expect-revision", "3")
        self.assertEqual(self.run_command("show")["revision"], 4)
        status = self.run_command("show")
        self.assertFalse(status["uses_startup_environment"])
        self.assertEqual([e["kind"] for e in status["operator_events"]], ["grant", "grant", "revoke", "clear"])
        self.assertEqual(status["operator_events"][2]["grant_id"], session["grant_id"])

    def test_competing_local_commands_have_one_revision_winner(self):
        def claim(_):
            try:
                return self.grant(0)["revision"]
            except ValueError as error:
                return str(error)
        with ThreadPoolExecutor(2) as pool:
            self.assertCountEqual(pool.map(claim, range(2)), [1, "stale_revision"])

    def test_invalid_input_or_duplicate_does_not_replace_existing_grant(self):
        self.grant(0)
        for args in [("--request-id", "r1"), ("--request-id", "r1", "--generation", "0"), ()]:
            with self.assertRaises(ValueError):
                self.grant(1, *args)
        path = self.root / "runtime/teaching-fallback-permission.json"
        doc = json.loads(path.read_bytes())
        self.assertEqual(doc["revision"], 1)
        doc["grants"][0]["scope"]["use_motion_checkbox"] = True
        path.write_text(json.dumps(doc))
        with self.assertRaises(ValueError):
            self.run_command("show")

    def test_parent_helper_renews_expired_grants_and_revokes_only_selected_scope(self):
        scope = {"namespace":"simulator", "learner_id":"l1", "session_id":"s1"}
        selected = {"scope":scope, "finished":False, "omni":True, "global":False}
        with patch.object(parent_session, "lesson", return_value=selected):
            self.grant(0)
            self.run_command("grant", "--expect-revision", "1", "--namespace", "simulator", "--learner-id", "l2",
                             "--session-id", "s2", "--ttl-seconds", "7200")
            later = time.time_ns() + 3601 * 1_000_000_000
            with patch.object(time, "time_ns", return_value=later):
                parent_session.configure(self.root, True, scope)
                parent_session.configure(self.root, True, scope)
                self.assertEqual(self.run_command("show")["revision"], 3)
                self.grant(3, "--request-id", "r1", "--generation", "2")
                parent_session.configure(self.root, False, scope)
                remaining = cli.read(self.root / "runtime/teaching-fallback-permission.json")["grants"]
                self.assertEqual([grant["scope"]["learner_id"] for grant in remaining], ["l2"])

    def test_parent_window_rechecks_its_displayed_child_and_legacy_authority(self):
        scope = {"namespace":"simulator", "learner_id":"l1", "session_id":"s1"}
        selected = {"scope":scope, "finished":False, "omni":True, "global":False}
        with patch.object(parent_session, "lesson", return_value=selected):
            with self.assertRaisesRegex(ValueError, "当前活动已切换"):
                parent_session.configure(self.root, True, dict(scope, learner_id="l2"))
            selected["global"] = True
            with self.assertRaisesRegex(ValueError, "全局启动授权"):
                parent_session.configure(self.root, False, scope)
            self.assertEqual(self.run_command("show")["revision"], 0)


if __name__ == "__main__":
    unittest.main()
