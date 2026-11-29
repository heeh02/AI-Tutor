//! Activity identity comes from persisted source lineage, never topic words.
//! This side table leaves the legacy positional memories schema unchanged.
use super::*;

fn common_activity(
    origins: impl Iterator<Item = Result<Option<String>>>,
) -> Result<Option<String>> {
    let mut common = None;
    for origin in origins {
        let Some(origin) = origin? else {
            return Ok(None);
        };
        if common.as_ref().is_some_and(|value| value != &origin) {
            return Ok(None);
        }
        common = Some(origin);
    }
    Ok(common)
}

impl Store {
    // Older writers used a literal rover scope for every memory. This allowlist
    // admits stored labels. The source binding supplies the activity's kind.
    pub(super) fn supported_memory_activity_scope(scope: &str) -> bool {
        scope == "unknown" || Self::selectable_activity_kind(scope)
    }

    pub(super) fn migrate_memory_activity(&self) -> Result<()> {
        self.db.execute_batch(
            "CREATE TABLE IF NOT EXISTS memory_activity_bindings(
                memory_id TEXT PRIMARY KEY, learner_id TEXT NOT NULL,
                namespace TEXT NOT NULL, activity_id TEXT
             );
             CREATE TRIGGER IF NOT EXISTS memory_activity_delete AFTER DELETE ON memories BEGIN
                DELETE FROM memory_activity_bindings WHERE memory_id=OLD.memory_id;
             END;
             CREATE TRIGGER IF NOT EXISTS memory_activity_source_changed
             AFTER UPDATE OF learner_id,activity_scope,kind,scope,source_event_ids,supersedes ON memories
             WHEN NEW.learner_id IS NOT OLD.learner_id OR NEW.activity_scope IS NOT OLD.activity_scope
                OR NEW.kind IS NOT OLD.kind OR NEW.scope IS NOT OLD.scope
                OR NEW.source_event_ids IS NOT OLD.source_event_ids OR NEW.supersedes IS NOT OLD.supersedes BEGIN
                UPDATE memory_activity_bindings SET activity_id=NULL WHERE memory_id=NEW.memory_id;
             END;
             CREATE TRIGGER IF NOT EXISTS memory_activity_session_changed
             AFTER UPDATE OF learner_id,activity_id ON sessions
             WHEN NEW.learner_id IS NOT OLD.learner_id OR NEW.activity_id IS NOT OLD.activity_id BEGIN
                UPDATE memory_activity_bindings SET activity_id=NULL
                WHERE learner_id=OLD.learner_id AND activity_id=OLD.activity_id;
             END;",
        )?;
        let wrong: i64 = self.db.query_row(
            "SELECT COUNT(*) FROM memory_activity_bindings WHERE namespace!=?",
            [&self.namespace],
            |row| row.get(0),
        )?;
        ensure!(wrong == 0, "记忆活动归属空间不一致");
        // Corrections refer to earlier rows. Include inactive originals because
        // their identity is provenance, not permission to recall their content.
        for row in self.rows(
            "SELECT m.memory_id FROM memories m WHERE NOT EXISTS(
                SELECT 1 FROM memory_activity_bindings b WHERE b.memory_id=m.memory_id)
             ORDER BY m.rowid",
            [],
        )? {
            self.link_memory_activity(s(&row, "memory_id"))?;
        }
        Ok(())
    }

    pub(super) fn session_memory_activity(&self, sid: &str) -> Result<(String, String)> {
        let row = self
            .one(
                "SELECT learner_id,activity_id FROM sessions WHERE session_id=?",
                [sid],
            )?
            .ok_or_else(|| anyhow!("活动会话不存在"))?;
        let lid = s(&row, "learner_id");
        let activity = s(&row, "activity_id");
        self.learner(lid)?;
        ensure!(!activity.is_empty(), "会话缺少真实活动归属");
        Ok((lid.to_owned(), activity.to_owned()))
    }

    fn bound_memory_session(&self, lid: &str, mid: &str) -> Result<Option<Value>> {
        self.one(
            "SELECT s.session_id,s.activity_id FROM memory_activity_bindings b
             JOIN memories m ON m.memory_id=b.memory_id AND m.learner_id=b.learner_id
             JOIN sessions s ON s.learner_id=b.learner_id AND s.activity_id=b.activity_id
             WHERE b.memory_id=? AND b.learner_id=? AND b.namespace=? AND b.activity_id!=''
             GROUP BY b.memory_id HAVING COUNT(*)=1",
            params![mid, lid, self.namespace],
        )
    }

    fn bound_memory_activity(&self, lid: &str, mid: &str) -> Result<Option<String>> {
        Ok(self
            .bound_memory_session(lid, mid)?
            .map(|row| s(&row, "activity_id").to_owned()))
    }

    // Explicit correction lineage retains the target's activity. Without an
    // explicit target this binds only the statement's own recorded activity.
    pub(super) fn source_memory_activity(&self, lid: &str, event: &str) -> Result<Option<String>> {
        let mut current = event.to_owned();
        let mut seen = HashSet::new();
        while seen.insert(current.clone()) {
            let Some(row) = self.one(
                "SELECT e.content,m.supersedes_event_id,
                    CASE WHEN NOT EXISTS(SELECT 1 FROM sessions other WHERE other.learner_id=s.learner_id
                        AND other.activity_id=s.activity_id AND other.session_id!=s.session_id)
                    THEN s.activity_id END AS activity_id
                 FROM education_event_meta m JOIN sessions s ON s.session_id=m.session_id AND s.learner_id=m.learner_id
                 LEFT JOIN events e ON e.event_id=m.event_id AND e.learner_id=m.learner_id AND e.session_id=m.session_id
                 WHERE m.event_id=? AND m.learner_id=? AND m.namespace=?",
                params![current,lid,self.namespace],
            )? else { return Ok(None) };
            // Deleted sources retain identity metadata for correction lineage;
            // memory_evidence separately requires every live source/version.
            let content: Value = if row["content"].is_null() {
                Value::Null
            } else {
                serde_json::from_str(s(&row, "content"))?
            };
            let corrected = s(&content, "corrected_memory_id");
            if !corrected.is_empty() {
                return self.bound_memory_activity(lid, corrected);
            }
            let previous = s(&row, "supersedes_event_id");
            if !previous.is_empty() {
                current = previous.to_owned();
                continue;
            }
            return Ok(row["activity_id"]
                .as_str()
                .filter(|v| !v.is_empty())
                .map(str::to_owned));
        }
        Ok(None)
    }

    fn memory_origin(
        &self,
        lid: &str,
        kind: &str,
        ids: &[String],
        supersedes: &[String],
    ) -> Result<Option<String>> {
        if kind != "help_preference" && !supersedes.is_empty() {
            // A manual correction names its exact target in the event. Other
            // corrections inherit the common origin of the superseded records.
            let mut explicit_target = false;
            for id in ids {
                if let Some(row) = self.one(
                    "SELECT content FROM events WHERE event_id=? AND learner_id=?",
                    params![id, lid],
                )? {
                    let content: Value = serde_json::from_str(s(&row, "content"))?;
                    if !s(&content, "corrected_memory_id").is_empty() {
                        explicit_target = true;
                        break;
                    }
                }
            }
            if !explicit_target {
                return common_activity(
                    supersedes
                        .iter()
                        .map(|id| self.bound_memory_activity(lid, id)),
                );
            }
        }
        common_activity(ids.iter().map(|id| self.source_memory_activity(lid, id)))
    }

    pub(super) fn memory_scope_for_write(
        &self,
        lid: &str,
        kind: &str,
        ids: &[String],
        supersedes: &[String],
    ) -> Result<String> {
        let Some(origin) = self.memory_origin(lid, kind, ids, supersedes)? else {
            return Ok("unknown".into());
        };
        match self.one(
            "SELECT session_id FROM sessions WHERE learner_id=? AND activity_id=?
             GROUP BY learner_id,activity_id HAVING COUNT(*)=1",
            params![lid, origin],
        )? {
            Some(session) => self.session_activity_kind(s(&session, "session_id")),
            None => Ok("unknown".into()),
        }
    }

    pub(super) fn link_memory_activity(&self, mid: &str) -> Result<()> {
        if self
            .one(
                "SELECT memory_id FROM memory_activity_bindings WHERE memory_id=?",
                [mid],
            )?
            .is_some()
        {
            return Ok(());
        }
        let memory = self
            .one("SELECT * FROM memories WHERE memory_id=?", [mid])?
            .ok_or_else(|| anyhow!("记忆不存在"))?;
        let lid = s(&memory, "learner_id");
        let supersedes = strings(&serde_json::from_str::<Value>(s(&memory, "supersedes"))?);
        let ids = strings(&serde_json::from_str::<Value>(s(
            &memory,
            "source_event_ids",
        ))?);
        let activity = self.memory_origin(lid, s(&memory, "kind"), &ids, &supersedes)?;
        // Persist unresolved too: reopening must not guess a different origin.
        self.db.execute(
            "INSERT INTO memory_activity_bindings(memory_id,learner_id,namespace,activity_id) VALUES(?,?,?,?)",
            params![mid,lid,self.namespace,activity],
        )?;
        Ok(())
    }

    pub(super) fn sources_share_activity(&self, lid: &str, ids: &[String]) -> Result<bool> {
        Ok(common_activity(ids.iter().map(|id| self.source_memory_activity(lid, id)))?.is_some())
    }

    pub(super) fn memories_share_activity(&self, lid: &str, ids: &[String]) -> Result<bool> {
        Ok(common_activity(ids.iter().map(|id| self.bound_memory_activity(lid, id)))?.is_some())
    }

    pub(super) fn memory_activity_binding(&self, lid: &str, mid: &str) -> Result<Value> {
        let Some(session) = self.bound_memory_session(lid, mid)? else {
            return Ok(json!({"activity_id":null,"activity_kind":"unknown","status":"unresolved"}));
        };
        let kind = self.session_activity_kind(s(&session, "session_id"))?;
        Ok(json!({"activity_id":session["activity_id"],"activity_kind":kind,"status":"bound"}))
    }

    pub(super) fn explicit_persistent_preference_sources(&self, sources: &[Value]) -> Result<bool> {
        let explicit = Regex::new("(?i)以后|每次|一直|今后|always|from now|every time")?;
        Ok(!sources.is_empty()
            && sources.iter().all(|row| {
                if s(row, "event_kind") != "legacy_report" {
                    ["learner_statement", "teacher_setting"].contains(&s(row, "event_kind"))
                        && row["content"]["explicit_preference"] == true
                        && row["content"]["preference_scope"] == "persistent"
                } else {
                    row["content"]["preference_scope"] != "temporary"
                        && (explicit.is_match(&row["content"].to_string())
                            || (s(row, "source_type") == "operator_confirmed"
                                && row["content"]["set_preference"] == true))
                }
            }))
    }

    // Called with live memory_evidence, which has already checked the owner,
    // namespace and exact source versions. An absent activity set is used by
    // the learner's background index, which has no particular teaching session.
    pub(super) fn admitted_memory_evidence(
        &self,
        evidence: &Value,
        activities: Option<&HashSet<String>>,
    ) -> Result<bool> {
        let memory = &evidence["memory"];
        if !Self::supported_memory_activity_scope(s(memory, "activity_scope")) {
            return Ok(false);
        }
        match (s(memory, "scope"), s(memory, "kind")) {
            ("current_activity", _) => Ok(evidence["activity_binding"]["activity_id"]
                .as_str()
                .is_some_and(|id| activities.is_none_or(|allowed| allowed.contains(id)))),
            ("cross_session_explicit", "help_preference") => {
                let Some(sources) = evidence["sources"].as_array() else {
                    return Ok(false);
                };
                self.explicit_persistent_preference_sources(sources)
            }
            _ => Ok(false),
        }
    }

    pub(super) fn memory_in_activity(
        &self,
        lid: &str,
        memory: &Value,
        activities: &HashSet<String>,
    ) -> Result<bool> {
        if s(memory, "learner_id") != lid
            || !Self::supported_memory_activity_scope(s(memory, "activity_scope"))
        {
            return Ok(false);
        }
        if s(memory, "scope") == "cross_session_explicit" && s(memory, "kind") == "help_preference"
        {
            let Ok(evidence) = self.memory_evidence(lid, s(memory, "memory_id")) else {
                return Ok(false);
            };
            return self.admitted_memory_evidence(&evidence, Some(activities));
        }
        Ok(s(memory, "scope") == "current_activity"
            && self
                .bound_memory_activity(lid, s(memory, "memory_id"))?
                .is_some_and(|activity| activities.contains(&activity)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_embedding::EmbeddingProfile;

    fn reported_memory(store: &Store, lid: &str, sid: &str, text: &str) -> Result<String> {
        let event = store.record_education_event(
            lid,
            sid,
            "learner_report",
            "learner_statement",
            &json!({"text":text}),
        )?;
        let candidate = json!({"kind":"reported_progress","scope":"current_activity",
            "content":text,"source_event_ids":[event["event_id"]]});
        store
            .add_memory(lid, &candidate, 0)?
            .ok_or_else(|| anyhow!("missing fixture memory"))
    }

    #[test]
    fn legacy_rover_scope_preserves_lexical_recall_without_classifying_the_session() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("legacy.db");
        let store = Store::open(&path, "real")?;
        let learner = store.create_learner("A", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let untyped = store.create_session(lid)?;
        let sid = s(&untyped, "session_id");
        let legacy = reported_memory(&store, lid, sid, "紫色棱镜上出现一道光。")?;
        // Restore the old writer's literal label, then rebuild the missing
        // derived instance binding from the original event on reopen.
        store.db.execute(
            "UPDATE memories SET activity_scope='modular_rover' WHERE memory_id=?",
            [&legacy],
        )?;
        store.db.execute(
            "DELETE FROM memory_activity_bindings WHERE memory_id=?",
            [&legacy],
        )?;
        drop(store);
        let store = Store::open(&path, "real")?;
        let evidence = store.memory_evidence(lid, &legacy)?;
        assert_eq!(evidence["memory"]["activity_scope"], "modular_rover");
        assert_eq!(evidence["activity_binding"]["activity_kind"], "unknown");
        assert_eq!(
            evidence["activity_binding"]["activity_id"],
            untyped["activity_id"]
        );
        assert_eq!(
            store.recall_for_session(sid, "紫色棱镜", 5)?[0]["memory_id"],
            legacy
        );
        assert!(
            store
                .recall_for_session(sid, "modular rover", 5)?
                .is_empty()
        );

        let rover = store.create_session_with_kind(lid, "modular_rover")?;
        let typed = reported_memory(&store, lid, s(&rover, "session_id"), "水平仪指针向右。")?;
        let matches = store.recall(lid, "modular rover", 5)?;
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["memory_id"], typed);
        Ok(())
    }

    #[test]
    fn cross_domain_correction_keeps_its_target_and_unbound_vectors_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("correction.db"), "simulator")?;
        let learner = store.create_learner("A", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let story = store.create_session_with_kind(lid, "story")?;
        let sid = s(&story, "session_id");
        let original = reported_memory(&store, lid, sid, "故事里的小鲸鱼叫星星。")?;
        let play = store.create_session_with_kind(lid, "play")?;
        let corrected = store.correct_memory(lid, &original, "故事里的小鲸鱼叫月亮。")?;
        let evidence = store.memory_evidence(lid, &corrected)?;
        assert_eq!(evidence["sources"][0]["session_id"], play["session_id"]);
        assert_eq!(evidence["memory"]["activity_scope"], "story");
        assert_eq!(
            evidence["activity_binding"]["activity_id"],
            story["activity_id"]
        );
        assert_eq!(evidence["activity_binding"]["activity_kind"], "story");

        let profile = EmbeddingProfile::E5NativeFp32;
        let key = profile.model_key();
        let snapshot = store.embedding_work(lid, &key, 1)?.remove(0);
        assert_eq!(snapshot.memory_id, corrected);
        let mut vector = vec![0.0; profile.dimension()];
        vector[0] = 1.0;
        assert!(store.commit_memory_embedding(&snapshot, &key, &vector)?);
        assert_eq!(store.embedding_coverage_for_session(sid, &key)?.indexed, 1);
        assert_eq!(
            store
                .embedding_coverage_for_session(s(&play, "session_id"), &key)?
                .eligible,
            0
        );

        // Simulate loss of the derived origin with still-live source links.
        store.db.execute(
            "UPDATE memory_activity_bindings SET activity_id=NULL WHERE memory_id=?",
            [&corrected],
        )?;
        assert_eq!(
            store.memory_evidence(lid, &corrected)?["activity_binding"]["status"],
            "unresolved"
        );
        assert!(store.eligible_memory_embeddings(lid, &key)?.is_empty());
        assert!(store.embedding_work(lid, &key, 1)?.is_empty());
        assert!(!store.commit_memory_embedding(&snapshot, &key, &vector)?);
        Ok(())
    }

    #[test]
    fn indexing_a_persistent_preference_rechecks_its_live_source_kind() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("preference.db"), "real")?;
        let learner = store.create_learner("A", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let story = store.create_session_with_kind(lid, "story")?;
        let sid = s(&story, "session_id");
        let saved = store.save_help_preference(
            lid,
            sid,
            &json!({"content":"每次先举一个例子。",
            "request_id":"example","expected_epoch":0,"expected_generation":0}),
        )?;
        let key = EmbeddingProfile::E5NativeFp32.model_key();
        let snapshot = store.embedding_work(lid, &key, 1)?.remove(0);
        assert_eq!(snapshot.memory_id, s(&saved, "memory_id"));
        // An observation has no authority to set a durable help preference,
        // even if the stored text, activity binding and source version survive.
        store.db.execute(
            "UPDATE education_event_meta SET kind='observation' WHERE event_id=?",
            [s(&saved, "event_id")],
        )?;
        let evidence = store.memory_evidence(lid, &snapshot.memory_id)?;
        assert_eq!(evidence["activity_binding"]["activity_kind"], "story");
        assert_eq!(evidence["sources"][0]["event_kind"], "observation");
        assert!(store.embedding_work(lid, &key, 1)?.is_empty());
        assert!(store.explicit_help_preferences_for_session(sid)?.is_empty());
        Ok(())
    }
}
