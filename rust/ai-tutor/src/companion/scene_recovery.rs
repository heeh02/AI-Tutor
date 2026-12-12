//! Read-only recovery facts for virtual scene tasks. A restart creates a fresh
//! runtime and renderer. No plan, observation, grant or process clock is stored.
use std::path::{Path, PathBuf};

use anyhow::{Result, anyhow, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::scene_contract::{SceneGoal, SceneOwner};
use super::scene_task::MAX_SCENE_STEP_LEASE;
use super::scene_task::{MAX_OWNER_TRANSITIONS, MAX_SCENE_TASKS};
use super::{CompanionIdentity, RendererBinding};

// One bounded current run plus the maximum number of predecessor runs. Exhaustion
// rejects a new key; it never evicts an opportunity that could be dispatched again.
const MAX_RECORDS: usize = (1 + MAX_OWNER_TRANSITIONS) * MAX_SCENE_TASKS;

pub(super) struct SceneRecovery {
    boot: String,
    connection: Option<Connection>,
    path: Option<PathBuf>,
}

impl Default for SceneRecovery {
    fn default() -> Self {
        Self {
            boot: uuid::Uuid::new_v4().to_string(),
            connection: None,
            path: None,
        }
    }
}

pub(super) fn activity_id(id: &str) -> bool {
    id.strip_prefix("activity-").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn digest(value: &[u8]) -> String {
    format!("{:x}", Sha256::digest(value))
}

pub(super) fn manual_digest(goal: &SceneGoal) -> String {
    // SceneGoal equality and the spatial dependency digest treat signed zero equally.
    let mut canonical = goal.clone();
    if canonical.max_distance == 0.0 {
        canonical.max_distance = 0.0;
    }
    if canonical.yaw_tolerance_rad == 0.0 {
        canonical.yaw_tolerance_rad = 0.0;
    }
    digest(
        &serde_json::to_vec(&("companion_scene_task_v1", canonical)).expect("validated scene goal"),
    )
}

fn owner_key(owner: &SceneOwner) -> String {
    digest(&serde_json::to_vec(&owner.as_value()).expect("bounded owner"))
}

fn scope_key(owner: &SceneOwner) -> String {
    digest(
        &serde_json::to_vec(&(owner.identity.as_value(), &owner.activity_id))
            .expect("bounded scope"),
    )
}

fn c1_owner_key(identity: &CompanionIdentity, renderer: &RendererBinding) -> String {
    digest(&serde_json::to_vec(&(identity.as_value(), renderer)).expect("bounded C1 owner"))
}

const INVALID: &str = "scene_recovery_record_invalid";
const MAX_FACT_BYTES: usize = 128 * 1024;
const JS_MAX: u64 = (1 << 53) - 1;

fn fields(value: &Value, required: &[&str], optional: &[&str]) -> bool {
    value.as_object().is_some_and(|object| {
        required.iter().all(|k| object.contains_key(*k))
            && object
                .keys()
                .all(|k| required.contains(&k.as_str()) || optional.contains(&k.as_str()))
    })
}

fn code(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        (1..=192).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    })
}

fn counter(value: &Value, min: u64) -> bool {
    value.as_u64().is_some_and(|v| (min..=JS_MAX).contains(&v))
}

fn kind(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some("approach_entity" | "face_entity" | "wave")
    )
}

fn read_facts(text: &str) -> Result<Value> {
    ensure!(text.len() <= MAX_FACT_BYTES, INVALID);
    serde_json::from_str::<Value>(text)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| anyhow!(INVALID))
}

fn step_fact(step: &Value) -> bool {
    fields(
        step,
        &[
            "step_id",
            "kind",
            "source",
            "observation_seq",
            "tick",
            "layout_revision",
        ],
        &[
            "target_entity_id",
            "target_revision",
            "c1_execution_id",
            "c1_receipt_seq",
        ],
    ) && code(&step["step_id"])
        && kind(&step["kind"])
        && counter(&step["observation_seq"], 1)
        && counter(&step["tick"], 0)
        && counter(&step["layout_revision"], 1)
        && target_binding(step)
        && if step["kind"] == "wave" {
            step["source"] == "c1_renderer_completed"
                && code(&step["c1_execution_id"])
                && counter(&step["c1_receipt_seq"], 1)
        } else {
            step["source"] == "accepted_scene_observation"
                && step.get("c1_execution_id").is_none()
                && step.get("c1_receipt_seq").is_none()
        }
}

