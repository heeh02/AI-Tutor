//! Bind an editable transcript to the exact session and language that recorded it.
//! The single capture owner still lives in AudioService; this is only its context.
use super::*;
use crate::store::{
    AnswerIdentity, AnswerIntent, AnswerRevision, AnswerSourceRef, ConfirmedInputSource,
    HintReceiptRef,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq, Clone, Copy)]
enum VoiceAnswerVersion {
    #[serde(rename = "voice_answer_v1")]
    V1,
}

#[derive(Debug, Deserialize, Serialize, Clone, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct RecordingQuestion {
    event_id: String,
    event_version: i64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AnswerTarget {
    contract_version: VoiceAnswerVersion,
    identity: AnswerIdentity,
    question: RecordingQuestion,
}

fn check_current_question(
    store: &Store,
    identity: &AnswerIdentity,
    event_id: &str,
    version: i64,
) -> Result<()> {
    let current = store.current_learning_question(identity)?;
    ensure!(
        current["can_answer"] == true
            && current["question"]["event_id"] == event_id
            && current["question"]["event_version"] == version,
        "voice_answer_question_stale"
    );
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RecordingBinding {
    namespace: String,
    learner_id: String,
    learner_epoch: i64,
    session_id: String,
    activity_id: String,
    question: Option<RecordingQuestion>,
    session_generation: i64,
    language: String,
    recording_generation: u64,
}

/// One bounded in-memory ASR final. The original is never taken from a turn POST.
pub(super) struct CompletedTranscript {
    binding: RecordingBinding,
    receipt_id: String,
    transcript: String,
}

#[derive(serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum TurnInputOrigin {
    Typed {},
    ReviewedText {},
    ConfirmedTranscript { receipt_id: String },
}

/// The public v1 answer wire has no field that can supply an original ASR final.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct VoiceAnswerSubmission {
    contract_version: VoiceAnswerVersion,
    identity: AnswerIdentity,
    request_id: String,
    question: AnswerSourceRef,
    text: String,
    input: TurnInputOrigin,
    revision: AnswerRevision,
    hint: Option<HintReceiptRef>,
}

impl VoiceAnswerSubmission {
    pub(super) fn into_intent(self, input: crate::store::AnswerInput) -> AnswerIntent {
        AnswerIntent {
            identity: self.identity,
            request_id: self.request_id,
            question: self.question,
            text: self.text,
            input,
            revision: self.revision,
            hint: self.hint,
        }
    }

    fn parse(data: &Value) -> Result<(Self, String)> {
        let wire: Self = serde_json::from_value(data.clone())?;
        ensure!(
            wire.contract_version == VoiceAnswerVersion::V1
                && !wire.text.trim().is_empty()
                && wire.text.chars().count() <= 4000,
            "voice_answer_text_invalid"
        );
        ensure!(
            !wire.request_id.is_empty()
                && wire.request_id.len() <= 96
                && wire
                    .request_id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b)),
            "voice_answer_nonce_invalid"
        );
        let mut canonical = data.clone();
        canonical.sort_all_objects();
        let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&canonical)?));
        Ok((wire, digest))
    }
}

struct RecordingTicket<'a> {
    session_id: &'a str,
    recording_generation: u64,
    context: Option<(i64, &'a str)>,
    answer_target: Option<AnswerTarget>,
}
impl<'a> RecordingTicket<'a> {
    fn parse(data: &'a Value) -> Result<Self> {
        allowed_keys(
            data,
            &[
                "session_id",
                "session_generation",
                "language",
                "recording_generation",
                "answer_target",
            ],
        )?;
        let context = if data.get("session_generation").is_some() || data.get("language").is_some()
        {
            let generation = data["session_generation"]
                .as_i64()
                .filter(|v| *v >= 0)
                .ok_or_else(|| anyhow!("缺少有效会话代次"))?;
            let language = text(data, "language", 2, 5)?;
            ensure!(
                ["zh", "en", "zh-CN", "en-US"].contains(&language),
                "录音语言无效"
            );
            Some((generation, language))
        } else {
            // Legacy manual clients still send the audio token, but the server
            // must have a registered start binding; never infer a fresh one here.
            None
        };
        Ok(Self {
            session_id: text(data, "session_id", 1, 80)?,
            recording_generation: data["recording_generation"]
                .as_u64()
                .ok_or_else(|| anyhow!("缺少有效录音代次"))?,
            context,
            answer_target: data
                .get("answer_target")
                .map(|target| serde_json::from_value(target.clone()))
                .transpose()?,
        })
    }
    fn matches(&self, binding: &RecordingBinding) -> bool {
        self.session_id == binding.session_id
            && self.recording_generation == binding.recording_generation
            && match (&self.answer_target, &binding.question) {
                (None, None) => true,
                (Some(target), Some(question)) => {
                    self.context.is_some()
                        && question == &target.question
                        && binding.matches_identity(&target.identity)
                }
                _ => false,
            }
            && self.context.is_none_or(|(generation, language)| {
                generation == binding.session_generation && language == binding.language
            })
    }
}

