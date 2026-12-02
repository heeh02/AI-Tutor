use crate::{
    api::request,
    forget_preview_state::ForgetOwner,
    learning_question::{parent_evidence_history, LearningQuestion},
    submission_recovery::{self, Attempt, Operation, Recovery, RecoveryError, SavedIntent, Status},
    teaching_request_evidence::{LastTeacher, TeachingRequest, Transport},
    view::{icon, SelectControl},
};
use serde_json::Value;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct ParentCenterProps {
    pub parent_digest: Value,
    #[prop_or_default]
    pub evidence_invalidation: u64,
    #[prop_or_default]
    pub on_evidence_revoked: Callback<ForgetOwner>,
    #[prop_or_default]
    pub answer_owner: Option<ForgetOwner>,
    #[prop_or_default]
    pub privacy_owner: Option<ForgetOwner>,
    #[prop_or(true)]
    pub online: bool,
    #[prop_or_default]
    pub refresh: u64,
    #[prop_or_default]
    pub capabilities: Value,
    #[prop_or_default]
    pub on_recovery_applied: Callback<(ForgetOwner, Value)>,
    pub ui_language: String,
    pub help_style: String,
    pub reading_level: String,
    pub speech_speed: String,
    pub settings_disabled: bool,
    pub clear_disabled: bool,
    pub privacy_notice: String,
    #[prop_or_default]
    pub(crate) teaching_fallback: Value,
    #[prop_or_default]
    pub(crate) teaching_provider_request: Value,
    #[prop_or_default]
    pub(crate) teaching_request: Option<TeachingRequest>,
    #[prop_or_default]
    pub(crate) omni_teaching: bool,
    #[prop_or_default]
    pub(crate) last_teacher: Option<LastTeacher>,
    #[prop_or_default]
    pub(crate) memory_schedule: Value,
    pub on_close: Callback<MouseEvent>,
    pub on_help_style: Callback<Event>,
    pub on_reading_level: Callback<Event>,
    pub on_speech_speed: Callback<Event>,
    pub on_clear_data: Callback<MouseEvent>,
    pub on_records: Callback<MouseEvent>,
}

struct ParentDigest {
    child_name: String,
    activity_title: String,
    activity_finished: bool,
    recent_child_words: Vec<String>,
    companion_preferences: Vec<String>,
    has_records: bool,
}

impl ParentDigest {
    fn has_activity_record(&self) -> bool {
        !self.activity_title.is_empty() || !self.recent_child_words.is_empty()
    }

    fn from_value(value: &Value) -> Option<Self> {
        let object = value.as_object()?;
        if object.get("schema_version")?.as_u64()? != 1 {
            return None;
        }
        let child_name = object.get("child_name")?.as_str()?.trim().to_owned();
        let activity_title = object.get("activity_title")?.as_str()?.trim().to_owned();
        let activity_finished = object.get("activity_finished")?.as_bool()?;
        let recent_child_words = object
            .get("recent_child_words")?
            .as_array()?
            .iter()
            .map(|word| Some(word.as_str()?.to_owned()))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .filter(|word| !word.trim().is_empty())
            .collect();
        let companion_preferences = object
            .get("companion_preferences")?
            .as_array()?
            .iter()
            .map(|preference| Some(preference.as_str()?.trim().to_owned()))
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .filter(|preference| !preference.is_empty())
            .collect();
        let has_records = object.get("has_records")?.as_bool()?;
        Some(Self {
            child_name,
            activity_title,
            activity_finished,
            recent_child_words,
            companion_preferences,
            has_records,
        })
    }
}

fn empty_message(language: &str, zh: &'static str, en: &'static str) -> Html {
    html! {<p class="parent-empty-note">{if language == "en" { en } else { zh }}</p>}
}

fn activity_title<'a>(digest: &'a ParentDigest, language: &str) -> &'a str {
    if !digest.activity_title.is_empty() && digest.activity_title != "陪伴时光" {
        &digest.activity_title
    } else if language == "en" {
        "Companion time"
    } else {
        "陪伴时光"
    }
}

