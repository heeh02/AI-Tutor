"""Synthetic peers exercise the production native endpoints. Only response delivery is interrupted."""
from concurrent.futures import ThreadPoolExecutor
import http.client
import json
from pathlib import Path
import socket
import time

FIXTURE = Path(__file__).resolve().parents[1] / "A_SIM_FIXTURES/s1_scenes_v1.json"
SCENE = "/api/companion/scene/"
MOTION = "/api/companion/motion/"


def check(condition, reason):
    if not condition:
        raise AssertionError(reason)


def run(app, identity, report):
    fixture = json.loads(FIXTURE.read_bytes())
    ident = {k:v for k, v in identity.items() if k != "activity_id"}
    base = {"contract_version":"companion_motion_c1_v1", "expected_identity":ident}
    rig = {"rig_id":"xiaoyu_lite", "rig_version":"wave_stay_v1", "named_actions":["wave"]}
    def bind(name, old=None):
        wire = {**base, "renderer_instance_id":name, "rig":rig}
        if old:
            wire["replaces_renderer"] = old["renderer"]
        registered = app.post("/api/companion/renderer/register", wire)
        owner = {"protocol_version":"companion_scene_task_v1", "expected_identity":ident,
                 "scope":{"activity_id":identity["activity_id"]}, "backend":fixture["task"]["backend"],
                 "renderer":registered["renderer"]}
        app.post(SCENE + "bind", {**owner, **({"replace_retired_renderer":True} if old else {})})
        return owner
    owner = bind("a13-loss-first")
    key = {**owner, "task_id":"one-wave"}
    create = {**key, "goal":fixture["task"]["goal"]}
    c1 = {**base, "renderer":owner["renderer"]}
    stages = report["fault_stages"] = []
    origin = time.monotonic_ns()

    def reject(path, body, reason):
        result = app.post(path, body, expected=400)
        check(result.get("detail") == reason, "unexpected_rejection")
        return result
    def lose(path, body, mode):
        if mode == "before":
            # Connect and close without transmitting any request bytes.
            with socket.create_connection(("127.0.0.1", app.port), timeout=3):
                pass
        else:
            # Close after the real handler committed and sent its headers. The caller
            # never parses or uses the authorization or receipt carried by the lost body.
            conn = http.client.HTTPConnection("127.0.0.1", app.port, timeout=5)
            try:
                conn.request("POST", path, body=json.dumps(body), headers={
                    "Content-Type":"application/json", "Cookie":"ai_tutor_local=" + app.token, "Connection":"close"})
                reply = conn.getresponse()
                check(reply.status == 200, "handler_did_not_accept_fault")
                reply.close()
            finally:
                conn.close()
        stages.append({"operation":path.removeprefix("/api/companion/"), "delivery":mode,
                       "elapsed_us":(time.monotonic_ns() - origin)//1000})
    def scene_status():
        return app.post(SCENE + "status", key)
    def state(payload):
        return app.post(MOTION + "execution/status", payload)
    snapshot = fixture["scenes"]["facing"]
    app.post(SCENE + "observe", {**owner, "snapshot": snapshot})
    lose(SCENE + "create", create, "before")
    reject(SCENE + "status", key, "scene_task_unknown")
    lose(SCENE + "create", create, "after")
    check(scene_status()["steps_issued"] == 0 and app.post(SCENE + "create", create)["status"] == "queued", "create_replay")
    lose(SCENE + "claim", key, "before")
    check(scene_status()["steps_issued"] == 0, "pre_send_claim_created_step")
    lose(SCENE + "claim", key, "after")
    grant = scene_status()
    step = grant["step"]["step_id"]
    check(grant["status"] == "awaiting_result" and grant["steps_issued"] == 1, "missing_scene_grant")
    duplicate = app.post(SCENE + "claim", key)
    check(duplicate["step"]["step_id"] == step and duplicate["steps_issued"] == 1, "duplicate_scene_grant")
    request = {**c1, "request_id":step}
    pose = snapshot["robot"]
    app.post("/api/companion/renderer/observe", {**c1, "observation_seq":1, "position":[pose["x"],0,pose["z"]],"yaw_deg":90})
    lose(MOTION + "claim", request, "before")
    check(state(request)["status"] == "candidate_ready", "c1_early_grant")
    lose(MOTION + "claim", request, "after")
    active = state(request)
    check(active["status"] == "authorized", "c1_missing_grant")
    dup = app.post(MOTION + "claim", request)
    check(dup["replay"] is True and dup["execution_id"] == active["execution_id"], "duplicate_c1_grant")
    receipts = []
    for seq, before, after in [(1, "authorized", "started"), (2, "started", "completed")]:
        msg = {**c1, "execution_id":active["execution_id"], "receipt_seq":seq, "status":after}
        if seq == 1:
            reject(MOTION + "receipt", {**msg,"receipt_seq":2,"status":"completed"}, "motion_completed_before_started")
        lose(MOTION + "receipt", msg, "before")
        check(state(request)["status"] == before, "pre_send_receipt_advanced")
        lose(MOTION + "receipt", msg, "after")
        check(state(request)["status"] == after, "accepted_receipt_lost")
        check(app.post(MOTION + "receipt",msg)["replay"] is True and scene_status()["completed_prefix"] == [], "duplicate_receipt_advanced")
        receipts.append(seq)
    finish = {**key,"step_id":step}
    reject(SCENE + "finish", finish, "scene_step_effect_pending")
    snapshot["observation_seq"] += 1
    app.post(SCENE + "observe", {**owner,"snapshot":snapshot})
    lose(SCENE + "finish", finish, "before")
    check(scene_status()["completed_prefix"] == [], "pre_send_finish_advanced")
    lose(SCENE + "finish", finish, "after")
    final = scene_status()
    prefix = final["completed_prefix"]
    check(final["status"] == "completed" and len(prefix) == 1 and prefix[0]["c1_receipt_seq"] == 2
          and prefix[0]["c1_execution_id"] == active["execution_id"], "finish_lost_verified_prefix")
    check(app.post(SCENE + "finish", finish)["completed_prefix"] == prefix, "duplicate_finish_advanced")
    other = {**owner, "task_id":"stop-before-wave"}
    app.post(SCENE + "create", {**other,"goal":create["goal"]})
    issued = app.post(SCENE + "claim", other)
    second_step = issued["step"]["step_id"]
    lose(SCENE + "cancel", other, "before")
    check(app.post(SCENE + "status", other)["step"]["step_id"] == second_step, "pre_send_stop_cancelled")
    lose(SCENE + "cancel", other, "after")
    for path in ("status", "cancel", "claim"):
        stopped = app.post(SCENE + path, other)
        check(stopped["status"] == "cancelled" and stopped["unconfirmed_step"]["step_id"] == second_step
              and stopped["completed_prefix"] == [] and stopped["steps_issued"] == 1, "stop_rearmed_old_step")
    successor = bind("a13-loss-second", owner)
    archived = {**successor, "task_id":key["task_id"], "previous_owner":owner}
    lose(SCENE + "recover", archived, "before")
    lose(SCENE + "recover", archived, "after")
    for _ in range(2):
        recovered = app.post(SCENE + "recover", archived)
        check(recovered["status"] == "completed" and recovered["completed_prefix"] == prefix, "archive_changed")
    newkey = {**successor,"task_id":"only-new-owner"}
    app.post(SCENE + "create", {**newkey,"goal":create["goal"]})
    reject(SCENE + "cancel", {**owner,"task_id":newkey["task_id"]}, "scene_owner_mismatch")
    with ThreadPoolExecutor(max_workers=4) as pool:
        reads = list(pool.map(lambda _:app.post(SCENE + "status", newkey),range(32)))
    check(all(r["status"] == "queued" and r["steps_issued"] == 0 and r["completed_prefix"] == [] for r in reads), "polls_changed_state")
    for i in range(63):
        app.post(SCENE + "cancel", {**successor,"task_id":f"tombstone-{i}"})
    reject(SCENE + "create", {**successor, "task_id":"no-capacity", "goal":create["goal"]}, "scene_task_history_limit")
    check(app.post(SCENE + "status", {**successor,"task_id":"tombstone-0"})["status"] == "cancelled", "tombstone_evicted")
    world = app.read(app.request("GET", "/api/companion/world"), "/api/companion/world")
    check(world["execution_runtime"]["diagnostics"]["outcomes"]["issued"] == 1, "extra_c1_execution")
    report.update(fault_stages=stages, verified_spatial_or_wave_prefix_length=len(prefix),
                  c1_receipt_order=receipts, c1_grants=1, status_reads=32, task_slots_checked=64)
