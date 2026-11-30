from datetime import timezone
import hashlib
import os
from pathlib import Path
import tempfile
import unittest

import release_evidence as evidence


class EvidenceTests(unittest.TestCase):
    def test_output_limit_drains_original_and_keeps_diagnostic_tail(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "probe.log"
            data = os.urandom(evidence.LOG_LIMIT + 38029) + b"fixed final failure\n"
            with evidence.capture(path) as sink:
                sink.write(data)
            info = evidence.captured_log(path)
            self.assertEqual((info["kind"], info["source_bytes"], info["source_sha256"]),
                             ("head_tail", len(data), hashlib.sha256(data).hexdigest()))
            head = evidence.LOG_LIMIT // 2
            self.assertEqual(path.read_bytes(), data[:head] + data[-(evidence.LOG_LIMIT - head):])
            self.assertEqual(info["bytes"], evidence.LOG_LIMIT)
            self.assertNotEqual(info["sha256"], info["source_sha256"])
            path.write_bytes(b"replacement")
            with self.assertRaisesRegex(ValueError, "probe log digest"):
                evidence.captured_log(path)

    def test_silent_command_records_observed_eof_and_missing_capture_cannot_be_recreated(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "probe.log"
            with evidence.capture(path):
                pass
            info = evidence.captured_log(path)
            self.assertEqual((info["kind"], info["source_bytes"]), ("full", 0))
            self.assertEqual(info["source_sha256"], hashlib.sha256(b"").hexdigest())
            (path.parent / evidence.CAPTURE_RECEIPT).unlink()
            with self.assertRaises(ValueError):
                evidence.captured_log(path)

    def test_oversized_attachment_and_unzoned_timestamps_are_refused(self):
        with tempfile.TemporaryDirectory() as work:
            path = Path(work) / "attachment.log"
            with path.open("wb") as f:
                f.truncate(evidence.FILE_LIMIT + 1)
            with self.assertRaisesRegex(ValueError, "per-file"):
                evidence.file_record(path)
        self.assertEqual(evidence.timestamp("2026-11-30T08:00:00+08:00").hour, 0)
        self.assertEqual(evidence.timestamp("2026-11-30T00:00:00Z").tzinfo, timezone.utc)
        with self.assertRaisesRegex(ValueError, "timezone"):
            evidence.timestamp("2026-11-30T00:00:00")


if __name__ == "__main__":
    unittest.main()