fn render_activity(digest: &ParentDigest, language: &str) -> Html {
    let title = activity_title(digest, language);
    html! {<section class="parent-record-card parent-activity-card" aria-labelledby="parent-activity-title">
        <div class="parent-section-label"><span>{icon("book")}</span><h3 id="parent-activity-title">{if language == "en" { "A recent companion moment" } else { "最近陪伴片段" }}</h3></div>
        {if !digest.has_activity_record() {
            empty_message(language, "暂时没有可展示的活动。", "No activity is available to show yet.")
        } else {html!{<>
            <h4>{title}</h4>
            {digest.recent_child_words.first().map(|word| html!{<blockquote class="parent-highlight-quote"><small>{if language == "en" { "In your child's own words" } else { "孩子最近说" }}</small><p style="white-space: pre-wrap; overflow-wrap: anywhere">{word}</p></blockquote>})}
            <span class={classes!("parent-activity-state", digest.activity_finished.then_some("finished"))}>
                {if digest.activity_finished {if language == "en" { "Finished" } else { "已结束" }} else {if language == "en" { "In progress" } else { "进行中" }}}
            </span>
        </>}}}
    </section>}
}

fn render_growth_clues(digest: &ParentDigest, language: &str) -> Html {
    html! {<section class="parent-record-card parent-growth-card" aria-labelledby="parent-growth-title">
        <div class="parent-section-label"><span>{icon("heart")}</span><h3 id="parent-growth-title">{if language == "en" { "Companion preferences" } else { "陪伴偏好" }}</h3></div>
        {if digest.companion_preferences.is_empty() {
            empty_message(language, "还没有保存的陪伴偏好。", "No companion preferences have been saved yet.")
        } else {html!{<blockquote class="parent-highlight-quote parent-preference-quote"><small>{if language == "en" { "Saved for future companion time" } else { "用于今后的陪伴" }}</small><p>{&digest.companion_preferences[0]}</p></blockquote>}}}
    </section>}
}

fn render_child_words(digest: &ParentDigest, language: &str) -> Html {
    if digest.recent_child_words.len() <= 1 {
        return Html::default();
    }
    html! {<section class="parent-record-card parent-words-card" aria-labelledby="parent-words-title">
        <div class="parent-section-label"><span>{icon("chat")}</span><h3 id="parent-words-title">{if language == "en" { "More from your child" } else { "更多孩子原话" }}</h3><small>{if language == "en" { "Recorded words only" } else { "仅展示记录中的原话" }}</small></div>
        <ul class="parent-child-words">{for digest.recent_child_words.iter().skip(1).take(2).map(|word| html!{<li><span aria-hidden="true">{"“"}</span><p style="white-space: pre-wrap; overflow-wrap: anywhere">{word}</p></li>})}</ul>
    </section>}
}

fn render_records(digest: Option<&ParentDigest>, language: &str) -> Html {
    let Some(digest) = digest else {
        return html! {<section class="parent-records-empty" role="status"><span>{icon("book")}</span><div><h3>{if language == "en" { "Records unavailable" } else { "暂时无法读取陪伴记录" }}</h3><p>{if language == "en" { "Please try again shortly." } else { "请稍后重试。" }}</p></div></section>};
    };
    if !digest.has_records {
        return html! {<section class="parent-records-empty" role="status"><span>{icon("book")}</span><div><h3>{if language == "en" { "No companion records yet" } else { "还没有陪伴记录" }}</h3><p>{if language == "en" { "Activities and your child's words will appear here." } else { "活动和孩子原话会显示在这里。" }}</p></div></section>};
    }
    html! {<div class="parent-record-grid">
        {render_activity(digest, language)}
        {render_growth_clues(digest, language)}
        {render_child_words(digest, language)}
    </div>}
}

#[derive(Properties, PartialEq)]
pub struct ParentRecordsPageProps {
    pub parent_digest: Value,
    #[prop_or_default]
    pub evidence_invalidation: u64,
    #[prop_or_default]
    pub on_evidence_revoked: Callback<ForgetOwner>,
    #[prop_or_default]
    pub answer_owner: Option<ForgetOwner>,
    #[prop_or_default]
    pub evidence_owner: Option<ForgetOwner>,
    #[prop_or(true)]
    pub online: bool,
    #[prop_or_default]
    pub refresh: u64,
    #[prop_or_default]
    pub capabilities: Value,
    #[prop_or_default]
    pub on_recovery_applied: Callback<(ForgetOwner, Value)>,
    pub ui_language: String,
}

