"""v1.2 release cases called by c_acceptance_batch and the F frozen-case runner."""
import argparse
import base64
from concurrent.futures import ThreadPoolExecutor
import difflib
import json
import os
import queue
from pathlib import Path
import re
import struct
import subprocess
import sys
import time
from types import SimpleNamespace
import uuid
import zlib

from c_probe_common import ProbeError, WaitEnv, check, new_report, parse_object, require_env, sha
from c_voice_probe import CLIPS, normalize, wav_pcm
import c_motion_probe
import c_release_voice
import c_release_owner


CASES = ("c.real_omni_motion", "c.real_deepseek_fallback", "c.synthetic_voice", "c.field_microphone")
BASE = "scripts/validation/"
FIXTURES = "rust/ai-tutor/tests/fixtures/voice_endpoint_v1/audio/"
OMNI_MANIFEST = "models/qwen-omni/download-manifest.json"
FIXED_LESSON = "This is a synthetic geometry exercise. Give one short hint for finding the perimeter of a square with sides of two centimetres."
COLOR_PROMPT = "Name the colors on the left and right of this picture, in order. Answer with only the two English color names."
TRANSCRIBE = "Repeat exactly the English sentence in the recording."
LONG_PROMPT = "Count from one to two hundred in English, pausing to explain each number in a sentence."
COMMON = [BASE+n for n in ("c_acceptance_batch.py","c_release_case.py","c_release_voice.py","c_release_owner.py","c_release_provenance.py","c_motion_probe.py","c_probe_common.py","c_voice_probe.py")]
MIC = [BASE+n for n in ("input_capture_reopen_smoke.py","input_device_binding_smoke.py","database_compatibility_smoke.py")]
VOICE_FILES = ["scripts/voice-bridge/prepare_demo.py","scripts/voice-bridge/smoke.py","scripts/build-rust.ps1",
               "scripts/final-asr/qwen_final_engine.py","scripts/final-asr/qwen_final_service.py","scripts/final-asr/managed_final_asr.py",
               *["scripts/speech-lab/"+n for n in ("managed_tts.py","tts_gpu_lease.sh","gpu_admission.py","cuda_link_env.sh","start_qwen_omni.sh","qwen3_tts_12gb.yaml")]]


