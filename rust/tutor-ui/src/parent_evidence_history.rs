//! E's parent-only page projects live source records from this learner's activities.
use super::super::{reference, render_attempts, valid_answer, words};
use crate::{companion_activity::ActivityKind, forget_preview_state::ForgetOwner};
use serde_json::{json, Value};
use std::collections::HashSet;
use yew::prelude::*;

fn present(value: &Value) -> bool {
    value.as_str().is_some_and(|text| !text.trim().is_empty())
}

fn record_matches(row: &Value, owner: &ForgetOwner) -> bool {
    let Some(key) = reference(row) else {
        return false;
    };
    if row["source_refs"] != json!([key])
        || row["synthetic"] != (owner.namespace == "simulator")
        || !matches!(
            row["source_type"].as_str(),
            Some("operator_confirmed" | "learner_report" | "simulated")
        )
        || (owner.namespace == "real" && row["source_type"] == "simulated")
        || !present(&row["recorded_at"])
        || !present(&row["activity_kind"])
        || !present(&row["activity_id"])
        || !present(&row["session_id"])
        || !row["text"].is_string()
        || row["assessment"]["status"] != "ungraded"
        || row["assessment"].get("grading_source") != Some(&Value::Null)
    {
        return false;
    }
    let Some(kind) = row["evidence_kind"].as_str() else {
        return false;
    };
    if row["interpretation_status"] == "verified_links" {
        let a = &row["answer"];
        let Some(question) = reference(&a["question"]) else {
            return false;
        };
        let Some(generation) = a["generation"].as_i64() else {
            return false;
        };
        // Historical generations are local to the historical session.
        let historical = ForgetOwner {
            session_id: row["session_id"].as_str().unwrap().into(),
            activity_id: row["activity_id"].as_str().unwrap().into(),
            generation,
            ..owner.clone()
        };
        let expected = match (a["revision_kind"].as_str(), a["support_level"].as_str()) {
            (Some("initial"), Some("unknown")) => "direct_answer",
            (Some("initial"), Some("hinted")) => "answer_with_displayed_hint",
            (Some("knowledge_revision"), Some("hinted")) => "answer_revised_after_displayed_hint",
            (Some("knowledge_revision"), Some("unknown")) => "revised_answer",
            (Some("transcript_correction"), Some("unknown")) => "transcript_correction",
            _ => return false,
        };
        return kind == expected
            && row["event_kind"] == "learner_answer"
            && row["support_level"] == a["support_level"]
            && row["text"] == a["answer_text"]
            && reference(a).as_ref() == Some(&key)
            && present(&a["question"]["text"])
            && valid_answer(a, &historical, &question);
    }
    if row.get("answer").is_some() || row["support_level"] != "unknown" {
        return false;
    }
    match (kind, row["event_kind"].as_str()) {
        ("answer_with_unavailable_context", Some("learner_answer")) => {
            row["interpretation_status"] == "dependency_unavailable"
        }
        ("legacy_answer", Some("learner_answer"))
        | ("historical_report", Some("legacy_report"))
        | ("source_correction", Some("correction"))
        | ("child_report", Some("learner_statement"))
        | ("observation_report", Some("observation")) => {
            row["interpretation_status"] == "source_record"
        }
        _ => false,
    }
}

fn group_matches(group: &Value, rows: &[Value]) -> bool {
    let Some(items) = group["source_refs"]
        .as_array()
        .filter(|r| r.len() >= 2 && r.len() <= rows.len())
    else {
        return false;
    };
    if group["evidence_kind"] != "repeated_observation_report"
        || group["same_reported_words"] != true
        || group["interpretation"] != "repeated_wording_only"
        || group["independent_observation"] != "unverified"
        || group["learning_trend"] != "unassessed"
    {
        return false;
    }
    let mut seen = HashSet::new();
    let mut times = HashSet::new();
    let mut basis = None;
    for item in items {
        let Some(key) = reference(item) else {
            return false;
        };
        let Some(row) = rows.iter().find(|r| reference(r).as_ref() == Some(&key)) else {
            return false;
        };
        if !seen.insert(key.to_string())
            || row["evidence_kind"] != "observation_report"
            || row["recorded_at"] != item["recorded_at"]
            || !present(&row["text"])
        {
            return false;
        }
        let current = (&row["session_id"], &row["text"]);
        if basis.is_some_and(|b| b != current) {
            return false;
        }
        basis = Some(current);
        times.insert(row["recorded_at"].as_str());
    }
    times.len() > 1
}

pub(super) fn page_matches(
    page: &Value,
    owner: &ForgetOwner,
    before: Option<i64>,
    limit: usize,
) -> bool {
    if !owner.valid()
        || page["schema_version"] != 2
        || page["identity"] != owner.wire()
        || page["groups_scope"] != "returned_page"
        || page["ability_assessment"] != "not_inferred"
        || page["help_evidence_gap"] != "unknown_does_not_mean_independent"
    {
        return false;
    }
    let Some(rows) = page["records"].as_array().filter(|r| r.len() <= limit) else {
        return false;
    };
    let mut seen = HashSet::new();
    if !rows.iter().all(|r| {
        record_matches(r, owner)
            && seen.insert((r["event_id"].as_str(), r["event_version"].as_i64()))
    }) {
        return false;
    }
    if !page["repeated_observation_groups"]
        .as_array()
        .is_some_and(|g| g.len() <= rows.len() / 2 && g.iter().all(|v| group_matches(v, rows)))
    {
        return false;
    }
    match page["has_more"].as_bool() {
        Some(true) => {
            rows.len() == limit
                && page["next_before"]
                    .as_i64()
                    .is_some_and(|n| n > 0 && n < before.unwrap_or(i64::MAX))
        }
        Some(false) => page.get("next_before") == Some(&Value::Null),
        None => false,
    }
}