#[function_component(ParentRecordsPage)]
pub fn parent_records_page(props: &ParentRecordsPageProps) -> Html {
    let language = props.ui_language.as_str();
    let digest = props
        .online
        .then(|| ParentDigest::from_value(&props.parent_digest))
        .flatten();
    let child_name = digest
        .as_ref()
        .map(|digest| digest.child_name.as_str())
        .filter(|name| !name.is_empty());
    html! {<section class="parent-records-page activity-page" aria-labelledby="parent-records-page-title">
        <header class="activity-page-heading">
            <h1 id="parent-records-page-title">{if language == "en" { "Growth records" } else { "成长记录" }}</h1>
            <p>{if language == "en" { "Companion activities and your child's own words." } else { "陪伴活动与孩子原话。" }}</p>
        </header>
        <div class="parent-center parent-records-page-card">
            <div class="parent-child-heading">
                <span class="parent-child-avatar">{child_name.and_then(|name| name.chars().next()).map(|initial| html!{{initial}}).unwrap_or_else(|| icon("heart"))}</span>
                <div><small>{if language == "en" { "Child" } else { "孩子" }}</small><h3>{child_name.unwrap_or(if language == "en" { "No child selected" } else { "尚未选择孩子" })}</h3></div>
            </div>
            {render_records(digest.as_ref(), language)}
            {parent_answers(props.answer_owner.as_ref(),language,props.online,props.refresh,props.evidence_invalidation,&props.capabilities,props.on_recovery_applied.clone(),props.on_evidence_revoked.clone())}
            {parent_demonstrations(props.evidence_owner.as_ref().or(props.answer_owner.as_ref()),language,props.online,props.refresh,props.evidence_invalidation,&props.capabilities)}
        </div>
    </section>}
}

#[function_component(ParentCenter)]
pub fn parent_center(props: &ParentCenterProps) -> Html {
    let language = props.ui_language.as_str();
    let digest = props
        .online
        .then(|| ParentDigest::from_value(&props.parent_digest))
        .flatten();
    let child_name = digest
        .as_ref()
        .map(|digest| digest.child_name.as_str())
        .filter(|name| !name.is_empty());
    let settings_disabled = props.settings_disabled;
    html! {<section class="parent-center" aria-labelledby="parent-center-title">
        <header class="parent-center-header">
            <span class="parent-center-mark">{icon("heart")}</span>
            <div><small>{if language == "en" { "FAMILY" } else { "家庭" }}</small><h2 id="parent-center-title">{if language == "en" { "Parent center" } else { "家长中心" }}</h2><p>{if language == "en" { "Companion records and settings" } else { "陪伴记录与设置" }}</p></div>
            <button class="icon-button parent-center-close" aria-label={if language == "en" { "Close parent center" } else { "关闭家长中心" }} onclick={props.on_close.clone()}>{icon("close")}</button>
        </header>
        <div class="parent-child-heading">
            <span class="parent-child-avatar">{child_name.and_then(|name| name.chars().next()).map(|initial| html!{{initial}}).unwrap_or_else(|| icon("heart"))}</span>
            <div><small>{if language == "en" { "Child" } else { "孩子" }}</small><h3>{child_name.unwrap_or(if language == "en" { "No child selected" } else { "尚未选择孩子" })}</h3></div>
            <button class="text-button parent-all-records" onclick={props.on_records.clone()}>{icon("history")}{if language == "en" { "All records" } else { "全部记录" }}</button>
        </div>
        {render_records(digest.as_ref(), language)}
            {parent_answers(props.answer_owner.as_ref(),language,props.online,props.refresh,props.evidence_invalidation,&props.capabilities,props.on_recovery_applied.clone(),props.on_evidence_revoked.clone())}
            {parent_demonstrations(props.privacy_owner.as_ref().or(props.answer_owner.as_ref()),language,props.online,props.refresh,props.evidence_invalidation,&props.capabilities)}
        <section class="parent-companion-settings" aria-labelledby="parent-settings-title">
            <div class="parent-section-label"><span>{icon("settings")}</span><h3 id="parent-settings-title">{if language == "en" { "Companion settings" } else { "陪伴设置" }}</h3></div>
            <p class="parent-section-intro">{if language == "en" { "Adjust Xiao Yu's explanations and read-aloud voice." } else { "调整小宇的讲解与朗读方式。" }}</p>
            <div class="parent-setting-grid">
                <label><span>{if language == "en" { "Guidance" } else { "引导方式" }}</span><SelectControl label={if language == "en" { "Guidance" } else { "引导方式" }} value={props.help_style.clone()} disabled={settings_disabled} onchange={props.on_help_style.clone()}><option value="one_step">{if language == "en" { "One step at a time" } else { "一次一步" }}</option><option value="direct">{if language == "en" { "Direct explanation" } else { "直接解释" }}</option><option value="guided">{if language == "en" { "A little guidance" } else { "适量提示" }}</option></SelectControl></label>
                <label><span>{if language == "en" { "Reading style" } else { "阅读表达" }}</span><SelectControl label={if language == "en" { "Reading style" } else { "阅读表达" }} value={props.reading_level.clone()} disabled={settings_disabled} onchange={props.on_reading_level.clone()}><option value="plain">{if language == "en" { "Short, plain sentences" } else { "短句、少术语" }}</option><option value="standard">{if language == "en" { "Everyday explanation" } else { "常规说明" }}</option><option value="technical">{if language == "en" { "Detailed explanation" } else { "详细讲解" }}</option></SelectControl></label>
                <label><span>{if language == "en" { "Read-aloud pace" } else { "朗读语速" }}</span><SelectControl label={if language == "en" { "Read-aloud pace" } else { "朗读语速" }} value={props.speech_speed.clone()} disabled={settings_disabled} onchange={props.on_speech_speed.clone()}><option value="slow">{if language == "en" { "Slower" } else { "较慢" }}</option><option value="normal">{if language == "en" { "Normal" } else { "正常" }}</option><option value="fast">{if language == "en" { "Faster" } else { "较快" }}</option></SelectControl></label>
            </div>
        </section>
        {senior_teacher(props)}
        <section class="parent-privacy" aria-labelledby="parent-privacy-title">
            <span class="parent-privacy-icon">{icon("shield")}</span>
            <div><h3 id="parent-privacy-title">{if language == "en" { "Privacy and your child's data" } else { "隐私与孩子的数据" }}</h3><p>{&props.privacy_notice}</p>
                {data_flows(props)}
            </div>
            <button class="danger-link" disabled={props.clear_disabled} onclick={props.on_clear_data.clone()}>{icon("trash")}{if language == "en" { "Clear this child's learning data" } else { "清除当前孩子的学习数据" }}</button>
        </section>
    </section>}
}

