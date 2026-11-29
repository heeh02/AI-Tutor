//! A single admission and deadline cover the queue, local candidate and permitted remote fallback.
use super::*;
use crate::companion::{
    CompanionContextSnapshot, ValidatedMotionPlan, motion_system_prompt, motion_user_prompt,
    parse_motion_response,
};
use std::future::Future;
use tokio::time::Instant as Deadline;

#[derive(Clone, Copy)]
enum MotionFailure {
    Unavailable,
    Provider,
    InvalidOutput,
    Deadline,
    Cancelled,
}

impl MotionFailure {
    fn code(self) -> &'static str {
        match self {
            Self::Unavailable => "motion_provider_unavailable",
            Self::Provider => "motion_provider_failed",
            Self::InvalidOutput => "motion_invalid_output",
            Self::Deadline => "motion_deadline",
            Self::Cancelled => "foreground_cancelled",
        }
    }

    fn from_provider_error(selected: Selection, error: anyhow::Error) -> Self {
        // Caller expiry, disconnect and owned service shutdown are terminal;
        // none supplies authority for a remote model attempt.
        if selected == Selection::Omni {
            match error.to_string().as_str() {
                "omni_deadline" => return Self::Deadline,
                "omni_client_disconnected" | "omni_service_stopping" => return Self::Cancelled,
                _ => {}
            }
        }
        Self::Provider
    }
}

#[cfg(test)]
pub(crate) struct ScriptedMotionRequest {
    pub(crate) provider: &'static str,
    pub(crate) system: &'static str,
    pub(crate) user: String,
    pub(crate) remaining_budget: Duration,
    pub(crate) response: tokio::sync::oneshot::Sender<Result<String>>,
}

fn check_current(cancellation: &watch::Receiver<bool>, deadline: Deadline) -> Result<()> {
    ensure!(!*cancellation.borrow(), "foreground_cancelled");
    ensure!(Deadline::now() < deadline, "motion_deadline");
    Ok(())
}

/// The model permit is free, but the request remains cancellable until host delivery.
pub(crate) struct MotionReceipt<'a> {
    value: Value,
    guard: CallGuard<'a>,
    cancellation: watch::Receiver<bool>,
    deadline: Deadline,
}

impl MotionReceipt<'_> {
    /// A profile deletion can own the host lock while waiting for provider cleanup.
    /// Observe cancellation and the original deadline while queued for that lock.
    pub(crate) async fn wait_while_current<F: Future>(&mut self, future: F) -> Result<F::Output> {
        check_current(&self.cancellation, self.deadline)?;
        let value = tokio::select! {
            biased;
            _ = self.cancellation.changed() => bail!("foreground_cancelled"),
            _ = tokio::time::sleep_until(self.deadline) => bail!("motion_deadline"),
            value = future => value,
        };
        check_current(&self.cancellation, self.deadline)?;
        Ok(value)
    }

    pub(crate) fn finish(mut self) -> Result<Value> {
        // Retiring under the calls mutex orders completion against cancellation. A later
        // drop cannot remove an already re-used request ID.
        self.guard.retire();
        check_current(&self.cancellation, self.deadline)?;
        Ok(self.value)
    }
}

impl KimiProvider {
    // Local-only fallback policy for callers that do not explicitly allow remote fallback.
    pub async fn plan_motion(
        &self,
        request_id: &str,
        instruction: &str,
        snapshot: &CompanionContextSnapshot,
    ) -> Result<Value> {
        self.start_motion(request_id, instruction, snapshot.clone(), false)?
            .await?
            .finish()
    }