pub(super) fn render(rows: &[Value], groups: &[Value], english: bool) -> Html {
    let t = |zh, en| if english { en } else { zh };
    html! {<>
        <ol class="parent-process-records">{for rows.iter().map(|r|{
            let label=match r["evidence_kind"].as_str(){
                Some("direct_answer")=>t("首次作答","First answer"),
                Some("answer_with_displayed_hint")=>t("关联了已显示提示的首次作答","First answer with a displayed hint"),
                Some("revised_answer")=>t("重新思考后的改答","Revised answer"),
                Some("answer_revised_after_displayed_hint")=>t("提示后改答","Revised answer after a displayed hint"),
                Some("transcript_correction")=>t("转写订正","Transcript correction"),
                Some("answer_with_unavailable_context")=>t("原答仍可核对，早先依据已失效","Original answer with unavailable earlier context"),
                Some("legacy_answer")=>t("历史作答","Historical answer"),
                Some("observation_report")=>t("观察记录","Reported observation"),
                Some("child_report")=>t("孩子的表述","Child’s own words"),
                Some("source_correction")=>t("对来源原文的订正","Correction to a source record"),
                _=>t("历史记录","Historical report"),
            };
            let activity=r["activity_kind"].as_str().and_then(ActivityKind::from_id).map(|kind|kind.metadata().title(english)).unwrap_or(t("以前的活动","Earlier activity"));
            let when=r["recorded_at"].as_str().unwrap_or("");
            html!{<li data-parent-evidence-kind={r["evidence_kind"].as_str().unwrap_or("").to_owned()}>
                <strong>{label}</strong><p><small>{activity}{" · "}<time>{when}</time>
                    {if r["synthetic"]==true {t(" · 模拟记录"," · Simulated record")}else{""}}</small></p>
                {if present(&r["text"]){words(&r["text"])}else{html!{<small>{t("这条记录没有可展示的逐字内容。","This record has no verbatim words to show.")}</small>}}}
                {if let Some(a)=r.get("answer"){html!{<details><summary>{t("查看题目、前答及提示依据","Show the question, previous answer and hint evidence")}</summary>
                    {words(&a["question"]["text"])}{render_attempts(&json!({"attempts":[a]}),english)}</details>}}
                else if r["event_kind"]=="learner_answer" {html!{<small>{t("帮助情况未知 · 未评分","Support unknown · Ungraded")}</small>}}else{Html::default()}}
            </li>}
        })}</ol>
        {for groups.iter().map(|group|{
            let n=group["source_refs"].as_array().map(Vec::len).unwrap_or_default();
            html!{<p>{if english {format!("On this page, {n} observation records from one activity used the same words at different times. Independent observation and learning progress are unverified.")}
                else{format!("本页同一活动有 {n} 条观察记录，在不同时间使用了相同措辞。这些记录尚不能确认是独立观察，也没有评估学习进展。")}}</p>}
        })}
    </>}
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner() -> ForgetOwner {
        ForgetOwner {
            namespace: "real".into(),
            learner_id: "child".into(),
            learner_epoch: 2,
            session_id: "current".into(),
            activity_id: "now".into(),
            generation: 1,
        }
    }
    fn observation(id: &str, time: &str) -> Value {
        json!({"event_id":id,"event_version":1,"session_id":"earlier","activity_id":"other","activity_kind":"story","recorded_at":time,"source_type":"operator_confirmed","event_kind":"observation","text":"  Again\n","support_level":"unknown","assessment":{"status":"ungraded","grading_source":null},"interpretation_status":"source_record","synthetic":false,"source_refs":[{"event_id":id,"event_version":1}],"evidence_kind":"observation_report"})
    }
    #[test]
    fn page_binds_scope_source_version_and_observation_groups_without_inference() {
        let o = owner();
        let a = observation("a", "2026-05-03T10:00:00Z");
        let b = observation("b", "2026-05-03T10:10:00Z");
        let group = json!({"evidence_kind":"repeated_observation_report","same_reported_words":true,"interpretation":"repeated_wording_only","independent_observation":"unverified","learning_trend":"unassessed","source_refs":[{"event_id":"a","event_version":1,"recorded_at":a["recorded_at"]},{"event_id":"b","event_version":1,"recorded_at":b["recorded_at"]}]});
        let page = json!({"schema_version":2,"identity":o.wire(),"records":[a,b],"repeated_observation_groups":[group],"groups_scope":"returned_page","ability_assessment":"not_inferred","help_evidence_gap":"unknown_does_not_mean_independent","has_more":false,"next_before":null});
        assert!(page_matches(&page, &o, None, 16));
        for (fields, val) in [
            (["identity", "learner_id"], json!("other")),
            (["records", "synthetic"], json!(true)),
            (["records", "text"], json!("different")),
            (["records", "session_id"], json!("foreign")),
            (["records", "support_level"], json!("independent")),
            (["groups", "learning_trend"], json!("improved")),
        ] {
            let mut bad = page.clone();
            match fields[0] {
                "records" => bad["records"][0][fields[1]] = val,
                "groups" => bad["repeated_observation_groups"][0][fields[1]] = val,
                _ => bad[fields[0]][fields[1]] = val,
            }
            assert!(!page_matches(&bad, &o, None, 16));
        }
    }
}
