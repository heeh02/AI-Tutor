import json
from pathlib import Path
import tempfile
import textwrap
import unittest
import native_peer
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


class ScriptedTeachingBoundary(unittest.TestCase):
    def test_replies_and_dispatch_markers_are_scoped(self):
        # Execute the exact application fragment installed in the disposable TLS peer.
        fragment = compile(textwrap.dedent(native_peer.SCRIPTED_REPLY), "<local scripted peer>", "exec")
        with tempfile.TemporaryDirectory() as folder:
            proof = Path(folder) / "received"
            def send(prompt):
                result = {"choices":[{"message":{}}]}
                scope = {"mode":"wire", "authorized":True, "headers":["POST /v1/chat/completions HTTP/1.1"],
                         "body":json.dumps({"messages":[{"role":"user", "content":prompt}]}),
                         "result":result, "proof_path":proof, "Path":Path, "json":json}
                exec(fragment, scope)
                return json.loads(result["choices"][0]["message"]["content"])

            teaching = {"request_id":"teaching-request", "context":{"current_user_event_id":"event"}}
            reply = send("ordinary teaching\n\nREQUEST_DATA:\n" + json.dumps(teaching))
            self.assertEqual((reply["request_id"], reply["used_evidence_ids"]), ("teaching-request", ["event"]))
            self.assertEqual(proof.read_bytes(), b"POST\n")
            plan = send(json.dumps({"task":"motion_plan", "request_id":"a13-unrelated-standalone"}))
            self.assertEqual((plan["plan_id"], plan["action"], plan["root_motion"]["kind"]),
                             ("a13-unrelated-standalone", "wave", "stay"))
            with self.assertRaises(AssertionError):
                send(json.dumps({"task":"motion_plan", "request_id":"another-selection"}))
            self.assertEqual(proof.read_bytes(), b"POST\nPLAN\n")
