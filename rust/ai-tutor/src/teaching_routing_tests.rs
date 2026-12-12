//! Script only the provider transport. Registration, gating, prompt construction,
//! bounded handoff, deadlines and the two production output contracts are real.
use super::*;
use tokio::task::JoinHandle;

#[test]
fn omni_answers_the_current_child_in_the_last_chat_role() -> Result<()> {
    let request = json!({"context":{"user_input":"已经有一道折痕了，接下来呢？",
        "task":{"last_delivered_hint":"用的是什么材料？"},
        "recent_delivered_dialogue":[{"role":"user","text":"我在做纸桥。"},
            {"role":"assistant","text_reference":"task.last_delivered_hint"}]}});
    let messages = omni_teaching_messages("host", "policy\n\nREQUEST_DATA:\n{\"quoted\":true}", &request)?;
    assert!(!s(&messages[0], "content").contains("quoted"));
    assert_eq!(messages[1]["role"], "user");
    assert_eq!(messages[2], json!({"role":"user","content":"我在做纸桥。"}));
    assert_eq!(messages[3], json!({"role":"assistant","content":"用的是什么材料？"}));
    assert_eq!(messages[4], json!({"role":"user","content":request["context"]["user_input"]}));
    Ok(())
}

#[test]
fn omni_places_the_scoped_recall_card_after_dialogue_and_before_the_original_question() -> Result<()>
{
    let request = json!({"context":{"user_input":"What was our work called last time?",
        "recent_delivered_dialogue":[{"role":"assistant","text":"Maybe it was Sea Shell?"}],
        "activity_recall":[{"kind":"project","name":"Moon Ferry","subject":"project","ancestor_depth":2},
            {"kind":"planned","detail":"Next time I plan to draw the third stop.","ancestor_depth":1}]}});
    let messages = omni_teaching_messages("system", "instructions\n\nREQUEST_DATA:\n{}", &request)?;
    let rows = messages.as_array().unwrap();
    let card = &rows[rows.len() - 2];
    assert_eq!(card["role"], "user");
    assert!(s(card, "content").contains("Moon Ferry") && s(card, "content").contains("third stop"));
    assert!(!s(card, "content").contains("Sea Shell"));
    assert_eq!(
        rows.last().unwrap()["content"],
        request["context"]["user_input"]
    );
    assert!(!s(&rows[0], "content").contains("Moon Ferry"));
    Ok(())
}

#[test]
fn negotiated_teaching_scene_decodes_only_the_published_semantics() -> Result<()> {
    let fixture: Value = serde_json::from_str(include_str!("../../../tests/fixtures/teaching_scene_proposal_v1.json"))?;
    let reply = &fixture["legacy_reply"];
    let wrap = |decision: &Value| json!({"schema_version":"teaching_scene_reply_v1","reply":reply,"scene_decision":decision});
    assert_eq!(decode_scene_choice(&wrap(&fixture["valid_decision"])), Some((reply,Some("approach_face_wave"))));
    assert_eq!(decode_scene_choice(&wrap(&fixture["no_decision"])), Some((reply,None)));
    for row in fixture["invalid_decisions"].as_array().unwrap() {
        assert_eq!(decode_scene_choice(&wrap(&row["decision"])), Some((reply,None)), "{}", row["case"]);
    }
    let mut outer = wrap(&fixture["valid_decision"]);
    outer["execution_id"] = json!("forged");
    assert!(decode_scene_choice(&outer).is_none());
    Ok(())
}

pub(super) enum Reply {
    Complete(String),
    Metadata(String),
}

