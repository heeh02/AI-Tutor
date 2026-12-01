//! Historical versions are opened explicitly, with their own read-only request.
#[path = "parent_evidence_history.rs"]
mod parent_evidence;

use super::{reference, render_attempts, report_matches, words};
use crate::{api::request, forget_preview_state::ForgetOwner};
use serde_json::{json, Value};
use std::collections::HashSet;
use yew::prelude::*;

pub(super) fn available(capabilities: &Value) -> bool {
    let cap = &capabilities["question_lifecycle"];
    cap["available"] == true && cap["contract_version"] == "question_lifecycle_v2"
}

#[derive(Properties, PartialEq)]
pub(super) struct HistoryProps {
    pub owner: ForgetOwner,
    pub english: bool,
    pub refresh: u64,
    pub invalidation: u64,
    #[prop_or_default]
    pub cross_activity: bool,
}

pub(super) enum Msg {
    Open,
    Next,
    Previous,
    Close,
    Detail(Value),
    Page(u64, Option<i64>, Result<(u16, Value), String>),
    Record(u64, Value, Result<(u16, Value), String>),
}

#[derive(Default)]
pub(super) struct QuestionHistory {
    open: bool,
    busy: bool,
    error: bool,
    revision: u64,
    questions: Vec<Value>,
    observation_groups: Vec<Value>,
    before: Option<i64>,
    preceding_pages: Vec<Option<i64>>,
    selected: Option<Value>,
    next: Option<i64>,
    detail: Option<Value>,
}

const PAGE_LIMIT: usize = 16;
fn page_matches(v: &Value, owner: &ForgetOwner, before: Option<i64>) -> bool {
    if v["schema_version"] != 2 || v["identity"] != owner.wire() {
        return false;
    }
    let Some(rows) = v["questions"].as_array().filter(|r| r.len() <= PAGE_LIMIT) else {
        return false;
    };
    let mut last = before.unwrap_or(i64::MAX);
    let mut seen = HashSet::new();
    for q in rows {
        let Some(sequence) = q["history_id"].as_i64().filter(|n| *n > 0 && *n < last) else {
            return false;
        };
        let Some(reference) = reference(q) else {
            return false;
        };
        if !seen.insert(reference.to_string())
            || !q["text"]
                .as_str()
                .is_some_and(|s| !s.trim().is_empty() && s.chars().count() <= 4000)
            || !matches!(q["status"].as_str(), Some("open" | "closed" | "replaced"))
            || !q["published_generation"]
                .as_i64()
                .is_some_and(|g| g >= 0 && g <= owner.generation)
        {
            return false;
        }
        last = sequence;
    }
    v.get("next_before")
        .is_some_and(|n| n.is_null() || (rows.len() == PAGE_LIMIT && n.as_i64() == Some(last)))
}