    /// Register under the Workstation control lock. Waiting for the gate or a model never needs it.
    pub(crate) fn start_motion<'a>(
        &'a self,
        request_id: &str,
        instruction: &str,
        snapshot: CompanionContextSnapshot,
        allow_remote_fallback: bool,
    ) -> Result<impl Future<Output = Result<MotionReceipt<'a>>> + Send + 'a + use<'a>> {
        self.start_motion_until(
            request_id,
            instruction,
            snapshot,
            allow_remote_fallback,
            Deadline::now() + DEADLINE,
        )
    }

    fn start_motion_until<'a>(
        &'a self,
        request_id: &str,
        instruction: &str,
        snapshot: CompanionContextSnapshot,
        allow_remote_fallback: bool,
        deadline: Deadline,
    ) -> Result<impl Future<Output = Result<MotionReceipt<'a>>> + Send + 'a + use<'a>> {
        ensure!(snapshot.task() == "motion_plan", "motion_context_task");
        ensure!(
            (1..=96).contains(&request_id.len())
                && request_id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte)),
            "motion_request_id"
        );
        let instruction = instruction.trim();
        ensure!(
            (1..=300).contains(&instruction.chars().count()),
            "motion_instruction"
        );
        let selected = self.foreground.selected;
        ensure!(
            matches!(
                selected,
                Selection::Omni | Selection::FlashOff | Selection::FlashLow
            ),
            "motion_provider_not_configured"
        );
        let (call, _, mut cancellation) = self.register_scoped_call(
            request_id,
            snapshot.identity().learner_id(),
            false,
            CallScope::Motion(snapshot.identity().clone()),
        )?;
        let request_id = request_id.to_owned();
        let user = motion_user_prompt(&snapshot, &request_id, instruction);
        Ok(async move {
            let observed = cancellation.clone();
            let route = async {
                let _permit = self.gate.acquire().await?;
                check_current(&observed, deadline)?;
                let first = self
                    .motion_candidate(selected, &user, &request_id, &snapshot, deadline)
                    .await;
                check_current(&observed, deadline)?;
                let (plan, provider, fallback_reason) = match first {
                    Ok(plan) => (plan, selected, None),
                    Err(MotionFailure::Deadline) => bail!("motion_deadline"),
                    Err(MotionFailure::Cancelled) => bail!("foreground_cancelled"),
                    Err(reason) if selected == Selection::Omni && allow_remote_fallback => {
                        let remote = self
                            .motion_candidate(
                                Selection::FlashOff,
                                &user,
                                &request_id,
                                &snapshot,
                                deadline,
                            )
                            .await;
                        check_current(&observed, deadline)?;
                        let plan = remote.map_err(|failure| {
                            anyhow!(
                                "motion_fallback_failed (qwen_omni={}, deepseek_flash={})",
                                reason.code(),
                                failure.code()
                            )
                        })?;
                        (plan, Selection::FlashOff, Some(reason.code()))
                    }
                    Err(error) => bail!(error.code()),
                };
                check_current(&observed, deadline)?;
                Ok::<_, anyhow::Error>(json!({"plan":plan.into_value()?, "request_id":request_id,
                    "context_snapshot_id":snapshot.id(),
                    "provider":if provider == Selection::Omni {"qwen_omni"} else {"deepseek_flash"},
                    "fallback_from":fallback_reason.map(|_| "qwen_omni"), "fallback_reason":fallback_reason}))
            };
            let value = tokio::select! {
                biased;
                _ = cancellation.changed() => bail!("foreground_cancelled"),
                _ = tokio::time::sleep_until(deadline) => bail!("motion_deadline"),
                result = route => result?,
            };
            Ok(MotionReceipt {
                value,
                guard: call,
                cancellation,
                deadline,
            })
        })
    }

    async fn motion_candidate(
        &self,
        selected: Selection,
        user: &str,
        request_id: &str,
        snapshot: &CompanionContextSnapshot,
        deadline: Deadline,
    ) -> Result<ValidatedMotionPlan, MotionFailure> {
        let content = self.motion_text(selected, user, deadline).await?;
        parse_motion_response(&content, request_id, snapshot)
            .map_err(|_| MotionFailure::InvalidOutput)
    }

    async fn motion_text(
        &self,
        selected: Selection,
        user: &str,
        deadline: Deadline,
    ) -> Result<String, MotionFailure> {
        let remaining_budget = deadline.saturating_duration_since(Deadline::now());
        if remaining_budget.is_zero() {
            return Err(MotionFailure::Deadline);
        }
        let system = motion_system_prompt();
        #[cfg(test)]
        if let Some(transport) = &self.foreground.motion_transport {
            let (response, receive) = tokio::sync::oneshot::channel();
            transport
                .send(ScriptedMotionRequest {
                    provider: if selected == Selection::Omni {
                        "qwen_omni"
                    } else {
                        "deepseek_flash"
                    },
                    system,
                    user: user.to_owned(),
                    remaining_budget,
                    response,
                })
                .await
                .map_err(|_| MotionFailure::Provider)?;
            return receive
                .await
                .map_err(|_| MotionFailure::Provider)?
                .map_err(|error| MotionFailure::from_provider_error(selected, error));
        }
        if selected == Selection::Omni {
            let service = self
                .foreground
                .omni
                .as_ref()
                .filter(|service| service.ready())
                .ok_or(MotionFailure::Unavailable)?;
            let response = service
                .infer_with_timeout(
                    json!({"messages":[{"role":"system","content":system},
                    {"role":"user","content":user}], "modalities":["text"], "max_tokens":2048}),
                    remaining_budget,
                )
                .await
                .map_err(|error| MotionFailure::from_provider_error(selected, error))?;
            response["choices"][0]["message"]["content"]
                .as_str()
                .map(str::to_owned)
                .ok_or(MotionFailure::InvalidOutput)
        } else {
            #[cfg(windows)]
            {
                let client = match &self.foreground.client {
                    Some(client) => client.clone(),
                    None if self.foreground.selected == Selection::Omni => {
                        deepseek_client::new_client().map_err(|_| MotionFailure::Unavailable)?
                    }
                    None => return Err(MotionFailure::Unavailable),
                };
                let arm = selected.arm().map_err(|_| MotionFailure::Unavailable)?;
                deepseek_client::complete_structured(&client, system, user, arm)
                    .await
                    .map_err(|_| MotionFailure::Provider)
            }
            #[cfg(not(windows))]
            Err(MotionFailure::Unavailable)
        }
    }

    #[cfg(test)]
    pub(crate) fn scripted_motion_for_test(&mut self) -> mpsc::Receiver<ScriptedMotionRequest> {
        let (transport, requests) = mpsc::channel(4);
        self.foreground.selected = Selection::Omni;
        self.foreground.motion_transport = Some(transport);
        requests
    }
}

#[cfg(test)]
#[path = "motion_routing_tests.rs"]
mod tests;
