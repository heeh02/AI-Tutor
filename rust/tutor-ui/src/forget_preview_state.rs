//! Consumer of the proposed E/PM forget_preview_v1 contract. The backend
//! computes every dependency and owns the atomic comparison with preview_version.
use serde_json::{json, Value};

pub fn supported(capability: &Value) -> bool {
    capability["contract"] == "forget_preview_v1"
        && capability["protocol_version"] == 1
        && capability["preview"] == true
        && capability["confirm"] == true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetOwner {
    pub namespace: String,
    pub learner_id: String,
    pub learner_epoch: i64,
}
impl ForgetOwner {
    fn valid(&self) -> bool {
        matches!(self.namespace.as_str(), "real" | "simulator")
            && self.learner_epoch >= 0
            && !matches!(self.learner_id.as_str(), "" | "." | "..")
    }
    fn same_profile(&self, other: &Self) -> bool {
        self.namespace == other.namespace && self.learner_id == other.learner_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgetRoot {
    Summary {
        memory_id: String,
    },
    Source {
        event_id: String,
        event_version: u64,
    },
}
impl ForgetRoot {
    fn operation(&self) -> &'static str {
        match self {
            Self::Summary { .. } => "forget_summary",
            Self::Source { .. } => "withdraw_source",
        }
    }
    fn wire(&self) -> Value {
        match self {
            Self::Summary { memory_id } => json!({"memory_id":memory_id}),
            Self::Source {
                event_id,
                event_version,
            } => json!({"event_id":event_id,"event_version":event_version}),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetSelection {
    pub owner: ForgetOwner,
    pub root: ForgetRoot,
}
impl ForgetSelection {
    pub fn summary(owner: &ForgetOwner, memory: &Value) -> Option<Self> {
        let memory_id = memory["memory_id"].as_str()?;
        (owner.valid()
            && !memory_id.trim().is_empty()
            && memory["status"] == "active"
            && memory["learner_id"] == owner.learner_id)
            .then(|| Self {
                owner: owner.clone(),
                root: ForgetRoot::Summary {
                    memory_id: memory_id.to_owned(),
                },
            })
    }
    pub fn source(owner: &ForgetOwner, evidence: &Value, source: &Value) -> Option<Self> {
        Self::summary(owner, &evidence["memory"])?;
        let event_id = source["event_id"].as_str()?;
        let event_version = source["event_version"].as_u64()?;
        if evidence["namespace"] != owner.namespace
            || source["learner_id"] != owner.learner_id
            || source["event_status"] != "active"
            || event_id.is_empty()
            || event_version == 0
            || !evidence["sources"].as_array()?.contains(source)
            || !evidence["source_links"].as_array()?.iter().any(|link| {
                link["event_id"] == event_id
                    && link["event_version"].as_u64() == Some(event_version)
            })
        {
            return None;
        }
        Some(Self {
            owner: owner.clone(),
            root: ForgetRoot::Source {
                event_id: event_id.to_owned(),
                event_version,
            },
        })
    }
    fn wire(&self) -> Value {
        json!({"protocol_version":1,"namespace":self.owner.namespace,"learner_id":self.owner.learner_id,
               "learner_epoch":self.owner.learner_epoch,"operation":self.root.operation(),"root":self.root.wire()})
    }
    fn echoed_by(&self, value: &Value) -> bool {
        value["protocol_version"] == 1
            && value["namespace"] == self.owner.namespace
            && value["learner_id"] == self.owner.learner_id
            && value["learner_epoch"].as_i64() == Some(self.owner.learner_epoch)
            && value["operation"] == self.root.operation()
            && value["root"] == self.root.wire()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Impact {
    pub(crate) summaries: u64,
    pub(crate) sources: u64,
    pub(crate) derived: u64,
    pub(crate) retained_shared_sources: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    pub(crate) version: String,
    pub(crate) root_label: String,
    pub(crate) impact: Impact,
}
impl Preview {
    fn parse(selection: &ForgetSelection, status: &str, value: &Value) -> Option<Self> {
        if !selection.echoed_by(value) || value["status"] != status {
            return None;
        }
        let version = value["preview_version"].as_str()?;
        let root_label = value["root_label"].as_str()?;
        if version.trim().is_empty() || root_label.trim().is_empty() {
            return None;
        }
        let impact = &value["impact"];
        Some(Self {
            version: version.into(),
            root_label: root_label.into(),
            impact: Impact {
                summaries: impact["summaries"].as_u64()?,
                sources: impact["sources"].as_u64()?,
                derived: impact["derived"].as_u64()?,
                retained_shared_sources: impact["retained_shared_sources"].as_u64()?,
            },
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Inactive,
    Idle,
    Loading,
    Ready(Preview),
    Confirming(Preview),
    Applied(Preview),
    Stale,
    Unavailable,
    Unknown,
    ReviewedAfterUnknown(Preview),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    sequence: u64,
    selection: ForgetSelection,
    version: Option<String>,
}
impl Request {
    pub(crate) fn path(&self) -> String {
        // IDs are opaque. Keep path separators and dot segments out of this URL.
        let id = self
            .selection
            .owner
            .learner_id
            .as_bytes()
            .iter()
            .map(|&b| {
                if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') {
                    (b as char).to_string()
                } else {
                    format!("%{b:02X}")
                }
            })
            .collect::<String>();
        let action = if self.version.is_some() {
            "confirm"
        } else {
            "preview"
        };
        format!("/api/learners/{id}/forget/{action}")
    }
    pub(crate) fn body(&self) -> Value {
        let mut body = self.selection.wire();
        if let Some(version) = &self.version {
            body["preview_version"] = json!(version);
        }
        body
    }
}

pub(crate) struct ForgetState {
    selection: ForgetSelection,
    current: ForgetOwner,
    enabled: bool,
    selection_revoked: bool,
    sequence: u64,
    inspect_only: bool,
    pub(crate) phase: Phase,
}
impl ForgetState {
    pub(crate) fn new(selection: ForgetSelection, current: ForgetOwner, enabled: bool) -> Self {
        let selection_revoked = selection.owner != current;
        let mut state = Self {
            selection,
            current,
            enabled,
            selection_revoked,
            sequence: 0,
            inspect_only: false,
            phase: Phase::Inactive,
        };
        if state.bound() {
            state.phase = Phase::Idle;
        }
        state
    }
    fn bound(&self) -> bool {
        self.enabled
            && !self.selection_revoked
            && self.current.valid()
            && self.current == self.selection.owner
    }
    pub(crate) fn bind(
        &mut self,
        selection: &ForgetSelection,
        current: &ForgetOwner,
        enabled: bool,
    ) {
        if &self.selection == selection && &self.current == current && self.enabled == enabled {
            return;
        }
        // A verified receipt remains available to its owner across a failed
        // state poll. Reconnection cannot turn that receipt into a new write.
        let keep_result = &self.selection == selection
            && self.current.same_profile(current)
            && matches!(self.phase, Phase::Applied(_));
        self.sequence = self.sequence.wrapping_add(1);
        // Returning to an earlier profile cannot reopen an old selection. A
        // new explicit choice has a new root/owner or a new component lifetime.
        self.selection_revoked =
            (self.selection == *selection && self.selection_revoked) || selection.owner != *current;
        // Once a confirmation may have been sent, an ownership/capability
        // transition cannot grant permission to send that intent again.
        self.inspect_only = if self.selection == *selection {
            self.inspect_only || matches!(self.phase, Phase::Confirming(_))
        } else {
            false
        };
        self.selection = selection.clone();
        self.current = current.clone();
        self.enabled = enabled;
        if !keep_result {
            self.phase = if self.bound() {
                Phase::Idle
            } else {
                Phase::Inactive
            };
        }
    }
    fn issue(&mut self, version: Option<String>) -> Request {
        self.sequence = self.sequence.wrapping_add(1);
        Request {
            sequence: self.sequence,
            selection: self.selection.clone(),
            version,
        }
    }
    pub(crate) fn preview(&mut self) -> Option<Request> {
        if !self.bound()
            || !matches!(
                self.phase,
                Phase::Idle | Phase::Stale | Phase::Unavailable | Phase::Unknown
            )
        {
            return None;
        }
        self.phase = Phase::Loading;
        Some(self.issue(None))
    }
    pub(crate) fn revision(&self) -> u64 {
        self.sequence
    }
    pub(crate) fn confirm(&mut self, revision: u64) -> Option<Request> {
        let Phase::Ready(preview) = &self.phase else {
            return None;
        };
        if !self.bound() || self.inspect_only || revision != self.sequence {
            return None;
        }
        let version = preview.version.clone();
        self.phase = Phase::Confirming(preview.clone());
        Some(self.issue(Some(version)))
    }
    pub(crate) fn cancel(&mut self) -> bool {
        if matches!(self.phase, Phase::Confirming(_)) {
            return false;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.phase = Phase::Inactive;
        true
    }
    pub(crate) fn receive(&mut self, req: &Request, result: Result<(u16, Value), String>) -> bool {
        if !self.bound() || self.selection != req.selection || self.sequence != req.sequence {
            return false;
        }
        match (&self.phase, &req.version) {
            (Phase::Loading, None) => {
                let preview = match result {
                    Ok((200, value)) => Preview::parse(&req.selection, "previewed", &value),
                    _ => None,
                };
                self.phase = match (preview, self.inspect_only) {
                    (Some(preview), false) => Phase::Ready(preview),
                    (Some(preview), true) => Phase::ReviewedAfterUnknown(preview),
                    (None, false) => Phase::Unavailable,
                    (None, true) => Phase::Unknown,
                };
            }
            (Phase::Confirming(expected), Some(version)) if version == &expected.version => {
                self.phase = match result {
                    Ok((200, value))
                        if Preview::parse(&req.selection, "applied", &value).as_ref()
                            == Some(expected) =>
                    {
                        Phase::Applied(expected.clone())
                    }
                    Ok((409, value)) if value["code"] == "preview_stale" => Phase::Stale,
                    // An unrecognized or incomplete result cannot establish that a write failed.
                    _ => {
                        self.inspect_only = true;
                        Phase::Unknown
                    }
                };
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> ForgetOwner {
        ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "l1".into(),
            learner_epoch: 7,
        }
    }
    fn summary(owner: &ForgetOwner) -> ForgetSelection {
        ForgetSelection::summary(
            owner,
            &json!({"learner_id":owner.learner_id,"memory_id":"A","status":"active"}),
        )
        .unwrap()
    }
    fn state() -> ForgetState {
        ForgetState::new(summary(&owner()), owner(), true)
    }
    fn snapshot(request: &Request, status: &str, version: &str) -> Value {
        let mut value = request.selection.wire();
        value["status"] = json!(status);
        value["preview_version"] = json!(version);
        value["root_label"] = json!("Selected A");
        value["impact"] =
            json!({"summaries":1,"sources":0,"derived":2,"retained_shared_sources":1});
        value
    }
    fn ready(state: &mut ForgetState, version: &str) -> u64 {
        let req = state.preview().unwrap();
        assert!(req.path().ends_with("/forget/preview"));
        assert!(!req
            .body()
            .as_object()
            .unwrap()
            .contains_key("preview_version"));
        assert!(state.receive(&req, Ok((200, snapshot(&req, "previewed", version)))));
        assert!(matches!(state.phase, Phase::Ready(_)));
        state.revision()
    }

    #[test]
    fn only_the_complete_named_capability_enables_the_new_protocol() {
        let cap = json!({"contract":"forget_preview_v1","protocol_version":1,"preview":true,"confirm":true});
        assert!(supported(&cap));
        for field in ["contract", "protocol_version", "preview", "confirm"] {
            let mut partial = cap.clone();
            partial.as_object_mut().unwrap().remove(field);
            assert!(!supported(&partial));
        }
        assert!(!supported(&Value::Null));
    }

    #[test]
    fn original_source_needs_the_explicit_live_evidence_and_its_versioned_link() {
        let fixture: Value =
            serde_json::from_str(include_str!("../fixtures/memory-evidence-20261104.json"))
                .unwrap();
        let evidence = &fixture["records"][0]["response"];
        let owner = ForgetOwner {
            namespace: "real".into(),
            learner_id: evidence["memory"]["learner_id"].as_str().unwrap().into(),
            learner_epoch: 4,
        };
        let source = &evidence["sources"][0];
        let root = ForgetSelection::source(&owner, evidence, source)
            .unwrap()
            .root;
        assert_eq!(
            root.wire(),
            json!({"event_id":source["event_id"],"event_version":source["event_version"]})
        );
        let mut changed = evidence.clone();
        changed["source_links"][0]["event_version"] = json!(909);
        assert!(ForgetSelection::source(&owner, &changed, source).is_none());
        let mut unknown_source = source.clone();
        unknown_source["event_id"] = json!("same-text-other-source");
        assert!(ForgetSelection::source(&owner, evidence, &unknown_source).is_none());
        let mut other = owner.clone();
        other.namespace = "simulator".into();
        assert!(ForgetSelection::source(&other, evidence, source).is_none());
        assert!(ForgetSelection::source(&owner, evidence, &evidence["memory"]).is_none());
    }

    #[test]
    fn cancel_is_read_only_and_a_late_result_cannot_reopen_confirmation() {
        let mut state = state();
        assert!(state.confirm(0).is_none());
        let req = state.preview().unwrap();
        assert!(state.preview().is_none());
        assert!(state.cancel());
        assert!(!state.receive(&req, Ok((200, snapshot(&req, "previewed", "x")))));
        assert!(state.confirm(req.sequence).is_none());
    }

    #[test]
    fn confirmed_impact_is_server_reported_and_clicks_cannot_repeat_the_write() {
        let mut state = state();
        let revision = ready(&mut state, "opaque");
        let req = state.confirm(revision).unwrap();
        assert_eq!(req.path(), "/api/learners/l1/forget/confirm");
        assert_eq!(req.body()["preview_version"], "opaque");
        assert!(state.confirm(revision).is_none());
        assert!(!state.cancel());
        assert!(state.receive(&req, Ok((200, snapshot(&req, "applied", "opaque")))));
        let Phase::Applied(actual) = &state.phase else {
            panic!("applied receipt missing")
        };
        assert_eq!(
            (
                actual.impact.summaries,
                actual.impact.sources,
                actual.impact.derived,
                actual.impact.retained_shared_sources
            ),
            (1, 0, 2, 1)
        );
        assert!(!state.receive(&req, Ok((200, snapshot(&req, "applied", "opaque")))));
    }

    #[test]
    fn completed_receipt_survives_disconnect_and_reconnect_only_for_its_profile() {
        let mut state = state();
        let owner = owner();
        let selection = summary(&owner);
        let version = ready(&mut state, "applied-before-disconnect");
        let req = state.confirm(version).unwrap();
        let receipt = snapshot(&req, "applied", "applied-before-disconnect");
        assert!(state.receive(&req, Ok((200, receipt))));
        let confirmed = state.phase.clone();
        for enabled in [false, true] {
            state.bind(&selection, &owner, enabled);
            assert_eq!(state.phase, confirmed);
            assert!(state.preview().is_none());
            assert!(state.confirm(state.revision()).is_none());
        }
        let other = ForgetOwner {
            learner_id: "l2".into(),
            ..owner.clone()
        };
        state.bind(&selection, &other, true);
        state.bind(&selection, &owner, true);
        assert_eq!(state.phase, Phase::Inactive);
        assert!(state.preview().is_none());
    }

    #[test]
    fn stale_version_requires_new_preview_and_a_new_click() {
        let mut state = state();
        let old = ready(&mut state, "before-dependency-change");
        let apply = state.confirm(old).unwrap();
        assert!(state.receive(&apply, Ok((409, json!({"code":"preview_stale"})))));
        assert!(state.confirm(old).is_none());
        let new = ready(&mut state, "fresh-version");
        assert!(state.confirm(old).is_none());
        assert_eq!(
            state.confirm(new).unwrap().body()["preview_version"],
            "fresh-version"
        );
    }

    #[test]
    fn unknown_confirmation_can_be_inspected_but_never_resent_by_this_flow() {
        for response in [
            Err("lost".into()),
            Ok((500, Value::Null)),
            Ok((200, json!({"status":"applied"}))),
        ] {
            let mut state = state();
            let old = ready(&mut state, "v1");
            let req = state.confirm(old).unwrap();
            assert!(state.receive(&req, response));
            assert_eq!(state.phase, Phase::Unknown);
            assert!(state.confirm(state.revision()).is_none());
            let inspect = state.preview().unwrap();
            assert!(inspect.path().ends_with("/preview"));
            assert!(state.receive(
                &inspect,
                Ok((200, snapshot(&inspect, "previewed", "still-present")))
            ));
            assert!(matches!(state.phase, Phase::ReviewedAfterUnknown(_)));
            assert!(state.confirm(state.revision()).is_none());
        }
    }

    #[test]
    fn owner_aba_and_new_source_version_drop_old_packets_and_buttons() {
        let mut state = state();
        let old = ready(&mut state, "v1");
        let apply = state.confirm(old).unwrap();
        let other = ForgetOwner {
            learner_id: "l2".into(),
            ..owner()
        };
        state.bind(&summary(&owner()), &other, true);
        state.bind(&summary(&owner()), &owner(), true);
        assert!(!state.receive(&apply, Ok((200, snapshot(&apply, "applied", "v1")))));
        assert!(state.preview().is_none());
        assert!(state.confirm(old).is_none());
        let source = |version| ForgetSelection {
            owner: owner(),
            root: ForgetRoot::Source {
                event_id: "x".into(),
                event_version: version,
            },
        };
        state.bind(&source(1), &owner(), true);
        let read = state.preview().unwrap();
        state.bind(&source(2), &owner(), true);
        assert!(!state.receive(&read, Ok((200, snapshot(&read, "previewed", "old-source")))));
        let current = ready(&mut state, "second-source");
        assert!(state.confirm(old).is_none());
        let req = state.confirm(current).unwrap();
        assert_eq!(
            req.body()["root"],
            json!({"event_id":"x","event_version":2})
        );
    }

    #[test]
    fn mismatched_roots_identities_or_incomplete_counts_never_authorize_a_write() {
        for (field, value) in [
            ("namespace", json!("real")),
            ("learner_id", json!("else")),
            ("learner_epoch", json!(8)),
            ("root", json!({"memory_id":"B"})),
            ("operation", json!("withdraw_source")),
            ("impact", json!({"summaries":1})),
            ("preview_version", json!("")),
            ("status", json!("applied")),
        ] {
            let mut state = state();
            let req = state.preview().unwrap();
            let mut response = snapshot(&req, "previewed", "one");
            response[field] = value;
            assert!(state.receive(&req, Ok((200, response))));
            assert_eq!(state.phase, Phase::Unavailable, "{field}");
            assert!(state.confirm(state.revision()).is_none());
        }
    }

    #[test]
    fn changed_confirm_counts_or_token_do_not_establish_the_result() {
        for (field, replacement) in [
            ("preview_version", json!("unrelated")),
            (
                "impact",
                json!({
                    "summaries": 2, "sources": 0, "derived": 2, "retained_shared_sources": 1
                }),
            ),
        ] {
            let mut state = state();
            let click = ready(&mut state, "v");
            let req = state.confirm(click).unwrap();
            let mut reply = snapshot(&req, "applied", "v");
            reply[field] = replacement;
            assert!(state.receive(&req, Ok((200, reply))));
            assert_eq!(state.phase, Phase::Unknown);
            let inspect = state.preview().unwrap();
            assert!(state.receive(&inspect, Err("offline".to_owned())));
            assert_eq!(state.phase, Phase::Unknown);
            assert!(state.confirm(state.revision()).is_none());
        }
    }
}
