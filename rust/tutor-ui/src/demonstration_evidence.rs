//! Parent-only evidence of the virtual companion's actions, independently paged by E.
use crate::{
    api::request,
    companion_activity::ActivityKind,
    forget_preview_state::ForgetOwner,
    scene_workflow::{counter, id, TaskRef},
    submission_recovery::sha256,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use yew::prelude::*;

const LIMIT: usize = 16;
type Key = (String, u64);

fn event_key(v: &Value) -> Option<Key> {
    Some((
        id(&v["event_id"])?.to_owned(),
        counter(&v["event_version"]).filter(|n| *n > 0)?,
    ))
}

fn words(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| !s.trim().is_empty())
}

#[derive(Clone, Debug, PartialEq)]
enum Playback {
    Pcm,
    Sapi,
}
#[derive(Clone, Debug, PartialEq)]
struct Link {
    question: Key,
    question_text: String,
    shown_hint: Option<String>,
    playback: Option<Playback>,
}

fn link(
    item: &Value,
    activity: &str,
    demonstration_generation: u64,
    current_generation: Option<u64>,
) -> Option<Link> {
    let question = &item["question"];
    if question["activity_id"] != activity {
        return None;
    }
    let mut result = Link {
        question: event_key(question)?,
        question_text: words(&question["text"])?.to_owned(),
        shown_hint: None,
        playback: None,
    };
    match item["relation"].as_str()? {
        "question_bound_at_first_step"
            if item.get("hint").is_none() && item.get("playback").is_none() => {}
        "co_cited_in_displayed_hint" => {
            let hint = &item["hint"];
            let text = words(&hint["text"])?;
            let seq = hint.get("sequence")?;
            let generation = counter(&hint["generation"])?;
            if generation < demonstration_generation
                || current_generation.is_some_and(|current| generation > current)
            {
                return None;
            }
            let source_matches = match hint["source"].as_str()? {
                "shown_whole_turn" => seq.is_null(),
                "shown_segment" => counter(seq).is_some_and(|seq| seq < 12),
                _ => false,
            };
            if hint["subject"] != "tutor_text"
                || hint["version"] != 1
                || hint["delivery"] != "shown"
                || id(&hint["turn_id"]).is_none()
                || hint["digest"] != sha256(text.as_bytes())
                || !source_matches
            {
                return None;
            }
            let prior = item.get("preceding_answer")?;
            if !prior.is_null() && event_key(prior).is_none() {
                return None;
            }
            result.shown_hint = Some(text.to_owned());
            let audio = item.get("playback")?;
            if !audio.is_null() {
                if audio["subject"] != "audio_engine"
                    || audio["source"] != "segment_speech_started_receipt"
                    || audio["version"] != 1
                    || audio["speaker_output_measured"] != false
                    || counter(&audio["generation"])? != generation
                    || counter(seq).is_none()
                    || audio["sequence"] != *seq
                    || !counter(&audio["audio_epoch"]).is_some_and(|n| n > 0)
                    || ["request_id", "attempt_id", "playback_id"]
                        .iter()
                        .any(|k| id(&audio[*k]).is_none())
                {
                    return None;
                }
                result.playback = Some(
                    match (audio["engine_kind"].as_str()?, audio["milestone"].as_str()?) {
                        ("qwen_pcm" | "cosy_pcm" | "omni_pcm", "first_callback_submission") => Playback::Pcm,
                        ("sapi", "sapi_speak_accepted") => Playback::Sapi,
                        _ => return None,
                    },
                );
            }
        }
        _ => return None,
    }
    Some(result)
}

#[derive(Clone, Debug, PartialEq)]
struct Record {
    key: Key,
    activity: String,
    target: String,
    task: String,
    recorded: String,
    steps: usize,
    observation: u64,
    layout: u64,
    waved: bool,
    links: Vec<Link>,
    more_links: bool,
}

