"""C3 motion/voice diagnostics. Missing explicit settings produce offline WAIT_ENV."""
import argparse
from collections import Counter
from datetime import datetime, timedelta
import json
import math
from pathlib import Path
import re
import sys
import time
import uuid

import c_motion_probe
import c_voice_probe
from c_probe_common import ProbeError, WaitEnv, check, new_report, parse_object, require_env, sha


def parser():
    result = argparse.ArgumentParser(description=__doc__)
    choices = result.add_subparsers(dest="area", required=True)
    motion = choices.add_parser("motion")
    c_motion_probe.arguments(motion)
    voice = choices.add_parser("voice")
    c_voice_probe.arguments(voice)
    confirm = choices.add_parser("correlate", help="Bind a separately observed model run to a saved wire report")
    confirm.add_argument("--wire-report", required=True, type=Path)
    confirm.add_argument("--witness", required=True, type=Path,
                         help="Sanitized deployment/operator evidence, c3.model-witness.v1")
    confirm.add_argument("--source-receipt", required=True, type=Path,
                         help="Independent, sanitized runtime/provider artifact identified by the witness")
    playback = choices.add_parser("playback", help="Read a native bridge receipt and optional human observation")
    playback.add_argument("--playback-report", type=Path, help="Existing synthetic voice-bridge/smoke.py report")
    playback.add_argument("--sequence", type=int, help="Speech operation sequence in that specific bridge run")
    playback.add_argument("--heard", choices=("whole_phrase", "part_of_phrase", "unintelligible", "no_sound"))
    playback.add_argument("--observer-code", help="Operator's non-personal slot alias")
    playback.add_argument("--observed-utc", help="UTC timestamp of listening, for example 2026-12-01T10:05:00Z")
    for command in (motion, voice):
        command.add_argument("--protocol-mock", action="store_true",
                             help="Mark an explicitly supplied stub endpoint as protocol-only")
    for command in (motion, voice, confirm, playback):
        command.add_argument("--output-dir", type=Path,
                             help="Write one new UUID-named JSON file as well as stdout")
    return result


def read_small(path):
    try:
        with path.open("rb") as stream:
            data = stream.read(256 * 1024 + 1)
    except OSError:
        raise WaitEnv("local_evidence_file_unavailable") from None
    check(len(data) <= 256 * 1024, "local_evidence_file_too_large")
    return data, parse_object(data)


def digest_field(obj, name, length=64):
    value = obj.get(name)
    check(isinstance(value, str) and re.fullmatch(f"[a-f0-9]{{{length}}}", value), "invalid_evidence_digest")
    return value