fn target_binding(value: &Value) -> bool {
    match (value.get("target_entity_id"), value.get("target_revision")) {
        (None, None) => true,
        (Some(id), Some(revision)) => code(id) && counter(revision, 1),
        _ => false,
    }
}

fn scene_facts(v: &Value) -> bool {
    if !fields(
        v,
        &[
            "status",
            "reason",
            "steps_issued",
            "replans",
            "completed_prefix",
            "verified_effects",
            "verified_interruption",
            "invalidated_steps",
            "last_c1_receipt",
            "unconfirmed_step",
            "stage_counts",
        ],
        &[],
    ) || !matches!(
        v["status"].as_str(),
        Some("completed" | "unknown" | "cancelled" | "blocked")
    ) || !(v["reason"].is_null() || code(&v["reason"]))
        || !v["steps_issued"]
            .as_u64()
            .is_some_and(|n| n <= super::scene_task::MAX_SCENE_STEPS as u64)
        || !v["replans"]
            .as_u64()
            .is_some_and(|n| n <= super::scene_task::MAX_SCENE_REPLANS as u64)
        || !v["completed_prefix"].as_array().is_some_and(|a| {
            a.len() <= v["steps_issued"].as_u64().unwrap_or(0) as usize && a.iter().all(step_fact)
        })
        || !v["invalidated_steps"].as_array().is_some_and(|a| {
            a.len() <= super::scene_task::MAX_SCENE_REPLANS + 1
                && a.iter().all(|s| {
                    fields(
                        s,
                        &["step_id", "kind", "status"],
                        &["stopped_observation_seq"],
                    ) && code(&s["step_id"])
                        && kind(&s["kind"])
                        && matches!(
                            s["status"].as_str(),
                            Some("unknown" | "interrupted" | "not_executed")
                        )
                        && s.get("stopped_observation_seq")
                            .is_none_or(|n| counter(n, 1))
                })
        })
    {
        return false;
    }
    let e = &v["verified_effects"];
    let u = &v["unconfirmed_step"];
    let i = &v["verified_interruption"];
    let r = &v["last_c1_receipt"];
    let c = &v["stage_counts"];
    if v["status"] == "completed"
        && (!v["reason"].is_null() || e["arrived"] != true || e["facing"] != true || !u.is_null())
    {
        return false;
    }
    (e.is_null()
        || (fields(
            e,
            &[
                "arrived",
                "facing",
                "observation_seq",
                "tick",
                "layout_revision",
                "source",
            ],
            &["target_entity_id", "target_revision"],
        ) && target_binding(e)
            && e["arrived"].is_boolean()
            && e["facing"].is_boolean()
            && counter(&e["observation_seq"], 1)
            && counter(&e["tick"], 0)
            && counter(&e["layout_revision"], 1)
            && e["source"] == "accepted_scene_observation"))
        && (u.is_null()
            || (fields(u, &["step_id", "kind", "status", "lease_remaining_ms"], &[])
                && code(&u["step_id"])
                && kind(&u["kind"])
                && u["status"] == "unknown"
                && u["lease_remaining_ms"] == 0))
        && (i.is_null()
            || (fields(
                i,
                &[
                    "step_id",
                    "source",
                    "reason",
                    "c1_execution_id",
                    "c1_receipt_seq",
                ],
                &[],
            ) && code(&i["step_id"])
                && i["source"] == "c1_renderer_interrupted"
                && code(&i["reason"])
                && code(&i["c1_execution_id"])
                && counter(&i["c1_receipt_seq"], 1)))
        && (r.is_null()
            || (fields(
                r,
                &["step_id", "execution_id", "receipt_seq", "status", "source"],
                &[],
            ) && code(&r["step_id"])
                && code(&r["execution_id"])
                && counter(&r["receipt_seq"], 1)
                && matches!(
                    r["status"].as_str(),
                    Some("started" | "completed" | "interrupted")
                )
                && r["source"] == "browser_renderer_report"))
        && fields(
            c,
            &["target_selections", "compile_calls", "step_grants"],
            &[],
        )
        && c["target_selections"].as_u64().is_some_and(|n| n <= 1)
        && counter(&c["compile_calls"], 0)
        && c["step_grants"] == v["steps_issued"]
}

