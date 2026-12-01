from pathlib import Path
import tempfile
import unittest

import release_catalog_audit as audit


class CommandAuditTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="catalog parser ")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.name = "scripts/validation/probe.py"
        path = self.root / self.name
        path.parent.mkdir(parents=True)
        path.write_text("import argparse\nfrom pathlib import Path\np=argparse.ArgumentParser()\n"
                        "p.add_argument('--case',choices=['known'],required=True)\np.parse_args()\n"
                        "Path('must-not-run').write_text('would execute product')\n")
        self.case = {"case_id": "known", "argv": ["{python}", self.name, "--case", "known"],
                     "probe_files": [self.name], "input_files": []}

    def test_real_parser_runs_but_product_body_does_not(self):
        self.assertEqual(audit.command(self.root, self.case), "actual_argparse")
        self.assertFalse((self.root / "must-not-run").exists())

    def test_unknown_option_or_choice_is_rejected_before_product(self):
        for suffix in (["--wrong", "known"], ["--case", "renamed"]):
            with self.subTest(suffix=suffix), self.assertRaises(ValueError):
                audit.command(self.root, {**self.case, "argv": ["{python}", self.name, *suffix]})
        self.assertFalse((self.root / "must-not-run").exists())

    def test_empty_or_unregistered_driver_cannot_count_as_bound(self):
        for changed in ({"argv": []}, {"probe_files": []}, {"argv": ["{node}", "--test", "--test-reporter=tap"]}):
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                audit.command(self.root, {**self.case, **changed})


if __name__ == "__main__":
    unittest.main()
