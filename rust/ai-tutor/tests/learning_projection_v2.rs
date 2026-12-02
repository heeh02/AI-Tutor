//! Parent learning-history projection over real SQLite and scripted evidence.
use ai_tutor::{
    context::build_context,
    store::{
        AnswerIdentity, AnswerRevision, AnswerSourceRef, AnswerSubmissionV2, ConfirmedInputSource,
        HintReceiptRef, LearningEvidenceQueryV2, QuestionIntent, Store, SubmissionOriginV2, s,
    },
};
use anyhow::{Context, Result};
use rusqlite::params;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

fn reference(row: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(row, "event_id").into(),
        event_version: row["event_version"].as_i64().unwrap(),
    }
}

struct Lesson {
    _dir: tempfile::TempDir,
    store: Store,
    id: AnswerIdentity,
}
impl Lesson {
    fn new(namespace: &str) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let store = Store::open(dir.path().join("parent.sqlite3"), namespace)?;
        let learner = store.create_learner("Projection fixture", "zh", "guided")?;
        let session = store.create_session_with_kind(s(&learner, "learner_id"), "story")?;
        let id = AnswerIdentity {
            namespace: namespace.into(),
            learner_id: s(&learner, "learner_id").into(),
            session_id: s(&session, "session_id").into(),
            activity_id: s(&session, "activity_id").into(),
            generation: 0,
            learner_epoch: 0,
        };
        Ok(Self {
            _dir: dir,
            store,
            id,
        })
    }
    fn page(&self) -> Result<Value> {
        page(&self.store, &self.id, None, 32)
    }
    fn source(&self, kind: &str, content: Value) -> Result<Value> {
        self.store.record_education_event(
            &self.id.learner_id,
            &self.id.session_id,
            "learner_report",
            kind,
            &content,
        )
    }
    fn question(&self, text: &str) -> Result<AnswerSourceRef> {
        Ok(reference(&self.store.record_learning_question(
            &QuestionIntent {
                identity: self.id.clone(),
                text: text.into(),
            },
        )?))
    }
    fn answer(&self, question: &AnswerSourceRef, nonce: &str, words: &str) -> AnswerSubmissionV2 {
        AnswerSubmissionV2 {
            schema_version: 2,
            identity: self.id.clone(),
            client_submission_id: nonce.into(),
            text: words.into(),
            input_origin: SubmissionOriginV2::Typed {},
            question: question.clone(),
            revision: AnswerRevision::Initial {},
            hint: None,
        }
    }
    fn withdraw(&self, eid: &str) -> Result<()> {
        let preview =
            self.store
                .preview_selective_forget(&self.id.learner_id, "withdraw_source", eid)?;
        self.store.commit_selective_forget(
            &self.id.learner_id,
            "withdraw_source",
            eid,
            self.id.learner_epoch,
            s(&preview, "preview_digest"),
        )?;
        Ok(())
    }
}
fn page(
    store: &Store,
    identity: &AnswerIdentity,
    before: Option<i64>,
    limit: u32,
) -> Result<Value> {
    store.learning_evidence_page(&LearningEvidenceQueryV2 {
        schema_version: 2,
        identity: identity.clone(),
        before,
        limit,
    })
}
fn record<'a>(page: &'a Value, id: &str) -> Result<&'a Value> {
    page["records"]
        .as_array()
        .context("records list")?
        .iter()
        .find(|r| r["event_id"] == id)
        .context("event in projection")
}

struct RecordedAnswers {
    question_id: String,
    original_id: String,
    revised_id: String,
    transcript_correction_id: String,
}