fn c1_facts(v: &Value, renderer: &RendererBinding) -> bool {
    if !fields(
        v,
        &[
            "status",
            "reason",
            "source",
            "contract_version",
            "action",
            "receipt_seq",
            "last_receipt",
            "read_only",
            "can_execute",
            "automatic_replay",
            "lease_remaining_ms",
            "virtual_only",
            "actuator_execution",
        ],
        &[],
    ) || v["contract_version"].as_str()
        != super::ExecutionRig::contract_for_rig_version(&renderer.rig_version)
        || !(v["action"].is_null()
            || v["action"]
                .as_str()
                .is_some_and(|a| super::motion::NAMED_ACTIONS.contains(&a)))
        || v["read_only"] != true
        || v["can_execute"] != false
        || v["automatic_replay"] != false
        || v["lease_remaining_ms"] != 0
        || v["virtual_only"] != true
        || v["actuator_execution"] != false
    {
        return false;
    }
    let receipt = &v["last_receipt"];
    if receipt.is_null() {
        return v["status"] == "unknown"
            && v["reason"] == "motion_core_restarted"
            && v["source"] == "core_recovery"
            && v["receipt_seq"] == 0;
    }
    if !fields(receipt, &["receipt_seq", "status", "reason", "source"], &[])
        || !counter(&receipt["receipt_seq"], 1)
        || v["receipt_seq"] != receipt["receipt_seq"]
        || receipt["source"] != "browser_renderer_report"
    {
        return false;
    }
    match v["status"].as_str() {
        Some("unknown") => {
            v["reason"] == "motion_core_restarted"
                && v["source"] == "core_recovery"
                && receipt["status"] == "started"
                && receipt["reason"].is_null()
        }
        Some("completed") => {
            v["source"] == "browser_renderer_report"
                && receipt["status"] == "completed"
                && receipt["reason"].is_null()
                && v["reason"].is_null()
        }
        Some("interrupted") => {
            v["source"] == "browser_renderer_report"
                && receipt["status"] == "interrupted"
                && code(&receipt["reason"])
                && v["reason"] == receipt["reason"]
        }
        _ => false,
    }
}

fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS scene_recovery_v1 (
        owner_hash TEXT NOT NULL, task_hash TEXT NOT NULL, scope_hash TEXT NOT NULL,
        opportunity_hash TEXT UNIQUE, content_hash TEXT, facts TEXT NOT NULL, may_hold INTEGER NOT NULL,
        PRIMARY KEY (owner_hash, task_hash)
    );
    CREATE TABLE IF NOT EXISTS motion_recovery_v1 (
        owner_hash TEXT NOT NULL, scope_hash TEXT NOT NULL, request_hash TEXT NOT NULL,
        execution_hash TEXT NOT NULL, boot TEXT NOT NULL, facts TEXT NOT NULL, may_hold_ms INTEGER NOT NULL,
        PRIMARY KEY (owner_hash, request_hash)
    );
    CREATE INDEX IF NOT EXISTS motion_recovery_scope_v1 ON motion_recovery_v1(scope_hash,request_hash)")?;
    Ok(())
}

