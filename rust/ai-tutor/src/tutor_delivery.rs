//! Optional bounded text delivery. Display receipts may wake opt-in audio.
use super::*;
use crate::kimi::{
    TeachingRoutePolicy,
    acp_stream::SEGMENT_CHANNEL_CAPACITY,
    tutor_segments::{TutorSegment, contract_failure_code},
};
use serde::Deserialize;
use std::{fs::File, io::Read, path::Path};
use tokio::sync::mpsc;

#[path = "teaching_permission.rs"]
mod teaching_permission;
use teaching_permission::OperatorPermission;

const TEACHING_FALLBACK_SETTING: &str = "AI_TUTOR_ALLOW_TEACHING_REMOTE_FALLBACK";

pub(super) struct TeachingRoutes {
    permission: Arc<OperatorPermission>,
    last_request: Mutex<Value>,
    active: Mutex<HashMap<String, (String, u64, TeachingRoutePolicy)>>,
}

struct TeachingGuard<'a> {
    routes: &'a TeachingRoutes,
    request_id: String,
    policy: TeachingRoutePolicy,
}

impl Drop for TeachingGuard<'_> {
    fn drop(&mut self) {
        let mut active = self.routes.active.lock().unwrap();
        let evidence = self.policy.retire();
        active.remove(&self.request_id);
        *self.routes.last_request.lock().unwrap() = evidence;
    }
}

impl TeachingRoutes {
    pub(super) fn from_environment() -> Self {
        let setting = std::env::var_os(TEACHING_FALLBACK_SETTING);
        Self::from_setting(setting.as_deref().map(|v| v.to_str().unwrap_or("")))
    }

    pub(super) fn from_root(root: &Path) -> Self {
        let routes = Self::from_environment();
        routes.permission.bind_root(root);
        routes
    }

    fn from_setting(setting: Option<&str>) -> Self {
        let permission = match setting {
            Some("true") => "enabled",
            Some("false") => "disabled",
            None => "default_disabled",
            _ => "invalid_disabled",
        };
        Self {
            permission: Arc::new(OperatorPermission::new(permission)),
            last_request: Mutex::new(Value::Null),
            active: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn status(&self) -> Value {
        self.status_for_session(None)
    }

    fn status_for_session(&self, session: Option<&Value>) -> Value {
        let mut status = self.permission.status(session);
        status["active_requests"] = json!(self.active.lock().unwrap().values()
            .map(|(_, _, policy)| policy.current_evidence()).collect::<Vec<_>>());
        status["last_request"] = self.last_request.lock().unwrap().clone();
        status
    }

    fn begin(&self, namespace: &str, request: &Value, generation: u64) -> Result<TeachingGuard<'_>> {
        let rid = s(request, "request_id");
        let sid = s(request, "session_id");
        ensure!(
            !rid.is_empty() && !sid.is_empty(),
            "teaching_route_identity_missing"
        );
        let policy = self.permission.capture(namespace, request, generation)?;
        let mut active = self.active.lock().unwrap();
        ensure!(
            !active.contains_key(rid),
            "teaching_route_request_already_active"
        );
        active.insert(rid.into(), (sid.into(), generation, policy.clone()));
        Ok(TeachingGuard {
            routes: self,
            request_id: rid.into(),
            policy,
        })
    }

    pub(super) fn delivery(
        &self,
        sid: &str,
        rid: &str,
        generation: i64,
    ) -> Option<TeachingRoutePolicy> {
        let generation = u64::try_from(generation).ok()?;
        let active = self.active.lock().unwrap();
        let (owner, epoch, policy) = active.get(rid)?;
        (owner == sid && *epoch == generation).then(|| policy.clone())
    }

    pub(super) fn revoke_session(&self, sid: &str) {
        for (owner, _, policy) in self.active.lock().unwrap().values() {
            if owner == sid {
                policy.revoke_remote_fallback();
            }
        }
    }

    pub(super) fn revoke_request(&self, rid: &str) {
        if let Some((_, _, policy)) = self.active.lock().unwrap().get(rid) {
            policy.revoke_remote_fallback();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeliveryMode {
    WholeReply,
    Segments,
    SegmentsSpeech,
}
impl DeliveryMode {
    pub(super) fn load(root: &Path) -> Result<Self> {
        let path = root.join("runtime/tutor-delivery.json");
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::WholeReply);
            }
            Err(error) => return Err(error.into()),
        };
        let mut bytes = vec![];
        file.take(2049).read_to_end(&mut bytes)?;
        ensure!(bytes.len() <= 2048, "教学投递配置超限");
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Config {
            protocol_version: u8,
            mode: String,
            #[serde(default)]
            segment_speech: Option<String>,
        }
        let config: Config =
            serde_json::from_slice(&bytes).map_err(|_| anyhow!("教学投递配置格式无效"))?;
        ensure!(config.protocol_version == 1, "教学投递配置版本不受支持");
        let speech = match config.segment_speech.as_deref().unwrap_or("disabled") {
            "disabled" => false,
            "after_display" => true,
            _ => bail!("分句播报配置无效"),
        };
        match config.mode.as_str() {
            "whole_reply" if !speech => Ok(Self::WholeReply),
            "segments" => Ok(if speech {
                Self::SegmentsSpeech
            } else {
                Self::Segments
            }),
            _ => bail!("教学投递模式不受支持"),
        }
    }
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::WholeReply => "whole_reply",
            Self::Segments | Self::SegmentsSpeech => "segments",
        }
    }
    pub(super) fn segments(self) -> bool {
        self != Self::WholeReply
    }
    pub(super) fn segment_speech(self) -> bool {
        self == Self::SegmentsSpeech
    }
    pub(super) fn status(self) -> Value {
        json!({"protocol_version":1,"mode":self.name(),"automatic_speech":self==Self::WholeReply,
            "segment_speech":if self.segment_speech(){"after_display"}else{"disabled"}})
    }
}