def manifest_patch(root):
    from c_release_provenance import SERVICE_FILES, TEACHING_FILES
    name = "scripts/validation/release_cases_v1.json"
    original = (root/name).read_text()
    catalog = json.loads(original)
    updated = []
    for row in catalog["cases"]:
        cid = row["case_id"]
        if cid not in CASES:
            continue
        updated.append(cid)
        inputs = {CASES[0]:[OMNI_MANIFEST, FIXTURES+"en_short.wav"],
                  CASES[1]:[OMNI_MANIFEST, "scripts/teaching-runtime-files.txt", *TEACHING_FILES],
                  CASES[2]:["scripts/final-asr/qwen-model.json","scripts/final-asr/qwen-sdk.json",FIXTURES+"en_short.wav",FIXTURES+"zh_short.wav","Cargo.lock"],
                  CASES[3]:[]}[cid]
        # Only the placeholder dependencies newly supplied by these probes are removed.
        placeholder = {CASES[0]:"c.frozen_real_omni_motion_probe", CASES[1]:"c.frozen_real_fallback_probe",
                       CASES[2]:"c.frozen_voice_probe_and_test_binary", CASES[3]:"cf.frozen_microphone_probe"}[cid]
        requirements = row["requirements"]
        requirements["dependencies"] = [d for d in requirements.get("dependencies",[]) if d != placeholder]
        requirements["tools"] = list(dict.fromkeys([*requirements.get("tools",[]),"python","git",
                                                     *(["cargo","powershell"] if cid == CASES[2] else [])]))
        row["probe_files"] = list(dict.fromkeys([*row["probe_files"],*COMMON,
                                                *(VOICE_FILES if cid == CASES[2] else MIC if cid == CASES[3] else []),
                                                *([BASE+"release_artifacts.py"] if cid == CASES[1] else [])]))
        if cid in CASES[:2]:
            inputs += ["scripts/omni-service/"+path for path in SERVICE_FILES]
        row["input_files"] = list(dict.fromkeys([*row["input_files"],*inputs]))
        row["argv"] = ["{python}",BASE+"c_acceptance_batch.py","release","--case",cid,"--root","{root}",
                       "--exe","{exe}","--ui","{ui}","--report","{report}"]
        row["timeout_seconds"] = 5400 if cid == CASES[2] else 3600 if cid in CASES[:2] else max(900,row["timeout_seconds"])
        if cid == CASES[2]:
            row["scenario"] = "Build the voice bridge from the frozen source. Prepare the pinned local Qwen pair in an isolated root. Submit both fixed WAVs, cancel actual native playback and verify new bilingual output, full ASR/TTS shutdown, second native prepare and playback."
        if cid == CASES[3]:
            row["scenario"] = "Isolated frozen release verifies the operator-bound physical endpoint key-set before opening it twice for 300 ms each, rejects superseded discard and observes both releases. The operator presents the agreed source; sample content is not inspected."
    check(set(updated) == set(CASES), "central_four_case_ids_required")
    catalog_diff="".join(difflib.unified_diff(original.splitlines(True), (json.dumps(catalog,ensure_ascii=False,indent=2)+"\n").splitlines(True),
                                       fromfile="a/"+name,tofile="b/"+name))
    helper_name=MIC[0]
    helper=(root/helper_name).read_text()
    enhanced=helper.replace("def run(root, executable, ui, output):","def run(root, executable, ui, output, expected_key_set_sha256=None):",1)
    enhanced=enhanced.replace('        if len(first_keys) != 1:', '        if expected_key_set_sha256 is not None and (first["key_set_sha256"] != expected_key_set_sha256 or second["key_set_sha256"] != expected_key_set_sha256):\n            skipped = "operator_physical_binding_unavailable"\n        elif len(first_keys) != 1:',1)
    enhanced=enhanced.replace('    args = parser.parse_args()','    parser.add_argument("--expected-key-set-sha256", help="SHA-256 of the authorized physical endpoint key set")\n    args = parser.parse_args()',1)
    enhanced=enhanced.replace('args.output.resolve())','args.output.resolve(), args.expected_key_set_sha256)',1)
    check(all(k in enhanced for k in ("def run(root, executable, ui, output, expected_key_set_sha256=None)",
          'skipped = "operator_physical_binding_unavailable"',"args.expected_key_set_sha256)")), "microphone_preopen_pin_patch_unavailable")
    return catalog_diff+"".join(difflib.unified_diff(helper.splitlines(True),enhanced.splitlines(True),
                                               fromfile="a/"+helper_name,tofile="b/"+helper_name))



def input_picture():
    # Hand-built 32x16 red/blue PNG. Stored DEFLATE block avoids compressor-version drift.
    width, height = 32, 16
    scan = (b"\0" + b"\xff\0\0" * 16 + b"\0\0\xff" * 16) * height
    def chunk(kind, payload):
        return struct.pack(">I",len(payload))+kind+payload+struct.pack(">I",zlib.crc32(kind+payload))
    block = b"\x78\x01\x01"+struct.pack("<HH",len(scan),len(scan)^0xffff)+scan+struct.pack(">I",zlib.adler32(scan))
    return (b"\x89PNG\r\n\x1a\n"+chunk(b"IHDR",struct.pack(">IIBBBBB",width,height,8,2,0,0,0))
            +chunk(b"IDAT",block)+chunk(b"IEND",b""))


def pin_weights(root, installed):
    from c_acceptance_batch import file_digest
    manifest = root/OMNI_MANIFEST
    data = parse_object(manifest.read_bytes())
    rows = data.get("files",[])
    check(data.get("revision") == "4347b3de777bc27f62a096927d72735c1a0376a7"
          and len({r["path"] for r in rows if r["path"].endswith(".safetensors")}) == 4, "omni_source_manifest_invalid")
    verified = {}
    required = [r for r in rows if r["path"].endswith((".safetensors",".json",".txt",".jinja"))]
    for row in required:
        name = row["path"]
        check(Path(name).name == name and "/" not in name and "\\" not in name, "model_manifest_file_invalid")
        path = installed/name
        require_env(path.is_file(), "fixed_omni_weights_required")
        check(path.stat().st_size == row["bytes"] and file_digest(path) == row["sha256"], "fixed_omni_weight_mismatch")
        verified[name] = row["sha256"]
    return {"revision":data["revision"],"manifest_sha256":file_digest(manifest),"files_sha256":verified}


