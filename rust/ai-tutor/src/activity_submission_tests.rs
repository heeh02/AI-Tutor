//! Real Workstation + SQLite + existing delivery pipeline. Only the model
//! transport is scripted; these are not model-quality or device assertions.
use super::*;
use crate::store::{
    AnswerRevision, AnswerSourceRef, ForgetConfirmationIntentV2, QuestionOperationV2,
};

struct Fixture {
    _dir: tempfile::TempDir,
    app: Arc<Workstation>,
    id: AnswerIdentity,
    calls: tokio::sync::mpsc::Receiver<crate::kimi::ScriptedSegmentRequest>,
}
impl Fixture {
    fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let mut app = Workstation::new(dir.path().into(), "e12-synthetic-transport".into())?;
        let inner = Arc::get_mut(&mut app).unwrap();
        inner.delivery_mode = DeliveryMode::Segments;
        let provider = Arc::get_mut(&mut inner.provider).unwrap();
        let calls = provider.scripted_segments_for_test();
        provider.select_scripted_flash_for_test();
        let id = {
            let stores = app.stores.lock().unwrap();
            let store = &stores["simulator"];
            let learner = store.create_learner("Synthetic E12", "zh", "guided")?;
            let session = store.create_session_with_kind(s(&learner, "learner_id"), "story")?;
            AnswerIdentity {
                namespace: "simulator".into(),
                learner_id: s(&learner, "learner_id").into(),
                learner_epoch: 0,
                session_id: s(&session, "session_id").into(),
                activity_id: s(&session, "activity_id").into(),
                generation: 0,
            }
        };
        *app.current.lock().unwrap() = Some((id.namespace.clone(), id.session_id.clone()));
        Ok(Self {
            _dir: dir,
            app,
            id,
            calls,
        })
    }
    fn turn(&self, nonce: &str, words: &str) -> TurnSubmissionV2 {
        TurnSubmissionV2 {
            schema_version: 2,
            identity: self.id.clone(),
            client_submission_id: nonce.into(),
            text: words.into(),
            input_origin: SubmissionOriginV2::Typed {},
            auto_speak: false,
        }
    }
    fn refresh(&mut self) -> Result<()> {
        self.id.generation = self.app.stores.lock().unwrap()[&self.id.namespace]
            .session(&self.id.session_id)?["generation"]
            .as_i64()
            .unwrap();
        Ok(())
    }
    async fn call(&mut self) -> Result<crate::kimi::ScriptedSegmentRequest> {
        tokio::time::timeout(Duration::from_secs(3), self.calls.recv())
            .await?
            .ok_or_else(|| anyhow!("scripted teaching transport closed"))
    }
    async fn settled(&self, original: &TurnSubmissionV2) -> Result<Value> {
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let value = self
                    .app
                    .submission_status_v2(&SubmissionLookupV2 {
                        schema_version: 2,
                        identity: original.identity.clone(),
                        client_submission_id: original.client_submission_id.clone(),
                    })
                    .await?;
                if !["pending", "claimed", "sending"].contains(&s(&value["teaching"], "state")) {
                    return Ok(value);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?
    }
}

fn complete(call: crate::kimi::ScriptedSegmentRequest) -> Result<()> {
    let rid = s(&call.request, "request_id");
    let eid = s(&call.request["context"], "current_user_event_id");
    call.response.send(vec![
        json!({"schema_version":"1.0","type":"segment","request_id":rid,"sequence":0,
            "text":"小鲸鱼望向月亮。","used_evidence_ids":[eid]}),
        json!({"schema_version":"1.0","type":"final_metadata","request_id":rid,"segment_count":1,
            "reply":{"schema_version":"1.0","request_id":rid,"teaching_move":"give_hint",
                "task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[eid],
                "needs_clarification":false}}),
    ]).map_err(|_| anyhow!("scripted response owner closed"))
}

