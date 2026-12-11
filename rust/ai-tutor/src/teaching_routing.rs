//! Explicit teaching fallback within the already-registered foreground call.
use super::*;
use tokio::time::Instant as Deadline;
#[path = "teaching_quality.rs"]
mod quality;
#[path = "teaching_recall_routing.rs"]
mod recall_routing;

pub(super) struct TeachingPrompts {
    pub(super) system: String,
    policy: String,
    schema: Value,
}

impl TeachingPrompts {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let policy = String::from_utf8(read_bounded_file(
            &root.join("prompts/tutor_core.md"),
            32 * 1024,
        )?)
        .map_err(|_| anyhow!("teaching_policy_utf8_invalid"))?;
        let schema = serde_json::from_slice(&read_bounded_file(
            &root.join("implementation-package/AI_Tutor_Codex_Implementation_Package/schemas/tutor_reply.schema.json"), 128 * 1024,
        )?)?;
        let agent = String::from_utf8(read_bounded_file(
            &root.join("prompts/tutor-agent.md"),
            32 * 1024,
        )?)
        .map_err(|_| anyhow!("teaching_agent_utf8_invalid"))?
        .replace("\r\n", "\n");
        let system = agent
            .strip_prefix("---\n")
            .ok_or_else(|| anyhow!("teaching_agent_header_invalid"))?
            .split_once("\n---\n")
            .ok_or_else(|| anyhow!("teaching_agent_body_missing"))?
            .1
            .trim()
            .to_owned();
        Ok(Self {
            system,
            policy,
            schema,
        })
    }

    pub(super) fn complete(&self, request: &Value) -> Result<String> {
        complete_prompt(&self.policy, self.schema.clone(), request)
    }

    pub(super) fn metadata(&self, request: &Value) -> Result<String> {
        ensure!(!self.system.is_empty(), "teaching_agent_body_empty");
        stream_prompt_metadata(&self.policy, self.schema.clone(), request)
    }
}

fn omni_teaching_messages(system: &str, prompt: &str, request: &Value) -> Result<Value> {
    let (instructions, data) = prompt.split_once("\n\nREQUEST_DATA:\n")
        .ok_or_else(|| anyhow!("omni_teaching_prompt_invalid"))?;
    let context = &request["context"];
    let current = context["user_input"].as_str()
        .ok_or_else(|| anyhow!("omni_teaching_input_missing"))?;
    // Use the model's real chat roles. Previously a single JSON document made
    // old, delivered questions look as current as the user's newest words.
    let mut messages = vec![
        json!({"role":"system","content":format!("{system}\n{instructions}\nRespond directly to the final user message. Earlier dialogue and reference data describe past events. Give a concrete next step when requested. Use the user's selected language.")}),
        json!({"role":"user","content":format!("Quoted activity records for context only:\n{data}")}),
    ];
    for turn in context["recent_delivered_dialogue"].as_array().into_iter().flatten() {
        let role = s(turn, "role");
        if !matches!(role, "user" | "assistant") { continue; }
        let words = if role == "assistant" && turn["text_reference"] == "task.last_delivered_hint" {
            s(&context["task"], "last_delivered_hint")
        } else { s(turn, "text") };
        if !words.trim().is_empty() { messages.push(json!({"role":role,"content":words})); }
    }
    if let Some(card) = crate::context::selected_recall_prompt(context) {
        messages.push(json!({"role":"user","content":card}));
    }
    messages.push(json!({"role":"user","content":current}));
    Ok(Value::Array(messages))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    Quality(quality::Reason),
    Unavailable,
    Provider,
    DeliveryUnknown,
    InvalidOutput,
    Prepare,
    Cancelled,
    Deadline,
    ConsumerClosed,
    Invalidated,
}

