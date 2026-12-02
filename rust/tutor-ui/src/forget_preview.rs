//! Parent-facing, two-step actions, enabled only by the matching backend capability.
use crate::{
    api::request,
    confirm_forget::ForgetDialog,
    forget_preview_state::{
        DemonstrationLinkCounts, ForgetOwner, ForgetRoot, ForgetSelection, ForgetState,
        ImpactProblem, Phase, Preview, Request, EXTENDED_IMPACT_FIELDS, IMPACT_FIELDS,
    },
    submission_recovery::{self, Attempt, Recovery, RecoveryError, Status},
};
use serde_json::Value;
use std::{cell::Cell, rc::Rc};
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub(crate) struct ForgetPreviewProps {
    pub selection: ForgetSelection,
    pub current_owner: ForgetOwner,
    pub enabled: bool,
    pub ui_language: String,
    #[prop_or_default]
    pub recovery_capability: Value,
    #[prop_or_default]
    pub memories: Value,
    pub on_close: Callback<()>,
    pub on_applied: Callback<(ForgetOwner, Value)>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Preview,
    CheckReceipt,
    Confirm,
    Close,
}
pub(crate) enum Msg {
    Act(u64, Action),
    Response(Request, Option<Attempt>, Result<(u16, Value), String>),
    Status(Attempt, Result<(u16, Value), String>),
}
pub(crate) struct ForgetPreview {
    state: ForgetState,
    live_revision: Rc<Cell<u64>>,
    recovery: Recovery,
    storage_error: Option<RecoveryError>,
    reading: Option<Attempt>,
    approved_impact: Option<Value>,
}

impl ForgetPreview {
    fn send(
        &self,
        ctx: &Context<Self>,
        request_ticket: Request,
        attempt: Option<Attempt>,
        body: Value,
    ) {
        let expected = self.state.revision();
        self.live_revision.set(expected);
        let live = self.live_revision.clone();
        ctx.link().send_future(async move {
            let response = if live.get() == expected && attempt.as_ref().is_none_or(Attempt::live) {
                request(&request_ticket.path(), "POST", Some(body)).await
            } else {
                Err(String::new())
            };
            Msg::Response(request_ticket, attempt, response)
        });
    }
    fn restore(&mut self, p: &ForgetPreviewProps) {
        self.storage_error = self.recovery.restore(&p.current_owner).err();
        if self.recovery.status().is_some_and(Status::unresolved)
            && matches!(self.state.phase, Phase::Idle | Phase::Ready(_))
        {
            if self.recovery.negotiated() && !self.recovery.matches_forget_selection(&p.selection) {
                self.state.phase = Phase::OtherConfirmation;
            } else {
                self.state.unresolved();
            }
        }
    }
    fn read_receipt(&mut self, ctx: &Context<Self>) -> bool {
        let p = ctx.props();
        if !p.enabled || self.reading.is_some() {
            return false;
        }
        let Some(a) = self.recovery.begin_selected_forget_read(
            &p.current_owner,
            &p.selection,
            submission_recovery::forget_available(&p.recovery_capability),
        ) else {
            return false;
        };
        let body = a.read_body();
        let path = a.read_path();
        self.reading = Some(a.clone());
        ctx.link()
            .send_future(async move { Msg::Status(a, request(path, "POST", Some(body)).await) });
        true
    }
    fn initial_read(&mut self, ctx: &Context<Self>) {
        if self.state.phase == Phase::Idle {
            if let Some(req) = self.state.preview() {
                let body = req.body();
                self.send(ctx, req, None, body);
            }
        }
    }
}