impl Record {
    fn parse(row: &Value, owner: &ForgetOwner) -> Option<Self> {
        let key = event_key(row)?;
        let simulated = owner.namespace == "simulator";
        let fact = &row["demonstration"];
        let scope = &fact["identity"];
        // Session names follow the Core identity contract, not the ASCII object-id contract.
        // TaskRef below checks the original UTF-8 identity before it becomes evidence.
        let session = row["session_id"].as_str()?;
        let activity = id(&row["activity_id"])?;
        let generation = scope["generation"].as_i64().filter(|n| *n >= 0)?;
        let epoch = scope["learner_epoch"]
            .as_i64()
            .filter(|n| (0..=owner.learner_epoch).contains(n))?;
        let historical = ForgetOwner {
            session_id: session.into(),
            activity_id: activity.into(),
            learner_epoch: epoch,
            generation,
            ..owner.clone()
        };
        if key.1 != 1
            || scope != &historical.wire()
            || (session == owner.session_id
                && (activity != owner.activity_id
                    || (epoch == owner.learner_epoch && generation > owner.generation)))
            || row["fact_subject"] != "virtual_companion"
            || row["evidence_kind"] != "virtual_demonstration"
            || row["event_kind"] != "companion_demonstration"
            || row["interpretation_status"] != "verified_execution"
            || row["source_type"]
                != if simulated {
                    "simulated"
                } else {
                    "core_scene_execution"
                }
            || row["synthetic"] != simulated
            || row["assessment"] != json!({"status":"ungraded","grading_source":null})
            || row["source_refs"] != json!([{"event_id":key.0, "event_version":key.1}])
            || fact["demonstration_record_version"] != 1
            || fact["subject"] != "virtual_companion"
            || fact["termination"]
                != json!({"status":"completed","reason":"task_postconditions_satisfied","core_reason":null})
        {
            return None;
        }
        let mut identity = scope.clone();
        identity.as_object_mut()?.remove("activity_id");
        let wire_owner = json!({"protocol_version":fact["contract_version"],"expected_identity":identity,
            "scope":{"activity_id":activity},"renderer":fact["renderer"],"backend":fact["backend"]});
        TaskRef::from_parts(&wire_owner, &fact["task_id"], &identity, activity)?;
        let execution_key = json!([
            fact["contract_version"],
            wire_owner,
            fact["task_id"],
            fact["terminal_step_id"]
        ]);
        if key.0
            != format!(
                "event_scene_{}",
                sha256(&serde_json::to_vec(&execution_key).ok()?)
            )
        {
            return None;
        }
        let steps = fact["steps"]
            .as_array()
            .filter(|s| !s.is_empty() && s.len() <= 64)?;
        let mut seen = HashSet::new();
        let mut observation = 0;
        for (index, step) in steps.iter().enumerate() {
            let seq = counter(&step["observation_seq"])?;
            if !seen.insert(id(&step["step_id"])?)
                || seq <= observation
                || counter(&step["tick"]).is_none()
                || counter(&step["layout_revision"])
                    .filter(|r| *r > 0)
                    .is_none()
            {
                return None;
            }
            observation = seq;
            match (step["kind"].as_str()?, step["source"].as_str()?) {
                ("approach_entity" | "face_entity", "accepted_scene_observation") => {}
                ("wave", "c1_renderer_completed")
                    if index + 1 == steps.len()
                        && id(&step["c1_execution_id"]).is_some()
                        && counter(&step["c1_receipt_seq"]).is_some_and(|n| n >= 2) => {}
                _ => return None,
            }
        }
        let last = steps.last()?;
        let end = &fact["postconditions"];
        let waved = last["kind"] == "wave";
        if fact["terminal_step_id"] != last["step_id"]
            || end["arrived"] != true
            || end["facing"] != true
            || end["source"] != "accepted_scene_observation"
            || end["wave"] != if waved { "verified" } else { "not_requested" }
            || ["observation_seq", "tick", "layout_revision"]
                .iter()
                .any(|k| end[*k] != last[*k])
        {
            return None;
        }
        let relations = &row["links"];
        let links = relations["items"]
            .as_array()
            .filter(|items| items.len() <= 16)?
            .iter()
            .map(|r| {
                link(
                    r,
                    activity,
                    generation as u64,
                    (session == owner.session_id && epoch == owner.learner_epoch)
                        .then_some(owner.generation as u64),
                )
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            key,
            activity: words(&row["activity_kind"])?.to_owned(),
            target: id(&fact["target_entity_id"])?.to_owned(),
            task: id(&fact["task_id"])?.to_owned(),
            recorded: words(&row["recorded_at"])?.to_owned(),
            steps: steps.len(),
            observation,
            layout: counter(&end["layout_revision"])?,
            waved,
            links,
            more_links: relations["has_more"].as_bool()?,
        })
    }
}

