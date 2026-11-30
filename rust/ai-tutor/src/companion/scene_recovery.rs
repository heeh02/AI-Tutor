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
            "UPDATE scene_recovery_v1 SET content_hash=?3,facts=?4,may_hold=?5,opportunity_hash=?6
            WHERE owner_hash=?1 AND task_hash=?2 AND (content_hash IS NULL OR content_hash IS ?3)
            AND (facts<>?4 OR content_hash IS NOT ?3 OR may_hold<>?5 OR opportunity_hash IS NOT ?6)",
            params,
        )?;
        if changed == 0 {
            let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM scene_recovery_v1 WHERE owner_hash=?1 AND task_hash=?2 AND content_hash IS ?3 AND facts=?4 AND may_hold=?5 AND opportunity_hash IS ?6)",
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
            let sealed = db.execute("UPDATE scene_recovery_v1 SET content_hash=?3,opportunity_hash=NULL WHERE owner_hash=?1 AND task_hash=?2 AND (content_hash IS NULL OR content_hash=?3)",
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
        let mut view: Value = serde_json::from_str(&facts)?;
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
            let sealed = db.execute("UPDATE scene_recovery_v1 SET content_hash=?2 WHERE opportunity_hash=?1 AND (content_hash IS NULL OR content_hash=?2)",
                params![digest(id.as_bytes()), content])?;
            ensure!(sealed == 1, "scene_task_conflict");
        }
        Ok(Some(Self::read_view(&facts, id)?))
    }

    fn read_view(facts: &str, id: &str) -> Result<Value> {
        let mut value: Value =
            serde_json::from_str(facts).map_err(|_| anyhow!("scene_recovery_record_invalid"))?;
        ensure!(value.is_object(), "scene_recovery_record_invalid");
        value["task_id"] = json!(id);
        value["step"] = Value::Null;
        value["task_remaining_ms"] = json!(0);
        value["read_only"] = json!(true);
        value["automatic_replay"] = json!(false);
        Ok(value)
    }
}
