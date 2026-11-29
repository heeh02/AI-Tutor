use super::*;

const CHILD_NAME_MAX_CHARS: usize = 48;
const ACTIVITY_TITLE_MAX_CHARS: usize = 240;
const CHILD_WORDS_MAX_CHARS: usize = 500;
const PREFERENCE_MAX_CHARS: usize = 500;

fn bounded_text(value: &Value, key: &str, max_chars: usize) -> String {
    s(value, key).chars().take(max_chars).collect()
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
    let learner = store.learner(learner_id)?;
    let child_name = bounded_text(&learner, "name", CHILD_NAME_MAX_CHARS);
    let has_activity =
        !bounded_text(&session["state"], "goal", ACTIVITY_TITLE_MAX_CHARS).is_empty();
    let activity_finished = s(session, "status") == "finished";
    let recent_child_words = store
        .rows(
            "SELECT content FROM turns WHERE session_id=? AND learner_id=? AND role='user' AND trim(content)<>'' ORDER BY rowid DESC LIMIT 3",
            rusqlite::params![s(session, "session_id"), learner_id],
        )?
        .iter()
        .map(|turn| bounded_text(turn, "content", CHILD_WORDS_MAX_CHARS))
        .collect::<Vec<_>>();
    let companion_preferences = store
        .rows(
            "SELECT content FROM memories WHERE learner_id=? AND status='active' AND kind='help_preference' AND scope='cross_session_explicit' ORDER BY rowid DESC LIMIT 1",
            [learner_id],
        )?
        .iter()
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
    let has_records =
        activity_finished || has_activity || !recent_child_words.is_empty() || memory_count > 0;

    Ok(json!({
        "schema_version": 1,
        "child_name": child_name,
        "activity_title": if has_activity { "陪伴时光" } else { "" },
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
