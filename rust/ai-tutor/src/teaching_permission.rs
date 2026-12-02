//! Local OS-operator authority for ordinary Omni → DeepSeek teaching fallback.
//! The server captures a grant after retrieval, then checks that exact grant at dispatch.
use super::*;
use serde::Deserialize;
use std::{collections::HashSet, io::ErrorKind, sync::OnceLock};

const FILE: &str = "runtime/teaching-fallback-permission.json";
const VERSION: &str = "teaching_fallback_permission_v1";
const PURPOSE: &str = "ordinary_teaching_omni_to_deepseek";
const FILE_LIMIT: usize = 32 * 1024;

#[derive(Clone, Deserialize, PartialEq, Eq, Hash)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Scope {
    Session {
        namespace: String,
        learner_id: String,
        session_id: String,
    },
    Request {
        namespace: String,
        learner_id: String,
        session_id: String,
        request_id: String,
        generation: u64,
    },
}

impl Scope {
    fn owner(&self) -> (&str, &str, &str) {
        match self {
            Self::Session {
                namespace,
                learner_id,
                session_id,
            }
            | Self::Request {
                namespace,
                learner_id,
                session_id,
                ..
            } => (namespace, learner_id, session_id),
        }
    }
    fn valid(&self) -> bool {
        fn identifier(value: &str) -> bool {
            (1..=128).contains(&value.len())
                && value
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
        }
        let (ns, learner, sid) = self.owner();
        matches!(ns, "real" | "simulator")
            && identifier(learner)
            && identifier(sid)
            && match self {
                Self::Session { .. } => true,
                Self::Request {
                    request_id,
                    generation,
                    ..
                } => identifier(request_id) && *generation > 0,
            }
    }
    fn matches(&self, ns: &str, request: &Value, generation: u64) -> bool {
        self.owner() == (ns, s(request, "learner_id"), s(request, "session_id"))
            && match self {
                Self::Session { .. } => true,
                Self::Request {
                    request_id,
                    generation: expected,
                    ..
                } => request_id == s(request, "request_id") && *expected == generation,
            }
    }
}

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Grant {
    grant_id: uuid::Uuid,
    scope: Scope,
    expires_at_unix_ms: i64,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Document {
    version: String,
    revision: u64,
    purpose: String,
    grants: Vec<Grant>,
    #[serde(default)]
    operator_events: Vec<OperatorEvent>,
}

#[derive(Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct OperatorEvent {
    revision: u64,
    at_unix_ms: i64,
    kind: ChangeKind,
    affected_grants: usize,
    grant_id: Option<uuid::Uuid>,
}
#[derive(Clone, Copy, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum ChangeKind {
    Grant,
    Revoke,
    Clear,
}

fn load(path: &Path) -> Result<Option<Document>> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => ensure!(
            metadata.file_type().is_file(),
            "teaching_permission_invalid"
        ),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "teaching_permission_invalid");
    let mut bytes = Vec::new();
    file.take(FILE_LIMIT as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= FILE_LIMIT, "teaching_permission_invalid");
    let doc: Document = serde_json::from_slice(&bytes)?;
    ensure!(
        doc.version == VERSION
            && doc.purpose == PURPOSE
            && doc.revision > 0
            && doc.grants.len() <= 32,
        "teaching_permission_invalid"
    );
    ensure!(
        doc.operator_events.len() <= 16,
        "teaching_permission_invalid"
    );
    let mut previous = 0;
    for event in &doc.operator_events {
        ensure!(
            event.revision > previous
                && event.revision <= doc.revision
                && event.at_unix_ms > 0
                && match event.kind {
                    ChangeKind::Grant | ChangeKind::Revoke =>
                        event.affected_grants == 1 && event.grant_id.is_some_and(|id| !id.is_nil()),
                    ChangeKind::Clear => event.affected_grants <= 32 && event.grant_id.is_none(),
                },
            "teaching_permission_invalid"
        );
        previous = event.revision;
    }
    ensure!(
        previous == 0 || previous == doc.revision,
        "teaching_permission_invalid"
    );
    let mut ids = HashSet::new();
    let mut scopes = HashSet::new();
    for grant in &doc.grants {
        ensure!(
            !grant.grant_id.is_nil()
                && ids.insert(grant.grant_id)
                && scopes.insert(&grant.scope)
                && grant.scope.valid()
                && grant.expires_at_unix_ms > 0,
            "teaching_permission_invalid"
        );
    }
    Ok(Some(doc))
}

