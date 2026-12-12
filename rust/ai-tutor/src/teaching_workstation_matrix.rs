//! Uses the application's ordinary activity and confirmed-turn entry, SQLite, current generation,
//! both production reply formats and display/speech gates. Only the model transport is scripted.
use super::*;
use crate::kimi::teaching_route_policy::TeachingRoutePolicy;

const STORY: &str = "  风把纸桥吹倒了。下一句轮到狐狸。  ";
const HINT: &str = "狐狸要先检查哪一块桥板？";
const GRANT: &str = "a142781c-ccbd-4265-81c1-48929170ef8e";
const GRANT2: &str = "e3292315-6375-4c96-aaeb-09c35c0778c0";

fn grant(id: &str, scope: Value) -> Value {
    json!({"grant_id":id,"scope":scope,"expires_at_unix_ms":chrono::Utc::now().timestamp_millis()+60_000})
}

fn permission(root: &Path, revision: u64, grants: &[Value]) -> Result<()> {
    std::fs::write(
        root.join("runtime/teaching-fallback-permission.json"),
        serde_json::to_vec(
            &json!({"version":"teaching_fallback_permission_v1","purpose":"ordinary_teaching_omni_to_deepseek","revision":revision,"grants":grants}),
        )?,
    )?;
    Ok(())
}

fn documents(root: &Path) -> Result<()> {
    // The diagnostic executable can move off its build machine. Materialize the
    // three candidate prompt assets and still exercise the real on-disk loader.
    macro_rules! asset {
        ($name:literal) => {
            (
                $name,
                include_bytes!(concat!("../../../", $name)).as_slice(),
            )
        };
    }
    let assets = [
        asset!("prompts/tutor-agent.md"),
        asset!("prompts/tutor_core.md"),
        asset!(
            "implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json"
        ),
    ];
    let inventory = include_str!("../../../scripts/teaching-runtime-files.txt");
    assert!(assets.iter().all(|(name, _)| inventory.lines().any(|listed| listed == *name)));
    for (name, content) in assets {
        let dest = root.join(name);
        std::fs::create_dir_all(dest.parent().unwrap())?;
        std::fs::write(dest, content)?;
    }
    Ok(())
}

fn reply(rid: &str) -> Value {
    json!({"schema_version":"1.0","request_id":rid,"reply_text":HINT,"teaching_move":"give_hint",
        "task_update_candidates":[],"memory_candidates":[],"used_evidence_ids":[],"needs_clarification":false})
}

fn records(rid: &str) -> [Value; 2] {
    let mut metadata = reply(rid);
    metadata.as_object_mut().unwrap().remove("reply_text");
    [
        json!({"schema_version":"1.0","type":"segment","request_id":rid,"sequence":0,"text":HINT,"used_evidence_ids":[]}),
        json!({"schema_version":"1.0","type":"final_metadata","request_id":rid,"segment_count":1,"reply":metadata}),
    ]
}

async fn story(app: &Workstation) -> Result<(String, String)> {
    let (learner, initial) = {
        let stores = app.stores.lock().unwrap();
        let store = &stores["simulator"];
        let learner = store.create_learner("synthetic story", "zh", "guided")?;
        let session = store.create_session(s(&learner, "learner_id"))?;
        (learner, session)
    };
    *app.current.lock().unwrap() = Some(("simulator".into(), s(&initial, "session_id").into()));
    let opened = app.start_activity(&json!({"namespace":"simulator","learner_id":learner["learner_id"],"learner_epoch":learner["epoch"],
        "expected_current_session_id":initial["session_id"],"expected_generation":initial["generation"],
        "client_submission_id":"matrix-story","activity_kind":"story"})).await?;
    Ok((
        s(&learner, "learner_id").into(),
        s(&opened["session"], "session_id").into(),
    ))
}

