//! An explicitly registered question has its own answer action and versioned history.
use crate::{api::request, forget_preview_state::ForgetOwner, motion_adapter::new_request_id};
use serde_json::{json, Value};
use std::{cell::Cell, rc::Rc};
use web_sys::{HtmlSelectElement, HtmlTextAreaElement};
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct Props {
    pub owner: ForgetOwner,
    pub teacher: bool,
    pub english: bool,
    pub writable: bool,
    pub refresh: u64,
    pub on_saved: Callback<()>,
}

#[derive(Clone, PartialEq)]
enum Operation {
    Read,
    Question(String),
    Answer {
        question: Value,
        text: String,
        request_id: String,
    },
}

pub enum Msg {
    Edit(String),
    Hint(String),
    Read,
    Save,
    Clear,
    Returned(u64, Result<(u16, Value), String>),
}

pub struct LearningQuestion {
    report: Value,
    draft: String,
    draft_for: Option<Value>,
    hint: Option<Value>,
    live: Rc<Cell<u64>>,
    pending: Option<Operation>,
    unknown: Option<Operation>,
    failed: bool,
}

fn reference(value: &Value) -> Option<Value> {
    let id = value["event_id"].as_str().filter(|id| !id.is_empty())?;
    let version = value["event_version"].as_i64().filter(|v| *v > 0)?;
    Some(json!({"event_id":id,"event_version":version}))
}

fn report_matches(report: &Value, owner: &ForgetOwner) -> bool {
    report["schema_version"] == 1
        && report["identity"] == owner.wire()
        && (report["question"].is_null() || reference(&report["question"]).is_some())
        && report["attempts"].is_array()
        && report["hints"].is_array()
        && report["can_answer"].is_boolean()
}

fn answer_request(
    report: &Value,
    owner: &ForgetOwner,
    text: &str,
    id: &str,
    hint: Option<&Value>,
) -> Option<Value> {
    if !report_matches(report, owner)
        || report["can_answer"] != true
        || text.trim().is_empty()
        || text.chars().count() > 4000
    {
        return None;
    }
    let question = reference(&report["question"])?;
    let attempts = report["attempts"].as_array()?;
    let revision = match attempts.last() {
        Some(last) => json!({"kind":"knowledge_revision","previous":reference(last)?}),
        None => json!({"kind":"initial"}),
    };
    if let Some(hint) = hint {
        if !report["hints"]
            .as_array()?
            .iter()
            .any(|item| item["receipt"] == *hint)
        {
            return None;
        }
    }
    Some(
        json!({"identity":owner.wire(),"request_id":id,"question":question,"text":text,
        "input":{"kind":"typed"},"revision":revision,"hint":hint}),
    )
}

impl LearningQuestion {
    fn binding(&self) -> Value {
        json!([
            reference(&self.report["question"]),
            self.report["latest_request_id"]
        ])
    }
    fn send(&mut self, ctx: &Context<Self>, operation: Operation, path: &'static str, body: Value) {
        let seq = self.live.get().wrapping_add(1);
        self.live.set(seq);
        self.pending = Some(operation);
        self.failed = false;
        let live = self.live.clone();
        ctx.link().send_future(async move {
            let result = if live.get() == seq {
                request(path, "POST", Some(body)).await
            } else {
                Err(String::new())
            };
            Msg::Returned(seq, result)
        });
    }
    fn read(&mut self, ctx: &Context<Self>) {
        self.send(
            ctx,
            Operation::Read,
            "/api/learning/questions/current",
            json!({"identity":ctx.props().owner.wire()}),
        );
    }
    fn clear(&mut self) {
        self.draft.clear();
        self.draft_for = None;
        self.hint = None;
        self.unknown = None;
        self.failed = false;
    }
}

