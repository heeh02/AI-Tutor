"""Run the candidate's owned Qwen ASR and native TTS bridge on fixed synthetic words."""
import base64
import importlib.util
import json
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
from types import SimpleNamespace

from c_probe_common import ProbeError, check, require_env, sha
from c_voice_probe import CLIPS, normalize, wav_pcm


def module(path):
    spec = importlib.util.spec_from_file_location("c_slot_" + path.stem, path)
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def build_bridge(root, binary_label, observation, target):
    from c_acceptance_batch import command, file_digest
    shell = shutil.which("powershell") or shutil.which("pwsh")
    require_env(shell and shutil.which("cargo"), "windows_cargo_and_powershell_required")
    result = command([shell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File",
                      str(root / "scripts/build-rust.ps1"), "build", "--locked", "--offline", "-p", "ai-tutor",
                      "--target-dir", str(target), "--bin", binary_label, "--message-format=json-render-diagnostics"], root, 1200)
    observation["bridge_build_output_sha256"] = sha(result.output)
    if result.code and any(msg in result.output for msg in (b"no matching package", b"--offline was specified", b"libclang", b"cannot find link.exe")):
        require_env(False, "offline_native_build_prerequisites")
    check(result.code == 0 and not result.timed_out, "voice_bridge_candidate_build_failed")
    for line in reversed(result.output.splitlines()):
        try:
            row = json.loads(line)
        except (ValueError, UnicodeError):
            continue
        if not isinstance(row, dict) or row.get("reason") != "compiler-artifact":
            continue
        if (row.get("target", {}).get("name") == binary_label and row.get("executable")
                and Path(row["target"]["src_path"]).resolve() == root / "rust/ai-tutor/src/bin" / (binary_label+".rs")
                and Path(row["manifest_path"]).resolve() == root / "rust/ai-tutor/Cargo.toml"):
            binary = Path(row["executable"]).resolve(strict=True)
            check(row.get("fresh") is False and binary.is_relative_to(target.resolve()),
                  "voice_bridge_must_be_built_in_new_private_target")
            observation["source_built_bridge_sha256"] = file_digest(binary)
            return binary
    raise ProbeError("candidate_voice_bridge_artifact_missing")


def verify_spoken(start, end):
    receipt = start["data"]["receipt"]
    chunks = end["data"]["chunks"]
    check(isinstance(chunks, list) and len(chunks) == 1, "unexpected_fixed_phrase_chunk_count")
    outcome = chunks[0]
    check(receipt["engine_kind"] == outcome["engine_kind"] == "qwen_pcm"
          and receipt["milestone"] == "first_callback_submission" and isinstance(receipt["playback_id"],str)
          and receipt["playback_id"] and type(receipt["epoch"]) is int
          and receipt["playback_id"] == outcome["playback_id"] and receipt["epoch"] == outcome["epoch"]
          and outcome["state"] == "completed" and type(outcome["callback_submitted_frames"]) is int
          and outcome["callback_submitted_frames"] > 0 and outcome["predicted_output_drained"] is True
          and outcome["speaker_output_measured"] is False, "native_playback_or_drain_receipt_invalid")
    return {"engine": "qwen_pcm", "playback_id": receipt["playback_id"], "epoch": receipt["epoch"],
            "submitted_frames": outcome["callback_submitted_frames"], "predicted_output_drained": True,
            "speaker_output_measured": False}