def correlate(args, report):
    # Preserve the original wire report and require a separately recorded,
    # per-run observation. The digest joins the records; it is not a signature.
    raw, wire = read_small(args.wire_report)
    witness_raw, witness = read_small(args.witness)
    check(wire.get("schema") == "c3.probe.v1" and wire.get("status") == "PASS"
          and wire.get("layer") in ("product_http", "model_service_http"), "ineligible_wire_evidence")
    run_id = wire.get("run_id")
    check(isinstance(run_id, str) and str(uuid.UUID(run_id)) == run_id, "invalid_wire_run_id")
    check(witness.get("schema") == "c3.model-witness.v1"
          and witness.get("run_id") == run_id and witness.get("wire_sha256") == sha(raw),
          "witness_run_or_wire_digest_mismatch")
    source_raw, source = read_small(args.source_receipt)
    check(sha(source_raw) == digest_field(witness, "source_receipt_sha256")
          and source.get("schema") == "c3.runtime-receipt.v1", "independent_runtime_receipt_digest_or_schema_mismatch")
    provider = wire["model_evidence"]["provider"]
    check(provider in ("deepseek_flash", "qwen_omni", c_voice_probe.OMNI_MODEL, c_voice_probe.ASR_PROVIDER)
          and witness.get("provider") == provider, "witness_provider_mismatch")
    revision = witness.get("model_version")
    check(isinstance(revision, str) and re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9./_:+-]{0,127}", revision)
          and wire["model_evidence"].get("model_version") in (None, revision), "witness_model_version_mismatch")
    expected_kind = "remote_provider_usage" if provider == "deepseek_flash" else "owned_model_runtime"
    check(witness.get("source") == source.get("source") == expected_kind
          and source.get("provider") == provider and source.get("model_version") == revision,
          "witness_runtime_source_mismatch")
    area, case = wire.get("area"), wire.get("case")
    fixture = wire["input"]
    if area == "motion":
        check(case in c_motion_probe.CASES and fixture.get("fixture") == "named_wave_stay_v1",
              "unknown_wire_fixture")
        rid = wire["observed"]["result"]["request_id"]
        check(isinstance(rid, str) and re.fullmatch(r"c3-[a-f0-9]{32}", rid), "invalid_wire_request_id")
        correlation = {"request_id": rid}
        summary = {"fixture": "named_wave_stay_v1", "sha256": digest_field(fixture, "sha256")}
    else:
        language = fixture.get("language")
        check(area == "voice" and case in ("asr", "asr-cancel-recover", "tts", "tts-cancel-recover")
              and language in ("zh", "en"),
              "unknown_wire_fixture")
        summary = {"fixture": language + "_short", "text_sha256": digest_field(fixture, "text_sha256")}
        if case.startswith("tts"):
            correlation = {"returned_wav_sha256": digest_field(wire["observed"]["waveform"], "sha256")}
        else:
            rid = wire["observed"]["final"]["request_id"]
            check(isinstance(rid, str) and str(uuid.UUID(rid)) == rid, "invalid_wire_request_id")
            correlation = {"request_id": rid}
            summary["wav_sha256"] = digest_field(fixture, "wav_sha256")
    check(witness.get("correlation") == source.get("correlation") == correlation,
          "witness_request_or_waveform_mismatch")
    instance = wire["observed"].get("asr_instance") or wire["observed"].get("exclusive_slot_events", {}).get("instance_id")
    if instance is not None:
        check(source.get("instance_id") == instance, "independent_runtime_instance_mismatch")
    for field, size in (("candidate_commit", 40), ("candidate_binary_sha256", 64)):
        check(digest_field(source, field, size) == digest_field(witness, field, size), "candidate_evidence_mismatch")
    metrics = {}
    for field in ("cold_start_ms", "engine_inference_ms"):
        value = witness.get(field)
        check(value is None or (type(value) in (int, float) and 0 <= value < 1e12 and math.isfinite(value)),
              "invalid_witness_time")
        check(value is None or (type(source.get(field)) in (int, float) and source[field] == value),
              "witness_time_missing_from_source")
        metrics[field] = value
    report.update(case=case, linked_run_id=run_id, input=summary)
    report["observed"] = dict(correlation, wire_sha256=sha(raw), witness_sha256=sha(witness_raw),
                              candidate_commit=digest_field(witness, "candidate_commit", 40),
                              candidate_binary_sha256=digest_field(witness, "candidate_binary_sha256"),
                              source_receipt_sha256=digest_field(witness, "source_receipt_sha256"))
    report["model_evidence"] = {"status": "OPERATOR_ATTESTED_ONLY", "subject": "real_model",
                                "source": expected_kind, "provider": provider, "model_version": revision, **metrics}
    if metrics["cold_start_ms"] is not None:
        report["unobserved"].remove("model_cold_start")
    if metrics["engine_inference_ms"] is not None:
        report["unobserved"].remove("engine_inference_time")