def wait_for(label, sample, predicate, seconds):
    deadline = time.monotonic() + seconds
    while True:
        value = sample()
        if predicate(value):
            return value
        if time.monotonic() >= deadline:
            raise ProbeError(label)
        time.sleep(.4)


def scoped_runtime(client):
    data = client.request("owner_runtime","/api/state",max_bytes=1024*1024).ok()["teaching"]
    service = data.get("service") or {}
    check(data.get("provider") == "qwen_omni" and service.get("ready") is True, "admitted_omni_became_unready")
    sample = service.get("runtime")
    check(isinstance(sample,dict) and re.fullmatch(r"[0-9a-f]{32}",sample.get("instance_id",""))
                and isinstance(sample.get("events"),list), "owned_worker_events_required")
    owner=service.get("owner") or {}
    check(owner.get("instance_id")==sample["instance_id"] and owner.get("endpoint")=="bound_by_interpreter",
          "omni_interpreter_endpoint_ownership_missing")
    return sample


def response_text(reply, request_id):
    value = reply.ok()
    choices = value.get("choices")
    check(value.get("request_id") == request_id and value.get("model") == "qwen2_5_omni"
          and value.get("x_ai_tutor",{}).get("local_inference") is True and isinstance(choices,list)
          and len(choices) == 1 and isinstance(choices[0],dict) and choices[0].get("finish_reason") == "stop"
          and isinstance(choices[0].get("message"),dict), "omni_inference_result_identity")
    text = choices[0]["message"].get("content")
    check(isinstance(text,str) and 0 < len(text.strip()) <= 4000, "omni_answer_missing")
    return text, choices[0]["message"]


def omni_case(root, config, args, report):
    with c_release_owner.profile(config,"omni",args,report) as bound:
        run_omni(root,report,bound)


