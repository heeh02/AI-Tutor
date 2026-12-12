use super::*;
use crate::store::{AnswerInput, AnswerRevision, AnswerSourceRef, HintReceiptRef};

struct Fixture {
    _directory: tempfile::TempDir,
    app: Arc<Workstation>,
    selected: AnswerIdentity,
    other: AnswerIdentity,
}

impl Fixture {
    fn new() -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let app = Workstation::new(directory.path().into(), "synthetic-evidence".into())?;
        let create = |name| -> Result<AnswerIdentity> {
            let stores = app.stores.lock().unwrap();
            let store = &stores["simulator"];
            let learner = store.create_learner(name, "zh", "guided")?;
            let lid = s(&learner, "learner_id");
            let session = store.create_session_with_kind(lid, "curiosity")?;
            Ok(AnswerIdentity {
                namespace: "simulator".into(),
                learner_id: lid.into(),
                learner_epoch: learner["epoch"].as_i64().unwrap(),
                session_id: s(&session, "session_id").into(),
                activity_id: s(&session, "activity_id").into(),
                generation: session["generation"].as_i64().unwrap(),
            })
        };
        let selected = create("测试档案甲")?;
        let other = create("测试档案乙")?;
        *app.current.lock().unwrap() =
            Some((selected.namespace.clone(), selected.session_id.clone()));
        Ok(Self {
            _directory: directory,
            app,
            selected,
            other,
        })
    }

    fn pending(&self, id: &AnswerIdentity, tid: &str, rid: &str) {
        self.app.pending.lock().unwrap().insert(
            tid.into(),
            Pending {
                sid: id.session_id.clone(),
                generation: id.generation,
                epoch: id.learner_epoch,
                reply: json!({"request_id":rid}),
                _foreground: None,
            },
        );
    }

    fn running(&self, id: &AnswerIdentity, rid: &str) -> watch::Receiver<bool> {
        let (cancellation, receiver) = watch::channel(false);
        let _task = tokio::spawn(async {});
        self.app.running.lock().unwrap().insert(
            rid.into(),
            Running {
                sid: id.session_id.clone(),
                _task,
                cancellation,
            },
        );
        receiver
    }

    fn tutor_request(&self, id: &mut AnswerIdentity, rid: &str, words: &str) -> Result<Value> {
        let stores = self.app.stores.lock().unwrap();
        let store = &stores[&id.namespace];
        id.generation = store.bump(&id.session_id, "generating")?;
        let input = store.record_confirmed_learner_input(
            &id.learner_id,
            &id.session_id,
            id.generation,
            rid,
            words,
            crate::store::ConfirmedInputSource::Typed,
        )?;
        let session = store.session(&id.session_id)?;
        let learner = store.learner(&id.learner_id)?;
        let context = crate::context::build_context(
            store,
            &session,
            &learner,
            words,
            s(&input, "event_id"),
            &json!({}),
        )?;
        let request = json!({"request_id":rid,"session_id":id.session_id,"learner_id":id.learner_id,
            "generation":id.generation,"context":context});
        store.start_run(
            rid,
            &id.learner_id,
            &id.session_id,
            request.to_string().chars().count(),
        )?;
        Ok(request)
    }
}

fn reference(value: &Value) -> AnswerSourceRef {
    AnswerSourceRef {
        event_id: s(value, "event_id").into(),
        event_version: value["event_version"].as_i64().unwrap(),
    }
}

