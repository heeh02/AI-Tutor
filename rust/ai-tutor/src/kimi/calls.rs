//! Request ownership, admission and cancellation shared by all provider transports.
use super::ProviderHub;
use anyhow::{Result, anyhow, ensure};
use tokio::sync::{SemaphorePermit, watch};

pub(super) enum CallScope {
    Other,
    OmniInference,
    Motion(crate::companion::CompanionIdentity),
}

pub(super) struct Call {
    pub(super) owner: String,
    scope: CallScope,
    cancel: watch::Sender<bool>,
    pub(super) background: bool,
}
pub(super) struct CallGuard<'a> {
    provider: &'a ProviderHub,
    id: Option<String>,
}

impl CallGuard<'_> {
    pub(super) fn retire(&mut self) {
        if let Some(id) = self.id.take() {
            self.provider.calls.lock().unwrap().remove(&id);
        }
    }
}

impl Drop for CallGuard<'_> {
    fn drop(&mut self) {
        self.retire();
    }
}

impl ProviderHub {
    pub(super) fn register_call(
        &self,
        rid: &str,
        owner: &str,
        background: bool,
    ) -> Result<(
        CallGuard<'_>,
        Option<SemaphorePermit<'_>>,
        watch::Receiver<bool>,
    )> {
        self.register_scoped_call(rid, owner, background, CallScope::Other)
    }

    pub(super) fn register_scoped_call(
        &self,
        rid: &str,
        owner: &str,
        background: bool,
        scope: CallScope,
    ) -> Result<(
        CallGuard<'_>,
        Option<SemaphorePermit<'_>>,
        watch::Receiver<bool>,
    )> {
        let (cancel, receiver) = watch::channel(false);
        let mut calls = self.calls.lock().unwrap();
        ensure!(
            calls.len() < 4 && !calls.contains_key(rid),
            "Kimi 队列已满或请求编号重复"
        );
        let permit = if background {
            ensure!(
                !calls.values().any(|call| !call.background),
                "后台记忆让出前台请求"
            );
            Some(
                self.gate
                    .try_acquire()
                    .map_err(|_| anyhow!("后台记忆等待前台空闲"))?,
            )
        } else {
            for call in calls.values().filter(|call| call.background) {
                let _ = call.cancel.send(true);
            }
            None
        };
        calls.insert(
            rid.to_owned(),
            Call {
                owner: owner.to_owned(),
                scope,
                cancel,
                background,
            },
        );
        Ok((
            CallGuard {
                provider: self,
                id: Some(rid.to_owned()),
            },
            permit,
            receiver,
        ))
    }
    pub async fn cancel(&self, rid: &str) -> Result<()> {
        if let Some(call) = self.calls.lock().unwrap().get(rid) {
            let _ = call.cancel.send(true);
        }
        Ok(())
    }

    fn cancel_scoped(&self, rid: &str, matches: impl FnOnce(&CallScope) -> bool) -> bool {
        let calls = self.calls.lock().unwrap();
        if let Some(call) = calls.get(rid).filter(|call| matches(&call.scope)) {
            call.cancel.send_replace(true);
            return true;
        }
        false
    }

    pub(crate) fn cancel_motion(
        &self,
        rid: &str,
        identity: &crate::companion::CompanionIdentity,
    ) -> bool {
        self.cancel_scoped(
            rid,
            |scope| matches!(scope, CallScope::Motion(active) if active == identity),
        )
    }

    pub(crate) fn cancel_omni(&self, rid: &str) -> bool {
        self.cancel_scoped(rid, |scope| matches!(scope, CallScope::OmniInference))
    }

    pub(crate) fn cancel_motion_for_session(&self, namespace: &str, sid: &str) {
        let calls = self.calls.lock().unwrap();
        for call in calls.values().filter(|call| {
            matches!(&call.scope,
            CallScope::Motion(identity) if identity.belongs_to_session(namespace, sid))
        }) {
            call.cancel.send_replace(true);
        }
    }

    pub async fn cancel_owner(&self, owner: &str) -> Result<()> {
        let calls = self.calls.lock().unwrap();
        for call in calls.values().filter(|call| call.owner == owner) {
            let _ = call.cancel.send(true);
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn active_foreground_for_diagnostic(&self, rid: &str, owner: &str) -> bool {
        self.calls
            .lock()
            .unwrap()
            .get(rid)
            .is_some_and(|call| !call.background && call.owner == owner && !*call.cancel.borrow())
    }
}