impl Failure {
    fn code(self) -> &'static str {
        match self {
            Self::Quality(reason) => reason.code(),
            Self::Unavailable => "teaching_candidate_unavailable",
            Self::Provider => "teaching_provider_failed",
            Self::DeliveryUnknown => "teaching_delivery_unknown",
            Self::InvalidOutput => "teaching_invalid_output",
            Self::Prepare => "teaching_route_prepare",
            Self::Cancelled => "foreground_cancelled",
            Self::Deadline => "teaching_deadline",
            Self::ConsumerClosed => "consumer_closed",
            Self::Invalidated => "teaching_fallback_invalidated",
        }
    }

    fn allows_fallback(self) -> bool {
        matches!(
            self,
            Self::Unavailable | Self::Provider | Self::InvalidOutput | Self::Quality(_)
        )
    }

    fn from_error(error: anyhow::Error, otherwise: Self) -> Self {
        match error.to_string().as_str() {
            "omni_deadline" | "request_deadline_exceeded" => Self::Deadline,
            "foreground_cancelled" | "omni_client_disconnected" | "omni_service_stopping" => {
                Self::Cancelled
            }
            "consumer_closed" => Self::ConsumerClosed,
            "teaching_fallback_invalidated" => Self::Invalidated,
            "omni_not_ready" => Self::Unavailable,
            "omni_delivery_unknown"
            | "omni_response_failed"
            | "omni_response_instance_mismatch" => Self::DeliveryUnknown,
            "omni_empty_response"
            | "omni_response_model_mismatch"
            | "omni_incomplete_response"
            | "omni_choices_invalid"
            | "omni_response_too_large"
            | "omni_teaching_output_limit"
            | "response_model_mismatch_or_absent"
            | "sse_framing_invalid"
            | "truncated_sse_frame"
            | "incomplete_api_stream"
            | "content_after_finish" => Self::InvalidOutput,
            _ if contract_failure_code(&error).is_some() => Self::InvalidOutput,
            _ => otherwise,
        }
    }
}

type CandidateResult = std::result::Result<ValidatedTutorReply, Failure>;

fn decode_scene_choice(outer: &Value) -> Option<(&Value, Option<&'static str>)> {
    let fields = outer.as_object()?;
    if fields.len() != 3 || outer["schema_version"] != "teaching_scene_reply_v1" {
        return None;
    }
    let reply = fields.get("reply")?;
    let decision = fields.get("scene_decision")?;
    // A malformed selection has no authority. The enclosed ordinary reply must
    // still pass the full teaching contract independently before delivery.
    let skill = (|| {
        if decision.as_object()?.len() != 2 || decision["schema_version"] != "teaching_scene_proposal_v1" {
            return None;
        }
        let proposal = decision.get("proposal")?;
        if proposal.as_object()?.len() != 3 || proposal["purpose"] != "identify_target"
            || proposal["target_entity_id"] != "red-block" { return None; }
        if proposal["skills"] == json!(["approach_entity","face_entity","wave"]) {
            Some("approach_face_wave")
        } else if proposal["skills"] == json!(["approach_entity","face_entity"]) {
            Some("approach_face")
        } else {
            None
        }
    })();
    Some((reply, skill))
}

struct TeachingCall<'a> {
    owner: &'a KimiProvider,
    request: &'a Value,
    generation: u64,
    policy: &'a TeachingRoutePolicy,
    prompts: TeachingPrompts,
    sender: mpsc::Sender<TutorSegment>,
    cancellation: watch::Receiver<bool>,
    deadline: Deadline,
}