#[tokio::test]
async fn global_selection_and_the_actual_parent_digest_preserve_the_two_submitted_answers()
-> Result<()> {
    let f = Fixture::new()?;
    let empty = f.app.current_learning_question(&f.selected).await?;
    assert_eq!(empty["question"], Value::Null);
    assert!(f.app.current_learning_question(&f.other).await.is_err());
    let question = |identity: &AnswerIdentity| QuestionIntent {
        identity: identity.clone(),
        text: "1/2 + 1/3 等于多少？".into(),
    };
    assert!(
        f.app
            .record_learning_question(&question(&f.other))
            .await
            .is_err()
    );
    let q = f
        .app
        .record_learning_question(&question(&f.selected))
        .await?;
    let mut intent = AnswerIntent {
        identity: f.other.clone(),
        request_id: "answer-original".into(),
        question: reference(&q),
        text: " 2/5 ".into(),
        input: AnswerInput::Typed {},
        revision: AnswerRevision::Initial {},
        hint: None,
    };
    assert!(f.app.record_learner_answer(&intent).await.is_err());
    intent.identity = f.selected.clone();
    let first = f.app.record_learner_answer(&intent).await?;
    assert_eq!(first["answer_text"], " 2/5 ");
    let hint = f.app.stores.lock().unwrap()["simulator"].add_turn(
        &f.selected.session_id,
        "answer-hint",
        f.selected.generation,
        "assistant",
        "先通分。",
        "generated",
        &[s(&first, "event_id").into()],
    )?;
    intent.request_id = "answer-revised".into();
    intent.text = "5/6".into();
    intent.revision = AnswerRevision::KnowledgeRevision {
        previous: reference(&first),
    };
    intent.hint = Some(HintReceiptRef {
        turn_id: hint.clone(),
        generation: f.selected.generation,
        sequence: None,
    });
    assert!(f.app.record_learner_answer(&intent).await.is_err());
    let before = f.app.current_learning_question(&f.selected).await?;
    assert_eq!(before["question"]["event_id"], q["event_id"]);
    assert_eq!(before["latest_request_id"], "answer-original");
    assert_eq!(before["hints"], json!([]));
    f.app.deliver(&f.selected.session_id, &hint).await?;
    let shown = f.app.current_learning_question(&f.selected).await?;
    assert_eq!(shown["hints"][0]["text"], "先通分。");
    assert_eq!(shown["hints"][0]["receipt"]["turn_id"], hint);
    assert!(shown["hints"][0]["receipt"]["sequence"].is_null());
    let corrected = f.app.record_learner_answer(&intent).await?;
    assert_eq!(corrected["support_level"], "hinted");
    assert_eq!(corrected["assessment"], "ungraded");
    assert_eq!(corrected["previous_answer"]["text"], " 2/5 ");
    let history = f.app.current_learning_question(&f.selected).await?;
    assert_eq!(history["latest_request_id"], "answer-revised");
    assert_eq!(history["attempts"].as_array().unwrap().len(), 2);
    assert_eq!(history["attempts"][1]["previous_answer"]["text"], " 2/5 ");
    assert_eq!(history["hints"], json!([]));
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores[&f.selected.namespace];
        for answer in [&first, &corrected] {
            let mut fact = store.learner_answer_candidate(
                &f.selected.learner_id,
                &f.selected.session_id,
                s(answer, "event_id"),
            )?;
            fact["kind"] = json!("reported_progress");
            assert!(
                store
                    .add_memory(&f.selected.learner_id, &fact, f.selected.learner_epoch)?
                    .is_some()
            );
        }
    }
    let digest = f.app.state()?["parent_digest"].clone();
    assert_eq!(digest["schema_version"], 1);
    assert_eq!(digest["recent_child_words"], json!(["5/6", " 2/5 "]));
    assert_eq!(digest["memory_count"], 2);
    assert!(!digest.to_string().contains("先通分") && !digest.to_string().contains("等于多少"));
    // A previous release can remove a shown hint independently. Recompute
    // educational eligibility while keeping the two surviving learner turns.
    let deleted = f.app.stores.lock().unwrap()[&f.selected.namespace]
        .db
        .execute(
            "DELETE FROM turns WHERE session_id=? AND turn_id=?",
            rusqlite::params![f.selected.session_id, hint],
        )?;
    assert_eq!(deleted, 1);
    let unavailable = f.app.current_learning_question(&f.selected).await?;
    assert_eq!(unavailable["unavailable_attempts"], 1);
    assert_eq!(unavailable["can_answer"], false);
    let after = f.app.state()?["parent_digest"].clone();
    assert_eq!(after["memory_count"], 1);
    assert_eq!(after["recent_child_words"], digest["recent_child_words"]);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn stale_confirmation_and_foreign_profile_preserve_work_then_only_confirmed_requests_are_retired()