fn senior_teacher(props: &ParentCenterProps) -> Html {
    if !props.omni_teaching { return Html::default(); }
    let en = props.ui_language == "en";
    let t = |zh, english| if en {english} else {zh};
    let active = props.online && props.privacy_owner.as_ref().is_some_and(ForgetOwner::valid);
    let permission = active.then_some(&props.teaching_fallback).unwrap_or(&Value::Null);
    let last = if active { props.last_teacher } else { None };
    html! {<section class="parent-senior" aria-labelledby="parent-senior-title">
        <div class="parent-section-label"><span>{icon("study")}</span><h3 id="parent-senior-title">{t("高级导师协助","Senior teacher assistance")}</h3></div>
        <p class="parent-senior-status">{crate::provider_evidence::teaching_fallback_notice(permission,en)}</p>
        {if let Some(last) = last {html!{
            <p class="parent-senior-reply"><span>{t("最近一条已显示回复","Last displayed reply")}</span>{" "}<strong>{last.name(en)}</strong>
                {last.reason(en).map(|reason| html!{<>{" "}{reason}</>})}
            </p>
        }} else {Html::default()}}
        <details class="parent-senior-manage"><summary>{t("怎样授权或撤销","Manage permission")}</summary>
            <p>{t("在 Windows 安装目录中双击 ","In your Windows installation folder, open ")}<code>{"Parent-Tutor.cmd"}</code>{t("，核对当前孩子和活动，再选择允许或撤销。授权最长四小时，只对选中的活动生效。"," and check the selected child and activity. You can allow assistance for up to four hours or withdraw it for that activity.")}</p>
            <p>{t("高级导师会收到本次提问和相关的教学文字。原始录音和图片留在本机。","The senior teacher receives the question and relevant lesson text. Original recordings and images stay on this device.")}</p>
        </details>
    </section>}
}