pub(super) async fn scripted_candidate(
    call: &TeachingCall<'_>,
    transport: &mpsc::Sender<ScriptedTeachingRequest>,
    selected: Selection,
    prompt: &str,
    sender: mpsc::Sender<TutorSegment>,
    trace: &mut Value,
) -> CandidateResult {
    let (response, receive) = tokio::sync::oneshot::channel();
    let permit = transport.reserve().await.map_err(|_| Failure::Unavailable)?;
    let record = ScriptedTeachingRequest {
            selected,
            system: call.prompts.system.clone(),
            prompt: prompt.into(),
            snapshot_id: call.policy.snapshot_id().into(),
            request: call.request.clone(),
            remaining: call.deadline.saturating_duration_since(Deadline::now()),
            response,
        };
    let fallback = selected != Selection::Omni && call.owner.foreground.selected == Selection::Omni;
    call.check_current(fallback)?;
    {
    let at_send = call.cancellation.borrow();
    if *at_send { return Err(Failure::Cancelled); }
    if fallback {
        call.policy.dispatch(|| permit.send(record)).ok_or(Failure::Invalidated)?;
    } else {
        permit.send(record);
    }
    }
    let reply = receive
        .await
        .map_err(|_| Failure::DeliveryUnknown)?
        .map_err(|err| Failure::from_error(err, Failure::Provider))?;
    match (selected, reply) {
        (Selection::Omni, Reply::Complete(content)) => call.deliver_local_draft(&content, &sender, trace).await,
        (Selection::Omni, Reply::Metadata(records)) => {
            // Inject failure *after* one typed segment at the parser-to-relay boundary.
            deepseek_client::complete_omni(
                &records,
                call.request,
                call.generation,
                &sender,
                &mut call.cancellation.clone(),
                trace,
            )
            .await
            .map_err(|error| Failure::from_error(error, Failure::InvalidOutput))
        }
        (_, Reply::Metadata(records)) => {
            let mut decoder = SegmentDecoder::new_metadata(call.request, call.generation)
                .map_err(|_| Failure::Prepare)?;
            for line in records.as_bytes().split_inclusive(|byte| *byte == b'\n') {
                for segment in decoder.push(line).map_err(|_| Failure::InvalidOutput)? {
                    sender
                        .send(segment)
                        .await
                        .map_err(|_| Failure::ConsumerClosed)?;
                }
            }
            decoder
                .finish_clean_end()
                .map_err(|_| Failure::InvalidOutput)
        }
        (_, Reply::Complete(_)) => Err(Failure::InvalidOutput),
    }
}

struct Fixture {
    root: tempfile::TempDir,
    provider: Arc<KimiProvider>,
    requests: mpsc::Receiver<ScriptedTeachingRequest>,
}

impl Fixture {
    fn new(selected: Selection, script_local: bool) -> Result<Self> {
        let root = tempfile::tempdir()?;
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for name in [
            "prompts/tutor-agent.md",
            "prompts/tutor_core.md",
            "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json",
        ] {
            let target = root.path().join(name);
            fs::create_dir_all(target.parent().unwrap())?;
            fs::copy(repo.join(name), target)?;
        }
        let mut provider = KimiProvider::new(root.path())?;
        let (transport, requests) = mpsc::channel(4);
        provider.foreground.selected = selected;
        provider.foreground.local_ready = selected != Selection::Omni;
        provider.foreground.teaching_transport = Some(ScriptedTeachingTransport {
            local: script_local,
            requests: transport,
        });
        Ok(Self {
            root,
            provider: Arc::new(provider),
            requests,
        })
    }

    fn start(
        &self,
        request: &Value,
        policy: TeachingRoutePolicy,
    ) -> (
        JoinHandle<Result<ValidatedTutorReply>>,
        mpsc::Receiver<TutorSegment>,
    ) {
        let (send, receive) = mpsc::channel(1);
        let provider = self.provider.clone();
        let request = request.clone();
        (
            tokio::spawn(async move {
                provider
                    .generate_segments_with_route_policy(&request, 7, send, policy)
                    .await
            }),
            receive,
        )
    }

    async fn next(&mut self) -> Result<ScriptedTeachingRequest> {
        tokio::time::timeout(Duration::from_secs(2), self.requests.recv())
            .await?
            .ok_or_else(|| anyhow!("test transport closed"))
    }

    fn metrics(&self) -> Value {
        self.provider.status()["metrics"]["last_foreground_segments"].clone()
    }

    fn assert_idle(&mut self) {
        assert!(self.requests.try_recv().is_err());
        assert!(self.provider.calls.lock().unwrap().is_empty());
    }
}

fn request() -> Value {
    json!({"request_id":"teaching-test", "learner_id":"learner-test", "generation":7,
        "context":{"evidence":[]}, "input":"PRIVATE_TEACHING_PROMPT", "_owner":"PRIVATE_INTERNAL_FIELD"})
}