#[derive(Debug, PartialEq)]
enum Report {
    Missing,
    Page {
        rows: Vec<Record>,
        next: Option<i64>,
    },
}

fn parse_page(reply: &Value, owner: &ForgetOwner, before: Option<i64>) -> Option<Report> {
    if !owner.valid()
        || reply["schema_version"] != 2
        || reply["identity"] != owner.wire()
        || reply["ability_assessment"] != "not_inferred"
    {
        return None;
    }
    let Some(page) = reply.get("demonstrations") else {
        return Some(Report::Missing);
    };
    if page["schema_version"] != 1 {
        return None;
    }
    let wire = page["records"].as_array().filter(|r| r.len() <= LIMIT)?;
    let cursor = page.get("next_before")?;
    let next = match page["has_more"].as_bool()? {
        true if wire.len() == LIMIT => Some(
            cursor
                .as_i64()
                .filter(|n| *n > 0 && before.is_none_or(|old| *n < old))?,
        ),
        false if cursor.is_null() => None,
        _ => return None,
    };
    let mut indices = HashMap::new();
    let mut rows = Vec::new();
    for value in wire {
        let row = Record::parse(value, owner)?;
        if let Some(i) = indices.get(&row.key) {
            if rows.get(*i) != Some(&row) {
                return None;
            }
        } else {
            indices.insert(row.key.clone(), rows.len());
            rows.push(row);
        }
    }
    Some(Report::Page { rows, next })
}

fn query(owner: &ForgetOwner, before: Option<i64>) -> Value {
    json!({"schema_version":2,"identity":owner.wire(),"before":before,"limit":LIMIT})
}

#[derive(Properties, PartialEq)]
pub(crate) struct Props {
    pub owner: ForgetOwner,
    pub english: bool,
    pub refresh: u64,
    pub invalidation: u64,
}

pub(crate) enum Msg {
    Open,
    Close,
    Next,
    Previous,
    Returned(u64, Result<(u16, Value), String>),
}

#[derive(Default)]
pub(crate) struct DemonstrationHistory {
    open: bool,
    busy: bool,
    sequence: u64,
    before: Option<i64>,
    earlier: Vec<(Option<i64>, Vec<Key>)>,
    report: Option<Report>,
}

impl DemonstrationHistory {
    fn reset(&mut self) {
        *self = Self {
            sequence: self.sequence.wrapping_add(1),
            ..Self::default()
        };
    }
    fn invalidate_page(&mut self) {
        self.report = None;
        self.before = None;
        self.earlier.clear();
        self.sequence = self.sequence.wrapping_add(1);
        self.busy = false;
    }
    fn begin_read(&mut self) -> Option<u64> {
        if !self.open || self.busy {
            return None;
        }
        self.busy = true;
        self.sequence = self.sequence.wrapping_add(1);
        Some(self.sequence)
    }
    fn load(&mut self, ctx: &Context<Self>) {
        let Some(seq) = self.begin_read() else {
            return;
        };
        let body = query(&ctx.props().owner, self.before);
        ctx.link().send_future(async move {
            Msg::Returned(
                seq,
                request("/api/learning/evidence", "POST", Some(body)).await,
            )
        });
    }
    fn accept(&mut self, seq: u64, report: Option<Report>) -> bool {
        if !self.open || !self.busy || self.sequence != seq {
            return false;
        }
        self.busy = false;
        self.report = report;
        if let Some(Report::Page { rows, .. }) = &mut self.report {
            let seen: HashSet<_> = self.earlier.iter().flat_map(|(_, keys)| keys).collect();
            rows.retain(|row| !seen.contains(&row.key));
        }
        true
    }
}

