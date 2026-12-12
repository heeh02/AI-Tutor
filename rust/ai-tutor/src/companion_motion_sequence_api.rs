//! Optional sequence adapter. Only trusted results from the ordinary model path
//! enter custody; public input contains bounded intents, never executable plans.
use super::*;
use crate::companion::{
    MAX_SEQUENCE_NODES, MIN_SEQUENCE_NODES, MOTION_SEQUENCE_VERSION, MotionSequence,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_SEQUENCES_PER_MOUNT: usize = 32;
const SEQUENCE_PLANNING_BUDGET: Duration = Duration::from_secs(90);

#[derive(Clone)]
struct SequenceOwner {
    identity: CompanionIdentity,
    renderer: RendererBinding,
}

impl SequenceOwner {
    fn matches(&self, other: &Self) -> bool {
        self.identity.matches(&other.identity) && self.renderer == other.renderer
    }
}

struct Envelope {
    owner: SequenceOwner,
    id: String,
}

impl Envelope {
    fn parse(data: &Value, extra: &[&str]) -> Result<Self> {
        let fields = data
            .as_object()
            .ok_or_else(|| anyhow!("motion_sequence_schema"))?;
        let common = [
            "sequence_version",
            "contract_version",
            "expected_identity",
            "renderer",
            "sequence_id",
        ];
        ensure!(
            fields
                .keys()
                .all(|key| common.contains(&key.as_str()) || extra.contains(&key.as_str())),
            "motion_sequence_schema"
        );
        ensure!(
            data["sequence_version"] == MOTION_SEQUENCE_VERSION,
            "motion_sequence_version"
        );
        ensure!(
            data["contract_version"] == MOTION_CONTRACT_V2,
            "motion_sequence_contract"
        );
        let id = data["sequence_id"]
            .as_str()
            .ok_or_else(|| anyhow!("motion_sequence_id"))?;
        validate_request_id(id).map_err(|_| anyhow!("motion_sequence_id"))?;
        let identity = CompanionIdentity::from_wire(&data["expected_identity"])?;
        let renderer = RendererBinding::from_wire(&data["renderer"])?;
        ensure!(
            ExecutionRig::contract_for_rig_version(&renderer.rig_version)
                == Some(MOTION_CONTRACT_V2),
            "motion_sequence_contract"
        );
        Ok(Self {
            owner: SequenceOwner { identity, renderer },
            id: id.to_owned(),
        })
    }

    fn require_current(&self, app: &Workstation) -> Result<CompanionIdentity> {
        let current = app.companion_motion_identity()?;
        ensure!(
            current.matches(&self.owner.identity),
            "motion_identity_mismatch"
        );
        Ok(current)
    }
}

struct NodeIntent {
    instruction: String,
    intent: MotionIntent,
}

fn node_intents(data: &Value) -> Result<Vec<NodeIntent>> {
    let nodes = data["nodes"]
        .as_array()
        .ok_or_else(|| anyhow!("motion_sequence_nodes"))?;
    ensure!(
        (MIN_SEQUENCE_NODES..=MAX_SEQUENCE_NODES).contains(&nodes.len()),
        "motion_sequence_node_count"
    );
    nodes
        .iter()
        .map(|node| {
            ensure!(
                node.as_object().is_some_and(|fields| fields.len() == 2
                    && fields.contains_key("instruction")
                    && fields.contains_key("intent")),
                "motion_sequence_node_schema"
            );
            let instruction = node["instruction"]
                .as_str()
                .ok_or_else(|| anyhow!("motion_sequence_instruction"))?
                .trim();
            ensure!(
                (1..=300).contains(&instruction.chars().count()),
                "motion_sequence_instruction"
            );
            Ok(NodeIntent {
                instruction: instruction.to_owned(),
                intent: MotionIntent::from_wire(&node["intent"])?,
            })
        })
        .collect()
}

enum Phase {
    Planning { pending: Option<String> },
    Ready(Box<MotionSequence>),
    Closed(Value),
}

struct Entry {
    token: String,
    digest: String,
    node_count: usize,
    admitted: bool,
    planning_deadline: Instant,
    phase: Phase,
}

/// One current mount and one compact same-identity previous mount. Retired IDs
/// never become new intents on the same mount, including after payload cleanup.
#[derive(Default)]
pub(in crate::server) struct MotionSequenceRegistry {
    owner: Option<SequenceOwner>,
    entries: BTreeMap<String, Entry>,
    previous: Option<(SequenceOwner, BTreeMap<String, Value>)>,
}

fn empty_view(
    owner: &SequenceOwner,
    id: &str,
    count: usize,
    status: &str,
    reason: Option<&str>,
) -> Value {
    json!({"sequence_version":MOTION_SEQUENCE_VERSION,"sequence_id":id,
        "identity":owner.identity.as_value(),"renderer":owner.renderer,"status":status,
        "reason":reason,"segment_count":count,"completed_prefix":0,"completed_segments":[],
        "next_segment_index":null,"next_plan":null,"virtual_only":true,"actuator_execution":false})
}

impl MotionSequenceRegistry {
    fn entry(&mut self, owner: &SequenceOwner, id: &str) -> Result<&mut Entry> {
        ensure!(
            self.owner
                .as_ref()
                .is_some_and(|stored| stored.matches(owner)),
            "motion_sequence_owner"
        );
        self.entries
            .get_mut(id)
            .ok_or_else(|| anyhow!("motion_sequence_unknown"))
    }

    fn activate(
        &mut self,
        owner: &SequenceOwner,
        kernel: &mut MotionExecutionKernel,
        now: Instant,
    ) {
        if self
            .owner
            .as_ref()
            .is_some_and(|stored| stored.matches(owner))
        {
            return;
        }
        let former = self.owner.take();
        let entries = std::mem::take(&mut self.entries);
        self.previous = former
            .filter(|stored| stored.identity.matches(&owner.identity))
            .map(|former| {
                let snapshots = entries
                    .into_iter()
                    .map(|(id, mut entry)| {
                        let mut view = match &mut entry.phase {
                            Phase::Ready(sequence) => sequence
                                .status(kernel, &former.identity, &former.renderer, now)
                                .unwrap_or_else(|_| sequence.archived_view()),
                            Phase::Closed(view) => view.clone(),
                            Phase::Planning { .. } => empty_view(
                                &former,
                                &id,
                                entry.node_count,
                                "retired",
                                Some("renderer_replaced"),
                            ),
                        };
                        if matches!(
                            view["status"].as_str(),
                            Some("authorized" | "started" | "awaiting_observation")
                        ) {
                            view["status"] = json!("revoked_unconfirmed");
                            view["reason"] = json!("renderer_replaced");
                        }
                        view["next_plan"] = Value::Null;
                        view["next_segment_index"] = Value::Null;
                        view["archived"] = json!(true);
                        (id, view)
                    })
                    .collect();
                (former, snapshots)
            });
        self.owner = Some(owner.clone());
    }

    fn view(
        &mut self,
        owner: &SequenceOwner,
        id: &str,
        kernel: &mut MotionExecutionKernel,
        now: Instant,
    ) -> Result<Value> {
        if !self
            .owner
            .as_ref()
            .is_some_and(|stored| stored.matches(owner))
        {
            return self
                .previous
                .as_ref()
                .filter(|(stored, _)| stored.matches(owner))
                .and_then(|(_, entries)| entries.get(id))
                .cloned()
                .ok_or_else(|| anyhow!("motion_sequence_owner"));
        }
        let entry = self.entry(owner, id)?;
        let (view, compact) = match &mut entry.phase {
            Phase::Planning { .. } => {
                let reason = if now >= entry.planning_deadline {
                    Some("planning_expired")
                } else if kernel
                    .registered_rig(&owner.identity, &owner.renderer)
                    .is_err()
                {
                    Some("renderer_unavailable")
                } else {
                    None
                };
                // Projection only: the pending future/drop guard retains cleanup
                // ownership until it cancels the actual provider reservation.
                (
                    empty_view(
                        owner,
                        id,
                        entry.node_count,
                        if reason.is_some() {
                            "retired"
                        } else {
                            "planning"
                        },
                        reason,
                    ),
                    false,
                )
            }
            Phase::Closed(view) => (view.clone(), false),
            Phase::Ready(sequence) => {
                let view = sequence.status(kernel, &owner.identity, &owner.renderer, now)?;
                let compact = sequence.can_archive(now);
                (view, compact)
            }
        };
        if compact {
            entry.phase = Phase::Closed(view.clone());
        }
        Ok(view)
    }

    fn reconcile_receipt(
        &mut self,
        owner: &SequenceOwner,
        execution_id: &str,
        kernel: &mut MotionExecutionKernel,
        now: Instant,
    ) {
        if !self
            .owner
            .as_ref()
            .is_some_and(|stored| stored.matches(owner))
        {
            return;
        }
        for entry in self.entries.values_mut() {
            if let Phase::Ready(sequence) = &mut entry.phase
                && sequence.observes_execution(execution_id)
                && let Ok(view) = sequence.status(kernel, &owner.identity, &owner.renderer, now)
                && sequence.can_archive(now)
            {
                entry.phase = Phase::Closed(view);
            }
        }
    }
}

/// A private admission ticket closes the gap between group cancellation and a
/// child model request that is still waiting for the workstation control lock.
pub(super) struct SequencePlanningTicket<'a> {
    registry: &'a Mutex<MotionSequenceRegistry>,
    owner: &'a SequenceOwner,
    id: &'a str,
    token: &'a str,
}