impl Component for ForgetPreview {
    type Message = Msg;
    type Properties = ForgetPreviewProps;
    fn create(ctx: &Context<Self>) -> Self {
        let props = ctx.props();
        let mut component = Self {
            live_revision: Rc::default(),
            recovery: Recovery::new(submission_recovery::Operation::Forget),
            storage_error: None,
            reading: None,
            approved_impact: None,
            state: ForgetState::new(
                props.selection.clone(),
                props.current_owner.clone(),
                props.enabled,
            ),
        };
        component.restore(props);
        component.initial_read(ctx);
        component
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Self::Properties) -> bool {
        let props = ctx.props();
        self.state
            .bind(&props.selection, &props.current_owner, props.enabled);
        if !old.current_owner.same_scope(&props.current_owner) || old.selection != props.selection {
            self.approved_impact = None;
            if let Some(a) = self.reading.take() {
                self.recovery.finish_read(&a, 0, &Value::Null);
            }
        }
        self.restore(props);
        if self.reading.as_ref().is_some_and(|r| !r.live()) {
            self.reading = None;
        }
        self.live_revision.set(self.state.revision());
        self.initial_read(ctx);
        true
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Act(revision, action) => {
                if revision != self.state.revision() {
                    return false;
                }
                let prior = self.state.phase.clone();
                let ticket = match action {
                    Action::CheckReceipt => return self.read_receipt(ctx),
                    Action::Preview => {
                        if self.recovery.negotiated()
                            && self.recovery.status().is_some_and(Status::unresolved)
                        {
                            return false;
                        }
                        self.state.preview()
                    }
                    Action::Confirm => self.state.confirm(revision),
                    Action::Close => {
                        if self.state.cancel() {
                            self.live_revision.set(self.state.revision());
                            ctx.props().on_close.emit(());
                        }
                        return false;
                    }
                };
                let Some(req) = ticket else {
                    return false;
                };
                let mut body = req.body();
                let attempt = if req.is_commit() {
                    let p = ctx.props();
                    let started =
                        submission_recovery::new_nonce(submission_recovery::Operation::Forget)
                            .ok_or(RecoveryError::Invalid)
                            .and_then(|id| {
                                self.recovery.begin(
                                    req.owner(),
                                    &id,
                                    &body,
                                    submission_recovery::forget_available(&p.recovery_capability),
                                )
                            });
                    let a = match started {
                        Ok(a) => a,
                        Err(error) => {
                            self.storage_error = Some(error);
                            self.state.phase = prior;
                            return true;
                        }
                    };
                    let Some(payload) = a.write_body(&body) else {
                        let _ = self.recovery.dismiss();
                        self.storage_error = Some(RecoveryError::Invalid);
                        self.state.phase = prior;
                        return true;
                    };
                    self.approved_impact = if let Phase::Ready(preview) = prior {
                        Some(preview.impact)
                    } else {
                        None
                    };
                    self.storage_error = None;
                    body = payload;
                    Some(a)
                } else {
                    None
                };
                self.send(ctx, req, attempt, body);
                true
            }
            Msg::Response(req, attempt, result) => {
                let reply = result
                    .as_ref()
                    .ok()
                    .filter(|(code, _)| *code == 200)
                    .map(|(_, r)| r.clone());
                if !self.state.receive(&req, result) {
                    if let Some(a) = &attempt {
                        self.recovery.finish_write(a, false, None);
                    }
                    return false;
                }
                if let Some(a) = attempt {
                    let exact = matches!(self.state.phase, Phase::Applied(_));
                    let matches_approval = reply
                        .as_ref()
                        .is_some_and(|r| self.approved_impact.as_ref() == Some(&r["impact"]));
                    if !self.recovery.finish_write(
                        &a,
                        exact,
                        reply
                            .as_ref()
                            .filter(|_| exact || (a.advertised() && matches_approval)),
                    ) {
                        self.state.unresolved();
                        return true;
                    }
                    if a.advertised() && matches!(self.state.phase, Phase::TargetUnavailable) {
                        self.state.phase = Phase::MissingAfterUnknown;
                    } else if matches!(
                        self.state.phase,
                        Phase::Stale | Phase::TargetUnavailable | Phase::Incomplete(_)
                    ) {
                        let _ = self.recovery.dismiss();
                        self.approved_impact = None;
                    } else {
                        match self.recovery.status() {
                            Some(Status::Accepted)
                                if exact || (a.advertised() && matches_approval) =>
                            {
                                if !exact {
                                    self.state.recovered(Status::Accepted);
                                }
                                if let Some(impact) = self.approved_impact.take() {
                                    ctx.props().on_applied.emit((req.owner().clone(), impact));
                                }
                            }
                            // A malformed immediate success cannot authorize the displayed graph.
                            _ => self.state.unresolved(),
                        }
                    }
                }
                true
            }
            Msg::Status(a, result) => {
                if self.reading.as_ref() != Some(&a)
                    || !self
                        .recovery
                        .matches_forget_selection(&ctx.props().selection)
                {
                    return false;
                }
                self.reading = None;
                let (code, reply) = result.unwrap_or((0, Value::Null));
                let graph_agrees = self
                    .approved_impact
                    .as_ref()
                    .is_none_or(|p| p == &reply["impact"]);
                let code = if reply["status"] == "committed" && !graph_agrees {
                    0
                } else {
                    code
                };
                if !self.recovery.finish_read(&a, code, &reply) {
                    return false;
                }
                if let Some(status) = self.recovery.status() {
                    self.state.recovered(status);
                    if status == Status::Accepted {
                        if let Some(impact) = self
                            .approved_impact
                            .take()
                            .or_else(|| reply.get("impact").cloned())
                        {
                            ctx.props()
                                .on_applied
                                .emit((ctx.props().selection.owner.clone(), impact));
                        }
                    }
                }
                true
            }
        }
    }
    fn destroy(&mut self, _: &Context<Self>) {
        self.live_revision
            .set(self.live_revision.get().wrapping_add(1));
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let english = ctx.props().ui_language == "en";
        let tr = |zh: &'static str, en: &'static str| if english { en } else { zh };
        let (operation, confirm) = match &ctx.props().selection.root {
            ForgetRoot::Summary { .. } => (
                tr("忘记摘要", "Forget summary"),
                tr("确认忘记摘要", "Confirm forgetting this summary"),
            ),
            ForgetRoot::Source { .. } => (
                tr("撤回原始来源", "Withdraw original source"),
                tr("确认撤回来源", "Confirm source withdrawal"),
            ),
        };
        let has_receipt = self.recovery.negotiated();
        let can_read_receipt = ctx.props().enabled
            && self
                .recovery
                .matches_forget_selection(&ctx.props().selection)
            && submission_recovery::forget_available(&ctx.props().recovery_capability);
        let outcome_action = Some((
            tr("只读核对本次确认", "Check this confirmation"),
            Action::CheckReceipt,
        ));
        let (message, primary) = match &self.state.phase {
            Phase::Inactive => (tr("记录或档案已变化，请关闭并重新选择。","The record or profile changed. Close this window and select the record again."), None),
            Phase::OtherConfirmation => (tr("此标签页还有另一条记录的遗忘确认待核对。请关闭窗口，在学习记录中核对之前的确认，再选择这条记录。","A forget confirmation for a different record is pending. Close this window and check that confirmation in Learning records before selecting this record again."), None),
            Phase::Idle | Phase::Loading => (tr("正在读取这次操作的影响范围。","Loading the records affected by this action."), None),
            Phase::Ready(_) => (tr("核对以下记录和数量后，再决定是否确认。","Review the selected record and these counts before confirming."), Some((confirm, Action::Confirm))),
            Phase::Confirming(_) => (tr("正在等待服务确认。","Waiting for confirmation from the service."), None),
            Phase::Applied(_) => (tr("服务已确认完成本次操作。","The service confirmed this action was completed."), None),
            Phase::Stale => (tr("影响范围已变化。请重新读取预览后再决定。","The impact changed. Load a fresh preview before deciding."), Some((tr("重新预览","Refresh preview"), Action::Preview))),
            Phase::Unavailable => (tr("暂时无法读取或核对影响范围。","The impact could not be loaded or verified."), Some((tr("重新读取预览","Load preview again"), Action::Preview))),
            Phase::Incomplete(ImpactProblem::Limit{..}) => (tr("影响范围超过服务能完整预览的上限。请关闭窗口，选择范围更小的记录。","This impact exceeds the service’s complete-preview limit. Close this window and choose a narrower record."), None),
            Phase::Incomplete(ImpactProblem::InconsistentSources) => (tr("这条记录的来源关系相互矛盾。请关闭窗口并核对摘要的原始来源。","The source links on this record disagree. Close this window and inspect the summary’s original sources."), None),
            Phase::TargetUnavailable => (tr("所选记录已变化，请关闭后重新选择。","The selected record changed. Close and select it again."), None),
            Phase::Recovered=>(tr("服务已核对这份确认意图，操作已完成。","The service verified that this confirmation was applied."),None),
            Phase::ChangedElsewhere=>(tr("服务已核对，另一份确认改变了同一目标。本次确认没有执行。","Another confirmation changed this target. The service verified that this confirmation was not applied."),None),
            Phase::Revoked=>(tr("这次确认的依据已撤回，核对结果不含原文。","The source for this confirmation was withdrawn."),None),
            Phase::MissingAfterUnknown=>(tr("目标目前不可用。本次确认的结果仍待核对。","The target is unavailable. The outcome of this confirmation is still unknown."),if can_read_receipt{outcome_action}else{None}),
            Phase::Unknown if can_read_receipt=>(tr("确认结果待核对。可以只读查询原确认，不会重复提交。","The result is unknown. Check the original confirmation without submitting again."),outcome_action),
            Phase::Unknown if has_receipt=>(tr("原确认仍待核对。请在服务恢复后，到学习记录中查询原确认。","The original confirmation is still pending. Check it in Learning records when the service is available."),None),
            Phase::Unknown => (tr("确认结果待核对。可重新查看当前影响，或关闭并检查记录。","The outcome is unknown. Inspect the current impact or close this window and check the records."), Some((tr("只读核对当前影响","Inspect current impact"),Action::Preview))),
            Phase::ReviewedAfterUnknown(_) => (tr("这里显示当前影响。上次确认的结果仍待核对。","These are the current counts. The previous confirmation is still unverified."), if can_read_receipt{outcome_action}else{None}),
        };
        let revision = self.state.revision();
        let action = primary.map(|(_, a)| a);
        let pending = matches!(self.state.phase, Phase::Confirming(_));
        let close_label = if matches!(
            self.state.phase,
            Phase::Ready(_) | Phase::Loading | Phase::Idle
        ) {
            tr("取消", "Cancel")
        } else {
            tr("关闭", "Close")
        };
        html! {<ForgetDialog title={operation.to_owned()} cancel_label={close_label.to_owned()}
            primary_label={primary.map(|(label,_)|label.to_owned())} danger={matches!(action,Some(Action::Confirm))}
            primary_disabled={self.reading.is_some() || !ctx.props().enabled
                || (matches!(action, Some(Action::CheckReceipt)) && !self.recovery.can_read())} cancel_disabled={pending}
            on_cancel={ctx.link().callback(move |_| Msg::Act(revision, Action::Close))}
            on_primary={ctx.link().batch_callback(move |_| action.map(|a|Msg::Act(revision,a)))}>
            <p id="forget-warning" role="status" data-forget-phase={phase_name(&self.state.phase)}>{if self.reading.is_some(){tr("正在核对本次确认。","Checking this confirmation.")}else{message}}</p>
            {if let Phase::Incomplete(ImpactProblem::Limit{records,rounds,bytes})=&self.state.phase {html!{<p>{if english {format!("Service limits: {records} records, {rounds} dependency steps and {bytes} bytes.")} else {format!("服务上限为 {records} 条关联记录、{rounds} 层依赖和 {bytes} 字节。")}}</p>}}else{Html::default()}}
            {if matches!(self.state.phase, Phase::Incomplete(_)) && self.recovery.status().is_some_and(Status::unresolved) {html!{<p>{tr("上次确认的结果仍待核对。","The previous confirmation is still unverified.")}</p>}}else{Html::default()}}
            {self.storage_error.map(|e|html!{<p role="status">{e.message(english)}</p>}).unwrap_or_default()}
            {match &self.state.phase {
                Phase::Ready(p) | Phase::Confirming(p) | Phase::Applied(p) | Phase::ReviewedAfterUnknown(p) => render_impact(p, english, matches!(self.state.phase, Phase::Applied(_)), &ctx.props().selection, &ctx.props().memories),
                Phase::Recovered => self.recovery.forget_demonstration_impact(english)
                    .map(|counts| html!{<p data-forget-demonstration-links="">{counts}</p>}).unwrap_or_default(),
                _ => Html::default(),
            }}
        </ForgetDialog>}
    }
}