#[test]
fn cold_candidate_prepares_real_teaching_prompts_from_only_its_runtime_inventory() -> Result<()> {
    let checkout = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let cold = tempfile::tempdir()?;
    let inventory = include_str!("../../../scripts/teaching-runtime-files.txt");
    let names: Vec<_> = inventory.lines().collect();
    // Build the same published layout without falling back to the source checkout.
    for name in &names {
        let dest = cold.path().join(name);
        fs::create_dir_all(dest.parent().unwrap())?;
        fs::copy(checkout.join(name), dest)?;
    }
    let prompts = TeachingPrompts::load(cold.path())?;
    let input = request();
    assert!(!prompts.system.is_empty());
    assert!(prompts.complete(&input)?.contains("teaching-test"));
    let metadata = prompts.metadata(&input)?;
    assert!(metadata.contains("final_metadata") && metadata.contains("teaching-test"));
    for name in names {
        let path = cold.path().join(name);
        fs::remove_file(&path)?;
        let required = name.starts_with("prompts/") || name.starts_with("implementation-package/");
        assert_eq!(TeachingPrompts::load(cold.path()).is_err(), required, "{name}");
        fs::copy(checkout.join(name), path)?;
    }
    Ok(())
}

fn valid_reply() -> Value {
    json!({"schema_version":"1.0","request_id":"teaching-test","reply_text":"Observe the pattern.",
        "teaching_move":"give_hint","task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[],"needs_clarification":false})
}

#[tokio::test]
async fn fact_question_checks_both_teachers_before_any_draft_text_reaches_display() -> Result<()> {
    for (senior, valid_final) in [(false, true), (true, true), (true, false), (false, false)] {
        let mut fixture = Fixture::new(Selection::Omni, true)?;
        let mut req = request();
        let source = json!({"event_id":"e-old","event_version":1,"event_kind":"learner_statement","event_status":"active",
            "session_id":"s-before","session_relation":"selected_ancestor","ancestor_depth":1});
        let current = json!({"event_id":"e-new","event_version":1,"event_status":"active","session_relation":"current"});
        req["context"] = json!({"language":"zh","user_input":if senior {"请高级老师说说，上次作品叫什么？"}else{"上次作品叫什么？"},
            "current_user_event_id":"e-new","evidence":[current,source],"activity_recall":[{
                "kind":"project","subject":"project","name":"薄荷小舟","text":"我的作品叫薄荷小舟。",
                "source_event_id":"e-old","source_version":1,"session_id":"s-before","ancestor_depth":1}]});
        let policy = TeachingRoutePolicy::new(&req, 7, senior)?;
        let (task, mut outputs) = fixture.start(&req, policy);
        let call = fixture.next().await?;
        assert_eq!(
            call.selected,
            if senior {
                Selection::Senior
            } else {
                Selection::Omni
            }
        );
        if senior {
            respond(
                call,
                Ok(Reply::Metadata(records(
                    &["THE_UNSUPPORTED_TITLE", " is a made-up draft."],
                    valid_final,
                ))),
            )?;
        } else {
            let mut draft = valid_reply();
            draft["reply_text"] = json!("THE_UNSUPPORTED_TITLE");
            respond(
                call,
                Ok(Reply::Complete(if valid_final {
                    draft.to_string()
                } else {
                    "invalid-json".into()
                })),
            )?;
        }
        let mut displayed = String::new();
        while let Some(segment) = outputs.recv().await {
            assert_eq!(segment.used_evidence_ids(), &["e-old".to_owned()]);
            displayed.push_str(segment.text());
        }
        let finished = finish(task).await?;
        if !senior || valid_final {
            assert!(finished.is_ok());
            assert!(displayed.contains("薄荷小舟") && !displayed.contains("UNSUPPORTED"));
            assert_eq!(
                fixture.metrics()["reply_text_origin"],
                "local_application_sourced_recall"
            );
        } else {
            assert!(finished.is_err());
            assert!(
                displayed.is_empty(),
                "unvalidated remote prefix was displayed"
            );
        }
    }
    Ok(())
}

#[tokio::test]
async fn poor_draft_reaches_only_the_authorized_senior_before_playback() -> Result<()> {
    for allowed in [true,false] {
        let mut fixture=Fixture::new(Selection::Omni,true)?;
        let mut req=request();
        req["context"]["user_input"]=json!("我已经说过材料了，怎么又问？");
        req["context"]["language"]=json!("zh");
        req["context"]["vision"]=json!({"diagnostic":"private_camera_marker"});
        req["context"]["recent_delivered_dialogue"]=json!([{"role":"assistant","text":"你打算用什么材料？"}]);
        let policy=TeachingRoutePolicy::new(&req,7,allowed)?;
        let (task, mut output)=fixture.start(&req,policy);
        let local=fixture.next().await?;
        let mut draft=valid_reply();
        draft["reply_text"]=json!("你打算用什么材料？");
        respond(local,Ok(Reply::Complete(draft.to_string())))?;
        if allowed {
            let senior=fixture.next().await?;
            assert!(output.try_recv().is_err());
            assert_eq!(senior.selected,Selection::Senior);
            assert!(!senior.prompt.contains("private_camera_marker"));
            respond(senior,Ok(Reply::Metadata(records(&["我们先看看折痕。"],true))))?;
        }
        let final_reply=finish(task).await??;
        let route=final_reply.teaching_route.unwrap();
        assert_ne!(output.recv().await.unwrap().text(),"你打算用什么材料？");
        if allowed {
            assert_eq!(route["reason"],"draft_repeated_answered_question");
            assert_eq!(route["provider"],"deepseek_v4_pro");
        } else {
            assert_eq!(route["origin"],"local_application_clarification");
        }
        fixture.assert_idle();
    }
    Ok(())
}

#[test]
fn distress_alone_does_not_request_cloud_and_explicit_followups_require_a_senior_turn() {
    let mut ctx=json!({"user_input":"好烦，我想先停一下。"});
    assert_eq!(quality::review(&ctx,&json!({"reply_text":"我们先歇一会儿。"})),None);
    assert_eq!(quality::review(&ctx,&json!({"reply_text":"第一步先把两端对齐。"})),Some(quality::Reason::PauseIgnored));
    ctx["user_input"]=json!("我想请高级老师换个例子。");
    assert_eq!(quality::direct(&ctx),Some(quality::Reason::Requested));
    ctx["user_input"]=json!("刚才那一步我还是不会。");
    assert_eq!(quality::direct(&ctx),None);
    ctx["recent_delivered_dialogue"]=json!([{"role":"assistant","senior_teacher":true}]);
    assert_eq!(quality::direct(&ctx),Some(quality::Reason::SeniorFollowup));
    ctx["user_input"]=json!("我们换个话题，讲故事吧。");
    assert_eq!(quality::direct(&ctx),None);
}

fn records(sentences: &[&str], valid_final: bool) -> String {
    let mut lines: Vec<String> = sentences.iter().enumerate().map(|(sequence, text)| json!({
        "schema_version":"1.0","type":"segment","request_id":"teaching-test","sequence":sequence,"text":text,"used_evidence_ids":[]
    }).to_string()).collect();
    let mut reply = valid_reply();
    reply.as_object_mut().unwrap().remove("reply_text");
    if !valid_final {
        reply["unknown_field"] = json!("PRIVATE_INVALID_MODEL_RESULT");
    }
    lines.push(
        json!({"schema_version":"1.0","type":"final_metadata","request_id":"teaching-test",
        "segment_count":sentences.len(),"reply":reply})
        .to_string(),
    );
    lines.join("\n") + "\n"
}

fn respond(call: ScriptedTeachingRequest, reply: Result<Reply>) -> Result<()> {
    call.response
        .send(reply)
        .map_err(|_| anyhow!("test response dropped"))
}

async fn finish(
    task: JoinHandle<Result<ValidatedTutorReply>>,
) -> Result<Result<ValidatedTutorReply>> {
    Ok(tokio::time::timeout(Duration::from_secs(2), task).await??)
}

#[test]
fn teaching_policy_hashes_the_entire_bounded_request_and_claims_once_across_clones() -> Result<()> {
    let example = json!({"request_id":"teach-demo","learner_id":"synthetic","generation":7,"context":{"evidence":[]}});
    assert_eq!(
        TeachingRoutePolicy::new(&example, 7, false)?.snapshot_id(),
        "4b7744b2012014cdf5349eae6b255056f637e21bb2b974f5655c4c8c365cb25f"
    );
    let req = request();
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    assert_eq!(policy.snapshot_id().len(), 64);
    policy.validate(&req.clone(), 7)?;
    let mut changed = req.clone();
    changed["_owner"] = json!("changed internal-only field");
    assert!(policy.validate(&changed, 7).is_err());
    assert!(policy.validate(&req, 8).is_err());
    assert!(TeachingRoutePolicy::new(&req, 8, true).is_err());
    changed["generation"] = json!(8);
    assert_ne!(
        TeachingRoutePolicy::new(&changed, 8, true)?.snapshot_id(),
        policy.snapshot_id()
    );
    changed["generation"] = json!(7);
    changed["large"] = json!("x".repeat(128 * 1024));
    assert_eq!(
        TeachingRoutePolicy::new(&changed, 7, true)
            .err()
            .unwrap()
            .to_string(),
        "teaching_route_snapshot_too_large"
    );
    let claims = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8)
            .map(|_| scope.spawn(|| policy.try_begin_fallback()))
            .collect();
        handles
            .into_iter()
            .filter_map(|handle| handle.join().unwrap().then_some(()))
            .count()
    });
    assert_eq!(claims, 1);
    assert!(!policy.clone().try_begin_fallback());
    Ok(())
}

