use super::*;
use crate::companion::CompanionIdentity;

fn snapshot(namespace: &str, sid: &str, generation: u64) -> CompanionContextSnapshot {
    let identity = CompanionIdentity::from_session(
        namespace,
        &json!({"namespace":namespace, "session_id":sid, "learner_id":"synthetic", "generation":generation}),
        &json!({"namespace":namespace, "learner_id":"synthetic", "epoch":2}),
    ).unwrap();
    CompanionContextSnapshot::new(&identity, "motion_plan",
        json!({"world":crate::companion::world_snapshot(Some(&identity), &json!({}), "lite"), "companion_preferences":[{"content":"wave gently"}]})).unwrap()
}

fn valid(id: &str) -> String {
    json!({"protocol_version":1, "plan_id":id, "duration_ms":800,
        "action":"wave","root_motion":{"kind":"stay"}, "keyframes":[]})
    .to_string()
}

async fn next(requests: &mut mpsc::Receiver<ScriptedMotionRequest>) -> ScriptedMotionRequest {
    tokio::time::timeout(Duration::from_secs(2), requests.recv())
        .await
        .expect("fake motion request timed out")
        .expect("fake motion transport closed")
}

#[tokio::test]
async fn motion_fallback_uses_identical_snapshot_and_holds_gate_ahead_of_waiter() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("simulator", "s", 3);
    let first = provider.start_motion("first", "wave", snap.clone(), true)?;
    let second = provider.start_motion("second", "nod", snap.clone(), false)?;
    assert!(
        provider
            .start_motion("first", "duplicate", snap.clone(), true)
            .is_err()
    );
    let (first, second, ()) = tokio::join!(biased; first, second, async {
        let omni = next(&mut requests).await;
        assert_eq!(omni.provider, "qwen_omni");
        let prompt: Value = serde_json::from_str(&omni.user).unwrap();
        assert_eq!(prompt["request_id"], "first");
        assert_eq!(prompt["instruction"], "wave");
        assert_eq!(prompt["identity"], snap.identity().as_value());
        assert_eq!(prompt["context"], *snap.value());
        assert_eq!(prompt["context_snapshot_id"], snap.id());
        omni.response.send(Err(anyhow!("private transport detail"))).unwrap();
        let flash = next(&mut requests).await;
        assert_eq!(flash.provider, "deepseek_flash");
        assert_eq!((flash.system, &flash.user), (omni.system, &omni.user));
        assert_eq!(provider.calls.lock().unwrap().len(), 2);
        assert_eq!(provider.gate.available_permits(), 0);
        assert!(provider.register_call("background", "other", true).is_err());
        flash.response.send(Ok(valid("first"))).unwrap();
        let queued = next(&mut requests).await;
        assert_eq!(queued.provider, "qwen_omni");
        assert_eq!(serde_json::from_str::<Value>(&queued.user).unwrap()["request_id"], "second");
        queued.response.send(Ok(valid("second"))).unwrap();
    });
    let first = first?.finish()?;
    assert_eq!(first["provider"], "deepseek_flash");
    assert_eq!(first["fallback_from"], "qwen_omni");
    assert_eq!(first["fallback_reason"], "motion_provider_failed");
    assert_eq!(first["context_snapshot_id"], snap.id());
    assert_eq!(first["plan"]["plan_id"], "first");
    let second = second?.finish()?;
    assert_eq!(second["provider"], "qwen_omni");
    assert!(second["fallback_from"].is_null());
    assert!(requests.try_recv().is_err());
    assert!(provider.calls.lock().unwrap().is_empty());
    assert_eq!(provider.gate.available_permits(), 1);
    Ok(())
}

