import unittest
import run_http


class NamedReceipt(unittest.TestCase):
    name = "server::companion_motion::a13_test"
    valid = b"test server::companion_motion::a13_test ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 4 filtered out\n"

    def test_only_one_real_named_pass(self):
        self.assertEqual(run_http.named_verdict(self.name, 0, self.valid), ("PASS", None))
        bad = [b"test result: ok. 0 passed; 0 failed; 0 ignored; 1 filtered out\n",
               self.valid.replace(b" ... ok", b" ... ignored"),
               self.valid.replace(b"1 passed", b"2 passed"),
               self.valid.replace(b"a13_test", b"different"),
               self.valid + self.valid]
        for raw in bad:
            with self.subTest(raw=raw):
                self.assertEqual(run_http.named_verdict(self.name, 0, raw)[0], "FAIL")

    def test_exit_and_inner_assertion_are_independent(self):
        self.assertEqual(run_http.named_verdict(self.name, 1, self.valid), ("FAIL", "child_failed"))
        self.assertEqual(run_http.named_verdict(self.name, 101, self.valid.replace(b" ... ok", b" ... FAILED")),
                         ("FAIL", "product_assertion"))
        self.assertEqual(run_http.named_verdict(self.name, 101, b"rustc killed (signal: 9, SIGKILL)"),
                         ("FAIL", "build_or_process_killed"))
