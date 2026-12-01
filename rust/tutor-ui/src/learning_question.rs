//! Explicitly authored questions keep the child's original words and the source of each revision.
#[path = "question_history.rs"]
mod history;
#[path = "question_voice.rs"]
mod voice;
pub use voice::{
    question_voice_supported, AnswerVoice, AnswerVoiceAction, QuestionCapture, QuestionRecording,
};

use crate::{
    api::request,
    forget_preview_state::ForgetOwner,
    submission_recovery::{self, Attempt, Recovery, RecoveryError, Status},
};
use serde_json::{json, Value};
use std::{cell::Cell, rc::Rc};
use web_sys::{HtmlElement, HtmlSelectElement, HtmlTextAreaElement};
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct Props {
    pub owner: ForgetOwner,
    pub teacher: bool,
    pub english: bool,
    pub writable: bool,
    pub refresh: u64,
    #[prop_or_default]
    pub invalidation: u64,
    pub on_saved: Callback<()>,
    #[prop_or_default]
    pub on_evidence_revoked: Callback<ForgetOwner>,
    #[prop_or(false)]
    pub read_only: bool,
    #[prop_or(true)]
    pub online: bool,
    #[prop_or_default]
    pub capabilities: Value,
    #[prop_or_default]
    pub voice: AnswerVoice,
    #[prop_or(true)]
    pub voice_ready: bool,
    #[prop_or_default]
    pub on_voice: Callback<AnswerVoiceAction>,
}

impl Props {
    fn notify_verified_revocation(&self, previous: Option<Status>, current: Option<Status>) {
        if previous != Some(Status::Revoked) && current == Some(Status::Revoked) {
            self.on_evidence_revoked.emit(self.owner.clone());
        }
    }
}

pub(crate) fn parent_evidence_history(
    owner: &ForgetOwner,
    english: bool,
    refresh: u64,
    invalidation: u64,
    capabilities: &Value,
) -> Html {
    let cap = &capabilities["learning_evidence"];
    if cap["available"] != true || cap["contract_version"] != "learning_evidence_v2" {
        return Html::default();
    }
    html! {<history::QuestionHistory owner={owner.clone()} english={english} refresh={refresh} invalidation={invalidation} cross_activity={true}/>}
}

enum Operation {
    Read,
    Question(Value),
    Check(Value),
    Answer {
        body: Value,
        attempt: Attempt,
        invalidation: u64,
    },
    Status(Attempt),
}

pub enum Msg {
    Edit(String),
    EditVoice(String, String),
    Hint(String),
    Revision(bool),
    Read,
    Recover,
    Save,
    Clear,
    CloseQuestion(Value),
    StartVoice,
    StopVoice(QuestionCapture),
    CancelVoice(QuestionCapture),
    Rechecked(Attempt, Result<(u16, Value), String>),
    Returned(u64, Result<(u16, Value), String>),
}

