"""Offline release harness contracts. Replies and native observations here are deterministic fixtures."""
from contextlib import contextmanager, redirect_stdout
from copy import deepcopy
import io
import json
import os
import queue
import sys
from pathlib import Path
import struct
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest
from unittest.mock import patch
import zlib

import c_release_case as release
import c_release_voice as voice
from c_probe_common import ProbeError, Reply, WaitEnv, sha
from c_voice_probe import CLIPS, wav_pcm

ROOT = Path(__file__).resolve().parents[2]


def reply(value):
    return Reply(200, "application/json", {}, json.dumps(value).encode())


def spoken():
    common = {"engine_kind":"qwen_pcm","playback_id":"playback-1","epoch":7}
    start = {"data":{"receipt":{**common,"milestone":"first_callback_submission"}}}
    end = {"data":{"chunks":[{**common,"state":"completed","callback_submitted_frames":400,
                              "predicted_output_drained":True,"speaker_output_measured":False}]}}
    return start, end


class TeachingFixture:
    def __init__(self, label):
        self.label = label
        self.submitted = False
        self.retired = False

    def request(self, operation, path, **kw):
        permitted, cancelled, direct, late = (self.label==x for x in ("permitted","cancelled","direct","late"))
        permitted |= late
        remote = direct or permitted
        if operation=="explicit_typed_lesson":
            wire = kw["payload"]
            assert wire["input_origin"]=={"kind":"typed"} and not wire["auto_speak"] and wire["expected_generation"]==4
            self.submitted = True
            return reply({"request_id":"stream-"+self.label,"generation":5,"delivery_mode":"segments",
                          "client_submission_id":wire["client_submission_id"]})
        if operation=="retire_own_session_generation":
            assert not self.retired
            self.retired = True
            return reply({"ok":True})
        if operation in ("stream","post_cancel_stream"):
            return reply({"request_id":"stream-"+self.label,"generation":5,"shown_through":None,"final_validated":remote and not late,
                          "phase":"cancelled" if cancelled or late else "complete" if remote else "failed",
                          "segments":[{"sequence":0,"text":"synthetic"}] if remote else []})
        assert operation=="teaching_state"
        gen = 4 if not self.submitted else 6 if self.retired else 5
        policy={"generation":5,"request_id_sha256":sha(("stream-"+self.label).encode()),"allowed_at_capture":permitted or cancelled,"shown":False,"audio_started":False,
                "fallback_claimed":permitted,"handed_off":remote,"revoked":(cancelled or late) and self.retired,"snapshot_id":"f"*64,
                "fallback_transport":"response_headers_received" if permitted else "not_dispatched"}
        return reply({"session":{"session_id":"s-"+self.label,"generation":gen,"turns":[]},
                      "teaching":{"provider":"deepseek_flash" if direct else "qwen_omni","running":0},
                      "teaching_remote_fallback":{"enabled":permitted or cancelled,"last_request":policy if self.submitted and not direct else None,
                                                 "configuration_checked":True,"current_session":{"all_future_requests_in_session":permitted or cancelled,"unexpired_request_grants":0},
                                                 "active_requests":[policy] if self.submitted and not self.retired else []},
                      "tutor_delivery":{"mode":"segments"},
                      "kimi":{"metrics":{"deepseek_segment_requests":int(self.submitted and remote),
                                        "last_foreground_segments":{"request_id":"stream-direct","generation":5,"transport":"deepseek_http",
                                        "request_attempted":True,"http_status":200,"api_stream_complete":True,"operation_success":True}
                                        if self.submitted and direct else None}}})


