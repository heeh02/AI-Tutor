//! Read-only correlation between a verified submission receipt and Omni's fallback transport.
use crate::{forget_preview_state::ForgetOwner, submission_recovery::sha256};
use serde_json::Value;

fn digest(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TeachingRequest {
    owner: ForgetOwner,
    id_hash: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Transport {
    Unverified,
    NotDispatched,
    DeliveryUnknown,
    HeadersReceived,
}

impl TeachingRequest {
    /// Called only after submission recovery has checked the original nonce, owner and payload digest.
    pub(crate) fn from_receipt(original: &ForgetOwner, receipt: &Value) -> Option<Self> {
        let generation = receipt["generation"].as_i64()?;
        if !original.valid()
            || receipt["schema_version"] != 2
            || receipt["kind"] != "turn"
            || receipt["status"] != "accepted"
            || receipt["original_generation"] != original.generation
            || !matches!(generation.checked_sub(original.generation), Some(1 | 2))
        {
            return None;
        }
        let rid = receipt["request_id"].as_str().filter(|rid| !rid.is_empty())?;
        Some(Self {
            owner: ForgetOwner { generation, ..original.clone() },
            id_hash: sha256(rid.as_bytes()),
        })
    }

    pub(crate) fn transport(
        &self,
        current: Option<&ForgetOwner>,
        permission: &Value,
        provider_request: &Value,
    ) -> Transport {
        if current != Some(&self.owner)
            || !crate::provider_evidence::verified_teaching_permission(permission)
        {
            return Transport::Unverified;
        }
        let Some(active) = permission["active_requests"].as_array() else {
            return Transport::Unverified;
        };
        let Some(last) = permission.get("last_request").filter(|v| v.is_null() || v.is_object()) else {
            return Transport::Unverified;
        };
        let mut matching = active.iter().chain(std::iter::once(last)).filter(|row| {
            row["request_id_sha256"] == self.id_hash && row["generation"] == self.owner.generation
        });
        let Some(row) = matching.next() else { return Transport::Unverified; };
        if matching.next().is_some() {
            // Snapshots from registration and retirement can overlap. Wait for the next poll.
            return Transport::Unverified;
        }
        let (Some(snapshot), Some(revision)) = (digest(&row["snapshot_id"]), row["permission_revision"].as_u64()) else {
            return Transport::Unverified;
        };
        // Provider metrics are a second, global last-request projection. Use its snapshot
        // only when it identifies this request. A current configuration revision can be newer
        // than the capture and has no bearing on a transport that has already occurred.
        if provider_request["request_id"].as_str().is_some_and(|rid| sha256(rid.as_bytes()) == self.id_hash)
            && (provider_request["generation"] != self.owner.generation
                || digest(&provider_request["context_snapshot_id"]) != Some(snapshot)
                || provider_request.get("permission_revision").is_some_and(|value| value.as_u64() != Some(revision)))
        {
            return Transport::Unverified;
        }
        match (
            row["fallback_transport"].as_str(),
            row["allowed_at_capture"].as_bool(),
            row["fallback_claimed"].as_bool(),
        ) {
            (Some("not_dispatched"), Some(true), Some(_))
            | (Some("not_dispatched"), Some(false), Some(false)) => Transport::NotDispatched,
            (Some("dispatched_delivery_unknown"), Some(true), Some(true)) => Transport::DeliveryUnknown,
            (Some("response_headers_received"), Some(true), Some(true)) => Transport::HeadersReceived,
            _ => Transport::Unverified,
        }
    }
}

impl Transport {
    pub(crate) fn label(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Unverified, true) => "Remote fallback transport for this request could not be verified.",
            (Self::Unverified, false) => "尚无法核实这次教学请求的远端回退传输情况。",
            (Self::NotDispatched, true) => "The workstation has not dispatched this request to DeepSeek Flash for fallback.",
            (Self::NotDispatched, false) => "截至本次核对，工作台尚未向 DeepSeek Flash 发出这次回退请求。",
            (Self::DeliveryUnknown, true) => "The workstation started sending this request to DeepSeek Flash. Whether the service received it is unknown.",
            (Self::DeliveryUnknown, false) => "工作台已开始向 DeepSeek Flash 发送本次请求。对端是否收到仍待核实。",
            (Self::HeadersReceived, true) => "The workstation received HTTP response headers from DeepSeek Flash for this request. Display and playback are recorded separately.",
            (Self::HeadersReceived, false) => "工作台已收到 DeepSeek Flash 对这次请求的 HTTP 响应头。文字显示与开始播放各有独立记录。",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn original() -> ForgetOwner {
        ForgetOwner { namespace: "simulator".into(), learner_id: "a".into(), learner_epoch: 1,
            session_id: "first-session".into(), activity_id: "story".into(), generation: 2 }
    }
    fn sample() -> (TeachingRequest, Value, Value) {
        let receipt = json!({"schema_version":2,"kind":"turn","status":"accepted",
            "request_id":"abc","original_generation":2,"generation":3});
        let req = TeachingRequest::from_receipt(&original(), &receipt).unwrap();
        let snapshot = "a".repeat(64);
        let proof = json!({"version":"teaching_fallback_permission_v1","purpose":"ordinary_teaching_omni_to_deepseek",
            "configuration_checked":true,"current_session":{"all_future_requests_in_session":false,"unexpired_request_grants":0},
            "active_requests":[],"last_request":{
                "request_id_sha256":"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "generation":3,"snapshot_id":snapshot,"permission_revision":4,"fallback_claimed":true,
                "allowed_at_capture":true,"fallback_transport":"dispatched_delivery_unknown"}});
        (req, proof, json!({"request_id":"abc","generation":3,"context_snapshot_id":snapshot,"permission_revision":4}))
    }
    #[test]
    fn transport_tracks_the_verified_request_even_after_its_permission_was_revoked() {
        let (req, mut p, metric) = sample();
        p["revision"] = json!(99);
        assert_eq!(req.transport(Some(&req.owner), &p, &metric), Transport::DeliveryUnknown);
        p["last_request"]["fallback_transport"] = json!("response_headers_received");
        assert_eq!(req.transport(Some(&req.owner), &p, &metric), Transport::HeadersReceived);
        let mut old = metric;
        old["request_id"] = json!("another");
        old["context_snapshot_id"] = json!("unrelated");
        let mut row = p["last_request"].take();
        row["fallback_claimed"] = json!(false);
        row["fallback_transport"] = json!("not_dispatched");
        p["active_requests"] = json!([row]);
        assert_eq!(req.transport(Some(&req.owner), &p, &old), Transport::NotDispatched);
    }
    #[test]
    fn unbound_rows_invalid_versions_and_conflicting_provider_snapshots_never_prove_transport() {
        let (req, p, metric) = sample();
        for (key, val) in [("request_id_sha256",json!(sha256(b"other"))),("generation",json!(5)),
            ("snapshot_id",Value::Null),("snapshot_id",json!("b".repeat(64))),
            ("permission_revision",Value::Null),("permission_revision",json!(9)),
            ("fallback_transport",json!("complete")),("allowed_at_capture",json!(false)),("fallback_claimed",json!(false))] {
            let mut bad = p.clone();
            bad["last_request"][key] = val;
            assert_eq!(req.transport(Some(&req.owner), &bad, &metric), Transport::Unverified, "{key}");
        }
        for key in ["generation","context_snapshot_id","permission_revision"] {
            let mut bad = metric.clone();
            bad[key] = Value::Null;
            assert_eq!(req.transport(Some(&req.owner), &p, &bad), Transport::Unverified);
        }
        for key in ["version","purpose","configuration_checked","current_session","active_requests","last_request"] {
            let mut bad = p.clone();
            bad.as_object_mut().unwrap().remove(key);
            assert_eq!(req.transport(Some(&req.owner), &bad, &metric), Transport::Unverified, "{key}");
        }
        let mut ambiguous = p.clone();
        ambiguous["active_requests"] = json!([p["last_request"]]);
        assert_eq!(req.transport(Some(&req.owner), &ambiguous, &metric), Transport::Unverified);
        for owner in [ForgetOwner { session_id: "next".into(), ..req.owner.clone() },
            ForgetOwner { learner_epoch: 2, ..req.owner.clone() },
            ForgetOwner { activity_id: "next".into(), ..req.owner.clone() }, original()] {
            assert_eq!(req.transport(Some(&owner), &p, &metric), Transport::Unverified);
        }
        assert_eq!(req.transport(None, &p, &metric), Transport::Unverified);
    }
}
