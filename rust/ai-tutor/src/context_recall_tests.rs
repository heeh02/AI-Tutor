use super::*;
use crate::store::ConfirmedInputSource;
use anyhow::Context;

fn input(store: &Store, lid: &str, sid: &str, rid: &str, words: &str) -> Result<Value> {
    store.record_confirmed_learner_input(
        lid,
        sid,
        store.session(sid)?["generation"].as_i64().unwrap(),
        rid,
        words,
        ConfirmedInputSource::Typed,
    )
}
fn resume(store: &Store, lid: &str, sid: &str, nonce: &str) -> Result<String> {
    store.consolidate_and_finish(sid)?;
    let generation = store.session(sid)?["generation"].as_i64().unwrap();
    let cancelled = store.bump(sid, "idle")?;
    Ok(s(
        &store.continue_finished_session(lid, sid, nonce, sid, generation, cancelled)?["session"],
        "session_id",
    )
    .into())
}

#[test]
fn latest_active_declaration_follows_only_the_selected_chain_and_registers_the_sources()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    assert!(selected_recall_prompt(&json!({"user_input":"作品名字就叫彩虹桥！"})).is_none());
    let store = Store::open(dir.path().join("recall.sqlite3"), "simulator")?;
    let learner = store.create_learner("first", "zh", "guided")?;
    let lid = s(&learner, "learner_id");
    let first = store.create_session_with_kind(lid, "story")?;
    let first_sid = s(&first, "session_id");
    let first_name = input(&store, lid, first_sid, "name1", "这个作品就叫花纹桥。")?;
    input(
        &store,
        lid,
        first_sid,
        "did",
        "我刚才折了纸，下一步我打算放一颗棋子。",
    )?;
    let second = resume(&store, lid, first_sid, "resume-one")?;
    let replacement = input(&store, lid, &second, "name2", "作品改名为彩虹桥。")?;
    let third = resume(&store, lid, &second, "resume-two")?;
    let question = "上次作品叫什么，做到哪了？";
    let latest = input(&store, lid, &third, "ask", question)?;
    let ctx = || {
        build_context(
            &store,
            &store.session(&third)?,
            &learner,
            question,
            s(&latest, "event_id"),
            &json!({}),
        )
    };
    let built = ctx()?;
    let facts = &built["activity_recall"];
    assert_eq!(facts[0]["name"], "彩虹桥");
    assert_eq!(facts[0]["source_event_id"], replacement["event_id"]);
    assert_eq!(facts[0]["ancestor_depth"], 1);
    assert_eq!(facts[1]["ancestor_depth"], 2);
    assert!(s(&facts[1], "detail").contains("折了纸"));
    assert!(s(&facts[2], "detail").contains("棋子"));
    let prompt = selected_recall_prompt(&built).unwrap();
    assert!(prompt.contains("彩虹桥") && !prompt.contains("花纹桥"));
    let request = json!({"request_id":"ask","learner_id":lid,"session_id":third,"generation":store.session(&third)?["generation"],"context":built});
    store.start_run("ask", lid, &third, 0)?;
    let mut fabricated = request.clone();
    fabricated["context"]["activity_recall"][0]["name"] = json!("invented");
    assert!(store.bind_tutor_context(&fabricated).is_err());
    store.bind_tutor_context(&request)?;
    let removal =
        store.preview_selective_forget(lid, "withdraw_source", s(&replacement, "event_id"))?;
    assert!(
        removal["impact"]["request_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["request_id"] == "ask" && r["input_id"] == replacement["event_id"])
    );
    store.commit_selective_forget(
        lid,
        "withdraw_source",
        s(&replacement, "event_id"),
        removal["learner_epoch"].as_i64().unwrap(),
        s(&removal, "preview_digest"),
    )?;
    let recovered = ctx()?;
    assert_eq!(recovered["activity_recall"][0]["name"], "花纹桥");
    assert_eq!(recovered["activity_recall"][0]["ancestor_depth"], 2);
    store.db.execute(
        "UPDATE education_event_meta SET version=version+1 WHERE event_id=?",
        [s(&first_name, "event_id")],
    )?;
    assert!(!selected_recall_prompt(&ctx()?).unwrap().contains("花纹桥"));
    for who in [&learner, &store.create_learner("second", "zh", "guided")?] {
        let uid = s(who, "learner_id");
        let fresh = store.create_session_with_kind(uid, "story")?;
        let sid = s(&fresh, "session_id");
        let q = input(&store, uid, sid, &format!("new-{sid}"), question)?;
        let fresh = build_context(&store, &fresh, who, question, s(&q, "event_id"), &json!({}))?;
        assert!(fresh["activity_recall"].is_null());
        assert!(!selected_recall_prompt(&fresh).unwrap().contains("棋子"));
    }
    Ok(())
}