def run_omni(root,report,bound):
    client, params, identity, descriptor = bound
    obs = report["observation"]
    obs["model"] = obs["processes"]["omni"]["weights"]
    before = scoped_runtime(client)
    require_env(before["active"] is None and before["queued"] == 0, "exclusive_omni_slot_required")
    motion = new_report("motion","omni","product_http")
    params.case, params.remote_authorized, params.local_fault, params.cancel_delay_ms = "omni", False, None, 100
    report["cleanup"]["confirmed"] = False
    c_motion_probe.run(params,motion,client=client)
    obs.update(motion={"plan":motion["observed"]["result"]["plan"],"executed":False,
                       "snapshot":motion["observed"]["result"]["context_snapshot_id"]})
    picture = input_picture()
    wav = (root/(FIXTURES+"en_short.wav")).read_bytes()
    check(sha(wav) == CLIPS["en"][1], "fixed_wav_digest_mismatch")
    obs["inputs"] = {"picture_sha256":sha(picture),"wav_sha256":sha(wav),"long_prompt_sha256":sha(LONG_PROMPT.encode()),
                     "image_prompt_sha256":sha(COLOR_PROMPT.encode()),"audio_prompt_sha256":sha(TRANSCRIBE.encode())}
    def infer(rid, content, size, audio=False):
        payload = {"request_id":rid,"learner_id":identity["learner_id"],"messages":[{"role":"user","content":content}],
                   "modalities":["text","audio"] if audio else ["text"],"max_tokens":size}
        if audio:
            payload["audio"] = {"voice":"Ethan","format":"wav"}
        return client.request("omni_infer","/api/omni/infer",method="POST",payload=payload,timeout=160,max_bytes=7*1024*1024)
    idle = wait_for("motion_engine_not_retired",lambda:scoped_runtime(client),
                    lambda v:v["active"] is None and v["queued"] == 0,25)
    check(idle["instance_id"] == before["instance_id"], "omni_instance_replaced")
    known_work = {event["work_id"] for event in idle["events"]}
    rid = "c8-"+uuid.uuid4().hex
    with ThreadPoolExecutor(max_workers=1) as executor:
        result = executor.submit(infer,rid,LONG_PROMPT,1024)
        try:
            def active(sample):
                check(sample["instance_id"] == before["instance_id"], "omni_instance_replaced")
                check(not result.done(), "long_inference_finished_before_cancel")
                return isinstance(sample["active"],dict) and sample["active"]["operation"] == "chat" and sample["active"]["work_id"] not in known_work
            active_sample = wait_for("omni_engine_entry_unobserved",lambda:scoped_runtime(client),active,25)
            old_work = active_sample["active"]["work_id"]
        finally:
            cancel = client.request("cancel_exact","/api/omni/cancel",method="POST",payload={"request_id":rid}).ok()
        old = result.result()
        check(cancel.get("request_id") == rid and cancel.get("cancelled") is True and old.status == 400
              and old.json().get("detail") == "foreground_cancelled",
              "long_cancel_returned_stale_output")
    def drained(sample):
        check(sample["instance_id"] == before["instance_id"], "omni_instance_replaced")
        return (sample["active"] is None and sample["queued"] == 0 and
                any(e["event"] == "engine_exited" and e["work_id"] == old_work for e in sample["events"]))
    exited = wait_for("cancelled_omni_engine_failed_to_retire",lambda:scoped_runtime(client),drained,120)
    events = [e for e in exited["events"] if e["work_id"] == old_work]
    check([e["event"] for e in events] == ["admitted","caller_cancelled","engine_exited"],"omni_worker_retirement_order")
    obs["cancel"] = {"instance":before["instance_id"],"work_id":old_work,"events":events}
    next_id = "c8-"+uuid.uuid4().hex
    content = [{"type":"image_url","image_url":{"url":"data:image/png;base64,"+base64.b64encode(picture).decode()}},
               {"type":"text","text":COLOR_PROMPT}]
    colors,_ = response_text(infer(next_id,content,24),next_id)
    check(re.findall(r"[a-z]+",colors.casefold()) == ["red","blue"], "fixed_image_color_order_mismatch")
    next_id = "c8-"+uuid.uuid4().hex
    text,message = response_text(infer(next_id,[{"type":"input_audio","input_audio":{"data":base64.b64encode(wav).decode(),"format":"wav"}},
                                                {"type":"text","text":TRANSCRIBE}],64,True), next_id)
    check(normalize(text) == normalize(CLIPS["en"][0]), "fixed_omni_audio_transcription_mismatch")
    audio = message["audio"]
    check(audio["format"] == "wav" and audio["sample_rate"] == 24000 and audio["transcript"] == text
          and isinstance(audio["data"],str) and len(audio["data"]) <= ((24000*2*90+65536+2)//3)*4, "omni_audio_metadata_mismatch")
    returned = base64.b64decode(audio["data"],validate=True)
    pcm = wav_pcm(returned,24000)
    cursor = max(e["seq"] for e in events)
    def recovered(sample):
        check(sample["instance_id"] == before["instance_id"], "omni_instance_replaced")
        return sample["active"] is None and sample["queued"] == 0 and sum(
            e["seq"]>cursor and e["event"]=="engine_exited" and e.get("reason")=="returned" for e in sample["events"]) == 2
    wait_for("post_cancel_worker_clean_exit_unconfirmed",lambda:scoped_runtime(client),recovered,12)
    obs.update(image_answer_sha256=sha(colors.encode()),audio_answer_sha256=sha(text.encode()),returned_wav_sha256=sha(returned),
               returned_frames=len(pcm)//2,audio_started=False)
    report["cleanup"] = {"confirmed":True,"workstation_left_running":True,"worker_idle_and_queue_empty":True}


def teaching_case(root, config, args, report):
    obs = report["observation"]
    obs["fixed_lesson_sha256"] = sha(FIXED_LESSON.encode())
    obs["cancellation_prompt_sha256"] = sha(LONG_PROMPT.encode())
    obs["attempts"] = []
    for label, provider, enabled, remote in (("denied","qwen_omni",False,0),("permitted","qwen_omni",True,1),
                                              ("direct","deepseek_flash",False,1),("cancelled","qwen_omni",True,0),("late","qwen_omni",True,1)):
        with c_release_owner.profile(config,label,args,report) as bound:
            run_teaching_profile(root,config,label,provider,enabled,remote,report,bound)


def run_teaching_profile(root,config,label,provider,enabled,remote,report,bound):
    obs=report["observation"]
    client, _, identity, descriptor = bound
    state = lambda: client.request("teaching_state","/api/state",max_bytes=1024*1024).ok()
    before = state()
    require_env(before["teaching"]["provider"] == provider and before["tutor_delivery"]["mode"] == "segments"
                and before["teaching"]["running"] == 0 and
                before["session"]["session_id"] == identity["session_id"] and
                before["session"]["generation"] == identity["generation"]
                and before["session"].get("turns") == [], "fresh_isolated_teaching_scenario_required")
    if provider == "qwen_omni":
        setting = before["teaching_remote_fallback"]
        current = setting.get("current_session") or {}
        require_env((label=="cancelled" or config[label].get("local_fault") =="missing_omni_interpreter")
                    and setting.get("configuration_checked") is True and
                    current.get("all_future_requests_in_session") is enabled and
                    (enabled or current.get("unexpired_request_grants")==0), "bound_operator_permission_and_fault_required")
    if label == "cancelled":
        obs["cancel_primary_model"] = obs["processes"]["cancelled"]["weights"]
        initial = scoped_runtime(client)
        require_env(initial["active"] is None and initial["queued"]==0, "exclusive_omni_slot_required")
    sid, nonce = identity["session_id"], "c8-"+uuid.uuid4().hex
    path = "/api/sessions/"+sid
    before_count = before["kimi"]["metrics"].get("deepseek_segment_requests",0)
    report["cleanup"]["confirmed"] = False
    submitted = client.request("explicit_typed_lesson",path+"/turns",method="POST",
        payload={"text":LONG_PROMPT if label in ("cancelled","late") else FIXED_LESSON,"input_origin":{"kind":"typed"},"auto_speak":False,
                 "expected_generation":identity["generation"],"client_submission_id":nonce}).ok()
    rid, gen = submitted["request_id"], submitted["generation"]
    check(submitted.get("client_submission_id") == nonce and submitted["delivery_mode"] == "segments"
          and re.fullmatch(r"[A-Za-z0-9_.:-]{1,96}",rid) and type(gen) is int, "teaching_submission_identity")
    stream = path+"/streams/"+rid
    cleaned = False
    def retire():
        current = state()["session"]
        check(current["session_id"]==sid and current["generation"]==gen,
              "diagnostic_session_changed_before_cleanup")
        client.request("retire_own_session_generation",path+"/cancel",method="POST",payload={}).ok()
    try:
        if label == "cancelled":
            def entered(sample):
                active = sample["active"]
                check(sample["instance_id"] == initial["instance_id"],"omni_instance_replaced")
                return isinstance(active,dict) and active["operation"]=="chat" and active["work_id"] not in {
                    event["work_id"] for event in initial["events"]}
            active = wait_for("cancel_before_fallback_primary_entry_unobserved",lambda:scoped_runtime(client),entered,25)["active"]
            policies = state()["teaching_remote_fallback"]["active_requests"]
            check(any(row["generation"]==gen and row.get("request_id_sha256")==sha(rid.encode()) and row["allowed_at_capture"] is True and not row["handed_off"]
                      and not row["fallback_claimed"] for row in policies),"pre_send_cancel_window_missed")
            captured=next(row["snapshot_id"] for row in policies if row.get("request_id_sha256")==sha(rid.encode()) and row["generation"]==gen)
            retire()
            cleaned = True
            wait_for("cancelled_ordinary_teacher_engine_still_running",lambda:scoped_runtime(client),
                     lambda v:v["instance_id"]==initial["instance_id"] and v["active"] is None and v["queued"]==0 and
                     any(e["work_id"]==active["work_id"] and e["event"]=="engine_exited" for e in v["events"]),120)
        if label=="late":
            def remote_began(value):
                for row in value["teaching_remote_fallback"]["active_requests"]:
                    if row.get("generation")==gen and row.get("request_id_sha256")==sha(rid.encode()):
                        return (row["fallback_transport"]=="response_headers_received" and
                                row["fallback_claimed"] and not row["shown"] and not row["audio_started"])
                return False
            started = wait_for("post_dispatch_cancel_window_missed",state,remote_began,60)
            captured=next(row["snapshot_id"] for row in started["teaching_remote_fallback"]["active_requests"]
                          if row.get("request_id_sha256")==sha(rid.encode()) and row["generation"]==gen)
            retire()
            cleaned=True
        # Generated content is inspected privately. No fabricated display ACK is sent.
        done = wait_for("ordinary_teaching_deadline",lambda:client.request("stream",stream).ok(),
                        lambda v:v["final_validated"] is True or v["phase"] in ("cancelled","interrupted","failed"),100)
        rid_pin = sha(rid.encode())
        def finished(value):
            if value["teaching"]["running"] != 0:
                return False
            if label == "direct":
                trace = value["kimi"]["metrics"].get("last_foreground_segments") or {}
                return trace.get("request_id")==rid and trace.get("generation")==gen
            policy = value["teaching_remote_fallback"].get("last_request") or {}
            return policy.get("generation")==gen and policy.get("request_id_sha256")==rid_pin
        after = wait_for("ordinary_teaching_owner_not_idle",state,finished,12)
        count = after["kimi"]["metrics"].get("deepseek_segment_requests",0)-before_count
        check(done.get("request_id") == rid and done["generation"] == gen and done["shown_through"] is None
              and count == remote, "teaching_identity_or_attempt_count")
        route = {}
        if label == "direct":
            trace = after["kimi"]["metrics"]["last_foreground_segments"]
            check(trace.get("transport")=="deepseek_http" and trace.get("request_attempted") is True and
                  type(trace.get("http_status")) is int and 200 <= trace["http_status"] < 300 and
                  trace.get("api_stream_complete") is True and trace.get("operation_success") is True,
                  "direct_teaching_http_or_validation_evidence_missing")
            route = {"fallback_transport":"not_applicable","http_status":trace["http_status"]}
        else:
            policy = after["teaching_remote_fallback"]["last_request"]
            check(policy["fallback_claimed"] is (label in ("permitted","late")) and policy["allowed_at_capture"] is enabled
                  and not policy["shown"] and not policy["audio_started"] and
                  re.fullmatch(r"[0-9a-f]{64}",policy["snapshot_id"]), "teaching_fallback_policy_mismatch")
            check(policy["fallback_transport"] == ("response_headers_received" if label in ("permitted","late") else "not_dispatched"),
                  "ordinary_teaching_remote_dispatch_evidence_missing")
            route = {"fallback_claimed":policy["fallback_claimed"],"fallback_transport":policy["fallback_transport"],
                     "snapshot_sha256":policy["snapshot_id"]}
        if label=="late":
            check(done["phase"] in ("cancelled","interrupted") and not done["final_validated"]
                  and policy["snapshot_id"]==captured and policy["revoked"],"post_dispatch_cancel_no_terminal_fence")
            # Re-read the now retired stream through a fresh authenticated socket.
            frozen=client.request("post_cancel_stream",stream).ok()
            check(frozen["phase"]==done["phase"] and frozen["segments"]==done["segments"]
                  and frozen["shown_through"] is None and not frozen["final_validated"], "retired_stream_changed")
        elif remote:
            check(done["final_validated"] and done["segments"] and all(s["sequence"]==i and isinstance(s["text"],str)
                  and s["text"].strip() for i,s in enumerate(done["segments"])), "teaching_structured_result_missing")
        elif label == "cancelled":
            check(done["phase"] in ("cancelled","interrupted") and not done["segments"] and not policy["handed_off"]
                  and policy["snapshot_id"]==captured and policy["allowed_at_capture"] and policy["revoked"], "cancelled_teaching_result_late_or_unconfirmed")
        else:
            check(done["phase"] == "failed" and not done["segments"],"denied_fallback_delivered_content")
        obs["attempts"].append({"scenario":label,"provider":provider,"generation":gen,"request_id":rid,
            "deepseek_attempts":count,"generated_segments":len(done["segments"]),**route})
    finally:
        if not cleaned:
            retire()
    after_cleanup = state()
    check(after_cleanup["teaching"]["running"]==0, "teaching_provider_not_retired")
    report["cleanup"]["confirmed"] = True


def microphone_case(root, config, args, report):
    from c_acceptance_batch import fixed_hex
    pin=(config.get("microphone") or {}).get("physical_key_set_sha256")
    require_env(fixed_hex(pin,64),"operator_physical_microphone_pin_required")
    from c_acceptance_batch import command, file_digest
    import tempfile
    with tempfile.TemporaryDirectory(dir=args.report.parent, prefix="microphone-") as tmp:
        out = Path(tmp)/"capture"
        # The existing device probe owns and tears down a new isolated product process.
        report["cleanup"]["confirmed"] = False
        result = command([sys.executable,str(root/MIC[0]),"--root",str(root),"--executable",str(args.exe),
                          "--ui",str(args.ui),"--output",str(out),"--capture-reopen-only","--expected-key-set-sha256",pin],root,180)
        file = out/"report.json"
        check(file.is_file() and not result.timed_out, "capture_receipt_unavailable")
        value = parse_object(file.read_bytes())
        check(value["test_type"] == "input_capture_open_reopen_and_stale_discard"
              and value["executable_sha256"] == report["executable_sha256"] and value["raw_audio_saved"] is False,
              "capture_product_evidence_invalid")
        report["observation"]["capture_trace"]={"enumeration":value.get("enumeration",[]),"captures":value.get("captures",[]),
                                                "source_sha256":file_digest(file)}
        owner = value["owner"]
        clean = owner.get("shutdown_http_accepted") is True and owner.get("exit_code") == 0 and not owner.get("forced_owned_process_stop") and value.get("descriptor_removed") is True
        report["cleanup"] = {"confirmed":bool(clean),"owner_exit":owner.get("exit_code"),"descriptor_removed":value.get("descriptor_removed") is True}
        check(clean, "microphone_owner_cleanup_unknown")
        if result.code == 2 and value.get("capture_open_reopen") == "NOT_RUN":
            raise WaitEnv("sole_stable_microphone_required")
        check(len(value["enumeration"])==2 and all(row.get("count")==1 and row.get("key_set_sha256")==pin for row in value["enumeration"]),
              "operator_bound_physical_input_changed")
        captures = value["captures"]
        check(result.code == 0 and value["passed"] is True and len(captures) == 2
              and value.get("successful_open_receipts") == 2 and value.get("successful_reopen_receipts") == 1
              and all(c.get("start_receipt_to_discard_request_ms",0) >= 300 for c in captures),
              "physical_microphone_reopen_assertion")
        report["observation"].update(source_report_sha256=file_digest(file),duration_ms=[c["start_receipt_to_discard_request_ms"] for c in captures],
                                     operator_bound_input_opened=True,physical_key_set_sha256=pin,raw_audio_saved=False,acoustic_content_measured=False)


def windows_slot():
    return os.name=="nt"


def run(args):
    from c_acceptance_batch import artifact, candidate, file_digest, fixed_hex, write_json
    root = args.root.resolve()
    args.report = args.report.absolute()
    check(args.report.parent.is_dir() and not args.report.exists()
          and not args.report.is_relative_to(root), "fresh_external_report_required")
    binding = {name.lower():os.environ.get("AI_TUTOR_ACCEPTANCE_"+name) for name in (
        "RUN_ID","CASE_ID","SOURCE_SHA","CANDIDATE_MANIFEST_SHA256","EXECUTABLE_SHA256","FREEZE_SHA256")}
    report = {"schema_version":1,"test_type":"c_v12_frozen_release","execution_layer":
              ("physical_capture" if args.case == CASES[3] else "source_built_native_bridge" if args.case == CASES[2] else "authenticated_product_http"),
              "case_id":args.case,"run_id":binding["run_id"],"executable_sha256":binding["executable_sha256"],
              "freeze_sha256":binding["freeze_sha256"],"candidate_manifest_sha256":binding["candidate_manifest_sha256"],
              "git":{"sha":binding["source_sha"]},"observation":{},"cleanup":{"confirmed":True},"evidence_files":{}}
    started = time.monotonic()
    try:
        require_env(binding["run_id"] and binding["case_id"] == args.case and fixed_hex(binding["source_sha"],40)
                    and all(fixed_hex(binding[k],64) for k in ("candidate_manifest_sha256","executable_sha256","freeze_sha256")),
                    "central_frozen_candidate_binding_required")
        before = candidate(root,binding["source_sha"])
        check(before["status"]=="MATCH", "clean_frozen_source_mismatch")
        exe = artifact(args.exe,binding["executable_sha256"])
        require_env(exe["status"] != "UNAVAILABLE", "candidate_binary_required")
        check(exe["status"]=="MATCH","candidate_binary_mismatch")
        require_env(windows_slot(), "windows_release_slot_required")
        slot = {}
        filename = os.environ.get("AI_TUTOR_C_SLOT_FILE")
        pin = os.environ.get("AI_TUTOR_C_SLOT_SHA256")
        require_env(filename and fixed_hex(pin,64), "pinned_slot_configuration_required")
        path = Path(filename)
        require_env(path.is_absolute() and path.is_file(),"pinned_slot_configuration_required")
        with path.open("rb") as stream:
            raw = stream.read(65537)
        check(len(raw) <= 65536 and sha(raw)==pin, "slot_configuration_changed")
        slot = parse_object(raw)
        check(slot.get("schema")=="c_v12.release_slot.v1" and slot.get("source_sha")==binding["source_sha"]
              and slot.get("executable_sha256")==binding["executable_sha256"],"slot_candidate_mismatch")
        require_env(args.case in slot.get("authorized_cases",[]), "case_not_authorized_in_slot")
        report["observation"]["slot_configuration_sha256"] = pin
        if args.case == CASES[0]:
            omni_case(root,slot,args,report)
        elif args.case == CASES[1]:
            teaching_case(root,slot,args,report)
        elif args.case == CASES[2]:
            c_release_voice.run(root,slot,report,args.report.parent)
        else:
            microphone_case(root,slot,args,report)
        check(candidate(root,binding["source_sha"])["status"] == "MATCH"
              and file_digest(args.exe) == binding["executable_sha256"], "candidate_changed_during_case")
        check(report["cleanup"]["confirmed"] is True,"case_cleanup_unconfirmed")
        report.update(status="PASS",reason=None)
        code = 0
    except WaitEnv as exc:
        admitted=report["observation"].get("product_started",False) and report["observation"].get("admission_phase")!="profile_prerequisites"
        report.update(status="FAIL" if admitted else "NOT_RUN",reason="PRODUCT_ASSERTION" if admitted else "ENV_REQUIRED",error_code=str(exc))
        code=1 if admitted else 2
    except ProbeError as exc:
        report.update(status="FAIL",reason="PRODUCT_ASSERTION",error_code=str(exc))
        code = 1
    except (OSError, KeyError, TypeError, ValueError, RuntimeError, AssertionError, queue.Empty, subprocess.SubprocessError) as exc:
        # Suppress untrusted endpoint text, local paths and credentials.
        admitted=report["observation"].get("product_started",False) and report["observation"].get("admission_phase")!="profile_prerequisites"
        report.update(status="FAIL" if admitted else "NOT_RUN",reason="PRODUCT_ASSERTION" if admitted else "EXECUTOR_ERROR",
                      error_code="admitted_"+type(exc).__name__ if admitted else type(exc).__name__)
        code=1 if admitted else 3
    observed = report["observation"]
    observed["elapsed_ms"] = round((time.monotonic()-started)*1000,2)
    for key,name in (("http","c-http-trace.json"),("voice_trace","c-voice-trace.json"),("capture_trace","c-capture-trace.json")):
        if key in observed:
            trace=args.report.parent/name
            write_json(trace,observed.pop(key))
            report["evidence_files"][trace.name]=file_digest(trace)
    write_json(args.report,report)
    print(json.dumps({k:report[k] for k in ("case_id","status","reason")}))
    return code


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--case",choices=CASES,required=True)
    for name in ("root","exe","ui","report"):
        parser.add_argument("--"+name,type=Path,required=True)
    return run(parser.parse_args(argv))
