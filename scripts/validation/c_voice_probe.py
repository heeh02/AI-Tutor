"""Fixed synthetic WAV/PCM through existing final ASR and Omni speech services."""
import os
from pathlib import Path
import re
import time
import unicodedata
import uuid
import struct

from c_probe_common import (Loopback, ProbeError, WaitEnv, cancellation_pair, check,
                            require_env, sha)


FIXTURES = Path(__file__).resolve().parents[2] / "rust/ai-tutor/tests/fixtures/voice_endpoint_v1/audio"
CLIPS = {
    "zh": ("先让小车停下来。", "ad72efd95a1abc540737554f9ccb63b7a9933effb75e5e458824a90363bb9a33",
           "Chinese"),
    "en": ("First, stop the car.", "670191397605e3f21f2b0e331852b665f91e5ee21cb9573f2ffdd93aff825a9f",
           "English"),
}
ASR_MODEL = "Qwen/Qwen3-ASR-1.7B"
ASR_REVISION = "7278e1e70fe206f11671096ffdd38061171dd6e5"
ASR_SDK = "7c6daf77a2421100f5fb066495372c00129d39ff"
ASR_PROVIDER = "Qwen3-ASR-1.7B / PyTorch BF16 / local offline final"
OMNI_MODEL = "qwen2_5_omni"
OMNI_CHECKPOINT = "Qwen2.5-Omni-7B-GPTQ-Int4"


def arguments(parser):
    parser.add_argument("--case", choices=("asr", "asr-cancel-recover", "tts", "tts-cancel-recover"),
                        default="asr")
    parser.add_argument("--lang", choices=CLIPS, required=True)
    parser.add_argument("--asr-port", type=int)
    parser.add_argument("--asr-instance", help="Instance ID of isolated final-ASR service")
    parser.add_argument("--generation", type=int, help="Next generation reserved on this isolated ASR instance")
    parser.add_argument("--tts-port", type=int, help="Isolated Omni service port")
    parser.add_argument("--tts-deadline-ms", type=int, default=250,
                        help="Injected first-call budget in tts-cancel-recover only")


def wav_pcm(data, rate):
    max_pcm = rate * 2 * (90 if rate == 24000 else 20)
    check(44 <= len(data) <= max_pcm + 65536 and data[:4] == b"RIFF" and data[8:12] == b"WAVE"
          and int.from_bytes(data[4:8], "little") + 8 == len(data), "invalid_riff_wav")
    cursor, chunks, formatted, pcm = 12, 0, False, None
    while cursor < len(data):
        chunks += 1
        check(chunks <= 128 and cursor + 8 <= len(data), "invalid_wave_chunks")
        name, size = struct.unpack_from("<4sI", data, cursor)
        start = cursor + 8
        end = start + size
        cursor = end + size % 2
        check(cursor <= len(data), "invalid_wave_chunks")
        if name == b"fmt ":
            check(not formatted and size in (16, 18)
                  and (size == 16 or data[end-2:end] == bytes(2))
                  and struct.unpack_from("<HHIIHH", data, start) == (1, 1, rate, rate*2, 2, 16),
                  "unexpected_wav_format")
            formatted = True
        elif name == b"data":
            check(formatted and pcm is None and 0 < size <= max_pcm and size % 2 == 0,
                  "unexpected_wav_data")
            pcm = data[start:end]
    check(pcm is not None and any(pcm) and len(data)-len(pcm) <= 65536, "empty_or_truncated_wav_pcm")
    return pcm


def normalize(text):
    return "".join(c for c in unicodedata.normalize("NFKC", text).casefold() if c.isalnum())


def asr_identity(data, instance):
    check(type(data.get("protocol_version")) is int and data["protocol_version"] == 1
          and data.get("instance_id") == instance, "asr_instance_or_protocol_mismatch")


