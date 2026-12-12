//! Product-level checks shared by the page and its recovery affordances.
use serde_json::Value;

/// An immediate legacy acknowledgement proves only this exact submission.
/// A later matching line of text or the latest request is not a receipt.
pub fn turn_acknowledged(value: &Value, session: &str, nonce: &str, generation: u64) -> bool {
    value["session_id"] == session
        && value["client_submission_id"] == nonce
        && value["request_id"].as_str().is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 96
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
        })
        && value["generation"]
            .as_u64()
            .is_some_and(|next| matches!(next.checked_sub(generation), Some(1 | 2)))
}

/// The frozen legacy route has two synchronous local commands. Receiving this
/// exact reply proves that command's response, never a saved turn or teaching.
pub fn legacy_local_action(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == 2 && map.contains_key("request_id"))
        && value["request_id"].is_null()
        && matches!(value["local_action"].as_str(), Some(
            "已删除该档案的记忆与活动记录"
            | "请在学习记忆中选择具体条目并忘记，或发送“忘记全部记忆”。本次请求未发送远程模型。"
        ))
}

/// Questions can change without advancing the teaching generation. Polling the
/// question reader at a bounded cadence also observes changes from another tab.
pub fn learning_refresh_due(previous: u64, now: u64, owner_changed: bool) -> bool {
    owner_changed || previous == 0 || now.saturating_sub(previous) >= 10_000
}

/// Page eligibility only. The existing B session still owns every write and
/// execution. A successful cancel can revoke permission while Core retains the
/// original lease, including in a previous mount that is private to its owner.
#[derive(Default)]
pub struct MotionReadiness {
    pending: usize,
    refresh_after: Option<u64>,
    live_world: bool,
    leases: Vec<MotionLease>,
    overflow_until: u64,
}

pub struct MotionMutation {
    path: &'static str,
    body: Value,
}

struct MotionLease {
    contract_version: String,
    identity: Value,
    renderer: Value,
    request_id: String,
    execution_id: Option<String>,
    until: u64,
    released: bool,
}

impl MotionLease {
    fn same_request(&self, other: &Self) -> bool {
        self.contract_version == other.contract_version
            && self.identity == other.identity
            && self.renderer == other.renderer
            && self.request_id == other.request_id
    }

    fn from_record(record: &Value, now: u64) -> Option<Self> {
        use crate::{motion_adapter, motion_intent::MotionIdentity};
        let identity = &record["identity"];
        let parsed = MotionIdentity::from_fields(
            identity["namespace"].as_str()?,
            identity["learner_id"].as_str()?,
            identity["learner_epoch"].as_u64()?,
            identity["session_id"].as_str()?,
            identity["generation"].as_u64()?,
        )?;
        let request_id = record["request_id"].as_str()?;
        let execution_id = record["execution_id"].as_str()?;
        let remaining = record["lease_remaining_ms"].as_u64()?;
        let version = record["contract_version"].as_str()?;
        let renderer = &record["renderer"];
        // This is read-only occupancy compatibility, not v2 negotiation or an
        // execution bridge. An existing external v2 client's longer lease must
        // also prevent this v1 page from submitting a premature new action.
        let (maximum_lease, maximum_id, valid_renderer) = match version {
            motion_adapter::C1_VERSION => {
                (5_000, 118, motion_adapter::valid_wire_renderer(renderer))
            }
            "companion_motion_c1_v2" => (
                12_000,
                120,
                renderer.as_object().is_some_and(|map| map.len() == 3)
                    && renderer["renderer_instance_id"]
                        .as_str()
                        .is_some_and(|id| motion_adapter::valid_identifier(id, 96, true))
                    && renderer["execution_epoch"]
                        .as_u64()
                        .is_some_and(|epoch| (1..=(1_u64 << 53) - 1).contains(&epoch))
                    && matches!(
                        renderer["rig_version"].as_str(),
                        Some("wave_stay_v1" | "named_actions_v1" | "upper_limb_v1")
                    ),
            ),
            _ => return None,
        };
        if parsed.value() != *identity
            || !valid_renderer
            || !motion_adapter::valid_identifier(request_id, 96, true)
            || !motion_adapter::valid_identifier(execution_id, maximum_id, true)
            || record["virtual_only"] != true
            || record["actuator_execution"] != false
            || remaining > maximum_lease
        {
            return None;
        }
        let released = match (record["status"].as_str()?, record["source"].as_str()?) {
            ("completed" | "interrupted", "browser_renderer_report") => true,
            ("expired_unconfirmed", "server_lease_expiry") if remaining == 0 => true,
            ("authorized", "server_authorization")
            | ("started", "browser_renderer_report")
            | ("revoked_unconfirmed", "server_revocation") => false,
            _ => return None,
        };
        Some(Self {
            contract_version: version.into(),
            identity: identity.clone(),
            renderer: record["renderer"].clone(),
            request_id: request_id.into(),
            execution_id: Some(execution_id.into()),
            // Both clocks round down to milliseconds. Receive time plus this
            // margin is an upper bound; never subtract unmeasured network time.
            until: now.saturating_add(remaining).saturating_add(2),
            released,
        })
    }
}

