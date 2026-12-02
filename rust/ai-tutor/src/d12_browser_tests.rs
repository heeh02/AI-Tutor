//! Browser acceptance against the authenticated production router. Only the model
//! transports and manual microphone input use fixtures. Each invocation owns a new
//! Workstation and SQLite database; the browser opens its second connection read-only.
use super::*;
use crate::audio::voice_loop_test::AsrFixture;
use crate::kimi::ScriptedSegmentRequest;
use std::path::Path;
use tokio::task::JoinSet;

fn copy_dist(src: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let target = dest.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dist(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn seed_forget(f: &Fixture) -> Result<()> {
    let stores = f.app.stores.lock().unwrap();
    let store = &stores["simulator"];
    let event = |words| -> Result<String> {
        let event = store.record_education_event(
            &f.lid,
            &f.sid,
            "simulated",
            "learner_statement",
            &json!({"text":words}),
        )?;
        Ok(s(&event, "event_id").into())
    };
    let x = event("I drew a lighthouse.")?;
    let y = event("I drew a whale.")?;
    for (label, sources) in [
        ("D12 lighthouse", vec![&x]),
        ("D12 both drawings", vec![&x, &y]),
        ("D12 whale", vec![&y]),
    ] {
        let saved = store.add_memory(
            &f.lid,
            &json!({"kind":"reported_progress","scope":"current_activity",
                    "content":label,"source_event_ids":sources}),
            0,
        )?;
        ensure!(saved.is_some(), "fixture summary missing");
    }
    Ok(())
}

async fn model_reply(call: ScriptedSegmentRequest, scenario: String, gates: PathBuf) -> Result<()> {
    let ctx = &call.request["context"];
    let rid = &call.request["request_id"];
    let evidence = ctx["evidence"]
        .as_array()
        .ok_or_else(|| anyhow!("no model evidence"))?;
    let (words, source) = match scenario.as_str() {
        "activity" | "background-visibility" => {
            ensure!(ctx["activity_kind"] == "story" && ctx["user_input"] == "  让小鲸鱼去找月亮\n");
            // Release only after the browser observes the specified real visibility condition.
            let gate = if scenario == "background-visibility" {
                "tab-hidden"
            } else {
                "caption-closed"
            };
            tokio::time::timeout(Duration::from_secs(50), async {
                while !gates.join(gate).is_file() {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
            })
            .await?;
            ("小鲸鱼望向月亮。", s(&evidence[0], "event_id").to_owned())
        }
        "question" => {
            ensure!(ctx["user_input"] == "Please give me a hint.");
            let previous = std::fs::read_to_string(gates.join("previous-answer"))?;
            ensure!(
                evidence.iter().any(|item| item["event_id"] == previous),
                "the production model input omitted the first answer"
            );
            ("Try a common denominator.", previous)
        }
        "turn-recovery" | "popup-recovery" => {
            ensure!(ctx["user_input"] == "  Keep my message 一次。\n");
            (
                "Your message arrived.",
                s(&evidence[0], "event_id").to_owned(),
            )
        }
        "learning-journey" => {
            ensure!(ctx["user_input"] == "Let's review my answers.");
            ("Let's review the two answers.", s(&evidence[0], "event_id").to_owned())
        }
        "recording" => {
            ensure!(ctx["user_input"] == "  Edited 海豚\n");
            (
                "I heard your words.",
                s(&evidence[0], "event_id").to_owned(),
            )
        }
        _ => anyhow::bail!("unexpected teaching model call for {scenario}"),
    };
    ensure!(!source.is_empty());
    call.response.send(vec![
        json!({"schema_version":"1.0","type":"segment","request_id":rid,"sequence":0,
               "text":words,"used_evidence_ids":[source]}),
        json!({"schema_version":"1.0","type":"final_metadata","request_id":rid,"segment_count":1,
               "reply":{"schema_version":"1.0","request_id":rid,"teaching_move":"give_hint",
                        "task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[source],
                        "needs_clarification":false}}),
    ]).map_err(|_| anyhow!("model response was cancelled"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "run scripts/workstreams/d12-product-browser.py with a verified production UI distribution"]
async fn d12_product_browser() -> Result<()> {
    let case = std::env::var("D12_CASE")?;
    ensure!(matches!(
        case.as_str(),
        "activity"
            | "background-visibility"
            | "turn-recovery"
            | "popup-recovery"
            | "recording"
            | "question"
            | "question-voice"
            | "forget"
            | "motion"
            | "motion-preempt"
            | "accessibility"
            | "accessibility-classic"
            | "learning-journey"
            | "late-activity"
            | "scene-navigation"
            | "scene-teaching"
    ));
    let out = PathBuf::from(
        std::env::var_os("D12_OUTPUT").ok_or_else(|| anyhow!("D12_OUTPUT required"))?,
    );
    let dist = PathBuf::from(
        std::env::var_os("AI_TUTOR_TEST_WEB_DIST")
            .ok_or_else(|| anyhow!("compiled UI required"))?,
    );
    ensure!(dist.join("assets/tutor_ui_bg.wasm").is_file());
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut f = Fixture::new()?;
    if case == "forget" {
        seed_forget(&f)?;
    }
    if case == "learning-journey" {
        f.app.stores.lock().unwrap()["simulator"].create_learner("D13 Journey", "zh", "guided")?;
    }
    let root = f._directory.path().to_path_buf();
    copy_dist(&dist, &root.join("frontend/dist"))?;
    f.app.audio.close().await;
    let (audio, mut owner) = AudioService::recording_test_channel(root.clone());
    owner.enable_browser_pcm();
    let asr = AsrFixture::new().await;
    audio.install_streaming_asr(asr.managed_client());
    let app = Arc::get_mut(&mut f.app).ok_or_else(|| anyhow!("fixture already shared"))?;
    app.audio = Arc::new(audio);
    app.ui_preferences.lock().unwrap().set_language("en")?;
    app.delivery_mode = DeliveryMode::Segments;
    let provider =
        Arc::get_mut(&mut app.provider).ok_or_else(|| anyhow!("provider already shared"))?;
    let scene_case = case == "scene-teaching";
    let mut teaching = if scene_case { None } else { Some(provider.scripted_segments_for_test()) };
    let mut motion = provider.scripted_motion_for_test();
    let mut scene_teacher = scene_case.then(|| provider.scripted_omni_for_workstation(true));
    if scene_case {
        for path in ["prompts/tutor_core.md","prompts/tutor-agent.md",
            "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json"] {
            let target = root.join(path);
            std::fs::create_dir_all(target.parent().unwrap())?;
            std::fs::copy(repo.join(path), target)?;
        }
    } else if !matches!(case.as_str(), "motion" | "motion-preempt") {
        provider.select_scripted_flash_for_test();
    }
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let origin = format!("http://{}/?token={}", listener.local_addr()?, f.app.token);
    let routes = router(f.app.clone());
    let server = tokio::spawn(async move { axum::serve(listener, routes).await });
    std::fs::create_dir_all(&out)?;
    let mut client = tokio::process::Command::new(
        std::env::var_os("AI_TUTOR_TEST_PYTHON").unwrap_or_else(|| "python3".into()),
    )
    .arg(repo.join("scripts/workstreams/d12-browser-cases.py"))
    .arg(&case)
    .arg(origin)
    .arg(root.join("runtime/data/simulator.sqlite3"))
    .arg(&root)
    .arg(&out)
    .kill_on_drop(true)
    .spawn()?;
    let mut interval = tokio::time::interval(Duration::from_millis(5));
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut tasks = JoinSet::new();
    let mut teaching_calls = 0usize;
    let mut motion_calls = 0usize;
    let outcome: Result<_> = async {
        let status = loop {
            tokio::select! {
                status = client.wait() => break status?,
                _ = interval.tick() => owner.pump(),
                Some(call) = async { teaching.as_mut().unwrap().recv().await }, if teaching.is_some() => {
                    teaching_calls += 1;
                    tasks.spawn(model_reply(call, case.clone(), root.clone()));
                }
                Some(call) = async { scene_teacher.as_mut().unwrap().recv().await }, if scene_teacher.is_some() => {
                    teaching_calls += 1;
                    let bound = call.request["_scene_opportunity"]["binding"]["expected_target"]["entity_id"]=="red-block";
                    ensure!(call.request["context"]["user_input"]=="Please walk up to the red block, face it, and wave. Then ask me which object you faced.");
                    let reply = json!({"schema_version":"1.0","request_id":call.request["request_id"],
                        "reply_text":"We can look at the red block together.","teaching_move":"give_hint",
                        "task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[],"needs_clarification":false});
                    if !bound {
                        call.answer_local(reply.to_string())?;
                        continue;
                    }
                    call.answer_local(json!({"schema_version":"teaching_scene_reply_v1","reply":reply,
                        "scene_decision":{"schema_version":"teaching_scene_proposal_v1","proposal":{"purpose":"identify_target",
                        "target_entity_id":"red-block","skills":["approach_entity","face_entity","wave"]}}}).to_string())?;
                }
                Some(call) = motion.recv() => {
                    motion_calls += 1;
                    let prompt: Value = serde_json::from_str(&call.user)?;
                    ensure!(matches!(case.as_str(), "motion" | "motion-preempt") && call.provider == "qwen_omni");
                    ensure!(prompt["instruction"] == "Plan a virtual wave while staying in place for 1200 milliseconds.");
                    let result = json!({"protocol_version":1,"plan_id":prompt["request_id"],"duration_ms":1200,
                        "action":"wave","root_motion":{"kind":"stay"},"keyframes":[]});
                    call.response.send(Ok(result.to_string())).map_err(|_| anyhow!("motion model response dropped"))?;
                }
                Some(result) = tasks.join_next(), if !tasks.is_empty() => result??,
            }
        };
        ensure!(status.success(), "browser case {case} failed; inspect {}", out.display());
        while let Some(result) = tasks.join_next().await { result??; }
        let browser: Value = serde_json::from_slice(&std::fs::read(out.join("browser.json"))?)?;
        ensure!(browser["case"] == case);
        let recordings = match case.as_str() {
            "recording" | "motion-preempt" | "learning-journey" => 1,
            "question-voice" if browser["status"] == "PASS" => 2,
            _ => 0,
        };
        ensure!((owner.starts,owner.stops) == (recordings,recordings),
            "unexpected manual capture counts: {}/{}", owner.starts, owner.stops);
        ensure!(asr.request_counts() == (recordings,recordings), "unexpected ASR calls");
        if recordings > 0 { ensure!(asr.received_pcm().len() == 16000, "missing synthetic PCM"); }
        let expected_teaching = if case == "scene-teaching" { 2 } else { usize::from(matches!(case.as_str(), "activity" | "turn-recovery" | "popup-recovery" | "question" | "recording" | "learning-journey")
            || (case == "background-visibility" && browser["status"] == "PASS")) };
        ensure!(teaching_calls == expected_teaching, "{teaching_calls} teaching calls, expected {expected_teaching}");
        ensure!(motion_calls == if matches!(case.as_str(), "motion" | "motion-preempt") {2} else {0}, "unexpected motion model calls: {motion_calls}");
        let evidence = json!({"case":case,"teaching_model_requests":teaching_calls,"motion_model_requests":motion_calls,
            "capture_opens":owner.starts,"capture_stops":owner.stops,"asr_requests":asr.request_counts().0,
            "asr_finals":asr.request_counts().1,"source":"production Rust handlers + synthetic provider transports"});
        std::fs::write(out.join("rust.json"), serde_json::to_vec_pretty(&evidence)?)?;
        Ok(())
    }.await;
    server.abort();
    tasks.abort_all();
    // Closing the real application still needs its test input owner to service
    // stop/quit. This also runs on a failed browser assertion.
    let close = f.app.close();
    tokio::pin!(close);
    loop {
        tokio::select! { _ = &mut close => break, _ = interval.tick() => owner.pump() }
    }
    outcome
}