def playback_receipt(args, report):
    require_env(args.playback_report and args.sequence, "independent_native_playback_report_and_sequence_required")
    check(1 <= args.sequence <= 2**63 - 1, "invalid_native_speech_sequence")
    raw, bridge = read_small(args.playback_report)
    check(bridge.get("models") is True and bridge.get("playback") is True
          and bridge.get("microphone_opened") is False and bridge.get("acoustic_measurement") is False,
          "expected_synthetic_native_playback_report")
    events = bridge.get("events")
    check(isinstance(events, list), "native_bridge_events_missing")
    rid = "r" + str(args.sequence)
    matched = [e for e in events if isinstance(e, dict) and e.get("id") == rid
               and type(e.get("sequence")) is int and e["sequence"] == args.sequence]
    starts = [i for i, e in enumerate(matched) if e.get("event") == "speech_started"]
    terminals = [i for i, e in enumerate(matched) if e.get("event") in ("completed", "canceled", "failed")]
    check(starts and len(terminals) == 1 and max(starts) < terminals[0], "native_speech_receipts_incomplete")
    for i in starts:
        receipt = matched[i]["data"]["receipt"]
        check(receipt.get("engine_kind") == "qwen_pcm" and receipt.get("milestone") == "first_callback_submission"
              and isinstance(receipt.get("playback_id"), str) and bool(receipt["playback_id"])
              and type(receipt.get("epoch")) is int, "native_pcm_submission_unconfirmed")
    terminal = matched[terminals[0]]["event"]
    report.update(case="native_speech", input={"bridge_report_sha256": sha(raw), "request_id": rid,
                                              "operation_sequence": args.sequence})
    report["observed"] = {"native_engine": "qwen_pcm", "chunks_with_callback_submission": len(starts),
                          "native_terminal": terminal, "speaker_output_measured_by_bridge": False}
    if args.heard is None:
        check(args.observer_code is None and args.observed_utc is None, "human_observation_missing")
        return
    require_env(args.observer_code and args.observed_utc, "operator_alias_and_observation_time_required")
    check(re.fullmatch("[A-Za-z0-9_.-]{1,64}", args.observer_code), "invalid_operator_alias")
    observed = datetime.fromisoformat(args.observed_utc.replace("Z", "+00:00"))
    check(observed.utcoffset() == timedelta(0), "observation_time_must_be_utc")
    report["field_observation"] = {"status": "OPERATOR_RECORDED", "operator_observed": args.heard,
                                   "observer_alias_sha256": sha(args.observer_code.encode()),
                                   "observed_utc": observed.isoformat()}
    report["unobserved"].remove("human_listening")


def execute(args, *, protocol_mock=False):
    layer = {"motion": "product_http", "voice": "model_service_http", "correlate": "operator_attestation",
             "playback": "field_observed" if getattr(args, "heard", None) else "native_pcm_receipt"}[args.area]
    protocol_mock = protocol_mock or getattr(args, "protocol_mock", False)
    report = new_report(args.area, getattr(args, "case", None), "protocol_mock" if protocol_mock else layer)
    started = time.monotonic()
    try:
        if args.area == "correlate":
            correlate(args, report)
        elif args.area == "playback":
            playback_receipt(args, report)
        elif args.area == "motion":
            c_motion_probe.run(args, report)
        else:
            c_voice_probe.run(args, report)
    except (ProbeError, AttributeError, KeyError, TypeError, ValueError, OverflowError) as error:
        report["status"] = "WAIT_ENV" if isinstance(error, WaitEnv) else "FAIL"
        report["reason"] = str(error) if isinstance(error, ProbeError) else "unexpected_evidence_shape"
    except KeyboardInterrupt:
        report["status"], report["reason"] = "FAIL", "operator_interrupted"
    else:
        report["status"] = "RECORDED" if args.area == "playback" and args.heard else "PASS"
    report["sent_http_requests"] = dict(Counter(s["operation"] for s in report["http_samples"] if s["sent"]))
    report["elapsed_ms"] = round(1000 * (time.monotonic() - started), 3)
    return report


def main(argv=None):
    args = parser().parse_args(argv)
    report = execute(args)
    text = json.dumps(report, ensure_ascii=False, allow_nan=False, indent=2)
    if args.output_dir is not None:
        try:
            args.output_dir.mkdir(parents=True, exist_ok=True)
            with (args.output_dir / (report["run_id"] + ".json")).open("x", encoding="utf-8") as output:
                output.write(text + "\n")
        except OSError:
            print("evidence_output_unavailable", file=sys.stderr)
            return 1
    print(text)
    return {"PASS": 0, "RECORDED": 0, "FAIL": 1, "WAIT_ENV": 2}[report["status"]]


if __name__ == "__main__":
    raise SystemExit(main())