impl MotionReadiness {
    pub fn begin(&mut self, path: &'static str, body: &Value, seq: u64) -> Option<MotionMutation> {
        if !matches!(
            path,
            "/api/companion/renderer/register"
                | "/api/companion/motion/claim"
                | "/api/companion/motion/receipt"
                | "/api/companion/motion/execution/cancel"
        ) {
            return None;
        }
        self.pending += 1;
        self.refresh_after = Some(seq.saturating_add(1));
        Some(MotionMutation {
            path,
            body: body.clone(),
        })
    }

    pub fn settle(
        &mut self,
        mutation: MotionMutation,
        dispatched: bool,
        reply: Option<&Value>,
        seq: u64,
        now: u64,
    ) {
        self.pending = self.pending.saturating_sub(1);
        // A GET launched before this callback may predate the write, even if
        // its response arrives afterwards. Failed or retired jobs do not prove
        // that another in-flight execution has ended.
        self.refresh_after = Some(seq.saturating_add(1));
        let body = &mutation.body;
        let record = reply
            .filter(|reply| {
                reply["contract_version"] == body["contract_version"]
                    && reply["identity"] == body["expected_identity"]
                    && reply["renderer"] == body["renderer"]
                    && if mutation.path == "/api/companion/motion/receipt" {
                        reply["execution_id"] == body["execution_id"]
                    } else {
                        reply["request_id"] == body["request_id"]
                    }
            })
            .and_then(|reply| MotionLease::from_record(reply, now));
        if let Some(record) = record {
            self.remember(record);
        } else if dispatched && mutation.path == "/api/companion/motion/claim" {
            // Transport failure is not the Core processing time. A queued
            // claim can still consume the frozen v1 ten-second candidate
            // window, then its five-second lease. Keep that conservative bound
            // across profile changes until this exact request is observed.
            self.remember(MotionLease {
                contract_version: body["contract_version"].as_str().unwrap_or("").into(),
                identity: body["expected_identity"].clone(),
                renderer: body["renderer"].clone(),
                request_id: body["request_id"].as_str().unwrap_or("").into(),
                execution_id: None,
                until: now.saturating_add(15_002),
                released: false,
            });
        }
    }

    fn remember(&mut self, record: MotionLease) {
        if let Some(known) = self.leases.iter_mut().find(|known| {
            known.same_request(&record)
                && (known.execution_id == record.execution_id
                    || known.execution_id.is_none()
                    || record.execution_id.is_none())
        }) {
            // A delayed started/authorized acknowledgement cannot resurrect a
            // confirmed terminal. A terminal for a different renderer cannot
            // release the current grant, even when request IDs happen to match.
            known.released |= record.released;
            known.until = known.until.min(record.until);
            if record.execution_id.is_some() {
                known.execution_id = record.execution_id;
            }
            return;
        }
        // Retain a bounded set of terminal tombstones for late HTTP callbacks.
        // If all slots are needed, keep any evicted lease's conservative bound.
        if self.leases.len() == 16 {
            let index = self
                .leases
                .iter()
                .position(|lease| lease.released)
                .unwrap_or(0);
            let evicted = self.leases.remove(index);
            if !evicted.released {
                self.overflow_until = self.overflow_until.max(evicted.until);
            }
        }
        self.leases.push(record);
    }