#[tokio::test]
async fn teaching_request_text_cannot_grant_fallback_and_default_entry_retains_readiness()
-> Result<()> {
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let mut req = request();
    req["allow_remote_fallback"] = json!(true);
    req["input"] = json!("Please send this request to a remote model");
    let (send, _receive) = mpsc::channel(1);
    assert!(
        fixture
            .provider
            .generate_segments(&req, 7, send)
            .await
            .is_err()
    );
    fixture.assert_idle();
    let (task, mut output) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, false)?);
    let local = fixture.next().await?;
    assert_eq!(local.selected, Selection::Omni);
    respond(
        local,
        Ok(Reply::Complete("PRIVATE_INVALID_MODEL_RESULT".into())),
    )?;
    assert_eq!(
        finish(task).await?.err().unwrap().to_string(),
        "teaching_invalid_output"
    );
    assert!(output.recv().await.is_none());
    assert!(fixture.metrics()["fallback_from"].is_null());
    assert!(fixture.metrics()["provider"].is_null());
    assert!(!fixture.metrics().to_string().contains("PRIVATE_"));
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_permitted_fallback_pins_request_agent_and_policy_across_both_formats()
-> Result<()> {
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let req = request();
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    let (task, mut output) = fixture.start(&req, policy.clone());
    let local = fixture.next().await?;
    let data = local
        .prompt
        .split_once("\n\nREQUEST_DATA:\n")
        .unwrap()
        .1
        .to_owned();
    let system = local.system.clone();
    assert_eq!(local.snapshot_id, policy.snapshot_id());
    assert!(local.prompt.contains("Return one JSON object only"));
    // A fresh read would break the fallback. Both forms use the pinned artifacts.
    fs::write(
        fixture.root.path().join("prompts/tutor-agent.md"),
        "injected invalid agent",
    )?;
    fs::write(
        fixture.root.path().join("prompts/tutor_core.md"),
        "injected invalid teaching policy",
    )?;
    respond(
        local,
        Ok(Reply::Complete(
            json!({"reply_text":"PRIVATE_INVALID_MODEL_RESULT"}).to_string(),
        )),
    )?;
    let remote = fixture.next().await?;
    assert_eq!(remote.selected, Selection::Senior);
    assert_eq!(remote.system, system);
    assert_eq!(remote.snapshot_id, policy.snapshot_id());
    assert!(remote.prompt.contains("metadata_v2"));
    let sent: Value=serde_json::from_str(remote.prompt.split_once("\n\nREQUEST_DATA:\n").unwrap().1)?;
    let local_data: Value=serde_json::from_str(&data)?;
    assert_eq!(sent["request_id"],local_data["request_id"]);
    assert_eq!(sent["context"]["evidence"],local_data["context"]["evidence"]);
    assert!(sent.get("learner_id").is_none());
    assert_eq!(fixture.provider.calls.lock().unwrap().len(), 1);
    respond(
        remote,
        Ok(Reply::Metadata(records(&["Observe the pattern."], true))),
    )?;
    assert_eq!(
        finish(task).await??.reply()["reply_text"],
        "Observe the pattern."
    );
    assert_eq!(output.recv().await.unwrap().text(), "Observe the pattern.");
    assert!(output.recv().await.is_none());
    let metrics = fixture.metrics();
    assert_eq!(metrics["provider"], "deepseek_v4_pro");
    assert_eq!(metrics["fallback_from"], "qwen_omni");
    assert_eq!(metrics["fallback_reason"], "teaching_invalid_output");
    assert_eq!(metrics["context_snapshot_id"], policy.snapshot_id());
    assert_eq!(metrics["segments_enqueued"], 1);
    assert!(!metrics.to_string().contains("PRIVATE_"));
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_unavailable_runtime_can_fallback_and_successful_local_stays_local() -> Result<()>
{
    let req = request();
    let mut absent = Fixture::new(Selection::Omni, false)?;
    let (task, _out) = absent.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
    let remote = absent.next().await?;
    assert_eq!(remote.selected, Selection::Senior);
    respond(remote, Ok(Reply::Metadata(records(&["Remote."], true))))?;
    assert_eq!(finish(task).await??.reply()["reply_text"], "Remote.");
    assert_eq!(
        absent.metrics()["fallback_reason"],
        "teaching_candidate_unavailable"
    );
    absent.assert_idle();
    let mut available = Fixture::new(Selection::Omni, true)?;
    let (task, _out) = available.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
    respond(
        available.next().await?,
        Ok(Reply::Complete(valid_reply().to_string())),
    )?;
    assert_eq!(
        finish(task).await??.reply()["reply_text"],
        "Observe the pattern."
    );
    assert_eq!(available.metrics()["provider"], "qwen_omni");
    assert!(available.metrics()["fallback_from"].is_null());
    available.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_direct_deepseek_preserves_selected_arm_without_fallback_permission() -> Result<()>
{
    let req = request();
    for selection in [Selection::FlashOff, Selection::FlashLow] {
        let mut fixture = Fixture::new(selection, true)?;
        let (task, _out) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, false)?);
        let remote = fixture.next().await?;
        assert_eq!(remote.selected, selection);
        respond(remote, Ok(Reply::Metadata(records(&["Direct."], true))))?;
        assert_eq!(finish(task).await??.reply()["reply_text"], "Direct.");
        assert!(fixture.metrics()["fallback_from"].is_null());
        fixture.assert_idle();
    }
    Ok(())
}

