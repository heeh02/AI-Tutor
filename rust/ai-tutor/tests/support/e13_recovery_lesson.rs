use ai_tutor::store::{AnswerIdentity, Store, s};
use anyhow::Result;
use rusqlite::{Connection, OpenFlags};
use std::path::Path;

pub fn learner_and_activity(store: &Store) -> Result<AnswerIdentity> {
    let learner = store.create_learner("E13 synthetic", "zh", "guided")?;
    let session = store.create_session_with_kind(s(&learner, "learner_id"), "story")?;
    Ok(AnswerIdentity {
        namespace: store.namespace.clone(),
        learner_id: s(&learner, "learner_id").to_owned(),
        learner_epoch: learner["epoch"].as_i64().unwrap(),
        session_id: s(&session, "session_id").to_owned(),
        activity_id: s(&session, "activity_id").to_owned(),
        generation: session["generation"].as_i64().unwrap(),
    })
}

pub fn observer(path: &Path) -> Result<Connection> {
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?)
}
