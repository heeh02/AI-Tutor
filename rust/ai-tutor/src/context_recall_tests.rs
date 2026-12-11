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
fn sourced_recall_respects_the_selected_language_and_keeps_names_verbatim() {
    let mut request = json!({"request_id":"recall","context":{
        "language":"en-US","user_input":"之前的作品叫什么名字？","current_user_event_id":"question",
        "evidence":[{"event_id":"question","session_relation":"current","event_status":"active"},
            {"event_id":"name","event_version":1,"event_kind":"learner_statement","event_status":"active",
             "session_id":"earlier","ancestor_depth":1,"session_relation":"selected_ancestor"}],
        "activity_recall":[{"kind":"project","subject":"project","name":"彩虹桥","source_event_id":"name",
            "source_version":1,"session_id":"earlier","ancestor_depth":1}]
    }});
    let answer = verified_recall_answer(&request).unwrap();
    assert_eq!(answer["reply_text"], "You called your work “彩虹桥”.");
    assert!(selected_recall_prompt(&request["context"]).unwrap().starts_with("Activity records"));
    assert!(!supported_recall_wording(&request, &json!({"reply_text":"作品叫彩虹桥。"}), &answer));

    request["context"]["language"] = json!("zh-CN");
    request["context"]["user_input"] = json!("What was our project called last time?");
    let answer = verified_recall_answer(&request).unwrap();
    assert_eq!(answer["reply_text"], "你当时给作品取的名字是“彩虹桥”。");
    assert!(selected_recall_prompt(&request["context"]).unwrap().starts_with("回答回忆问题时"));
    assert!(!supported_recall_wording(&request, &json!({"reply_text":"You named it 彩虹桥."}), &answer));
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
fn held_out_renames_bind_the_original_typed_object_and_never_convert_a_setting_into_a_title()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("held-out.sqlite3"), "simulator")?;
    let learner = store.create_learner("Independent cases", "zh", "guided")?;
    let lid = s(&learner, "learner_id");
    let session = store.create_session_with_kind(lid, "story")?;
    let first = s(&session, "session_id");
    let old = input(&store, lid, first, "first-name", "我的作品叫雾灯。")?;
    let sid = resume(&store, lid, first, "continue-fresh")?;
    input(
        &store,
        lid,
        &sid,
        "not-this",
        "如果不是雾灯，是石窗，会不会更好？",
    )?;
    input(
        &store,
        lid,
        &sid,
        "another-object",
        "那个公园不是雾灯，是铁塔。",
    )?;
    let changed = input(&store, lid, &sid, "rename", "不是雾灯，是风铃船。")?;
    input(
        &store,
        lid,
        &sid,
        "work",
        "我刚才折了两片帆。下一步我打算画轮廓。",
    )?;
    let question = "上次作品叫什么？我们做了什么，还有什么没做？";
    let now = input(&store, lid, &sid, "ask-verified", question)?;
    let build = || -> Result<Value> {
        Ok(
            json!({"request_id":"ask-verified","learner_id":lid,"session_id":sid,"generation":store.session(&sid)?["generation"],
        "context":build_context(&store,&store.session(&sid)?,&learner,question,s(&now,"event_id"),&json!({}))?}),
        )
    };
    let request = build()?;
    let row = &request["context"]["activity_recall"][0];
    assert_eq!(row["name"], "风铃船");
    assert_eq!(row["name_lineage"][0]["event_id"], old["event_id"]);
    assert_eq!(row["source_event_id"], changed["event_id"]);
    let reply = verified_recall_answer(&request).context("historical fact query")?;
    assert!(
        s(&reply, "reply_text").contains("折了两片帆")
            && s(&reply, "reply_text").contains("画轮廓")
    );
    assert!(!s(&reply, "reply_text").contains("铁塔"));
    assert!(
        reply["used_evidence_ids"]
            .as_array()
            .unwrap()
            .contains(&changed["event_id"])
    );
    store.start_run("ask-verified", lid, &sid, 0)?;
    store.bind_tutor_context(&request)?;
    let preview = store.preview_selective_forget(lid, "withdraw_source", s(&old, "event_id"))?;
    assert!(
        preview["impact"]["request_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|i| i["request_id"] == "ask-verified" && i["input_id"] == old["event_id"])
    );
    store.commit_selective_forget(
        lid,
        "withdraw_source",
        s(&old, "event_id"),
        preview["learner_epoch"].as_i64().unwrap(),
        s(&preview, "preview_digest"),
    )?;
    let revised = verified_recall_answer(&build()?).unwrap();
    assert!(s(&revised, "reply_text").contains("不能确认正式的作品名"));
    assert!(!s(&revised, "reply_text").contains("风铃船"));
    for ordinary in [
        "上次画了轮廓，今天请帮我设计另一个图案。",
        "我想给人物起个名，你能给我点灵感吗？",
        "上次听过这个故事，我今天想休息。",
        "I remember our story. Can you help me build a new board?",
    ] {
        let mut req = request.clone();
        req["context"]["user_input"] = json!(ordinary);
        assert!(verified_recall_answer(&req).is_none(), "{ordinary}");
    }
    Ok(())
}

#[test]
fn held_out_english_contrast_and_chinese_particles_preserve_the_confirmed_title() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let store = Store::open(dir.path().join("names.sqlite3"), "simulator")?;
    let l = store.create_learner("Natural speech", "en", "guided")?;
    let lid = s(&l, "learner_id");
    for (i, (start, correction, expected)) in [
        (
            "I named my project Amber Bell.",
            "It’s called Tin Bird, not Amber Bell. Please continue.",
            "Tin Bird",
        ),
        (
            "我的作品叫细雨。",
            "作品现在改叫木笛了——我再去看看。",
            "木笛",
        ),
        (
            "我的作品叫晚霞。",
            "那片云不是晚霞，是海浪。我的作品没改名。",
            "晚霞",
        ),
        ("我想叫它石子。", "作品改名为《山上的知了》。", "山上的知了"),
        (
            "Our story is called Meadow Bell.",
            "Maybe it’s called Blue Stone, not Meadow Bell?",
            "Meadow Bell",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let session = store.create_session_with_kind(lid, "story")?;
        let sid = s(&session, "session_id");
        input(&store, lid, sid, &format!("start-{i}"), start)?;
        input(&store, lid, sid, &format!("correct-{i}"), correction)?;
        let question = "What was our project called last time?";
        let event = input(&store, lid, sid, &format!("new-input-{i}"), question)?;
        let ctx = build_context(
            &store,
            &store.session(sid)?,
            &l,
            question,
            s(&event, "event_id"),
            &json!({}),
        )?;
        let answer =
            verified_recall_answer(&json!({"request_id":"held-out","context":ctx})).unwrap();
        assert!(
            s(&answer, "reply_text").contains(expected),
            "{i} {}",
            answer["reply_text"]
        );
    }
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
        let depths = store.selected_session_depths(sid)?;
        let mut ctx = json!({"user_input":child["content"]["text"],"current_user_event_id":eid,"evidence":[source(&child,None,false,&depths)]});
        add_activity_recall(&store, &mut ctx, lid, eid, &depths)?;
        let card = selected_recall_prompt(&ctx);
        let approved = verified_recall_answer(&json!({"request_id":"frozen-probe","context":ctx}));
        results.push(json!({"scene":m["scene"],"phase":m["phase"],"recall":ctx["activity_recall"],"card":card,"sourced_answer":approved}));
    }
    fs::write(
        qa.join("offline-recall.json"),
        serde_json::to_vec_pretty(&results)?,
    )?;
    Ok(())
}