async fn settled(app: &Workstation, rid: &str) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(2), async {
        while app.running.lock().unwrap().contains_key(rid) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Local,
    UnavailableDenied,
    Fallback,
    InvalidDenied,
    Oversized,
    DuplicateFinal,
    HalfJson,
    Deadline,
    PrefixFails,
    CancelBefore,
    RevokeBefore,
    RevokeAfter,
    ConsumerClosed,
    Direct,
}

async fn matrix(mode: DeliveryMode) -> Result<()> {
    for case in [
        Case::Local,
        Case::UnavailableDenied,
        Case::Fallback,
        Case::InvalidDenied,
        Case::Oversized,
        Case::HalfJson,
        Case::DuplicateFinal,
        Case::Deadline,
        Case::PrefixFails,
        Case::CancelBefore,
        Case::RevokeBefore,
        Case::RevokeAfter,
        Case::ConsumerClosed,
        Case::Direct,
    ] {
        let mode_name = match mode {
            DeliveryMode::WholeReply => "whole_reply",
            DeliveryMode::Segments => "segments",
            DeliveryMode::SegmentsSpeech => "segments_speech",
        };
        let case_name = format!("{case:?}");
        let directory = tempfile::tempdir()?;
        let root = directory.path();
        documents(root)?;
        let mut app = Workstation::new(root.into(), "matrix-loopback-fixture".into())?;
        let workstation = Arc::get_mut(&mut app).unwrap();
        workstation.delivery_mode = mode;
        workstation.teaching_routes = TeachingRoutes::from_setting(None);
        workstation.teaching_routes.permission.bind_root(root);
        let provider = Arc::get_mut(&mut workstation.provider).unwrap();
        let mut attempts = provider.scripted_omni_for_workstation(true);
        let mut primary = if case == Case::Direct {
            provider.select_scripted_flash_for_test();
            Some(provider.scripted_segments_for_test())
        } else {
            None
        };
        let (lid, sid) = story(&app).await?;
        let allowed = !matches!(
            case,
            Case::UnavailableDenied | Case::InvalidDenied | Case::Oversized | Case::Direct
        );
        let session_grant = grant(
            GRANT,
            json!({"kind":"session","namespace":"simulator","learner_id":lid,"session_id":sid}),
        );
        permission(
            root,
            1,
            if allowed {
                std::slice::from_ref(&session_grant)
            } else {
                &[]
            },
        )?;
        let started = app
            .submit_confirmed_turn(
                &sid,
                STORY,
                mode.segment_speech(),
                Some("story-turn"),
                None,
                None,
                None,
                None,
            )
            .await?;
        let rid = s(&started, "request_id");
        assert_eq!(
            started["speech_gate"],
            if mode.segment_speech() {
                "open"
            } else {
                "disabled"
            }
        );
        let mut remote_count = 0;
        if let Some(primary) = &mut primary {
            let direct = tokio::time::timeout(Duration::from_secs(2), primary.recv())
                .await?
                .unwrap();
            assert_eq!(direct.request["request_id"], rid);
            assert!(direct.request["context"].to_string().contains(STORY));
            direct.response.send(records(rid).to_vec()).unwrap();
        } else {
            let local = tokio::time::timeout(Duration::from_secs(2), attempts.recv())
                .await
                .map_err(|_| {
                    anyhow!(
                        "{mode:?} {case:?} missing local call: {:?}",
                        app.errors.lock().unwrap()
                    )
                })?
                .unwrap();
            let (wire, hash, remaining) = local.snapshot()?;
            let hash = hash.to_owned();
            assert_eq!(wire["request_id"], rid);
            assert_eq!(wire["context"]["activity_kind"], "story");
            assert!(wire["context"].to_string().contains(STORY));
            // Rebinding the actual complete request compares against the digest and source versions
            // already committed by prepare_memory_context; incompatible data is rejected by Store.
            app.stores.lock().unwrap()["simulator"].bind_tutor_context(&local.request)?;
            assert_eq!(
                TeachingRoutePolicy::new(
                    &local.request,
                    started["generation"].as_u64().unwrap(),
                    false
                )?
                .snapshot_id(),
                hash
            );
            match case {
                Case::Local => local.answer_local(reply(rid).to_string())?,
                Case::InvalidDenied => local.answer_local("{incomplete".into())?,
                Case::Oversized => local.answer_local(" ".repeat(64 * 1024 + 1))?,
                Case::UnavailableDenied => local.fail_local("omni_not_ready")?,
                Case::PrefixFails => {
                    let [segment, _] = records(rid);
                    local.records_then_failure(format!("{segment}\n{{bad\n"))?;
                }
                Case::ConsumerClosed => {
                    // Losing the actual generation waiter closes the internal text channel. An ordinary
                    // browser poll ending has no such effect because the Workstation owns generation.
                    let running = app.running.lock().unwrap().remove(rid).unwrap();
                    running._task.abort();
                    assert!(running._task.await.unwrap_err().is_cancelled());
                    tokio::time::timeout(Duration::from_secs(2), async {
                        while app.provider.foreground_status()["running"] != 0 {
                            tokio::time::sleep(Duration::from_millis(1)).await;
                        }
                    })
                    .await?;
                    assert!(local.answer_local(reply(rid).to_string()).is_err());
                    // Retire the interrupted session using its normal owner and close its durable stream.
                    app.cancel().await?;
                }
                Case::CancelBefore => {
                    app.cancel().await?;
                    let _ = local.fail_local("omni_not_ready");
                }
                Case::RevokeBefore => {
                    permission(root, 2, &[])?;
                    local.fail_local("omni_not_ready")?;
                }
                Case::Direct => unreachable!(),
                _ => {
                    tokio::time::advance(Duration::from_secs(if case == Case::Deadline {
                        85
                    } else {
                        1
                    }))
                    .await;
                    local.fail_local("omni_not_ready")?;
                    let remote = tokio::time::timeout(Duration::from_secs(2), attempts.recv())
                        .await
                        .map_err(|_| {
                            anyhow!(
                                "{mode:?} {case:?} missing fallback: {:?}",
                                app.errors.lock().unwrap()
                            )
                        })?
                        .unwrap();
                    remote_count += 1;
                    let (remote_wire, remote_hash, remote_remaining) = remote.snapshot()?;
                    assert_eq!(remote_hash, hash);
                    assert_eq!(remote_wire["request_id"], wire["request_id"]);
                    assert_eq!(remote_wire["generation"], wire["generation"]);
                    assert_eq!(remote_wire["context"]["user_input"], wire["context"]["user_input"]);
                    assert_eq!(remote_wire["context"]["evidence"], wire["context"]["evidence"]);
                    assert!(remote_wire.get("learner_id").is_none());
                    assert!(remote_wire["context"].get("vision").is_none());
                    for (key, value) in remote_wire["context"].as_object().unwrap() {
                        assert_eq!(value, &wire["context"][key], "changed handoff field {key}");
                    }
                    assert!(remote_remaining < remaining);
                    let [segment, final_record] = records(rid);
                    match case {
                        Case::Deadline => {
                            tokio::time::advance(Duration::from_secs(6)).await;
                            settled(&app, rid).await?;
                            assert!(remote.answer_fallback(String::new()).is_err());
                        }
                        Case::RevokeAfter => {
                            permission(root, 2, &[])?;
                            tokio::time::advance(Duration::from_millis(150)).await;
                            settled(&app, rid).await?;
                            assert!(remote.answer_fallback(String::new()).is_err());
                        }
                        Case::HalfJson => remote.answer_fallback("{".into())?,
                        Case::DuplicateFinal => remote.answer_fallback(format!(
                            "{segment}\n{final_record}\n{final_record}\n"
                        ))?,
                        Case::Fallback => {
                            remote.answer_fallback(format!("{segment}\n{final_record}\n"))?
                        }
                        _ => unreachable!(),
                    }
                }
            }
        }
        settled(&app, rid).await?;
        assert!(
            attempts.try_recv().is_err(),
            "{case:?}: extra provider request"
        );
        assert_eq!(app.provider.foreground_status()["running"], 0);
        let success = matches!(case, Case::Local | Case::Fallback | Case::Direct);
        let session = app.stores.lock().unwrap()["simulator"].session(&sid)?;
        let turns = session["turns"].as_array().unwrap();
        assert!(
            turns
                .iter()
                .any(|t| t["role"] == "user" && t["content"] == STORY)
        );
        let status = app.teaching_routes.status();
        if case != Case::Direct {
            let last = &status["last_request"];
            assert_eq!(
                last["fallback_transport"],
                if remote_count == 0 {
                    "not_dispatched"
                } else {
                    "dispatched_delivery_unknown"
                },
                "{case:?}"
            );
            assert_eq!(last["allowed_at_capture"], allowed);
            if case == Case::PrefixFails {
                assert_eq!(last["handed_off"], true);
            }
            if matches!(case, Case::RevokeBefore | Case::RevokeAfter) {
                assert_eq!(last["revoked"], true);
            }
            assert!(!last.to_string().contains(STORY));
        }
        if mode.segments() && !matches!(case, Case::CancelBefore | Case::ConsumerClosed) {
            let snapshot = app.tutor_stream(&sid, rid).await?;
            assert!(snapshot["shown_through"].is_null(), "{case:?}");
            assert_eq!(snapshot["final_validated"], success);
            if success {
                assert_eq!(snapshot["segments"][0]["text"], HINT);
                assert_eq!(snapshot["speech_completed_through"], Value::Null);
                // Starting audio needs an actual display receipt, which this fixture never sends.
            } else {
                assert!(snapshot["segments"].as_array().unwrap().is_empty());
                let expected = match case {
                    Case::Deadline => "teaching_deadline",
                    Case::RevokeAfter => "teaching_fallback_invalidated",
                    Case::UnavailableDenied | Case::RevokeBefore => {
                        "teaching_candidate_unavailable"
                    }
                    _ => "teaching_invalid_output",
                };
                assert_eq!(snapshot["error_code"], expected, "{case:?}");
            }
        } else if !mode.segments() {
            let generated = turns
                .iter()
                .filter(|t| {
                    t["role"] == "assistant" && t["request_id"] == rid && t["content"] == HINT
                })
                .count();
            assert_eq!(generated, usize::from(success), "{case:?}");
        }
        app.close().await;
        println!(
            "C_TEACHING_FIXTURE {}",
            json!({"mode":mode_name,"scenario":case_name,"status":"PASS","fallback_dispatches":remote_count,"validated_reply":success})
        );
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn whole_reply_submitted_story_matrix() -> Result<()> {
    matrix(DeliveryMode::WholeReply).await
}
#[tokio::test(start_paused = true)]
async fn segments_submitted_story_matrix() -> Result<()> {
    matrix(DeliveryMode::Segments).await
}
#[tokio::test(start_paused = true)]
async fn segments_with_speech_submitted_story_matrix() -> Result<()> {
    matrix(DeliveryMode::SegmentsSpeech).await
}

#[test]
fn operator_scopes_and_expiry_survive_restart_and_reject_conflicts() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let root = directory.path();
    std::fs::create_dir(root.join("runtime"))?;
    let routes = TeachingRoutes::from_setting(Some("true"));
    assert_eq!(routes.status()["configuration_checked"], false);
    assert_eq!(routes.status()["enabled"], false);
    routes.permission.bind_root(root);
    let request = json!({"learner_id":"l1","session_id":"s1","generation":4,"request_id":"r1",
        "context":{"allow_remote_fallback":true,"motion_permission":true,"api_key_available":true}});
    let capture = |ns: &str, request: &Value| -> Result<bool> {
        Ok(routes
            .permission
            .capture(ns, request, request["generation"].as_u64().unwrap())?
            .evidence()["allowed_at_capture"]
            == true)
    };
    assert!(capture("simulator", &request)?); // startup compatibility before installing any document
    let scope = json!({"kind":"request","namespace":"simulator","learner_id":"l1","session_id":"s1","request_id":"r1","generation":4});
    let g = grant(GRANT, scope.clone());
    permission(root, 1, std::slice::from_ref(&g))?;
    assert!(capture("simulator", &request)?);
    assert!(!capture("real", &request)?);
    for (field, value) in [
        ("learner_id", json!("other")),
        ("session_id", json!("other")),
        ("request_id", json!("other")),
        ("generation", json!(5)),
    ] {
        let mut changed = request.clone();
        changed[field] = value;
        assert!(!capture("simulator", &changed)?);
    }
    let mut expired = g.clone();
    expired["expires_at_unix_ms"] = json!(1);
    permission(root, 2, &[expired])?;
    assert!(!capture("simulator", &request)?);
    permission(root, 2, std::slice::from_ref(&g))?;
    assert_eq!(routes.status()["configuration"], "invalid_disabled");
    permission(root, 1, std::slice::from_ref(&g))?;
    assert!(!capture("simulator", &request)?);
    let mut malformed = grant(GRANT2, scope);
    malformed["scope"]["use_motion_permission"] = json!(true);
    permission(root, 3, &[malformed])?;
    assert!(!capture("simulator", &request)?);
    permission(root, 3, &[])?;
    assert_eq!(routes.status()["revision"], 3);
    let restarted = TeachingRoutes::from_root(root);
    assert_eq!(restarted.status()["configuration"], "disabled");
    assert_eq!(restarted.status()["revision"], 3);
    std::fs::remove_file(root.join("runtime/teaching-fallback-permission.json"))?;
    assert!(!capture("simulator", &request)?);
    Ok(())
}

#[tokio::test]
async fn dropping_workstation_provider_waiter_signals_without_dropping_cleanup() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let provider = Arc::new(KimiProvider::new(dir.path())?);
    let (started_send, started) = tokio::sync::oneshot::channel();
    let (release, finish) = tokio::sync::oneshot::channel();
    let (cleaned_send, mut cleaned) = tokio::sync::oneshot::channel();
    let operation = TeachingOperation::start(provider, "cleanup-owner".into(), None, async move {
        started_send.send(()).unwrap();
        finish.await?;
        cleaned_send.send(()).unwrap();
        Ok(())
    });
    started.await?;
    drop(operation);
    tokio::task::yield_now().await;
    assert!(matches!(
        cleaned.try_recv(),
        Err(tokio::sync::oneshot::error::TryRecvError::Empty)
    ));
    release.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), cleaned).await??;
    Ok(())
}