def confirm_final(reply, instance, rid, generation, language, report):
    data = reply.ok()
    asr_identity(data, instance)
    check(data.get("request_id") == rid and type(data.get("recording_generation")) is int
          and data["recording_generation"] == generation and data.get("final") is True,
          "asr_stale_or_nonfinal_transcript")
    check(data.get("provider") == ASR_PROVIDER and data.get("model_id") == ASR_MODEL
          and data.get("model_revision") == ASR_REVISION and data.get("sdk_commit") == ASR_SDK
          and data.get("backend") == "transformers" and data.get("precision") == "bfloat16"
          and data.get("attention") == "sdpa" and type(data.get("max_new_tokens")) is int
          and data["max_new_tokens"] == 512, "asr_model_receipt_mismatch")
    calls = data.get("generation_calls")
    check(data.get("possible_truncation") is False and isinstance(calls, list) and len(calls) == 1
          and isinstance(calls[0], dict), "asr_truncation_or_generation_count")
    call = calls[0]
    tokens = call.get("new_tokens")
    check(type(tokens) is int and 1 <= tokens <= 512 and call.get("ended_with_eos") is True
          and call.get("hit_token_limit") is (tokens == 512)
          and isinstance(call.get("raw_decoder_text"), str) and bool(call["raw_decoder_text"]),
          "asr_incomplete_generation")
    transcript = data.get("text")
    check(isinstance(transcript, str) and 0 < len(transcript) <= 8000, "asr_empty_or_invalid_text")
    expected, _, expected_language = CLIPS[language]
    matches = normalize(transcript) == normalize(expected)
    detected = data.get("detected_language")
    report["observed"]["final"] = {
        "request_id": rid, "generation": generation, "final": True,
        "matches_fixture_normalized": matches, "matches_fixture_language": detected == expected_language,
        "normalized_text_sha256": sha(normalize(transcript).encode()), "generated_tokens": tokens,
        "return_format": "json_offline_final",
    }
    report["model_evidence"].update(provider=ASR_PROVIDER, model_version=ASR_REVISION, sdk_commit=ASR_SDK)
    check(matches and detected == expected_language, "asr_fixture_transcript_or_language_mismatch")