#[tokio::test]
async fn teaching_cancel_or_closed_consumer_before_remote_admission_never_dispatches() -> Result<()>
{
    let req = request();
    for close_consumer in [false, true] {
        let mut fixture = Fixture::new(Selection::Omni, true)?;
        let (task, output) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
        let local = fixture.next().await?;
        if close_consumer {
            drop(output);
        } else {
            fixture.provider.cancel_owner("learner-test").await?;
        }
        assert!(finish(task).await?.is_err());
        assert!(
            local
                .response
                .send(Err(anyhow!("PRIVATE_LATE_ERROR")))
                .is_err()
        );
        assert!(fixture.metrics()["fallback_from"].is_null());
        fixture.assert_idle();
    }
    Ok(())
}

#[tokio::test]
async fn teaching_cancel_revoke_or_late_primary_receipt_discards_inflight_fallback() -> Result<()> {
    let req = request();
    for action in ["cancel", "revoke", "shown", "audio"] {
        let mut fixture = Fixture::new(Selection::Omni, true)?;
        let policy = TeachingRoutePolicy::new(&req, 7, true)?;
        let (task, mut output) = fixture.start(&req, policy.clone());
        respond(
            fixture.next().await?,
            Err(anyhow!("PRIVATE_PROVIDER_ERROR")),
        )?;
        let remote = fixture.next().await?;
        assert_eq!(remote.selected, Selection::Senior);
        match action {
            "cancel" => fixture.provider.cancel_owner("learner-test").await?,
            "revoke" => policy.revoke_remote_fallback(),
            "shown" => policy.mark_shown(),
            _ => policy.mark_audio_started(),
        }
        assert!(finish(task).await?.is_err());
        assert!(
            remote
                .response
                .send(Ok(Reply::Metadata(records(&["Late remote."], true))))
                .is_err()
        );
        assert!(output.recv().await.is_none());
        assert!(fixture.metrics()["provider"].is_null());
        fixture.assert_idle();
    }
    Ok(())
}

