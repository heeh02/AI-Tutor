//! Independent execution, shown text, student answers and selective withdrawal.
#[path = "support/e13_scene.rs"]
mod scene;
use ai_tutor::store::{
    AnswerRevision, AnswerSourceRef, AnswerSubmissionV2, ConfirmedInputSource,
    ForgetConfirmationIntentV2, HintReceiptRef, SubmissionLookupV2, SubmissionOriginV2, s,
};
use anyhow::{Context, Result};
use scene::{Room, reference};
use serde_json::{Value, json};

fn record<'a>(page: &'a Value, id: &str) -> Result<&'a Value> {
    page["records"]
        .as_array()
        .context("records")?
        .iter()
        .find(|r| r["event_id"] == id)
        .context("active report record")
}
fn answer(
    room: &Room,
    question: &AnswerSourceRef,
    nonce: &str,
    text: &str,
    revision: AnswerRevision,
    hint: Option<HintReceiptRef>,
) -> Result<Value> {
    room.store.commit_answer_submission(
        &AnswerSubmissionV2 {
            schema_version: 2,
            identity: room.identity.clone(),
            client_submission_id: nonce.into(),
            text: text.into(),
            input_origin: SubmissionOriginV2::Typed {},
            question: question.clone(),
            revision,
            hint,
        },
        ConfirmedInputSource::Typed,
    )
}
fn intent(
    room: &Room,
    mode: &str,
    target: &str,
    nonce: &str,
) -> Result<ForgetConfirmationIntentV2> {
    let preview = room
        .store
        .preview_selective_forget(&room.identity.learner_id, mode, target)?;
    Ok(ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: nonce.into(),
        identity: room.identity.clone(),
        mode: mode.into(),
        target_id: target.into(),
        preview_digest: s(&preview, "preview_digest").into(),
    })
}
fn linked_task(room: &mut Room, question: &AnswerSourceRef) -> Result<AnswerSourceRef> {
    let first = room.claim()?;
    let bound = room.store.capture_scene_question(
        &mut room.runtime,
        &mut room.c1,
        &room.request.owner,
        &room.request.task_id,
        question,
        room.at,
    )?;
    let mut unverified = question.clone();
    unverified.event_version += 1;
    assert!(
        room.store
            .capture_scene_question(
                &mut room.runtime,
                &mut room.c1,
                &room.request.owner,
                &room.request.task_id,
                &unverified,
                room.at
            )
            .is_err()
    );
    let state = room.execute_spatial(&first)?;
    if state["status"] != "completed" {
        room.complete_spatial_task()?;
    }
    let source = reference(&room.project()?.context("actual executed task")?);
    room.store.link_scene_question(&bound, &source)?;
    room.store.link_scene_question(&bound, &source)?;
    let mut wrong = source.clone();
    wrong.event_version += 1;
    assert!(room.store.link_scene_question(&bound, &wrong).is_err());
    Ok(source)
}