impl Component for DemonstrationHistory {
    type Message = Msg;
    type Properties = Props;
    fn create(_: &Context<Self>) -> Self {
        Self::default()
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Props) -> bool {
        if old.owner != ctx.props().owner {
            self.reset();
        } else if self.open && old.invalidation != ctx.props().invalidation {
            // A verified withdrawal immediately hides every old row and fences its in-flight reply.
            self.invalidate_page();
            self.load(ctx);
        } else if self.open && old.refresh != ctx.props().refresh {
            // Ordinary polling preserves the current DOM and never discards a slow valid read.
            self.load(ctx);
        }
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Close => self.reset(),
            Msg::Open if !self.busy => {
                self.reset();
                self.open = true;
                self.load(ctx);
            }
            Msg::Next if self.open && !self.busy => {
                let Some(Report::Page {
                    rows,
                    next: Some(next),
                }) = &self.report
                else {
                    return false;
                };
                self.earlier
                    .push((self.before, rows.iter().map(|r| r.key.clone()).collect()));
                self.before = Some(*next);
                self.report = None;
                self.load(ctx);
            }
            Msg::Previous if self.open && !self.busy => {
                let Some((before, _)) = self.earlier.pop() else {
                    return false;
                };
                self.before = before;
                self.report = None;
                self.load(ctx);
            }
            Msg::Returned(seq, result) if self.open && self.busy && seq == self.sequence => {
                let page = result
                    .ok()
                    .filter(|(code, _)| *code == 200)
                    .and_then(|(_, v)| parse_page(&v, &ctx.props().owner, self.before));
                return self.accept(seq, page);
            }
            _ => return false,
        }
        true
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let en = ctx.props().english;
        let t = |zh, english| if en { english } else { zh };
        let open = self.open;
        html! {<section class="question-history" data-parent-demonstrations="true">
            <button class="text-button" type="button" aria-expanded={open.to_string()}
                onclick={ctx.link().callback(move |_| if open {Msg::Close}else{Msg::Open})}>
                {if open {t("收起小宇的演示记录","Close Xiao Yu’s demonstrations")}else{t("查看小宇的演示记录","View Xiao Yu’s demonstrations")}}</button>
            {if open {html!{<>
                <h4>{t("小宇的场景演示","Xiao Yu’s scene demonstrations")}</h4>
                {if self.busy {html!{<p role="status">{t("正在核对演示记录…","Checking the demonstration records…")}</p>}}else{Html::default()}}
                {match &self.report {
                    Some(Report::Missing)=>html!{<p role="status">{t("此服务版本未提供演示记录。","This service version does not provide demonstration records.")}</p>},
                    Some(Report::Page{rows,..}) if rows.is_empty()=>html!{<p role="status">{t("本页没有可核对的演示记录。","There are no verified demonstrations on this page.")}</p>},
                    Some(Report::Page{rows,..})=>html!{<ol class="parent-process-records">{for rows.iter().map(|r|render_record(r,en,ctx.props().owner.namespace=="simulator"))}</ol>},
                    None if self.busy=>Html::default(),
                    None=>html!{<p role="status">{t("暂时无法核对这些演示。","These demonstrations could not be verified.")}
                        <button type="button" class="text-button" onclick={ctx.link().callback(|_|Msg::Open)}>{t("重新读取","Reload demonstrations")}</button></p>}
                }}
                {if !self.earlier.is_empty(){html!{<button type="button" disabled={self.busy} onclick={ctx.link().callback(|_|Msg::Previous)}>{t("上一页演示","Previous demonstrations")}</button>}}else{Html::default()}}
                {if matches!(self.report,Some(Report::Page{next:Some(_),..})){html!{<button type="button" disabled={self.busy} onclick={ctx.link().callback(|_|Msg::Next)}>{t("下一页演示","Next demonstrations")}</button>}}else{Html::default()}}
            </>}}else{Html::default()}}
        </section>}
    }
}

