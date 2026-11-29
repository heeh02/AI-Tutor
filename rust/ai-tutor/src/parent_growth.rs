use super::*;

const CHILD_NAME_MAX_CHARS: usize = 48;
const LEGACY_CHILD_WORDS_MAX_CHARS: usize = 500;
// Matches the turn input bound so a confirmed sentence is quoted in full.
const CHILD_WORDS_MAX_CHARS: usize = 4_000;
const PREFERENCE_MAX_CHARS: usize = 500;

fn bounded_text(value: &Value, key: &str, max_chars: usize) -> String {
    s(value, key).chars().take(max_chars).collect()
}

fn activity_title(kind: &str, language: &str, has_goal: bool) -> &'static str {
    let (zh, en) = match kind {
        "story" => ("互动故事", "Interactive stories"),
        "curiosity" => ("问为什么", "Ask why"),
        "play" => ("一起玩", "Play together"),
        "feelings" => ("情绪表达", "Feelings and experiences"),
        "conversation" => ("日常对话", "Conversation"),
        "modular_rover" => ("小车实验", "Rover experiment"),
        _ if has_goal => ("陪伴时光", "Companion time"),
        _ => return "",
    };
    if matches!(language, "en" | "en-US") {
        en
    } else {
        zh
    }
}

pub(super) fn empty_digest() -> Value {
    json!({
        "schema_version": 1,
        "child_name": "",
        "activity_title": "",
        "activity_finished": false,
        "recent_child_words": [],
        "companion_preferences": [],
        "memory_count": 0,
        "has_records": false,
    })
}

pub(super) fn project(store: &Store, session: &Value) -> Result<Value> {
    let learner_id = s(session, "learner_id");
    let sid = s(session, "session_id");
    let kind = store.session_activity_kind(sid)?;
    let learner = store.learner(learner_id)?;
    let child_name = bounded_text(&learner, "name", CHILD_NAME_MAX_CHARS);
    let title = activity_title(
        &kind,
        s(&learner, "language"),
        !s(&session["state"], "goal").trim().is_empty(),
    );
    let activity_finished = s(session, "status") == "finished";
    // Typed turns quote only the matching live learner source. Untyped history
    // retains the v1 role-based transcript and parent-view length limit.
    let quote_limit = if kind == "unknown" {
        LEGACY_CHILD_WORDS_MAX_CHARS
    } else {
        CHILD_WORDS_MAX_CHARS
    };
    let recent_child_words = store
        .rows(
            "SELECT t.content FROM turns t
             WHERE t.session_id=?1 AND t.learner_id=?2 AND t.role='user' AND trim(t.content)<>''
               AND (?3='unknown' OR EXISTS (
                   SELECT 1 FROM json_each(t.evidence) link
                   JOIN events e ON e.event_id=link.value AND e.learner_id=t.learner_id AND e.session_id=t.session_id
                   JOIN education_event_meta m ON m.event_id=e.event_id AND m.learner_id=e.learner_id AND m.session_id=e.session_id
                   WHERE m.namespace=?4 AND m.status='active'
                     AND m.kind IN ('learner_statement','learner_answer')
                     AND json_extract(e.content,'$.text')=t.content))
             ORDER BY t.rowid DESC LIMIT 3",
            rusqlite::params![sid, learner_id, kind, store.namespace],
        )?
        .iter()
        .map(|turn| bounded_text(turn, "content", quote_limit))
        .collect::<Vec<_>>();
    let preferences = if kind == "unknown" {
        // Preserve the v1 parent view of previously saved preferences for
        // untyped history. Teaching recall uses its own live-source policy.
        store.rows(
            "SELECT content FROM memories WHERE learner_id=? AND status='active' AND kind='help_preference' AND scope='cross_session_explicit' ORDER BY rowid DESC LIMIT 1",
            [learner_id],
        )?
    } else {
        store.explicit_help_preferences_for_session(sid)?
    };
    let companion_preferences = preferences
        .iter()
        .take(1)
        .map(|memory| bounded_text(memory, "content", PREFERENCE_MAX_CHARS))
        .filter(|content| !content.is_empty())
        .collect::<Vec<_>>();
    let memory_count = store
        .one(
            "SELECT COUNT(*) AS count FROM memories WHERE learner_id=? AND status='active'",
            [learner_id],
        )?
        .and_then(|row| row["count"].as_u64())
        .unwrap_or(0);
    let has_records = activity_finished
        || !title.is_empty()
        || !recent_child_words.is_empty()
        || memory_count > 0;

    Ok(json!({
        "schema_version": 1,
        "child_name": child_name,
        "activity_title": title,
        "activity_finished": activity_finished,
        "recent_child_words": recent_child_words,
        "companion_preferences": companion_preferences,
        "memory_count": memory_count,
        "has_records": has_records,
    }))
}

impl Workstation {
    pub(super) fn parent_digest(&self) -> Result<Value> {
        let current = self.current.lock().unwrap().clone();
        let Some((namespace, session_id)) = current else {
            return Ok(empty_digest());
        };
        let stores = self.stores.lock().unwrap();
        let store = &stores[&namespace];
        let session = store.session(&session_id)?;
        project(store, &session)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_parent_view_uses_the_live_persistent_preference() -> Result<()> {
        let directory = tempfile::tempdir()?;
        let store = Store::open(directory.path().join("parent.db"), "simulator")?;
        let learner = store.create_learner("Synthetic", "zh", "guided")?;
        let lid = s(&learner, "learner_id");
        let first = store.create_session_with_kind(lid, "conversation")?;
        let preference = "以后讲故事时先让我选择角色。";
        store.save_help_preference(lid, s(&first, "session_id"), &json!({
            "request_id":"pick-character","content":preference,"expected_epoch":0,"expected_generation":0
        }))?;
        let story = store.create_session_with_kind(lid, "story")?;
        // Simulate an old unlinked summary with the same kind and scope tag.
        store.db.execute(
            "INSERT INTO memories(memory_id,learner_id,activity_scope,kind,content,source_event_ids,source_type,scope,created_at,updated_at,status,supersedes,epoch)
             VALUES('unlinked',?,'modular_rover','help_preference','没有授权来源','[]','simulated','cross_session_explicit','now','now','active','[]',1)",
            [lid],
        )?;
        let digest = project(&store, &story)?;
        assert_eq!(digest["companion_preferences"], json!([preference]));
        assert_eq!(digest["recent_child_words"], json!([]));
        Ok(())
    }
}
