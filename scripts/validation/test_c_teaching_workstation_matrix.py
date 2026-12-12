import json
from pathlib import Path
import tempfile
import unittest

import c_teaching_workstation_matrix as probe
from release_artifacts import ArtifactError


def report(mode):
    lines = [f"test {probe.TESTS[mode]} ... ok"]
    for case in sorted(probe.SCENARIOS):
        lines.append(probe.MARKER + json.dumps({"mode": mode, "scenario": case, "status": "PASS",
                     "fallback_dispatches": int(case in probe.FALLBACK), "validated_reply": case in probe.VALIDATED}))
    return lines


class TeachingMatrixProbeTests(unittest.TestCase):
    def test_named_results_and_scenario_receipts_are_both_required(self):
        lines = report("segments")
        rows = probe.observations(["segments"], "\n".join(lines), 0)[1]
        self.assertEqual(len(rows), len(probe.SCENARIOS))
        for damaged in [lines[1:], lines[:-1], [*lines, lines[-1]], [lines[0].replace("ok", "ignored"), *lines[1:]]]:
            with self.assertRaises(ArtifactError):
                probe.observations(["segments"], "\n".join(damaged), 0)

    def test_misclassified_remote_send_is_rejected(self):
        lines = report("whole_reply")
        index = next(i for i, line in enumerate(lines) if '"RevokeAfter"' in line)
        lines[index] = lines[index].replace('"fallback_dispatches": 1', '"fallback_dispatches": 0')
        with self.assertRaisesRegex(ArtifactError, "mismatched_scenario"):
            probe.observations(["whole_reply"], "\n".join(lines), 0)

    def test_missing_executable_is_wait_env_and_does_not_replace_report(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "report.json"
            self.assertEqual(probe.run(Path(tmp) / "missing", ["segments"], None, path), 2)
            self.assertEqual(json.loads(path.read_bytes())["status"], "WAIT_ENV")
            with self.assertRaises(ValueError):
                probe.run(Path(tmp) / "missing", ["segments"], None, path)


if __name__ == "__main__":
    unittest.main()