impl Component for LearningQuestion {
    type Message = Msg;
    type Properties = Props;
    fn create(ctx: &Context<Self>) -> Self {
        let mut page = Self {
            report: Value::Null,
            draft: String::new(),
            draft_for: None,
            hint: None,
            live: Rc::default(),
            pending: None,
            unknown: None,
            failed: false,
        };
        page.read(ctx);
        page
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Props) -> bool {
        let p = ctx.props();
        if p.owner != old.owner {
            if let Some(op) = self.pending.take().filter(|op| *op != Operation::Read) {
                self.unknown = Some(op);
            }
            if p.owner.namespace != old.owner.namespace
                || p.owner.learner_id != old.owner.learner_id
                || p.owner.session_id != old.owner.session_id
                || p.owner.activity_id != old.owner.activity_id
            {
                self.clear();
            }
            self.report = Value::Null;
            self.hint = None;
            self.read(ctx);
        } else if p.refresh != old.refresh && self.pending.is_none() {
            self.read(ctx);
        }
        true
    }
    fn destroy(&mut self, _: &Context<Self>) {
        self.live.set(self.live.get().wrapping_add(1));
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        let p = ctx.props();
        match msg {
            Msg::Returned(seq, result) => {
                if seq != self.live.get() {
                    return false;
                }
                let Some(op) = self.pending.take() else {
                    return false;
                };
                if op == Operation::Read {
                    match result {
                        Ok((200, report)) if report_matches(&report, &p.owner) => {
                            if let Some(Operation::Answer { request_id, .. }) = &self.unknown {
                                if report["latest_request_id"] == request_id.as_str() {
                                    self.clear();
                                }
                            }
                            if self.hint.as_ref().is_some_and(|chosen| {
                                !report["hints"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .any(|h| h["receipt"] == *chosen)
                            }) {
                                self.hint = None;
                            }
                            self.report = report;
                        }
                        _ => {
                            self.report = Value::Null;
                            self.failed = true;
                        }
                    }
                    return true;
                }
                let accepted = match &result {
                    Ok((200, r)) if reference(r).is_some() => match &op {
                        Operation::Question(text) => r["text"] == text.as_str(),
                        Operation::Answer { question, text, .. } => {
                            r["namespace"] == p.owner.namespace
                                && r["learner_id"] == p.owner.learner_id
                                && r["session_id"] == p.owner.session_id
                                && r["activity_id"] == p.owner.activity_id
                                && r["generation"] == p.owner.generation
                                && r["learner_epoch"] == p.owner.learner_epoch
                                && r["answer_text"] == text.as_str()
                                && reference(&r["question"]).as_ref() == Some(question)
                                && r["assessment"] == "ungraded"
                        }
                        Operation::Read => false,
                    },
                    _ => false,
                };
                if accepted {
                    self.clear();
                    self.read(ctx);
                    p.on_saved.emit(());
                } else if matches!(result, Ok((400..=499, _))) {
                    self.failed = true;
                    self.report = Value::Null;
                } else {
                    self.unknown = Some(op);
                }
            }
            Msg::Read if self.pending.is_none() => self.read(ctx),
            Msg::Clear if self.pending.is_none() => self.clear(),
            Msg::Hint(index) if self.pending.is_none() && self.unknown.is_none() => {
                self.hint = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.report["hints"].get(i))
                    .map(|h| h["receipt"].clone());
            }
            Msg::Edit(text) if self.pending.is_none() && self.unknown.is_none() => {
                if self.draft.is_empty() {
                    self.draft_for = Some(self.binding());
                }
                self.draft = text;
            }
            Msg::Save
                if self.pending.is_none()
                    && self.unknown.is_none()
                    && p.writable
                    && report_matches(&self.report, &p.owner)
                    && !self.draft.trim().is_empty()
                    && self.draft.chars().count() <= 4000 =>
            {
                if p.teacher {
                    self.send(
                        ctx,
                        Operation::Question(self.draft.clone()),
                        "/api/learning/questions",
                        json!({"identity":p.owner.wire(),"text":self.draft}),
                    );
                } else {
                    if self.draft_for != Some(self.binding()) {
                        return false;
                    }
                    let Some(id) = new_request_id() else {
                        self.failed = true;
                        return true;
                    };
                    let Some(body) = answer_request(
                        &self.report,
                        &p.owner,
                        &self.draft,
                        &id,
                        self.hint.as_ref(),
                    ) else {
                        return false;
                    };
                    self.send(
                        ctx,
                        Operation::Answer {
                            question: body["question"].clone(),
                            text: self.draft.clone(),
                            request_id: id,
                        },
                        "/api/learning/answers",
                        body,
                    );
                }
            }
            _ => return false,
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let t = |zh, en| if p.english { en } else { zh };
        let question = self.report["question"]["text"].as_str();
        if !p.teacher
            && question.is_none()
            && !self.failed
            && self.unknown.is_none()
            && self.draft.is_empty()
        {
            return Html::default();
        }
        let pending = self.pending.is_some();
        let old_draft =
            !p.teacher && !self.draft.is_empty() && self.draft_for != Some(self.binding());
        let blocked = pending
            || !p.writable
            || self.unknown.is_some()
            || self.report.is_null()
            || old_draft
            || (!p.teacher && self.report["can_answer"] != true);
        let attempts = self.report["attempts"].as_array().into_iter().flatten();
        let revised = self.report["latest_request_id"].is_string();
        html! {<section class="learning-question panel">
            <h3>{if p.teacher {t("设置当前活动的练习题","Set a question for this activity")}else{t("当前练习题","Current question")}}</h3>
            {question.map(|q|html!{<blockquote>{q}</blockquote>}).unwrap_or_default()}
            {for attempts.map(|a|html!{<p><strong>{if a["revision_kind"]=="initial"{t("首次作答","First answer")}else{t("改答","Revised answer")}}</strong>{" · "}{a["answer_text"].as_str().unwrap_or("")}{" · "}{if a["support_level"]=="hinted"{t("有已显示提示","Hint displayed")}else{t("帮助情况未知","Support unknown")}}{" · "}{t("未评分","Ungraded")}</p>})}
            {if self.report["has_older"]==true {html!{<p>{t("显示最近 32 次作答。","Showing the latest 32 attempts.")}</p>}} else {Html::default()}}
            {if self.report["unavailable_attempts"].as_u64().unwrap_or(0)>0 {html!{<p>{t("部分作答的来源已变更。","Some answers have changed sources.")}</p>}} else {Html::default()}}
            {if !p.teacher && !self.report["hints"].as_array().map_or(true,Vec::is_empty) { html!{
                <label>{t("关联已显示的提示","Link a displayed hint")}<select disabled={blocked} onchange={ctx.link().callback(|e:Event|Msg::Hint(e.target_unchecked_into::<HtmlSelectElement>().value()))}>
                    <option value="" selected={self.hint.is_none()}>{t("不关联提示","No hint selected")}</option>
                    {for self.report["hints"].as_array().into_iter().flatten().enumerate().map(|(i,h)|html!{
                        <option value={i.to_string()} selected={self.hint.as_ref()==Some(&h["receipt"])}>{h["text"].as_str().unwrap_or("")}</option>})}
                </select></label>}}else{Html::default()}}
            <label class="field-label">{if p.teacher {t("新题目","New question")}else{t("我的答案","My answer")}}
                <textarea value={self.draft.clone()} maxlength="4000" disabled={blocked}
                    oninput={ctx.link().callback(|e:InputEvent|Msg::Edit(e.target_unchecked_into::<HtmlTextAreaElement>().value()))}/>
            </label>
            <button class="secondary" type="button" disabled={blocked||self.draft.trim().is_empty()} onclick={ctx.link().callback(|_|Msg::Save)}>{
                if p.teacher {t("发布题目","Set question")}else if revised {t("提交改答","Submit revised answer")}else{t("提交答案","Submit answer")}}</button>
            <button class="text-button" type="button" disabled={pending} onclick={ctx.link().callback(|_|Msg::Read)}>{t("核对当前记录与提示","Check current record and hints")}</button>
            {if self.unknown.is_some()||old_draft||self.failed {html!{<p role="status">{if self.unknown.is_some(){t("提交结果待核对，草稿已保留。","Submission unverified. Your draft is saved here.")}else if old_draft{t("题目或上次作答已变化，请核对原稿。","The question or previous answer changed. Review your draft.")}else{t("未能核对本次操作，请重新读取记录。","Could not verify this operation. Reload the record.")}}</p>}} else {Html::default()}}
            {if !self.draft.is_empty() && (self.unknown.is_some() || old_draft) {html!{<button type="button" class="text-button" disabled={pending} onclick={ctx.link().callback(|_|Msg::Clear)}>{t("放弃此稿，填写新稿","Discard this draft and write again")}</button>}}else{Html::default()}}
        </section>}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answer_requires_exact_question_previous_and_selected_display_receipt() {
        let owner = ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "l".into(),
            session_id: "s".into(),
            activity_id: "a".into(),
            generation: 4,
            learner_epoch: 1,
        };
        let hint = json!({"turn_id":"t","generation":3,"sequence":0});
        let mut report = json!({"schema_version":1,"identity":owner.wire(),"can_answer":true,
            "question":{"event_id":"q","event_version":1},"attempts":[],
            "hints":[{"receipt":hint,"text":"先通分"}]});
        let answer = answer_request(&report, &owner, "  2/5\n", "req-1", None).unwrap();
        assert_eq!(answer["text"], "  2/5\n");
        assert_eq!(answer["revision"], json!({"kind":"initial"}));
        assert!(answer["hint"].is_null());
        report["attempts"] = json!([{"event_id":"previous","event_version":2}]);
        let revision = answer_request(&report, &owner, "5/6", "req-2", Some(&hint)).unwrap();
        assert_eq!(
            revision["revision"],
            json!({"kind":"knowledge_revision","previous":{"event_id":"previous","event_version":2}})
        );
        assert_eq!(revision["hint"], hint);
        assert!(answer_request(
            &report,
            &owner,
            "5/6",
            "r",
            Some(&json!({"turn_id":"t","generation":3,"sequence":1}))
        )
        .is_none());
        report["identity"]["session_id"] = json!("other");
        assert!(answer_request(&report, &owner, "5/6", "r", None).is_none());
        report["identity"] = owner.wire();
        report["can_answer"] = json!(false);
        assert!(answer_request(&report, &owner, "5/6", "r", None).is_none());
    }
}