#[test]
fn observed_scope_removal_never_resurrects_the_old_capture_and_other_grants_continue() -> Result<()>
{
    let root = tempfile::tempdir()?;
    std::fs::create_dir(root.path().join("runtime"))?;
    let routes = TeachingRoutes::from_root(root.path());
    let request = json!({"request_id":"r1","learner_id":"l1","session_id":"s1","generation":1});
    let mut second = request.clone();
    second["session_id"] = json!("s2");
    let session =
        |sid: &str| json!({"kind":"session","namespace":"real","learner_id":"l1","session_id":sid});
    let first = grant(GRANT, session("s1"));
    let other = grant(GRANT2, session("s2"));
    permission(root.path(), 1, &[first.clone(), other.clone()])?;
    let original = routes.permission.capture("real", &request, 1)?;
    let unrelated = routes.permission.capture("real", &second, 1)?;
    assert_eq!(original.current_evidence()["can_still_dispatch"], true);
    permission(root.path(), 2, std::slice::from_ref(&other))?;
    assert_eq!(
        routes.status()["last_configuration_event"]["grants_removed"],
        1
    );
    permission(root.path(), 3, &[first, other])?;
    assert_eq!(original.current_evidence()["can_still_dispatch"], false);
    assert_eq!(unrelated.current_evidence()["can_still_dispatch"], true);
    assert_eq!(
        routes
            .permission
            .capture("real", &request, 1)?
            .current_evidence()["can_still_dispatch"],
        true
    );
    let scoped = routes.status_for_session(Some(
        &json!({"namespace":"real","learner_id":"l1","session_id":"other"}),
    ));
    assert_eq!(scoped["enabled"], true);
    assert_eq!(
        scoped["current_session"]["all_future_requests_in_session"],
        false
    );
    Ok(())
}