def retire_bridge(bridge,report):
    try:
        bridge.stop()
        closed = [r["data"] for r in bridge.history if r["event"] == "shutdown"]
        check(len(closed) == 1 and closed[0]["phase"] == "stopped" and closed[0]["cleanup_confirmed"] is True
              and all(closed[0]["cleanup"][k].get("process_started") is True and
                      closed[0]["cleanup"][k].get("linux_cleanup_confirmed") is True for k in ("asr","tts"))
              and bridge.process.returncode == 0, "owned_voice_retirement_unconfirmed")
        report["cleanup"] = {"confirmed":True,"bridge_exit":0,"asr_and_tts_processes_retired":True}
    finally:
        trace=report["observation"].setdefault("voice_trace",[])
        trace.append([{"event":row["event"],"id":row.get("id"),"sequence":row.get("sequence"),
                       "elapsed_seconds":row["observed_seconds"],
                       "data_sha256":sha(json.dumps(row.get("data"),sort_keys=True,ensure_ascii=False,separators=(",",":")).encode())}
                      for row in bridge.history])
        if bridge.process.poll() is None:
            bridge.process.stdin.close()
            try:
                bridge.process.wait(timeout=30)
            except subprocess.TimeoutExpired:
                bridge.process.kill()
                bridge.process.wait(timeout=10)


