"""Guard candidate attribution when the named product tests change or get skipped."""
import unittest
from release_contract_checks import libtest_rows
from release_artifacts import ArtifactError


class NamedChecks(unittest.TestCase):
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