#[tokio::test]
async fn operator_update_in_progress_excludes_the_actual_fallback_send() -> Result<()> {
    let root = tempfile::tempdir()?;
    documents(root.path())?;
    let mut app = Workstation::new(root.path().into(), "synthetic".into())?;
    let mut calls = Arc::get_mut(&mut Arc::get_mut(&mut app).unwrap().provider)
        .unwrap()
        .scripted_omni_for_workstation(true);
    let (lid, sid) = story(&app).await?;
    let grant = grant(
        GRANT,
        json!({"kind":"session","namespace":"simulator","learner_id":lid,"session_id":sid}),
    );
    permission(root.path(), 1, &[grant])?;
    let turn = app
        .submit_confirmed_turn(&sid, STORY, false, None, None, None, None, None)
        .await?;
    let local = tokio::time::timeout(Duration::from_secs(2), calls.recv())
        .await?
        .unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .read(true)
        .create(true)
        .truncate(false)
        .open(
            root.path()
                .join("runtime/teaching-fallback-permission.lock"),
        )?;
    file.lock()?;
    local.fail_local("omni_not_ready")?;
    settled(&app, s(&turn, "request_id")).await?;
    let last = &app.teaching_permission_status(&Value::Null)["last_request"];
    assert_eq!(last["fallback_claimed"], true);
    assert_eq!(last["revoked"], true);
    assert_eq!(last["fallback_transport"], "not_dispatched");
    assert!(calls.try_recv().is_err());
    drop(file);
    app.close().await;
    Ok(())
}