#[tokio::test]
async fn motion_rejects_invalid_models_plans_on_each_attempt_without_retries() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    for (fallback_reply, expected) in [
        (Ok(valid("other-request")), "motion_invalid_output"),
        (
            Err(anyhow!("private path and prompt detail")),
            "motion_provider_failed",
        ),
    ] {
        let op = provider.start_motion("one", "wave", snapshot("real", "s", 1), true)?;
        let (result, ()) = tokio::join!(op, async {
            let omni = next(&mut requests).await;
            assert_eq!(omni.provider, "qwen_omni");
            omni.response.send(Ok("not valid JSON".into())).unwrap();
            let flash = next(&mut requests).await;
            assert_eq!(flash.provider, "deepseek_flash");
            flash.response.send(fallback_reply).unwrap();
        });
        assert_eq!(
            result.err().expect("expected rejected motion").to_string(),
            format!(
                "motion_fallback_failed (qwen_omni=motion_invalid_output, deepseek_flash={expected})"
            )
        );
        assert!(requests.try_recv().is_err());
        assert!(provider.calls.lock().unwrap().is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn motion_without_fallback_permission_keeps_failed_omni_input_local() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let (result, ()) = tokio::join!(provider.plan_motion("local", "wave", &snap), async {
        let omni = next(&mut requests).await;
        assert_eq!(omni.provider, "qwen_omni");
        omni.response
            .send(Err(anyhow!("synthetic failure")))
            .unwrap();
    });
    assert_eq!(
        result.err().expect("expected rejected motion").to_string(),
        "motion_provider_failed"
    );
    assert!(requests.try_recv().is_err());
    provider.foreground.selected = Selection::FlashLow;
    let direct = provider.start_motion("remote", "wave", snap, false)?;
    let (result, ()) = tokio::join!(direct, async {
        let flash = next(&mut requests).await;
        assert_eq!(flash.provider, "deepseek_flash");
        flash.response.send(Ok(valid("remote"))).unwrap();
    });
    let result = result?.finish()?;
    assert_eq!(result["provider"], "deepseek_flash");
    assert!(result["fallback_from"].is_null());
    assert!(requests.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn motion_cancel_wins_over_ready_reply_and_never_falls_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let op = provider.start_motion("cancelled", "wave", snap.clone(), true)?;
    let (result, ()) = tokio::join!(op, async {
        let omni = next(&mut requests).await;
        assert!(!provider.cancel_motion("cancelled", snapshot("real", "s", 2).identity()));
        assert!(provider.cancel_motion("cancelled", snap.identity()));
        omni.response.send(Ok(valid("cancelled"))).unwrap();
    });
    assert_eq!(
        result.err().expect("expected rejected motion").to_string(),
        "foreground_cancelled"
    );
    assert!(!provider.cancel_motion("cancelled", snap.identity()));
    assert!(requests.try_recv().is_err());
    assert_eq!(provider.gate.available_permits(), 1);
    Ok(())
}

#[tokio::test]
async fn motion_session_invalidation_drops_a_late_fallback_and_preserves_other_calls() -> Result<()>
{
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let op = provider.start_motion("old", "wave", snap.clone(), true)?;
    let other = provider.start_motion(
        "other-session",
        "wave",
        snapshot("real", "second", 1),
        false,
    )?;
    let other_ns = provider.start_motion(
        "other-namespace",
        "wave",
        snapshot("simulator", "s", 1),
        false,
    )?;
    let (_teaching, _, teaching_cancel) = provider.register_call("teaching", "synthetic", false)?;
    assert!(!provider.cancel_motion("teaching", snap.identity()));
    let (result, late) = tokio::join!(op, async {
        let omni = next(&mut requests).await;
        omni.response
            .send(Err(anyhow!("synthetic rejection")))
            .unwrap();
        let flash = next(&mut requests).await;
        provider.cancel_motion_for_session("real", "s");
        flash.response
    });
    assert_eq!(
        result.err().expect("expected rejected motion").to_string(),
        "foreground_cancelled"
    );
    assert!(late.send(Ok(valid("old"))).is_err());
    assert!(!*teaching_cancel.borrow());
    let (first, second, ()) = tokio::join!(biased; other, other_ns, async {
        for id in ["other-session", "other-namespace"] {
            let omni = next(&mut requests).await;
            assert_eq!(omni.provider, "qwen_omni");
            omni.response.send(Ok(valid(id))).unwrap();
        }
    });
    assert_eq!(first?.finish()?["request_id"], "other-session");
    assert_eq!(second?.finish()?["request_id"], "other-namespace");
    assert!(requests.try_recv().is_err());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_queue_cancellation_and_expiry_release_registration_without_a_transport_call()
-> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let (guard, permit, background) = provider.register_call("bg", "other", true)?;
    let snap = snapshot("real", "s", 1);
    let queued = provider.start_motion("queued", "wave", snap.clone(), true)?;
    assert!(*background.borrow());
    assert!(provider.cancel_motion("queued", snap.identity()));
    assert_eq!(
        queued
            .await
            .err()
            .expect("expected rejected motion")
            .to_string(),
        "foreground_cancelled"
    );
    let queued = provider.start_motion_until(
        "expires",
        "wave",
        snap,
        true,
        Deadline::now() + Duration::from_millis(25),
    )?;
    assert_eq!(
        queued
            .await
            .err()
            .expect("expected rejected motion")
            .to_string(),
        "motion_deadline"
    );
    assert!(requests.try_recv().is_err());
    drop(permit);
    drop(guard);
    assert!(provider.calls.lock().unwrap().is_empty());
    assert_eq!(provider.gate.available_permits(), 1);
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_shared_deadline_drops_pending_remote_and_releases_gate() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let start = Deadline::now();
    let op = provider.start_motion_until(
        "slow",
        "wave",
        snapshot("real", "s", 1),
        true,
        start + DEADLINE,
    )?;
    let (result, late) = tokio::join!(op, async {
        let omni = next(&mut requests).await;
        tokio::time::advance(Duration::from_secs(60)).await;
        omni.response.send(Ok(valid("wrong-id"))).unwrap();
        next(&mut requests).await.response
    });
    assert_eq!(
        result.err().expect("expected rejected motion").to_string(),
        "motion_deadline"
    );
    assert_eq!(Deadline::now() - start, DEADLINE);
    assert!(late.send(Ok(valid("slow"))).is_err());
    assert!(requests.try_recv().is_err());
    assert!(provider.calls.lock().unwrap().is_empty());
    assert_eq!(provider.gate.available_permits(), 1);
    Ok(())
}

#[tokio::test]
async fn motion_late_reply_cannot_complete_or_retire_a_reused_request_id() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let first = provider.start_motion("reuse", "first", snap.clone(), true)?;
    let (cancelled, late) = tokio::join!(first, async {
        let old = next(&mut requests).await;
        provider.cancel_motion_for_session("real", "s");
        assert!(
            provider
                .start_motion("reuse", "new", snap.clone(), false)
                .is_err()
        );
        old.response
    });
    assert_eq!(
        cancelled
            .err()
            .expect("expected rejected motion")
            .to_string(),
        "foreground_cancelled"
    );
    let next_snap = snapshot("real", "s", 2);
    let second = provider.start_motion("reuse", "new", next_snap.clone(), false)?;
    let (result, ()) = tokio::join!(second, async {
        let current = next(&mut requests).await;
        assert!(late.send(Ok(valid("reuse"))).is_err());
        assert!(!provider.cancel_motion("reuse", snap.identity()));
        assert!(
            provider
                .start_motion("reuse", "duplicate", next_snap.clone(), false)
                .is_err()
        );
        current.response.send(Ok(valid("reuse"))).unwrap();
    });
    assert_eq!(result?.finish()?["context_snapshot_id"], next_snap.id());
    assert!(provider.calls.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test]
async fn motion_invalid_input_never_preempts_a_registered_background_call() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let (_guard, _permit, background) =
        provider.register_call("active-memory", "synthetic", true)?;
    let snap = snapshot("real", "s", 1);
    let wrong_task = CompanionContextSnapshot::new(snap.identity(), "tutor_turn", json!({}))?;
    assert!(
        provider
            .start_motion("wrong-task", "wave", wrong_task, true)
            .is_err()
    );
    assert!(
        provider
            .start_motion("invalid id", "wave", snap.clone(), true)
            .is_err()
    );
    assert!(provider.start_motion("empty", "  ", snap, true).is_err());
    assert!(!*background.borrow());
    assert!(requests.try_recv().is_err());
    assert_eq!(provider.calls.lock().unwrap().len(), 1);
    Ok(())
}

#[tokio::test]
async fn motion_and_raw_omni_cancellation_cannot_cross_call_kinds() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let _requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let motion = provider.start_motion("motion", "wave", snap.clone(), true)?;
    let (_omni, _, omni_cancel) =
        provider.register_scoped_call("raw", "synthetic", false, CallScope::OmniInference)?;
    let (_teaching, _, teaching_cancel) = provider.register_call("teaching", "synthetic", false)?;
    assert!(!provider.cancel_omni("motion"));
    assert!(!provider.cancel_omni("teaching"));
    assert!(!provider.cancel_motion("raw", snap.identity()));
    assert!(!*omni_cancel.borrow());
    assert!(provider.cancel_omni("raw"));
    assert!(*omni_cancel.borrow());
    assert!(!*teaching_cancel.borrow());
    assert!(provider.cancel_motion("motion", snap.identity()));
    assert_eq!(
        motion
            .await
            .err()
            .expect("expected rejected motion")
            .to_string(),
        "foreground_cancelled"
    );
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_expired_omni_does_not_start_a_remote_attempt() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let op = provider.start_motion("expired", "wave", snapshot("real", "s", 1), true)?;
    let (result, late) = tokio::join!(op, async { next(&mut requests).await.response });
    assert_eq!(
        result.err().expect("expected rejected motion").to_string(),
        "motion_deadline"
    );
    assert!(late.send(Err(anyhow!("late transport failure"))).is_err());
    assert!(requests.try_recv().is_err());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_completed_candidate_remains_cancellable_until_delivery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let op = provider.start_motion("complete", "wave", snap.clone(), false)?;
    let (receipt, ()) = tokio::join!(op, async {
        next(&mut requests)
            .await
            .response
            .send(Ok(valid("complete")))
            .unwrap();
    });
    let receipt = receipt?;
    assert_eq!(provider.gate.available_permits(), 1);
    assert!(
        provider
            .start_motion("complete", "new", snap.clone(), false)
            .is_err()
    );
    assert!(provider.cancel_motion("complete", snap.identity()));
    assert_eq!(
        receipt.finish().unwrap_err().to_string(),
        "foreground_cancelled"
    );
    assert!(!provider.cancel_motion("complete", snap.identity()));
    assert!(provider.calls.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_completed_candidate_can_expire_before_delivery() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let op = provider.start_motion("late", "wave", snapshot("real", "s", 1), false)?;
    let (receipt, ()) = tokio::join!(op, async {
        next(&mut requests)
            .await
            .response
            .send(Ok(valid("late")))
            .unwrap();
    });
    tokio::time::advance(DEADLINE).await;
    assert_eq!(
        receipt?.finish().unwrap_err().to_string(),
        "motion_deadline"
    );
    assert!(provider.calls.lock().unwrap().is_empty());
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_delivery_wait_retires_while_the_host_lock_is_unavailable() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let snap = snapshot("real", "s", 1);
    let host_lock = tokio::sync::Mutex::new(());
    let _held_by_cleanup = host_lock.lock().await;
    for cancel in [true, false] {
        let op = provider.start_motion("waiting", "wave", snap.clone(), false)?;
        let (receipt, ()) = tokio::join!(op, async {
            next(&mut requests)
                .await
                .response
                .send(Ok(valid("waiting")))
                .unwrap();
        });
        let mut receipt = receipt?;
        let waiting = async {
            let _host = receipt.wait_while_current(host_lock.lock()).await?;
            receipt.finish()
        };
        let (result, ()) = tokio::join!(biased; waiting, async {
            if cancel {
                assert!(provider.cancel_motion("waiting", snap.identity()));
            }
        });
        assert_eq!(
            result.unwrap_err().to_string(),
            if cancel {
                "foreground_cancelled"
            } else {
                "motion_deadline"
            }
        );
        assert!(provider.calls.lock().unwrap().is_empty());
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn motion_attempts_receive_remaining_registration_budget_after_queue_wait() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let (background, permit, _) = provider.register_call("background", "other", true)?;
    let snap = snapshot("simulator", "budget", 1);
    let op = provider.start_motion("budget", "wave", snap.clone(), true)?;
    let (result, ()) = tokio::join!(op, async {
        tokio::time::advance(Duration::from_secs(20)).await;
        drop(permit);
        drop(background);
        let omni = next(&mut requests).await;
        assert_eq!(omni.provider, "qwen_omni");
        assert_eq!(omni.remaining_budget, Duration::from_secs(70));
        tokio::time::advance(Duration::from_secs(30)).await;
        omni.response
            .send(Err(anyhow!("local provider failure")))
            .unwrap();
        let remote = next(&mut requests).await;
        assert_eq!(remote.provider, "deepseek_flash");
        assert_eq!(remote.remaining_budget, Duration::from_secs(40));
        assert_eq!(remote.user, omni.user);
        remote.response.send(Ok(valid("budget"))).unwrap();
    });
    let result = result?.finish()?;
    assert_eq!(result["provider"], "deepseek_flash");
    assert_eq!(result["context_snapshot_id"], snap.id());
    assert!(requests.try_recv().is_err());
    Ok(())
}

#[tokio::test]
async fn motion_sidecar_deadline_never_spends_remote_fallback_permission() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut provider = KimiProvider::new(dir.path())?;
    let mut requests = provider.scripted_motion_for_test();
    let op = provider.start_motion(
        "sidecar-deadline",
        "wave",
        snapshot("simulator", "deadline", 1),
        true,
    )?;
    let (result, ()) = tokio::join!(op, async {
        let local = next(&mut requests).await;
        assert_eq!(local.provider, "qwen_omni");
        local.response.send(Err(anyhow!("omni_deadline"))).unwrap();
    });
    assert_eq!(
        result.err().expect("expired local request").to_string(),
        "motion_deadline"
    );
    assert!(
        requests.try_recv().is_err(),
        "deadline must not start DeepSeek"
    );
    assert!(provider.calls.lock().unwrap().is_empty());
    assert_eq!(provider.gate.available_permits(), 1);
    Ok(())
}

#[tokio::test]
async fn motion_sidecar_disconnect_or_owner_stop_never_enters_remote_fallback() -> Result<()> {
    for code in ["omni_client_disconnected", "omni_service_stopping"] {
        let dir = tempfile::tempdir()?;
        let mut provider = KimiProvider::new(dir.path())?;
        let mut requests = provider.scripted_motion_for_test();
        let operation = provider.start_motion(
            "sidecar-cancelled",
            "wave",
            snapshot("simulator", "cancelled", 1),
            true,
        )?;
        let (result, ()) = tokio::join!(operation, async {
            let local = next(&mut requests).await;
            assert_eq!(local.provider, "qwen_omni");
            local.response.send(Err(anyhow!(code))).unwrap();
        });
        assert_eq!(
            result.err().expect("terminal cancellation").to_string(),
            "foreground_cancelled"
        );
        assert!(
            requests.try_recv().is_err(),
            "{code} must not start DeepSeek"
        );
        assert!(provider.calls.lock().unwrap().is_empty());
        assert_eq!(provider.gate.available_permits(), 1);
    }
    Ok(())
}