fn record_and_check_answer_sequence(lesson: &Lesson) -> Result<RecordedAnswers> {
    let empty = lesson.page()?;
    assert_eq!(empty["records"], json!([]));
    assert_eq!(empty["ability_assessment"], "not_inferred");
    let preference = lesson.source("learner_statement", json!({"text":" 我喜欢鲸鱼的故事。 "}))?;
    assert_eq!(
        lesson.page()?["records"][0]["evidence_kind"],
        "child_report"
    );
    let question = lesson.question("家长题目：一半加三分之一？")?;
    let wrong = lesson.store.commit_answer_submission(
        &lesson.answer(&question, "original", " 2/5 "),
        ConfirmedInputSource::Typed,
    )?;
    let hint_id = lesson.store.add_turn(
        &lesson.id.session_id,
        "hint-reply",
        0,
        "assistant",
        "可见提示：先通分。",
        "generated",
        &[s(&wrong, "event_id").into()],
    )?;
    let initial = lesson.page()?;
    let first = record(&initial, s(&wrong, "event_id"))?;
    assert_eq!(first["evidence_kind"], "direct_answer");
    assert_eq!(first["support_level"], "unknown");
    assert_eq!(
        first["assessment"],
        json!({"status":"ungraded","grading_source":null})
    );
    assert_eq!(
        initial["help_evidence_gap"],
        "unknown_does_not_mean_independent"
    );
    assert!(!initial.to_string().contains("可见提示"));
    lesson
        .store
        .acknowledge(&lesson.id.session_id, &hint_id, "shown")?;
    let mut revised = lesson.answer(&question, "knowledge", "5/6");
    revised.revision = AnswerRevision::KnowledgeRevision {
        previous: reference(&wrong),
    };
    revised.hint = Some(HintReceiptRef {
        turn_id: hint_id.clone(),
        generation: 0,
        sequence: None,
    });
    let right = lesson
        .store
        .commit_answer_submission(&revised, ConfirmedInputSource::Typed)?;

    let second = lesson.question("语音题目：动物叫什么？")?;
    let mut spoken = lesson.answer(&second, "spoken", " 蓝进 ");
    spoken.input_origin = SubmissionOriginV2::ConfirmedTranscript {
        receipt_id: "server-fixture-receipt".into(),
    };
    let voice = lesson.store.commit_answer_submission(
        &spoken,
        ConfirmedInputSource::AsrConfirmed {
            transcript: "raw-ASR-fault-canary".into(),
        },
    )?;
    let mut corrected = lesson.answer(&second, "transcript", " 蓝鲸 🐋 \n");
    corrected.input_origin = SubmissionOriginV2::ReviewedText {};
    corrected.revision = AnswerRevision::TranscriptCorrection {
        previous: reference(&voice),
    };
    let edit = lesson
        .store
        .commit_answer_submission(&corrected, ConfirmedInputSource::ReviewedText)?;
    let current = lesson.page()?;
    assert_eq!(current["ability_assessment"], "not_inferred");
    assert_eq!(
        record(&current, s(&preference, "event_id"))?["text"],
        " 我喜欢鲸鱼的故事。 "
    );
    assert_eq!(record(&current, s(&wrong, "event_id"))?["text"], " 2/5 ");
    let revised = record(&current, s(&right, "event_id"))?;
    assert_eq!(
        revised["evidence_kind"],
        "answer_revised_after_displayed_hint"
    );
    assert_eq!(revised["support_level"], "hinted");
    assert_eq!(revised["answer"]["previous_answer"]["text"], " 2/5 ");
    assert_eq!(
        revised["answer"]["previous_answer"]["event_id"],
        wrong["event_id"]
    );
    assert_eq!(revised["answer"]["hint"]["turn_id"], hint_id);
    assert_eq!(revised["answer"]["hint"]["delivery"], "shown");
    assert_eq!(revised["answer"]["hint"]["text"], "可见提示：先通分。");
    assert_eq!(revised["assessment"]["status"], "ungraded");
    let correction = record(&current, s(&edit, "event_id"))?;
    assert_eq!(correction["evidence_kind"], "transcript_correction");
    assert_eq!(correction["text"], " 蓝鲸 🐋 \n");
    assert_eq!(
        correction["answer"]["previous_answer"]["event_id"],
        voice["event_id"]
    );
    assert_eq!(correction["support_level"], "unknown");
    assert!(!current.to_string().contains("raw-ASR-fault-canary"));

    Ok(RecordedAnswers {
        question_id: question.event_id,
        original_id: s(&wrong, "event_id").into(),
        revised_id: s(&right, "event_id").into(),
        transcript_correction_id: s(&edit, "event_id").into(),
    })
}

#[test]
fn raw_answers_hint_revisions_and_transcript_edits_keep_distinct_evidence() -> Result<()> {
    let lesson = Lesson::new("real")?;
    let sequence = record_and_check_answer_sequence(&lesson)?;
    lesson.withdraw(&sequence.question_id)?;
    let after = lesson.page()?;
    for eid in [&sequence.original_id, &sequence.revised_id] {
        let survivor = record(&after, eid)?;
        assert_eq!(survivor["evidence_kind"], "answer_with_unavailable_context");
        assert_eq!(survivor["interpretation_status"], "dependency_unavailable");
        assert_eq!(survivor["support_level"], "unknown");
        assert!(survivor["answer"].is_null());
    }
    assert!(!after.to_string().contains("家长题目"));
    assert!(!after.to_string().contains("可见提示"));
    assert_eq!(
        record(&after, &sequence.transcript_correction_id)?["evidence_kind"],
        "transcript_correction"
    );
    lesson.withdraw(&sequence.original_id)?;
    assert!(!lesson.page()?.to_string().contains(" 2/5 "));
    Ok(())
}