/// The waiter may disappear when its consumer closes. The spawned owner keeps
/// the provider registration, gate and process cleanup alive until they actually finish.
struct TeachingOperation<T> {
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    owner: JoinHandle<Result<T>>,
    policy: Option<TeachingRoutePolicy>,
}
impl<T> Drop for TeachingOperation<T> {
    fn drop(&mut self) {
        if let Some(policy) = &self.policy { policy.revoke_remote_fallback(); }
        self.stop.take();
    }
}
impl<T: Send + 'static> TeachingOperation<T> {
    fn start(provider: Arc<KimiProvider>, rid: String, policy: Option<TeachingRoutePolicy>, operation: impl Future<Output = Result<T>> + Send + 'static) -> Self {
        let (stop, mut receiver) = tokio::sync::oneshot::channel();
        let owner = tokio::spawn(async move {
            if !matches!(receiver.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)) {
                bail!("foreground_cancelled");
            }
            tokio::pin!(operation);
            // The foreground provider registers synchronously before its first await.
            // Only signal its request ID after that first poll.
            if let std::task::Poll::Ready(result) = futures_util::poll!(operation.as_mut()) { return result; }
            tokio::select! { biased;
                _ = receiver => { provider.cancel(&rid).await?; operation.await }
                result = &mut operation => result,
            }
        });
        Self { stop: Some(stop), owner, policy }
    }
    fn cancel(&mut self) {
        if let Some(policy) = &self.policy { policy.revoke_remote_fallback(); }
        self.stop.take();
    }
    async fn result(&mut self) -> Result<T> {
        let result = (&mut self.owner).await.map_err(|_| anyhow!("teaching_owner_failed"))?;
        self.policy.take();
        result
    }
}

impl Workstation {
    /// PM's existing state projection can bind the startup file and use its own current Store session.
    pub(super) fn teaching_permission_status(&self, session: &Value) -> Value {
        self.teaching_routes.permission.bind_root(&self.root);
        self.teaching_routes.status_for_session(Some(session))
    }