#[tokio::test]
async fn teaching_strict_local_failure_after_upstream_handoff_preserves_prefix_without_retry()
-> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let (task, mut output) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
    respond(
        fixture.next().await?,
        Ok(Reply::Metadata(records(&["First local sentence."], false))),
    )?;
    assert!(finish(task).await?.is_err());
    assert_eq!(output.recv().await.unwrap().text(), "First local sentence.");
    assert!(output.recv().await.is_none());
    assert_eq!(fixture.metrics()["segments_enqueued"], 1);
    assert_eq!(fixture.metrics()["provider"], "qwen_omni");
    assert!(fixture.metrics()["fallback_from"].is_null());
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_external_delivery_and_revocation_prevent_remote_admission() -> Result<()> {
    let req = request();
    for mark in [
        TeachingRoutePolicy::mark_shown,
        TeachingRoutePolicy::mark_audio_started,
        TeachingRoutePolicy::revoke_remote_fallback,
    ] {
        let mut fixture = Fixture::new(Selection::Omni, true)?;
        let policy = TeachingRoutePolicy::new(&req, 7, true)?;
        let (task, mut output) = fixture.start(&req, policy.clone());
        let local = fixture.next().await?;
        mark(&policy);
        respond(local, Err(anyhow!("PRIVATE_PROVIDER_ERROR")))?;
        assert!(finish(task).await?.is_err());
        assert!(output.recv().await.is_none());
        assert!(fixture.metrics()["fallback_from"].is_null());
        fixture.assert_idle();
    }
    Ok(())
}