#[derive(Default)]
struct State {
    document: Option<Document>,
    granted_at: HashMap<uuid::Uuid, u64>,
    configured: bool,
    invalid: bool,
    continuity: u64,
    change: Value,
}
impl State {
    fn revision(&self) -> u64 {
        self.document.as_ref().map_or(0, |doc| doc.revision)
    }
    fn refresh(&mut self, path: &Path) {
        let doc = match load(path) {
            Ok(Some(doc)) if doc.revision > self.revision() => Some(doc),
            Ok(Some(doc)) if !self.invalid && self.document.as_ref() == Some(&doc) => return,
            Ok(None) if !self.configured => return,
            _ => None,
        };
        let Some(doc) = doc else {
            if !self.invalid {
                self.continuity += 1;
                self.invalid = true;
                self.configured = true;
                self.change = json!({"kind":"invalidated","revision":self.revision()});
            }
            return;
        };
        // Missing an intervening revision means we cannot prove continuity of an old grant.
        if !self.configured || doc.revision - self.revision() != 1 {
            self.continuity += 1;
        }
        let removed = self.document.as_ref().map_or(0, |old| {
            old.grants
                .iter()
                .filter(|g| !doc.grants.contains(g))
                .count()
        });
        // A removed grant cannot resurrect an in-flight lease, even if a hand-edited
        // newer document reuses the same UUID and scope after an observed removal.
        self.granted_at = doc
            .grants
            .iter()
            .map(|grant| {
                let unchanged = self
                    .document
                    .as_ref()
                    .is_some_and(|old| old.grants.contains(grant));
                let issued = if unchanged {
                    self.granted_at
                        .get(&grant.grant_id)
                        .copied()
                        .unwrap_or(doc.revision)
                } else {
                    doc.revision
                };
                (grant.grant_id, issued)
            })
            .collect();
        self.change = json!({"kind":"replaced","revision":doc.revision,"grants_removed":removed});
        self.configured = true;
        self.invalid = false;
        self.document = Some(doc);
    }
}

