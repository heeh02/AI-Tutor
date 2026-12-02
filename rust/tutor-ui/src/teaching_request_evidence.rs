//! Read-only correlation between a verified submission receipt and Omni's fallback transport.
use crate::{forget_preview_state::ForgetOwner, submission_recovery::sha256};
use serde_json::Value;

/// Names and reasons shown to a parent come from the completed turn's receipt.
/// An older permission, a selected provider or a global last-request counter
/// cannot identify the author of an answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LastTeacher {
    name: (&'static str, &'static str),
    reason: Option<(&'static str, &'static str)>,
}

impl LastTeacher {
    pub(crate) fn displayed(session: &Value, owner: &ForgetOwner) -> Option<Self> {
        if !owner.valid() || session["namespace"] != owner.namespace
            || session["learner_id"] != owner.learner_id || session["session_id"] != owner.session_id
            || session["activity_id"] != owner.activity_id || session["generation"] != owner.generation {
            return None;
        }
        let turn = session["turns"].as_array()?.iter().rev().find(|turn| {
            turn["role"] == "assistant"
                && matches!(turn["status"].as_str(), Some("shown" | "speech_started" | "speech_completed" | "speech_interrupted"))
        })?;
        if turn["learner_id"] != owner.learner_id || turn["session_id"] != owner.session_id
            || turn["stream_phase"] != "completed" || turn["stream_final_validated"] != true
            || !turn["generation"].as_i64().is_some_and(|g| (0..=owner.generation).contains(&g)) {
            return None;
        }
        let route = &turn["teaching_route"];
        if route["primary"] != "qwen_omni" {
            return None;
        }
        match (route["provider"].as_str()?, route["reported_model"].as_str()?, route["origin"].as_str()?) {
            ("qwen_omni", "qwen2_5_omni", "local_application_sourced_recall")
                if route["reason"].is_null() && route["local_clarification"].is_null() =>
                Some(Self { name: ("本机学习记录核对", "Verified local activity records"), reason: None }),
            ("deepseek_v4_pro", "deepseek-v4-pro", "local_application_sourced_recall")
                if route["thinking"]=="thinking_high" && route["reason"].is_string() =>
                Some(Self { name: ("高级导师转接后由本机核对学习记录", "Local activity records checked after senior handoff"), reason: reason_label(route["reason"].as_str()?) }),
            ("qwen_omni", "qwen2_5_omni", "local_complete_json_validated_server_sentence_split")
                if route["reason"].is_null() && route["local_clarification"].is_null() =>
                Some(Self { name: ("Omni 本机导师", "Omni (on this device)"), reason: None }),
            ("qwen_omni", "qwen2_5_omni", "local_application_clarification")
                if route["local_clarification"].is_string() =>
                Some(Self { name: ("本机澄清提示", "Local clarification"), reason: reason_label(route["local_clarification"].as_str()?) }),
            ("deepseek_v4_pro", "deepseek-v4-pro", "server_segment_concatenation")
                if route["thinking"] == "thinking_high" && route["reason"].is_string() =>
                Some(Self { name: ("DeepSeek V4 Pro", "DeepSeek V4 Pro"), reason: reason_label(route["reason"].as_str()?) }),
            _ => None,
        }
    }

    pub(crate) fn name(self, english: bool) -> &'static str {
        if english { self.name.1 } else { self.name.0 }
    }

    pub(crate) fn reason(self, english: bool) -> Option<&'static str> {
        self.reason.map(|(zh, en)| if english { en } else { zh })
    }
}

