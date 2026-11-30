"""Synthetic, planning-only cases for the authenticated Workstation HTTP API."""
import re
import uuid
from pathlib import Path

from c_probe_common import (Loopback, ProbeError, WaitEnv, cancellation_pair, check,
                            parse_object, require_env, sha)


PLAN = "/api/companion/motion/plan"
CANCEL = "/api/companion/motion/cancel"
INSTRUCTION = "请在原地用命名动作 wave 轻轻挥手，持续 1200 毫秒。仅使用命名动作，不使用关键帧。"
FAILURES = {"motion_provider_unavailable", "motion_provider_failed", "motion_invalid_output"}
CASES = ("omni", "no-fallback", "fallback", "deepseek-direct", "cancel-recover", "cancel-fallback")


def arguments(parser):
    parser.add_argument("--case", choices=CASES, default="omni")
    parser.add_argument("--server-descriptor", type=Path,
                        help="Isolated Workstation runtime/server.json (port + cookie)")
    parser.add_argument("--learner-id", help="Expected current, synthetic simulator learner")
    parser.add_argument("--remote-authorized", action="store_true",
                        help="Permit the specifically selected case to call DeepSeek")
    parser.add_argument("--local-fault", choices=("natural", "injected"),
                        help="For fault cases, how this slot's local failure arose")
    parser.add_argument("--cancel-delay-ms", type=int, default=100,
                        help="Delay after sending the plan bytes, without assuming an engine phase")


def workstation(args, report):
    require_env(args.server_descriptor is not None and args.learner_id,
                "explicit_isolated_server_and_simulator_learner_required")
    try:
        with args.server_descriptor.open("rb") as handle:
            raw = handle.read(8193)
        check(len(raw) <= 8192, "workstation_descriptor_too_large")
        descriptor = parse_object(raw)
    except OSError:
        raise WaitEnv("workstation_descriptor_unavailable") from None
    token = descriptor.get("token")
    check(isinstance(token, str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,512}", token),
          "workstation_cookie_unusable")
    return Loopback(descriptor.get("port"), {"Cookie": "ai_tutor_local=" + token}, report)


def current_context(client, learner, expected_provider, report):
    health = client.request("workstation_health", "/api/health").ok()
    check(health.get("application") == "ai-tutor-local" and health.get("implementation") == "Rust"
          and health.get("status") == "ok", "unexpected_workstation")
    world = client.request("world", "/api/companion/world").ok()
    identity = world.get("identity")
    check(isinstance(identity, dict) and identity.get("namespace") == "simulator"
          and identity.get("learner_id") == learner, "current_synthetic_learner_mismatch")
    check(isinstance(identity.get("session_id"), str) and 0 < len(identity["session_id"]) <= 128
          and all(type(identity.get(k)) is int and identity[k] >= 0
                  for k in ("learner_epoch", "generation")), "invalid_world_identity")
    check(isinstance(world.get("world_revision"), str)
          and re.fullmatch(r"world_[a-f0-9]{64}", world["world_revision"])
          and world.get("rig_version") == "lite_motion_v1", "invalid_world_revision_or_rig")
    catalog = client.request("capabilities", "/api/companion/capabilities").ok()
    models = catalog.get("models")
    check(isinstance(models, list), "unexpected_capabilities")
    selected = [m.get("id") for m in models if isinstance(m, dict) and m.get("selected") is True
                and m.get("id") in ("kimi", "qwen_omni", "deepseek_flash")]
    require_env(selected == [expected_provider], "isolated_workstation_provider_selection_mismatch")
    report["observed"]["selected_provider"] = expected_provider
    report["observed"]["identity"] = {
        "namespace": "simulator", "learner_id_sha256": sha(learner.encode()),
        "session_id_sha256": sha(identity["session_id"].encode()),
        "learner_epoch": identity["learner_epoch"], "generation": identity["generation"],
    }
    return world


def named_wave(reply, rid, world, provider, fallback):
    if reply.status == 400 and reply.json().get("detail") == "motion_provider_unavailable":
        raise WaitEnv("motion_provider_unavailable")
    data = reply.ok()
    check(data.get("request_id") == rid and data.get("identity") == world["identity"]
          and all(type(data["identity"].get(k)) is int for k in ("learner_epoch", "generation")),
          "motion_response_identity_mismatch")
    check(data.get("world_revision") == world["world_revision"]
          and data.get("rig_version") == world["rig_version"]
          and isinstance(data.get("context_snapshot_id"), str)
          and re.fullmatch(r"ctx_[a-f0-9]{64}", data["context_snapshot_id"]),
          "motion_response_snapshot_mismatch")
    check(data.get("provider") == provider and "fallback_reason" in data and "fallback_from" in data,
          "motion_actual_provider_mismatch")
    if fallback:
        check(data["fallback_from"] == "qwen_omni" and isinstance(data["fallback_reason"], str)
              and data["fallback_reason"] in FAILURES,
              "motion_fallback_receipt_mismatch")
    else:
        check(data["fallback_from"] is None and data["fallback_reason"] is None,
              "unexpected_motion_fallback")
    execution = data.get("execution")
    check(isinstance(execution, dict) and execution.get("status") == "planned_only"
          and execution.get("executed") is False and execution.get("virtual_only") is True
          and execution.get("actuator_execution") is False and execution.get("requires_renderer_binding") is True,
          "motion_planning_only_receipt_invalid")
    # This exact named-action fixture needs none of the general joint validator
    # replicated here. The product serializes the already validated Rust plan.
    plan = data.get("plan")
    check(isinstance(plan, dict) and set(plan) == {
        "protocol_version", "plan_id", "duration_ms", "action", "keyframes", "root_motion"},
        "invalid_named_plan_fields")
    check(type(plan["protocol_version"]) is int and plan["protocol_version"] == 1
          and plan["plan_id"] == rid and type(plan["duration_ms"]) is int
          and 100 <= plan["duration_ms"] <= 10000 and plan["action"] == "wave"
          and plan["keyframes"] == [] and plan["root_motion"] == {"kind": "stay", "target": None},
          "invalid_named_wave_candidate")
    return {"request_id": rid, "provider": provider, "fallback_from": data["fallback_from"],
            "fallback_reason": data["fallback_reason"], "context_snapshot_id": data["context_snapshot_id"],
            "world_revision": data["world_revision"], "rig_version": data["rig_version"],
            "plan": plan, "matches_requested_duration": plan["duration_ms"] == 1200,
            "execution_status": "planned_only", "executed": False}


