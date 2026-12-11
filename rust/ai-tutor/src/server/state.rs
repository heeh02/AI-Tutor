//! Read model assembled from the workstation's current profile, services and receipts.
use super::{Workstation, parent_growth};
use crate::store::s;
use anyhow::Result;
use serde_json::{Value, json};
use std::{sync::atomic::Ordering, time::Instant};

impl Workstation {
    pub fn state(&self) -> Result<Value> {
        let current = self.current.lock().unwrap().clone();
        let stores = self.stores.lock().unwrap();
        let mut learners = vec![];
        let mut persisted = serde_json::Map::new();
        for store in stores.values() {
            learners.extend(store.learners()?);
            for (key, value) in store.run_metrics()?.as_object().into_iter().flatten() {
                let count = persisted.get(key).and_then(Value::as_u64).unwrap_or(0)
                    + value.as_u64().unwrap_or(0);
                persisted.insert(key.clone(), json!(count));
            }
        }
        let (session, parent_digest, companion_identity) = if let Some((ns, sid)) = current {
            let store = &stores[&ns];
            let session = store.session(&sid)?;
            let parent_digest = parent_growth::project(store, &session)?;
            let learner = store.learner(s(&session, "learner_id"))?;
            let identity =
                crate::companion::CompanionIdentity::from_session(&ns, &session, &learner)?;
            (session, parent_digest, Some(identity))
        } else {
            (Value::Null, parent_growth::empty_digest(), None)
        };
        drop(stores);
        let ptz = self.ptz.status();
        let mut camera = self.camera.status();
        camera["ptz"] = ptz.clone();
        let mut metrics = self.metrics.lock().unwrap().clone();
        metrics["uptime_seconds"] = json!(self.started.elapsed().as_secs());
        metrics["runtime_observations"] =
            crate::gpu_resource_policy::observations::snapshot(&self.root);
        metrics["persisted_requests"] =
            json!(persisted.values().filter_map(Value::as_u64).sum::<u64>());
        metrics["persisted_runs"] = Value::Object(persisted);
        let mut system = sysinfo::System::new();
        let pid = sysinfo::get_current_pid().map_err(anyhow::Error::msg)?;
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        metrics["memory_mb"] = system
            .process(pid)
            .map(|p| json!(p.memory() / 1024 / 1024))
            .unwrap_or(Value::Null);
        let local_memory = self.local_memory.status(
            &session,
            &learners,
            self.shutting_down.load(Ordering::SeqCst),
        );
        let mut teaching = self.provider.foreground_status();
        if self.delivery_mode.segments() && self.provider.supports_teaching_scene() {
            teaching["scene_reply_contract"] = json!("teaching_scene_reply_v1");
        }
        let audio = self.audio.status();
        let local_speech = self.local_speech_status();
        let local_asr = self.local_asr_status();
        let final_asr = self.final_asr_status();
        let capabilities = crate::companion::catalog(
            &self.root,
            crate::companion::RuntimeCapabilities {
                teaching: &teaching,
                audio: &audio,
                local_speech: &local_speech,
                local_asr: &local_asr,
                final_asr: &final_asr,
                local_memory: &local_memory,
            },
        );
        let world = match companion_identity.as_ref() {
            Some(identity) => crate::companion::world_snapshot_with_execution(
                identity,
                &camera,
                &mut self.motion_execution.lock().unwrap(),
                Instant::now(),
            ),
            None => crate::companion::world_snapshot(None, &camera, "lite"),
        };
        let scene_capability = json!({
            "available": true,
            "contract_version": "companion_scene_task_v1",
            "backend_id": "kinematic_v1",
            "snapshot_version": "companion_scene_snapshot_room_v1",
            "virtual_only": true,
            "actuator_execution": false,
            "activity_intents": {
                "available": true,
                "contract_version": "companion_activity_scene_intent_v1",
                "proposal_version": "companion_scene_proposal_v1",
                "source_contract": "learning_submission_v2",
                "skills": ["approach_face", "approach_face_wave"],
                "creator": "bound_renderer_bridge",
                "max_steps": 64,
                "max_replans": 4,
                "max_task_duration_ms": 60000,
                "active_pointing": false
            }
        });
        let api_capabilities = json!({
            "submission_recovery": {"available": true, "contract_version": "learning_submission_v2"},
            "question_lifecycle": {"available": true, "contract_version": "question_lifecycle_v2"},
            "forget_confirmation": {"available": true, "contract_version": "forget_confirmation_v2"},
            "learning_evidence": {"available": true, "contract_version": "learning_evidence_v2"},
            "learning_answers": {
                "available": true,
                "contract_version": "learning_answers_v1",
                "voice_input_contract": "voice_answer_v1",
                "voice_submission_contract": "learning_submission_v2"
            },
            "activity_start": {"available": true, "contract_version": "c2_activity_start_v1"},
            "selective_forget": {"available": true, "contract_version": "selective_forget_v1"},
            "confirmed_input": {"available": true, "contract_version": "confirmed_input_v1"},
            "companion_motion": crate::companion::legacy_motion_capability(),
            "companion_scene": scene_capability,
            "model_evidence": {
                "available": true,
                "contract_version": "model_evidence_v1",
                "contract_revision": "ef88b8ee20a1015640db6923bbe5675971d6c755"
            }
        });
        let scene_teaching_proposal = self.current_teaching_scene_offer(&session);
        Ok(json!({
            "learners": learners,
            "session": session,
            "scene_teaching_proposal":scene_teaching_proposal,
            "parent_digest": parent_digest,
            "tutor_delivery": self.delivery_mode.status(),
            "voice_loop": self.voice_loop_status(),
            "ui_preferences": self.ui_preferences.lock().unwrap().get()?,
            "camera": camera,
            "kimi": self.provider.status(),
            "teaching": teaching,
            "teaching_remote_fallback": self.teaching_permission_status(&session),
            "audio": audio,
            "local_speech": local_speech,
            "local_asr": local_asr,
            "final_asr": final_asr,
            "local_memory": local_memory,
            "metrics": metrics,
            "errors": self.errors.lock().unwrap().clone(),
            "ptz": ptz,
            "emotion": {"enabled": false},
            "actuator_execution": false,
            "implementation": "Rust native + Rust WebAssembly",
            "companion": {"capabilities": capabilities, "world": world},
            "capabilities": api_capabilities
        }))
    }
}