fn reason_label(reason: &str) -> Option<(&'static str, &'static str)> {
    Some(match reason {
        "learner_requested_senior" => ("孩子主动请高级导师帮忙。", "Your child asked for the senior teacher."),
        "senior_followup_same_step" => ("孩子想继续了解高级导师刚讲的步骤。", "Your child asked about the senior teacher’s previous step."),
        "draft_missed_correction" => ("本机草稿遗漏了孩子刚做的纠正。", "The local draft missed your child’s correction."),
        "draft_repeated_answered_question" => ("本机草稿重复询问已经说明的细节。", "The local draft repeated a question your child had answered."),
        "draft_ignored_pause" => ("本机草稿仍在布置步骤，孩子已经要求暂停。", "The local draft continued the task after your child asked to pause."),
        "draft_exceeded_requested_help" => ("孩子只想要一个提示，本机草稿给了多个步骤。", "The local draft offered several steps when your child asked for one hint."),
        "activity_still_unclear" => ("前一次澄清后，活动细节仍不清楚。", "The activity was still unclear after a clarification."),
        "draft_promoted_plan_to_fact" => ("本机草稿把计划或猜想当成了已完成的事情。", "The local draft treated a plan or a guess as completed work."),
        "teaching_candidate_unavailable" => ("本机导师当时尚未就绪。", "The local teacher was unavailable."),
        "teaching_provider_failed" => ("本机导师此次生成遇到了错误。", "The local teacher encountered a generation error."),
        "teaching_invalid_output" => ("本机草稿未通过回复校验。", "The local draft failed reply validation."),
        _ => return None,
    })
}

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

    #[test]
    fn displayed_teacher_requires_this_sessions_last_shown_completed_reply_and_model() {
        let owner = original();
        let route = json!({"primary":"qwen_omni","provider":"deepseek_v4_pro","reported_model":"deepseek-v4-pro",
            "origin":"server_segment_concatenation","thinking":"thinking_high","reason":"draft_missed_correction"});
        let turn = json!({"role":"assistant","status":"shown","learner_id":owner.learner_id,"session_id":owner.session_id,
            "generation":owner.generation,"stream_phase":"completed","stream_final_validated":true,"teaching_route":route});
        let session = json!({"namespace":owner.namespace,"learner_id":owner.learner_id,"session_id":owner.session_id,
            "activity_id":owner.activity_id,"generation":owner.generation,"turns":[turn.clone()]});
        let last = LastTeacher::displayed(&session, &owner).unwrap();
        assert_eq!(last.name(true), "DeepSeek V4 Pro");
        assert_eq!(last.reason(false), Some("本机草稿遗漏了孩子刚做的纠正。"));

        for (field, value) in [("learner_id", json!("another_child")), ("session_id", json!("another_session")),
            ("stream_final_validated", json!(false)), ("stream_phase", json!("failed")), ("teaching_route", Value::Null)] {
            let mut invalid = session.clone();
            let mut newer = turn.clone();
            newer[field] = value;
            invalid["turns"].as_array_mut().unwrap().push(newer);
            assert!(LastTeacher::displayed(&invalid, &owner).is_none(), "{field}");
        }
        let mut mismatch = session.clone();
        mismatch["turns"][0]["teaching_route"]["reported_model"] = json!("deepseek-flash");
        assert!(LastTeacher::displayed(&mismatch, &owner).is_none());
        let mut clarification = session.clone();
        clarification["turns"][0]["teaching_route"] = json!({"primary":"qwen_omni","provider":"qwen_omni",
            "reported_model":"qwen2_5_omni","origin":"local_application_clarification","local_clarification":"draft_ignored_pause"});
        assert_eq!(LastTeacher::displayed(&clarification,&owner).unwrap().name(false),"本机澄清提示");
        let mut sourced=clarification.clone();
        sourced["turns"][0]["teaching_route"]["origin"]=json!("local_application_sourced_recall");
        sourced["turns"][0]["teaching_route"]["local_clarification"]=Value::Null;
        assert_eq!(LastTeacher::displayed(&sourced,&owner).unwrap().name(false),"本机学习记录核对");
        let mut unknown = session.clone();
        unknown["turns"][0]["teaching_route"]["reason"] = json!("UNTRUSTED_CONTENT");
        assert!(LastTeacher::displayed(&unknown,&owner).unwrap().reason(true).is_none());
    }
}