fn data_flows(props: &ParentCenterProps) -> Html {
    let en = props.ui_language == "en";
    let t = |zh, english| if en { english } else { zh };
    let owner = props
        .privacy_owner
        .as_ref()
        .filter(|owner| props.online && owner.valid());
    let permission = if owner.is_some() {
        &props.teaching_fallback
    } else {
        &Value::Null
    };
    let transport = props
        .teaching_request
        .as_ref()
        .map_or(Transport::Unverified, |request| {
            request.transport(owner, permission, &props.teaching_provider_request)
        });
    let shadow = crate::memory_review::shadow_notice(
        &props.memory_schedule,
        owner.map(|o| o.namespace.as_str()),
        &props.ui_language,
    );
    html! {<details class="parent-data-flows">
        <summary>{t("查看教学请求与记忆的使用情况","Teaching requests and memory use")}</summary>
        <dl>
            <dt>{t("本会话的远端教学许可","Remote teaching permission for this session")}</dt>
            <dd>{crate::provider_evidence::teaching_fallback_notice(permission, en)}</dd>
            <dt>{t("本次教学请求的远端回退","Remote fallback for this teaching request")}</dt>
            <dd data-parent-fallback-transport="true">{transport.label(en)}</dd>
            <dt>{t("可能交给远端的教学内容","Teaching content that may be sent remotely")}</dt>
            <dd>{t("使用 DeepSeek V4 Pro 回退时，教学文字、选取的近期对话、记忆、相关依据与状态信息可能传到该服务。原始图片、录音及编辑前的转写留在本机。","Fallback to DeepSeek V4 Pro may send teaching text, selected recent dialogue, memory, related evidence and status information. Original images, recordings and pre-edit transcripts stay on this workstation for this route.")}</dd>
            <dt>{t("Kimi 自动候选整理","Automatic Kimi review")}</dt>
            <dd>{t("操作者可分别为真实和模拟数据空间设置空闲时自动整理所选来源文本。","The workstation operator can schedule Kimi to review selected source text when idle, separately for real and simulated data. ")}{" "}{shadow}</dd>
            <dt>{t("主动整理当前会话","On-demand review of this session")}</dt>
            <dd>{t("即使未开启自动整理，家长或教师也可以在教师工具中主动让 Kimi 整理当前会话的来源文本。","A parent or teacher can ask Kimi to review this session’s source text in Teacher tools, including when automatic review is off.")}</dd>
            <dt>{t("保留候选摘要","Keeping suggested summaries")}</dt>
            <dd>{t("两种整理都会先产生候选摘要。每条摘要都可单独核对，选择保留后才会写入学习记忆。","Both types of review produce suggestions. Each summary enters learning memory only when a parent or teacher chooses to keep it.")}</dd>
            <dt>{t("本机记忆检索","Local memory search")}</dt>
            <dd>{t("工作台按独立的本机检索设置查找已有学习记忆。检索与 Kimi 整理、远端教学回退分别配置。","The workstation uses its own search policy to find existing learning memories. Local search, Kimi review and remote teaching fallback have separate settings.")}</dd>
        </dl>
    </details>}
}

fn parent_answers(
    owner: Option<&ForgetOwner>,
    language: &str,
    online: bool,
    refresh: u64,
    invalidation: u64,
    capabilities: &Value,
    on_applied: Callback<(ForgetOwner, Value)>,
    on_revoked: Callback<ForgetOwner>,
) -> Html {
    let Some(owner) = owner.filter(|o| o.valid()) else {
        return Html::default();
    };
    let english = language == "en";
    html! {<>
        <LearningQuestion owner={owner.clone()} teacher={false} read_only={true} english={english} writable={false} online={online}
            refresh={refresh} invalidation={invalidation} capabilities={capabilities.clone()} on_saved={Callback::noop()} on_evidence_revoked={on_revoked.clone()}/>
        {if online {parent_evidence_history(owner,english,refresh,invalidation,capabilities)}else{Html::default()}}
        <RecoveryRecords owner={owner.clone()} operation={Operation::Forget} refresh={refresh} on_applied={on_applied} on_evidence_revoked={on_revoked.clone()} english={english} online={online} available={submission_recovery::forget_available(&capabilities["forget_confirmation"])}/>
        <RecoveryRecords owner={owner.clone()} operation={Operation::Answer} refresh={refresh} invalidation={invalidation} on_evidence_revoked={on_revoked} english={english} online={online} available={submission_recovery::available(&capabilities["submission_recovery"])}/>
    </>}
}

fn parent_demonstrations(
    owner: Option<&ForgetOwner>,
    language: &str,
    online: bool,
    refresh: u64,
    invalidation: u64,
    capabilities: &Value,
) -> Html {
    let capability = &capabilities["learning_evidence"];
    let Some(owner) = owner.filter(|o| {
        o.valid()
            && online
            && capability["available"] == true
            && capability["contract_version"] == "learning_evidence_v2"
    }) else {
        return Html::default();
    };
    html! {<crate::demonstration_evidence::DemonstrationHistory owner={owner.clone()} english={language=="en"} refresh={refresh} invalidation={invalidation}/>}
}