class ReleaseContractTests(unittest.TestCase):
    def test_fixed_bilingual_wav_and_version_independent_png_pixels(self):
        for lang, (_, pin, _) in CLIPS.items():
            wav = (ROOT/release.FIXTURES/(lang+"_short.wav")).read_bytes()
            self.assertEqual(sha(wav),pin)
            self.assertGreater(len(wav_pcm(wav,16000)),4000)
        picture = release.input_picture()
        self.assertEqual(sha(picture),"1ebc92765cd68a791510f3faa2b399620e68f3cd70bb92d5d2c02b3540e2621e")
        offset = picture.index(b"IDAT")
        size = struct.unpack_from(">I",picture,offset-4)[0]
        scan = zlib.decompress(picture[offset+4:offset+4+size])
        self.assertEqual(scan, (b"\0"+b"\xff\0\0"*16+b"\0\0\xff"*16)*16)

    def test_media_rejects_ambiguous_duplicate_or_unsupported_pcm_before_playback(self):
        valid = (ROOT/release.FIXTURES/"en_short.wav").read_bytes()
        for make in (
            lambda w:w[:12]+w[36:]+w[12:36],
            lambda w:w[:36]+w[12:36]+w[36:],
            lambda w:w+b"data\x02\0\0\0\0\1",
            lambda w:w[:22]+b"\x02\0"+w[24:],
            lambda w:w[:28]+b"\x03\0\0\0"+w[32:],
            lambda w:w[:44]+bytes(len(w)-44),
            lambda w:w+b"x",
        ):
            new = bytearray(make(valid))
            new[4:8]=struct.pack("<I",len(new)-8)
            with self.assertRaises(ProbeError):
                wav_pcm(new,16000)

    def test_real_inference_requires_paired_request_model_status_and_content(self):
        good={"request_id":"r","model":"qwen2_5_omni","x_ai_tutor":{"local_inference":True},
              "choices":[{"finish_reason":"stop","message":{"content":"red blue"}}]}
        self.assertEqual(release.response_text(reply(good),"r")[0],"red blue")
        for key,wrong in (("request_id","old"),("model","stub"),("choices",[]),("choices",[{}]),
                          ("choices",[{"finish_reason":"stop","message":{}}]),("x_ai_tutor",{})):
            with self.assertRaises(ProbeError):
                release.response_text(reply({**good,key:wrong}),"r")

    def test_native_completed_requires_started_same_owner_and_drain(self):
        start, end = spoken()
        self.assertEqual(voice.verify_spoken(start,end)["submitted_frames"],400)
        for key,wrong in (("engine_kind","sapi"),("state","interrupted"),("playback_id","old"),("epoch",8),
                          ("callback_submitted_frames",0),("predicted_output_drained",False),("speaker_output_measured",True)):
            changed = deepcopy(end)
            changed["data"]["chunks"][0][key] = wrong
            with self.assertRaises(ProbeError):
                voice.verify_spoken(start,changed)
        start["data"]["receipt"]["milestone"]="synthesized"
        with self.assertRaises(ProbeError):
            voice.verify_spoken(start,end)

    def test_four_central_argvs_preserve_case_catalog_and_have_real_owned_entrypoints(self):
        diff = release.manifest_patch(ROOT)
        for cid in release.CASES:
            self.assertIn('+        "'+cid+'"',diff)
        self.assertEqual(diff.count('+        "release",'),4)
        self.assertNotIn('+      "argv": []',diff)
        files = release.COMMON + release.VOICE_FILES + release.MIC
        self.assertTrue(all((ROOT / f).is_file() for f in files))
        self.assertIn("operator_physical_binding_unavailable",diff)

    def test_f_runner_missing_frozen_binding_writes_four_external_wait_env_receipts(self):
        with TemporaryDirectory() as tmp, patch.dict(os.environ,{},clear=True), redirect_stdout(io.StringIO()):
            directory = Path(tmp)
            for cid in release.CASES:
                args=SimpleNamespace(root=ROOT,report=directory/(cid+".json"),exe=directory/"release.exe",ui=directory/"ui",case=cid)
                self.assertEqual(release.run(args),2)
                report=json.loads(args.report.read_bytes())
                self.assertEqual((report["status"],report["reason"],report["error_code"]),
                                 ("NOT_RUN","ENV_REQUIRED","central_frozen_candidate_binding_required"))
                self.assertTrue(report["cleanup"]["confirmed"])
                self.assertNotIn("model",report["observation"])

    def test_teaching_contract_captures_four_distinct_scopes_counts_and_retires_each(self):
        clients = {name:TeachingFixture(name) for name in ("denied","permitted","direct","cancelled","late")}
        config = {k:{"local_fault":"missing_omni_interpreter"} for k in clients}
        @contextmanager
        def bind(config,label,args,report):
            report["observation"].setdefault("processes",{})[label]={"weights":{"revision":"fixture"}}
            yield clients[label],None,{"session_id":"s-"+label,"generation":4},ROOT/"run/server.json"
        def runtime(client):
            active={"operation":"chat","work_id":17} if client.submitted and not client.retired else None
            return {"instance_id":"b"*32,"active":active,"queued":0,
                    "events":[{"event":"engine_exited","work_id":17}] if client.retired else []}
        out={"observation":{},"cleanup":{}}
        with patch.object(release.c_release_owner,"profile",side_effect=bind), patch.object(release,"scoped_runtime",side_effect=runtime), \
             patch.object(release,"pin_weights",return_value={"revision":"fixture"}):
            release.teaching_case(ROOT,config,None,out)
        self.assertEqual([r["deepseek_attempts"] for r in out["observation"]["attempts"]],[0,1,1,0,1])
        self.assertTrue(out["cleanup"]["confirmed"])
        self.assertTrue(all(c.retired for c in clients.values()))

    def test_f_cold_resource_starts_owned_product_then_shutdown_frees_port(self):
        import c_release_owner as owners
        import release_preflight
        with TemporaryDirectory() as temporary:
            root=Path(temporary)
            fixture=root/"slot"
            (fixture/"runtime").mkdir(parents=True)
            executable=root/"fixture.exe"
            executable.write_bytes(b"fixture")
            descriptor=fixture/"runtime/server.json"
            live={"running":False}
            class Product:
                def poll(self):
                    return None if live["running"] else 0
                def wait(self,timeout):
                    live["running"]=False
                    descriptor.unlink()
                    return 0
                def kill(self):
                    live["running"]=False
            def launch(argv,**kw):
                self.assertFalse(live["running"])
                self.assertEqual(argv[1:3],["--root",str(fixture)])
                live["running"]=True
                descriptor.write_text("{}")
                return Product()
            class Client:
                def request(self,operation,path,**kw):
                    if operation=="workstation_health":return reply({"application":"ai-tutor-local"})
                    if operation=="initial_state":return reply({"learners":[{"learner_id":"learner","namespace":"simulator"}]})
                    if operation=="world":return reply({"identity":{"learner_id":"learner","namespace":"simulator","session_id":"s"}})
                    if operation=="wait_omni_ready":return reply({"teaching":{"provider":"qwen_omni","service":{"ready":True}}})
                    return reply({})
            def verified(descriptor,process,exe,pin,port,wire):
                wire["observed"]["workstation_provenance"]={"verified_connections":0}
                return Client()
            provenance=SimpleNamespace(verified_client=verified,verify_omni_bundle=lambda *args,**kwargs:{"fixture":True})
            slot={"omni":{"root":str(fixture),"learner_id":"learner","isolated":True,"interpreter_sha256":"a"*64,"omni_runtime_manifest_sha256":"b"*64}}
            report={"observation":{},"cleanup":{},"executable_sha256":sha(executable.read_bytes())}
            args=SimpleNamespace(root=ROOT,exe=executable)
            # Exercise the real F occupancy check with only the owned port requirement.
            case={"requirements":{"platform":"any","tools":[],"files":[],"dependencies":[],"authorizations":[]},"resources":["omni_port"],"argv":["probe"]}
            def eligibility(ports):
                with patch.object(release_preflight,"observe_host",return_value={"listening_project_ports":ports}):
                    return release_preflight.check_requirements(case,ROOT,{"occupancy":{"omni_port":"free"}})
            with patch.dict(sys.modules,{"c_release_provenance":provenance}), patch.object(owners.subprocess,"Popen",side_effect=launch), \
                 patch.object(owners,"port_free",side_effect=lambda _:not live["running"]), patch.object(release,"pin_weights",return_value={"revision":"fixture"}):
                self.assertFalse(eligibility([]))
                with owners.profile(slot,"omni",args,report):
                    self.assertTrue(live["running"])
                    self.assertTrue(eligibility([18870]))
                self.assertFalse(eligibility([]))
            self.assertTrue(report["cleanup"]["confirmed"])
            self.assertFalse(descriptor.exists())

    def test_started_product_failure_or_ready_regression_cannot_be_relabelled_not_run(self):
        from unittest.mock import Mock
        client=Mock()
        client.request.return_value=reply({"teaching":{"provider":"qwen_omni","service":{"ready":False}}})
        with self.assertRaisesRegex(ProbeError,"admitted_omni_became_unready"):
            release.scoped_runtime(client)
        with TemporaryDirectory() as tmp, redirect_stdout(io.StringIO()):
            root=Path(tmp); exe=root/"app.exe"; exe.write_bytes(b"build")
            slot=root/"slot.json"
            slot.write_text(json.dumps({"schema":"c_v12.release_slot.v1","source_sha":"a"*40,
                "executable_sha256":sha(exe.read_bytes()),"authorized_cases":[release.CASES[2]]}))
            args=SimpleNamespace(root=ROOT,report=root/"probe-report.json",exe=exe,ui=root/"ui",case=release.CASES[2])
            env={"AI_TUTOR_ACCEPTANCE_"+k:v for k,v in {"RUN_ID":"rid","CASE_ID":args.case,"SOURCE_SHA":"a"*40,
                "CANDIDATE_MANIFEST_SHA256":"b"*64,"EXECUTABLE_SHA256":sha(exe.read_bytes()),"FREEZE_SHA256":"c"*64}.items()}
            env.update(AI_TUTOR_C_SLOT_FILE=str(slot),AI_TUTOR_C_SLOT_SHA256=sha(slot.read_bytes()))
            def stalled(root,slot,report,out):
                report["observation"]["product_started"]=True
                report["cleanup"]["confirmed"]=False
                raise queue.Empty
            with patch.dict(os.environ,env,clear=True),patch("c_acceptance_batch.candidate",return_value={"status":"MATCH"}), \
                 patch.object(release,"windows_slot",return_value=True),patch.object(voice,"run",side_effect=stalled):
                self.assertEqual(release.run(args),1)
            evidence=json.loads(args.report.read_bytes())
            self.assertEqual((evidence["status"],evidence["reason"],evidence["error_code"]),("FAIL","PRODUCT_ASSERTION","admitted_Empty"))
            self.assertFalse(evidence["cleanup"]["confirmed"])

    def test_wrong_owned_omni_weights_are_not_changed_to_a_success(self):
        with TemporaryDirectory() as tmp:
            with self.assertRaises(WaitEnv):
                release.pin_weights(ROOT,Path(tmp))
            manifest=json.loads((ROOT/release.OMNI_MANIFEST).read_text())
            name=next(r["path"] for r in manifest["files"] if r["path"].endswith((".safetensors",".json",".txt",".jinja")))
            (Path(tmp)/name).write_bytes(b"wrong")
            with self.assertRaisesRegex(ProbeError,"fixed_omni_weight_mismatch"):
                release.pin_weights(ROOT,Path(tmp))


if __name__ == "__main__":
    unittest.main()