fn render_record(r: &Record, en: bool, simulated: bool) -> Html {
    let t = |zh, english| if en { english } else { zh };
    let activity = ActivityKind::from_id(&r.activity)
        .map(|a| a.metadata().title(en))
        .unwrap_or(t("以前的活动", "Earlier activity"));
    let target = if r.target == "red-block" {
        t("红积木", "the red block")
    } else {
        &r.target
    };
    let action = match (en, r.waved) {
        (true, true) => format!("At the end of the demonstration, Xiao Yu was near {target} and facing it. The wave was completed."),
        (true, false) => format!("At the end of the demonstration, Xiao Yu was near {target} and facing it."),
        (false, true) => format!("演示结束时，小宇在{target}附近并面向它。挥手已经完成。"),
        (false, false) => format!("演示结束时，小宇在{target}附近并面向它。"),
    };
    html! {<li key={format!("{}:{}",r.key.0,r.key.1)} data-demonstration-event={r.key.0.clone()}>
        <strong>{action}</strong><p><small>{activity}{" · "}<time>{&r.recorded}</time>
            {if simulated{t(" · 模拟记录"," · Simulated record")}else{""}}{t(" · 未评分"," · Ungraded")}</small></p>
        <details><summary>{t("查看动作与教学依据","Check the action and teaching evidence")}</summary>
            <p>{if en{format!("The service verified {} steps. The last observation was {} in layout revision {}.",r.steps,r.observation,r.layout)}
                else{format!("服务核实了 {} 个动作步骤，终态来自第 {} 次场景观察、布局第 {} 版。",r.steps,r.observation,r.layout)}}</p>
            <p>{t("演示任务","Demonstration task")}{" · "}<code>{&r.task}</code></p>
            {for r.links.iter().map(|link|html!{<div>
                <p>{if link.shown_hint.is_some(){t("已显示的提示同时引用了这次演示和以下题目或该题的作答。","A displayed hint cited this demonstration together with the following question or an answer to it.")}
                    else{t("首个动作步骤绑定了这道题。","This question was bound at the first action step.")}}</p>
                <blockquote style="white-space: pre-wrap; overflow-wrap: anywhere">{&link.question_text}</blockquote>
                {link.shown_hint.as_ref().map(|text|html!{<><p>{t("实际显示的提示","Displayed hint")}</p><blockquote style="white-space: pre-wrap; overflow-wrap: anywhere">{text}</blockquote></>}).unwrap_or_default()}
                {link.playback.as_ref().map(|p|html!{<p>{match p {
                    Playback::Pcm=>t("音频引擎已提交第一段 PCM。","The audio engine submitted its first PCM samples."),
                    Playback::Sapi=>t("系统语音引擎已返回朗读启动回执。","The system speech engine returned its start receipt.")
                }}</p>}).unwrap_or_default()}
            </div>})}
            {if r.more_links{html!{<p>{t("这份报告仅列出部分教学关联。","This report lists some of the teaching links.")}</p>}}else{Html::default()}}
        </details>
    </li>}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> ForgetOwner {
        ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "child".into(),
            learner_epoch: 2,
            session_id: "current".into(),
            activity_id: "active-story".into(),
            generation: 1,
        }
    }
    // The v1 record emitted in E aae0ecb's learning_projection and AcceptedDemonstration::read.
    // These values exercise the wire reader only. No learning event or renderer action is issued.
    fn row(task: &str, wave: bool) -> Value {
        let identity = json!({"namespace":"simulator","learner_id":"child","learner_epoch":1,"session_id":"old",
            "activity_id":"old-story","generation":7});
        let renderer = json!({"renderer_instance_id":"room-actor","execution_epoch":1,"rig_version":"wave_stay_v1"});
        let backend = json!({"kind":"kinematic_v1","instance_id":"room"});
        let step = if wave {
            json!({"step_id":"step","kind":"wave","source":"c1_renderer_completed","observation_seq":3,
            "tick":8,"layout_revision":1,"c1_execution_id":"c1-wave","c1_receipt_seq":2})
        } else {
            json!({"step_id":"step","kind":"face_entity","source":"accepted_scene_observation","observation_seq":3,
                "tick":8,"layout_revision":1})
        };
        let mut five = identity.clone();
        five.as_object_mut().unwrap().remove("activity_id");
        let proof = json!(["companion_scene_task_v1",{"protocol_version":"companion_scene_task_v1","expected_identity":five,
            "scope":{"activity_id":"old-story"},"renderer":renderer,"backend":backend},task,"step"]);
        let eid = format!(
            "event_scene_{}",
            sha256(&serde_json::to_vec(&proof).unwrap())
        );
        json!({"event_id":eid,"event_version":1,"session_id":"old","activity_id":"old-story","activity_kind":"story",
            "recorded_at":"2026-11-30T12:00:00Z","source_type":"simulated","event_kind":"companion_demonstration",
            "assessment":{"status":"ungraded","grading_source":null},"synthetic":true,"source_refs":[{"event_id":eid,"event_version":1}],
            "fact_subject":"virtual_companion","evidence_kind":"virtual_demonstration","interpretation_status":"verified_execution",
            "demonstration":{"demonstration_record_version":1,"contract_version":"companion_scene_task_v1","subject":"virtual_companion",
                "identity":identity,"renderer":renderer,"backend":backend,"task_id":task,"target_entity_id":"red-block",
                "target_entity_revision":null,"snapshot_version":null,"max_distance":0.245,"yaw_tolerance_rad":0.08,
                "terminal_step_id":"step","steps":[step],"postconditions":{"source":"accepted_scene_observation",
                    "observation_seq":3,"tick":8,"layout_revision":1,"arrived":true,"facing":true,"wave":if wave{"verified"}else{"not_requested"}},
                "termination":{"status":"completed","reason":"task_postconditions_satisfied","core_reason":null}},
            "links":{"items":[],"has_more":false}})
    }
    fn envelope(rows: Vec<Value>) -> Value {
        json!({"schema_version":2,"identity":owner().wire(),"ability_assessment":"not_inferred","help_evidence_gap":"unknown_does_not_mean_independent",
            "groups_scope":"returned_page","repeated_observation_groups":[],"records":[],"has_more":false,"next_before":null,
            "demonstrations":{"schema_version":1,"records":rows,"has_more":false,"next_before":null}})
    }

    #[test]
    fn historical_robot_fact_is_ungraded_and_retains_the_actual_execution_scope() {
        let good = row("task", true);
        let read = Record::parse(&good, &owner()).unwrap();
        assert!(read.waved && read.links.is_empty());
        assert_eq!(read.observation, 3);
        assert!(Record::parse(&row("task", false), &owner()).is_some());
        assert_eq!(
            good["event_id"],
            "event_scene_09d153e6aa9ae77bcd94b47433368c8e6d4a93027e99334c25e1e2c9fee5e171"
        );
        let mut unsupported_version = good.clone();
        unsupported_version["event_version"] = json!(2);
        unsupported_version["source_refs"][0]["event_version"] = json!(2);
        assert!(Record::parse(&unsupported_version, &owner()).is_none());
        for (path, value) in [
            ("/fact_subject", json!("learner")),
            ("/event_kind", json!("learner_answer")),
            ("/assessment/status", json!("mastered")),
            ("/source_type", json!("core_scene_execution")),
            ("/demonstration/identity/learner_id", json!("other")),
            ("/demonstration/identity/learner_epoch", json!(3)),
            ("/activity_id", json!("active-story")),
            ("/demonstration/task_id", json!("other")),
            ("/demonstration/steps/0/c1_receipt_seq", json!(1)),
            ("/demonstration/postconditions/tick", json!(9)),
        ] {
            let mut changed = good.clone();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(Record::parse(&changed, &owner()).is_none(), "{path}");
        }
    }

    #[test]
    fn demonstration_pages_use_their_own_cursor_and_verify_the_current_report_owner() {
        let mut page = envelope(
            (0..LIMIT)
                .map(|n| row(&format!("task{n}"), false))
                .collect(),
        );
        page["demonstrations"]["has_more"] = json!(true);
        page["demonstrations"]["next_before"] = json!(81);
        assert!(matches!(
            parse_page(&page, &owner(), None),
            Some(Report::Page { next: Some(81), .. })
        ));
        assert_eq!(
            query(&owner(), Some(81)),
            json!({"schema_version":2,"identity":owner().wire(),"before":81,"limit":16})
        );
        assert!(parse_page(&page, &owner(), Some(81)).is_none());
        let mut other = owner();
        other.generation += 1;
        assert!(parse_page(&page, &other, None).is_none());
        page.as_object_mut().unwrap().remove("demonstrations");
        assert_eq!(parse_page(&page, &owner(), None), Some(Report::Missing));
        page["demonstrations"] =
            json!({"schema_version":9,"records":[],"has_more":false,"next_before":null});
        assert!(parse_page(&page, &owner(), None).is_none());
    }

    #[test]
    fn only_exact_live_question_and_hint_links_appear_with_separate_playback_evidence() {
        let q = json!({"event_id":"question","event_version":2,"activity_id":"old-story","text":"  Look again.\n"});
        let first = json!({"relation":"question_bound_at_first_step","question":q});
        let hint = "  The displayed clue.\n";
        let mut shown = json!({"relation":"co_cited_in_displayed_hint","question":q,
            "preceding_answer":{"event_id":"previous-answer","event_version":1},"playback":null,"hint":{"subject":"tutor_text",
                "source":"shown_segment","version":1,"turn_id":"turn","generation":7,"sequence":1,
                "delivery":"shown","text":hint,"digest":sha256(hint.as_bytes())}});
        let mut r = row("task", false);
        r["links"]["items"] = json!([first, shown]);
        let record = Record::parse(&r, &owner()).unwrap();
        assert_eq!(record.links[0].question, ("question".into(), 2));
        assert_eq!(record.links[0].question_text, "  Look again.\n");
        assert!(record.links[0].shown_hint.is_none());
        assert_eq!(record.links[1].shown_hint.as_deref(), Some(hint));
        assert!(record.links[1].playback.is_none());
        shown["playback"] = json!({"version":1,"subject":"audio_engine","source":"segment_speech_started_receipt",
            "request_id":"request","generation":7,"sequence":1,"attempt_id":"attempt","playback_id":"playback","audio_epoch":5,
            "engine_kind":"qwen_pcm","milestone":"first_callback_submission","speaker_output_measured":false});
        assert_eq!(
            link(&shown, "old-story", 7, None).unwrap().playback,
            Some(Playback::Pcm)
        );
        shown["playback"]["sequence"] = json!(2);
        assert!(link(&shown, "old-story", 7, None).is_none());
        shown["playback"] = Value::Null;
        assert!(link(&shown, "old-story", 7, Some(6)).is_none());
        for (field, value) in [("generation", 6), ("sequence", 12)] {
            let mut invalid = shown.clone();
            invalid["hint"][field] = json!(value);
            assert!(link(&invalid, "old-story", 7, None).is_none());
        }
        shown["hint"]["text"] = json!("Generated later");
        assert!(link(&shown, "old-story", 7, None).is_none());
        assert!(link(&first, "new-activity", 7, None).is_none());
    }

    #[test]
    fn duplicate_pages_and_late_responses_cannot_restore_withdrawn_demonstrations() {
        let a = row("task", false);
        let source = event_key(&a).unwrap();
        let mut panel = DemonstrationHistory {
            open: true,
            busy: true,
            sequence: 8,
            ..Default::default()
        };
        let page = parse_page(&envelope(vec![a.clone(), a.clone()]), &owner(), None);
        assert!(panel.accept(8, page));
        assert!(matches!(&panel.report,Some(Report::Page{rows,..}) if rows.len()==1));
        panel.earlier.push((None, vec![source]));
        panel.busy = true;
        assert!(panel.accept(
            8,
            parse_page(
                &envelope(vec![a.clone(), row("next", true)]),
                &owner(),
                Some(81)
            )
        ));
        assert!(
            matches!(&panel.report,Some(Report::Page{rows,..}) if rows.len()==1 && rows[0].task=="next")
        );
        panel.busy = true;
        panel.invalidate_page();
        assert!(panel.report.is_none());
        assert!(!panel.accept(8, parse_page(&envelope(vec![a]), &owner(), None)));
        panel.reset();
        assert!(panel.earlier.is_empty() && panel.report.is_none() && !panel.open);
        assert!(!panel.accept(8, parse_page(&envelope(vec![]), &owner(), None)));
    }

    #[test]
    fn historical_sessions_use_core_utf8_identity_rules_and_the_original_execution_key() {
        for session in [
            "班级 1".to_owned(),
            "s".repeat(97),
            "s\nold".to_owned(),
            "s".repeat(129),
        ] {
            let mut value = row("task", false);
            value["session_id"] = json!(session);
            value["demonstration"]["identity"]["session_id"] = json!(session);
            let fact = &value["demonstration"];
            let mut identity = fact["identity"].clone();
            identity.as_object_mut().unwrap().remove("activity_id");
            let proof = json!([fact["contract_version"], {
                "protocol_version":fact["contract_version"], "expected_identity":identity,
                "scope":{"activity_id":"old-story"}, "renderer":fact["renderer"], "backend":fact["backend"]
            }, "task", "step"]);
            let eid = format!(
                "event_scene_{}",
                sha256(&serde_json::to_vec(&proof).unwrap())
            );
            value["event_id"] = json!(eid);
            value["source_refs"] = json!([{"event_id":eid,"event_version":1}]);
            assert_eq!(
                Record::parse(&value, &owner()).is_some(),
                !session.contains('\n') && session.len() <= 128
            );
        }
    }

    #[test]
    fn ordinary_polling_preserves_the_page_and_slow_reads_but_withdrawal_fences_them() {
        let read = || parse_page(&envelope(vec![row("task", false)]), &owner(), None);
        let mut panel = DemonstrationHistory {
            open: true,
            report: read(),
            ..Default::default()
        };
        let first = panel.begin_read().unwrap();
        assert!(
            panel.report.is_some(),
            "Polling must keep the existing keyed rows mounted"
        );
        for _ in 0..4 {
            assert!(
                panel.begin_read().is_none(),
                "A slow request stays the single reader"
            );
            assert_eq!(panel.sequence, first);
        }
        assert!(
            panel.accept(first, read()),
            "Ordinary refresh cannot starve this reply"
        );
        let stale = panel.begin_read().unwrap();
        panel.invalidate_page();
        assert!(panel.report.is_none() && panel.earlier.is_empty() && panel.before.is_none());
        let next = panel.begin_read().unwrap();
        assert_ne!(next, stale);
        assert!(
            !panel.accept(stale, read()),
            "A pre-withdrawal response cannot restore the page"
        );
        assert!(panel.accept(next, parse_page(&envelope(vec![]), &owner(), None)));
    }
}