#[derive(Properties, PartialEq)]
pub(crate) struct RecoveryRecordProps {
    pub owner: ForgetOwner,
    pub operation: Operation,
    #[prop_or_default]
    pub refresh: u64,
    #[prop_or_default]
    pub invalidation: u64,
    #[prop_or_default]
    pub on_applied: Callback<(ForgetOwner, Value)>,
    #[prop_or_default]
    pub on_evidence_revoked: Callback<ForgetOwner>,
    pub available: bool,
    pub online: bool,
    pub english: bool,
}
pub(crate) enum RecordMsg {
    Open,
    Select(SavedIntent),
    Check,
    Dismiss,
    Result(Attempt, Result<(u16, Value), String>),
}

#[derive(Debug, PartialEq)]
enum RecordRefresh {
    LocalDirectory,
    AcceptedAnswer,
    None,
}
impl RecordRefresh {
    fn for_selection(operation: Operation, status: Option<Status>, open: bool) -> Self {
        match (operation, status, open) {
            (_, None, _) => Self::LocalDirectory,
            (Operation::Answer, Some(Status::Accepted), true) => Self::AcceptedAnswer,
            _ => Self::None,
        }
    }
}

pub(crate) struct RecoveryRecords {
    recovery: Recovery,
    entries: Result<Vec<SavedIntent>, RecoveryError>,
    reading: Option<Attempt>,
    open: bool,
    error: Option<RecoveryError>,
}
impl RecoveryRecords {
    fn new(p: &RecoveryRecordProps) -> Self {
        let mut recovery = Recovery::new(p.operation);
        let error = recovery.restore(&p.owner).err();
        let entries = recovery.saved_intents(&p.owner);
        Self {
            recovery,
            entries,
            open: false,
            reading: None,
            error,
        }
    }
    fn refresh(&mut self, ctx: &Context<Self>) {
        let p = ctx.props();
        match RecordRefresh::for_selection(p.operation, self.recovery.status(), self.open) {
            RecordRefresh::LocalDirectory => {
                // Another tab can add or remove a reference while this page is mounted.
                self.entries = self.recovery.saved_intents(&p.owner);
            }
            RecordRefresh::AcceptedAnswer => {
                self.check(ctx, true);
            }
            RecordRefresh::None => {}
        }
    }
    fn check(&mut self, ctx: &Context<Self>, accepted_only: bool) -> bool {
        let p = ctx.props();
        if !p.online || self.reading.is_some() {
            return false;
        }
        let attempt = if accepted_only {
            self.recovery.begin_accepted_read(&p.owner, p.available)
        } else {
            self.recovery.begin_read(&p.owner, p.available)
        };
        let Some(a) = attempt else {
            return false;
        };
        self.reading = Some(a.clone());
        let body = a.read_body();
        let path = a.read_path();
        ctx.link().send_future(async move {
            RecordMsg::Result(a, request(path, "POST", Some(body)).await)
        });
        true
    }
}
impl Component for RecoveryRecords {
    type Message = RecordMsg;
    type Properties = RecoveryRecordProps;
    fn create(ctx: &Context<Self>) -> Self {
        Self::new(ctx.props())
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        let p = ctx.props();
        if old.owner != p.owner || old.operation != p.operation {
            *self = Self::new(p);
        } else {
            if old.invalidation != p.invalidation
                && p.operation == Operation::Answer
                && self.recovery.invalidate_read_result()
            {
                self.reading = None;
                // Only an already open, selected entry may be rechecked. The
                // activity notice grants no write or cross-tab recovery claim.
                if self.open {
                    self.check(ctx, false);
                }
            }
            if old.refresh != p.refresh || (!old.online && p.online) {
                self.refresh(ctx);
            }
        }
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: RecordMsg) -> bool {
        let p = ctx.props();
        match msg {
            RecordMsg::Open => {
                self.open = !self.open;
                if self.open {
                    self.error = self.recovery.restore(&p.owner).err();
                    self.refresh(ctx);
                }
            }
            RecordMsg::Select(item)
                if self.reading.is_none() && self.recovery.status().is_none() =>
            {
                self.error = self.recovery.select_saved(&p.owner, &item).err();
                if self.error.is_none() {
                    self.check(ctx, false);
                }
            }
            RecordMsg::Check => return self.check(ctx, false),
            RecordMsg::Dismiss if self.reading.is_none() => {
                self.error = self.recovery.dismiss().err();
                self.entries = self.recovery.saved_intents(&p.owner);
            }
            RecordMsg::Result(a, result) if self.reading.as_ref() == Some(&a) => {
                self.reading = None;
                let previous = self.recovery.status();
                let (code, reply) = result.unwrap_or((0, Value::Null));
                if !self.recovery.finish_read(&a, code, &reply) {
                    return false;
                }
                if previous != Some(Status::Revoked)
                    && self.recovery.status() == Some(Status::Revoked)
                {
                    p.on_evidence_revoked.emit(p.owner.clone());
                }
                if p.operation == Operation::Forget
                    && self.recovery.status() == Some(Status::Accepted)
                {
                    if let Some(impact) = reply.get("impact") {
                        p.on_applied.emit((p.owner.clone(), impact.clone()));
                    }
                }
            }
            _ => return false,
        };
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let p = ctx.props();
        let t = |zh, en| if p.english { en } else { zh };
        let forget = p.operation == Operation::Forget;
        let entries = self.entries.as_deref().unwrap_or_default();
        let error = self.error.or_else(|| self.entries.as_ref().err().copied());
        // Fresh tabs have no write claim. Reveal a saved intent only after an explicit choice.
        if entries.is_empty() && self.recovery.status().is_none() && error.is_none() && !self.open {
            return Html::default();
        }
        let status = self.recovery.status();
        let busy = self.reading.is_some();
        html! {<section class="parent-record-card" data-recovery-operation={if forget{"forget"}else{"answer"}}>
            <button type="button" class="text-button" aria-expanded={self.open.to_string()} onclick={ctx.link().callback(|_|RecordMsg::Open)}>{
                if forget{t("核对以前的遗忘确认","Check a previous forget confirmation")}else{t("核对以前的作答提交","Check a previous answer submission")}}</button>
            {if self.open{html!{<>
                {error.map(|e|html!{<p role="status">{e.message(p.english)}</p>}).unwrap_or_default()}
                {if let Some(status)=status{let msg=match status{
                    Status::Accepted=>t("服务已核实，这次提交已完成。","The service verified that this submission was completed."),
                    Status::Changed=>t("服务已核实，另一份确认改变了该目标，本次未执行。","The service verified that another confirmation changed the target. This one was not applied."),
                    Status::Revoked=>t("本次提交的来源已撤回。","The source for this submission was withdrawn."),
                    _ if !p.available=>t("此版本无法按这次提交核对。结果仍不确定。","This service version cannot check this submission. Its outcome remains unknown."),
                    _=>t("本次提交尚待核对。","This submission is awaiting verification."),
                };html!{<><p role="status">{if busy{t("正在只读核对…","Checking the receipt…")}else{msg}}</p>
                    {if forget && status == Status::Accepted {self.recovery.forget_demonstration_impact(p.english).map(|message|html!{<p>{message}</p>}).unwrap_or_default()}else{Html::default()}}
                    {if status.unresolved() && p.available{html!{<button type="button" class="secondary" disabled={busy || !p.online || !self.recovery.can_read()} onclick={ctx.link().callback(|_|RecordMsg::Check)}>{t("查询原提交","Check original submission")}</button>}}else{Html::default()}}
                    <button type="button" class="text-button" disabled={busy} onclick={ctx.link().callback(|_|RecordMsg::Dismiss)}>{t("移除此设备的核对记录","Remove this recovery record from this device")}</button></>}}
                else if entries.is_empty() && error.is_some(){Html::default()}
                else if entries.is_empty(){html!{<p>{t("此设备没有需要核对的提交。","There are no saved submissions to check on this device.")}</p>}}
                else{html!{<ul>{for entries.iter().enumerate().map(|(i,item)|{
                    let item=item.clone();let when=local_time(item.created_ms());
                    html!{<li><button type="button" class="text-button" disabled={busy || !p.online} onclick={ctx.link().callback(move |_|RecordMsg::Select(item.clone()))}>{format!("{} {} · {}",t("核对记录","Check record"),i+1,when)}</button></li>}
                })}</ul>}}}
            </>}}else{Html::default()}}
        </section>}
    }
}
#[cfg(target_arch = "wasm32")]
fn local_time(ms: i64) -> String {
    use wasm_bindgen::JsValue;
    if !(0..=8_640_000_000_000_000i64).contains(&ms) {
        return String::new();
    }
    js_sys::Date::new(&JsValue::from_f64(ms as f64))
        .to_iso_string()
        .as_string()
        .unwrap_or_default()
}
#[cfg(not(target_arch = "wasm32"))]
fn local_time(ms: i64) -> String {
    ms.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refreshing_parent_records_lists_local_choices_and_checks_only_an_open_accepted_answer() {
        use RecordRefresh::{AcceptedAnswer, LocalDirectory};
        for open in [false, true] {
            for operation in [Operation::Answer, Operation::Forget] {
                assert_eq!(
                    RecordRefresh::for_selection(operation, None, open),
                    LocalDirectory
                );
                for status in [
                    Status::Pending,
                    Status::Unknown,
                    Status::Revoked,
                    Status::Changed,
                ] {
                    assert_eq!(
                        RecordRefresh::for_selection(operation, Some(status), open),
                        RecordRefresh::None
                    );
                }
            }
            assert_eq!(
                RecordRefresh::for_selection(Operation::Forget, Some(Status::Accepted), open),
                RecordRefresh::None
            );
        }
        assert_eq!(
            RecordRefresh::for_selection(Operation::Answer, Some(Status::Accepted), true),
            AcceptedAnswer
        );
        assert_eq!(
            RecordRefresh::for_selection(Operation::Answer, Some(Status::Accepted), false),
            RecordRefresh::None
        );
    }

    #[test]
    fn teaching_permission_is_reported_without_an_answer_api_and_clears_offline() {
        let mut props = yew::props!(ParentCenterProps {
            parent_digest: Value::Null,
            ui_language: "en".to_owned(),
            help_style: String::new(),
            reading_level: String::new(),
            speech_speed: String::new(),
            privacy_notice: String::new(),
            settings_disabled: false,
            clear_disabled: false,
            on_close: Callback::noop(),
            on_help_style: Callback::noop(),
            on_reading_level: Callback::noop(),
            on_speech_speed: Callback::noop(),
            on_clear_data: Callback::noop(),
            on_records: Callback::noop(),
            privacy_owner: Some(ForgetOwner {
                namespace: "simulator".into(),
                learner_id: "learner".into(),
                session_id: "session".into(),
                activity_id: "story".into(),
                generation: 2,
                learner_epoch: 0
            }),
            teaching_fallback: serde_json::json!({"version":"teaching_fallback_permission_v1",
                "purpose":"ordinary_teaching_omni_to_deepseek","configuration_checked":true,
                "current_session":{"all_future_requests_in_session":false,"unexpired_request_grants":1}}),
        });
        assert!(props.answer_owner.is_none() && props.capabilities.is_null());
        let render = |props: &ParentCenterProps| format!("{:?}", data_flows(props));
        assert!(render(&props).contains("individually authorized"));
        assert!(render(&props).contains(Transport::Unverified.label(true)));
        props.online = false;
        assert!(render(&props).contains("could not confirm whether this session permits"));
        assert!(!render(&props).contains("individually authorized"));
    }

    #[test]
    fn activity_title_uses_the_digest_without_guessing_from_child_words() {
        let mut digest = ParentDigest::from_value(&serde_json::json!({
            "schema_version": 1, "child_name": "Synthetic child",
            "activity_title": "A different recorded activity", "activity_finished": false,
            "recent_child_words": [crate::companion_activity::ACTIVITIES[0].prompt_en],
            "companion_preferences": [], "has_records": true
        }))
        .unwrap();
        assert_eq!(
            activity_title(&digest, "en"),
            "A different recorded activity"
        );
        assert_eq!(
            activity_title(&digest, "zh"),
            "A different recorded activity"
        );
        digest.activity_title.clear();
        assert_eq!(activity_title(&digest, "zh"), "陪伴时光");
        assert_eq!(activity_title(&digest, "en"), "Companion time");
    }

    #[test]
    fn parent_quotes_keep_the_childs_original_spacing() {
        let digest=ParentDigest::from_value(&serde_json::json!({"schema_version":1,"child_name":"Child","activity_title":"Story","activity_finished":false,"recent_child_words":["  2/5\n","  "],"companion_preferences":[],"has_records":true})).unwrap();
        assert_eq!(digest.recent_child_words, vec!["  2/5\n"]);
    }
    #[test]
    fn one_confirmed_child_utterance_is_displayable_without_a_legacy_goal_title() {
        let digest = ParentDigest::from_value(&serde_json::json!({
            "schema_version": 1, "child_name": "Synthetic child", "activity_title": "",
            "activity_finished": false, "recent_child_words": ["让小鲸鱼去找月亮"],
            "companion_preferences": [], "has_records": true
        }))
        .unwrap();
        assert!(digest.has_activity_record());
        assert_eq!(activity_title(&digest, "zh"), "陪伴时光");
        assert_eq!(
            digest.recent_child_words.first().map(String::as_str),
            Some("让小鲸鱼去找月亮")
        );
    }
}
