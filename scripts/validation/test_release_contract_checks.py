"""Guard candidate attribution when the named product tests change or get skipped."""
import io
import subprocess
import unittest
from unittest.mock import patch
from release_contract_checks import execute_named_tests, libtest_rows
from release_artifacts import ArtifactError


class NamedChecks(unittest.TestCase):
    def test_browser_children_are_serial_and_their_stdout_keeps_named_receipts(self):
        observed = []
        def noisy_child(argv, **kwargs):
            name = argv[-1]
            self.assertNotIn("--test-threads=1", argv)
            self.assertIn("--show-output", argv)
            self.assertEqual(set(argv) & {"web_a", "web_b"}, {name})
            observed.append(name)
            return subprocess.CompletedProcess(argv, 0, f"child stdout\ntest {name} ... ok\n".encode())
        log = io.BytesIO()
        with patch("release_contract_checks.subprocess.run", side_effect=noisy_child):
            rows, failures = execute_named_tests("libtest", ["web_a", "web_b"], ".", {}, True, log)
        self.assertEqual((observed, rows, failures), (["web_a", "web_b"], {"web_a":"ok", "web_b":"ok"}, []))
        self.assertEqual(log.getvalue().count(b"child stdout"), 2)

    def test_checks_exact_named_rows_including_real_failures(self):
        rows, failed = libtest_rows(["current", "stale"], "test current ... ok\ntest stale ... FAILED\n", 101)
        self.assertEqual(rows, {"current": "ok", "stale": "FAILED"})
        self.assertEqual(failed, ["stale"])

    def test_zero_ignored_duplicate_and_wrong_exit_never_supply_a_pass(self):
        for output, code in [("running 0 tests\n", 0), ("test expected ... ignored, needs hardware\n", 0),
                             ("test expected ... ok\ntest expected ... ok\n", 0), ("test other ... ok\n", 0),
                             ("test expected ... FAILED\n", 0), ("test expected ... ok\n", 101)]:
            with self.subTest(output=output), self.assertRaises(ArtifactError):
                libtest_rows(["expected"], output, code)


if __name__ == "__main__":
    unittest.main()