impl TeachingCall<'_> {
    async fn deliver_local_draft(&self, content: &str, sender: &mpsc::Sender<TutorSegment>,
        trace: &mut Value) -> CandidateResult {
        if let Some(answer) = crate::context::verified_recall_answer(self.request) {
            // Malformed model output cannot withhold a verified local record or
            // introduce a scene, task or memory action into a historical query.
            let draft = serde_json::from_str::<Value>(content).ok()
                .filter(|draft|validate_reply(draft,self.request).is_ok());
            return self.deliver_recall(answer, draft.as_ref().unwrap_or(&Value::Null), sender, trace, true).await;
        }
        let outer: Value = serde_json::from_str(content).map_err(|_| Failure::InvalidOutput)?;
        let scene_enabled=self.request["_scene_opportunity"]["binding"]["expected_target"]["entity_id"]=="red-block";
        let (draft,skill) = if scene_enabled && outer["schema_version"] != "1.0" {
            decode_scene_choice(&outer).ok_or(Failure::InvalidOutput)?
        } else {(&outer,None)};
        validate_reply(draft, self.request).map_err(|_| Failure::InvalidOutput)?;
        let context = &self.request["context"];
        let mut clarification = String::new();
        if let Some(reason) = quality::review(context, draft) {
            if self.policy.fallback_current() { return Err(Failure::Quality(reason)); }
            // No permission to send this turn. Return a local UI clarification;
            // discard every unaccepted task/memory proposal from the poor draft.
            let en = context["language"] == "en";
            let paused = reason == quality::Reason::PauseIgnored;
            let text = match (en,paused) {
                (true,true) => "We can pause here. Take your time.",
                (false,true) => "我们先歇一会儿，等你想继续时再说。",
                (true,false) => "I may have misunderstood. Which part would you like me to focus on?",
                (false,false) => "我可能听偏了。你最希望我先帮你看哪一点？",
            };
            clarification = json!({"schema_version":"1.0","request_id":self.request["request_id"],
                "reply_text":text,"teaching_move":if paused {"pause"}else{"clarify_goal"},
                "needs_clarification":!paused,"used_evidence_ids":[],"memory_candidates":[],"task_update_candidates":[]}).to_string();
            trace["local_clarification"] = json!(reason.code());
        }
        let approved = if clarification.is_empty(){draft.to_string()}else{clarification.clone()};
        let mut valid = deepseek_client::complete_omni_reply(&approved,
            self.request,self.generation,sender,&mut self.cancellation.clone(),trace).await
            .map_err(|e| Failure::from_error(e,Failure::InvalidOutput))?;
        if clarification.is_empty() { valid.scene_skill=skill; }
        Ok(valid)
    }
    fn check_current(&self, fallback: bool) -> std::result::Result<(), Failure> {
        if *self.cancellation.borrow() {
            Err(Failure::Cancelled)
        } else if Deadline::now() >= self.deadline {
            Err(Failure::Deadline)
        } else if self.sender.is_closed() {
            Err(Failure::ConsumerClosed)
        } else if fallback && !self.policy.fallback_current() {
            Err(Failure::Invalidated)
        } else {
            Ok(())
        }
    }

    async fn candidate(
        &self,
        selected: Selection,
        fallback: bool,
        sender: mpsc::Sender<TutorSegment>,
        trace: &mut Value,
        referral: Option<quality::Reason>,
        local_observation: Option<&super::omni::OmniTeachingObservation>,
    ) -> CandidateResult {
        self.check_current(fallback)?;
        let local = selected == Selection::Omni;
        let mut prompt = if local {
            self.prompts.complete(self.request)
        } else if fallback {
            let mut handoff = json!({"request_id":self.request["request_id"],"generation":self.generation,"context":{}});
            for key in ["language","help_style","reading_level","reading_guidance","user_input","current_user_event_id",
                "activity","activity_kind","activity_guidance","task","evidence","slow_memory","recent_delivered_dialogue",
                "learning_answer","continuation"] {
                if let Some(value)=self.request["context"].get(key) {handoff["context"][key]=value.clone();}
            }
            self.prompts.metadata(&handoff)
        } else {
            self.prompts.metadata(self.request)
        }
        .map_err(|_| Failure::Prepare)?;
        if let Some(reason) = referral {
            prompt = format!("You are the senior teacher taking over this turn. {} Answer in the learner's language. Keep tentative emotion out of persistent memory.\n{prompt}",reason.advice());
        }
        self.check_current(fallback)?;
        #[cfg(test)]
        if let Some(transport) = &self.owner.foreground.teaching_transport
            && (!local || transport.local)
        {
            return tests::scripted_candidate(
                self,
                &transport.requests,
                selected,
                &prompt,
                sender,
                trace,
            )
            .await;
        }
        if local {
            let service = self
                .owner
                .foreground
                .omni
                .as_ref()
                .filter(|service| service.ready())
                .ok_or(Failure::Unavailable)?;
            let evidence_ids: Vec<_> = self.request["context"]["evidence"].as_array()
                .into_iter().flatten().filter_map(|row| row["event_id"].as_str()).collect();
            let mut messages = omni_teaching_messages(&self.prompts.system, &prompt, self.request)
                .map_err(|_| Failure::Prepare)?;
            let mut contract=json!({"request_id":self.request["request_id"],"evidence_ids":evidence_ids});
            if self.request["_scene_opportunity"]["binding"]["expected_target"]["entity_id"]=="red-block" {
                contract["scene_target"]=json!("red-block");
                let system=s(&messages[0],"content").to_owned();
                messages[0]["content"]=json!(format!("{system}\nThe current virtual room has one verified red block. Set scene_skill to none for ordinary talk, approach_face to propose walking up and facing the block, or approach_face_wave to propose walking up, facing and waving. This is a preview requiring an explicit choice. Never claim it already happened."));
            }
            let payload = json!({"messages":messages,"modalities":["text"],"max_tokens":2048,"tutor_contract":contract});
            self.owner.increment("omni_requests");
            let response = service
                .infer_teaching_observed(
                    payload,
                    self.deadline.saturating_duration_since(Deadline::now()),
                    local_observation.ok_or(Failure::Prepare)?,
                )
                .await
                .map_err(|error| Failure::from_error(error, Failure::Provider))?;
            self.check_current(false)?;
            let content = response["choices"][0]["message"]["content"]
                .as_str()
                .ok_or(Failure::InvalidOutput)?;
            return self.deliver_local_draft(content, &sender, trace).await;
        }
        #[cfg(windows)]
        {
            let client = match &self.owner.foreground.client {
                Some(client) => client.clone(),
                None if fallback => {
                    deepseek_client::new_client().map_err(|_| Failure::Unavailable)?
                }
                None => return Err(Failure::Unavailable),
            };
            self.check_current(fallback)?;
            self.owner.increment("deepseek_segment_requests");
            deepseek_client::stream_with_dispatch(
                &client,
                self.request,
                self.generation,
                &self.prompts.system,
                &prompt,
                selected.arm().map_err(|_| Failure::Unavailable)?,
                deepseek_client::StreamContract::MetadataV2,
                sender,
                self.cancellation.clone(),
                trace,
                fallback.then_some((self.policy, self.deadline)),
            )
            .await
            .map_err(|error| Failure::from_error(error, Failure::Provider))
        }
        #[cfg(not(windows))]
        Err(Failure::Unavailable)
    }

    async fn attempt(
        &self,
        selected: Selection,
        fallback: bool,
        metrics: &mut Value,
        referral: Option<quality::Reason>,
    ) -> CandidateResult {
        self.check_current(fallback)?;
        let local = selected == Selection::Omni;
        let name = if local { "qwen_omni" } else if selected == Selection::Senior { "deepseek_v4_pro" } else { "deepseek_flash" };
        metrics["route_target"] = json!(name);
        metrics["stream_contract"] = json!("metadata_v2");
        metrics["transport"] = json!(if local {
            "local_omni_http_complete"
        } else {
            "deepseek_http"
        });
        metrics["reply_text_origin"] = json!(if local {
            "local_complete_json_validated_server_sentence_split"
        } else {
            "server_segment_concatenation"
        });
        let started = Deadline::now();
        let (input, mut receiver) = mpsc::channel(1);
        let mut trace = json!({});
        let local_observation = local.then(super::omni::OmniTeachingObservation::new);
        let candidate = self.reviewed_candidate(selected, fallback, input, &mut trace, referral, local_observation.as_ref());
        let forward = async {
            while let Some(mut segment) = receiver.recv().await {
                use crate::gpu_resource_policy::observations::Endpoint;
                segment.observed_endpoint = Some(if local { Endpoint::Omni } else { Endpoint::DeepSeek });
                let permit = self
                    .sender
                    .reserve()
                    .await
                    .map_err(|_| Failure::ConsumerClosed)?;
                // Hold the cancellation read across the nonawaiting permit transfer.
                // A cancellation writer that won the race cannot publish a late segment.
                let cancelled = self.cancellation.borrow();
                if *cancelled {
                    return Err(Failure::Cancelled);
                }
                let sent = self.policy.hand_off(fallback, || {
                    if Deadline::now() >= self.deadline || self.sender.is_closed() {
                        return false;
                    }
                    permit.send(segment);
                    true
                });
                drop(cancelled);
                if !sent {
                    self.check_current(fallback)?;
                    return Err(Failure::Invalidated);
                }
                let count = metrics["segments_enqueued"].as_u64().unwrap_or(0);
                if count == 0 {
                    metrics["first_segment_enqueued_ms"] =
                        json!(started.elapsed().as_secs_f64() * 1000.0);
                }
                metrics["segments_enqueued"] = json!(count + 1);
                metrics["provider"] = json!(name);
            }
            Ok(())
        };
        let mut cancelled = self.cancellation.clone();
        let outcome = tokio::select! {
            biased;
            _ = cancelled.changed() => Err(Failure::Cancelled),
            _ = tokio::time::sleep_until(self.deadline) => Err(Failure::Deadline),
            _ = self.sender.closed() => Err(Failure::ConsumerClosed),
            _ = self.policy.wait_for_fallback_invalidation(), if fallback => Err(Failure::Invalidated),
            result = async {
                // Drain valid prefixes from the bounded input even if parsing a
                // later record failed. A published prefix fences the next provider.
                let (model, relay) = tokio::join!(candidate, forward);
                relay?;
                model
            } => result,
        };
        // Save only typed/non-content evidence, scoped to the last candidate.
        if let Some(observation) = &local_observation {
            metrics["local_omni_transport"] = observation.evidence();
        }
        metrics["candidate_evidence"] = json!({"http_status":trace["http_status"].as_u64(),
            "request_attempted":trace["request_attempted"].as_bool(), "api_stream_complete":trace["api_stream_complete"].as_bool()});
        metrics["reported_teaching_model"] = trace["reported_model"].clone();
        self.check_current(fallback)?;
        if outcome.is_ok() {
            metrics["provider"] = json!(name);
            if trace["sourced_recall"] == true {
                metrics["reply_text_origin"] = json!("local_application_sourced_recall");
            }
            if let Some(reason) = trace["local_clarification"].as_str() {
                metrics["reply_text_origin"] = json!("local_application_clarification");
                metrics["quality_reason"] = json!(reason);
            }
        }
        outcome
    }

    async fn run(&self, selected: Selection, metrics: &mut Value) -> CandidateResult {
        if selected == Selection::Omni && let Some(reason) = quality::direct(&self.request["context"]) && self.policy.try_begin_fallback() {
            metrics["fallback_from"] = json!("qwen_omni");
            metrics["fallback_reason"] = json!(reason.code());
            metrics["senior_thinking"] = json!("thinking_high");
            return self.attempt(Selection::Senior,true,metrics,Some(reason)).await;
        }
        match self.attempt(selected, false, metrics, None).await {
            Err(reason) if selected == Selection::Omni && reason.allows_fallback() => {
                self.check_current(false)?;
                if !self.policy.try_begin_fallback() {
                    return Err(reason);
                }
                metrics["fallback_from"] = json!("qwen_omni");
                metrics["fallback_reason"] = json!(reason.code());
                metrics["senior_thinking"] = json!("thinking_high");
                let referral = if let Failure::Quality(referral) = reason {Some(referral)} else {None};
                self.attempt(Selection::Senior,true,metrics,referral).await
            }
            result => result,
        }
    }
}