    pub fn observe_state(&mut self, seq: u64, world: &Value, identity: Option<&Value>, now: u64) {
        if identity.is_none_or(|identity| world["identity"] != *identity) {
            return;
        }
        let fresh = self.pending == 0 && self.refresh_after.is_none_or(|required| seq >= required);
        let mut live = false;
        for slot in ["active_plan", "previous_mount_action"] {
            let record = &world["virtual"][slot];
            // The previous mount deliberately retains its own renderer, not
            // the new binding. Only the Core owner must match this state read.
            if record["identity"] != world["identity"] {
                continue;
            }
            if let Some(lease) = MotionLease::from_record(record, now) {
                live |= matches!(record["status"].as_str(), Some("authorized" | "started"));
                // Even an older in-flight read can reveal a real old-owner
                // lease. Preserve its bound before a profile change hides it;
                // that read still cannot open the readiness barrier.
                if fresh || !lease.released {
                    self.remember(lease);
                }
            }
        }
        if fresh {
            self.refresh_after = None;
            self.live_world = live;
        }
    }

    pub fn needs_refresh(&self) -> bool {
        self.pending == 0 && self.refresh_after.is_some()
    }

    pub fn lease_wait(&self, now: u64) -> bool {
        self.live_world
            || self.overflow_until > now
            || self
                .leases
                .iter()
                .any(|lease| !lease.released && lease.until > now)
    }