struct PendingAnswer {
    body: Value,
    negotiated: bool,
    editor_binding: Value,
    capture_id: Option<String>,
}
impl PendingAnswer {
    fn matches_receipt(&self, owner: &ForgetOwner, nonce: Option<&str>) -> bool {
        let Some(generation) = self.body["identity"]["generation"]
            .as_i64()
            .filter(|g| *g >= 0 && *g <= owner.generation)
        else {
            return false;
        };
        let mut original = owner.wire();
        original["generation"] = json!(generation);
        nonce.is_some()
            && self.body["request_id"].as_str() == nonce
            && self.body["identity"] == original
    }
    fn owns_typed_draft(&self, draft: &str, editor_binding: Option<&Value>) -> bool {
        self.body["input"]["kind"] == "typed"
            && self.body["text"] == draft
            && editor_binding == Some(&self.editor_binding)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AnswerRefusal {
    RecheckDraft,
    RetireTicket,
}

fn first_refusal(body: &Value, v2: bool, status: u16, error: &Value) -> Option<AnswerRefusal> {
    let voice = body["input"]["kind"] == "confirmed_transcript";
    if status == 409 {
        let code = error["code"].as_str()?;
        let versioned = error == &json!({"schema_version":2,"code":code});
        if v2 && versioned {
            // The Store resolves any existing matching nonce before checking
            // the open question, recording digest and live recorder.
            return match code {
                "recording_in_progress" => Some(AnswerRefusal::RecheckDraft),
                "question_not_current" if !voice => Some(AnswerRefusal::RecheckDraft),
                "question_not_current"
                | "recording_receipt_unavailable"
                | "recording_receipt_used"
                    if voice =>
                {
                    Some(AnswerRefusal::RetireTicket)
                }
                _ => None,
            };
        }
        if !v2
            && body["contract_version"] == "voice_answer_v1"
            && (versioned
                || error == &json!({"code":code,"detail":code})
                || error == &json!({"code":code}))
            && matches!(
                code,
                "voice_answer_identity_stale"
                    | "voice_answer_question_stale"
                    | "voice_answer_ticket_stale"
            )
        {
            return Some(AnswerRefusal::RetireTicket);
        }
        return None;
    }
    let detail = error["detail"].as_str()?;
    let rejected = match (status, detail) {
        (403, "仅允许本机工作台访问") | (401, "请使用 Start AI Tutor 启动器打开工作台") => {
            true
        }
        (400, "voice_answer_text_invalid" | "voice_answer_nonce_invalid") => {
            !v2 && body["contract_version"] == "voice_answer_v1"
        }
        _ => false,
    };
    (rejected && error == &json!({"detail":detail})).then_some(AnswerRefusal::RecheckDraft)
}

pub struct LearningQuestion {
    report: Value,
    draft: String,
    draft_for: Option<Value>,
    hint: Option<Value>,
    correction: bool,
    voice_edit: Option<(String, String)>,
    capture_id: Option<String>,
    live: Rc<Cell<u64>>,
    pending: Option<Operation>,
    unknown_question: bool,
    uncertain_answer: Option<PendingAnswer>,
    voice_rejected: bool,
    recovery: Recovery,
    recovery_error: Option<RecoveryError>,
    failed: bool,
    notice: Option<Status>,
    focus: NodeRef,
    focus_after_read: bool,
    refresh_queued: bool,
}

fn reference(value: &Value) -> Option<Value> {
    let id = value["event_id"]
        .as_str()
        .filter(|id| !id.trim().is_empty())?;
    let version = value["event_version"].as_i64().filter(|v| *v > 0)?;
    Some(json!({"event_id":id,"event_version":version}))
}

fn hint_ref(value: &Value) -> Option<Value> {
    let id = value["turn_id"].as_str().filter(|s| !s.is_empty())?;
    let generation = value["generation"].as_i64().filter(|g| *g >= 0)?;
    let seq = value.get("sequence")?;
    if !seq.is_null() && seq.as_i64().is_none_or(|s| s < 0) {
        return None;
    }
    Some(json!({"turn_id":id,"generation":generation,"sequence":seq}))
}

fn report_matches(report: &Value, owner: &ForgetOwner) -> bool {
    if report["schema_version"] != 1
        || report["identity"] != owner.wire()
        || !report["can_answer"].is_boolean()
        || !report["has_older"].is_boolean()
        || !report["unavailable_attempts"].is_u64()
        || !report
            .get("latest_request_id")
            .is_some_and(|id| id.is_null() || id.as_str().is_some_and(|s| !s.is_empty()))
    {
        return false;
    }
    let (Some(q), Some(attempts), Some(hints)) = (
        report.get("question"),
        report["attempts"].as_array(),
        report["hints"].as_array(),
    ) else {
        return false;
    };
    if q.is_null() {
        return attempts.is_empty() && hints.is_empty() && report["can_answer"] == false;
    }
    let Some(question) = reference(q) else {
        return false;
    };
    q["text"].as_str().is_some_and(|s| !s.trim().is_empty())
        && attempts.len() <= 32
        && hints.len() <= 12
        && attempts
            .iter()
            .all(|a| a["question"]["text"] == q["text"] && valid_answer(a, owner, &question))
        && hints.iter().all(|h| {
            h["text"].as_str().is_some_and(|s| !s.trim().is_empty())
                && hint_ref(&h["receipt"]).is_some_and(|r| {
                    r == h["receipt"]
                        && r["generation"]
                            .as_i64()
                            .is_some_and(|g| g <= owner.generation)
                })
        })
}

fn valid_answer(a: &Value, owner: &ForgetOwner, question: &Value) -> bool {
    let revision = match a["revision_kind"].as_str() {
        Some("initial") => a["previous_answer"].is_null(),
        Some("transcript_correction" | "knowledge_revision") => {
            reference(&a["previous_answer"]).is_some() && a["previous_answer"]["text"].is_string()
        }
        _ => false,
    };
    let support = match a["support_level"].as_str() {
        Some("unknown") => a["hint"].is_null(),
        Some("hinted") => {
            a["revision_kind"] != "transcript_correction"
                && a["hint"]["delivery"] == "shown"
                && a["hint"]["text"]
                    .as_str()
                    .is_some_and(|s| !s.trim().is_empty())
                && hint_ref(&a["hint"]).is_some()
        }
        _ => false,
    };
    a["schema_version"] == 1
        && reference(a).is_some()
        && a["namespace"] == owner.namespace
        && a["learner_id"] == owner.learner_id
        && a["session_id"] == owner.session_id
        && a["activity_id"] == owner.activity_id
        && a["learner_epoch"]
            .as_i64()
            .is_some_and(|v| v >= 0 && v <= owner.learner_epoch)
        && a["generation"]
            .as_i64()
            .is_some_and(|v| v >= 0 && v <= owner.generation)
        && a["turn_id"].as_str().is_some_and(|s| !s.is_empty())
        && reference(&a["question"]).as_ref() == Some(question)
        && a["assessment"] == "ungraded"
        && a["answer_text"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
        && matches!(
            a["input_source"].as_str(),
            Some("typed" | "asr_confirmed" | "reviewed_text" | "unspecified")
        )
        && revision
        && support
}

fn previous(report: &Value) -> Option<&Value> {
    report["attempts"].as_array()?.last()
}
fn can_correct(report: &Value) -> bool {
    previous(report).is_some_and(|a| {
        a["input_source"] == "asr_confirmed" || a["revision_kind"] == "transcript_correction"
    })
}

fn answer_request(
    report: &Value,
    owner: &ForgetOwner,
    text: &str,
    id: &str,
    hint: Option<&Value>,
    correction: bool,
    input: Value,
) -> Option<Value> {
    if !report_matches(report, owner)
        || report["can_answer"] != true
        || text.trim().is_empty()
        || text.chars().count() > 4000
    {
        return None;
    }
    let question = reference(&report["question"])?;
    if correction && (!can_correct(report) || hint.is_some()) {
        return None;
    }
    if let Some(h) = hint {
        if !report["hints"]
            .as_array()?
            .iter()
            .any(|item| item["receipt"] == *h)
        {
            return None;
        }
    }
    let revision = match previous(report) {
        Some(last) => {
            json!({"kind":if correction{"transcript_correction"}else{"knowledge_revision"},"previous":reference(last)?})
        }
        None => json!({"kind":"initial"}),
    };
    Some(
        json!({"identity":owner.wire(),"request_id":id,"question":question,"text":text,"input":input,"revision":revision,"hint":hint}),
    )
}

fn answer_matches(body: &Value, answer: &Value, owner: &ForgetOwner) -> bool {
    valid_answer(answer, owner, &body["question"])
        && body["identity"] == owner.wire()
        && answer["generation"] == owner.generation
        && answer["learner_epoch"] == owner.learner_epoch
        && answer["answer_text"] == body["text"]
        && answer["revision_kind"] == body["revision"]["kind"]
        && reference(&answer["previous_answer"]) == reference(&body["revision"]["previous"])
        && hint_ref(&answer["hint"]) == hint_ref(&body["hint"])
        && answer["input_source"]
            == if body["input"]["kind"] == "typed" {
                "typed"
            } else {
                "asr_confirmed"
            }
}

fn question_ack(body: &Value, reply: &Value) -> bool {
    let Some(op) = body.get("operation") else {
        return reference(reply).is_some() && reply["text"] == body["text"];
    };
    if reply["schema_version"] != 2 || reply["identity"] != body["identity"] {
        return false;
    }
    let Some(saved) = reference(&reply["question"]) else {
        return false;
    };
    match op["kind"].as_str() {
        Some("close") => reply["status"] == "closed" && reply["question"] == op["question"],
        Some("publish" | "replace") => {
            reply["status"] == "open"
                && reply["question"]["text"] == op["text"]
                && (op["kind"] == "publish" || saved != op["question"])
        }
        _ => false,
    }
}

fn words(value: &Value) -> Html {
    html! {<blockquote style="white-space: pre-wrap; overflow-wrap: anywhere">{value.as_str().unwrap_or("")}</blockquote>}
}

fn render_attempts(report: &Value, english: bool) -> Html {
    let t = |zh, en| if english { en } else { zh };
    let attempts = report["attempts"].as_array().into_iter().flatten();
    html! {<div class="question-attempts">
        {if report["attempts"].as_array().is_some_and(Vec::is_empty){html!{<p>{t("这道题还没有可核对的作答。","No verified answer is available for this question yet.")}</p>}}else{Html::default()}}
        <ol>{for attempts.map(|a|{
            let kind=a["revision_kind"].as_str().unwrap_or("");
            let label=match kind{"initial"=>t("首次作答","First answer"),"transcript_correction"=>t("转写订正","Transcript correction"),_ if a["support_level"]=="hinted"=>t("提示后改答","Revised answer after a displayed hint"),_=>t("改答","Revised answer")};
            html!{<li data-answer-kind={kind.to_owned()}><strong>{label}</strong>
                <p data-answer-text="" style="white-space: pre-wrap; overflow-wrap: anywhere">{a["answer_text"].as_str().unwrap_or("")}</p>
                {if kind!="initial"{html!{<details><summary>{t("查看这次订正所引用的前次答案","Show the previous answer referenced here")}</summary>{words(&a["previous_answer"]["text"])}</details>}}else{Html::default()}}
                {if a["support_level"]=="hinted"{html!{<div data-answer-hint=""><span>{t("作答前显示的提示","Hint displayed before this answer")}</span>{words(&a["hint"]["text"])}</div>}}else{html!{<small>{t("没有关联的提示显示记录，帮助情况未知。","No displayed hint is linked. Other help is unknown.")}</small>}}}
                <p><small>{match a["input_source"].as_str(){Some("asr_confirmed")=>t("已核验录音","Verified recording"),Some("typed")=>t("键入","Typed"),Some("reviewed_text")=>t("审阅后的文字","Reviewed text"),_=>t("来源方式未记录","Input method unknown")}}{" · "}{t("未评分","Ungraded")}</small></p>
            </li>}
        })}</ol>
        {for report["originals_without_context"].as_array().into_iter().flatten().map(|r|html!{<div data-answer-kind="context_unavailable"><strong>{t("可核对的原答","Verified original answer")}</strong>{words(&r["answer_text"])}<small>{t("原先的提示或订正依据已不可核对，帮助情况未知。","The earlier hint or revision context is unavailable. Support is unknown.")}</small></div>})}
        {if report["has_older"]==true{html!{<p>{t("这里最多显示最近 32 次作答。","This record shows up to the latest 32 attempts.")}</p>}}else{Html::default()}}
        {if report["unavailable_attempts"].as_u64().unwrap_or(0)>0{html!{<p>{t("部分作答的来源已变更，无法展示其原文或帮助情况。","Some source records changed. Their answer text and support can no longer be verified.")}</p>}}else{Html::default()}}
    </div>}
}

fn retire_voice_edit(
    capture_id: &mut Option<String>,
    edit: &mut Option<(String, String)>,
    old: &AnswerVoice,
    new: &AnswerVoice,
) {
    if let Some(previous) = old
        .capture()
        .filter(|c| capture_id.as_ref() == Some(&c.capture_id))
    {
        if new.capture() != Some(previous) {
            *capture_id = None;
            *edit = None;
        }
    }
}

impl LearningQuestion {
    fn binding(&self) -> Value {
        json!([
            self.report["identity"],
            reference(&self.report["question"]),
            previous(&self.report).and_then(reference),
            self.report["latest_request_id"]
        ])
    }
    fn negotiated(p: &Props) -> bool {
        submission_recovery::available(&p.capabilities["submission_recovery"])
    }
    fn unresolved(&self) -> bool {
        self.unknown_question || self.recovery.status().is_some_and(Status::unresolved)
    }
    fn send(&mut self, ctx: &Context<Self>, op: Operation, path: &'static str, body: Value) {
        let seq = self.live.get().wrapping_add(1);
        self.live.set(seq);
        self.pending = Some(op);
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
        if ctx.props().online && ctx.props().owner.valid() {
            self.refresh_queued = false;
            self.send(
                ctx,
                Operation::Read,
                "/api/learning/questions/current",
                json!({"identity":ctx.props().owner.wire()}),
            );
        }
    }
    fn invalidate_report(&mut self) {
        self.report = Value::Null;
        self.hint = None;
        self.correction = false;
        self.recovery.cancel_accepted_read();
        // Writes may already be at the service. Keep their original slots
        // until they settle. Everything else can be checked with a fresh read.
        if matches!(
            self.pending,
            Some(Operation::Answer { .. } | Operation::Question(_))
        ) {
            self.refresh_queued = true;
            return;
        }
        if let Some(Operation::Status(attempt)) = &self.pending {
            self.recovery.finish_read(attempt, 0, &Value::Null);
        }
        self.live.set(self.live.get().wrapping_add(1));
        self.pending = None;
    }
    fn refresh(&mut self, ctx: &Context<Self>) {
        self.refresh_queued = false;
        if !self.read_status(ctx) {
            self.recheck_saved(ctx);
            self.read(ctx);
        }
    }
    fn recheck_saved(&mut self, ctx: &Context<Self>) {
        let p = ctx.props();
        if self.notice != Some(Status::Accepted) || p.teacher || p.read_only || !p.online {
            return;
        }
        let Some(attempt) = self
            .recovery
            .begin_accepted_read(&p.owner, Self::negotiated(p))
        else {
            return;
        };
        // This read is independent of the question editor and its foreground requests.
        ctx.link().send_future(async move {
            let reply = if attempt.live() {
                request(attempt.read_path(), "POST", Some(attempt.read_body())).await
            } else {
                Err(String::new())
            };
            Msg::Rechecked(attempt, reply)
        });
    }
    fn clear_notice(&mut self) {
        self.recovery.cancel_accepted_read();
        self.notice = None;
    }
    fn cancel_voice(&mut self, p: &Props) {
        self.voice_rejected = false;
        if let Some(capture) = p
            .voice
            .capture()
            .filter(|c| Some(&c.capture_id) == self.capture_id.as_ref())
        {
            p.on_voice.emit(AnswerVoiceAction::Cancel(capture.clone()));
        }
        self.capture_id = None;
        self.voice_edit = None;
    }
    fn sync_voice(&mut self, p: &Props) {
        if p.teacher || p.read_only {
            return;
        }
        let Some(capture) = p.voice.capture() else {
            return;
        };
        if self.capture_id.as_ref() != Some(&capture.capture_id) {
            return;
        }
        let superseded = matches!(&p.voice,AnswerVoice::Review(r) if i64::try_from(r.binding.session_generation).ok().is_some_and(|g|p.owner.generation>g));
        if !question_voice_supported(&p.capabilities)
            || !p.online
            || !capture.owner.same_scope(&p.owner)
            || superseded
            || (!self.report.is_null() && !capture.matches_report(&p.owner, &self.report))
        {
            self.cancel_voice(p);
            return;
        }
        if let AnswerVoice::Review(r) = &p.voice {
            if self.voice_edit.is_none() && r.input(&p.owner, &self.report).is_some() {
                self.voice_edit = Some((capture.capture_id.clone(), r.transcript.clone()));
                self.focus_after_read = true;
            }
        }
    }
    fn adopt_report(&mut self, report: Value, p: &Props) {
        if self.hint.as_ref().is_some_and(|chosen| {
            !report["hints"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|h| h["receipt"] == *chosen))
        }) {
            self.hint = None;
        }
        if !can_correct(&report) {
            self.correction = false;
        }
        self.report = report;
        self.sync_voice(p);
    }
    fn body(&self, p: &Props, id: &str) -> Option<Value> {
        if !p.online || !p.writable || p.teacher || p.read_only || self.unresolved() || self.failed
        {
            return None;
        }
        let (text, input) = match &p.voice {
            AnswerVoice::Review(r)
                if self.capture_id.as_ref() == Some(&r.capture.capture_id)
                    && question_voice_supported(&p.capabilities) =>
            {
                let (_, edited) = self
                    .voice_edit
                    .as_ref()
                    .filter(|(id, _)| id == &r.capture.capture_id)?;
                (edited.as_str(), r.input(&p.owner, &self.report)?)
            }
            AnswerVoice::Idle if self.draft_for == Some(self.binding()) => {
                (self.draft.as_str(), json!({"kind":"typed"}))
            }
            _ => return None,
        };
        let mut body = answer_request(
            &self.report,
            &p.owner,
            text,
            id,
            self.hint.as_ref(),
            self.correction,
            input,
        )?;
        if body["input"]["kind"] == "confirmed_transcript"
            && !voice::question_voice_recovery_supported(&p.capabilities)
        {
            body["contract_version"] = json!("voice_answer_v1");
        }
        Some(body)
    }
    fn recovered(&mut self, ctx: &Context<Self>, status: Status) {
        self.notice = Some(status);
        if matches!(status, Status::Accepted | Status::Revoked) {
            if let Some(saved) = self
                .uncertain_answer
                .take_if(|s| s.matches_receipt(&ctx.props().owner, self.recovery.nonce()))
            {
                if saved.owns_typed_draft(&self.draft, self.draft_for.as_ref()) {
                    self.draft.clear();
                    self.draft_for = None;
                }
                if saved.capture_id.is_some() && saved.capture_id == self.capture_id {
                    self.cancel_voice(ctx.props());
                }
                self.hint = None;
                self.correction = false;
            }
            self.focus_after_read = status == Status::Accepted;
            if !self.recovery.negotiated() {
                // A v1 detail can conclude a live editor check, but provides
                // no durable v2 receipt to recheck after a later withdrawal.
                let _ = self.recovery.dismiss();
            }
            self.read(ctx);
            ctx.props().on_saved.emit(());
        }
    }
    fn read_status(&mut self, ctx: &Context<Self>) -> bool {
        let p = ctx.props();
        if !p.online || !self.unresolved() {
            return false;
        }
        let Some(attempt) = self.recovery.begin_read(&p.owner, Self::negotiated(p)) else {
            return false;
        };
        let body = attempt.read_body();
        let path = attempt.read_path();
        self.send(ctx, Operation::Status(attempt), path, body);
        true
    }
    fn accept_legacy_read(&mut self, ctx: &Context<Self>, report: &Value) -> bool {
        let Some(saved) = self.uncertain_answer.as_ref() else {
            return false;
        };
        let body = &saved.body;
        if saved.negotiated
            || report["latest_request_id"] != body["request_id"]
            || !previous(report).is_some_and(|a| answer_matches(body, a, &ctx.props().owner))
        {
            return false;
        }
        // A v1 detail is verifiable only while this exact locally held request is still the latest.
        self.recovered(ctx, Status::Accepted);
        true
    }
    fn new(p: &Props) -> Self {
        let mut recovery = Recovery::new(submission_recovery::Operation::Answer);
        let recovery_error = if p.teacher || p.read_only {
            None
        } else {
            recovery.restore(&p.owner).err()
        };
        Self {
            report: Value::Null,
            draft: String::new(),
            draft_for: None,
            hint: None,
            correction: false,
            voice_edit: None,
            capture_id: None,
            live: Rc::default(),
            pending: None,
            unknown_question: false,
            uncertain_answer: None,
            voice_rejected: false,
            recovery,
            recovery_error,
            failed: false,
            notice: None,
            focus: NodeRef::default(),
            focus_after_read: false,
            refresh_queued: false,
        }
    }
}

impl Component for LearningQuestion {
    type Message = Msg;
    type Properties = Props;
    fn create(ctx: &Context<Self>) -> Self {
        let mut page = Self::new(ctx.props());
        if !page.read_status(ctx) {
            page.read(ctx);
        }
        page
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Props) -> bool {
        let p = ctx.props();
        retire_voice_edit(
            &mut self.capture_id,
            &mut self.voice_edit,
            &old.voice,
            &p.voice,
        );
        let invalidated = p.invalidation != old.invalidation;
        if invalidated {
            self.invalidate_report();
        }
        if p.owner != old.owner || p.online != old.online {
            if old.owner.same_scope(&p.owner)
                && p.owner.generation >= old.owner.generation
                && matches!(self.pending, Some(Operation::Answer { .. }))
            {
                // A live HTTP response may still identify this write after a state update or outage.
                self.recovery_error = self.recovery.restore(&p.owner).err();
                self.report = Value::Null;
                self.refresh_queued = true;
                self.sync_voice(p);
                return true;
            }
            if let Some(Operation::Answer { attempt, .. }) = &self.pending {
                self.recovery.finish_write(attempt, false, None);
            }
            if let Some(Operation::Status(a)) = &self.pending {
                self.recovery.finish_read(a, 0, &Value::Null);
            }
            self.live.set(self.live.get().wrapping_add(1));
            if matches!(self.pending, Some(Operation::Question(_))) {
                self.unknown_question = true;
            }
            self.pending = None;
            self.hint = None;
            self.correction = false;
            self.report = Value::Null;
            self.refresh_queued = false;
            if !p.online {
                self.recovery.cancel_accepted_read();
            }
            if !p.owner.same_scope(&old.owner) {
                self.draft.clear();
                self.draft_for = None;
                self.uncertain_answer = None;
                self.unknown_question = false;
                self.clear_notice();
                self.cancel_voice(old);
            }
            if !p.teacher && !p.read_only {
                self.recovery_error = self.recovery.restore(&p.owner).err();
            }
            self.refresh(ctx);
        } else if invalidated || p.refresh != old.refresh {
            match self.pending {
                None => self.refresh(ctx),
                Some(Operation::Read | Operation::Status(_)) => {}
                Some(_) => self.refresh_queued = true,
            }
        }
        self.sync_voice(p);
        true
    }
    fn destroy(&mut self, ctx: &Context<Self>) {
        self.live.set(self.live.get().wrapping_add(1));
        self.cancel_voice(ctx.props());
    }
    fn rendered(&mut self, _: &Context<Self>, _: bool) {
        if self.focus_after_read && self.pending.is_none() {
            if let Some(el) = self.focus.cast::<HtmlElement>() {
                self.focus_after_read = false;
                let _ = el.focus();
            }
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        let p = ctx.props();
        match msg {
            Msg::Rechecked(attempt, result) => {
                let (code, reply) = result.unwrap_or((0, Value::Null));
                let previous = self.recovery.status();
                if !self.recovery.finish_read(&attempt, code, &reply) {
                    return false;
                }
                p.notify_verified_revocation(previous, self.recovery.status());
                if self.notice != Some(Status::Accepted) || self.recovery.status() == self.notice {
                    return false;
                }
                self.notice = self.recovery.status();
                if self.notice == Some(Status::Revoked) {
                    self.invalidate_report();
                    if self.pending.is_none() {
                        self.read(ctx);
                    }
                }
            }
            Msg::Returned(seq, result) => {
                if seq != self.live.get() {
                    return false;
                }
                let Some(op) = self.pending.take() else {
                    return false;
                };
                match op {
                    Operation::Read => match result {
                        Ok((200, report)) if report_matches(&report, &p.owner) => {
                            if !self.accept_legacy_read(ctx, &report) {
                                self.adopt_report(report, p);
                            }
                        }
                        _ => {
                            self.report = Value::Null;
                            self.failed = true;
                        }
                    },
                    Operation::Question(body) => {
                        if matches!(&result,Ok((200,r)) if question_ack(&body, r)) {
                            self.draft.clear();
                            self.draft_for = None;
                            self.unknown_question = false;
                            self.focus_after_read = true;
                            self.read(ctx);
                            p.on_saved.emit(());
                        } else if matches!(result, Ok((400..=499, _))) {
                            self.failed = true;
                        } else {
                            self.unknown_question = true;
                        }
                    }
                    Operation::Check(body) => {
                        let Ok((200, report)) = result else {
                            self.failed = true;
                            self.report = Value::Null;
                            return true;
                        };
                        if !report_matches(&report, &p.owner) {
                            self.report = Value::Null;
                            self.failed = true;
                            return true;
                        }
                        self.adopt_report(report, p);
                        let id = body["request_id"].as_str().unwrap_or("");
                        if self.body(p, id).as_ref() != Some(&body) {
                            self.failed = true;
                            return true;
                        }
                        let attempt = match self.recovery.begin(
                            &p.owner,
                            id,
                            &body,
                            Self::negotiated(p) && body.get("contract_version").is_none(),
                        ) {
                            Ok(a) => a,
                            Err(err) => {
                                self.recovery_error = Some(err);
                                return true;
                            }
                        };
                        let Some(payload) = attempt.write_body(&body) else {
                            let _ = self.recovery.dismiss();
                            self.failed = true;
                            return true;
                        };
                        self.uncertain_answer = Some(PendingAnswer {
                            body: body.clone(),
                            negotiated: attempt.advertised(),
                            editor_binding: self.binding(),
                            capture_id: self.capture_id.clone(),
                        });
                        self.send(
                            ctx,
                            Operation::Answer {
                                body,
                                attempt,
                                invalidation: p.invalidation,
                            },
                            "/api/learning/answers",
                            payload,
                        );
                    }
                    Operation::Answer {
                        body,
                        attempt,
                        invalidation,
                    } => {
                        let reply = result
                            .as_ref()
                            .ok()
                            // A withdrawal can commit before an earlier answer
                            // reply arrives. Look up that same write again.
                            .filter(|(code, _)| *code == 200 && invalidation == p.invalidation)
                            .map(|(_, r)| r);
                        let exact =
                            reply.is_some_and(|r| answer_matches(&body, r, attempt.owner()));
                        let refusal = result.as_ref().ok().and_then(|(code, r)| {
                            first_refusal(&body, attempt.advertised(), *code, r)
                        });
                        let previous = self.recovery.status();
                        if !self.recovery.finish_write(&attempt, exact, reply) {
                            return false;
                        }
                        p.notify_verified_revocation(previous, self.recovery.status());
                        match self.recovery.status() {
                            Some(status @ (Status::Accepted | Status::Revoked)) => {
                                self.recovered(ctx, status)
                            }
                            _ if refusal.is_some() => {
                                // A definitive first rejection can be explained without issuing another write.
                                let _ = self.recovery.dismiss();
                                self.uncertain_answer = None;
                                self.failed = true;
                                let keep = refusal == Some(AnswerRefusal::RecheckDraft)
                                    && p.online
                                    && question_voice_supported(&p.capabilities)
                                    && matches!(&p.voice,AnswerVoice::Review(r) if self.capture_id.as_ref()==Some(&r.capture.capture_id)
                                        && self.voice_edit.as_ref().is_some_and(|(id,text)| id==&r.capture.capture_id && body["text"]==*text)
                                        && r.matches_submission(&p.owner,&self.report,&body));
                                if keep {
                                    self.voice_rejected = true;
                                } else {
                                    self.cancel_voice(p);
                                }
                            }
                            _ => {
                                self.notice = Some(Status::Unknown);
                                self.cancel_voice(p);
                            }
                        }
                    }
                    Operation::Status(attempt) => {
                        let (code, body) = result.unwrap_or((0, Value::Null));
                        let previous = self.recovery.status();
                        if !self.recovery.finish_read(&attempt, code, &body) {
                            return false;
                        }
                        p.notify_verified_revocation(previous, self.recovery.status());
                        if let Some(status) = self.recovery.status() {
                            self.recovered(ctx, status);
                        }
                        if self.report.is_null() && self.pending.is_none() {
                            self.read(ctx);
                        }
                    }
                }
                if self.refresh_queued && self.pending.is_none() {
                    self.refresh(ctx);
                }
            }
            Msg::Read if self.pending.is_none() && p.online => self.refresh(ctx),
            Msg::Recover if self.pending.is_none() => {
                if !self.read_status(ctx) {
                    self.read(ctx);
                }
            }
            Msg::Clear if self.pending.is_none() && !p.read_only => {
                if self.unresolved() && !p.teacher {
                    if let Err(err) = self.recovery.dismiss() {
                        self.recovery_error = Some(err);
                        return true;
                    }
                }
                self.cancel_voice(p);
                self.draft.clear();
                self.draft_for = None;
                self.hint = None;
                self.correction = false;
                self.uncertain_answer = None;
                self.failed = false;
                self.clear_notice();
                self.unknown_question = false;
                self.recovery_error = None;
                self.focus_after_read = true;
                self.read(ctx);
            }
            Msg::Hint(index)
                if self.pending.is_none() && !self.unresolved() && !self.correction =>
            {
                self.hint = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.report["hints"].get(i))
                    .map(|h| h["receipt"].clone());
            }
            Msg::Revision(correction) if self.pending.is_none() && !self.unresolved() => {
                if correction && !can_correct(&self.report) {
                    return false;
                }
                self.correction = correction;
                if correction {
                    self.hint = None;
                }
            }
            Msg::Edit(text) if self.pending.is_none() && !self.unresolved() && !p.read_only => {
                if self.draft.is_empty() {
                    self.draft_for = Some(self.binding());
                }
                self.draft = text;
                self.clear_notice();
            }
            Msg::EditVoice(id, text) if self.pending.is_none() && !self.unresolved() => {
                let Some((current, draft)) = self.voice_edit.as_mut() else {
                    return false;
                };
                if *current != id {
                    return false;
                }
                *draft = text;
            }
            Msg::StartVoice
                if p.voice_ready
                    && p.writable
                    && p.online
                    && !p.teacher
                    && !p.read_only
                    && self.pending.is_none()
                    && !self.unresolved()
                    && matches!(p.voice, AnswerVoice::Idle)
                    && question_voice_supported(&p.capabilities) =>
            {
                let Some(capture) =
                    submission_recovery::new_nonce(submission_recovery::Operation::Answer)
                        .and_then(|id| QuestionCapture::for_report(&p.owner, &self.report, id))
                else {
                    return false;
                };
                self.voice_rejected = false;
                self.capture_id = Some(capture.capture_id.clone());
                self.voice_edit = None;
                self.clear_notice();
                p.on_voice.emit(AnswerVoiceAction::Start(capture));
            }
            Msg::StopVoice(capture)
                if matches!(&p.voice, AnswerVoice::Recording(c) if *c==capture)
                    && self.capture_id.as_ref() == Some(&capture.capture_id) =>
            {
                p.on_voice.emit(AnswerVoiceAction::Stop(capture));
            }
            Msg::CancelVoice(capture)
                if p.voice.capture() == Some(&capture)
                    && self.capture_id.as_ref() == Some(&capture.capture_id) =>
            {
                self.cancel_voice(p);
                self.focus_after_read = true;
            }
            Msg::CloseQuestion(binding)
                if p.teacher
                    && !p.read_only
                    && p.writable
                    && p.online
                    && history::available(&p.capabilities)
                    && self.pending.is_none()
                    && !self.unresolved()
                    && !self.failed
                    && self.draft.is_empty()
                    && binding == self.binding()
                    && report_matches(&self.report, &p.owner) =>
            {
                let Some(q) = reference(&self.report["question"]) else {
                    return false;
                };
                let body = json!({"schema_version":2,"identity":p.owner.wire(),"operation":{"kind":"close","question":q}});
                self.send(
                    ctx,
                    Operation::Question(body.clone()),
                    "/api/learning/questions",
                    body,
                );
            }
            Msg::Save
                if self.pending.is_none()
                    && !self.unresolved()
                    && !p.read_only
                    && p.writable
                    && p.online
                    && report_matches(&self.report, &p.owner) =>
            {
                if p.teacher {
                    if self.failed
                        || self.draft.trim().is_empty()
                        || self.draft.chars().count() > 4000
                        || self.draft_for != Some(self.binding())
                    {
                        return false;
                    }
                    let body = if history::available(&p.capabilities) {
                        let operation = match reference(&self.report["question"]) {
                            Some(q) => json!({"kind":"replace","question":q,"text":self.draft}),
                            None => json!({"kind":"publish","text":self.draft}),
                        };
                        json!({"schema_version":2,"identity":p.owner.wire(),"operation":operation})
                    } else {
                        json!({"identity":p.owner.wire(),"text":self.draft})
                    };
                    self.send(
                        ctx,
                        Operation::Question(body.clone()),
                        "/api/learning/questions",
                        body,
                    );
                } else {
                    let Some(id) =
                        submission_recovery::new_nonce(submission_recovery::Operation::Answer)
                    else {
                        self.failed = true;
                        return true;
                    };
                    let Some(body) = self.body(p, &id) else {
                        return false;
                    };
                    self.voice_rejected = false;
                    self.send(
                        ctx,
                        Operation::Check(body),
                        "/api/learning/questions/current",
                        json!({"identity":p.owner.wire()}),
                    );
                }
            }
            _ => return false,
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let english = p.english;
        let t = |zh, en| if english { en } else { zh };
        let pending = self.pending.is_some();
        let unknown = self.unresolved();
        let q = self.report["question"]["text"].as_str();
        let history = history::available(&p.capabilities);
        if !p.teacher
            && !p.read_only
            && !history
            && q.is_none()
            && !self.failed
            && !unknown
            && self.draft.is_empty()
            && self.notice.is_none()
        {
            return Html::default();
        }
        let old_draft = !self.draft.is_empty() && self.draft_for != Some(self.binding());
        let locked =
            pending || unknown || self.failed || !p.writable || !p.online || self.report.is_null();
        let can_write = !locked && self.report["can_answer"] == true;
        let in_voice = self
            .capture_id
            .as_ref()
            .is_some_and(|id| p.voice.capture().is_some_and(|c| c.capture_id == *id));
        let is_review = in_voice && matches!(p.voice, AnswerVoice::Review(_));
        let replay_label = if self.recovery.can_read() && Self::negotiated(p) {
            t("只读核对这次提交", "Check this submission")
        } else {
            t("核对当前记录与提示", "Check current record and hints")
        };
        html! {<section class="learning-question panel" data-question-card="" aria-label={if p.read_only{t("题目与作答记录","Question and answer records")}else{t("练习题","Practice question")}}>
            <h3>{if p.teacher{t("设置当前活动的练习题","Set a question for this activity")}else if p.read_only{t("本次活动的题目与作答","Questions and answers in this activity")}else{t("当前练习题","Current question")}}</h3>
            {if let Some(q)=q{html!{<blockquote data-question-prompt="" style="white-space: pre-wrap; overflow-wrap: anywhere">{q}</blockquote>}}else if !self.report.is_null(){html!{<p>{t("这个活动还没有登记题目。","No question has been set for this activity.")}</p>}}else{Html::default()}}
            {if q.is_some(){render_attempts(&self.report,english)}else{Html::default()}}
            {if p.read_only && q.is_some(){html!{<p>{t("这里保留本次作答和已显示的提示。作答尚未评分。","These records show what your child submitted and which hints were displayed. The answers are ungraded.")}</p>}}else{Html::default()}}
            {if !p.read_only && (p.teacher || q.is_some()) {html!{<>
                {if !p.teacher && previous(&self.report).is_some(){html!{<label class="field-label">{t("这次修改的原因","Reason for this change")}
                    <select data-question-revision="" disabled={!can_write} value={if self.correction{"transcript_correction"}else{"knowledge_revision"}}
                        onchange={ctx.link().callback(|e:Event|Msg::Revision(e.target_unchecked_into::<HtmlSelectElement>().value()=="transcript_correction"))}>
                        <option value="knowledge_revision" selected={!self.correction}>{t("重新思考后修改答案","I reconsidered my answer")}</option>
                        {if can_correct(&self.report){html!{<option value="transcript_correction" selected={self.correction}>{t("纠正前次语音的识别文字","Correct what my earlier recording said")}</option>}}else{Html::default()}}
                    </select></label>}}else{Html::default()}}
                {if !p.teacher && !self.correction && self.report["hints"].as_array().is_some_and(|a|!a.is_empty()){html!{
                    <label class="field-label">{t("关联作答前已显示的提示","Link a hint displayed before this answer")}
                    <select data-question-hint="" disabled={!can_write} onchange={ctx.link().callback(|e:Event|Msg::Hint(e.target_unchecked_into::<HtmlSelectElement>().value()))}>
                        <option value="" selected={self.hint.is_none()}>{t("不关联提示","No hint selected")}</option>
                        {for self.report["hints"].as_array().into_iter().flatten().enumerate().map(|(i,h)|{let piece=h["receipt"]["sequence"].as_u64().map(|n|if english{format!(" · segment {}",n+1)}else{format!(" · 第 {} 段",n+1)}).unwrap_or_default();
                            html!{<option value={i.to_string()} selected={self.hint.as_ref()==Some(&h["receipt"])}>{format!("{}{} · {}",i+1,piece,h["text"].as_str().unwrap_or(""))}</option>}
                        })}
                    </select></label>
                }}else{Html::default()}}
                {if !is_review && !unknown{html!{<label class="field-label">{if p.teacher{t("新题目","New question")}else{t("我的答案","My answer")}}
                    <textarea ref={self.focus.clone()} data-question-input="" value={self.draft.clone()} maxlength="4000" disabled={locked || (!p.teacher && (!can_write || old_draft || in_voice))}
                        oninput={ctx.link().callback(|e:InputEvent|Msg::Edit(e.target_unchecked_into::<HtmlTextAreaElement>().value()))}/></label>}}else{Html::default()}}
                {if !p.teacher {self.render_voice(ctx,can_write)}else{Html::default()}}
                <button type="button" class="secondary" data-question-confirm="" disabled={if p.teacher{locked || old_draft || self.draft.trim().is_empty()}else{pending || self.body(p,"check").is_none()}}
                    onclick={ctx.link().callback(|_|Msg::Save)}>{if p.teacher{t("发布题目","Set question")}else if is_review {t("确认并提交这份语音答案","Confirm and submit this recorded answer")}else if self.correction{t("保存转写订正","Save transcript correction")}else if previous(&self.report).is_some(){t("提交改答","Submit revised answer")}else{t("提交答案","Submit answer")}}</button>
                {if p.teacher && history && q.is_some(){let binding=self.binding();html!{<button type="button" class="text-button" data-question-close="" disabled={locked || !self.draft.is_empty()} onclick={ctx.link().callback(move |_|Msg::CloseQuestion(binding.clone()))}>{t("结束当前题，保留作答记录","Close this question and keep its records")}</button>}}else{Html::default()}}
            </>}}else{Html::default()}}
            <button class="text-button" data-question-refresh="" type="button" disabled={pending || !p.online} onclick={ctx.link().callback(move |_|if unknown{Msg::Recover}else{Msg::Read})}>{replay_label}</button>
            {if p.online && history{html!{<history::QuestionHistory owner={p.owner.clone()} english={english} refresh={p.refresh} invalidation={p.invalidation}/>}}else if q.is_some() || p.read_only{html!{<p><small>{t("此版本提供当前题的作答记录，较早题目暂不可查。","This version shows attempts for the current question. Earlier questions are unavailable.")}</small></p>}}else{Html::default()}}
            {if let Some(error)=self.recovery_error {html!{<p role="status">{error.message(english)}</p>}}else{Html::default()}}
            {self.recovery.read_checkpoint_warning(english).map(|warning|html!{<p role="status">{warning}</p>}).unwrap_or_default()}
            {if !p.online || self.failed || unknown || old_draft || self.notice.is_some(){
                let text=if !p.online{t("连接中断。重新连接后可核对这份记录。","Connection lost. Reconnect to verify this record.")}
                else if unknown{t("提交结果待核对。只读核对不会再次提交。","The submission is unverified. Checking its status will not submit it again.")}
                else if self.failed{t("未能核对题目或本次操作，请重新读取记录。","The question or operation could not be verified. Reload the record.")}
                else if old_draft{t("题目或前次作答已变化。这份草稿仍属于原来的题目和版本。","The question or previous answer changed. This draft belongs to the earlier version.")}
                else if self.notice==Some(Status::Revoked){t("这次提交的来源已撤回。","The source for this submission was withdrawn.")}
                else if self.recovery.answer_event().is_some_and(|(id, version)|
                    !self.report["attempts"].as_array().is_some_and(|rows|rows.iter().any(|row|row["event_id"]==id && row["event_version"]==version))){
                    t("之前提交的作答已保存，可在作答记录中查看。","Your earlier answer was saved. You can review it in the answer records.")
                }
                else{t("这次作答已保存。","This answer was saved.")};
                html!{<p role="status">{text}</p>}
            }else{Html::default()}}
            {if !p.read_only && (old_draft || unknown) {html!{<button type="button" class="text-button" disabled={pending} onclick={ctx.link().callback(|_|Msg::Clear)}>{t("放弃本次核对，另写新稿","Leave this submission and start a new draft")}</button>}}else{Html::default()}}
        </section>}
    }
}
impl LearningQuestion {
    fn render_voice(&self, ctx: &Context<Self>, can_write: bool) -> Html {
        let p = ctx.props();
        let t = |zh, en| if p.english { en } else { zh };
        if !question_voice_supported(&p.capabilities) {
            return html! {<div><button class="secondary" type="button" data-question-record="" disabled=true>{t("录音作答","Record an answer")}</button><p><small>{t("当前服务支持键入答案。连接支持题目录音的版本后可使用话筒。","You can type an answer. Recording requires a service that supports question-bound audio.")}</small></p></div>};
        }
        let Some(c) = p
            .voice
            .capture()
            .filter(|c| Some(&c.capture_id) == self.capture_id.as_ref())
        else {
            return html! {<><button class="secondary" data-question-record="" type="button" disabled={!can_write || !p.voice_ready || !matches!(p.voice,AnswerVoice::Idle)} onclick={ctx.link().callback(|_|Msg::StartVoice)}>{t("录音作答","Record an answer")}</button>
            {if !p.voice_ready{html!{<p><small>{t("先完成当前的发送或录音审阅，再录这道题。","Finish the current submission or recording review before recording this answer.")}</small></p>}}else{Html::default()}}</>};
        };
        let cancel = c.clone();
        let disabled = self.unresolved()
            || matches!(
                self.pending,
                Some(Operation::Answer { .. } | Operation::Check(_))
            );
        html! {<section class="question-voice-review">
            {if self.voice_rejected && matches!(p.voice,AnswerVoice::Review(_)) {html!{<p role="status">{t("服务拒绝了上次提交。已保留这道题的录音和编辑内容，核对后可以再次确认。","The service rejected the last submission. Your recording and edits are kept with this question for you to check and confirm again.")}</p>}}else{Html::default()}}
            {match &p.voice{
                AnswerVoice::Starting(_)=>html!{<p role="status">{t("正在开启题目录音…","Starting this question’s recording…")}</p>},
                AnswerVoice::Recording(c)=>{let c=c.clone();html!{<button type="button" class="secondary" data-question-stop="" onclick={ctx.link().callback(move |_|Msg::StopVoice(c.clone()))}>{t("结束录音并审阅","Stop and review recording")}</button>}},
                AnswerVoice::Finalizing(_)=>html!{<p role="status">{t("正在准备转写，完成后可以改字。","Preparing the transcript for your review.")}</p>},
                AnswerVoice::Unavailable(_)=>html!{<p role="status">{t("本次录音无法核验。可关闭后重录或键入答案。","This recording could not be verified. Close it to record again or type your answer.")}</p>},
                AnswerVoice::Review(r) if !disabled && r.input(&p.owner,&self.report).is_some() && self.voice_edit.as_ref().is_some_and(|(id,_)|id==&c.capture_id)=>{
                    let id=c.capture_id.clone();html!{<>
                        <details><summary>{t("查看麦克风最初识别的文字","Show the original speech recognition")}</summary>{words(&json!(r.transcript))}</details>
                        <label class="field-label">{t("审阅并编辑要提交的答案","Review and edit the answer to submit")}
                        <textarea ref={self.focus.clone()} data-question-review="" maxlength="4000" value={self.voice_edit.as_ref().unwrap().1.clone()} disabled={!can_write}
                            oninput={ctx.link().callback(move |e:InputEvent|Msg::EditVoice(id.clone(),e.target_unchecked_into::<HtmlTextAreaElement>().value()))}/></label>
                    </>}
                },
                AnswerVoice::Review(_)=>html!{<p role="status">{t("正在核对题目和录音。","Checking the question and recording.")}</p>},
                AnswerVoice::Idle=>Html::default(),
            }}
            <button type="button" class="text-button" disabled={disabled} onclick={ctx.link().callback(move |_|Msg::CancelVoice(cancel.clone()))}>{t("关闭这份录音","Close this recording")}</button>
        </section>}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn owner() -> ForgetOwner {
        ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "l".into(),
            session_id: "s".into(),
            activity_id: "a".into(),
            generation: 4,
            learner_epoch: 1,
        }
    }
    fn report(owner: &ForgetOwner) -> Value {
        json!({"schema_version":1,"identity":owner.wire(),"can_answer":true,"question":{"event_id":"q","event_version":1,"text":"How much?"},"attempts":[],"hints":[],"latest_request_id":null,"has_older":false,"unavailable_attempts":0})
    }

    #[test]
    fn withdrawal_fences_current_question_and_answer_preflight_but_preserves_an_unsent_draft() {
        let props = yew::props!(Props {
            owner: owner(),
            teacher: true,
            english: true,
            writable: true,
            refresh: 0u64,
            on_saved: Callback::noop(),
        });
        let mut page = LearningQuestion::new(&props);
        page.draft = "independent new words".into();
        for op in [
            Operation::Read,
            Operation::Check(json!({"request_id":"old"})),
        ] {
            page.report = report(&props.owner);
            page.hint = Some(json!({"turn_id":"old-hint"}));
            page.correction = true;
            page.pending = Some(op);
            let revision = page.live.get();
            page.invalidate_report();
            assert_ne!(page.live.get(), revision);
            assert!(page.report.is_null() && page.hint.is_none() && !page.correction);
            assert!(page.pending.is_none());
            assert_eq!(page.draft, "independent new words");
        }
        let revision = page.live.get();
        page.pending = Some(Operation::Question(json!({"operation":{"kind":"close"}})));
        page.invalidate_report();
        assert_eq!(page.live.get(), revision);
        assert!(matches!(page.pending, Some(Operation::Question(_))));
        assert!(page.refresh_queued);
    }

    #[test]
    fn each_new_verified_revocation_notifies_the_current_reader_once() {
        let scoped = owner();
        let received = Rc::new(std::cell::RefCell::new(Vec::new()));
        let capture = received.clone();
        let props = yew::props!(Props {
            owner: scoped.clone(),
            teacher: false,
            english: true,
            writable: true,
            refresh: 0u64,
            on_saved: Callback::noop(),
            on_evidence_revoked: Callback::from(move |owner| capture.borrow_mut().push(owner)),
        });
        for before in [Some(Status::Accepted), Some(Status::Unknown)] {
            props.notify_verified_revocation(before, Some(Status::Accepted));
            props.notify_verified_revocation(before, Some(Status::Unknown));
            props.notify_verified_revocation(before, Some(Status::Revoked));
            props.notify_verified_revocation(Some(Status::Revoked), Some(Status::Revoked));
        }
        assert_eq!(received.borrow().as_slice(), &[scoped.clone(), scoped]);
    }

    fn attempt(owner: &ForgetOwner, r: &Value) -> Value {
        let mut a = owner.wire();
        for (k,v) in json!({"schema_version":1,"event_id":"previous","event_version":2,"turn_id":"saved-turn","question":r["question"],"answer_text":" 2/5 ","revision_kind":"initial","previous_answer":null,"input_source":"typed","hint":null,"support_level":"unknown","assessment":"ungraded"}).as_object().unwrap(){a[k]=v.clone();}
        a
    }

    #[test]
    fn a_recorded_revision_requires_its_preceding_answer_after_withdrawal() {
        use crate::recording_draft::RecordingTicket;

        let mut owner = owner();
        let mut current = report(&owner);
        current["attempts"] = json!([attempt(&owner, &current)]);
        current["latest_request_id"] = json!("answer-original");
        let capture = QuestionCapture::for_report(&owner, &current, "recording".into()).unwrap();
        owner.generation += 1;
        current["identity"] = owner.wire();
        let ticket = RecordingTicket {
            session_id: owner.session_id.clone(),
            session_generation: owner.generation as u64,
            recording_generation: 1,
            language: "en".into(),
        };
        let mut reply = capture.bound_payload(&ticket).unwrap();
        reply["requires_confirmation"] = json!(true);
        reply["text"] = json!("spoken revision");
        reply["transcript_receipt_id"] = json!("voice-receipt");
        reply["transcript_learner_epoch"] = json!(owner.learner_epoch);
        let recording = QuestionRecording::from_final(&capture, &ticket, &reply).unwrap();
        let props = yew::props!(Props {
            owner: owner.clone(),
            teacher: false,
            english: true,
            writable: true,
            refresh: 0u64,
            capabilities: json!({
                "learning_answers":{"available":true,"contract_version":"learning_answers_v1","voice_input_contract":"voice_answer_v1"},
                "confirmed_input":{"available":true,"contract_version":"confirmed_input_v1"}
            }),
            voice: AnswerVoice::Review(recording.clone()),
            on_saved: Callback::noop(),
        });
        let mut page = LearningQuestion::new(&props);
        page.capture_id = Some(capture.capture_id.clone());
        page.draft = "separate typed draft".into();
        page.adopt_report(current.clone(), &props);
        assert_eq!(page.voice_edit.as_ref().unwrap().1, "spoken revision");
        page.voice_edit.as_mut().unwrap().1 = "my edited revision".into();

        page.invalidate_report();
        page.sync_voice(&props);
        assert!(recording.input(&owner, &page.report).is_none());
        page.adopt_report(current.clone(), &props);
        assert_eq!(page.voice_edit.as_ref().unwrap().1, "my edited revision");

        page.invalidate_report();
        current["attempts"] = json!([]);
        current["unavailable_attempts"] = json!(1);
        current["can_answer"] = json!(false);
        page.adopt_report(current, &props);
        page.sync_voice(&props);
        assert!(page.voice_edit.is_none() && page.capture_id.is_none());
        assert_eq!(page.draft, "separate typed draft");
    }

    #[test]
    fn retirement_clears_only_the_edited_words_of_the_capture_that_was_released() {
        let c = QuestionCapture {
            owner: owner(),
            question: json!({"event_id":"q","event_version":1}),
            previous: None,
            capture_id: "old".into(),
        };
        let mut id = Some("old".into());
        let mut draft = Some(("old".into(), "private transcript".into()));
        let recording = AnswerVoice::Recording(c.clone());
        let finalizing = AnswerVoice::Finalizing(c);
        retire_voice_edit(&mut id, &mut draft, &recording, &finalizing);
        assert!(draft.is_some());
        retire_voice_edit(&mut id, &mut draft, &finalizing, &AnswerVoice::Idle);
        assert!(id.is_none() && draft.is_none());
        let mut id = Some("new".into());
        let mut draft = Some(("new".into(), "new words".into()));
        retire_voice_edit(&mut id, &mut draft, &recording, &AnswerVoice::Idle);
        assert!(draft.is_some());
    }

    #[test]
    fn a_recovered_receipt_can_retire_only_its_own_scope_nonce_and_exact_editor_copy() {
        let mut o = owner();
        let saved = PendingAnswer {
            body: json!({"identity":o.wire(),"request_id":"own","input":{"kind":"typed"},"text":"same"}),
            negotiated: true,
            editor_binding: json!(["q", "v1"]),
            capture_id: None,
        };
        o.generation += 1;
        assert!(saved.matches_receipt(&o, Some("own")));
        assert!(!saved.matches_receipt(&o, Some("other")));
        o.learner_epoch += 1;
        assert!(!saved.matches_receipt(&o, Some("own")));
        assert!(saved.owns_typed_draft("same", Some(&json!(["q", "v1"]))));
        assert!(!saved.owns_typed_draft("same", Some(&json!(["q", "v2"]))));
        assert!(!saved.owns_typed_draft("edited", Some(&json!(["q", "v1"]))));
    }

    #[test]
    fn only_a_bound_prewrite_rejection_reopens_the_answer_editor() {
        let voice =
            json!({"contract_version":"voice_answer_v1","input":{"kind":"confirmed_transcript"}});
        assert!(first_refusal(&voice, false, 422, &Value::Null).is_none());
        assert!(
            first_refusal(
                &voice,
                false,
                409,
                &json!({"code":"voice_answer_ticket_stale"})
            ) == Some(AnswerRefusal::RetireTicket)
        );
        assert!(first_refusal(
            &voice,
            false,
            409,
            &json!({"code":"voice_answer_nonce_conflict"})
        )
        .is_none());
        assert!(first_refusal(&voice, false, 503, &Value::Null).is_none());
        let typed = json!({"input":{"kind":"typed"}});
        let conflict = json!({"schema_version":2,"code":"question_not_current"});
        assert!(first_refusal(&typed, true, 409, &conflict) == Some(AnswerRefusal::RecheckDraft));
        assert!(first_refusal(&voice, true, 409, &conflict) == Some(AnswerRefusal::RetireTicket));
        for error in [
            json!({"code":"question_not_current"}),
            json!({"schema_version":1,"code":"question_not_current"}),
            json!({"schema_version":2,"code":"question_not_current","previous_submission":"ambiguous"}),
            json!({"schema_version":2,"code":"submission_payload_conflict"}),
            json!({"schema_version":2,"code":"submission_scope_unavailable"}),
            json!({"schema_version":2,"code":"submission_generation_changed"}),
        ] {
            assert!(first_refusal(&voice, true, 409, &error).is_none());
        }
        assert!(
            first_refusal(
                &voice,
                true,
                409,
                &json!({"schema_version":2,"code":"recording_in_progress"})
            ) == Some(AnswerRefusal::RecheckDraft)
        );
    }

    #[test]
    fn lifecycle_reply_must_bind_the_identity_intent_and_exact_question() {
        let owner = owner();
        let old = json!({"event_id":"old","event_version":2});
        let mut body = json!({"schema_version":2,"identity":owner.wire(),"operation":{"kind":"replace","question":old,"text":"same?"}});
        let mut reply = json!({"schema_version":2,"identity":owner.wire(),"status":"open","question":{"event_id":"new","event_version":1,"text":"same?"}});
        assert!(question_ack(&body, &reply));
        reply["question"]["event_id"] = json!("old");
        reply["question"]["event_version"] = json!(2);
        assert!(!question_ack(&body, &reply));
        body["operation"] = json!({"kind":"close","question":old});
        reply["status"] = json!("closed");
        reply["question"] = old;
        assert!(question_ack(&body, &reply));
        reply["identity"]["generation"] = json!(7);
        assert!(!question_ack(&body, &reply));
    }

    #[test]
    fn wrong_original_hint_and_transcript_correction_have_distinct_evidence() {
        let owner = owner();
        let mut r = report(&owner);
        let typed = || json!({"kind":"typed"});
        let first = answer_request(&r, &owner, " 2/5 ", "r1", None, false, typed()).unwrap();
        assert_eq!(first["revision"], json!({"kind":"initial"}));
        assert_eq!(first["text"], " 2/5 ");
        let initial = attempt(&owner, &r);
        assert!(answer_matches(&first, &initial, &owner));
        r["attempts"] = json!([initial]);
        r["latest_request_id"] = json!("r1");
        let h = json!({"turn_id":"t","generation":3,"sequence":0});
        r["hints"] = json!([{"receipt":h,"text":"Use a common denominator."}]);
        let changed = answer_request(&r, &owner, "5/6", "r2", Some(&h), false, typed()).unwrap();
        assert_eq!(
            changed["revision"]["previous"],
            json!({"event_id":"previous","event_version":2})
        );
        assert_eq!(changed["hint"], h);
        assert!(answer_request(
            &r,
            &owner,
            "5/6",
            "r2",
            Some(&json!({"turn_id":"t","generation":3,"sequence":1})),
            false,
            typed()
        )
        .is_none());
        assert!(answer_request(&r, &owner, "2/5", "r2", None, true, typed()).is_none());
        r["attempts"][0]["input_source"] = json!("asr_confirmed");
        assert!(answer_request(&r, &owner, "2/5", "r2", Some(&h), true, typed()).is_none());
        assert_eq!(
            answer_request(&r, &owner, "2/5", "r2", None, true, typed()).unwrap()["revision"]
                ["kind"],
            "transcript_correction"
        );
        r["identity"]["activity_id"] = json!("another");
        assert!(answer_request(&r, &owner, "5/6", "r2", None, false, typed()).is_none());
    }
    #[test]
    fn answer_text_and_prior_question_must_match_even_for_equal_nonce_or_words() {
        let owner = owner();
        let mut r = report(&owner);
        let body = answer_request(
            &r,
            &owner,
            " 2/5 ",
            "n",
            None,
            false,
            json!({"kind":"typed"}),
        )
        .unwrap();
        let mut a = attempt(&owner, &r);
        a["question"]["event_id"] = json!("another-question");
        assert!(!answer_matches(&body, &a, &owner));
        a["question"] = r["question"].clone();
        a["answer_text"] = json!("5/6");
        assert!(!answer_matches(&body, &a, &owner));
        r["attempts"] = json!([a]);
        r["attempts"][0]["support_level"] = json!("hinted");
        assert!(!report_matches(&r, &owner));
    }
}