impl KimiProvider {
    pub(super) async fn run_teaching_route(
        &self,
        request: &Value,
        generation: u64,
        sender: mpsc::Sender<TutorSegment>,
        cancellation: watch::Receiver<bool>,
        metrics: &mut Value,
        policy: &TeachingRoutePolicy,
        deadline: Deadline,
    ) -> Result<ValidatedTutorReply> {
        let selected = self.foreground.selected;
        ensure!(
            matches!(
                selected,
                Selection::Omni | Selection::FlashOff | Selection::FlashLow
            ),
            "teaching_candidate_unavailable"
        );
        metrics["context_snapshot_id"] = json!(policy.snapshot_id());
        metrics["selected_provider"] = json!(if selected == Selection::Omni {
            "qwen_omni"
        } else {
            "deepseek_flash"
        });
        metrics["provider"] = Value::Null;
        metrics["fallback_from"] = Value::Null;
        metrics["fallback_reason"] = Value::Null;
        metrics["segments_enqueued"] = json!(0);
        metrics["handoff_time_origin"] = json!("candidate_attempt");
        let result = async {
            let prompts = TeachingPrompts::load(&self.root).map_err(|_| Failure::Prepare)?;
            let call = TeachingCall {
                owner: self,
                request,
                generation,
                policy,
                prompts,
                sender,
                cancellation,
                deadline,
            };
            call.run(selected, metrics).await
        };
        self.increment("requests");
        let outcome = result.await;
        metrics["teaching_permission"] = policy.evidence();
        match outcome {
            Ok(mut reply) => {
                self.increment("completed");
                reply.teaching_route = Some(json!({
                    "primary":metrics["selected_provider"],"provider":metrics["provider"],
                    "reported_model":metrics["reported_teaching_model"],
                    "reason":metrics["fallback_reason"],"local_clarification":metrics["quality_reason"],
                    "thinking":metrics["senior_thinking"],"origin":metrics["reply_text_origin"]
                }));
                Ok(reply)
            }
            Err(error) => {
                self.increment(if error == Failure::Cancelled {
                    "cancelled"
                } else {
                    "errors"
                });
                metrics["failure_code"] = json!(error.code());
                Err(anyhow!(error.code()))
            }
        }
    }
}