pub(super) fn expected_generation(data: &Value) -> Result<Option<i64>> {
    data.get("expected_generation")
        .map(|value| {
            value
                .as_i64()
                .filter(|v| *v >= 0)
                .ok_or_else(|| anyhow!("会话代次无效"))
        })
        .transpose()
}
pub(super) fn check_expected_generation(session: &Value, expected: Option<i64>) -> Result<()> {
    ensure!(
        expected.is_none_or(|generation| session["generation"] == generation),
        "会话已变化，请核对当前内容后重试"
    );
    Ok(())
}

impl RecordingBinding {
    fn identity(&self) -> AnswerIdentity {
        AnswerIdentity {
            namespace: self.namespace.clone(),
            learner_id: self.learner_id.clone(),
            session_id: self.session_id.clone(),
            activity_id: self.activity_id.clone(),
            learner_epoch: self.learner_epoch,
            generation: self.session_generation,
        }
    }
    fn matches_identity(&self, id: &AnswerIdentity) -> bool {
        self.namespace == id.namespace
            && self.learner_id == id.learner_id
            && self.session_id == id.session_id
            && self.activity_id == id.activity_id
            && self.learner_epoch == id.learner_epoch
            && self.session_generation == id.generation
    }
    fn stamp(&self, value: &mut Value) {
        value["session_id"] = json!(self.session_id);
        value["session_generation"] = json!(self.session_generation);
        value["language"] = json!(self.language);
        value["recording_generation"] = json!(self.recording_generation);
        if let Some(question) = &self.question {
            value["answer_target"] = json!({"contract_version":VoiceAnswerVersion::V1,
                "identity":self.identity(),"question":question});
        }
    }
}

impl Workstation {
    /// Caller holds workstation control and has not yet cancelled the prior generation.
    pub(super) fn confirmed_turn_source(
        &self,
        sid: &str,
        origin: Option<&TurnInputOrigin>,
    ) -> Result<crate::store::ConfirmedInputSource> {
        use crate::store::ConfirmedInputSource;
        match origin {
            None => Ok(ConfirmedInputSource::Unspecified),
            Some(TurnInputOrigin::Typed {}) => Ok(ConfirmedInputSource::Typed),
            Some(TurnInputOrigin::ReviewedText {}) => Ok(ConfirmedInputSource::ReviewedText),
            Some(TurnInputOrigin::ConfirmedTranscript { receipt_id }) => {
                let completed = self.completed_transcript.lock().unwrap();
                let final_text = completed
                    .as_ref()
                    .filter(|entry| {
                        entry.receipt_id == *receipt_id
                            && entry.binding.session_id == sid
                            && entry.binding.question.is_none()
                    })
                    .ok_or_else(|| anyhow!("录音终稿凭据已过期，请核对当前草稿"))?;
                self.recording_is_current(&final_text.binding)?;
                Ok(ConfirmedInputSource::AsrConfirmed {
                    transcript: final_text.transcript.clone(),
                })
            }
        }
    }

