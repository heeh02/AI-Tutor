"""Authenticated source withdrawal between a prepared Scene wave and the actual C1 grant."""
from contextlib import closing
import hashlib
import json
from pathlib import Path
import sqlite3
import time

HERE = Path(__file__).resolve().parent
SCENE = "/api/companion/scene/"
C1 = "/api/companion/motion/"
WORLD = "/api/companion/world"


def check(condition, reason):
    if not condition:
        raise AssertionError(reason)


def run(app, root, activity_id, source, report):
    fixture = json.loads((HERE.parent / "A_SIM_FIXTURES/s1_scenes_v1.json").read_bytes())
    intent = json.loads((HERE / "activity_wire.json").read_bytes())

    def world():
        return app.read(app.request("GET", WORLD), WORLD)

    owner_id = world()["identity"]
    # A generated turn can remain final_pending until the real consumer reads the
    # segments. Withdrawing that unfinished delivery also advances generation.
    stream_path = "/api/sessions/" + owner_id["session_id"] + "/streams/" + source["opportunity_id"]
    stream = app.read(app.request("GET", stream_path), stream_path)
    check(stream["final_validated"] and len(stream["segments"]) == 1, "teaching_delivery_not_ready")
    segment = stream["segments"][0]
    check(segment["sequence"] == 0 and bool(segment["text"]), "teaching_segment_missing")
    ack = app.post(stream_path + "/display", {"generation":owner_id["generation"], "sequence":0})
    check(ack["shown_through"] == 0 and ack["phase"] == "completed", "teaching_delivery_pending")
    register_c1 = {"contract_version":"companion_motion_c1_v1", "expected_identity":owner_id}
    renderer = app.post("/api/companion/renderer/register", {
        **register_c1, "renderer_instance_id":"a13-between-grants",
        "rig":{"rig_id":"xiaoyu_lite", "rig_version":"wave_stay_v1", "named_actions":["wave"]},
    })["renderer"]
    c1 = {**register_c1, "renderer":renderer}
    owner = {"protocol_version":"companion_scene_task_v1", "expected_identity":owner_id,
             "scope":{"activity_id":activity_id}, "backend":fixture["task"]["backend"], "renderer":renderer}
    app.post(SCENE + "bind", owner)
    pose = fixture["scenes"]["facing"]
    pose["schema_version"] = "companion_scene_snapshot_room_v1"
    pose["robot"]["x"] = 0.80  # within the A-compiled approach distance and clear of the target
    def observe():
        pose["observation_seq"] += 1
        app.post(SCENE + "observe", {**owner, "snapshot":pose})
    observe()
    envelope = {**owner, "activity_intent":{"schema_version":intent["intent_version"], "source":source["source"],
                "opportunity_id":source["opportunity_id"], "expected_target":intent["expected_target"], "proposal":intent["proposal"]}}
    created = app.post(SCENE + "create", envelope)
    task_id = "activity-" + hashlib.sha256(source["opportunity_id"].encode()).hexdigest()
    check(created["task_id"] == task_id and created["source_event"] == source["source_event"], "wrong_activity_source")
    key = {**owner, "task_id":task_id}
    # Hold only this disposable synthetic Store. Its busy timeout is shorter than the
    # queued task budget. A failed lookup has no grounds to stop a genuine opportunity.
    report["stage"] = "transient_source_store_busy"
    with closing(sqlite3.connect(root / "runtime/data/simulator.sqlite3")) as blocker:
        blocker.execute("BEGIN IMMEDIATE")
        unavailable = app.post(SCENE + "status", key, expected=400)
        check(unavailable.get("detail") == "scene_intent_source_lookup_failed", "wrong_transient_source_error")
        blocker.rollback()
    read = app.post(SCENE + "status", key)
    check(read["status"] == "queued" and read["steps_issued"] == 0 and read["completed_prefix"] == [],
          "transient_store_failure_cancelled_activity")
    observe()
    wave = app.post(SCENE + "claim", key)["step"]
    check(wave["kind"] == "wave" and wave["requires_c1_claim"] is True, "wave_not_prepared")
    old_request = {**c1, "request_id":wave["step_id"]}
    check(app.post(C1 + "execution/status", old_request)["status"] == "candidate_ready", "wave_granted_during_preparation")
    report["stage"] = "withdraw_completed_input"
    withdrawal = {"identity":{**owner_id, "activity_id":activity_id},
                  "mode":"withdraw_source", "target_id":source["source_event"]["event_id"]}
    preview = app.post("/api/learning/forget/preview", withdrawal)
    check(preview["target_event_version"] == source["source_event"]["event_version"], "wrong_source_version")
    result = app.post("/api/learning/forget/commit", {**withdrawal, "learner_epoch":preview["learner_epoch"],
                                                      "preview_digest":preview["preview_digest"]})
    check(result["committed"] is True and world()["identity"] == owner_id, "withdrawal_changed_identity")
    app.post("/api/companion/renderer/observe", {**c1, "observation_seq":1, "position":[0.80, 0, pose["robot"]["z"]], "yaw_deg":90})
    report["stage"] = "claim_prepared_wave_after_withdrawal"
    rejected = app.post(C1 + "claim", old_request, expected=400)
    check(rejected.get("detail") == "scene_intent_source_unavailable", "withdrawn_source_granted_wave")
    check(world()["execution_runtime"]["diagnostics"]["outcomes"]["issued"] == 0, "old_c1_grant_exists")
    stopped = app.post(SCENE + "cancel", key)
    check(stopped["status"] == "cancelled" and stopped["steps_issued"] == 1 and stopped["completed_prefix"] == []
          and stopped["unconfirmed_step"]["step_id"] == wave["step_id"], "withdrawn_wave_confirmed")
    check((root / "received").read_bytes() == b"POST\n", "model_called_during_withdrawn_activity")
    # This second operation starts only after the cancelled Scene's original hold.
    # Request an independent, ordinary C1 model candidate through the production
    # planner; it has no scene task or withdrawn activity reference.
    time.sleep(wave["lease_remaining_ms"] / 1000)
    report["stage"] = "plan_separate_standalone_c1"
    independent = {**c1, "request_id":"a13-unrelated-standalone"}
    planned = app.post(C1 + "plan", {**independent, "learner_id":owner_id["learner_id"],
                                     "instruction":"请原地挥手。", "allow_remote_fallback":False})
    check(planned["execution"]["status"] == "candidate_ready", "standalone_candidate_not_ready")
    check((root / "received").read_bytes() == b"POST\nPLAN\n", "independent_motion_plan_dispatch_count")
    app.post("/api/companion/renderer/observe", {**c1, "observation_seq":2, "position":[0.80, 0, pose["robot"]["z"]], "yaw_deg":90})
    other = app.post(C1 + "claim", independent)
    check(other["request_id"] == independent["request_id"] and other["status"] == "authorized" and other["execution_id"],
          "independent_c1_not_authorized")
    check(world()["execution_runtime"]["diagnostics"]["outcomes"]["issued"] == 1, "additional_c1_grant")
    report.update(transient_query="scene_intent_source_lookup_failed", status_after_transient=read["status"],
                  revoked_while_identity_unchanged=True, source_claim_error=rejected["detail"],
                  old_c1_grants=0, confirmed_prefix_length=0, independent_planning_transport_calls=1,
                  unrelated_standalone_c1_grants=1)