def asr(args, report, pcm):
    token = os.environ.get("AI_TUTOR_C3_ASR_TOKEN", "")
    require_env(args.asr_port is not None and args.asr_instance and args.generation is not None and token,
                "isolated_asr_port_instance_generation_and_credential_required")
    instance, generation = args.asr_instance, args.generation
    check(re.fullmatch("[0-9a-f]{32}", instance) and re.fullmatch(r"[A-Za-z0-9_.-]{24,256}", token),
          "asr_instance_or_credential_unusable")
    check(0 <= generation <= 2**64 - (2 if args.case == "asr-cancel-recover" else 1),
          "asr_generation_out_of_range")
    client = Loopback(args.asr_port, {"Authorization": "Bearer " + token,
                                      "X-ASR-Instance": instance}, report)

    def busy():
        data = client.request("asr_health", "/health", max_bytes=65536).ok()
        asr_identity(data, instance)
        check(data.get("provider") == ASR_PROVIDER and data.get("inference_mode") == "offline_final"
              and type(data.get("busy")) is bool, "asr_health_identity_mismatch")
        require_env(data.get("ready") is True and data.get("phase") == "warm_ready"
                    and data.get("model_ready") is True and data.get("warmup_completed") is True
                    and data.get("closing") is False, "isolated_asr_not_warm")
        return data["busy"]

    require_env(not busy(), "isolated_asr_already_busy")
    report["observed"]["asr_instance"] = instance

    def submit(rid, gen, sent=None):
        headers = {"X-ASR-Request-Id": rid, "X-Recording-Generation": str(gen),
                   "Content-Type": "application/octet-stream", "X-Audio-Sample-Rate": "16000",
                   "X-Audio-Channels": "1", "X-Audio-Encoding": "pcm_s16le",
                   "X-Audio-Sample-Count": str(len(pcm) // 2)}
        return client.request("asr_transcribe", "/v1/asr/transcribe", method="POST",
                              headers=headers, body=pcm, timeout=65, max_bytes=65536, sent=sent)

    def cancel(rid, gen, label):
        reply = client.request(label, "/v1/asr/cancel", method="POST", body=b"",
                               headers={"X-ASR-Request-Id": rid, "X-Recording-Generation": str(gen)})
        data = reply.ok()
        asr_identity(data, instance)
        check(data.get("request_id") == rid and type(data.get("recording_generation")) is int
              and data["recording_generation"] == gen and type(data.get("canceled")) is bool
              and type(data.get("gpu_busy")) is bool, "asr_cancel_identity_mismatch")
        matched, retired = data["canceled"], data.get("worker_retired")
        check((matched and type(retired) is bool and (retired or data["gpu_busy"]))
              or (not matched and retired is None), "asr_cancel_state_invalid")
        return {"request_id": rid, "generation": gen, "matched": matched,
                "worker_retired_at_cancel": retired, "gpu_busy_at_cancel": data["gpu_busy"]}

    rid = str(uuid.uuid4())
    try:
        if args.case == "asr-cancel-recover":
            def await_busy(pending):
                deadline = time.monotonic() + 2
                while time.monotonic() < deadline and not pending.done():
                    if busy():
                        break
                    time.sleep(.025)

            receipt, old = cancellation_pair(lambda sent: submit(rid, generation, sent),
                                             lambda: cancel(rid, generation, "asr_cancel"), await_busy)
            old_data = old.json()
            asr_identity(old_data, instance)
            receipt["old_final_returned"] = old_data.get("final") is True
            receipt["old_reply_canceled"] = old.status == 409 and old_data.get("error") == "request_canceled"
            report["observed"]["cancellation"] = receipt
            check(receipt["matched"] and receipt["old_reply_canceled"] and not receipt["old_final_returned"],
                  "asr_cancel_did_not_fence_old_final")
            deadline = time.monotonic() + 10
            while busy():
                check(time.monotonic() < deadline, "asr_worker_retirement_unconfirmed")
                time.sleep(.1)
            report["observed"]["idle_before_next_request"] = True
            rid, generation = str(uuid.uuid4()), generation + 1
        reply = submit(rid, generation)
        confirm_final(reply, instance, rid, generation, args.lang, report)
    except (ProbeError, KeyboardInterrupt):
        try:
            report["cleanup"]["asr_cancel_after_failure"] = cancel(rid, generation, "asr_cleanup_cancel")
        except ProbeError as error:
            report["cleanup"]["asr_cancel_error"] = str(error)
        raise
    finally:
        try:
            report["cleanup"]["asr_idle"] = not busy()
        except ProbeError as error:
            report["cleanup"]["asr_idle_error"] = str(error)
    check(report["cleanup"].get("asr_idle") is True, "asr_idle_unconfirmed")


def runtime_snapshot(catalog):
    runtime = catalog.get("x_ai_tutor", {}).get("runtime")
    require_env(isinstance(runtime, dict) and runtime.get("schema_version") == 1,
                "omni_runtime_event_observation_unavailable")
    check(isinstance(runtime.get("instance_id"), str) and re.fullmatch("[a-f0-9]{32}", runtime["instance_id"])
          and isinstance(runtime.get("events"), list) and len(runtime["events"]) <= 64
          and type(runtime.get("queued")) is int and runtime["queued"] >= 0 and "active" in runtime,
          "invalid_omni_runtime_snapshot")
    numbers = [event.get("seq") for event in runtime["events"] if isinstance(event, dict)]
    check(len(numbers) == len(runtime["events"]) and all(type(n) is int and n > 0 for n in numbers)
          and all(b == a + 1 for a, b in zip(numbers, numbers[1:])), "invalid_omni_event_sequences")
    return runtime


def tts_recovery_events(before, after, report):
    check(before["instance_id"] == after["instance_id"], "omni_service_restarted_during_probe")
    cursor = before["events"][-1]["seq"] if before["events"] else 0
    events = [e for e in after["events"] if e["seq"] > cursor]
    check(events and events[0]["seq"] == cursor + 1 and after["queued"] == 0
          and after["active"] is None, "omni_event_gap_or_busy_after_recovery")
    check([e.get("event") for e in events] ==
          ["admitted", "caller_cancelled", "engine_exited", "admitted", "engine_exited"]
          and all(e.get("operation") == "speech" and type(e.get("work_id")) is int and e["work_id"] > 0 for e in events),
          "omni_cancel_exit_and_readmission_order_unconfirmed")
    old, new = events[0]["work_id"], events[3]["work_id"]
    check(old != new and [e["work_id"] for e in events] == [old, old, old, new, new]
          and events[1].get("reason") == "deadline" and events[1].get("phase") == "running"
          and events[2].get("reason") in ("returned", "failed") and events[4].get("reason") == "returned",
          "omni_cancel_exit_and_readmission_identity_unconfirmed")
    report["observed"]["exclusive_slot_events"] = {
        "instance_id": before["instance_id"],
        "events": [{k: e[k] for k in (("seq", "work_id", "event") if e["event"] == "admitted"
                                        else ("seq", "work_id", "event", "reason"))} for e in events],
    }
    report["cleanup"]["omni_idle_after_recovery"] = True


def tts(args, report, text):
    token = os.environ.get("AI_TUTOR_C3_TTS_TOKEN", "")
    require_env(args.tts_port is not None and token, "isolated_omni_speech_port_and_credential_required")
    check(32 <= len(token) <= 512 and all(33 <= ord(c) <= 126 for c in token),
          "tts_credential_unusable")
    client = Loopback(args.tts_port, {"Authorization": "Bearer " + token}, report)
    catalog = client.request("tts_models", "/v1/models").ok()
    models = catalog.get("data")
    check(isinstance(models, list) and any(isinstance(row, dict) and row.get("id") == OMNI_MODEL
          and row.get("checkpoint") == OMNI_CHECKPOINT and row.get("local") is True for row in models),
          "tts_model_catalog_mismatch")
    def speech(label, budget):
        return client.request(label, "/v1/audio/speech", method="POST",
                              headers={"X-AI-Tutor-Timeout-Ms": str(budget)},
                              payload={"model": OMNI_MODEL, "input": text, "voice": "Chelsie",
                                       "response_format": "wav"}, timeout=125, max_bytes=8 * 1024 * 1024)

    before = None
    if args.case == "tts-cancel-recover":
        before = runtime_snapshot(catalog)
        require_env(before["queued"] == 0 and before["active"] is None, "isolated_omni_already_busy")
        check(1 <= args.tts_deadline_ms <= 5000, "injected_deadline_out_of_range")
        old = speech("tts_injected_deadline", args.tts_deadline_ms)
        canceled = (old.status == 504 and old.json().get("error", {}).get("code") == "deadline_exceeded")
        report["observed"]["cancellation"] = {"source": "injected_sidecar_deadline",
                                               "deadline_ms": args.tts_deadline_ms,
                                               "old_wav_returned": old.status == 200 and old.mime == "audio/wav",
                                               "deadline_rejection": canceled}
        check(canceled, "tts_first_request_did_not_expire")
    reply = speech("tts_speech", 120000)
    if reply.status != 200:
        reply.ok()
    check(reply.mime == "audio/wav" and reply.headers.get("x-speech-sample-rate") == "24000"
          and reply.headers.get("x-speech-validation") == "model_text_match_only", "tts_audio_headers_invalid")
    pcm = wav_pcm(reply.body, 24000)
    report["model_evidence"].update(provider=OMNI_MODEL, checkpoint=OMNI_CHECKPOINT)
    report["observed"]["waveform"] = {
        "return_format": "audio/wav", "sha256": sha(reply.body), "pcm_sha256": sha(pcm),
        "sample_rate_hz": 24000, "channels": 1, "sample_width_bytes": 2,
        "nonzero_pcm": True, "frames_received_by_probe": len(pcm) // 2,
        "text_validation": "model_text_match_only", "pcm_sent_to_output_device": False,
    }
    if before is not None:
        after = runtime_snapshot(client.request("tts_models_after_recovery", "/v1/models").ok())
        tts_recovery_events(before, after, report)


def run(args, report):
    language = args.lang
    text, expected_hash, _ = CLIPS[language]
    report["observed"].update(microphone_opened=False, speaker_output_requested=False, raw_media_saved=False)
    report["input"] = {"language": language, "fixture": language + "_short", "text_sha256": sha(text.encode())}
    report["unobserved"] += ["microphone_path", "native_pcm_playback_delivery", "acoustic_quality"]
    if args.case.startswith("tts"):
        report["input"]["source"] = "fixed_synthetic_text"
        tts(args, report, text)
    else:
        report["input"].update(source="fixed_synthetic_wav", wav_sha256=expected_hash)
        try:
            wav = (FIXTURES / (language + "_short.wav")).read_bytes()
        except OSError:
            raise WaitEnv("repository_synthetic_wav_unavailable") from None
        check(sha(wav) == expected_hash, "fixture_sha256_mismatch")
        pcm = wav_pcm(wav, 16000)
        report["input"].update(pcm_sha256=sha(pcm), pcm_frames=len(pcm) // 2, sample_rate_hz=16000)
        asr(args, report, pcm)