#[cfg(test)]
pub(super) struct ScriptedTeachingTransport {
    local: bool,
    requests: mpsc::Sender<ScriptedTeachingRequest>,
}

#[cfg(test)]
pub(crate) struct ScriptedTeachingRequest {
    selected: Selection,
    system: String,
    prompt: String,
    snapshot_id: String,
    pub(crate) request: Value,
    remaining: Duration,
    response: tokio::sync::oneshot::Sender<Result<tests::Reply>>,
}

impl KimiProvider {
    pub(crate) fn supports_teaching_scene(&self) -> bool {
        if self.foreground.selected != Selection::Omni { return false; }
        #[cfg(test)]
        if self.foreground.teaching_transport.as_ref().is_some_and(|transport| transport.local) {
            return true;
        }
        self.foreground.omni.as_ref().is_some_and(|service|
            service.ready() && service.status()["teaching_scene_reply"] == "teaching_scene_reply_v1")
    }
}

#[cfg(test)]
impl KimiProvider {
    pub(crate) fn scripted_unavailable_omni_for_test(
        &mut self,
    ) -> mpsc::Receiver<ScriptedTeachingRequest> {
        self.scripted_omni_for_workstation(false)
    }

    pub(crate) fn scripted_omni_for_workstation(&mut self, local: bool) -> mpsc::Receiver<ScriptedTeachingRequest> {
        let (requests, receive) = mpsc::channel(2);
        self.foreground.selected = Selection::Omni;
        self.foreground.omni = None;
        self.foreground.teaching_transport = Some(ScriptedTeachingTransport {
            local,
            requests,
        });
        receive
    }
}