    async fn teaching_guard(
        &self,
        request: &Value,
        cancellation: &watch::Receiver<bool>,
    ) -> Result<Option<TeachingGuard<'_>>> {
        if !self.provider.uses_local_teaching_primary() {
            return Ok(None);
        }
        // An owner may revoke while waiting for playback to stop, before its
        // cancellation signal is sent. Admit a new policy under that same lock.
        let _control = self.control.lock().await;
        ensure!(!*cancellation.borrow(), "请求已取消");
        let generation = request["generation"]
            .as_u64()
            .ok_or_else(|| anyhow!("教学请求缺少代次"))?;
        let current = self.current.lock().unwrap().clone()
            .filter(|(_, sid)| sid == s(request, "session_id"))
            .ok_or_else(|| anyhow!("teaching_route_identity_mismatch"))?;
        self.teaching_routes.permission.bind_root(&self.root);
        Ok(Some(self.teaching_routes.begin(&current.0, request, generation)?))
    }

    pub(super) async fn generate_whole_cancellable(
        &self,
        request: &Value,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<Value> {
        ensure!(!*cancellation.borrow(), "请求已取消");
        let route = self.teaching_guard(request, cancellation).await?;
        ensure!(!*cancellation.borrow(), "请求已取消");
        let policy = route.as_ref().map(|r| r.policy.clone());
        let current = request.clone();
        let provider = self.provider.clone();
        let mut operation = TeachingOperation::start(provider.clone(), s(request, "request_id").to_owned(), policy.clone(), async move {
            provider.generate_whole_for_workstation(&current, policy).await
        });
        let reply = tokio::select! { biased;
            _=cancellation.changed()=>{ operation.cancel(); operation.result().await }
            result=operation.result()=>result,
        }?;
        ensure!(!*cancellation.borrow(), "请求已取消");
        Ok(reply)
    }
    async fn persist_segment(
        &self,
        ns: &str,
        sid: &str,
        rid: &str,
        segment: &TutorSegment,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        ensure!(!*cancellation.borrow(), "请求已取消");
        let _guard = tokio::select! { biased;
            _=cancellation.changed()=>bail!("请求已取消"),
            guard=self.control.lock()=>guard,
        };
        ensure!(
            !*cancellation.borrow()
                && self.current.lock().unwrap().as_ref() == Some(&(ns.to_owned(), sid.to_owned())),
            "教学流已过期"
        );
        self.stores.lock().unwrap()[ns].append_tutor_segment(sid, rid, segment)?;
        if segment.sequence() == 0 {
            use crate::gpu_resource_policy::observations::{self as obs, Endpoint, Metric, Outcome};
            let generation = segment.binding().generation;
            let endpoint = segment.observed_endpoint.unwrap_or(Endpoint::Unknown);
            obs::finish_with_endpoint(&self.root,rid,generation,Metric::FirstSegment,endpoint,Outcome::Observed);
        }
        self.notify("tutor.segment");
        Ok(())
    }
    pub(super) async fn generate_stream(
        self: &Arc<Self>,
        ns: &str,
        sid: &str,
        request: &Value,
        epoch: i64,
        foreground: ForegroundGuard,
        cancellation: &mut watch::Receiver<bool>,
    ) -> Result<()> {
        let rid = s(request, "request_id");
        let generation = request["generation"]
            .as_u64()
            .ok_or_else(|| anyhow!("教学流代次无效"))?;
        let mut first_segment = None;
        let result=async {
            ensure!(!*cancellation.borrow(),"请求已取消");
            let (sender,mut receiver)=mpsc::channel(SEGMENT_CHANNEL_CAPACITY);
            let route = self.teaching_guard(request, cancellation).await?;
            ensure!(!*cancellation.borrow(), "请求已取消");
            let policy = route.as_ref().map(|guard| guard.policy.clone());
            let provider = self.provider.clone();
            let current = request.clone();
            first_segment = crate::gpu_resource_policy::observations::Measurement::start(&self.root,rid,generation,
                crate::gpu_resource_policy::observations::Metric::FirstSegment);
            let mut operation = TeachingOperation::start(provider.clone(), rid.to_owned(), policy.clone(), async move {
                match policy {
                    Some(policy) => provider.generate_segments_with_route_policy(
                        &current, generation, sender, policy).await,
                    None => provider.generate_segments(&current, generation, sender).await,
                }
            });
            let mut local_error=None;
            let mut receiver_open=true;
            let mut cancellation_seen=false;
            let outcome=loop {
                tokio::select! { biased;
                    result=operation.result()=>break result,
                    _=cancellation.changed(),if !cancellation_seen=>{
                        cancellation_seen=true;
                        local_error=Some(anyhow!("请求已取消"));
                        receiver.close();
                        operation.cancel();
                    }
                    segment=receiver.recv(),if receiver_open=>match segment {
                        Some(segment) if local_error.is_none()=>{
                            if let Err(error)=self.persist_segment(ns,sid,rid,&segment,cancellation).await {
                                local_error=Some(error);
                                receiver.close();
                                operation.cancel();
                            }
                        }
                        Some(_)=>{},
                        None=>receiver_open=false,
                    }
                }
            };
            // A completed future may win select before the last two items.
            while let Ok(segment)=receiver.try_recv() {
                if outcome.is_ok() && local_error.is_none() {
                    if let Err(error)=self.persist_segment(ns,sid,rid,&segment,cancellation).await { local_error=Some(error); }
                }
            }
            if let Some(error)=local_error { return Err(error); }
            let validated=outcome?;
            let route=validated.teaching_route.clone();
            let scene_skill=validated.scene_skill;
            let reply=validated.into_reply();
            ensure!(!*cancellation.borrow(),"请求已取消");
            let _guard=self.control.lock().await;
            ensure!(self.current.lock().unwrap().as_ref()==Some(&(ns.to_owned(),sid.to_owned())),"教学流已过期");
            {
                let stores=self.stores.lock().unwrap();
                let store=&stores[ns];
                let snapshot=store.tutor_stream_snapshot(sid,rid)?;
                let tid=s(&snapshot,"turn_id").to_owned();
                store.tx(|| { store.mark_routed_tutor_final(sid,rid,route.as_ref())?; store.set_status(sid,"idle") })?;
                let mut pending=self.pending.lock().unwrap();
                pending.insert(tid,Pending { sid:sid.into(),generation:generation as i64,epoch,reply,_foreground:Some(foreground) });
                // Display and applying the final candidate remain separate.
                if let Err(error)=Self::commit_stream_if_ready(store,&mut pending,sid,rid) {
                    self.error(format!("完整回复已验证，显示提交可重试：{}",error.to_string().chars().take(160).collect::<String>()));
                }
            }
            if let Some(skill)=scene_skill {self.remember_teaching_scene(request,skill);}
            self.kick_segment_speech_locked(ns,sid,rid).await;
            Ok(())
        }.await;
        if let Err(error) = &result {
            if let Some(measurement) = &first_segment {
                use crate::gpu_resource_policy::observations::Outcome;
                measurement.end(if *cancellation.borrow() {Outcome::Cancelled} else {Outcome::Failed});
            }
            self.preempt_segment_speech(sid, rid, generation as i64);
            let _guard = self.control.lock().await;
            let phase = if *cancellation.borrow() {
                "cancelled"
            } else {
                "failed"
            };
            let code = if *cancellation.borrow() {
                "request_cancelled"
            } else {
                crate::kimi::teaching_route_policy::delivery_failure_code(error)
                    .or_else(|| contract_failure_code(error)).unwrap_or("provider_or_delivery_failed")
            };
            let _ = self.stores.lock().unwrap()[ns].fail_tutor_stream(sid, rid, phase, code);
            self.fail_segment_speech_locked(ns, sid, rid, "provider_failed")
                .await;
        }
        result
    }
    fn commit_stream_if_ready(
        store: &Store,
        pending: &mut HashMap<String, Pending>,
        sid: &str,
        rid: &str,
    ) -> Result<Value> {
        let before = store.tutor_stream_snapshot(sid, rid)?;
        if !store.tutor_stream_ready(sid, rid)? {
            return Ok(before);
        }
        let tid = s(&before, "turn_id");
        let candidate = pending
            .get(tid)
            .ok_or_else(|| anyhow!("完整教学候选不可用，请重新提问"))?;
        ensure!(
            candidate.sid == sid
                && candidate.generation == before["generation"].as_i64().unwrap_or(-1),
            "完整教学候选已过期"
        );
        let snapshot = store.tx(|| {
            // Mark complete first inside the same transaction: an accepted
            // correction may legitimately bump epoch/generation in apply_reply.
            store.complete_tutor_stream(
                sid,
                rid,
                &strings(&candidate.reply["used_evidence_ids"]),
            )?;
            let mut snapshot = store.tutor_stream_snapshot(sid, rid)?;
            apply_reply(store, sid, &candidate.reply, candidate.epoch)?;
            // Applying an explicit correction may close speech through a
            // generation/learner-epoch trigger. Never return the earlier open gate.
            let speech = store.tutor_speech_state(sid, rid)?;
            for key in [
                "revision",
                "speech_gate",
                "speech_close_reason",
                "speech_completed_through",
                "speech_complete",
            ] {
                snapshot[key] = speech[key].clone();
            }
            Ok(snapshot)
        })?;
        pending.remove(tid);
        Ok(snapshot)
    }
    pub(super) async fn tutor_stream(&self, sid: &str, rid: &str) -> Result<Value> {
        let _guard = self.control.lock().await;
        let current = self
            .current
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("请先选择档案"))?;
        ensure!(current.1 == sid, "会话已过期");
        self.stores.lock().unwrap()[&current.0].tutor_stream_snapshot(sid, rid)
    }
    pub(super) async fn display_segment(
        self: &Arc<Self>,
        sid: &str,
        rid: &str,
        generation: i64,
        sequence: usize,
    ) -> Result<Value> {
        let _guard = self.control.lock().await;
        let current = self
            .current
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| anyhow!("请先选择档案"))?;
        ensure!(current.1 == sid, "会话已过期");
        let result = {
            let stores = self.stores.lock().unwrap();
            let store = &stores[&current.0];
            let mut pending = self.pending.lock().unwrap();
            // The display receipt commits even if final candidate application fails.
            store.ack_tutor_segment(sid, rid, generation, sequence)?;
            if let Some(policy) = self.teaching_routes.delivery(sid, rid, generation) {
                policy.mark_shown();
            }
            Self::commit_stream_if_ready(store, &mut pending, sid, rid)
        };
        self.kick_segment_speech_locked(&current.0, sid, rid).await;
        self.notify("tutor.displayed");
        result
    }
}

#[cfg(test)]
#[path = "tutor_delivery_tests.rs"]
mod tests;