fn detail_matches(report: &Value, owner: &ForgetOwner, expected: &Value) -> bool {
    if report["schema_version"] != 2
        || report["identity"] != owner.wire()
        || reference(&report["question"]).as_ref() != Some(expected)
    {
        return false;
    }
    match report["lifecycle"]["status"].as_str() {
        Some("open") => {}
        Some("closed" | "replaced")
            if report["can_answer"] == false
                && report["hints"].as_array().is_some_and(Vec::is_empty) => {}
        _ => return false,
    }
    // A closed question has no currently writable request or hint slot.
    let mut history = report.clone();
    history["schema_version"] = json!(1);
    if history.get("latest_request_id").is_none() {
        history["latest_request_id"] = Value::Null;
    }
    if !report_matches(&history, owner) {
        return false;
    }
    let mut seen = history["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(reference)
        .map(|r| r.to_string())
        .collect::<HashSet<_>>();
    report["originals_without_context"]
        .as_array()
        .is_some_and(|records| {
            records.len() <= 32
                && records.iter().all(|r| {
                    reference(r).is_some_and(|key| seen.insert(key.to_string()))
                        && r["turn_id"].as_str().is_some_and(|s| !s.is_empty())
                        && r["answer_text"]
                            .as_str()
                            .is_some_and(|s| !s.trim().is_empty())
                        && r["context_status"] == "unavailable"
                        && r["support_level"] == "unknown"
                        && r["assessment"] == "ungraded"
                })
        })
}

impl QuestionHistory {
    fn reset(&mut self) {
        *self = Self {
            revision: self.revision.wrapping_add(1),
            ..Self::default()
        };
    }
    fn clear_page(&mut self) {
        self.questions.clear();
        self.observation_groups.clear();
        self.detail = None;
        self.next = None;
    }

    fn invalidate(&mut self) {
        self.clear_page();
        self.busy = false;
        self.revision = self.revision.wrapping_add(1);
    }

    fn begin_read(&mut self) -> Option<u64> {
        if !self.open || self.busy {
            return None;
        }
        self.busy = true;
        self.error = false;
        self.revision = self.revision.wrapping_add(1);
        Some(self.revision)
    }

    fn finish_read(&mut self, revision: u64) -> bool {
        if !self.open || !self.busy || self.revision != revision {
            return false;
        }
        self.busy = false;
        true
    }

    fn accept_page(&mut self, page: &Value) -> Option<Value> {
        self.questions = page["questions"].as_array()?.clone();
        self.next = page["next_before"].as_i64();
        if self.selected.as_ref().is_some_and(|key| {
            !self
                .questions
                .iter()
                .any(|q| reference(q).as_ref() == Some(key))
        }) {
            self.selected = None;
            self.detail = None;
        }
        self.selected.clone()
    }

    fn load(&mut self, ctx: &Context<Self>, cursor: Option<i64>) {
        let Some(seq) = self.begin_read() else { return };
        self.before = cursor;
        let body = json!({"schema_version":2,"identity":ctx.props().owner.wire(),"before":cursor,"limit":PAGE_LIMIT});
        let path = if ctx.props().cross_activity {
            "/api/learning/evidence"
        } else {
            "/api/learning/questions/history"
        };
        ctx.link().send_future(async move {
            Msg::Page(seq, cursor, request(path, "POST", Some(body)).await)
        });
    }

    fn read_detail(&mut self, ctx: &Context<Self>, reference: Value) {
        let Some(seq) = self.begin_read() else { return };
        if self.selected.as_ref() != Some(&reference) {
            self.detail = None;
        }
        self.selected = Some(reference.clone());
        let body =
            json!({"schema_version":2,"identity":ctx.props().owner.wire(),"question":reference});
        ctx.link().send_future(async move {
            Msg::Record(
                seq,
                reference,
                request("/api/learning/questions/detail", "POST", Some(body)).await,
            )
        });
    }
}
impl Component for QuestionHistory {
    type Message = Msg;
    type Properties = HistoryProps;
    fn create(_: &Context<Self>) -> Self {
        Self::default()
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &HistoryProps) -> bool {
        if old.owner != ctx.props().owner || old.cross_activity != ctx.props().cross_activity {
            self.reset();
        } else if self.open && old.invalidation != ctx.props().invalidation {
            self.invalidate();
            self.load(ctx, self.before);
        } else if self.open && old.refresh != ctx.props().refresh {
            self.load(ctx, self.before);
        }
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Close => self.reset(),
            Msg::Open if !self.busy => {
                self.reset();
                self.open = true;
                self.load(ctx, None);
            }
            Msg::Next if self.open && !self.busy => {
                let Some(cursor) = self.next else {
                    return false;
                };
                self.preceding_pages.push(self.before);
                self.selected = None;
                self.clear_page();
                self.load(ctx, Some(cursor));
            }
            Msg::Previous if self.open && !self.busy => {
                let Some(before) = self.preceding_pages.pop() else {
                    return false;
                };
                self.selected = None;
                self.clear_page();
                self.load(ctx, before);
            }
            Msg::Detail(reference) if self.open && !self.busy && !ctx.props().cross_activity => {
                if !self
                    .questions
                    .iter()
                    .any(|q| super::reference(q).as_ref() == Some(&reference))
                {
                    return false;
                }
                self.read_detail(ctx, reference);
            }
            Msg::Page(seq, cursor, result) if self.finish_read(seq) => {
                let Ok((200, page)) = result else {
                    self.clear_page();
                    self.error = true;
                    return true;
                };
                if ctx.props().cross_activity {
                    if !parent_evidence::page_matches(&page, &ctx.props().owner, cursor, PAGE_LIMIT)
                    {
                        self.clear_page();
                        self.error = true;
                        return true;
                    }
                    self.questions = page["records"].as_array().unwrap().clone();
                    self.observation_groups = page["repeated_observation_groups"]
                        .as_array()
                        .unwrap()
                        .clone();
                    self.next = page["next_before"].as_i64();
                    return true;
                }
                if !page_matches(&page, &ctx.props().owner, cursor) {
                    self.clear_page();
                    self.error = true;
                    return true;
                }
                if let Some(selected) = self.accept_page(&page) {
                    self.read_detail(ctx, selected);
                }
            }
            Msg::Record(seq, expected, result) if self.finish_read(seq) => match result {
                Ok((200, report)) if detail_matches(&report, &ctx.props().owner, &expected) => {
                    self.detail = Some(report)
                }
                _ => {
                    self.clear_page();
                    self.error = true;
                }
            },
            _ => return false,
        };
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let en = ctx.props().english;
        let t = |zh, en_text| if en { en_text } else { zh };
        let open = self.open;
        let across = ctx.props().cross_activity;
        let title = if across {
            t("跨活动的学习过程记录", "Learning records across activities")
        } else {
            t("历史题目（只读）", "Past questions (read only)")
        };
        html! {<section class="question-history">
            <button type="button" class="text-button" data-question-history={(!across).then_some("")} data-parent-evidence={across.then_some("")} aria-expanded={open.to_string()} onclick={ctx.link().callback(move |_|if open {Msg::Close}else{Msg::Open})}>{
                match (across,open) {
                    (true,false)=>t("查看跨活动学习记录","View learning records across activities"),
                    (true,true)=>t("收起跨活动记录","Close records across activities"),
                    (false,false)=>t("查看历史题目","View past questions"), (false,true)=>t("收起历史题目","Close past questions"),
                }}</button>
            {if open {html!{<>
                <h4>{title}</h4>
                {if self.busy{html!{<p role="status">{t("正在读取记录…","Loading records…")}</p>}}else{Html::default()}}
                {if self.error{html!{<p role="status">{t("暂时无法核对这份记录。","This record could not be verified.")}<button type="button" class="text-button" onclick={ctx.link().callback(|_|Msg::Open)}>{t("重新读取记录","Reload records")}</button></p>}}else{Html::default()}}
                {if !self.busy && !self.error && self.questions.is_empty(){html!{<p>{if across{t("这个档案暂时没有可核对的过程记录。","No verified learning records are available for this child.")}else{t("这个活动还没有可核对的历史题目。","No past question is available for this activity.")}}</p>}}else{Html::default()}}
                {if across { parent_evidence::render(&self.questions,&self.observation_groups,en) } else {html!{<ol>{for self.questions.iter().enumerate().map(|(i,q)|{let r=reference(q).unwrap();html!{<li><button type="button" class="text-button" data-question-history-item="" disabled={self.busy} onclick={ctx.link().callback(move |_|Msg::Detail(r.clone()))}>{format!("{} · ",i+1)}{q["text"].as_str().unwrap_or("")}</button></li>}})}</ol>}}}
                {if !self.preceding_pages.is_empty(){html!{<button type="button" disabled={self.busy} onclick={ctx.link().callback(|_|Msg::Previous)}>{t("上一页","Previous page")}</button>}}else{Html::default()}}
                {if self.next.is_some(){html!{<button type="button" disabled={self.busy} onclick={ctx.link().callback(|_|Msg::Next)}>{t("下一页","Next page")}</button>}}else{Html::default()}}
                {self.detail.as_ref().map(|report|html!{<article data-question-history-detail=""><h5>{t("所选题目的记录","Selected question record")}</h5>{words(&report["question"]["text"])}{render_attempts(report,en)}</article>}).unwrap_or_default()}
            </>}}else{Html::default()}}
        </section>}
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_page_and_detail_reads_survive_polling_but_never_a_verified_withdrawal() {
        let row = json!({"event_id":"a","event_version":2,"text":"Old question"});
        let mut history = QuestionHistory {
            open: true,
            questions: vec![row.clone()],
            observation_groups: vec![json!({"text":"Old evidence"})],
            detail: Some(json!({"question":row})),
            ..Default::default()
        };
        let page = history.begin_read().unwrap();
        assert_eq!(history.begin_read(), None);
        assert_eq!(history.questions, vec![row.clone()]);
        assert!(history.detail.is_some());
        assert!(history.finish_read(page));
        let detail = history.begin_read().unwrap();
        assert_eq!(history.begin_read(), None);
        assert!(history.finish_read(detail));

        let prior = history.begin_read().unwrap();
        history.invalidate();
        let fresh = history.begin_read().unwrap();
        assert!(history.questions.is_empty() && history.observation_groups.is_empty());
        assert!(history.detail.is_none());
        assert!(!history.finish_read(prior));
        assert!(history.finish_read(fresh));
    }

    #[test]
    fn refreshing_a_page_retires_removed_text_and_keeps_only_the_exact_surviving_selection() {
        let selected = json!({"event_id":"a","event_version":2});
        let row = json!({"event_id":"a","event_version":2,"text":"Withdrawn words"});
        let mut history = QuestionHistory {
            selected: Some(selected.clone()),
            questions: vec![row.clone()],
            detail: Some(json!({"question":row})),
            ..Default::default()
        };
        history.clear_page();
        assert!(history.questions.is_empty() && history.detail.is_none());
        assert_eq!(
            history.accept_page(&json!({"questions":[row],"next_before":null})),
            Some(selected)
        );
        history.detail = Some(json!({"question":row}));
        assert_eq!(history.accept_page(&json!({"questions":[{"event_id":"a","event_version":3,"text":"replacement"}],"next_before":null})), None);
        assert!(history.detail.is_none());
        assert!(history
            .questions
            .iter()
            .all(|r| r["text"] != "Withdrawn words"));
    }

    #[test]
    fn pages_bind_the_versions_and_limit_to_a_strictly_descending_cursor() {
        let owner = ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "l".into(),
            session_id: "s".into(),
            activity_id: "a".into(),
            learner_epoch: 0,
            generation: 1,
        };
        let mut page = json!({"schema_version":2,"identity":owner.wire(),"next_before":null,"questions":[{"event_id":"q","event_version":2,"history_id":19,"status":"replaced","published_generation":1,"text":"Same?"}]});
        assert!(page_matches(&page, &owner, Some(20)));
        assert!(!page_matches(&page, &owner, Some(19)));
        page["next_before"] = json!("20");
        assert!(!page_matches(&page, &owner, None));
        page["next_before"] = Value::Null;
        page["questions"][0]["event_version"] = json!(0);
        assert!(!page_matches(&page, &owner, None));
        page["questions"] = json!([]);
        page["identity"]["activity_id"] = json!("other");
        assert!(!page_matches(&page, &owner, None));
    }
}