    /// E supplies the durable receipt lookup and write. Both callbacks run under
    /// the same SQLite write transaction and must use the supplied Store.
    /// A readback only needs its live owning scope and exact original payload.
    pub(super) async fn with_voice_answer_v1(
        &self,
        data: &Value,
        lookup: impl FnOnce(&Store, &AnswerIdentity, &str, &str) -> Result<Option<Value>>,
        save: impl FnOnce(
            &Store,
            VoiceAnswerSubmission,
            ConfirmedInputSource,
            &str,
            Option<&str>,
        ) -> Result<Value>,
    ) -> Result<Value> {
        let (wire, digest) = VoiceAnswerSubmission::parse(data)?;
        let _guard = self.control.lock().await;
        ensure!(
            !self.shutting_down.load(Ordering::SeqCst),
            "voice_answer_closed"
        );
        let id = &wire.identity;
        ensure!(
            self.current
                .lock()
                .unwrap()
                .as_ref()
                .is_some_and(|(ns, sid)| ns == &id.namespace && sid == &id.session_id),
            "voice_answer_identity_stale"
        );
        let stores = self.stores.lock().unwrap();
        let store = stores
            .get(&id.namespace)
            .ok_or_else(|| anyhow!("voice_answer_identity_stale"))?;
        let (response, consumed, new_write) = store.tx(|| {
            let id = &wire.identity;
            let session = store
                .latest_session(&id.learner_id)?
                .filter(|session| {
                    session["session_id"] == id.session_id
                        && session["learner_id"] == id.learner_id
                        && session["activity_id"] == id.activity_id
                })
                .ok_or_else(|| anyhow!("voice_answer_identity_stale"))?;
            let learner = store.learner(&id.learner_id)?;
            ensure!(
                learner["epoch"] == id.learner_epoch,
                "voice_answer_identity_stale"
            );
            if let Some(response) = lookup(store, id, &wire.request_id, &digest)? {
                return Ok((response, None, false));
            }
            ensure!(
                session["generation"] == id.generation,
                "voice_answer_identity_stale"
            );
            check_current_question(
                store,
                id,
                &wire.question.event_id,
                wire.question.event_version,
            )?;
            let (source, receipt) = match &wire.input {
                TurnInputOrigin::Typed {} => (ConfirmedInputSource::Typed, None),
                TurnInputOrigin::ReviewedText {} => (ConfirmedInputSource::ReviewedText, None),
                TurnInputOrigin::ConfirmedTranscript { receipt_id } => {
                    let completed = self.completed_transcript.lock().unwrap();
                    let entry = completed
                        .as_ref()
                        .filter(|entry| {
                            entry.receipt_id == *receipt_id
                                && entry.binding.matches_identity(id)
                                && learner["language"] == entry.binding.language
                                && entry.binding.question.as_ref().is_some_and(|q| {
                                    q.event_id == wire.question.event_id
                                        && q.event_version == wire.question.event_version
                                })
                                && self.audio.status()["recording_generation"]
                                    == entry.binding.recording_generation
                        })
                        .ok_or_else(|| anyhow!("voice_answer_ticket_stale"))?;
                    (
                        ConfirmedInputSource::AsrConfirmed {
                            transcript: entry.transcript.clone(),
                        },
                        Some(receipt_id.clone()),
                    )
                }
            };
            let response = save(store, wire, source, &digest, receipt.as_deref())?;
            Ok((response, receipt, true))
        })?;
        // An external connection can only win after the transaction releases.
        // The durable receipt/ticket constraint handles it even if this process exits here.
        if let Some(receipt_id) = consumed {
            let mut completed = self.completed_transcript.lock().unwrap();
            if completed
                .as_ref()
                .is_some_and(|entry| entry.receipt_id == receipt_id)
            {
                completed.take();
            }
        }
        if new_write {
            self.notify("state.changed");
        }
        Ok(response)
    }

    /// The barge-in owner already has an open, promoted input. Caller holds
    /// workstation control and the matching lease while committing this ticket.
    pub(super) fn adopt_barge_in_recording(
        &self,
        sid: &str,
        old_generation: i64,
        token: u64,
        input: &crate::audio::InputBinding,
        response: &mut Value,
    ) -> Result<()> {
        let (namespace, session) = self.writable(sid)?;
        ensure!(
            session["generation"] == old_generation,
            "打断录音的会话已变化"
        );
        ensure!(
            self.audio.status()["recording_generation"] == token,
            "打断录音已取消"
        );
        self.audio
            .validate_input_selection(&crate::audio::InputSelection::Bound(input.clone()))?;
        ensure!(
            self.recording.lock().unwrap().is_none(),
            "已有另一段绑定录音"
        );
        let new_generation = self.stores.lock().unwrap()[&namespace].bump(sid, "idle")?;
        self.provider.cancel_motion_for_session(&namespace, sid);
        self.invalidate_companion_execution(&self.motion_execution, "preempted");
        self.teaching_routes.revoke_session(sid);
        self.completed_transcript.lock().unwrap().take();
        ensure!(new_generation == old_generation + 1, "打断录音代次不连续");
        let binding = self.recording_context(sid, token, None)?;
        self.recording_is_current(&binding)?;
        binding.stamp(response);
        *self.recording.lock().unwrap() = Some(binding);
        Ok(())
    }