def run(root, slot, report, evidence_dir):
    from c_acceptance_batch import file_digest
    prep = module(root / "scripts/voice-bridge/prepare_demo.py")
    bridge_module = module(root / "scripts/voice-bridge/smoke.py")
    config = slot.get("voice")
    require_env(isinstance(config, dict), "voice_slot_settings_required")
    tts_pin = config.get("tts_manifest_sha256")
    manifest = root / prep.TTS_MODEL / "download-manifest.json"
    require_env(manifest.is_file() and tts_pin, "acquisition_pinned_tts_manifest_required")
    check(file_digest(manifest) == tts_pin, "tts_acquisition_manifest_changed")
    for row in json.loads((root / "scripts/final-asr/qwen-model.json").read_text())["files"]:
        if row["runtime_required"]:
            require_env((root / prep.ASR_MODEL / row["path"]).is_file(), "qwen_asr_weights_unavailable")
    for filename in prep.TTS_FILES:
        require_env((root / prep.TTS_MODEL / filename).is_file(), "qwen_tts_weights_unavailable")
    settings = {k: config.get(k) for k in ("distribution","final_asr_python","final_asr_cache","tts_environment")}
    require_env(all(isinstance(v,str) and v for v in settings.values()), "voice_slot_interpreters_required")
    check(root.drive.lower() == evidence_dir.drive.lower(), "voice_fixture_must_share_weight_volume")
    obs = report["observation"]
    obs.update(asr_revision=prep.ASR_REVISION, tts_revision=prep.TTS_REVISION,
               asr_manifest_sha256=file_digest(root / "scripts/final-asr/qwen-model.json"),
               tts_manifest_sha256=tts_pin, fixed_inputs={}, recognition={}, speech={})
    with tempfile.TemporaryDirectory(dir=evidence_dir, prefix="owned-voice-") as tmp:
        binary = build_bridge(root,"ai-tutor-voice-bridge",obs,Path(tmp)/"target")
        voice_root = Path(tmp) / "fixture"
        _, helpers, assets = prep.prepare(SimpleNamespace(source_root=root, voice_root=voice_root, **settings))
        obs.update(verified_model_files=assets, copied_helpers=helpers)
        # The bridge owns the native device and both model processes. Its own
        # shutdown receipt, and the process handle, are independent observations.
        class ScopedBridge(bridge_module.Bridge):
            def wait(self,event,request=None,timeout=20):
                value=super().wait(event,request,timeout)
                check(value.get("version")==1 and value.get("event")==event and (request is None or
                      (value.get("id")==request["id"] and value.get("sequence")==request["sequence"])),
                      "voice_bridge_result_scope_mismatch")
                return value
        bridge = ScopedBridge(binary, voice_root)
        obs["product_started"]=True
        report["cleanup"]["confirmed"] = False
        try:
            hello = bridge.wait("hello")
            check(hello["data"]["asr"]["sample_rate"] == 16000 and hello["data"]["tts"]["pcm_sample_rate"] == 24000,
                  "candidate_bridge_capability_mismatch")
            scope = {"owner":"synthetic-c8","generation":1}
            bound = bridge.wait("bound", bridge.send("bind", scope=scope))
            check(bound["data"]["scope"] == scope, "bridge_scope_mismatch")
            prepare = bridge.send("prepare")
            bridge.wait("accepted", prepare)
            ready = bridge.wait("completed", prepare, timeout=600)["data"]
            check(ready["tts_ready"] is True and ready["asr_ready"] is True, "voice_pair_not_prepared")
            for lang, (text, pin, language) in CLIPS.items():
                wav = (root / "rust/ai-tutor/tests/fixtures/voice_endpoint_v1/audio" / (lang+"_short.wav")).read_bytes()
                check(sha(wav) == pin, "fixed_wav_digest_mismatch")
                pcm = wav_pcm(wav, 16000)
                req = bridge.send("transcribe", scope=scope, wav_base64=base64.b64encode(wav).decode("ascii"))
                bridge.wait("accepted", req)
                began = time.monotonic()
                final = bridge.wait("completed", req, timeout=65)["data"]
                matches = final["final"] is True and normalize(final["text"]) == normalize(text)
                obs["fixed_inputs"][lang] = {"wav_sha256":pin,"text_sha256":sha(text.encode()),"pcm_sha256":sha(pcm)}
                obs["recognition"][lang] = {"final_sha256":sha(final["text"].encode()),"matches_reference":matches,
                    "detected_language":final["detected_language"],"elapsed_ms":round((time.monotonic()-began)*1000,2)}
                check(matches and final["provider"] == "qwen3_asr_1_7b" and final["detected_language"] == language,
                      "fixed_audio_recognition_mismatch")
            # Cancel after a real start, then send two fresh short phrases.
            old = bridge.send("speak", scope=scope, text=("This sentence is deliberately long. " * 40), language="en")
            bridge.wait("accepted", old)
            start = bridge.wait("speech_started", old, timeout=90)["data"]["receipt"]
            check(start["engine_kind"] == "qwen_pcm" and start["milestone"] == "first_callback_submission", "cancel_start_missing")
            stop = bridge.send("cancel", operation_id=old["id"], operation_sequence=old["sequence"])
            bridge.wait("cancel_requested", stop)
            canceled = bridge.wait("canceled", old, timeout=60)
            check(canceled["data"].get("stop_error") is None, "native_cancel_failed")
            obs["cancel"] = {"playback_id":start["playback_id"],"epoch":start["epoch"],"old_sequence":old["sequence"]}
            known_ids={start["playback_id"]}
            previous_epoch=start["epoch"]
            for lang, (text, _, _) in CLIPS.items():
                req = bridge.send("speak", scope=scope, language=lang, text=text)
                bridge.wait("accepted", req)
                started = bridge.wait("speech_started", req, timeout=90)
                completed = bridge.wait("completed", req, timeout=90)
                obs["speech"][lang] = verify_spoken(started, completed)
                current=obs["speech"][lang]
                check(current["epoch"]>previous_epoch and current["playback_id"] not in known_ids,"stale_playback_reused")
                previous_epoch=current["epoch"]
                known_ids.add(current["playback_id"])
        finally:
            retire_bridge(bridge, report)
        # A second native process must load both models after confirmed old process exits.
        restarted = ScopedBridge(binary, voice_root)
        report["cleanup"]["confirmed"] = False
        try:
            restarted.wait("hello")
            scope = {"owner":"synthetic-c8-restart","generation":2}
            restarted.wait("bound",restarted.send("bind",scope=scope))
            req = restarted.send("prepare")
            restarted.wait("accepted",req)
            ready = restarted.wait("completed",req,timeout=600)["data"]
            check(ready["asr_ready"] is True and ready["tts_ready"] is True,"voice_restart_prepare_failed")
            req = restarted.send("speak",scope=scope,language="en",text=CLIPS["en"][0])
            restarted.wait("accepted",req)
            started = restarted.wait("speech_started",req,timeout=90)
            ended = restarted.wait("completed",req,timeout=90)
            obs["restart"] = {"old_exit":bridge.process.returncode,"new_prepare":True,
                              "playback":verify_spoken(started,ended)}
        finally:
            retire_bridge(restarted, report)
        check(file_digest(binary) == obs["source_built_bridge_sha256"], "voice_bridge_changed")