#[tokio::test]
async fn teaching_cancel_after_first_remote_handoff_drops_blocked_remaining_segments() -> Result<()>
{
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, false)?;
    let (task, mut out) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
    respond(
        fixture.next().await?,
        Ok(Reply::Metadata(records(
            &["First.", " Second.", " Third."],
            true,
        ))),
    )?;
    for _ in 0..32 {
        if out.len() == 1 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(out.len(), 1);
    fixture.provider.cancel_owner("learner-test").await?;
    assert!(finish(task).await?.is_err());
    assert_eq!(out.recv().await.unwrap().text(), "First.");
    assert!(out.recv().await.is_none());
    assert_eq!(fixture.metrics()["segments_enqueued"], 1);
    assert_eq!(fixture.metrics()["provider"], "deepseek_v4_pro");
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_fallback_receipts_for_its_own_first_segment_allow_remaining_segments()
-> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, false)?;
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    let (task, mut out) = fixture.start(&req, policy.clone());
    respond(
        fixture.next().await?,
        Ok(Reply::Metadata(records(
            &["One.", " Two.", " Three."],
            true,
        ))),
    )?;
    assert_eq!(out.recv().await.unwrap().text(), "One.");
    policy.mark_shown();
    policy.mark_audio_started();
    assert_eq!(out.recv().await.unwrap().text(), " Two.");
    assert_eq!(out.recv().await.unwrap().text(), " Three.");
    assert_eq!(
        finish(task).await??.reply()["reply_text"],
        "One. Two. Three."
    );
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_second_failure_has_no_third_attempt_and_consumes_the_one_permission() -> Result<()>
{
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    let (task, mut output) = fixture.start(&req, policy.clone());
    respond(fixture.next().await?, Err(anyhow!("PRIVATE_LOCAL_ERROR")))?;
    respond(
        fixture.next().await?,
        Ok(Reply::Metadata("PRIVATE_REMOTE_ERROR\n".into())),
    )?;
    assert_eq!(
        finish(task).await?.err().unwrap().to_string(),
        "teaching_invalid_output"
    );
    assert!(output.recv().await.is_none());
    assert_eq!(
        fixture.metrics()["fallback_reason"],
        "teaching_provider_failed"
    );
    assert!(!fixture.metrics().to_string().contains("PRIVATE_"));
    fixture.assert_idle();
    let (retry, _out) = fixture.start(&req, policy);
    respond(fixture.next().await?, Err(anyhow!("PRIVATE_LOCAL_ERROR")))?;
    assert!(finish(retry).await?.is_err());
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_mismatched_policy_fails_before_preempting_registered_background_work()
-> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let provider = fixture.provider.clone();
    let (_guard, _permit, cancellation) =
        provider.register_call("background", "learner-test", true)?;
    let mut changed = req.clone();
    changed["input"] = json!("different request");
    let (task, _out) = fixture.start(&changed, TeachingRoutePolicy::new(&req, 7, true)?);
    assert_eq!(
        finish(task).await?.err().unwrap().to_string(),
        "teaching_route_snapshot_mismatch"
    );
    assert!(!*cancellation.borrow());
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    assert!(fixture.requests.try_recv().is_err());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn teaching_shared_deadline_includes_queue_local_and_remote_wait() -> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let provider = fixture.provider.clone();
    let permit = provider.gate.acquire().await?;
    let (task, mut out) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
    for _ in 0..32 {
        if provider.calls.lock().unwrap().contains_key("teaching-test") {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(provider.calls.lock().unwrap().contains_key("teaching-test"));
    assert!(fixture.requests.try_recv().is_err());
    tokio::time::advance(Duration::from_secs(70)).await;
    drop(permit);
    let local = fixture.next().await?;
    assert!(local.remaining <= Duration::from_secs(20));
    tokio::time::advance(Duration::from_secs(15)).await;
    respond(local, Err(anyhow!("local provider failed")))?;
    let remote = fixture.next().await?;
    assert!(remote.remaining <= Duration::from_secs(5));
    tokio::time::advance(Duration::from_secs(6)).await;
    assert!(finish(task).await?.is_err());
    assert!(remote.response.is_closed());
    assert!(out.recv().await.is_none());
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_closed_consumer_cannot_preempt_registered_background_work() -> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let provider = fixture.provider.clone();
    let (_guard, _permit, cancel) = provider.register_call("background", "learner-test", true)?;
    let (send, receive) = mpsc::channel(1);
    drop(receive);
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    assert!(
        provider
            .generate_segments_with_route_policy(&req, 7, send, policy.clone())
            .await
            .is_err()
    );
    assert_eq!(
        fixture.metrics()["context_snapshot_id"],
        policy.snapshot_id()
    );
    assert!(!*cancel.borrow());
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    assert!(fixture.requests.try_recv().is_err());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn teaching_consumer_closing_in_queue_retires_call_while_gate_stays_held() -> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, true)?;
    let provider = fixture.provider.clone();
    let _permit = provider.gate.acquire().await?;
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    let (task, output) = fixture.start(&req, policy.clone());
    for _ in 0..32 {
        if provider.calls.lock().unwrap().contains_key("teaching-test") {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert!(provider.calls.lock().unwrap().contains_key("teaching-test"));
    drop(output);
    assert!(finish(task).await?.is_err());
    assert_eq!(
        fixture.metrics()["context_snapshot_id"],
        policy.snapshot_id()
    );
    assert_eq!(provider.gate.available_permits(), 0);
    fixture.assert_idle();
    Ok(())
}

#[tokio::test]
async fn teaching_sidecar_deadline_disconnect_and_owner_stop_are_terminal() -> Result<()> {
    let req = request();
    for (error, terminal) in [
        ("omni_delivery_unknown", "teaching_delivery_unknown"),
        ("omni_response_failed", "teaching_delivery_unknown"),
        (
            "omni_response_instance_mismatch",
            "teaching_delivery_unknown",
        ),
        ("omni_deadline", "teaching_deadline"),
        ("omni_client_disconnected", "foreground_cancelled"),
        ("omni_service_stopping", "foreground_cancelled"),
    ] {
        let mut fixture = Fixture::new(Selection::Omni, true)?;
        let (task, _out) = fixture.start(&req, TeachingRoutePolicy::new(&req, 7, true)?);
        respond(fixture.next().await?, Err(anyhow!(error)))?;
        assert_eq!(finish(task).await?.err().unwrap().to_string(), terminal);
        assert!(fixture.metrics()["fallback_from"].is_null());
        fixture.assert_idle();
    }
    Ok(())
}

#[tokio::test]
async fn revoking_fallback_waiting_for_transport_capacity_sends_nothing() -> Result<()> {
    let req = request();
    let mut fixture = Fixture::new(Selection::Omni, false)?;
    let transport = fixture.provider.foreground.teaching_transport.as_ref().unwrap().requests.clone();
    let held = transport.reserve_many(transport.max_capacity()).await?;
    let policy = TeachingRoutePolicy::new(&req, 7, true)?;
    let (task, mut output) = fixture.start(&req, policy.clone());
    tokio::time::timeout(Duration::from_secs(1), async {
        while policy.evidence()["fallback_claimed"] != true { tokio::task::yield_now().await; }
    }).await?;
    policy.revoke_remote_fallback();
    drop(held);
    assert!(finish(task).await?.is_err());
    assert!(output.recv().await.is_none());
    assert_eq!(policy.evidence()["fallback_transport"], "not_dispatched");
    fixture.assert_idle();
    Ok(())
}