#[test]
fn real_history_excludes_marked_and_invalid_sources_and_labels_legacy_records_conservatively()
-> Result<()> {
    let mut lesson = Lesson::new("real")?;
    let old = lesson.store.event(
        &lesson.id.learner_id,
        &lesson.id.session_id,
        "learner_report",
        &json!({"report":" 旧版描述 \n"}),
    )?;
    let answer = lesson.source("learner_answer", json!({"text":"未登记问题的旧作答"}))?;
    lesson.source(
        "observation",
        json!({"text":"marked-operator-fixture","synthetic_fixture":true}),
    )?;
    // Import a physically present but ineligible pre-validation simulated event.
    lesson.store.db.execute("INSERT INTO events VALUES('foreign-sim',?,?,'simulated','{\"text\":\"simulated-import-canary\"}','2026-01-01')",params![lesson.id.learner_id,lesson.id.session_id])?;
    let obsolete = lesson.source("observation", json!({"text":"old-reading-canary"}))?;
    let revised = lesson.store.revise_education_event(
        &lesson.id.learner_id,
        &lesson.id.session_id,
        s(&obsolete, "event_id"),
        "learner_report",
        &json!({"text":"订正后的观察"}),
    )?;
    let epoch = lesson.store.learner(&lesson.id.learner_id)?["epoch"]
        .as_i64()
        .unwrap();
    assert_ne!(epoch, lesson.id.learner_epoch);
    assert!(lesson.page().is_err());
    lesson.id.learner_epoch = epoch;
    lesson.id.generation = lesson.store.session(&lesson.id.session_id)?["generation"]
        .as_i64()
        .unwrap();
    let p = lesson.page()?;
    let legacy = record(&p, &old)?;
    assert_eq!(legacy["evidence_kind"], "historical_report");
    assert_eq!(legacy["text"], " 旧版描述 \n");
    assert_eq!(
        record(&p, s(&answer, "event_id"))?["evidence_kind"],
        "legacy_answer"
    );
    assert!(record(&p, s(&answer, "event_id"))?["answer"].is_null());
    let fixed = record(&p, s(&revised, "event_id"))?;
    assert_eq!(fixed["evidence_kind"], "source_correction");
    assert_eq!(fixed["event_version"], 2);
    assert_eq!(fixed["supersedes_event_id"], obsolete["event_id"]);
    for forbidden in [
        "old-reading-canary",
        "marked-operator-fixture",
        "simulated-import-canary",
    ] {
        assert!(!p.to_string().contains(forbidden));
    }
    let sandbox = Lesson::new("simulator")?;
    let synthetic = sandbox.source(
        "observation",
        json!({"text":"simulated explicitly","synthetic_fixture":true}),
    )?;
    assert_eq!(
        record(&sandbox.page()?, s(&synthetic, "event_id"))?["synthetic"],
        true
    );
    Ok(())
}