-> Result<()> {
    let f = Fixture::new()?;
    let id = &f.selected;
    let rid = "evidence-withdrawn-request";
    let (eid, tid, independent) = {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let source = store.record_education_event(
            &id.learner_id,
            &id.session_id,
            "simulated",
            "learner_statement",
            &json!({"text":"我选鲸鱼。"}),
        )?;
        let eid = s(&source, "event_id").to_owned();
        store.add_turn(
            &id.session_id,
            rid,
            id.generation,
            "user",
            "我选鲸鱼。",
            "shown",
            std::slice::from_ref(&eid),
        )?;
        let tid = store.add_turn(
            &id.session_id,
            rid,
            id.generation,
            "assistant",
            "鲸鱼浮出水面。",
            "generated",
            std::slice::from_ref(&eid),
        )?;
        store.start_run(rid, &id.learner_id, &id.session_id, 10)?;
        let unrelated = store.record_education_event(
            &id.learner_id,
            &id.session_id,
            "simulated",
            "learner_statement",
            &json!({"text":"我画了月亮。"}),
        )?;
        (eid, tid, s(&unrelated, "event_id").to_owned())
    };
    f.pending(id, &tid, rid);
    f.pending(&f.other, "another-turn", "another-request");
    let affected = f.running(id, rid);
    let other = f.running(&f.other, "another-request");
    let epoch = f.app.audio.speech_epoch();
    assert!(
        f.app
            .preview_selective_forget(&f.other, "withdraw_source", &eid)
            .await
            .is_err()
    );
    let first = f
        .app
        .preview_selective_forget(id, "withdraw_source", &eid)
        .await?;
    {
        let store = f.app.stores.lock().unwrap();
        store["simulator"].add_memory(&id.learner_id, &json!({
            "kind":"reported_progress","scope":"current_activity","content":"孩子说选鲸鱼。","source_event_ids":[eid]
        }), id.learner_epoch)?.unwrap();
    }
    assert!(
        f.app
            .commit_selective_forget(
                id,
                "withdraw_source",
                &eid,
                id.learner_epoch,
                s(&first, "preview_digest")
            )
            .await
            .is_err()
    );
    let approved = f
        .app
        .preview_selective_forget(id, "withdraw_source", &eid)
        .await?;
    assert!(
        f.app
            .commit_selective_forget(
                &f.other,
                "withdraw_source",
                &eid,
                id.learner_epoch,
                s(&approved, "preview_digest")
            )
            .await
            .is_err()
    );
    assert_eq!(f.app.pending.lock().unwrap().len(), 2);
    assert!(!*affected.borrow() && !*other.borrow());
    assert_eq!(f.app.audio.speech_epoch(), epoch);
    let committed = f
        .app
        .commit_selective_forget(
            id,
            "withdraw_source",
            &eid,
            id.learner_epoch,
            s(&approved, "preview_digest"),
        )
        .await?;
    assert_eq!(committed["committed"], true);
    assert_eq!(committed["impact"], approved["impact"]);
    let cleanup = &committed["runtime_cleanup"];
    assert_eq!(cleanup["running_request_ids_signalled"], json!([rid]));
    assert_eq!(cleanup["pending_turn_ids_removed"], json!([tid]));
    assert_eq!(
        cleanup["speech_owner_checks"]["manual_turn_ids"],
        json!([tid])
    );
    assert!(*affected.borrow() && !*other.borrow());
    assert!(f.app.pending.lock().unwrap().contains_key("another-turn"));
    assert!(f.app.deliver(&id.session_id, &tid).await.is_err());
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        assert_eq!(
            store.session(&id.session_id)?["generation"],
            id.generation + 1
        );
        assert!(store.source_events(&id.learner_id, &[eid])?.is_empty());
        assert_eq!(
            store.source_events(&id.learner_id, &[independent])?.len(),
            1
        );
        assert_eq!(
            store.session(&f.other.session_id)?["generation"],
            f.other.generation
        );
    }
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn forgetting_a_summary_preserves_a_stream_and_withdrawing_its_input_revokes_its_speech_epoch()
-> Result<()> {
    let f = Fixture::new()?;
    let mut id = f.selected.clone();
    let rid = "synthetic-cited-stream";
    let audio_epoch = f.app.audio.reserve_speech_epoch();
    let (source, summary) = {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        id.generation = store.bump(&id.session_id, "generating")?;
        let event = store.record_education_event(
            &id.learner_id,
            &id.session_id,
            "simulated",
            "learner_statement",
            &json!({"text":"想听一个月亮的故事。"}),
        )?;
        let source = s(&event, "event_id").to_owned();
        let summary = store
            .add_memory(
                &id.learner_id,
                &json!({"kind":"reported_progress",
            "scope":"current_activity","content":"想听月亮故事","source_event_ids":[source]}),
                id.learner_epoch,
            )?
            .unwrap();
        store.add_turn(
            &id.session_id,
            rid,
            id.generation,
            "user",
            "想听一个月亮的故事。",
            "shown",
            std::slice::from_ref(&source),
        )?;
        store.create_tutor_stream_with_speech(
            &id.session_id,
            rid,
            id.generation,
            id.learner_epoch,
            Some(audio_epoch),
            None,
        )?;
        (source, summary)
    };
    let request = json!({"request_id":rid,"session_id":id.session_id,"learner_id":id.learner_id,"generation":id.generation});
    f.app
        .register_segment_speech_locked(&id.namespace, &request, id.learner_epoch, audio_epoch);
    let run = f.running(&id, rid);
    let summary_preview = f
        .app
        .preview_selective_forget(&id, "forget_summary", &summary)
        .await?;
    let first = f
        .app
        .commit_selective_forget(
            &id,
            "forget_summary",
            &summary,
            id.learner_epoch,
            s(&summary_preview, "preview_digest"),
        )
        .await?;
    assert_eq!(
        first["runtime_cleanup"]["segment_preemption_requested"],
        json!([])
    );
    assert_eq!(f.app.audio.speech_epoch(), audio_epoch);
    assert!(!*run.borrow());
    let withdrawal = f
        .app
        .preview_selective_forget(&id, "withdraw_source", &source)
        .await?;
    let second = f
        .app
        .commit_selective_forget(
            &id,
            "withdraw_source",
            &source,
            id.learner_epoch,
            s(&withdrawal, "preview_digest"),
        )
        .await?;
    assert_eq!(
        second["runtime_cleanup"]["segment_preemption_requested"],
        json!([[rid, id.generation]])
    );
    assert_eq!(f.app.audio.speech_epoch(), audio_epoch + 1);
    assert!(*run.borrow());
    {
        let stores = f.app.stores.lock().unwrap();
        assert!(
            stores["simulator"]
                .tutor_stream_snapshot(&id.session_id, rid)
                .is_err()
        );
        assert!(
            stores["simulator"]
                .ack_tutor_segment(&id.session_id, rid, id.generation, 0)
                .is_err()
        );
    }
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn final_request_inputs_revoke_an_inflight_tutor_before_its_first_reply() -> Result<()> {
    for mode in ["forget_summary", "withdraw_source"] {
        let f = Fixture::new()?;
        let mut id = f.selected.clone();
        let (x, target) = {
            let stores = f.app.stores.lock().unwrap();
            let store = &stores[&id.namespace];
            let event = store.record_education_event(
                &id.learner_id,
                &id.session_id,
                "simulated",
                "learner_statement",
                &json!({"text":"An earlier choice was a silver moon."}),
            )?;
            let x = s(&event, "event_id").to_owned();
            let target = if mode == "forget_summary" {
                store
                    .add_memory(
                        &id.learner_id,
                        &json!({"kind":"reported_progress","scope":"current_activity",
                    "content":"Chose a silver moon.","source_event_ids":[x]}),
                        id.learner_epoch,
                    )?
                    .unwrap()
            } else {
                x.clone()
            };
            (x, target)
        };
        // y starts this request. x is visible only via selected model context:
        // there is no assistant turn, segment or cited result to infer the link.
        let rid = "tutor-uses-history";
        let request = f.tutor_request(&mut id, rid, "silver moon")?;
        assert_ne!(request["context"]["current_user_event_id"], x);
        assert!(
            request["context"]["evidence"]
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["event_id"] == x)
        );
        if mode == "forget_summary" {
            assert!(
                request["context"]["slow_memory"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|m| m["memory_id"] == target)
            );
        }
        let unrelated = f.running(&f.other, "another-profile-request");
        let mut run = f.running(&id, rid);
        let mut wrong_namespace = request.clone();
        wrong_namespace["context"]["namespace"] = json!("real");
        assert!(
            f.app
                .prepare_memory_context(wrong_namespace, None, &mut run)
                .await
                .is_err()
        );
        let before = f.app.preview_selective_forget(&id, mode, &target).await?;
        assert_eq!(before["impact"]["affected_provider_requests"], json!([]));
        assert_eq!(
            f.app
                .prepare_memory_context(request.clone(), None, &mut run)
                .await?,
            request
        );
        let preview = f.app.preview_selective_forget(&id, mode, &target).await?;
        assert_eq!(
            preview["impact"]["affected_provider_requests"],
            json!([{
                "request_id":rid,"session_id":id.session_id,"generation":id.generation
            }])
        );
        assert_eq!(preview["impact"]["affected_turns"], json!([]));
        assert!(
            f.app
                .commit_selective_forget(
                    &id,
                    mode,
                    &target,
                    id.learner_epoch,
                    s(&before, "preview_digest")
                )
                .await
                .is_err()
        );
        assert!(!*run.borrow());
        let result = f
            .app
            .commit_selective_forget(
                &id,
                mode,
                &target,
                id.learner_epoch,
                s(&preview, "preview_digest"),
            )
            .await?;
        assert_eq!(
            result["runtime_cleanup"]["running_request_ids_signalled"],
            json!([rid])
        );
        assert!(*run.borrow() && !*unrelated.borrow());
        let (_, mut unsignalled) = watch::channel(false);
        assert!(
            f.app
                .prepare_memory_context(request.clone(), None, &mut unsignalled)
                .await
                .is_err()
        );
        let calls_before = f.app.provider.status()["metrics"]["requests"]
            .as_u64()
            .unwrap();
        assert!(
            f.app
                .generate_whole_cancellable(&request, &mut run)
                .await
                .is_err()
        );
        assert_eq!(f.app.provider.status()["metrics"]["requests"], calls_before);
        {
            let stores = f.app.stores.lock().unwrap();
            let session = stores[&id.namespace].session(&id.session_id)?;
            assert_eq!(session["generation"], id.generation + 1);
            assert_eq!(session["turns"].as_array().unwrap().len(), 1);
            assert_eq!(session["turns"][0]["role"], "user");
            assert_eq!(session["turns"][0]["content"], "silver moon");
        }
        let next = f.tutor_request(&mut id, "new-independent", "fresh ocean")?;
        let mut next_run = f.running(&id, "new-independent");
        let prepared = f
            .app
            .prepare_memory_context(next, None, &mut next_run)
            .await?;
        let (list, key) = if mode == "forget_summary" {
            ("slow_memory", "memory_id")
        } else {
            ("evidence", "event_id")
        };
        assert!(
            !prepared["context"][list]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row[key] == target)
        );
        assert!(
            f.app
                .commit_selective_forget(
                    &id,
                    mode,
                    &target,
                    id.learner_epoch,
                    s(&preview, "preview_digest")
                )
                .await
                .is_err()
        );
        assert!(!*next_run.borrow());
        f.app.close().await;
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "needs compiled tutor-ui and Playwright Chromium; see PM_DE_INTEGRATION_REVIEW.md"]
async fn browser_story_to_visible_receipt_and_selective_forget() -> Result<()> {
    use std::path::Path;
    fn copy_tree(from: &Path, to: &Path) -> Result<()> {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let dest = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy_tree(&entry.path(), &dest)?;
            } else {
                std::fs::copy(entry.path(), dest)?;
            }
        }
        Ok(())
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dist = std::env::var_os("AI_TUTOR_TEST_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| repo.join("frontend/dist"));
    ensure!(
        dist.join("assets/tutor_ui_bg.wasm").is_file(),
        "need built web dist at {}",
        dist.display()
    );
    let mut f = Fixture::new()?;
    copy_tree(&dist, &f._directory.path().join("frontend/dist"))?;
    let app = Arc::get_mut(&mut f.app).ok_or_else(|| anyhow!("unexpected shared fixture"))?;
    app.ui_preferences.lock().unwrap().set_language("en")?;
    app.delivery_mode = DeliveryMode::Segments;
    let service =
        Arc::get_mut(&mut app.provider).ok_or_else(|| anyhow!("unexpected shared provider"))?;
    let mut calls = service.scripted_segments_for_test();
    service.select_scripted_flash_for_test();
    let local = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = local.local_addr()?;
    let routes = router(f.app.clone());
    let server = tokio::spawn(async move { axum::serve(local, routes).await });
    let python = std::env::var_os("AI_TUTOR_TEST_PYTHON").unwrap_or_else(|| "python3".into());
    let caption_closed = f._directory.path().join("test-story-caption-closed");
    let mut client = tokio::process::Command::new(python);
    client
        .arg(repo.join("scripts/workstreams/pm-story-browser.py"))
        .arg(format!("http://{address}/?token={}", f.app.token))
        .arg(&caption_closed)
        .kill_on_drop(true);
    let model = async {
        let call = tokio::time::timeout(Duration::from_secs(65), calls.recv())
            .await?
            .ok_or_else(|| {
                anyhow!("the production teaching route did not reach the scripted model")
            })?;
        let request = call.request;
        let context = &request["context"];
        assert_eq!(context["user_input"], "  让小鲸鱼去找月亮\n");
        assert_eq!(context["activity_kind"], "story");
        assert_eq!(context["activity_guidance"]["source"], "application");
        let sid = s(&request, "session_id").to_owned();
        let rid = s(&request, "request_id").to_owned();
        let eid = s(&context["evidence"][0], "event_id").to_owned();
        ensure!(!eid.is_empty());
        let records = vec![
            json!({"schema_version":"1.0","type":"segment","request_id":rid,"sequence":0,
                "text":"小鲸鱼望向月亮。","used_evidence_ids":[eid]}),
            json!({"schema_version":"1.0","type":"final_metadata","request_id":rid,"segment_count":1,
               "reply":{"schema_version":"1.0","request_id":rid,"teaching_move":"give_hint","task_update_candidates":[],
                   "memory_candidates":[{"kind":"reported_progress","content":"孩子提出让小鲸鱼去找月亮。","scope":"current_activity","source_event_ids":[eid]}],
                   "used_evidence_ids":[eid],"needs_clarification":false}}),
        ];
        // The normal UI starts with captions open. Keep the synthetic provider
        // pending until Chromium confirms the learner closed the empty caption.
        tokio::time::timeout(Duration::from_secs(45), async {
            while !caption_closed.is_file() {
                tokio::time::sleep(Duration::from_millis(40)).await;
            }
        })
        .await
        .map_err(|_| anyhow!("the browser did not confirm a collapsed caption"))?;
        call.response
            .send(records)
            .map_err(|_| anyhow!("scripted model transport closed early"))?;
        Ok::<_, anyhow::Error>((sid, rid, eid))
    };
    let browser = async {
        let output = tokio::time::timeout(Duration::from_secs(110), client.output()).await??;
        ensure!(
            output.status.success(),
            "Browser exited {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        println!("{}", String::from_utf8_lossy(&output.stdout));
        Ok::<_, anyhow::Error>(())
    };
    let checked = tokio::try_join!(model, browser);
    server.abort();
    let ((sid, rid, eid), ()) = checked?;
    let before = f.app.tutor_stream(&sid, &rid).await?;
    assert_eq!(before["shown_through"], 0);
    assert_eq!(before["phase"], "completed");
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let lid = &f.selected.learner_id;
        let records = store.source_events(lid, &[eid])?;
        assert_eq!(records.len(), 1);
        assert_eq!(records[0]["content"]["text"], "  让小鲸鱼去找月亮\n");
        assert_eq!(records[0]["content"]["input_source"], "typed");
        assert_eq!(records[0]["event_kind"], "learner_statement");
        assert!(store.memories(lid)?.is_empty());
        let after = store.session(&sid)?;
        assert_eq!(after["activity_kind"], "story");
        assert_ne!(sid, f.selected.session_id);
        assert_ne!(after["activity_id"], f.selected.activity_id);
        let turns = after["turns"].as_array().unwrap();
        assert_eq!(
            turns
                .iter()
                .filter(|t| t["role"] == "user" && t["request_id"] == rid)
                .count(),
            1
        );
        assert_eq!(turns.iter().filter(|t| t["role"] == "user").count(), 3);
        let identity = AnswerIdentity {
            session_id: sid.clone(),
            activity_id: s(&after, "activity_id").into(),
            generation: after["generation"].as_i64().unwrap(),
            learner_epoch: store.learner(lid)?["epoch"].as_i64().unwrap(),
            ..f.selected.clone()
        };
        let history = store.current_learning_question(&identity)?;
        assert_eq!(history["attempts"][0]["answer_text"], " 2/5 ");
        assert_eq!(history["attempts"][1]["answer_text"], "5/6");
        assert_eq!(history["attempts"][1]["previous_answer"]["text"], " 2/5 ");
        assert_eq!(history["attempts"][1]["assessment"], "ungraded");
    }
    f.app.close().await;
    Ok(())
}
