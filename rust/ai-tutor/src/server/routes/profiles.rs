//! Profile-scoped history, review, preferences, corrections and forgetting.
use super::super::{Workstation, allowed_keys, text};
use crate::store::s;
use anyhow::{Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::sync::Arc;
use std::{sync::atomic::Ordering, time::Instant};

async fn forget(
    app: &Workstation,
    lid: &str,
    mid: Option<&&str>,
    correction: Option<&str>,
) -> Result<Value> {
    let _guard = app.control.lock().await;
    let ns = app.owner(lid)?;
    let current = app.current.lock().unwrap().clone();
    let active = if let Some((namespace, sid)) = current {
        app.stores.lock().unwrap()[&namespace]
            .session(&sid)
            .is_ok_and(|session| s(&session, "learner_id") == lid)
    } else {
        false
    };
    if active {
        app.cancel().await?;
        app.audio.discard_recording();
    }
    app.provider.cleanup_owned(lid).await?;
    let stores = app.stores.lock().unwrap();
    let store = &stores[&ns];
    if let Some(content) = correction {
        let id = store.correct_memory(lid, mid.ok_or_else(|| anyhow!("缺少记忆编号"))?, content)?;
        Ok(json!({"memory_id":id}))
    } else {
        store.forget(lid, mid.copied())?;
        Ok(json!({"ok":true,"context_reset":true}))
    }
}

pub(super) async fn dispatch(
    app: Arc<Workstation>,
    method: &str,
    route: &[&str],
    data: &Value,
) -> Result<Value> {
    match (method, route) {
        ("POST", []) => {
            allowed_keys(data, &["name", "language", "help_style", "namespace"])?;
            let name = text(data, "name", 1, 48)?.trim();
            ensure!(!name.is_empty(), "请输入匿名档案名称");
            let ns = data["namespace"].as_str().unwrap_or("real");
            let language = data["language"].as_str().unwrap_or("zh");
            let style = data["help_style"].as_str().unwrap_or("one_step");
            ensure!(
                ["real", "simulator"].contains(&ns)
                    && ["zh", "en", "zh-CN", "en-US"].contains(&language)
                    && ["one_step", "guided", "direct"].contains(&style),
                "设置不符合允许值"
            );
            app.stores.lock().unwrap()[ns].create_learner(name, language, style)
        }
        ("GET", [lid, "sessions"]) => app.activity_catalog(lid, Default::default()),
        ("POST", [lid, "sessions", source_sid, "continue"]) => {
            app.continue_activity(lid, source_sid, data).await
        }
        ("GET", [lid, "memories"]) => {
            let ns = app.owner(lid)?;
            Ok(json!(app.stores.lock().unwrap()[&ns].memories(lid)?))
        }
        ("GET", [lid, "sessions", sid, "memory-review"]) => app.memory_review_snapshot(lid, sid),
        ("POST", [lid, "sessions", sid, "memory-review"]) => {
            app.start_memory_review(lid, sid, data).await
        }
        ("POST", [lid, "sessions", sid, "memory-review", "cancel"]) => {
            allowed_keys(data, &[])?;
            app.cancel_memory_review(lid, sid).await
        }
        (
            "POST",
            [
                lid,
                "sessions",
                sid,
                "memory-review",
                "candidates",
                candidate,
            ],
        ) => {
            allowed_keys(data, &["decision"])?;
            app.decide_memory_review(lid, sid, candidate, text(data, "decision", 1, 16)?)
                .await
        }
        ("POST", [lid, "sessions", sid, "help-preference"]) => {
            let _control = app.control.lock().await;
            ensure!(!app.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
            let (ns, session) = app.writable(sid)?;
            ensure!(
                s(&session, "learner_id") == *lid,
                "讲解偏好档案与会话不一致"
            );
            // This explicit action advances the learner's memory epoch inside
            // its transaction. Never cancel/bump the session before validating
            // the request, and never repeat that write for a lost-response retry.
            let response = app.stores.lock().unwrap()[&ns].save_help_preference(lid, sid, data)?;
            if response["replayed"] != true {
                app.invalidate_companion_execution_with_scene(
                    &app.motion_execution,
                    &app.motion_scenes,
                    "preference_changed",
                );
                app.teaching_routes.revoke_session(sid);
                app.completed_transcript.lock().unwrap().take();
                app.provider.cancel_motion_for_session(&ns, sid);
                app.memory_worker.preempt();
                *app.last_input.lock().unwrap() = Instant::now();
                app.notify("memory.updated");
            }
            Ok(response)
        }
        ("GET", [lid, "sessions", sid, "comparisons"]) => {
            let ns = app.owner(lid)?;
            app.stores.lock().unwrap()[&ns].comparisons(lid, sid)
        }
        ("POST", [lid, "sessions", sid, "comparisons"]) => {
            let _control = app.control.lock().await;
            ensure!(!app.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
            let (ns, session) = app.writable(sid)?;
            ensure!(
                s(&session, "learner_id") == *lid,
                "比较记录档案与会话不一致"
            );
            // Validate before cancelling; a lost response may be retried while a
            // newer lesson is already running. That retry must not stop it.
            let replay = app.stores.lock().unwrap()[&ns].comparison_replay(lid, sid, data)?;
            if let Some(response) = replay {
                return Ok(response);
            }
            app.cancel().await?;
            app.audio.discard_recording();
            let response = app.stores.lock().unwrap()[&ns].save_comparison(lid, sid, data)?;
            *app.last_input.lock().unwrap() = Instant::now();
            app.notify("activity.updated");
            Ok(response)
        }
        ("GET", [lid, "memories", mid, "evidence"]) => {
            let ns = app.owner(lid)?;
            app.stores.lock().unwrap()[&ns].memory_evidence(lid, mid)
        }
        ("DELETE", [lid, "data"]) | ("DELETE", [lid, "memories"]) => {
            forget(&app, lid, None, None).await
        }
        ("DELETE", [_, "memories", _]) => {
            bail!("单项遗忘需要先查看影响范围，再使用确认操作")
        }
        ("PATCH", [lid, "memories", mid]) => {
            allowed_keys(data, &["content"])?;
            forget(&app, lid, Some(mid), Some(text(data, "content", 1, 800)?)).await
        }
        _ => bail!("接口不存在"),
    }
}