#[test]
fn one_task_and_repeated_media_acknowledgements_do_not_add_attempts_or_grades() -> Result<()> {
    let mut room = Room::new("simulator", "near", false)?;
    let question = room.question("演示问题的来源。")?;
    let demo = linked_task(&mut room, &question)?;
    let before = room.learner_counts()?;
    assert_eq!(before["counts"]["answers"], 0);
    let wrong = answer(
        &room,
        &question,
        "wrong",
        " 原始答案：蓝色 ",
        AnswerRevision::Initial {},
        None,
    )?;
    let only_answer = room.learner_counts()?;
    let hint = room.store.add_turn(
        &room.identity.session_id,
        "explain-object",
        0,
        "assistant",
        "可见后才归于本题的提示。",
        "generated",
        &[demo.event_id.clone(), s(&wrong, "event_id").into()],
    )?;
    let evidence = room.page()?;
    assert_eq!(
        record(&evidence["demonstrations"], &demo.event_id)?["links"]["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(!evidence.to_string().contains("可见后才归于本题的提示。"));
    room.store
        .acknowledge(&room.identity.session_id, &hint, "speech_started")?;
    assert!(
        !room
            .page()?
            .to_string()
            .contains("可见后才归于本题的提示。")
    );
    for _ in 0..2 {
        room.store
            .acknowledge(&room.identity.session_id, &hint, "shown")?;
    }
    let shown = room.page()?;
    let links = record(&shown["demonstrations"], &demo.event_id)?["links"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!(links[0]["relation"], "question_bound_at_first_step");
    let linked_hint = &links[1];
    assert_eq!(linked_hint["relation"], "co_cited_in_displayed_hint");
    assert_eq!(linked_hint["question"]["event_id"], question.event_id);
    assert_eq!(
        linked_hint["question"]["event_version"],
        question.event_version
    );
    assert_eq!(linked_hint["hint"]["turn_id"], hint);
    assert_eq!(linked_hint["hint"]["source"], "shown_whole_turn");
    assert_eq!(linked_hint["hint"]["text"], "可见后才归于本题的提示。");
    assert!(linked_hint["hint"]["sequence"].is_null());
    assert!(linked_hint["playback"].is_null());
    assert_eq!(
        linked_hint["preceding_answer"]["event_id"],
        wrong["event_id"]
    );
    assert_eq!(room.learner_counts()?, only_answer);
    let revised = answer(
        &room,
        &question,
        "revision",
        " 改答：红色 ",
        AnswerRevision::KnowledgeRevision {
            previous: reference(&wrong),
        },
        Some(HintReceiptRef {
            turn_id: hint,
            generation: 0,
            sequence: None,
        }),
    )?;
    let after = room.page()?;
    let raw = record(&after, s(&wrong, "event_id"))?;
    assert_eq!(raw["assessment"]["status"], "ungraded");
    assert_eq!(raw["event_kind"], "learner_answer");
    let corrected = record(&after, s(&revised, "event_id"))?;
    assert_eq!(
        corrected["evidence_kind"],
        "answer_revised_after_displayed_hint"
    );
    assert_eq!(corrected["assessment"]["status"], "ungraded");
    assert_eq!(
        corrected["answer"]["previous_answer"]["text"],
        " 原始答案：蓝色 "
    );
    assert_eq!(room.learner_counts()?["counts"]["answers"], 2);
    assert_eq!(room.learner_counts()?["counts"]["provider_runs"], 0);
    assert_eq!(room.demo_count()?, 1);
    Ok(())
}

#[test]
fn new_question_same_words_and_another_activity_or_learner_cannot_claim_the_old_demo() -> Result<()>
{
    let mut room = Room::new("simulator", "near", false)?;
    let old = room.question("这是什么颜色？")?;
    let demo = linked_task(&mut room, &old)?;
    let new = room.question("这是什么颜色？")?;
    let other_turn = room.store.add_turn(
        &room.identity.session_id,
        "other-question",
        0,
        "assistant",
        "本题新提示。",
        "generated",
        &[demo.event_id.clone(), new.event_id.clone()],
    )?;
    room.store
        .acknowledge(&room.identity.session_id, &other_turn, "shown")?;
    let page = room.page()?;
    let links = record(&page["demonstrations"], &demo.event_id)?["links"]["items"]
        .as_array()
        .unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0]["question"]["event_id"], old.event_id);
    let another = room
        .store
        .create_learner("E13 other fixture", "zh", "guided")?;
    let another_session = room
        .store
        .create_session_with_kind(s(&another, "learner_id"), "story")?;
    for session in [
        another_session,
        room.store
            .create_session_with_kind(&room.identity.learner_id, "story")?,
    ] {
        let mut id = room.identity.clone();
        id.session_id = s(&session, "session_id").into();
        id.learner_id = s(&session, "learner_id").into();
        id.activity_id = s(&session, "activity_id").into();
        let q = room
            .store
            .record_learning_question(&ai_tutor::store::QuestionIntent {
                identity: id.clone(),
                text: "这是什么颜色？".into(),
            })?;
        let shown = room.store.add_turn(
            &id.session_id,
            &format!("different-{}", id.session_id),
            0,
            "assistant",
            "另一个活动的提示。",
            "generated",
            &[demo.event_id.clone(), s(&q, "event_id").into()],
        )?;
        room.store.acknowledge(&id.session_id, &shown, "shown")?;
        assert_eq!(
            room.store.db.query_row(
                "SELECT COUNT(*) FROM scene_demonstration_links WHERE hint_turn_id=?",
                [shown],
                |r| r.get::<_, i64>(0)
            )?,
            0
        );
    }
    assert!(
        room.project().is_err(),
        "new active session retired the Store scope"
    );
    assert_eq!(room.demo_count()?, 1);
    Ok(())
}

#[test]
fn selective_withdrawal_erases_only_the_registered_links_and_replay_cannot_restore_the_demo()
-> Result<()> {
    let mut room = Room::new("simulator", "near", false)?;
    let question = room.question("旧演示题的可读文字。")?;
    let demo = linked_task(&mut room, &question)?;
    let original = answer(
        &room,
        &question,
        "original",
        " 我独立说的原话。 ",
        AnswerRevision::Initial {},
        None,
    )?;
    let hint = room.store.add_turn(
        &room.identity.session_id,
        "hint",
        0,
        "assistant",
        "仅该演示所支持的提示。",
        "generated",
        &[demo.event_id.clone(), s(&original, "event_id").into()],
    )?;
    let stale = intent(&room, "withdraw_source", &demo.event_id, "before-shown")?;
    room.store
        .acknowledge(&room.identity.session_id, &hint, "shown")?;
    assert!(room.store.commit_forget_confirmation_v2(&stale).is_err());
    let revised = answer(
        &room,
        &question,
        "revised",
        " 我后来的改答。 ",
        AnswerRevision::KnowledgeRevision {
            previous: reference(&original),
        },
        Some(HintReceiptRef {
            turn_id: hint.clone(),
            generation: 0,
            sequence: None,
        }),
    )?;
    let preview = room.store.preview_selective_forget(
        &room.identity.learner_id,
        "withdraw_source",
        &demo.event_id,
    )?;
    assert_eq!(
        preview["impact"]["demonstration_links"]
            .as_array()
            .context("links in consent graph")?
            .len(),
        2
    );
    assert!(
        !preview["impact"]["demonstration_links"]
            .to_string()
            .contains("仅该演示所支持的提示。")
    );
    assert!(
        preview["impact"]["turn_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(hint))
    );
    assert!(
        !preview["impact"]["source_event_ids"]
            .as_array()
            .unwrap()
            .contains(&original["event_id"])
    );
    let confirm = intent(&room, "withdraw_source", &demo.event_id, "agreed")?;
    room.store.commit_forget_confirmation_v2(&confirm)?;
    assert!(room.store.lookup_forget_confirmation_v2(&confirm)?["committed"] == true);
    assert_eq!(room.demo_count()?, 0);
    assert!(room.project()?.is_none());
    assert!(
        room.store
            .source_events(
                &room.identity.learner_id,
                std::slice::from_ref(&demo.event_id)
            )?
            .is_empty()
    );
    let page = room.page()?;
    assert!(record(&page["demonstrations"], &demo.event_id).is_err());
    assert_eq!(
        record(&page, s(&original, "event_id"))?["text"],
        " 我独立说的原话。 "
    );
    let surviving_edit = record(&page, s(&revised, "event_id"))?;
    assert_eq!(surviving_edit["text"], " 我后来的改答。 ");
    assert_eq!(
        surviving_edit["interpretation_status"],
        "dependency_unavailable"
    );
    assert!(!page.to_string().contains("仅该演示所支持的提示。"));
    assert!(
        room.store
            .recent_evidence(&room.identity.session_id)?
            .iter()
            .all(|r| r["event_id"] != demo.event_id)
    );
    assert_eq!(
        room.store
            .lookup_submission(&SubmissionLookupV2 {
                schema_version: 2,
                identity: room.identity.clone(),
                client_submission_id: "original".into()
            })?
            .unwrap()["status"],
        "accepted"
    );
    let db = room.files.path().join("evidence.sqlite3");
    drop(room.store);
    room.store = ai_tutor::store::Store::open(&db, "simulator")?;
    assert_eq!(room.page()?, page);
    assert_eq!(
        room.store.db.query_row(
            "SELECT status FROM education_event_meta WHERE event_id=?",
            [demo.event_id],
            |r| r.get::<_, String>(0)
        )?,
        "invalidated"
    );
    assert_eq!(
        room.store
            .db
            .query_row("SELECT COUNT(*) FROM scene_demonstration_links", [], |r| {
                r.get::<_, i64>(0)
            })?,
        0
    );
    Ok(())
}

#[test]
fn withdrawal_of_question_or_hint_parent_preserves_the_independent_technical_execution()
-> Result<()> {
    let mut room = Room::new("simulator", "near", false)?;
    let question = room.question("Q canary")?;
    let demo = linked_task(&mut room, &question)?;
    let original = answer(
        &room,
        &question,
        "prior",
        " 独立原话 ",
        AnswerRevision::Initial {},
        None,
    )?;
    let auxiliary = room.store.record_education_event(
        &room.identity.learner_id,
        &room.identity.session_id,
        "simulated",
        "observation",
        &json!({"text":"额外提示源"}),
    )?;
    let hint = room.store.add_turn(
        &room.identity.session_id,
        "shared-hint",
        0,
        "assistant",
        "显示提示正文。",
        "generated",
        &[
            demo.event_id.clone(),
            s(&original, "event_id").into(),
            s(&auxiliary, "event_id").into(),
        ],
    )?;
    room.store
        .acknowledge(&room.identity.session_id, &hint, "shown")?;
    let preview = room.store.preview_selective_forget(
        &room.identity.learner_id,
        "withdraw_source",
        s(&auxiliary, "event_id"),
    )?;
    assert_eq!(
        preview["impact"]["demonstration_links"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    room.store.commit_forget_confirmation_v2(&intent(
        &room,
        "withdraw_source",
        s(&auxiliary, "event_id"),
        "hint-parent",
    )?)?;
    let after_hint = room.page()?;
    let links = &record(&after_hint["demonstrations"], &demo.event_id)?["links"]["items"];
    assert_eq!(links.as_array().unwrap().len(), 1);
    assert_eq!(links[0]["relation"], "question_bound_at_first_step");
    assert!(!after_hint.to_string().contains("显示提示正文。"));
    room.store.commit_forget_confirmation_v2(&intent(
        &room,
        "withdraw_source",
        &question.event_id,
        "question-parent",
    )?)?;
    let after_question = room.page()?;
    assert_eq!(
        record(&after_question["demonstrations"], &demo.event_id)?["links"]["items"],
        json!([])
    );
    assert_eq!(
        record(&after_question, s(&original, "event_id"))?["text"],
        " 独立原话 "
    );
    assert!(!after_question.to_string().contains("Q canary"));
    assert_eq!(room.project()?.unwrap()["event_id"], demo.event_id);
    assert_eq!(room.demo_count()?, 1);
    Ok(())
}

#[test]
fn confirmed_tutor_input_binds_the_compact_execution_and_withdrawal_retires_that_request()
-> Result<()> {
    use ai_tutor::{context::build_context, store::TurnSubmissionV2};
    let mut room = Room::new("simulator", "near", false)?;
    room.complete_spatial_task()?;
    let demo = room.project()?.context("Core accepted virtual execution")?;
    let demo_id = s(&demo, "event_id");
    let words = "请继续解释刚才的移动。";
    let input = TurnSubmissionV2 {
        schema_version: 2,
        identity: room.identity.clone(),
        client_submission_id: "ask-about-demonstration".into(),
        text: words.into(),
        input_origin: SubmissionOriginV2::Typed {},
        auto_speak: false,
    };
    let submitted = room
        .store
        .commit_turn_submission(&input, None, ConfirmedInputSource::Typed)?;
    room.identity.generation = submitted["generation"]
        .as_i64()
        .context("accepted input generation")?;
    let lid = &room.identity.learner_id;
    let sid = &room.identity.session_id;
    let rid = s(&submitted, "request_id");
    let learner = room.store.learner(lid)?;
    let context = build_context(
        &room.store,
        &room.store.session(sid)?,
        &learner,
        words,
        s(&submitted, "event_id"),
        &json!({}),
    )?;
    let rows = context["evidence"]
        .as_array()
        .context("prepared evidence")?;
    let index = rows
        .iter()
        .position(|r| r["event_id"] == demo_id)
        .context("last confirmed demonstration in teaching context")?;
    let projected = &rows[index];
    assert_eq!(projected["original_content_included"], false);
    assert_eq!(projected["event_version"], demo["event_version"]);
    assert_eq!(projected["content"]["subject"], "virtual_companion");
    assert_eq!(projected["content"]["target_entity_id"], "red-block");
    assert!(
        projected["content"].get("renderer").is_none()
            && projected["content"].get("steps").is_none()
    );
    assert_eq!(context["current_user_event_id"], submitted["event_id"]);
    let request = json!({"request_id":rid,"learner_id":lid,"session_id":sid,"generation":room.identity.generation,"context":context});
    let raw = room.store.source_events(lid, &[demo_id.into()])?.remove(0);
    let mut unrequested = request.clone();
    unrequested["context"]["evidence"][index]["content"] = raw["content"].clone();
    room.store.start_run(rid, lid, sid, 0)?;
    assert!(room.store.bind_tutor_context(&unrequested).is_err());
    room.store.bind_tutor_context(&request)?;
    room.store.bind_tutor_context(&request)?;
    let binding=room.store.one("SELECT event_version,length(input_digest) AS digest_len FROM tutor_request_context_inputs
        WHERE request_id=? AND input_kind='event' AND input_id=?",rusqlite::params![rid,demo_id])?.context("registered execution source")?;
    assert_eq!(binding["event_version"], demo["event_version"]);
    assert_eq!(binding["digest_len"], 64);
    let preview = room
        .store
        .preview_selective_forget(lid, "withdraw_source", demo_id)?;
    assert!(
        preview["impact"]["request_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["request_id"] == rid
                && row["input_id"] == demo_id
                && row["input_kind"] == "event"
                && row["event_version"] == demo["event_version"])
    );
    room.store.commit_forget_confirmation_v2(&intent(
        &room,
        "withdraw_source",
        demo_id,
        "withdraw-prepared-demo",
    )?)?;
    assert!(room.store.bind_tutor_context(&request).is_err());
    assert!(room.store.start_run(rid, lid, sid, 0).is_err());
    assert_eq!(
        room.store.db.query_row(
            "SELECT COUNT(*) FROM tutor_request_context_inputs WHERE request_id=?",
            [rid],
            |r| r.get::<_, i64>(0)
        )?,
        0
    );
    assert!(room.store.source_events(lid, &[demo_id.into()])?.is_empty());
    let child = room
        .store
        .source_events(lid, &[s(&submitted, "event_id").into()])?;
    assert_eq!(child[0]["content"]["text"], words);
    let mut next_id = room.identity.clone();
    next_id.generation = room.store.session(sid)?["generation"]
        .as_i64()
        .context("post-withdrawal generation")?;
    let followup = TurnSubmissionV2 {
        identity: next_id,
        client_submission_id: "after-withdrawal".into(),
        text: "继续".into(),
        ..input
    };
    let next = room
        .store
        .commit_turn_submission(&followup, None, ConfirmedInputSource::Typed)?;
    let fresh = build_context(
        &room.store,
        &room.store.session(sid)?,
        &learner,
        &followup.text,
        s(&next, "event_id"),
        &json!({}),
    )?;
    assert!(!fresh.to_string().contains(demo_id));
    assert!(!fresh.to_string().contains("red-block"));
    assert_eq!(room.demo_count()?, 0);
    Ok(())
}

#[test]
fn teaching_wave_requires_accepted_input_and_execution_and_withdraws_its_dependencies() -> Result<()>
{
    use ai_tutor::{
        companion::ActivitySceneCreate,
        context::build_context,
        store::{Store, TurnSubmissionV2},
    };
    let mut room = Room::new("simulator", "near", false)?;
    room.complete_spatial_task()?;
    let manual = room
        .project()?
        .context("independent manually started demonstration")?;
    let question = room.question("观察小鱼面对哪一个物体？")?;
    let input = TurnSubmissionV2 {
        schema_version: 2,
        identity: room.identity.clone(),
        client_submission_id: "wave-teaching-source".into(),
        text: "请让小鱼走到红色方块旁，面向它挥手。".into(),
        input_origin: SubmissionOriginV2::Typed {},
        auto_speak: false,
    };
    let receipt = room
        .store
        .commit_turn_submission(&input, None, ConfirmedInputSource::Typed)?;
    let lid = input.identity.learner_id.as_str();
    let sid = input.identity.session_id.as_str();
    let source = s(&receipt, "event_id");
    let rid = s(&receipt, "request_id");
    let ctx = build_context(
        &room.store,
        &room.store.session(sid)?,
        &room.store.learner(lid)?,
        &input.text,
        source,
        &json!({}),
    )?;
    room.store.start_run(rid, lid, sid, 0)?;
    room.store.bind_tutor_context(&json!({"request_id":rid,"learner_id":lid,"session_id":sid,"generation":receipt["generation"],"context":ctx}))?;
    let mut room = room.remount("product_room", false)?;
    room.runtime.cancel(
        &room.request.owner,
        &room.request.task_id,
        &mut room.c1,
        room.at,
    )?;
    let mut wire = room.request.owner.as_value();
    wire["activity_intent"] = json!({"schema_version":"companion_activity_scene_intent_v1","opportunity_id":rid,
        "source":{"client_submission_id":input.client_submission_id,"original_generation":input.identity.generation},
        "expected_target":{"entity_id":"red-block","revision":1},
        "proposal":{"schema_version":"companion_scene_proposal_v1","skill":"approach_face_wave","target":{"entity_id":"red-block"},
            "budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}}});
    let activity = ActivitySceneCreate::from_wire(&wire)?;
    let owner = room.request.owner.clone();
    let tid = activity.task_id();
    let mut forged = wire.clone();
    forged["activity_intent"]["opportunity_id"] = json!("wrong-teaching-request");
    forged["activity_intent"]["proposal"]["skill"] = json!("approach_face");
    let foreign = ActivitySceneCreate::from_wire(&forged)?;
    room.request.task_id = foreign.task_id();
    room.runtime
        .create_activity(&foreign, &mut room.c1, room.at)?;
    let fake_grant = room.claim()?;
    assert!(
        room.store
            .bind_teaching_scene_step(
                &mut room.runtime,
                &mut room.c1,
                &owner,
                &foreign.task_id(),
                room.at
            )
            .is_err()
    );
    if room.execute_spatial(&fake_grant)?["status"] != "completed" {
        room.complete_spatial_task()?;
    }
    assert!(!matches!(room.project(), Ok(Some(_))));
    room.request.task_id = tid.clone();
    room.runtime
        .create_activity(&activity, &mut room.c1, room.at)?;
    assert!(room.project()?.is_none());
    let mut wave = None;
    for _ in 0..16 {
        let grant = room.claim()?;
        room.store.bind_teaching_scene_step(
            &mut room.runtime,
            &mut room.c1,
            &owner,
            &tid,
            room.at,
        )?;
        room.store.bind_teaching_scene_step(
            &mut room.runtime,
            &mut room.c1,
            &owner,
            &tid,
            room.at,
        )?;
        assert!(room.project()?.is_none());
        if grant["step"]["kind"] == "wave" {
            wave = Some(grant);
            break;
        }
        room.execute_spatial(&grant)?;
    }
    let grant = wave.context("actual C1 wave grant")?;
    let step = s(&grant["step"], "step_id");
    let execution = room.start_wave(&grant)?;
    room.complete_c1(
        &execution,
        grant["step"]["skill"]["duration_ms"].as_u64().unwrap(),
    )?;
    assert!(room.finish(step).is_err());
    assert!(room.project()?.is_none());
    room.observe_wave_end()?;
    room.finish(step)?;
    let early = intent(
        &room,
        "withdraw_source",
        source,
        "stale-preview-before-publication",
    )?;
    let mut other = owner.clone();
    other.activity_id = "another-activity".into();
    assert!(
        room.store
            .project_scene_demonstration(&mut room.runtime, &mut room.c1, &other, &tid, room.at)
            .is_err()
    );
    let demo = room
        .project()?
        .context("verified A/C1 teaching demonstration")?;
    assert!(room.store.commit_forget_confirmation_v2(&early).is_err());
    assert_eq!(room.project()?.as_ref(), Some(&demo));
    another_renderer_cannot_adopt_the_teaching_opportunity(&room, &wire)?;
    let eid = s(&demo, "event_id");
    let raw = room.store.source_events(lid, &[eid.into()])?.remove(0);
    assert_eq!(
        raw["content"]["teaching_origin"],
        json!({"request_id":rid,"event_id":source,"event_version":receipt["event_version"]})
    );
    let reports = room.page()?;
    let links = &record(&reports["demonstrations"], eid)?["links"]["items"];
    assert_eq!(links[0]["question"]["event_id"], question.event_id);
    assert_eq!(room.demo_count()?, 2);
    let hint = room.store.add_turn(
        sid,
        "wave-dependent-hint",
        room.identity.generation,
        "assistant",
        "看它面对的物体。",
        "generated",
        &[eid.into()],
    )?;
    room.store.acknowledge(sid, &hint, "shown")?;
    let later = TurnSubmissionV2 {
        identity: room.identity.clone(),
        client_submission_id: "after-the-wave".into(),
        text: "把刚才的步骤解释一遍。".into(),
        ..input.clone()
    };
    let later_receipt =
        room.store
            .commit_turn_submission(&later, None, ConfirmedInputSource::Typed)?;
    room.identity.generation = later_receipt["generation"].as_i64().unwrap();
    let after_id = s(&later_receipt, "request_id");
    let after_source = s(&later_receipt, "event_id");
    let ctx = build_context(
        &room.store,
        &room.store.session(sid)?,
        &room.store.learner(lid)?,
        &later.text,
        after_source,
        &json!({}),
    )?;
    room.store.start_run(after_id, lid, sid, 0)?;
    room.store.bind_tutor_context(&json!({"request_id":after_id,"learner_id":lid,"session_id":sid,"generation":room.identity.generation,"context":ctx}))?;
    let preview = room
        .store
        .preview_selective_forget(lid, "withdraw_source", source)?;
    assert_eq!(preview["impact"]["source_event_ids"], json!([source]));
    let derived = &preview["impact"]["teaching_demonstrations"];
    assert_eq!(derived.as_array().unwrap().len(), 1);
    assert_eq!(derived[0]["event_id"], eid);
    assert!(
        preview["impact"]["turn_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(hint))
    );
    assert!(
        preview["impact"]["request_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["request_id"] == after_id
                && r["input_kind"] == "event"
                && r["input_id"] == eid)
    );
    assert!(
        preview["impact"]["teaching_outbox"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["request_id"] == after_id)
    );
    let confirmation = intent(&room, "withdraw_source", source, "remove-origin-and-wave")?;
    let result = room.store.commit_forget_confirmation_v2(&confirmation)?;
    assert_eq!(result["impact"]["teaching_demonstrations"], *derived);
    assert_eq!(room.demo_count()?, 1);
    assert!(!matches!(room.project(), Ok(Some(_))));
    assert!(
        room.store
            .source_events(lid, &[source.into(), eid.into()])?
            .is_empty()
    );
    let survivor = room.store.source_events(
        lid,
        &[
            s(&manual, "event_id").into(),
            question.event_id,
            after_source.into(),
        ],
    )?;
    assert_eq!(survivor.len(), 3);
    let reopened = Store::open(room.files.path().join("evidence.sqlite3"), "simulator")?;
    assert!(reopened.source_events(lid, &[eid.into()])?.is_empty());
    Ok(())
}

fn another_renderer_cannot_adopt_the_teaching_opportunity(room: &Room, wire: &Value) -> Result<()> {
    use ai_tutor::companion::{
        ActivitySceneCreate, MOTION_CONTRACT_VERSION, MotionExecutionKernel, SceneRuntime,
    };
    let identity = &room.request.owner.identity;
    let mut c1 = MotionExecutionKernel::default();
    let mut scenes = SceneRuntime::default();
    let registered = c1.register(identity,&json!({
        "contract_version":MOTION_CONTRACT_VERSION,"expected_identity":identity.as_value(),
        "renderer_instance_id":"second-renderer","rig":{"rig_id":"xiaoyu_lite","rig_version":"wave_stay_v1","named_actions":["wave"]}
    }),room.at)?;
    let mut request = wire.clone();
    request["renderer"] = registered["renderer"].clone();
    let intent = ActivitySceneCreate::from_wire(&request)?;
    let owner = &intent.owner;
    let task = intent.task_id();
    scenes.bind(owner, None, &mut c1, room.at)?;
    scenes.observe(owner, room.snapshot.clone(), &mut c1, room.at)?;
    scenes.create_activity(&intent, &mut c1, room.at)?;
    scenes.claim(
        owner,
        &task,
        &mut c1,
        "second-renderer-world",
        "lite_motion_v1",
        room.at,
    )?;
    let error = room
        .store
        .bind_teaching_scene_step(&mut scenes, &mut c1, owner, &task, room.at)
        .unwrap_err();
    assert_eq!(error.to_string(), "demonstration_owner_changed");
    Ok(())
}