impl SequencePlanningTicket<'_> {
    pub(super) fn require_live(&self) -> Result<()> {
        let mut registry = self.registry.lock().unwrap();
        let entry = registry.entry(self.owner, self.id)?;
        ensure!(
            entry.token == self.token
                && matches!(entry.phase, Phase::Planning { .. })
                && Instant::now() < entry.planning_deadline,
            "motion_sequence_retired"
        );
        Ok(())
    }
}

struct PlanningCleanup<'a> {
    app: &'a Workstation,
    runtime: &'a Mutex<MotionExecutionKernel>,
    ticket: SequencePlanningTicket<'a>,
    armed: bool,
}

impl Drop for PlanningCleanup<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.app
                .retire_sequence_planning(self.runtime, &self.ticket, "planning_cancelled");
        }
    }
}

impl Workstation {
    fn retire_sequence_planning(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        ticket: &SequencePlanningTicket<'_>,
        reason: &'static str,
    ) {
        // Lock order matches ordinary admission and receipt: kernel, then registry.
        let mut kernel = runtime.lock().unwrap();
        let mut registry = ticket.registry.lock().unwrap();
        let Ok(entry) = registry.entry(ticket.owner, ticket.id) else {
            return;
        };
        if entry.token != ticket.token {
            return;
        }
        let Phase::Planning { pending } = &entry.phase else {
            return;
        };
        if let Some(id) = pending
            && kernel
                .registered_rig(&ticket.owner.identity, &ticket.owner.renderer)
                .is_ok()
            && kernel.is_plan_pending(&ticket.owner.identity, id, Instant::now())
        {
            kernel.retire_plan(
                &ticket.owner.identity,
                &ticket.owner.renderer,
                id,
                "planning_cancelled",
                Instant::now(),
            );
            self.provider.cancel_motion(id, &ticket.owner.identity);
        }
        entry.phase = Phase::Closed(empty_view(
            ticket.owner,
            ticket.id,
            entry.node_count,
            "retired",
            Some(reason),
        ));
    }