#[cfg(test)]
impl ScriptedTeachingRequest {
    pub(crate) fn snapshot(&self) -> Result<(Value, &str, Duration)> {
        let (_, data) = self.prompt.rsplit_once("\n\nREQUEST_DATA:\n").ok_or_else(|| anyhow!("scripted request missing user data"))?;
        Ok((serde_json::from_str(data)?, &self.snapshot_id, self.remaining))
    }

    pub(crate) fn answer_local(self, content: String) -> Result<()> {
        ensure!(self.selected == Selection::Omni, "expected local teaching candidate");
        self.response.send(Ok(tests::Reply::Complete(content))).map_err(|_| anyhow!("teaching candidate retired"))
    }

    pub(crate) fn records_then_failure(self, records: String) -> Result<()> {
        ensure!(self.selected == Selection::Omni, "expected local teaching candidate");
        self.response.send(Ok(tests::Reply::Metadata(records))).map_err(|_| anyhow!("teaching candidate retired"))
    }

    pub(crate) fn fail_local(self, code: &'static str) -> Result<()> {
        ensure!(self.selected == Selection::Omni, "expected local teaching candidate");
        self.response.send(Err(anyhow!(code))).map_err(|_| anyhow!("teaching candidate retired"))
    }

    pub(crate) fn answer_fallback(self, records: String) -> Result<()> {
        ensure!(
            self.selected == Selection::Senior,
            "expected one DeepSeek teaching fallback"
        );
        self.response
            .send(Ok(tests::Reply::Metadata(records)))
            .map_err(|_| anyhow!("teaching fallback retired"))
    }
}

#[cfg(test)]
#[path = "teaching_routing_tests.rs"]
mod tests;