    fn recording_context(
        &self,
        sid: &str,
        recording_generation: u64,
        question: Option<RecordingQuestion>,
    ) -> Result<RecordingBinding> {
        let (namespace, session) = self.writable(sid)?;
        let learner_id = s(&session, "learner_id").to_owned();
        let stores = self.stores.lock().unwrap();
        let store = &stores[&namespace];
        let learner = store.learner(&learner_id)?;
        let binding = RecordingBinding {
            namespace,
            learner_id,
            learner_epoch: learner["epoch"]
                .as_i64()
                .ok_or_else(|| anyhow!("档案版本无效"))?,
            session_id: sid.into(),
            activity_id: s(&session, "activity_id").into(),
            question,
            session_generation: session["generation"]
                .as_i64()
                .ok_or_else(|| anyhow!("会话代次无效"))?,
            language: s(&learner, "language").to_owned(),
            recording_generation,
        };
        if let Some(question) = &binding.question {
            check_current_question(
                store,
                &binding.identity(),
                &question.event_id,
                question.event_version,
            )?;
        }
        Ok(binding)
    }
    fn recording_is_current(&self, binding: &RecordingBinding) -> Result<()> {
        ensure!(!self.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
        ensure!(
            self.audio.status()["recording_generation"] == binding.recording_generation,
            "录音请求已过期，请重新录音"
        );
        ensure!(
            self.recording_context(
                &binding.session_id,
                binding.recording_generation,
                binding.question.clone()
            )? == *binding,
            "录音所用会话或语言已变化，请重新录音"
        );
        Ok(())
    }
    fn recording_for_ticket(&self, ticket: &RecordingTicket<'_>) -> Result<RecordingBinding> {
        self.recording
            .lock()
            .unwrap()
            .as_ref()
            .filter(|binding| ticket.matches(binding))
            .cloned()
            .ok_or_else(|| anyhow!("录音请求已过期，请重新录音"))
    }
    pub(super) async fn start_bound_recording(&self, data: &Value) -> Result<Value> {
        allowed_keys(
            data,
            &[
                "session_id",
                "expected_generation",
                "device_id",
                "device_key",
                "expected_input_topology_revision",
                "endpoint_mode",
                "voice_loop",
                "answer_target",
            ],
        )?;
        let sid = text(data, "session_id", 1, 80)?;
        let expected = expected_generation(data)?;
        let loop_tag = voice_loop::LoopTag::parse(data.get("voice_loop"))?;
        let target: Option<AnswerTarget> = data
            .get("answer_target")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?;
        ensure!(
            target.is_none() || loop_tag.is_none(),
            "voice_answer_requires_manual_review"
        );
        let mode: crate::audio::EndpointMode = data
            .get("endpoint_mode")
            .map(|value| serde_json::from_value(value.clone()))
            .transpose()?
            .unwrap_or_default();
        let device = data
            .get("device_id")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|v| usize::try_from(v).ok())
                    .ok_or_else(|| anyhow!("录音设备编号无效"))
            })
            .transpose()?;
        let selection = match (
            data.get("device_key"),
            data.get("expected_input_topology_revision"),
        ) {
            (None, None) => crate::audio::InputSelection::Legacy(device),
            (Some(_), Some(revision)) => {
                ensure!(device.is_none(), "稳定设备绑定不能混用旧设备编号");
                let key = text(data, "device_key", 1, 96)?;
                ensure!(key.is_ascii(), "麦克风设备标识无效");
                let topology_revision = revision
                    .as_u64()
                    .filter(|v| *v > 0)
                    .ok_or_else(|| anyhow!("麦克风设备版本无效"))?;
                crate::audio::InputSelection::Bound(crate::audio::InputBinding {
                    device_key: key.to_owned(),
                    topology_revision,
                })
            }
            _ => bail!("麦克风设备标识和版本必须同时提供"),
        };
        let _guard = self.control.lock().await;
        ensure!(!self.shutting_down.load(Ordering::SeqCst), "工作台正在关闭");
        let (_, session) = self.writable(sid)?;
        check_expected_generation(&session, expected)?;
        if let Some(target) = &target {
            ensure!(
                expected == Some(target.identity.generation),
                "voice_answer_identity_stale"
            );
            let before = self.recording_context(sid, 0, Some(target.question.clone()))?;
            ensure!(
                before.matches_identity(&target.identity),
                "voice_answer_identity_stale"
            );
        }
        // A stale selection cannot cancel a teaching turn or reserve audio.
        self.audio.validate_endpoint_selection(&selection, mode)?;
        let status = self.audio.status();
        ensure!(status["recording"] != true, "已有录音，请先松开或停止");
        ensure!(
            status["capture_pending_result"] != true,
            "上一段录音尚未处理，请先停止或丢弃"
        );
        ensure!(
            status["state"] != "transcribing",
            "本地转写尚未结束，请稍候"
        );
        // This is the only cancellation/bump performed by a new recording.
        let mut loop_operation = None;
        if let Some(tag) = &loop_tag {
            ensure!(expected.is_some(), "语音轮换缺少会话代次");
            self.begin_loop_recording(tag, sid, &selection, mode)?;
            loop_operation = Some(self.loop_operation(tag));
            self.cancel_turn().await?;
            self.loop_generation(tag, sid)?;
        } else {
            self.cancel().await?;
        }
        *self.recording.lock().unwrap() = None;
        let mut response = self
            .audio
            .start_recording_with_endpoint_reserved(selection.clone(), mode, |token| {
                loop_tag
                    .as_ref()
                    .is_none_or(|tag| self.loop_recording_reserved(tag, token))
            })
            .await?;
        let token = response["recording_generation"]
            .as_u64()
            .ok_or_else(|| anyhow!("录音回执缺少代次"))?;
        // Selection/cancel may advance the generation once. Bind the new recording to
        // that returned identity; never transfer an old question to another activity.
        let binding = (|| -> Result<_> {
            let binding =
                self.recording_context(sid, token, target.as_ref().map(|t| t.question.clone()))?;
            if let Some(target) = target {
                let mut expected = target.identity;
                expected.generation = expected
                    .generation
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("voice_answer_identity_stale"))?;
                ensure!(
                    binding.matches_identity(&expected),
                    "voice_answer_identity_stale"
                );
            }
            self.recording_is_current(&binding)?;
            self.audio.validate_input_selection(&selection)?;
            Ok(binding)
        })();
        let binding = match binding {
            Ok(binding) => binding,
            Err(error) => {
                let _ = self.audio.discard_recording_expected(token);
                return Err(error);
            }
        };
        binding.stamp(&mut response);
        if let Some(tag) = &loop_tag {
            if let Err(error) = self.loop_recording_started(tag, token) {
                let _ = self.audio.discard_recording_expected(token);
                return Err(error);
            }
            response["voice_loop"] = self.voice_loop_echo(tag)?;
        }
        *self.recording.lock().unwrap() = Some(binding);
        if let Some(operation) = &mut loop_operation {
            operation.complete();
        }
        self.notify("audio.changed");
        Ok(response)
    }
    pub(super) async fn discard_bound_recording(&self, data: &Value) -> Result<Value> {
        let ticket = RecordingTicket::parse(data)?;
        let _guard = self.control.lock().await;
        let binding = self.recording_for_ticket(&ticket)?;
        // A delayed Start acknowledgement may clean up its own capture even
        // after the teaching generation changed. Its audio CAS cannot touch a
        // newer capture, and cleanup never returns a transcript.
        self.audio
            .discard_recording_expected(binding.recording_generation)?;
        self.pause_voice_loop_recording(binding.recording_generation, "discarded");
        *self.recording.lock().unwrap() = None;
        let mut response = json!({"ok":true});
        binding.stamp(&mut response);
        Ok(response)
    }
    pub(super) async fn stop_bound_recording(&self, data: &Value) -> Result<Value> {
        let ticket = RecordingTicket::parse(data)?;
        let binding = {
            let _guard = self.control.lock().await;
            let binding = self.recording_for_ticket(&ticket)?;
            self.recording_is_current(&binding)?;
            self.loop_recording_finalizing(binding.recording_generation);
            binding
        };
        // No workstation/database lock is held while CPU/service ASR runs.
        let response = match self
            .audio
            .stop_recording_expected(&binding.language, binding.recording_generation)
            .await
        {
            Ok(response) => response,
            Err(error) => {
                self.pause_voice_loop_recording(
                    binding.recording_generation,
                    "transcription_failed",
                );
                return Err(error);
            }
        };
        let _guard = self.control.lock().await;
        let result = self.finish_bound_recording(&binding, response);
        if let Ok(response) = &result {
            self.loop_recording_final(binding.recording_generation, response);
        } else {
            self.pause_voice_loop_recording(binding.recording_generation, "transcript_stale");
        }
        result
    }
    fn finish_bound_recording(
        &self,
        binding: &RecordingBinding,
        mut response: Value,
    ) -> Result<Value> {
        self.recording_is_current(binding)?;
        let mut active = self.recording.lock().unwrap();
        ensure!(
            active.as_ref() == Some(binding),
            "转写请求已过期，请重新录音"
        );
        binding.stamp(&mut response);
        let completed = response["text"]
            .as_str()
            .filter(|text| {
                response["error"].is_null()
                    && !text.trim().is_empty()
                    && text.chars().count() <= 4000
            })
            .map(|text| CompletedTranscript {
                binding: binding.clone(),
                receipt_id: uid("transcript"),
                transcript: text.to_owned(),
            });
        if let Some(entry) = &completed {
            response["transcript_receipt_id"] = json!(entry.receipt_id);
            response["transcript_learner_epoch"] = json!(binding.learner_epoch);
        }
        *self.completed_transcript.lock().unwrap() = completed;
        *active = None;
        Ok(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::recording_test::TestRecordingOwner;

    include!("recording_tests.rs");
    use std::{
        future::{Future, poll_fn},
        task::Poll,
    };

    async fn pump<F: Future>(owner: &mut TestRecordingOwner, future: F) -> F::Output {
        let mut future = std::pin::pin!(future);
        tokio::time::timeout(
            Duration::from_secs(3),
            poll_fn(|cx| {
                if let Poll::Ready(value) = future.as_mut().poll(cx) {
                    return Poll::Ready(value);
                }
                owner.pump();
                cx.waker().wake_by_ref();
                Poll::Pending
            }),
        )
        .await
        .expect("fake owner operation must finish without a device")
    }
    async fn fixture() -> Result<(
        tempfile::TempDir,
        Arc<Workstation>,
        String,
        String,
        TestRecordingOwner,
    )> {
        let dir = tempfile::tempdir()?;
        let mut app = Workstation::new(dir.path().into(), "recording-fixture".into())?;
        app.audio.close().await;
        let (audio, owner) = AudioService::recording_test_channel(dir.path().into());
        Arc::get_mut(&mut app).unwrap().audio = Arc::new(audio);
        let (sid, lid) = {
            let stores = app.stores.lock().unwrap();
            let store = &stores["simulator"];
            let learner = store.create_learner("recording fixture", "zh", "guided")?;
            let lid = s(&learner, "learner_id").to_owned();
            (
                s(&store.create_session(&lid)?, "session_id").to_owned(),
                lid,
            )
        };
        *app.current.lock().unwrap() = Some(("simulator".into(), sid.clone()));
        Ok((dir, app, sid, lid, owner))
    }
    async fn start(app: &Workstation, sid: &str, owner: &mut TestRecordingOwner) -> Result<Value> {
        let generation =
            app.stores.lock().unwrap()["simulator"].session(sid)?["generation"].clone();
        let response = pump(
            owner,
            app.start_bound_recording(&json!({"session_id":sid,
            "expected_generation":generation})),
        )
        .await?;
        Ok(
            json!({"session_id":response["session_id"],"session_generation":response["session_generation"],
            "language":response["language"],"recording_generation":response["recording_generation"]}),
        )
    }

    #[tokio::test]
    async fn recording_start_binds_actual_context_and_bumps_only_once() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let ticket = start(&app, &sid, &mut owner).await?;
        assert_eq!(ticket["session_generation"], 1);
        assert_eq!(ticket["language"], "zh");
        assert_eq!(ticket["recording_generation"], 1);
        assert_eq!(owner.starts, 1);
        let before = app.audio.status();
        assert!(
            app.start_bound_recording(&json!({"session_id":sid,"expected_generation":1}))
                .await
                .is_err()
        );
        assert_eq!(
            app.stores.lock().unwrap()["simulator"].session(&sid)?["generation"],
            1
        );
        assert_eq!(
            app.audio.status()["recording_generation"],
            before["recording_generation"]
        );
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn invalid_stable_device_binding_never_cancels_teaching_or_reserves_audio() -> Result<()>
    {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let before = app.audio.status()["recording_generation"].clone();
        for fields in [
            json!({"device_key":"foreign"}),
            json!({"expected_input_topology_revision":1}),
            json!({"device_key":"foreign","expected_input_topology_revision":1}),
            json!({"device_key":"foreign","expected_input_topology_revision":1,"device_id":0}),
            json!({"device_key":"foreign","expected_input_topology_revision":null}),
        ] {
            let mut request = fields;
            request["session_id"] = json!(sid);
            request["expected_generation"] = json!(0);
            assert!(app.start_bound_recording(&request).await.is_err());
            assert_eq!(
                app.stores.lock().unwrap()["simulator"].session(&sid)?["generation"],
                0
            );
            assert_eq!(app.audio.status()["recording_generation"], before);
            assert!(app.recording.lock().unwrap().is_none());
        }
        owner.pump();
        assert_eq!(owner.starts, 0);
        assert_eq!(owner.discards, 0);
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn stale_start_and_text_submit_do_not_cancel_or_change_input_debounce() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        app.stores.lock().unwrap()["simulator"].bump(&sid, "idle")?;
        let before = app.audio.status();
        let last_input = *app.last_input.lock().unwrap();
        for invalid in [json!(0), json!(-1), json!(null), json!("1")] {
            let request = json!({"session_id":sid,"expected_generation":invalid});
            assert!(app.start_bound_recording(&request).await.is_err());
            assert!(
                dispatch(
                    app.clone(),
                    &Method::POST,
                    &format!("/api/sessions/{sid}/turns"),
                    &json!({"text":"synthetic text","expected_generation":invalid})
                )
                .await
                .is_err()
            );
        }
        assert_eq!(
            app.stores.lock().unwrap()["simulator"].session(&sid)?["generation"],
            1
        );
        assert_eq!(
            app.audio.status()["recording_generation"],
            before["recording_generation"]
        );
        assert_eq!(*app.last_input.lock().unwrap(), last_input);
        owner.pump();
        assert_eq!((owner.starts, owner.stops, owner.discards), (0, 0, 0));
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn verified_final_receipt_binds_store_words_and_rejects_replaced_or_stale_recordings()
    -> Result<()> {
        use crate::store::ConfirmedInputSource;
        let (_dir, app, sid, lid, mut owner) = fixture().await?;
        let mut last = String::new();
        for original in ["first final", "  让小金鱼去找月亮\n"] {
            let ticket = start(&app, &sid, &mut owner).await?;
            let binding = app.recording.lock().unwrap().clone().unwrap();
            // A real recording owner closes its input. Only its ASR result is synthetic.
            pump(
                &mut owner,
                app.audio
                    .stop_recording_expected(&binding.language, binding.recording_generation),
            )
            .await?;
            let final_text = app.finish_bound_recording(&binding, json!({"text":original}))?;
            assert_eq!(
                ticket["recording_generation"],
                final_text["recording_generation"]
            );
            let receipt_id = s(&final_text, "transcript_receipt_id").to_owned();
            assert!(!receipt_id.is_empty() && receipt_id != last);
            let wrong = TurnInputOrigin::ConfirmedTranscript {
                receipt_id: last.clone(),
            };
            assert!(app.confirmed_turn_source(&sid, Some(&wrong)).is_err());
            let origin = TurnInputOrigin::ConfirmedTranscript {
                receipt_id: receipt_id.clone(),
            };
            assert!(
                app.confirmed_turn_source("wrong-session", Some(&origin))
                    .is_err()
            );
            let resolved = app.confirmed_turn_source(&sid, Some(&origin))?;
            assert!(
                matches!(&resolved,ConfirmedInputSource::AsrConfirmed{transcript} if transcript==original)
            );
            if !last.is_empty() {
                let stores = app.stores.lock().unwrap();
                let store = &stores["simulator"];
                let accepted = "  让小鲸鱼去找月亮\n";
                let saved = store.record_confirmed_learner_input(
                    &lid,
                    &sid,
                    binding.session_generation,
                    "receipt-word-test",
                    accepted,
                    resolved,
                )?;
                let facts = store.source_events(&lid, &[s(&saved, "event_id").to_owned()])?;
                assert_eq!(facts[0]["content"]["text"], accepted);
                assert_eq!(facts[0]["content"]["asr_transcript"], original);
                store.bump(&sid, "idle")?;
            }
            last = receipt_id;
        }
        let past = TurnInputOrigin::ConfirmedTranscript { receipt_id: last };
        assert!(app.confirmed_turn_source(&sid, Some(&past)).is_err());
        assert!(matches!(
            app.confirmed_turn_source(&sid, None)?,
            ConfirmedInputSource::Unspecified
        ));
        assert!(matches!(
            app.confirmed_turn_source(&sid, Some(&TurnInputOrigin::ReviewedText {}))?,
            ConfirmedInputSource::ReviewedText
        ));
        assert!(
            serde_json::from_value::<TurnInputOrigin>(
                json!({"kind":"confirmed_transcript","receipt_id":"fake","transcript":"invented"})
            )
            .is_err()
        );
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn recording_partial_or_mismatched_context_never_consumes_capture() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let ticket = start(&app, &sid, &mut owner).await?;
        for (field, replacement) in [
            ("session_generation", Some(json!(0))),
            ("language", Some(json!("en"))),
            ("language", None),
            ("session_generation", None),
            ("session_generation", Some(Value::Null)),
            ("session_id", Some(json!("old-session"))),
        ] {
            let mut invalid = ticket.clone();
            if let Some(value) = replacement {
                invalid[field] = value;
            } else {
                invalid.as_object_mut().unwrap().remove(field);
            }
            assert!(app.stop_bound_recording(&invalid).await.is_err());
            assert!(app.discard_bound_recording(&invalid).await.is_err());
        }
        owner.pump();
        assert_eq!((owner.stops, owner.discards), (0, 0));
        assert_eq!(app.audio.status()["recording"], true);
        let response = pump(&mut owner, app.stop_bound_recording(&ticket)).await?;
        for field in [
            "session_id",
            "session_generation",
            "language",
            "recording_generation",
        ] {
            assert_eq!(response[field], ticket[field]);
        }
        assert_eq!(response["text"], ""); // Quiet fake capture, no recognizer was loaded.
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn legacy_recording_stop_uses_registered_context_without_inventing_it() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        assert!(
            app.stop_bound_recording(&json!({"session_id":sid,"recording_generation":0}))
                .await
                .is_err()
        );
        let ticket = start(&app, &sid, &mut owner).await?;
        let legacy =
            json!({"session_id":sid,"recording_generation":ticket["recording_generation"]});
        let response = pump(&mut owner, app.stop_bound_recording(&legacy)).await?;
        assert_eq!(response["session_generation"], 1);
        assert_eq!(response["language"], "zh");
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn old_recording_controls_and_final_cannot_consume_or_clear_new_binding() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let old_ticket = start(&app, &sid, &mut owner).await?;
        let old_binding = app.recording.lock().unwrap().clone().unwrap();
        app.discard_bound_recording(&old_ticket).await?;
        owner.pump();
        let new_ticket = start(&app, &sid, &mut owner).await?;
        let discards = owner.discards;
        assert!(app.stop_bound_recording(&old_ticket).await.is_err());
        assert!(app.discard_bound_recording(&old_ticket).await.is_err());
        assert!(
            app.finish_bound_recording(&old_binding, json!({"text":"late synthetic transcript"}))
                .is_err()
        );
        owner.pump();
        assert_eq!(owner.discards, discards);
        assert_eq!(owner.stops, 0);
        assert_eq!(app.audio.status()["recording"], true);
        assert_eq!(
            app.recording
                .lock()
                .unwrap()
                .as_ref()
                .unwrap()
                .recording_generation,
            new_ticket["recording_generation"].as_u64().unwrap()
        );
        pump(&mut owner, app.stop_bound_recording(&new_ticket)).await?;
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn final_rechecks_session_language_epoch_and_owner_after_unlocked_asr() -> Result<()> {
        for changed in ["generation", "language", "epoch", "owner"] {
            let (_dir, app, sid, lid, mut owner) = fixture().await?;
            let ticket = start(&app, &sid, &mut owner).await?;
            owner.hold_stop = true;
            let stopping = tokio::spawn({
                let app = app.clone();
                let ticket = ticket.clone();
                async move { app.stop_bound_recording(&ticket).await }
            });
            tokio::time::timeout(Duration::from_secs(3), async {
                while owner.stops == 0 {
                    owner.pump();
                    tokio::task::yield_now().await;
                }
            })
            .await?;
            {
                // Acquiring this while ASR is paused proves the control lock
                // is released, so settings/cancel can invalidate its result.
                let _guard =
                    tokio::time::timeout(Duration::from_secs(1), app.control.lock()).await?;
                let stores = app.stores.lock().unwrap();
                let store = &stores["simulator"];
                match changed {
                    "generation" => {
                        store.bump(&sid, "idle")?;
                    }
                    "language" => {
                        store.settings(&lid, "en", "guided")?;
                    }
                    "epoch" => {
                        store.db.execute(
                            "UPDATE learners SET epoch=epoch+1 WHERE learner_id=?",
                            [&lid],
                        )?;
                    }
                    "owner" => {
                        *app.current.lock().unwrap() = None;
                    }
                    _ => unreachable!(),
                }
            }
            owner.release_stop();
            assert!(
                stopping.await?.is_err(),
                "must reject stale final after {changed} changed"
            );
            assert_eq!(
                app.audio.status()["recording_generation"],
                ticket["recording_generation"]
            );
            pump(&mut owner, app.close()).await;
        }
        Ok(())
    }

    #[tokio::test]
    async fn invalidated_binding_does_not_block_next_recording_start() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let old_ticket = start(&app, &sid, &mut owner).await?;
        app.stores.lock().unwrap()["simulator"].bump(&sid, "idle")?;
        app.audio.discard_recording();
        owner.pump();
        let new_ticket = start(&app, &sid, &mut owner).await?;
        assert_ne!(
            old_ticket["recording_generation"],
            new_ticket["recording_generation"]
        );
        assert_eq!(new_ticket["session_generation"], 3);
        assert_eq!(owner.starts, 2);
        pump(&mut owner, app.close()).await;
        Ok(())
    }

    #[tokio::test]
    async fn exact_discard_can_clean_its_capture_after_teaching_generation_changed() -> Result<()> {
        let (_dir, app, sid, _, mut owner) = fixture().await?;
        let ticket = start(&app, &sid, &mut owner).await?;
        app.stores.lock().unwrap()["simulator"].bump(&sid, "idle")?;
        assert!(app.stop_bound_recording(&ticket).await.is_err());
        app.discard_bound_recording(&ticket).await?;
        owner.pump();
        assert_eq!(app.audio.status()["recording"], false);
        assert!(app.recording.lock().unwrap().is_none());
        pump(&mut owner, app.close()).await;
        Ok(())
    }
}