#[test]
fn parents_can_read_previous_stories_without_granting_the_teaching_context_access() -> Result<()> {
    let mut lesson = Lesson::new("real")?;
    let old_sid = lesson.id.session_id.clone();
    let secret = "previous-private-story-canary";
    let old = lesson.source("learner_statement", json!({"text":secret}))?;
    lesson.store.add_memory(&lesson.id.learner_id,&json!({"kind":"reported_progress","scope":"current_activity","content":secret,"source_event_ids":[old["event_id"]]}),0)?.context("private story memory")?;
    let other_lid = s(
        &lesson
            .store
            .create_learner("Other fixture", "zh", "guided")?,
        "learner_id",
    )
    .to_owned();
    let other_sid = s(
        &lesson.store.create_session_with_kind(&other_lid, "story")?,
        "session_id",
    )
    .to_owned();
    lesson.store.record_education_event(
        &other_lid,
        &other_sid,
        "learner_report",
        "learner_statement",
        &json!({"text":"other-owner-canary"}),
    )?;
    let new = lesson
        .store
        .create_session_with_kind(&lesson.id.learner_id, "story")?;
    lesson.id.session_id = s(&new, "session_id").into();
    lesson.id.activity_id = s(&new, "activity_id").into();
    let active = lesson.store.record_confirmed_learner_input(
        &lesson.id.learner_id,
        &lesson.id.session_id,
        0,
        "active-input",
        "当前故事。",
        ConfirmedInputSource::Typed,
    )?;
    let parents = lesson.page()?;
    assert_eq!(
        record(&parents, s(&old, "event_id"))?["session_id"],
        old_sid
    );
    assert_eq!(
        record(&parents, s(&active, "event_id"))?["session_id"],
        lesson.id.session_id
    );
    assert!(!parents.to_string().contains("other-owner-canary"));
    let context = build_context(
        &lesson.store,
        &lesson.store.session(&lesson.id.session_id)?,
        &lesson.store.learner(&lesson.id.learner_id)?,
        "当前故事。",
        s(&active, "event_id"),
        &json!({}),
    )?;
    assert_eq!(context["current_user_event_id"], active["event_id"]);
    assert!(!context.to_string().contains(secret));
    let mut forged = lesson.id.clone();
    forged.learner_id = other_lid;
    assert!(page(&lesson.store, &forged, None, 32).is_err());
    forged = lesson.id.clone();
    forged.namespace = "simulator".into();
    assert!(page(&lesson.store, &forged, None, 32).is_err());
    lesson.withdraw(s(&old, "event_id"))?;
    assert!(!lesson.page()?.to_string().contains(secret));
    Ok(())
}

#[test]
fn paging_has_a_stable_exclusive_cursor_and_never_counts_newer_insertions_on_page_two() -> Result<()>
{
    let lesson = Lesson::new("real")?;
    let mut ids = Vec::new();
    for n in 0..35 {
        ids.push(
            s(
                &lesson.source("learner_statement", json!({"text":format!("第{n}条")}))?,
                "event_id",
            )
            .to_owned(),
        );
    }
    lesson.source(
        "learner_statement",
        json!({"text":"masked","synthetic_fixture":true}),
    )?;
    let first = lesson.page()?;
    assert_eq!(first["has_more"], true);
    let cursor = first["next_before"].as_i64().context("exclusive cursor")?;
    let newer = lesson.source("learner_statement", json!({"text":"新来的记录"}))?;
    let second = page(&lesson.store, &lesson.id, Some(cursor), 32)?;
    assert_eq!(first["records"].as_array().unwrap().len(), 32);
    assert_eq!(second["records"].as_array().unwrap().len(), 3);
    let read: Vec<_> = [&first, &second]
        .into_iter()
        .flat_map(|p| p["records"].as_array().unwrap())
        .map(|r| s(r, "event_id"))
        .collect();
    assert_eq!(
        read,
        ids.iter().rev().map(String::as_str).collect::<Vec<_>>()
    );
    assert!(!read.contains(&s(&newer, "event_id")));
    assert!(second["next_before"].is_null());
    assert_eq!(second["has_more"], false);
    for bad in [0, 33] {
        assert!(page(&lesson.store, &lesson.id, None, bad).is_err());
    }
    for bad in [-1, 0] {
        assert!(page(&lesson.store, &lesson.id, Some(bad), 1).is_err());
    }
    Ok(())
}