fn phase_name(phase: &Phase) -> &'static str {
    match phase {
        Phase::OtherConfirmation => "other_confirmation",
        Phase::Inactive => "inactive",
        Phase::Idle => "idle",
        Phase::Loading => "loading",
        Phase::Ready(_) => "ready",
        Phase::Confirming(_) => "confirming",
        Phase::Applied(_) => "applied",
        Phase::Stale => "stale",
        Phase::Unavailable => "unavailable",
        Phase::Incomplete(ImpactProblem::Limit { .. }) => "impact_limit_exceeded",
        Phase::Incomplete(ImpactProblem::InconsistentSources) => "inconsistent_source_links",
        Phase::TargetUnavailable => "target_unavailable",
        Phase::Unknown => "unknown",
        Phase::MissingAfterUnknown => "missing_after_unknown",
        Phase::Recovered => "recovered",
        Phase::ChangedElsewhere => "changed_elsewhere",
        Phase::Revoked => "revoked",
        Phase::ReviewedAfterUnknown(_) => "reviewed_after_unknown",
    }
}

fn render_impact(
    preview: &Preview,
    english: bool,
    applied: bool,
    selection: &ForgetSelection,
    catalog: &Value,
) -> Html {
    let t = |zh, en| if english { en } else { zh };
    let graph = &preview.impact;
    let affected = graph["memories"]
        .as_array()
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let visible = catalog
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["learner_id"] == selection.owner.learner_id && m["status"] == "active")
        .collect::<Vec<_>>();
    let visible_row = |id: &Value| visible.iter().copied().find(|m| m["memory_id"] == *id);
    let is_affected = |id: &Value| affected.iter().any(|r| r["id"] == *id);
    let quoted = |id: &Value| {
        visible_row(id)
            .and_then(|r| r["content"].as_str())
            .filter(|s| !s.trim().is_empty())
    };
    let raw = |row: &Value| {
        row["source_event_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect::<std::collections::BTreeSet<_>>()
    };
    let relevant_originals = match &selection.root {
        ForgetRoot::Summary { memory_id } => visible_row(&serde_json::json!(memory_id))
            .map(raw)
            .unwrap_or_default(),
        ForgetRoot::Source { event_id, .. } => affected
            .iter()
            .filter_map(|item| visible_row(&item["id"]))
            .flat_map(raw)
            .filter(|id| id != event_id)
            .collect(),
    };
    let remaining = visible.iter().filter(|row| {
        !is_affected(&row["memory_id"]) && !raw(row).is_disjoint(&relevant_originals)
    });
    let descriptions = if applied {
        Html::default()
    } else {
        html! {<div class="forget-relations">
            <ul>{for affected.iter().map(|r|{let reason=match r["reason"].as_str(){
                Some("selected_summary")=>t("所选摘要","Selected summary"),
                Some("derived_from_summary")=>t("从受影响摘要生成","Derived from an affected summary"),
                Some("cites_source")=>t("引用所选原始信息","Cites the selected original source"),
                Some("cites_teaching_demonstration")=>t("引用由这条原话发起的虚拟演示","Cites a virtual demonstration started by this input"),
                Some("answer_evidence_withdrawn")=>t("作答所依赖的依据受影响","Relies on affected answer evidence"),
                _=>t("受影响的摘要","Affected summary"),
            };html!{<li><span>{reason}</span>{quoted(&r["id"]).map(|label|html!{<q>{label}</q>}).unwrap_or_default()}</li>}})}</ul>
            {if !relevant_originals.is_empty(){html!{<p>{if english{format!("Original sources cited here that this action preserves: {}.",relevant_originals.len())}else{format!("这些摘要所引用的原始来源中，本次操作保留 {} 条。",relevant_originals.len())}}</p>}}else{Html::default()}}
            <ul>{for remaining.filter_map(|row|row["content"].as_str()).map(|s|html!{<li>{t("仍保留、也引用这些来源的摘要","Retained summary citing these sources")}{" · "}<q>{s}</q></li>})}</ul>
            {for graph["summary_dependencies"].as_array().into_iter().flatten().filter_map(|edge|{
                let parent=quoted(&edge["input_memory_id"])?;let derived=quoted(&edge["derived_memory_id"])?;
                Some(html!{<p><q>{derived}</q>{" "}{t("依据","was derived from")}{" "}<q>{parent}</q></p>})
            })}
        </div>}
    };
    html! {<>
        {if !applied && !preview.root_label.is_empty(){html!{<blockquote class="forget-root" style="white-space: pre-wrap; overflow-wrap: anywhere">{&preview.root_label}</blockquote>}}else{Html::default()}}
        <p>{if applied{t("已确认的影响范围","Confirmed impact")}else{t("本次操作的影响范围","Impact of this action")}}</p>
        <p>{match selection.root{
            ForgetRoot::Summary{..}=>t("遗忘会清除所选摘要和依赖它的记录。原始信息仍保留，其他摘要可以继续引用这些原始信息。","Forgetting removes the selected summary and records that depend on it. Original sources remain available to other summaries."),
            ForgetRoot::Source{..}=>t("撤回会移除这一条原始信息。引用它的摘要会失去依据。它们引用的其他原始信息仍然保留。","Withdrawing removes this one original source. Summaries that cite it lose their evidence. Other original sources cited by those summaries are retained."),
        }}</p>
        {descriptions}
        <dl class="evidence-fields">
            {for IMPACT_FIELDS.iter().chain(EXTENDED_IMPACT_FIELDS).enumerate().filter_map(|(i,(field,zh,en))|{let count=graph[*field].as_array()?.len();(i<3 || count!=0).then(||html!{<><dt>{t(zh,en)}</dt><dd>{count}</dd></>})})}
            {for graph["teaching_demonstrations"].as_array().map(|rows|html!{
                <><dt>{t("由原话发起的虚拟演示","Virtual demonstrations started by this input")}</dt><dd>{rows.len()}</dd></>})}
            {for DemonstrationLinkCounts::from_impact(graph).map(|counts|
                html!{<><dt>{t("受影响的演示关联","Affected demonstration links")}</dt><dd data-forget-demonstration-links="">{counts.summary(english)}</dd></>})}
            {for [("user","其中孩子的发言","Child messages among these turns"),("assistant","其中伙伴的讲解","Tutor replies among these turns")].into_iter().filter_map(|(role,zh,en)|{
                let n=graph["affected_turns"].as_array()?.iter().filter(|r|r["role"]==role).count();
                (n>0).then(||html!{<><dt>{t(zh,en)}</dt><dd>{n}</dd></>})
            })}
        </dl>
    </>}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn graph_counts_and_shared_sources_distinguish_both_operations_without_disclosing_ids() {
        let owner = ForgetOwner {
            namespace: "real".into(),
            learner_id: "l".into(),
            learner_epoch: 1,
            session_id: "s".into(),
            activity_id: "a".into(),
            generation: 3,
        };
        let catalog = json!([
            {"learner_id":"l","memory_id":"id-a","content":"Summary A","source_event_ids":["event-x"],"status":"active"},
            {"learner_id":"l","memory_id":"id-b","content":"Summary B","source_event_ids":["event-x","event-y"],"status":"active"},
            {"learner_id":"l","memory_id":"id-c","content":"Summary C","source_event_ids":["event-y"],"status":"active"},
            {"learner_id":"other","memory_id":"id-b","content":"private","source_event_ids":["event-x"],"status":"active"}]);
        let mut selection = ForgetSelection::summary(&owner, &catalog[0]).unwrap();
        let mut p = Preview {
            version: "internal digest".into(),
            root_label: "原话".into(),
            impact: json!({"source_event_ids":[],"memories":[{"id":"id-a","reason":"selected_summary"}],"turn_ids":[],"answer_event_ids_losing_context":["answer"],"job_ids":[]}),
        };
        let view = format!("{:?}", render_impact(&p, true, false, &selection, &catalog));
        for label in [
            "Impact of this action",
            "Summaries",
            "Original sources",
            "Answers losing context",
            "Summary A",
            "Summary B",
            "Retained summary",
        ] {
            assert!(view.contains(label));
        }
        for hidden in [
            "Summary C",
            "id-b",
            "event-x",
            "internal digest",
            "private",
            "Memory jobs",
        ] {
            assert!(!view.contains(hidden));
        }
        selection.root = ForgetRoot::Source {
            event_id: "event-x".into(),
            event_version: 1,
        };
        p.impact["source_event_ids"] = json!(["event-x"]);
        p.impact["memories"] =
            json!([{"id":"id-a","reason":"cites_source"},{"id":"id-b","reason":"cites_source"}]);
        let result = format!("{:?}", render_impact(&p, true, false, &selection, &catalog));
        for label in [
            "Summary A",
            "Summary B",
            "Summary C",
            "this action preserves: 1",
            "Cites the selected original source",
        ] {
            assert!(result.contains(label));
        }
        assert!(!result.contains("Affected demonstration links"));
        p.impact["demonstration_links"] = json!([
            {"hint_turn_id":"","hint_sequence":-1},
            {"hint_turn_id":"whole-private","hint_sequence":-1},
            {"hint_turn_id":"segment-private","hint_sequence":0}]);
        let bilingual = format!(
            "{:?}",
            render_impact(&p, false, false, &selection, &catalog)
        );
        assert!(bilingual
            .contains("共 3 条（绑定题目 1 条，已显示的整条提示 1 条，已显示的提示分段 1 条）"));
        let applied = format!("{:?}", render_impact(&p, true, true, &selection, &catalog));
        assert!(applied.contains("Affected demonstration links"));
        assert!(applied.contains(
            "3 total (question links 1, displayed whole hints 1, displayed hint segments 1)"
        ));
        assert!(!applied.contains("whole-private") && !applied.contains("segment-private"));
        assert!(applied.contains("Confirmed impact"));
        assert!(!applied.contains("原话") && !applied.contains("Summary B"));
    }
}