    pub fn ready(&self, now: u64) -> bool {
        self.pending == 0 && self.refresh_after.is_none() && !self.lease_wait(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn immediate_turn_ack_requires_this_nonce_and_a_new_generation() {
        let ack = json!({"session_id":"s","client_submission_id":"nonce-a","request_id":"r","generation":8});
        assert!(turn_acknowledged(&ack, "s", "nonce-a", 7));
        for (field, value) in [
            ("session_id", json!("other")),
            ("client_submission_id", json!("nonce-b")),
            ("request_id", Value::Null),
            ("request_id", json!("  ")),
            ("generation", json!(7)),
            ("generation", json!(8.5)),
            ("generation", json!(700000)),
        ] {
            let mut stale = ack.clone();
            stale[field] = value;
            assert!(!turn_acknowledged(&stale, "s", "nonce-a", 7));
        }
        assert!(!turn_acknowledged(
            &json!({"text":"same words"}),
            "s",
            "nonce-a",
            7
        ));
    }

    #[test]
    fn local_command_response_is_not_a_teaching_acknowledgement() {
        let response = json!({"request_id":null,"local_action":"已删除该档案的记忆与活动记录"});
        assert!(legacy_local_action(&response));
        assert!(!turn_acknowledged(&response, "s", "n", 1));
        assert!(!legacy_local_action(
            &json!({"request_id":null,"local_action":"success"})
        ));
        assert!(!legacy_local_action(
            &json!({"local_action":"已删除该档案的记忆与活动记录"})
        ));
    }

    #[test]
    fn same_generation_external_changes_have_a_bounded_read_refresh() {
        assert!(!learning_refresh_due(1_000, 10_999, false));
        assert!(learning_refresh_due(1_000, 11_000, false));
        assert!(learning_refresh_due(1_000, 1_001, true));
        assert!(!learning_refresh_due(10_000, 9_000, false));
    }

    fn motion_record(request: &str, execution: &str, status: &str, remaining: u64) -> Value {
        let source = match status {
            "authorized" => "server_authorization",
            "revoked_unconfirmed" => "server_revocation",
            "expired_unconfirmed" => "server_lease_expiry",
            _ => "browser_renderer_report",
        };
        json!({
            "contract_version": crate::motion_adapter::C1_VERSION,
            "identity":{"namespace":"real","learner_id":"learner","learner_epoch":1,"session_id":"session","generation":1},
            "renderer":{"renderer_instance_id":"mount-a","execution_epoch":1,"rig_version":"wave_stay_v1"},
            "request_id":request,"execution_id":execution,"status":status,"source":source,
            "lease_remaining_ms":remaining,"virtual_only":true,"actuator_execution":false
        })
    }

    fn motion_world(active: Value, previous: Value) -> Value {
        json!({"identity":motion_record("r","e","started",1)["identity"],
            "virtual":{"active_plan":active,"previous_mount_action":previous}})
    }

    fn read_motion(gate: &mut MotionReadiness, seq: u64, world: &Value, now: u64) {
        gate.observe_state(seq, world, Some(&world["identity"]), now);
    }

    fn motion_body(record: &Value, receipt: bool) -> Value {
        let mut body = json!({"contract_version":record["contract_version"],
            "expected_identity":record["identity"],"renderer":record["renderer"]});
        if receipt {
            body["execution_id"] = record["execution_id"].clone();
        } else {
            body["request_id"] = record["request_id"].clone();
        }
        body
    }

    #[test]
    fn prior_mount_lease_blocks_until_its_actual_window_closes() {
        let mut gate = MotionReadiness::default();
        let mut previous = motion_record("old", "old-exec", "revoked_unconfirmed", 1838);
        previous["last_receipt"] = json!({"status":"started"});
        read_motion(
            &mut gate,
            1,
            &motion_world(Value::Null, previous.clone()),
            23_937,
        );
        assert!(!gate.ready(24_427)); // Exact failure window from the real browser trace.
        assert!(gate.lease_wait(24_427));
        previous["lease_remaining_ms"] = json!(0);
        read_motion(&mut gate, 2, &motion_world(Value::Null, previous), 25_772);
        assert!(!gate.ready(25_772)); // Floor-to-milliseconds is not expiry proof.
        assert!(gate.ready(25_777));
    }

    #[test]
    fn fresh_read_must_start_after_all_pending_writes_settle() {
        let mut gate = MotionReadiness::default();
        let record = motion_record("r", "e", "interrupted", 4000);
        let body = motion_body(&record, false);
        let claim = gate.begin("/api/companion/motion/claim", &body, 4).unwrap();
        let cancel = gate
            .begin("/api/companion/motion/execution/cancel", &body, 4)
            .unwrap();
        let empty = motion_world(Value::Null, Value::Null);
        read_motion(&mut gate, 5, &empty, 10);
        assert!(!gate.ready(10));
        gate.settle(cancel, true, Some(&record), 5, 11);
        assert!(!gate.needs_refresh());
        gate.settle(claim, false, None, 5, 12);
        assert!(gate.needs_refresh());
        read_motion(&mut gate, 5, &empty, 13); // A delayed old response is insufficient.
        assert!(!gate.ready(13));
        read_motion(&mut gate, 6, &empty, 14);
        assert!(gate.ready(14));
    }

    #[test]
    fn a_positive_lease_on_confirmed_terminal_does_not_delay_new_action() {
        for status in ["completed", "interrupted"] {
            let mut gate = MotionReadiness::default();
            let record = motion_record("r", "e", status, 4800);
            // Real receipt requests have an execution ID but no request ID.
            let mutation = gate
                .begin(
                    "/api/companion/motion/receipt",
                    &motion_body(&record, true),
                    1,
                )
                .unwrap();
            gate.settle(mutation, true, Some(&record), 1, 20);
            read_motion(&mut gate, 2, &motion_world(record, Value::Null), 21);
            assert!(gate.ready(21), "{status}");
        }
    }

    #[test]
    fn old_terminal_cannot_release_another_renderer_or_resurrect_itself() {
        let mut gate = MotionReadiness::default();
        let old = motion_record("same-request", "old-exec", "completed", 4500);
        let mut new = motion_record("same-request", "new-exec", "revoked_unconfirmed", 3000);
        new["renderer"]["execution_epoch"] = json!(2);
        read_motion(&mut gate, 1, &motion_world(new.clone(), old.clone()), 100);
        assert!(!gate.ready(100));
        let mutation = gate
            .begin("/api/companion/motion/receipt", &motion_body(&old, true), 1)
            .unwrap();
        gate.settle(mutation, true, Some(&old), 1, 110);
        read_motion(&mut gate, 2, &motion_world(new, old.clone()), 111);
        assert!(!gate.ready(111));
        // A delayed old claim response still cannot undo its exact terminal.
        let mut late = old;
        late["status"] = json!("authorized");
        late["source"] = json!("server_authorization");
        let mutation = gate
            .begin("/api/companion/motion/claim", &motion_body(&late, false), 2)
            .unwrap();
        gate.settle(mutation, true, Some(&late), 2, 120);
        read_motion(&mut gate, 3, &motion_world(Value::Null, Value::Null), 121);
        assert!(!gate.ready(121));
        assert!(gate.ready(3103));
    }

    #[test]
    fn zero_millisecond_live_status_requires_a_later_core_observation() {
        let mut gate = MotionReadiness::default();
        let mut record = motion_record("r", "e", "started", 0);
        read_motion(
            &mut gate,
            1,
            &motion_world(record.clone(), Value::Null),
            100,
        );
        assert!(!gate.ready(102));
        record["status"] = json!("expired_unconfirmed");
        record["source"] = json!("server_lease_expiry");
        read_motion(&mut gate, 2, &motion_world(record, Value::Null), 103);
        assert!(gate.ready(103));
    }

    #[test]
    fn hidden_old_owner_lease_survives_identity_change_and_lost_claim_reply() {
        let mut gate = MotionReadiness::default();
        let record = motion_record("r", "e", "authorized", 5000);
        let mutation = gate
            .begin(
                "/api/companion/motion/claim",
                &motion_body(&record, false),
                1,
            )
            .unwrap();
        gate.settle(mutation, true, None, 1, 100);
        let mut other = motion_world(Value::Null, Value::Null);
        other["identity"]["learner_id"] = json!("other");
        read_motion(&mut gate, 2, &other, 101);
        assert!(!gate.ready(102));
        assert!(!gate.ready(6102)); // A delayed claim may have acquired a later lease.
        assert!(gate.ready(15102));
        // A never-dispatched request creates no synthetic lease.
        let mutation = gate
            .begin(
                "/api/companion/motion/claim",
                &motion_body(&record, false),
                2,
            )
            .unwrap();
        gate.settle(mutation, false, None, 2, 16000);
        read_motion(&mut gate, 3, &other, 16001);
        assert!(gate.ready(16001));
    }

    #[test]
    fn synthetic_mount_retirement_and_mismatched_receipts_are_not_stop_proof() {
        let mut gate = MotionReadiness::default();
        let held = motion_record("r", "e", "revoked_unconfirmed", 2000);
        read_motion(&mut gate, 1, &motion_world(Value::Null, held.clone()), 100);
        let body = motion_body(&held, false);
        let mut retired = held.clone();
        retired["status"] = json!("retired");
        retired["renderer_retired"] = json!(true);
        retired["executed"] = json!(false);
        retired["execution_id"] = Value::Null;
        let mutation = gate
            .begin("/api/companion/motion/execution/cancel", &body, 1)
            .unwrap();
        gate.settle(mutation, true, Some(&retired), 1, 110);
        let mut wrong = motion_record("r", "e", "interrupted", 1500);
        wrong["identity"]["learner_epoch"] = json!(2);
        let mutation = gate
            .begin(
                "/api/companion/motion/receipt",
                &motion_body(&held, true),
                1,
            )
            .unwrap();
        gate.settle(mutation, true, Some(&wrong), 1, 120);
        let empty = motion_world(Value::Null, Value::Null);
        read_motion(&mut gate, 2, &empty, 121);
        assert!(!gate.ready(121));
        assert!(gate.ready(2102));
    }

    #[test]
    fn delayed_same_owner_reads_cannot_clear_a_latched_new_owner() {
        let mut gate = MotionReadiness::default();
        let record = motion_record("r", "e", "interrupted", 3000);
        let mutation = gate
            .begin("/api/companion/renderer/register", &json!({}), 5)
            .unwrap();
        gate.settle(mutation, true, Some(&json!({})), 6, 100);
        let old = motion_world(record.clone(), Value::Null);
        let mut identity = old["identity"].clone();
        identity["generation"] = json!(2);
        gate.observe_state(7, &old, Some(&identity), 101);
        assert!(!gate.ready(101));
        let current = json!({"identity":identity,"virtual":{"active_plan":null,"previous_mount_action":null}});
        read_motion(&mut gate, 8, &current, 102);
        assert!(gate.ready(102));
        assert!(gate
            .begin("/api/companion/world", &Value::Null, 8)
            .is_none());
        assert!(gate
            .begin("/api/companion/motion/plan", &json!({}), 8)
            .is_none());
    }

    #[test]
    fn foreign_valid_long_request_ids_still_reserve_the_core_lease() {
        let mut gate = MotionReadiness::default();
        let request = "r".repeat(96);
        let execution = format!("wave-9007199254740991-{request}");
        let mut record = motion_record(&request, &execution, "revoked_unconfirmed", 1800);
        record["renderer"]["execution_epoch"] = json!(9007199254740991_u64);
        read_motion(&mut gate, 1, &motion_world(Value::Null, record), 100);
        assert!(!gate.ready(100));
        assert!(gate.ready(1902));
    }

    #[test]
    fn observed_old_owner_deadline_is_not_erased_by_empty_new_owner_world() {
        let mut gate = MotionReadiness::default();
        let record = motion_record("r", "e", "revoked_unconfirmed", 4000);
        read_motion(&mut gate, 1, &motion_world(Value::Null, record), 100);
        let mut other = motion_world(Value::Null, Value::Null);
        other["identity"]["learner_id"] = json!("other");
        read_motion(&mut gate, 2, &other, 101);
        assert!(!gate.ready(102));
        assert!(gate.ready(4102));
    }

    #[test]
    fn in_flight_read_retains_old_owner_lease_without_opening_read_barrier() {
        let mut gate = MotionReadiness::default();
        let mutation = gate
            .begin("/api/companion/renderer/register", &json!({}), 4)
            .unwrap();
        let record = motion_record("another-tab", "e", "revoked_unconfirmed", 4000);
        read_motion(&mut gate, 4, &motion_world(Value::Null, record), 100);
        assert!(!gate.ready(100));
        let mut other = motion_world(Value::Null, Value::Null);
        other["identity"]["learner_id"] = json!("other");
        gate.settle(mutation, true, Some(&json!({})), 4, 101);
        read_motion(&mut gate, 5, &other, 102);
        assert!(!gate.ready(102));
        assert!(gate.ready(4102));
    }

    #[test]
    fn read_only_foreign_v2_lease_does_not_enable_v2_or_expire_at_v1_limit() {
        let mut gate = MotionReadiness::default();
        let request = "r".repeat(96);
        let mut record = motion_record(
            &request,
            &format!("motion-9007199254740991-{request}"),
            "revoked_unconfirmed",
            12_000,
        );
        record["contract_version"] = json!("companion_motion_c1_v2");
        record["renderer"]["rig_version"] = json!("upper_limb_v1");
        record["renderer"]["execution_epoch"] = json!(9007199254740991_u64);
        read_motion(&mut gate, 1, &motion_world(Value::Null, record), 100);
        assert!(!gate.ready(5102));
        assert!(!gate.ready(12_101));
        assert!(gate.ready(12_102));
    }
}