    pub(in crate::server) async fn plan_companion_sequence(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        data: &Value,
    ) -> Result<Value> {
        let envelope = Envelope::parse(data, &["nodes", "allow_remote_fallback"])?;
        let nodes = node_intents(data)?;
        let allow_remote = match data.get("allow_remote_fallback") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or_else(|| anyhow!("motion_sequence_fallback"))?,
        };
        let digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&json!({
                "nodes":nodes.iter().map(|node| json!({"instruction":node.instruction,"intent":node.intent})).collect::<Vec<_>>(),
                "allow_remote_fallback":allow_remote,
            }))?)
        );
        let token = uid("sequence-reservation");
        let (rig, world_revision, deadline) = {
            let _control = self.control.lock().await;
            let current = envelope.require_current(self)?;
            self.ensure_companion_motion_capture_idle()?;
            let mut kernel = runtime.lock().unwrap();
            let rig = kernel.registered_rig(&current, &envelope.owner.renderer)?;
            for node in &nodes {
                node.intent.check_rig(&rig)?;
            }
            let world = crate::companion::planning_world_with_execution(
                &current,
                &self.camera.status(),
                &mut kernel,
                Instant::now(),
            );
            let mut registry = registry.lock().unwrap();
            registry.activate(&envelope.owner, &mut kernel, Instant::now());
            if let Some(entry) = registry.entries.get(&envelope.id) {
                ensure!(!entry.digest.is_empty(), "motion_sequence_retired");
                ensure!(entry.digest == digest, "motion_sequence_id_conflict");
                ensure!(
                    entry.admitted || matches!(entry.phase, Phase::Planning { .. }),
                    "motion_sequence_retired"
                );
                let admitted = entry.admitted;
                ensure!(
                    admitted || Instant::now() < entry.planning_deadline,
                    "motion_sequence_retired"
                );
                let mut view =
                    registry.view(&envelope.owner, &envelope.id, &mut kernel, Instant::now())?;
                view["replay"] = json!(admitted);
                view["readback"] = json!(true);
                return Ok(view);
            }
            // Expired groups discard executable payloads but retain their request IDs.
            let ids = registry.entries.keys().cloned().collect::<Vec<_>>();
            for id in ids {
                let _ = registry.view(&envelope.owner, &id, &mut kernel, Instant::now());
            }
            ensure!(
                registry.entries.len() < MAX_SEQUENCES_PER_MOUNT,
                "motion_sequence_capacity"
            );
            let deadline = Instant::now() + SEQUENCE_PLANNING_BUDGET;
            registry.entries.insert(
                envelope.id.clone(),
                Entry {
                    token: token.clone(),
                    digest,
                    node_count: nodes.len(),
                    admitted: false,
                    planning_deadline: deadline,
                    phase: Phase::Planning { pending: None },
                },
            );
            (rig, s(&world, "world_revision").to_owned(), deadline)
        };
        let ticket = SequencePlanningTicket {
            registry,
            owner: &envelope.owner,
            id: &envelope.id,
            token: &token,
        };
        let mut cleanup = PlanningCleanup {
            app: self,
            runtime,
            ticket,
            armed: true,
        };
        let deadline = tokio::time::Instant::from_std(deadline);
        let planned = tokio::time::timeout_at(deadline, async {
            let mut candidates = Vec::with_capacity(nodes.len());
            for node in &nodes {
                let request_id = uid("sequence-model");
                {
                    let mut registry = registry.lock().unwrap();
                    let entry = registry.entry(&envelope.owner, &envelope.id)?;
                    ensure!(entry.token == token, "motion_sequence_retired");
                    let Phase::Planning { pending } = &mut entry.phase else { bail!("motion_sequence_retired") };
                    *pending = Some(request_id.clone());
                }
                let request = json!({"contract_version":MOTION_CONTRACT_V2,
                    "expected_identity":envelope.owner.identity.as_value(),"renderer":envelope.owner.renderer,
                    "request_id":request_id,"learner_id":envelope.owner.identity.learner_id(),
                    "instruction":node.instruction,"allow_remote_fallback":allow_remote,
                    "selection":{"schema_version":"motion_intent_v1","intent":node.intent}});
                let result = self.plan_companion_motion_inner(Some(runtime), &request, CandidateDelivery::SequenceCustody(&cleanup.ticket)).await?;
                ensure!(result["world_revision"] == world_revision, "motion_result_stale_world");
                candidates.push(result["plan"].clone());
            }
            // The original group deadline also covers this final control wait.
            let _control = self.control.lock().await;
            let current = envelope.require_current(self)?;
            let mut kernel = runtime.lock().unwrap();
            let world = crate::companion::planning_world_with_execution(&current, &self.camera.status(), &mut kernel, Instant::now());
            ensure!(world["world_revision"] == world_revision, "motion_result_stale_world");
            let mut records = registry.lock().unwrap();
            let entry = records.entry(&envelope.owner, &envelope.id)?;
            ensure!(entry.token == token && matches!(entry.phase, Phase::Planning { .. }), "motion_sequence_retired");
            let mut sequence = MotionSequence::compile(&envelope.id, candidates, &current, &envelope.owner.renderer, &rig, &world_revision, &mut kernel, Instant::now())?;
            ensure!(tokio::time::Instant::now() < deadline, "motion_sequence_planning_expired");
            let mut view = sequence.status(&mut kernel, &current, &envelope.owner.renderer, Instant::now())?;
            entry.admitted = true;
            entry.phase = Phase::Ready(Box::new(sequence));
            view["replay"] = json!(false);
            Ok::<_, anyhow::Error>(view)
        }).await;
        match planned {
            Ok(Ok(view)) => {
                cleanup.armed = false;
                Ok(view)
            }
            Ok(Err(error)) => {
                let reason = if error.to_string() == "motion_sequence_planning_expired" {
                    "planning_expired"
                } else {
                    "planning_failed"
                };
                self.retire_sequence_planning(runtime, &cleanup.ticket, reason);
                Err(error)
            }
            Err(_) => {
                self.retire_sequence_planning(runtime, &cleanup.ticket, "planning_expired");
                bail!("motion_sequence_planning_expired");
            }
        }
    }

    pub(in crate::server) async fn claim_companion_sequence(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        data: &Value,
    ) -> Result<Value> {
        self.claim_companion_sequence_inner(runtime, registry, None, data)
            .await
    }

    pub(in crate::server) async fn claim_companion_sequence_with_scene(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        scenes: &Mutex<crate::companion::SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        self.claim_companion_sequence_inner(runtime, registry, Some(scenes), data)
            .await
    }

    async fn claim_companion_sequence_inner(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        scenes: Option<&Mutex<crate::companion::SceneRuntime>>,
        data: &Value,
    ) -> Result<Value> {
        let envelope = Envelope::parse(data, &["segment_index"])?;
        let index = data["segment_index"]
            .as_u64()
            .filter(|index| *index < MAX_SEQUENCE_NODES as u64)
            .ok_or_else(|| anyhow!("motion_sequence_segment_order"))? as usize;
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        ensure!(
            current.matches(&envelope.owner.identity),
            "motion_identity_mismatch"
        );
        self.ensure_companion_motion_capture_idle()?;
        let mut kernel = runtime.lock().unwrap();
        let world = crate::companion::planning_world_with_execution(
            &current,
            &self.camera.status(),
            &mut kernel,
            Instant::now(),
        );
        if let Some(scenes) = scenes {
            let mut scenes = scenes.lock().unwrap();
            scenes.attach_recovery(&self.root.join("runtime/data/companion-scene.sqlite3"))?;
            let now = Instant::now();
            scenes.reconcile_context(&current, &activity, &mut kernel, now)?;
            scenes.check_sequence_admission(&mut kernel, now)?;
        }
        let mut registry = registry.lock().unwrap();
        let entry = registry.entry(&envelope.owner, &envelope.id)?;
        let Phase::Ready(sequence) = &mut entry.phase else {
            bail!("motion_sequence_closed")
        };
        if let Some(scenes) = scenes {
            scenes.lock().unwrap().check_c1_request(
                &current,
                &envelope.owner.renderer,
                sequence.segment_request_id(index)?,
            )?;
        }
        let grant_time = Instant::now();
        let mut result = sequence.claim(
            &mut kernel,
            &current,
            &envelope.owner.renderer,
            index,
            s(&world, "world_revision"),
            s(&world, "rig_version"),
            grant_time,
        )?;
        if let Some(scenes) = scenes {
            scenes.lock().unwrap().record_c1_grant(
                &current,
                &envelope.owner.renderer,
                &mut result["segment"],
                &mut kernel,
                grant_time,
            )?;
        }
        Ok(result)
    }

    pub(in crate::server) async fn status_companion_sequence(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        data: &Value,
    ) -> Result<Value> {
        let envelope = Envelope::parse(data, &[])?;
        let _control = self.control.lock().await;
        envelope.require_current(self)?;
        let mut kernel = runtime.lock().unwrap();
        registry
            .lock()
            .unwrap()
            .view(&envelope.owner, &envelope.id, &mut kernel, Instant::now())
    }

    pub(in crate::server) async fn cancel_companion_sequence(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        data: &Value,
    ) -> Result<Value> {
        let envelope = Envelope::parse(data, &["reason"])?;
        let reason = MotionSequence::validate_cancel_reason(
            data["reason"]
                .as_str()
                .ok_or_else(|| anyhow!("motion_sequence_cancel_scope"))?,
        )?;
        let current = envelope.require_current(self)?;
        let mut kernel = runtime.lock().unwrap();
        let mut registry = registry.lock().unwrap();
        if !registry
            .owner
            .as_ref()
            .is_some_and(|owner| owner.matches(&envelope.owner))
            || !registry.entries.contains_key(&envelope.id)
        {
            // A valid stop can arrive before plan admission while control is busy.
            // Retain its ID so that queued planning cannot resurrect this intent.
            kernel.registered_rig(&current, &envelope.owner.renderer)?;
            registry.activate(&envelope.owner, &mut kernel, Instant::now());
            ensure!(
                registry.entries.len() < MAX_SEQUENCES_PER_MOUNT,
                "motion_sequence_capacity"
            );
            let view = empty_view(&envelope.owner, &envelope.id, 0, "retired", Some(reason));
            registry.entries.insert(
                envelope.id.clone(),
                Entry {
                    token: uid("sequence-stop"),
                    digest: String::new(),
                    node_count: 0,
                    admitted: false,
                    planning_deadline: Instant::now(),
                    phase: Phase::Closed(view.clone()),
                },
            );
            return Ok(view);
        }
        let entry = registry.entry(&envelope.owner, &envelope.id)?;
        match &mut entry.phase {
            Phase::Planning { pending } => {
                if let Some(id) = pending
                    && kernel
                        .registered_rig(&current, &envelope.owner.renderer)
                        .is_ok()
                    && kernel.is_plan_pending(&current, id, Instant::now())
                {
                    kernel.retire_plan(
                        &current,
                        &envelope.owner.renderer,
                        id,
                        "planning_cancelled",
                        Instant::now(),
                    );
                    self.provider.cancel_motion(id, &current);
                }
                let view = empty_view(
                    &envelope.owner,
                    &envelope.id,
                    entry.node_count,
                    "retired",
                    Some(reason),
                );
                entry.phase = Phase::Closed(view.clone());
                Ok(view)
            }
            Phase::Ready(sequence) => sequence.cancel(
                &mut kernel,
                &current,
                &envelope.owner.renderer,
                reason,
                Instant::now(),
            ),
            Phase::Closed(view) => Ok(view.clone()),
        }
    }

    pub(in crate::server) async fn receipt_companion_motion_with_sequences(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        data: &Value,
    ) -> Result<Value> {
        self.receipt_companion_motion_inner(runtime, registry, None, data)
            .await
    }

    pub(in crate::server) async fn receipt_companion_motion_with_scenes_and_sequences(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        scenes: &Mutex<crate::companion::SceneRuntime>,
        data: &Value,
    ) -> Result<Value> {
        self.receipt_companion_motion_inner(runtime, registry, Some(scenes), data)
            .await
    }

    async fn receipt_companion_motion_inner(
        &self,
        runtime: &Mutex<MotionExecutionKernel>,
        registry: &Mutex<MotionSequenceRegistry>,
        scenes: Option<&Mutex<crate::companion::SceneRuntime>>,
        data: &Value,
    ) -> Result<Value> {
        let _control = self.control.lock().await;
        let (current, activity) = self.companion_motion_scope()?;
        let mut kernel = runtime.lock().unwrap();
        let mut scenes = scenes.map(|runtime| runtime.lock().unwrap());
        let now = Instant::now();
        let response = if let Some(scenes) = &mut scenes {
            scenes.accept_c1_receipt(&current, &activity, &mut kernel, data, now)?
        } else {
            kernel.receipt(&current, data, now)?
        };
        let owner = SequenceOwner {
            identity: current.clone(),
            renderer: RendererBinding::from_wire(&response["renderer"])?,
        };
        registry.lock().unwrap().reconcile_receipt(
            &owner,
            s(data, "execution_id"),
            &mut kernel,
            now,
        );
        Ok(response)
    }
}