#[test]
fn recall_stops_at_the_time_turn_and_ancestry_limits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("limits.sqlite3"), "simulator")?;
    let learner = store.create_learner("bounded", "en", "guided")?;
    let lid = s(&learner, "learner_id");
    let one = store.create_session_with_kind(lid, "story")?;
    let mut sid = s(&one, "session_id").to_owned();
    let old = input(&store, lid, &sid, "old", "Our story is called Silver Star.")?;
    let ask = input(&store, lid, &sid, "today", "What was its name?")?;
    let includes = |sid: &str, eid: &str| -> Result<bool> {
        Ok(store
            .selected_recall_items(lid, eid, &store.selected_session_depths(sid)?)?
            .iter()
            .any(|r| r["kind"] == "project"))
    };
    let eid = s(&old, "event_id");
    let when = store
        .one("SELECT created_at FROM events WHERE event_id=?", [eid])?
        .unwrap();
    store.db.execute(
        "UPDATE events SET created_at='2000-01-01T00:00:00Z' WHERE event_id=?",
        [eid],
    )?;
    assert!(!includes(&sid, s(&ask, "event_id"))?);
    store.db.execute(
        "UPDATE events SET created_at=? WHERE event_id=?",
        rusqlite::params![s(&when, "created_at"), eid],
    )?;
    for depth in 1..=5 {
        sid = resume(&store, lid, &sid, &format!("to-{depth}"))?;
        let q = input(
            &store,
            lid,
            &sid,
            &format!("q-{depth}"),
            "What did we do last time?",
        )?;
        assert_eq!(includes(&sid, s(&q, "event_id"))?, depth <= 4);
    }
    input(
        &store,
        lid,
        &sid,
        "new-title",
        "Our story is called Meadow.",
    )?;
    let mut last = Value::Null;
    for i in 0..33 {
        last = input(&store, lid, &sid, &format!("plain-{i}"), "Hello")?;
    }
    assert!(!includes(&sid, s(&last, "event_id"))?);
    Ok(())
}

#[test]
#[ignore = "reads a frozen synthetic simulator backup and an ID-only blind probe manifest"]
fn replay_frozen_activity_recall_probes() -> Result<()> {
    use std::{fs, path::PathBuf};
    let qa = PathBuf::from(std::env::var("AI_TUTOR_FROZEN_RECALL_DIR")?);
    let scratch = tempfile::tempdir()?;
    let copy = scratch.path().join("sim.sqlite3");
    fs::copy(qa.join("frozen.sqlite3"), &copy)?;
    let store = Store::open(copy, "simulator")?;
    let manifest: Vec<Value> = serde_json::from_slice(&fs::read(qa.join("manifest.json"))?)?;
    let mut results = Vec::new();
    for m in manifest {
        let lid = s(&m, "learner_id");
        let sid = s(&m, "session_id");
        let eid = s(&m, "event_id");
        let child = store
            .source_events(lid, &[eid.into()])?
            .pop()
            .context("frozen original input")?;
        ensure!(
            lid.starts_with("sim_")
                && child["session_id"] == sid
                && child["event_kind"] == "learner_statement"
        );
        let mut ctx = json!({"user_input":child["content"]["text"],"evidence":[]});
        add_activity_recall(
            &store,
            &mut ctx,
            lid,
            eid,
            &store.selected_session_depths(sid)?,
        )?;
        let card = selected_recall_prompt(&ctx);
        results.push(json!({"scene":m["scene"],"phase":m["phase"],"recall":ctx["activity_recall"],"card":card}));
    }
    fs::write(
        qa.join("offline-recall.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    Ok(())
}