pub(super) struct OperatorPermission {
    legacy: &'static str,
    path: OnceLock<PathBuf>,
    state: Mutex<State>,
}
impl OperatorPermission {
    pub(super) fn new(legacy: &'static str) -> Self {
        Self {
            legacy,
            path: OnceLock::new(),
            state: Mutex::new(State::default()),
        }
    }
    pub(super) fn bind_root(&self, root: &Path) {
        self.path.get_or_init(|| root.join(FILE));
    }
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        let mut state = self.state.lock().unwrap();
        if let Some(path) = self.path.get() {
            state.refresh(path);
        }
        state
    }
    pub(super) fn capture(
        self: &Arc<Self>,
        ns: &str,
        request: &Value,
        generation: u64,
    ) -> Result<TeachingRoutePolicy> {
        let state = self.state();
        let now = chrono::Utc::now().timestamp_millis();
        let grant = state.document.as_ref().and_then(|doc| {
            doc.grants
                .iter()
                .filter(|g| g.expires_at_unix_ms > now && g.scope.matches(ns, request, generation))
                .max_by_key(|g| matches!(g.scope, Scope::Request { .. }))
                .cloned()
        });
        let legacy = !state.configured && self.legacy == "enabled";
        let allowed = self.path.get().is_some() && !state.invalid && (legacy || grant.is_some());
        let revision = state.revision();
        let continuity = state.continuity;
        let issued = grant
            .as_ref()
            .and_then(|g| state.granted_at.get(&g.grant_id))
            .copied();
        let captured_at = std::time::Instant::now();
        let valid_for = grant
            .as_ref()
            .and_then(|g| u64::try_from(g.expires_at_unix_ms.saturating_sub(now)).ok())
            .map(Duration::from_millis);
        let authority = self.clone();
        let verify = move || {
            let state = authority.state();
            !state.invalid
                && state.continuity == continuity
                && if legacy {
                    !state.configured
                } else {
                    grant.as_ref().is_some_and(|g| {
                        g.expires_at_unix_ms > chrono::Utc::now().timestamp_millis()
                            && valid_for.is_some_and(|duration| captured_at.elapsed() < duration)
                            && state.granted_at.get(&g.grant_id).copied() == issued
                    })
                }
        };
        let dispatch_authority = self.clone();
        let lock = move || {
            let path = dispatch_authority
                .path
                .get()
                .ok_or_else(|| anyhow!("teaching_permission_root_missing"))?
                .with_extension("lock");
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            file.try_lock_shared()
                .map_err(|_| anyhow!("teaching_operator_update_in_progress"))?;
            Ok(file)
        };
        TeachingRoutePolicy::with_authority(
            request,
            generation,
            allowed,
            revision,
            allowed.then(|| Arc::new(verify) as _),
            allowed.then(|| Arc::new(lock) as _),
        )
    }
    pub(super) fn status(&self, session: Option<&Value>) -> Value {
        let state = self.state();
        let now = chrono::Utc::now().timestamp_millis();
        let count = if state.invalid {
            0
        } else {
            state.document.as_ref().map_or(0, |d| {
                d.grants
                    .iter()
                    .filter(|g| g.expires_at_unix_ms > now)
                    .count()
            })
        };
        let attached = self.path.get().is_some();
        let enabled = attached
            && if state.configured {
                count > 0
            } else {
                self.legacy == "enabled"
            };
        let current = session.filter(|session| session.is_object()).map(|session| {
            let identity = (s(session, "namespace"), s(session, "learner_id"), s(session, "session_id"));
            let grants = state.document.iter().flat_map(|d| &d.grants)
                .filter(|g| !state.invalid && g.expires_at_unix_ms > now && g.scope.owner() == identity);
            let mut session_grant = attached && !state.configured && self.legacy == "enabled";
            let mut request_grants = 0;
            for grant in grants {
                match &grant.scope { Scope::Session { .. } => session_grant = true, Scope::Request { .. } => request_grants += 1 }
            }
            json!({"all_future_requests_in_session":session_grant,"unexpired_request_grants":request_grants})
        });
        let latest_event = state.document.as_ref().and_then(|doc| doc.operator_events.last()).map(|event|
            json!({"revision":event.revision,"at_unix_ms":event.at_unix_ms,"kind":event.kind,"affected_grants":event.affected_grants}));
        json!({"enabled":enabled,"last_operator_event":latest_event,"current_session":current,"configuration_checked":attached,"configuration":if !attached && self.legacy == "enabled" {"awaiting_operator_file"} else if state.invalid {"invalid_disabled"} else if !state.configured {self.legacy} else if enabled {"scoped"} else {"disabled"},
            "source":if !attached {"startup_environment_pending_file_check"} else if state.configured {"local_operator_file"} else {"operator_environment"}, "setting":TEACHING_FALLBACK_SETTING, "startup_fixed":!state.configured && attached,
            "version":VERSION, "purpose":PURPOSE, "revision":state.revision(), "active_grants":count, "last_configuration_event":state.change,
            "primary":"qwen_omni", "fallback":"deepseek_v4_pro", "delivery_modes":["whole_reply","segments"]})
    }
}