#[test]
fn repeated_wording_requires_distinct_known_instants_and_stays_within_the_returned_page()
-> Result<()> {
    let lesson = Lesson::new("real")?;
    let mut expected = BTreeSet::new();
    for (words, when) in [
        ("两次记录", "2026-01-01T12:00:00Z"),
        ("两次记录", "2026-01-02T12:00:00Z"),
        ("同一瞬间", "2026-01-01T12:00:00Z"),
        ("同一瞬间", "2026-01-01T13:00:00+01:00"),
        ("时间缺失", "2026-01-01T12:00:00Z"),
        ("时间缺失", ""),
    ] {
        let item = lesson.source("observation", json!({"text":words}))?;
        let eid = s(&item, "event_id");
        lesson.store.db.execute(
            "UPDATE events SET created_at=? WHERE event_id=?",
            [when, eid],
        )?;
        if words == "两次记录" {
            expected.insert(eid.to_owned());
        }
    }
    let p = lesson.page()?;
    assert_eq!(p["groups_scope"], "returned_page");
    let groups = p["repeated_observation_groups"].as_array().unwrap();
    assert_eq!(groups.len(), 1, "only actual distinct instants qualify");
    let group = &groups[0];
    assert_eq!(group["evidence_kind"], "repeated_observation_report");
    assert_eq!(group["interpretation"], "repeated_wording_only");
    assert_eq!(group["independent_observation"], "unverified");
    assert_eq!(group["learning_trend"], "unassessed");
    let cited: BTreeSet<_> = group["source_refs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| s(r, "event_id").to_owned())
        .collect();
    assert_eq!(cited, expected);
    assert_eq!(
        page(&lesson.store, &lesson.id, None, 1)?["repeated_observation_groups"],
        json!([])
    );
    Ok(())
}

#[test]
fn historical_synthetic_predecessor_cannot_supply_a_verified_revision_or_expose_its_words()
-> Result<()> {
    let lesson = Lesson::new("real")?;
    let question = lesson.question("真实已登记题目")?;
    // Model a valid pre-v2 pair imported with a simulator marker inside the
    // first event's JSON. Both original turns cite their corresponding event.
    let mut previous: Option<String> = None;
    let mut real_eid = String::new();
    for (rid, words, synthetic) in [
        ("import-fixture", "sealed-synthetic-answer-canary", true),
        ("import-real", "真实的单次回答", false),
    ] {
        let source=lesson.source("learner_answer",json!({"text":words,"answer_record_version":1,"support_level":"unknown","input_source":"typed","synthetic_fixture":synthetic}))?;
        let eid = s(&source, "event_id");
        let tid = lesson.store.add_turn(
            &lesson.id.session_id,
            rid,
            0,
            "user",
            words,
            "shown",
            &[eid.into()],
        )?;
        lesson.store.db.execute("INSERT INTO learner_answer_records(answer_event_id,answer_version,namespace,learner_id,session_id,activity_id,learner_epoch,generation,turn_id,request_id,question_event_id,question_version,revision_kind,previous_event_id,previous_version)
            VALUES(?,1,'real',?,?,?,0,0,?,?,?,1,?,?,?)",params![eid,lesson.id.learner_id,lesson.id.session_id,lesson.id.activity_id,tid,rid,question.event_id,
            if previous.is_some(){"knowledge_revision"}else{"initial"},previous,previous.as_ref().map(|_|1)])?;
        if !synthetic {
            real_eid = eid.to_owned();
        }
        previous = Some(eid.to_owned());
    }
    let p = lesson.page()?;
    assert_eq!(p["records"].as_array().unwrap().len(), 1);
    let real = record(&p, &real_eid)?;
    assert_eq!(real["text"], "真实的单次回答");
    assert!(!p.to_string().contains("sealed-synthetic-answer-canary"));
    assert_eq!(real["interpretation_status"], "dependency_unavailable");
    assert_eq!(real["support_level"], "unknown");
    Ok(())
}

#[test]
#[ignore = "set AI_TUTOR_E12_PARENT_FIXTURE_DIR to a new directory to export the simulator profile"]
fn export_parent_evidence_and_its_sqlite_sources_for_review() -> Result<()> {
    let destination = std::env::var_os("AI_TUTOR_E12_PARENT_FIXTURE_DIR")
        .context("set AI_TUTOR_E12_PARENT_FIXTURE_DIR")?;
    let destination = Path::new(&destination);
    fs::create_dir(destination).context("use a new output directory")?;
    let lesson = Lesson::new("simulator")?;
    record_and_check_answer_sequence(&lesson)?;
    for when in ["2026-11-01T10:00:00Z", "2026-11-02T10:00:00Z"] {
        let observation = lesson.source(
            "observation",
            json!({"text":"鲸鱼的尾巴向右。","synthetic_fixture":true}),
        )?;
        lesson.store.db.execute(
            "UPDATE events SET created_at=? WHERE event_id=?",
            [when, s(&observation, "event_id")],
        )?;
    }
    let actual = lesson.page()?;
    let records = actual["records"].as_array().context("parent records")?;
    assert_eq!(records.len(), 7);
    assert!(records.iter().all(|r| r["synthetic"] == true));
    assert_eq!(
        actual["repeated_observation_groups"][0]["interpretation"],
        "repeated_wording_only"
    );
    let path = destination.join("parent-evidence.sqlite3");
    lesson.store.db.execute(
        "VACUUM INTO ?",
        [path.to_str().context("UTF-8 fixture path")?],
    )?;
    let reopened = Store::open(&path, "simulator")?;
    assert_eq!(page(&reopened, &lesson.id, None, 32)?, actual);
    let mut bytes = serde_json::to_vec_pretty(&actual)?;
    bytes.push(b'\n');
    fs::write(destination.join("parent-evidence.json"), bytes)?;
    Ok(())
}
