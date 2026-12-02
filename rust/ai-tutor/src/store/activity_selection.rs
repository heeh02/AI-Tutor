//! Explicit activity-domain bindings and durable start intents. Historical
//! sessions without a binding stay unknown; their text is never classified.
use super::*;

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct ActivityStartIntent {
    pub namespace: String,
    pub learner_id: String,
    pub learner_epoch: i64,
    pub expected_current_session_id: String,
    pub expected_generation: i64,
    pub client_submission_id: String,
    pub activity_kind: String,
}

/// The accepted words and the ASR transcript are separate facts. The caller
/// validates recording tickets and explicit confirmation before this boundary.
pub enum ConfirmedInputSource {
    Unspecified,
    Typed,
    ReviewedText,
    AsrConfirmed { transcript: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_kind_cannot_move_to_a_rewritten_activity_instance() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().join("binding.sqlite3"), "real")?;
        let learner = store.create_learner("synthetic", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let session = store.create_session_with_kind(lid, "story")?;
        let sid = s(&session, "session_id");
        let receipt = store.record_confirmed_learner_input(
            lid,
            sid,
            0,
            "erase-binding",
            "原始合成记录",
            ConfirmedInputSource::Typed,
        )?;
        let memory = store.add_memory(lid, &json!({"kind":"reported_progress","scope":"current_activity","content":"原始合成记录","source_event_ids":[receipt["event_id"]]}), 0)?;
        assert!(memory.is_some());
        assert_eq!(store.session_activity_kind(sid)?, "story");
        assert!(
            store
                .bind_session_activity_kind(sid, "modular_rover")
                .is_err()
        );
        store.db.execute(
            "UPDATE sessions SET activity_id='rewritten-instance' WHERE session_id=?",
            [sid],
        )?;
        assert!(store.session_activity_kind(sid).is_err());
        assert!(store.session(sid).is_err());
        store.forget(lid, None)?;
        assert_eq!(store.session_activity_kind(sid)?, "unknown");
        for table in ["events", "turns", "memories", "session_activity_kinds"] {
            let count: i64 = store.db.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE learner_id=?"),
                [lid],
                |r| r.get(0),
            )?;
            assert_eq!(
                count, 0,
                "erasure must survive inconsistent activity metadata"
            );
        }
        Ok(())
    }

    #[test]
    fn another_generating_turn_is_not_the_cancelled_generation() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().join("generation.sqlite3"), "real")?;
        let learner = store.create_learner("synthetic", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let session = store.create_session_with_kind(lid, "conversation")?;
        let sid = s(&session, "session_id");
        let intent = ActivityStartIntent {
            namespace: "real".into(),
            learner_id: lid.into(),
            learner_epoch: 0,
            expected_current_session_id: sid.into(),
            expected_generation: 0,
            client_submission_id: "racing-start".into(),
            activity_kind: "story".into(),
        };
        assert!(store.activity_start_replay(&intent)?.is_none());
        let competing_generation = store.bump(sid, "generating")?;
        assert!(store.start_activity(&intent, competing_generation).is_err());
        assert_eq!(store.session(sid)?["status"], "generating");
        let count: i64 = store.db.query_row(
            "SELECT COUNT(*) FROM sessions WHERE learner_id=?",
            [lid],
            |r| r.get(0),
        )?;
        assert_eq!(count, 1);
        Ok(())
    }
}