#[tokio::test]
async fn failed_workstation_provider_setup_cannot_orphan_an_omni_start() -> Result<()> {
    use crate::gpu_resource_policy::resources::{self, ModelRole};
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let runtime = root.join("runtime");
    std::fs::create_dir_all(runtime.join("omni-runtime/Scripts"))?;
    std::fs::write(runtime.join("omni-runtime/Scripts/python.exe"), b"")?;
    std::fs::write(runtime.join("kimi"), b"blocking file")?;
    std::fs::write(
        runtime.join("teaching-provider-policy.json"),
        br#"{"protocol_version":1,"provider":"qwen_omni"}"#,
    )?;
    let model = root.join("models/qwen-omni");
    std::fs::create_dir_all(&model)?;
    std::fs::write(
        model.join("download-manifest.json"),
        br#"{"repository":"Qwen/Qwen2.5-Omni-7B-GPTQ-Int4","metadata_only":false}"#,
    )?;
    let bundle = root.join("bin/omni-service");
    std::fs::create_dir_all(bundle.join("vendor"))?;
    for file in [
        "server.py",
        "engine.py",
        "managed_owner.py",
        "contract.py",
        "inference_lifecycle.py",
        "vendor/__init__.py",
        "vendor/modeling_qwen2_5_omni_low_VRAM_mode.py",
        "vendor/source.json",
        "vendor/QWEN_LICENSE",
    ] {
        std::fs::write(bundle.join(file), b"")?;
    }
    // If startup were scheduled before Kimi validation, it would be visible in this
    // real blocked GPU queue without ever executing the placeholder interpreter.
    let lease = resources::acquire(
        root,
        ModelRole::FinalAsr,
        tokio::time::Instant::now() + Duration::from_secs(2),
        std::future::pending(),
    )
    .await?;
    assert!(KimiProvider::new_for_workstation(root.into()).is_err());
    tokio::time::sleep(Duration::from_millis(5)).await;
    let state = resources::snapshot(root);
    assert_eq!(state["queued"], 0);
    assert!(
        state["events"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["role"] != "omni")
    );
    lease.finish(true);
    Ok(())
}