impl SceneRecovery {
    pub fn attach(&mut self, path: &Path) -> Result<Option<u64>> {
        if let Some(current) = &self.path {
            ensure!(current == path, "scene_recovery_path_changed");
            return Ok(None);
        }
        // The gateway attaches before the first bind. Refuse to discard already
        // accepted facts if an embedding mistakenly tries to switch databases late.
        ensure!(self.connection.is_none(), "scene_recovery_already_started");
        let db = Connection::open(path)?;
        initialize(&db)?;
        let may_hold: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scene_recovery_v1 WHERE may_hold=1)",
            [],
            |r| r.get(0),
        )?;
        let c1: u64 = db.query_row(
            "SELECT COALESCE(MAX(may_hold_ms),0) FROM motion_recovery_v1",
            [],
            |r| r.get(0),
        )?;
        let max_c1 = u64::from(super::motion::MAX_DURATION_MS)
            + super::execution_capabilities::V2_LEASE_MARGIN_MS;
        ensure!(c1 <= max_c1, INVALID);
        let malformed: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM scene_recovery_v1 WHERE may_hold NOT IN (0,1))
            OR EXISTS(SELECT 1 FROM motion_recovery_v1 WHERE may_hold_ms<0)",
            [],
            |r| r.get(0),
        )?;
        ensure!(!malformed, INVALID);
        let scene = if may_hold {
            MAX_SCENE_STEP_LEASE.as_millis() as u64
        } else {
            0
        };
        self.connection = Some(db);
        self.path = Some(path.to_path_buf());
        Ok(Some(scene.max(c1)))
    }

    fn db(&mut self) -> Result<&mut Connection> {
        if self.connection.is_none() {
            let db = Connection::open_in_memory()?;
            initialize(&db)?;
            self.connection = Some(db);
        }
        Ok(self
            .connection
            .as_mut()
            .expect("initialized scene recovery"))
    }

    pub fn insert(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        content: Option<&str>,
        facts: &Value,
        tracks_opportunity: bool,
    ) -> Result<()> {
        let task_hash = digest(id.as_bytes());
        let opportunity = tracks_opportunity.then_some(task_hash.as_str());
        let tx = self.db()?.transaction()?;
        let count: usize =
            tx.query_row("SELECT COUNT(*) FROM scene_recovery_v1", [], |r| r.get(0))?;
        ensure!(count < MAX_RECORDS, "scene_recovery_history_limit");
        let inserted = tx.execute("INSERT INTO scene_recovery_v1
            (owner_hash,task_hash,scope_hash,opportunity_hash,content_hash,facts,may_hold) VALUES(?1,?2,?3,?4,?5,?6,0)
            ON CONFLICT DO NOTHING",
            params![owner_key(owner), task_hash, scope_key(owner), opportunity, content, serde_json::to_string(facts)?])?;
        ensure!(inserted == 1, "scene_task_conflict");
        tx.commit()?;
        Ok(())
    }

    pub fn update(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        content: Option<&str>,
        facts: &Value,
        may_hold: bool,
        tracks_opportunity: bool,
    ) -> Result<()> {
        let db = self.db()?;
        let opportunity = tracks_opportunity.then(|| digest(id.as_bytes()));
        let params = params![
            owner_key(owner),
            digest(id.as_bytes()),
            content,
            serde_json::to_string(facts)?,
            may_hold,
            opportunity
        ];
        // Existing claims can change facts. They can never upsert a missing key.
        let changed = db.execute(
            "UPDATE scene_recovery_v1 SET content_hash=?3,facts=?4,may_hold=?5,opportunity_hash=COALESCE(opportunity_hash,?6)
            WHERE owner_hash=?1 AND task_hash=?2 AND (content_hash IS NULL OR content_hash IS ?3)
            AND (facts<>?4 OR content_hash IS NOT ?3 OR may_hold<>?5 OR (opportunity_hash IS NULL AND ?6 IS NOT NULL))",
            params,
        )?;
        if changed == 0 {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM scene_recovery_v1 WHERE owner_hash=?1 AND task_hash=?2 AND content_hash IS ?3 AND facts=?4 AND may_hold=?5 AND (?6 IS NULL OR opportunity_hash IS ?6))",
                params, |r| r.get(0))?;
            ensure!(exists, "scene_recovery_record_conflict");
        }
        Ok(())
    }

    pub fn manual_replay(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        content: &str,
    ) -> Result<Option<Value>> {
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let owner_hash = owner_key(owner);
        let task_hash = digest(id.as_bytes());
        let existing = db.query_row("SELECT content_hash,facts FROM scene_recovery_v1 WHERE owner_hash=?1 AND task_hash=?2",
            params![owner_hash,task_hash], |r| Ok((r.get::<_,Option<String>>(0)?,r.get::<_,String>(1)?))).optional()?;
        let Some((original, facts)) = existing else {
            return Ok(None);
        };
        ensure!(
            original.as_deref().is_none_or(|hash| hash == content),
            "scene_task_conflict"
        );
        if original.is_none() {
            let sealed = db.execute("UPDATE scene_recovery_v1 SET content_hash=?3 WHERE owner_hash=?1 AND task_hash=?2 AND (content_hash IS NULL OR content_hash=?3)",
                params![owner_hash,task_hash,content])?;
            ensure!(sealed == 1, "scene_task_conflict");
        }
        Ok(Some(Self::read_view(&facts, id)?))
    }

    pub fn check_c1_key(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
    ) -> Result<()> {
        if let Some(db) = &self.connection {
            let scope = digest(&serde_json::to_vec(&identity.as_value())?);
            let previous: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM motion_recovery_v1 WHERE scope_hash=?1 AND request_hash=?2 AND boot<>?3)",
                params![scope,digest(id.as_bytes()),self.boot], |r| r.get(0))?;
            ensure!(!previous, "motion_request_id_used");
            let admitted: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM motion_recovery_v1 WHERE owner_hash=?1 AND request_hash=?2) OR (SELECT COUNT(*) FROM motion_recovery_v1) < ?3",
                params![c1_owner_key(identity,renderer),digest(id.as_bytes()),MAX_RECORDS],|r|r.get(0))?;
            ensure!(admitted, "motion_recovery_history_limit");
        }
        Ok(())
    }

    pub fn record_c1(
        &mut self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
        execution_id: &str,
        facts: &Value,
        may_hold_ms: u64,
        new_grant: bool,
    ) -> Result<()> {
        let owner = c1_owner_key(identity, renderer);
        let scope = digest(&serde_json::to_vec(&identity.as_value())?);
        let request = digest(id.as_bytes());
        let execution = digest(execution_id.as_bytes());
        let boot = self.boot.clone();
        let facts = serde_json::to_string(facts)?;
        let tx = self.db()?.transaction()?;
        // A reused string on a fresh mount cannot turn a previous boot's request
        // into a new authorization in the same five-field C1 identity.
        let previous_boot: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM motion_recovery_v1 WHERE scope_hash=?1 AND request_hash=?2 AND boot<>?3)",
            params![scope,request,boot], |r| r.get(0))?;
        ensure!(!previous_boot, "motion_request_id_used");
        let previous: Option<String> = tx.query_row("SELECT execution_hash FROM motion_recovery_v1 WHERE owner_hash=?1 AND request_hash=?2",
            params![owner,request], |r| r.get(0)).optional()?;
        if let Some(previous) = previous {
            ensure!(previous == execution, "motion_request_id_used");
            tx.execute(
                "UPDATE motion_recovery_v1 SET facts=?3,may_hold_ms=?4
                WHERE owner_hash=?1 AND request_hash=?2 AND (facts<>?3 OR may_hold_ms<>?4)",
                params![owner, request, facts, may_hold_ms],
            )?;
        } else {
            let count: usize =
                tx.query_row("SELECT COUNT(*) FROM motion_recovery_v1", [], |r| r.get(0))?;
            ensure!(count < MAX_RECORDS, "motion_recovery_history_limit");
            tx.execute("INSERT INTO motion_recovery_v1(owner_hash,scope_hash,request_hash,execution_hash,boot,facts,may_hold_ms)
                VALUES(?1,?2,?3,?4,?5,?6,?7)",params![owner,scope,request,execution,boot,facts,may_hold_ms])?;
        }
        if new_grant {
            // C1 admitted this new execution through its single-body arbitration.
            tx.execute("UPDATE motion_recovery_v1 SET may_hold_ms=0 WHERE may_hold_ms>0 AND (owner_hash<>?1 OR request_hash<>?2)",
                params![owner,request])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn c1(
        &self,
        identity: &CompanionIdentity,
        renderer: &RendererBinding,
        id: &str,
    ) -> Result<Option<Value>> {
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let entry = db.query_row("SELECT execution_hash,facts,boot FROM motion_recovery_v1 WHERE owner_hash=?1 AND request_hash=?2",
            params![c1_owner_key(identity,renderer),digest(id.as_bytes())],
            |r| Ok((r.get::<_, String>(0)?,r.get::<_, String>(1)?,r.get::<_,String>(2)?))).optional()?;
        let Some((execution, facts, prior_boot)) = entry else {
            return Ok(None);
        };
        let mut view = read_facts(&facts)?;
        ensure!(
            c1_facts(&view, renderer)
                && execution.len() == 64
                && execution.bytes().all(|b| b.is_ascii_hexdigit()),
            INVALID
        );
        if view["status"] == "unknown" && prior_boot == self.boot {
            view["reason"] = json!("motion_owner_lost");
        }
        view["execution_digest"] = json!(execution);
        view["identity"] = identity.as_value();
        view["renderer"] = json!(renderer);
        view["request_id"] = json!(id);
        Ok(Some(view))
    }

    pub fn release_previous_holds(&mut self) -> Result<()> {
        let tx = self.db()?.transaction()?;
        tx.execute(
            "UPDATE scene_recovery_v1 SET may_hold=0 WHERE may_hold=1",
            [],
        )?;
        tx.execute(
            "UPDATE motion_recovery_v1 SET may_hold_ms=0 WHERE may_hold_ms>0",
            [],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn previous(&self, previous: &SceneOwner, id: &str) -> Result<Option<Value>> {
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let facts = db.query_row(
            "SELECT facts FROM scene_recovery_v1 WHERE owner_hash=?1 AND task_hash=?2 AND scope_hash=?3",
            params![owner_key(previous), digest(id.as_bytes()), scope_key(previous)],
            |row| row.get::<_, String>(0),
        ).optional()?;
        facts.map(|f| Self::read_view(&f, id)).transpose()
    }

    pub fn opportunity(
        &mut self,
        owner: &SceneOwner,
        id: &str,
        content: &str,
        seal_stopped: bool,
    ) -> Result<Option<Value>> {
        let Some(db) = &self.connection else {
            return Ok(None);
        };
        let stored = db.query_row(
            "SELECT scope_hash,content_hash,facts FROM scene_recovery_v1 WHERE opportunity_hash=?1",
            [digest(id.as_bytes())], |row| Ok((row.get::<_, String>(0)?,row.get::<_, Option<String>>(1)?,row.get::<_, String>(2)?)),
        ).optional()?;
        let Some((scope, prior_content, facts)) = stored else {
            return Ok(None);
        };
        ensure!(scope == scope_key(owner), "scene_activity_mismatch");
        ensure!(
            prior_content
                .as_deref()
                .is_none_or(|original| original == content),
            "scene_task_conflict"
        );
        if prior_content.is_none() {
            if !seal_stopped { return Ok(None); }
            let sealed = db.execute("UPDATE scene_recovery_v1 SET content_hash=?2 WHERE opportunity_hash=?1 AND (content_hash IS NULL OR content_hash=?2)",
                params![digest(id.as_bytes()), content])?;
            ensure!(sealed == 1, "scene_task_conflict");
        }
        Ok(Some(Self::read_view(&facts, id)?))
    }

    fn read_view(facts: &str, id: &str) -> Result<Value> {
        let value = read_facts(facts)?;
        ensure!(scene_facts(&value), INVALID);
        Ok(Self::read_only_view(value, id))
    }

    pub(super) fn read_only_view(mut value: Value, id: &str) -> Value {
        value["task_id"] = json!(id);
        value["step"] = Value::Null;
        value["task_remaining_ms"] = json!(0);
        value["read_only"] = json!(true);
        value["can_execute"] = json!(false);
        value["automatic_replay"] = json!(false);
        value
    }
}