impl Store {
    pub(super) fn migrate_activity_selection(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS session_activity_kinds(
                session_id TEXT PRIMARY KEY, learner_id TEXT NOT NULL, activity_id TEXT NOT NULL,
                namespace TEXT NOT NULL, activity_kind TEXT NOT NULL
                CHECK(activity_kind IN('conversation','story','curiosity','play','feelings','modular_rover')),
                created_at TEXT NOT NULL
             );
             CREATE TABLE IF NOT EXISTS activity_start_receipts(
                namespace TEXT NOT NULL, learner_id TEXT NOT NULL,
                client_submission_id TEXT NOT NULL, learner_epoch INTEGER NOT NULL,
                expected_current_session_id TEXT NOT NULL, expected_generation INTEGER NOT NULL,
                activity_kind TEXT NOT NULL, session_id TEXT NOT NULL, activity_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY(namespace,learner_id,client_submission_id)
             );
             CREATE TRIGGER IF NOT EXISTS activity_kind_immutable
             BEFORE UPDATE ON session_activity_kinds BEGIN
                SELECT RAISE(ABORT,'activity kind binding is immutable');
             END;
             CREATE TRIGGER IF NOT EXISTS activity_kind_session_delete
             AFTER DELETE ON sessions BEGIN
                DELETE FROM session_activity_kinds WHERE session_id=OLD.session_id;
             END;
             CREATE TRIGGER IF NOT EXISTS activity_selection_learner_delete
             AFTER DELETE ON learners BEGIN
                DELETE FROM session_activity_kinds WHERE learner_id=OLD.learner_id;
                DELETE FROM activity_start_receipts WHERE learner_id=OLD.learner_id;
             END;",
        )?;
        for table in ["session_activity_kinds", "activity_start_receipts"] {
            let wrong: i64 = self.db.query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE namespace!=?"),
                [&self.namespace],
                |row| row.get(0),
            )?;
            ensure!(wrong == 0, "活动类型元数据空间不一致");
        }
        // Deliberately no historical backfill: the old constant memory scope,
        // localised card labels and utterances are not authoritative selections.
        Ok(())
    }

    pub(super) fn selectable_activity_kind(kind: &str) -> bool {
        matches!(
            kind,
            "conversation" | "story" | "curiosity" | "play" | "feelings" | "modular_rover"
        )
    }

    pub fn session_activity_kind(&self, sid: &str) -> Result<String> {
        let session = self
            .one(
                "SELECT learner_id,activity_id FROM sessions WHERE session_id=?",
                [sid],
            )?
            .ok_or_else(|| anyhow!("活动不存在"))?;
        match self.one(
            "SELECT learner_id,activity_id,namespace,activity_kind FROM session_activity_kinds WHERE session_id=?",
            [sid],
        )? {
            None => Ok("unknown".to_owned()),
            Some(binding) => {
                ensure!(
                    binding["learner_id"] == session["learner_id"]
                        && binding["activity_id"] == session["activity_id"]
                        && !s(&binding,"activity_id").is_empty()
                        && s(&binding, "namespace") == self.namespace
                        && Self::selectable_activity_kind(s(&binding, "activity_kind")),
                    "活动类型归属不一致"
                );
                Ok(s(&binding, "activity_kind").to_owned())
            }
        }
    }

    /// Only fresh internal creation/continuation may bind a kind. Selecting a
    /// card always creates an instance instead of relabelling an existing one.
    pub(super) fn bind_session_activity_kind(&self, sid: &str, kind: &str) -> Result<()> {
        self.tx(|| {
            let existing = self.session_activity_kind(sid)?;
            if kind == "unknown" {
                ensure!(existing == "unknown", "不能清除已绑定的活动类型");
                return Ok(());
            }
            ensure!(Self::selectable_activity_kind(kind), "活动类型无效");
            if existing != "unknown" {
                ensure!(existing == kind, "活动类型已经绑定");
                return Ok(());
            }
            let row = self
                .one("SELECT learner_id,activity_id,state,status FROM sessions WHERE session_id=?", [sid])?
                .ok_or_else(|| anyhow!("活动不存在"))?;
            let count: i64 = self.db.query_row(
                "SELECT (SELECT COUNT(*) FROM events WHERE session_id=?) + (SELECT COUNT(*) FROM turns WHERE session_id=?)",
                params![sid, sid],
                |r| r.get(0),
            )?;
            let mut state: Value = serde_json::from_str(s(&row, "state"))?;
            ensure!(count == 0 && s(&row, "status") == "idle" && state == empty_state(), "已有内容的活动不能重新分类");
            self.db.execute(
                "INSERT INTO session_activity_kinds VALUES(?,?,?,?,?,?)",
                params![sid, s(&row, "learner_id"), s(&row,"activity_id"), self.namespace, kind, now()],
            )?;
            state["requires_inventory_confirmation"] = json!(kind == "modular_rover");
            self.checkpoint(sid, &state)
        })
    }

    /// Compatibility callers still use create_session and remain unknown. HTTP
    /// selection must use the validated start-intent path below.
    pub fn create_session_with_kind(&self, lid: &str, kind: &str) -> Result<Value> {
        ensure!(Self::selectable_activity_kind(kind), "活动类型无效");
        self.tx(|| {
            let session = self.create_session(lid)?;
            let sid = s(&session, "session_id");
            self.bind_session_activity_kind(sid, kind)?;
            self.session(sid)
        })
    }

    pub fn activity_default_query(&self, sid: &str) -> Result<String> {
        Ok(Self::activity_kind_default_query(&self.session_activity_kind(sid)?).to_owned())
    }

    pub(super) fn activity_kind_default_query(kind: &str) -> &'static str {
        match kind {
            "story" => "故事 主角 情节 下一段",
            "curiosity" => "问题 原因 解释 探索",
            "play" => "创作 游戏 下一步",
            "feelings" => "经历 感受 分享",
            "modular_rover" => "小车 停车 墙 距离 灯",
            _ => "本次活动",
        }
    }

    fn validate_start_payload(&self, intent: &ActivityStartIntent) -> Result<()> {
        ensure!(intent.namespace == self.namespace, "活动开始空间不一致");
        ensure!(
            !intent.learner_id.is_empty()
                && intent.learner_id.len() <= 80
                && !intent.expected_current_session_id.is_empty()
                && intent.expected_current_session_id.len() <= 80
                && intent.learner_epoch >= 0
                && intent.expected_generation >= 0
                && intent.expected_generation.checked_add(1).is_some(),
            "活动开始身份或代次无效"
        );
        ensure!(
            Self::selectable_activity_kind(&intent.activity_kind),
            "活动类型无效"
        );
        ensure!(
            !intent.client_submission_id.is_empty()
                && intent.client_submission_id.len() <= 96
                && intent
                    .client_submission_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "活动开始意图编号无效"
        );
        ensure!(
            self.learner(&intent.learner_id)?["epoch"] == intent.learner_epoch,
            "活动开始档案版本已失效"
        );
        Ok(())
    }

    fn validate_start_current(
        &self,
        intent: &ActivityStartIntent,
        generation: i64,
        after_cancel: bool,
    ) -> Result<()> {
        let current = self
            .one(
                "SELECT learner_id,generation,status FROM sessions WHERE session_id=?",
                [&intent.expected_current_session_id],
            )?
            .ok_or_else(|| anyhow!("当前活动不存在"))?;
        ensure!(
            current["learner_id"] == intent.learner_id && current["generation"] == generation,
            "当前活动归属或代次已变化"
        );
        ensure!(
            !after_cancel || ["idle", "finished"].contains(&s(&current, "status")),
            "活动开始前的工作尚未取消"
        );
        // Even when every session is finished, an old finished page is not the
        // latest selection. Workstation additionally checks its global current.
        let latest = self
            .one(
                "SELECT session_id FROM sessions WHERE learner_id=? ORDER BY rowid DESC LIMIT 1",
                [&intent.learner_id],
            )?
            .ok_or_else(|| anyhow!("当前活动不存在"))?;
        ensure!(
            latest["session_id"] == intent.expected_current_session_id,
            "当前活动已切换"
        );
        Ok(())
    }

    fn activity_start_response(
        &self,
        intent: &ActivityStartIntent,
        sid: &str,
        replayed: bool,
    ) -> Result<Value> {
        let session = self.session(sid)?;
        Ok(json!({
            "namespace": self.namespace, "learner_id": intent.learner_id,
            "learner_epoch": intent.learner_epoch, "session_id": session["session_id"],
            "activity_id": session["activity_id"], "activity_kind": intent.activity_kind,
            "client_submission_id": intent.client_submission_id, "replayed": replayed,
            "session": session
        }))
    }

    fn start_receipt(&self, intent: &ActivityStartIntent) -> Result<Option<Value>> {
        let Some(receipt) = self.one(
            "SELECT * FROM activity_start_receipts WHERE namespace=? AND learner_id=? AND client_submission_id=?",
            params![self.namespace, intent.learner_id, intent.client_submission_id],
        )? else { return Ok(None); };
        ensure!(
            receipt["learner_epoch"] == intent.learner_epoch
                && receipt["expected_current_session_id"] == intent.expected_current_session_id
                && receipt["expected_generation"] == intent.expected_generation
                && receipt["activity_kind"] == intent.activity_kind,
            "活动开始编号已用于不同请求"
        );
        let sid = s(&receipt, "session_id");
        let active = self.one(
            "SELECT session_id,activity_id FROM sessions WHERE learner_id=? AND status!='finished' ORDER BY rowid DESC LIMIT 1",
            [&intent.learner_id],
        )?.ok_or_else(|| anyhow!("活动开始结果已失效"))?;
        ensure!(
            active["session_id"] == sid
                && active["activity_id"] == receipt["activity_id"]
                && self.session_activity_kind(sid)? == intent.activity_kind,
            "活动开始结果已经离开或失效"
        );
        self.activity_start_response(intent, sid, true).map(Some)
    }

    /// Read-only preflight. Workstation must also match a replay's session to
    /// its current selection before returning it without cancellation.
    pub fn activity_start_replay(&self, intent: &ActivityStartIntent) -> Result<Option<Value>> {
        self.tx(|| {
            self.validate_start_payload(intent)?;
            if let Some(response) = self.start_receipt(intent)? {
                return Ok(Some(response));
            }
            self.validate_start_current(intent, intent.expected_generation, false)?;
            Ok(None)
        })
    }

    /// Caller holds the Workstation control lock across preflight, cancellation
    /// and commit. A receipt lookup is repeated inside the SQLite transaction.
    pub fn start_activity(
        &self,
        intent: &ActivityStartIntent,
        current_generation_after_cancel: i64,
    ) -> Result<Value> {
        self.tx(|| {
            self.validate_start_payload(intent)?;
            if let Some(response) = self.start_receipt(intent)? {
                return Ok(response);
            }
            ensure!(
                intent.expected_generation.checked_add(1) == Some(current_generation_after_cancel),
                "活动开始取消代次不匹配"
            );
            self.validate_start_current(intent, current_generation_after_cancel, true)?;
            let session =
                self.create_session_with_kind(&intent.learner_id, &intent.activity_kind)?;
            let sid = s(&session, "session_id");
            self.db.execute(
                "INSERT INTO activity_start_receipts VALUES(?,?,?,?,?,?,?,?,?,?)",
                params![
                    self.namespace,
                    intent.learner_id,
                    intent.client_submission_id,
                    intent.learner_epoch,
                    intent.expected_current_session_id,
                    intent.expected_generation,
                    intent.activity_kind,
                    sid,
                    s(&session, "activity_id"),
                    now()
                ],
            )?;
            self.activity_start_response(intent, sid, false)
        })
    }

    /// Atomically persist the confirmed input and its citing user turn. This is
    /// not a cross-retry replay API: duplicate server request IDs are rejected.
    pub fn record_confirmed_learner_input(
        &self,
        lid: &str,
        sid: &str,
        generation: i64,
        request_id: &str,
        text: &str,
        source: ConfirmedInputSource,
    ) -> Result<Value> {
        ensure!(
            !text.trim().is_empty() && text.chars().count() <= 4000,
            "请输入有效内容"
        );
        ensure!(
            !request_id.is_empty()
                && request_id.len() <= 96
                && request_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "输入请求编号无效"
        );
        let mut content = json!({"text":text});
        let tag = match source {
            ConfirmedInputSource::Unspecified => "unspecified",
            ConfirmedInputSource::Typed => "typed",
            ConfirmedInputSource::ReviewedText => "reviewed_text",
            ConfirmedInputSource::AsrConfirmed { transcript } => {
                ensure!(
                    !transcript.trim().is_empty() && transcript.chars().count() <= 4000,
                    "转写原文无效"
                );
                content["asr_transcript"] = json!(transcript);
                "asr_confirmed"
            }
        };
        content["input_source"] = json!(tag);
        self.tx(|| {
            let session = self.session(sid)?;
            ensure!(session["learner_id"] == lid && session["generation"] == generation
                && s(&session,"status") != "finished", "输入所属活动或代次已失效");
            let current = self.latest_session(lid)?.ok_or_else(|| anyhow!("当前活动不存在"))?;
            ensure!(current["session_id"] == sid, "输入所属活动已切换");
            let existing: i64 = self.db.query_row(
                "SELECT COUNT(*) FROM turns WHERE request_id=? AND role='user'",
                [request_id], |row| row.get(0),
            )?;
            ensure!(existing == 0, "输入请求已经保存，请核对现有结果");
            let event = self.record_education_event(lid, sid, "learner_report", "learner_statement", &content)?;
            let eid = s(&event,"event_id").to_owned();
            let tid = self.add_turn(sid, request_id, generation, "user", text, "shown", &[eid.clone()])?;
            Ok(json!({"event_id":eid,"event_version":event["event_version"],"turn_id":tid,"input_source":tag}))
        })
    }
}