def run(args, report, client=None):
    case = args.case
    fallback = case in ("fallback", "cancel-fallback")
    remote = fallback or case == "deepseek-direct"
    fault_case = fallback or case == "no-fallback"
    report["input"] = {"fixture": "named_wave_stay_v1", "sha256": sha(INSTRUCTION.encode()),
                       "allow_remote_fallback": fallback, "remote_authorized": args.remote_authorized}
    report["observed"].update(local_fault_origin=args.local_fault, local_fault_origin_source="operator",
                              provider_attempt_counts=None, plan_delivered=None)
    report["unobserved"] += ["upstream_request_counts", "internal_attempt_snapshot_equality",
                             "cancel_phase_and_engine_exit", "per_attempt_model_time"]
    require_env(not remote or args.remote_authorized, "explicit_remote_authorization_required")
    require_env(not fault_case or args.local_fault is not None, "fault_origin_required")
    check(fault_case or args.local_fault is None, "fault_origin_only_applies_to_fault_case")
    check(0 <= args.cancel_delay_ms <= 5000, "cancel_delay_out_of_range")
    if client is None:
        client = workstation(args, report)
    selected = "deepseek_flash" if case == "deepseek-direct" else "qwen_omni"
    provider = "deepseek_flash" if remote else "qwen_omni"
    world = current_context(client, args.learner_id, selected, report)
    attempted = []
    report["observed"]["plan_request_ids"] = attempted

    def submit(rid, sent=None):
        attempted.append(rid)
        body = {"request_id": rid, "learner_id": args.learner_id, "instruction": INSTRUCTION,
                "allow_remote_fallback": fallback}
        return client.request("motion_plan", PLAN, method="POST", payload=body, timeout=96, sent=sent)

    def cancel(rid, label):
        value = client.request(label, CANCEL, method="POST", payload={"request_id": rid}).ok()
        check(value.get("request_id") == rid and type(value.get("cancelled")) is bool,
              "invalid_motion_cancel_receipt")
        return value["cancelled"]

    def plan_id():
        return "c3-" + uuid.uuid4().hex

    try:
        if case.startswith("cancel-"):
            rid = plan_id()
            matched, old = cancellation_pair(lambda sent: submit(rid, sent),
                                            lambda: cancel(rid, "motion_cancel"),
                                            delay_ms=args.cancel_delay_ms)
            discarded = old.status == 400 and old.json().get("detail") == "foreground_cancelled"
            report["observed"]["cancellation"] = {
                "request_id": rid, "registration_matched": matched, "old_result_discarded": discarded,
                "old_plan_returned": old.status == 200, "phase": "unobserved"}
            check(matched and discarded, "motion_cancel_did_not_fence_old_request")
        rid = plan_id()
        reply = submit(rid)
        if case == "no-fallback":
            check(reply.status == 400, "expected_local_failure_without_fallback")
            reason = reply.json().get("detail")
            check(isinstance(reason, str) and reason in FAILURES, "unrecognized_local_failure")
            report["observed"].update(local_failure_reason=reason, plan_delivered=False)
        else:
            result = named_wave(reply, rid, world, provider, fallback)
            report["observed"].update(result=result, plan_delivered=True)
            report["model_evidence"]["provider"] = result["provider"]
            check(result["matches_requested_duration"], "named_wave_requested_duration_mismatch")
    finally:
        # A terminal registration is absent; this also requests cleanup if the
        # HTTP outcome was unknown. It controls only this run's random IDs.
        cleanup = []
        report["cleanup"]["motion_registrations"] = cleanup
        for rid in attempted:
            try:
                matched = cancel(rid, "motion_cleanup_cancel")
                cleanup.append({"request_id": rid, "cancel_matched": matched})
            except ProbeError as error:
                cleanup.append({"request_id": rid, "error": str(error)})
    check(all(row.get("cancel_matched") is False for row in cleanup),
          "motion_registration_still_active_or_unconfirmed")