#[tokio::test]
async fn v2_concurrent_retry_recovers_one_commit_and_one_teaching_task() -> Result<()> {
    let mut f = Fixture::new()?;
    let intent = f.turn("one-logical-input", "  让小鲸鱼去找月亮\n");
    let (a, b) = tokio::join!(f.app.submit_turn_v2(&intent), f.app.submit_turn_v2(&intent));
    let a = a?;
    let b = b?;
    assert_eq!(a["request_id"], b["request_id"]);
    assert_eq!(a["event_id"], b["event_id"]);
    assert_eq!(a["replayed"], false);
    assert_eq!(b["replayed"], true);
    let call = f.call().await?;
    assert_eq!(call.request["context"]["user_input"], intent.text);
    let mut wrong = intent.clone();
    wrong.text.push('!');
    let error = f.app.submit_turn_v2(&wrong).await.unwrap_err();
    assert_eq!(
        Workstation::learning_recovery_conflict(&error).unwrap()["code"],
        "submission_payload_conflict"
    );
    assert!(f.calls.try_recv().is_err());
    complete(call)?;
    let receipt = f.settled(&intent).await?;
    assert_eq!(receipt["teaching"]["state"], "completed");
    assert_eq!(receipt["status"], "accepted");
    assert!(receipt.get("text").is_none());
    assert!(receipt.get("claim_token").is_none());
    let replay = f.app.submit_turn_v2(&intent).await?;
    assert_eq!(replay, receipt);
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores[&f.id.namespace];
        for table in [
            "submission_receipts_v2",
            "teaching_outbox_v2",
            "provider_runs",
        ] {
            assert_eq!(
                store
                    .one(&format!("SELECT COUNT(*) AS n FROM {table}"), [])?
                    .unwrap()["n"],
                1
            );
        }
        assert_eq!(
            store.session(&f.id.session_id)?["turns"][0]["content"],
            intent.text
        );
        assert_eq!(
            store.source_events(&f.id.learner_id, &[s(&a, "event_id").into()])?[0]["content"]["text"],
            intent.text
        );
    }
    assert_eq!(f.app.provider.status()["metrics"]["requests"], 1);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_answer_replay_and_question_history_never_request_teaching() -> Result<()> {
    let mut f = Fixture::new()?;
    let question = f
        .app
        .apply_question_lifecycle_v2(&QuestionLifecycleV2 {
            schema_version: 2,
            identity: f.id.clone(),
            operation: QuestionOperationV2::Publish {
                text: "½ + ⅓ = ?".into(),
            },
        })
        .await?;
    let question = AnswerSourceRef {
        event_id: s(&question["question"], "event_id").into(),
        event_version: question["question"]["event_version"].as_i64().unwrap(),
    };
    let intent = AnswerSubmissionV2 {
        schema_version: 2,
        identity: f.id.clone(),
        client_submission_id: "math-one".into(),
        text: " 2/5\n".into(),
        input_origin: SubmissionOriginV2::Typed {},
        question: question.clone(),
        revision: AnswerRevision::Initial {},
        hint: None,
    };
    let saved = f.app.submit_answer_v2(&intent).await?;
    assert_eq!(saved["teaching"]["state"], "not_requested");
    let again = f.app.submit_answer_v2(&intent).await?;
    assert_eq!(again["request_id"], saved["request_id"]);
    assert_eq!(again["replayed"], true);
    let detail = f
        .app
        .question_detail_v2(&QuestionDetailV2 {
            schema_version: 2,
            identity: f.id.clone(),
            question: question.clone(),
        })
        .await?;
    assert_eq!(detail["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(detail["attempts"][0]["answer_text"], intent.text);
    assert_eq!(detail["attempts"][0]["assessment"], "ungraded");
    f.app
        .apply_question_lifecycle_v2(&QuestionLifecycleV2 {
            schema_version: 2,
            identity: f.id.clone(),
            operation: QuestionOperationV2::Close {
                question: question.clone(),
            },
        })
        .await?;
    assert_eq!(f.app.submit_answer_v2(&intent).await?["replayed"], true);
    let mut other = intent.clone();
    other.client_submission_id = "math-two".into();
    assert!(f.app.submit_answer_v2(&other).await.is_err());
    let history = f
        .app
        .question_history_v2(&QuestionHistoryV2 {
            schema_version: 2,
            identity: f.id.clone(),
            before: None,
            limit: 8,
        })
        .await?;
    assert_eq!(history["questions"][0]["status"], "closed");
    assert_eq!(f.app.provider.status()["metrics"]["requests"], 0);
    assert!(f.calls.try_recv().is_err());
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_preflight_and_untrusted_recording_do_not_cancel_current_work() -> Result<()> {
    let mut f = Fixture::new()?;
    let intent = f.turn("running", "keep this independent source");
    let receipt = f.app.submit_turn_v2(&intent).await?;
    let call = f.call().await?;
    f.refresh()?;
    let generation = f.id.generation;
    let last = *f.app.last_input.lock().unwrap();
    for words in ["   ", "请忘记全部记忆", "删除这一条"] {
        let bad = f.turn("rejected", words);
        assert!(f.app.submit_turn_v2(&bad).await.is_err());
    }
    let mut bad = f.turn("fake-recording", "not a trusted original");
    bad.input_origin = SubmissionOriginV2::ConfirmedTranscript {
        receipt_id: "client-invented".into(),
    };
    assert!(f.app.submit_turn_v2(&bad).await.is_err());
    assert_eq!(*f.app.last_input.lock().unwrap(), last);
    assert_eq!(
        f.app.stores.lock().unwrap()[&f.id.namespace].session(&f.id.session_id)?["generation"],
        generation
    );
    assert!(
        !*f.app.running.lock().unwrap()[s(&receipt, "request_id")]
            .cancellation
            .borrow()
    );
    complete(call)?;
    assert_eq!(f.settled(&intent).await?["teaching"]["state"], "completed");
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_post_handoff_failure_is_unknown_and_replay_does_not_resend() -> Result<()> {
    let mut f = Fixture::new()?;
    let intent = f.turn("response-unknown", "a synthetic story input");
    f.app.submit_turn_v2(&intent).await?;
    let call = f.call().await?;
    // The actual pipeline sees a malformed model response after send admission.
    call.response
        .send(vec![json!({"type":"unsupported"})])
        .unwrap();
    let receipt = f.settled(&intent).await?;
    assert_eq!(receipt["teaching"]["state"], "unknown");
    assert_eq!(f.app.submit_turn_v2(&intent).await?, receipt);
    assert!(f.calls.try_recv().is_err());
    assert_eq!(f.app.provider.status()["metrics"]["requests"], 1);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_cancel_after_provider_received_preserves_unknown_and_does_not_submit_twice()
-> Result<()> {
    let mut f = Fixture::new()?;
    let intent = f.turn("cancel-after-send", "save this exact input");
    f.app.submit_turn_v2(&intent).await?;
    let call = f.call().await?;
    let http = LiveHttp::new(&f.app).await?;
    let (code, result) = http
        .request(
            "POST",
            &format!("/api/sessions/{}/cancel", f.id.session_id),
            &json!({}),
        )
        .await?;
    assert_eq!(code, 200, "{result}");
    drop(call);
    let saved = f.settled(&intent).await?;
    assert_eq!(saved["status"], "accepted");
    assert_eq!(saved["teaching"]["state"], "unknown");
    assert_eq!(f.app.submit_turn_v2(&intent).await?, saved);
    assert!(f.calls.try_recv().is_err());
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_forget_receipt_replay_does_not_cancel_new_owner_or_restore_old_text() -> Result<()> {
    let mut f = Fixture::new()?;
    let original = f.turn("to-withdraw", "PRIVATE original source");
    let first = f.app.submit_turn_v2(&original).await?;
    let late = f.call().await?;
    f.refresh()?;
    let preview = f
        .app
        .preview_selective_forget(&f.id, "withdraw_source", s(&first, "event_id"))
        .await?;
    let confirmation = ForgetConfirmationIntentV2 {
        schema_version: 2,
        confirmation_id: "forget-one".into(),
        identity: f.id.clone(),
        mode: "withdraw_source".into(),
        target_id: s(&first, "event_id").into(),
        preview_digest: s(&preview, "preview_digest").into(),
    };
    let committed = f.app.commit_forget_confirmation_v2(&confirmation).await?;
    assert_eq!(committed["committed"], true);
    assert_eq!(committed["replayed"], false);
    // The cancelled script may already be detached; either way no late words
    // can produce a fresh Store turn or memory after withdrawal.
    let _ = complete(late);
    assert_eq!(f.settled(&original).await?["status"], "revoked");
    f.refresh()?;
    *f.app.last_input.lock().unwrap() = Instant::now() - Duration::from_secs(2);
    let next = f.turn("independent", "fresh ocean");
    let second = f.app.submit_turn_v2(&next).await?;
    let call = f.call().await?;
    let generation = second["generation"].clone();
    let replay = f.app.commit_forget_confirmation_v2(&confirmation).await?;
    assert_eq!(replay["replayed"], true);
    assert!(replay.get("runtime_cleanup").is_none());
    assert_eq!(
        f.app.forget_confirmation_status_v2(&confirmation).await?,
        replay
    );
    assert!(
        !*f.app.running.lock().unwrap()[s(&second, "request_id")]
            .cancellation
            .borrow()
    );
    assert_eq!(
        f.app.stores.lock().unwrap()[&f.id.namespace].session(&f.id.session_id)?["generation"],
        generation
    );
    let revoked = f.app.submit_turn_v2(&original).await?;
    assert_eq!(revoked["status"], "revoked");
    assert!(!revoked.to_string().contains("PRIVATE"));
    let mut another = confirmation.clone();
    another.confirmation_id = "other-tab".into();
    assert_eq!(
        f.app.forget_confirmation_status_v2(&another).await?["status"],
        "not_found"
    );
    assert!(f.app.commit_forget_confirmation_v2(&another).await.is_err());
    complete(call)?;
    assert_eq!(f.settled(&next).await?["teaching"]["state"], "completed");
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn v2_setup_failure_rolls_back_source_receipt_and_queue_before_model() -> Result<()> {
    let mut f = Fixture::new()?;
    {
        let stores = f.app.stores.lock().unwrap();
        stores[&f.id.namespace].db.execute_batch(
            "CREATE TEMP TRIGGER injected_stream_failure BEFORE INSERT ON tutor_streams
             BEGIN SELECT RAISE(ABORT,'synthetic disk failure'); END;",
        )?;
    }
    let intent = f.turn("failed-transaction", "this must not partly commit");
    assert!(f.app.submit_turn_v2(&intent).await.is_err());
    let lookup = SubmissionLookupV2 {
        schema_version: 2,
        identity: intent.identity.clone(),
        client_submission_id: intent.client_submission_id.clone(),
    };
    assert_eq!(
        f.app.submission_status_v2(&lookup).await?["status"],
        "not_found"
    );
    {
        let stores = f.app.stores.lock().unwrap();
        let store = &stores[&f.id.namespace];
        for table in [
            "submission_receipts_v2",
            "teaching_outbox_v2",
            "provider_runs",
            "events",
            "turns",
        ] {
            assert_eq!(
                store
                    .one(&format!("SELECT COUNT(*) AS n FROM {table}"), [])?
                    .unwrap()["n"],
                0
            );
        }
        assert_eq!(store.session(&f.id.session_id)?["generation"], 1);
    }
    assert!(f.calls.try_recv().is_err());
    f.app.close().await;
    Ok(())
}

pub(in crate::server) struct LiveHttp {
    address: std::net::SocketAddr,
    client: reqwest::Client,
    token: String,
    task: JoinHandle<std::io::Result<()>>,
}
impl LiveHttp {
    pub(in crate::server) async fn new(app: &Arc<Workstation>) -> Result<Self> {
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = socket.local_addr()?;
        let app = app.clone();
        let token = app.token.clone();
        let task = tokio::spawn(async move { axum::serve(socket, router(app)).await });
        Ok(Self {
            address,
            token,
            task,
            client: reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_secs(3))
                .build()?,
        })
    }
    pub(in crate::server) async fn request(
        &self,
        method: &str,
        path: &str,
        body: &Value,
    ) -> Result<(u16, Value)> {
        let response = self
            .client
            .request(
                reqwest::Method::from_bytes(method.as_bytes())?,
                format!("http://{}{path}", self.address),
            )
            .header("cookie", format!("ai_tutor_local={}", self.token))
            .json(body)
            .send()
            .await?;
        let status = response.status().as_u16();
        Ok((status, response.json().await?))
    }
    // Write an actual HTTP request, but never read its successful response.
    // The caller waits for a durable side effect before dropping the socket.
    pub(in crate::server) async fn unread_post(
        &self,
        path: &str,
        body: &Value,
    ) -> Result<tokio::net::TcpStream> {
        use tokio::io::AsyncWriteExt;
        let data = body.to_string();
        let headers = format!(
            "POST {path} HTTP/1.1\r\nHost: {}\r\nCookie: ai_tutor_local={}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            self.address,
            self.token,
            data.len()
        );
        let mut stream = tokio::net::TcpStream::connect(self.address).await?;
        stream.write_all(headers.as_bytes()).await?;
        stream.write_all(data.as_bytes()).await?;
        Ok(stream)
    }
}
impl Drop for LiveHttp {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn e12_handoff_http_unread_success_recovers_without_another_send() -> Result<()> {
    let mut f = Fixture::new()?;
    let http = LiveHttp::new(&f.app).await?;
    let path = format!("/api/sessions/{}/turns", f.id.session_id);
    let intent = f.turn("lost-tcp-response", "  活动原话保留换行\n");
    let socket = http
        .unread_post(&path, &serde_json::to_value(&intent)?)
        .await?;
    let call = f.call().await?; // Store committed, worker handed off, no HTTP response read.
    drop(socket);
    let lookup = json!({"schema_version":2,"identity":intent.identity,"client_submission_id":intent.client_submission_id});
    let (status, saved) = http
        .request("POST", "/api/learning/submissions/status", &lookup)
        .await?;
    assert_eq!(status, 200, "{saved}");
    assert_eq!(saved["status"], "accepted");
    let (status, replay) = http
        .request("POST", &path, &serde_json::to_value(&intent)?)
        .await?;
    assert_eq!(status, 200, "{replay}");
    assert_eq!(replay["request_id"], saved["request_id"]);
    assert_eq!(replay["replayed"], true);
    assert!(f.calls.try_recv().is_err());
    let mut wrong = serde_json::to_value(&intent)?;
    wrong["text"] = json!("different payload");
    let (status, body) = http.request("POST", &path, &wrong).await?;
    assert_eq!(status, 409);
    assert_eq!(body["code"], "submission_payload_conflict");
    assert_eq!(body["schema_version"], 2);
    complete(call)?;
    assert_eq!(f.settled(&intent).await?["teaching"]["state"], "completed");
    f.refresh()?;
    let preview_request =
        json!({"identity":f.id,"mode":"withdraw_source","target_id":saved["event_id"]});
    let (status, preview) = http
        .request("POST", "/api/learning/forget/preview", &preview_request)
        .await?;
    assert_eq!(status, 200, "{preview}");
    let confirm = json!({"schema_version":2,"confirmation_id":"unread-confirmation","identity":f.id,
        "mode":"withdraw_source","target_id":saved["event_id"],"preview_digest":preview["preview_digest"]});
    let socket = http
        .unread_post("/api/learning/forget/commit", &confirm)
        .await?;
    let (status, committed) = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            let response = http
                .request("POST", "/api/learning/forget/status", &confirm)
                .await?;
            if response.1["status"] == "committed" {
                return Ok::<_, anyhow::Error>(response);
            }
            ensure!(
                response.0 == 200,
                "unexpected confirmation status: {:?}",
                response
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    drop(socket);
    assert_eq!(status, 200);
    assert_eq!(committed["replayed"], true);
    let (_, replay) = http
        .request("POST", "/api/learning/forget/commit", &confirm)
        .await?;
    assert_eq!(replay, committed);
    assert!(replay.get("runtime_cleanup").is_none());
    let (_, withdrawn) = http
        .request("POST", "/api/learning/submissions/status", &lookup)
        .await?;
    assert_eq!(withdrawn["status"], "revoked");
    assert!(!withdrawn.to_string().contains("活动原话"));
    let mut other = confirm;
    other["confirmation_id"] = json!("different-tab");
    assert_eq!(
        http.request("POST", "/api/learning/forget/status", &other)
            .await?
            .1["status"],
        "not_found"
    );
    assert_eq!(f.app.provider.status()["metrics"]["requests"], 1);
    f.app.close().await;
    Ok(())
}

#[tokio::test]
async fn e12_handoff_http_question_versions_and_receipt_access_are_explicit() -> Result<()> {
    let mut f = Fixture::new()?;
    let http = LiveHttp::new(&f.app).await?;
    let url = format!("http://{}/api/learning/submissions/status", http.address);
    assert_eq!(
        http.client
            .post(&url)
            .json(&json!({}))
            .send()
            .await?
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        http.client
            .post(&url)
            .header("cookie", format!("ai_tutor_local={}", http.token))
            .header("origin", "http://unrelated.invalid")
            .json(&json!({}))
            .send()
            .await?
            .status()
            .as_u16(),
        403
    );
    let (status, state) = http.request("GET", "/api/state", &json!({})).await?;
    assert_eq!(status, 200);
    assert_eq!(
        state["capabilities"]["confirmed_input"]["contract_version"],
        "confirmed_input_v1"
    );
    assert_eq!(
        state["capabilities"]["submission_recovery"]["contract_version"],
        "learning_submission_v2"
    );
    // Existing typed v1 publication is still usable alongside explicit v2 operations.
    let (status, old) = http
        .request(
            "POST",
            "/api/learning/questions",
            &json!({"identity":f.id,"text":"old question"}),
        )
        .await?;
    assert_eq!(status, 200, "{old}");
    let (status,q)=http.request("POST","/api/learning/questions",&json!({"schema_version":2,"identity":f.id,
        "operation":{"kind":"replace","question":{"event_id":old["event_id"],"event_version":old["event_version"]},"text":"½ + ⅓ = ?"}})).await?;
    assert_eq!(status, 200, "{q}");
    let question = json!({"event_id":q["question"]["event_id"],"event_version":q["question"]["event_version"]});
    let answer = json!({"schema_version":2,"identity":f.id,"client_submission_id":"answer-http",
        "text":" 2/5\n","input_origin":{"kind":"typed"},"question":question,"revision":{"kind":"initial"},"hint":null});
    let (status, receipt) = http
        .request("POST", "/api/learning/answers", &answer)
        .await?;
    assert_eq!(status, 200, "{receipt}");
    assert_eq!(receipt["teaching"]["state"], "not_requested");
    let mut untrusted = answer.clone();
    untrusted["input_origin"]["transcript"] = json!("self-attested original");
    assert_eq!(
        http.request("POST", "/api/learning/answers", &untrusted)
            .await?
            .0,
        400
    );
    let mut unsupported = answer.clone();
    unsupported["schema_version"] = json!(3);
    assert_eq!(
        http.request("POST", "/api/learning/answers", &unsupported)
            .await?
            .0,
        400
    );
    let mut changed = answer.clone();
    changed["text"] = json!("5/6");
    assert_eq!(
        http.request("POST", "/api/learning/answers", &changed)
            .await?
            .1["code"],
        "submission_payload_conflict"
    );
    let (status, detail) = http
        .request(
            "POST",
            "/api/learning/questions/detail",
            &json!({"schema_version":2,"identity":f.id,"question":question}),
        )
        .await?;
    assert_eq!(status, 200, "{detail}");
    assert_eq!(detail["attempts"][0]["answer_text"], " 2/5\n");
    let (status, page) = http
        .request(
            "POST",
            "/api/learning/evidence",
            &json!({"schema_version":2,"identity":f.id,"before":null,"limit":8}),
        )
        .await?;
    assert_eq!(status, 200, "{page}");
    assert_eq!(page["records"][0]["evidence_kind"], "direct_answer");
    assert_eq!(page["records"][0]["support_level"], "unknown");
    assert_eq!(page["ability_assessment"], "not_inferred");
    let (status, history) = http
        .request(
            "POST",
            "/api/learning/questions/history",
            &json!({"schema_version":2,"identity":f.id,"before":null,"limit":8}),
        )
        .await?;
    assert_eq!(status, 200, "{history}");
    assert_eq!(history["questions"].as_array().unwrap().len(), 2);
    let turn = serde_json::to_value(f.turn("wrong-path", "not sent"))?;
    assert_eq!(
        http.request("POST", "/api/sessions/not-the-current-session/turns", &turn)
            .await?
            .0,
        400
    );
    assert_eq!(f.app.provider.status()["metrics"]["requests"], 0);
    assert!(f.calls.try_recv().is_err());
    f.app.close().await;
    Ok(())
}
