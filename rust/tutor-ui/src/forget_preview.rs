//! Parent-facing, two-step actions, enabled only by the matching backend capability.
use crate::{
    api::request,
    confirm_forget::ForgetDialog,
    forget_preview_state::{
        ForgetOwner, ForgetRoot, ForgetSelection, ForgetState, Phase, Preview, Request,
    },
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
    pub on_close: Callback<()>,
    pub on_applied: Callback<ForgetOwner>,
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Read,
    Confirm,
    Close,
}
pub(crate) enum Msg {
    Act(u64, Action),
    Response(Request, Result<(u16, Value), String>),
}
pub(crate) struct ForgetPreview {
    state: ForgetState,
    live_revision: Rc<Cell<u64>>,
}

impl ForgetPreview {
    fn send(&self, ctx: &Context<Self>, request_ticket: Request) {
        let expected = self.state.revision();
        self.live_revision.set(expected);
        let live = self.live_revision.clone();
        ctx.link().send_future(async move {
            let response = if live.get() == expected {
                request(&request_ticket.path(), "POST", Some(request_ticket.body())).await
            } else {
                Err(String::new())
            };
            Msg::Response(request_ticket, response)
        });
    }
    fn initial_read(&mut self, ctx: &Context<Self>) {
        if self.state.phase == Phase::Idle {
            if let Some(req) = self.state.preview() {
                self.send(ctx, req);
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
            state: ForgetState::new(
                props.selection.clone(),
                props.current_owner.clone(),
                props.enabled,
            ),
        };
        component.initial_read(ctx);
        component
    }
    fn changed(&mut self, ctx: &Context<Self>, _: &Self::Properties) -> bool {
        let props = ctx.props();
        self.state
            .bind(&props.selection, &props.current_owner, props.enabled);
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
                let req = match action {
                    Action::Read => self.state.preview(),
                    Action::Confirm => self.state.confirm(revision),
                    Action::Close => {
                        if self.state.cancel() {
                            self.live_revision.set(self.state.revision());
                            ctx.props().on_close.emit(());
                        }
                        return false;
                    }
                };
                if let Some(req) = req {
                    self.send(ctx, req);
                    true
                } else {
                    false
                }
            }
            Msg::Response(req, result) => {
                if !self.state.receive(&req, result) {
                    return false;
                }
                if matches!(self.state.phase, Phase::Applied(_)) {
                    ctx.props()
                        .on_applied
                        .emit(ctx.props().current_owner.clone());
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
        let (message, primary) = match &self.state.phase {
            Phase::Inactive => (tr("记录或档案已变化，请关闭并重新选择。","The record or profile changed. Close this window and select the record again."), None),
            Phase::Idle | Phase::Loading => (tr("正在读取这次操作的影响范围。","Loading the records affected by this action."), None),
            Phase::Ready(_) => (tr("核对以下记录和数量后，再决定是否确认。","Review the selected record and these counts before confirming."), Some((confirm, Action::Confirm))),
            Phase::Confirming(_) => (tr("正在等待服务确认。","Waiting for confirmation from the service."), None),
            Phase::Applied(_) => (tr("服务已确认完成本次操作。","The service confirmed this action was completed."), None),
            Phase::Stale => (tr("影响范围已变化。请重新读取预览后再决定。","The impact changed. Load a fresh preview before deciding."), Some((tr("重新预览","Refresh preview"), Action::Read))),
            Phase::Unavailable => (tr("暂时无法读取或核对影响范围。","The impact could not be loaded or verified."), Some((tr("重新读取预览","Load preview again"), Action::Read))),
            Phase::Unknown => (tr("确认结果待核对。可重新查看当前影响，或关闭并检查记录。","The outcome is unknown. Inspect the current impact or close this window and check the records."), Some((tr("只读核对当前影响","Inspect current impact"),Action::Read))),
            Phase::ReviewedAfterUnknown(_) => (tr("这里显示当前影响。上次确认的结果仍待核对。","These are the current counts. The previous confirmation is still unverified."), None),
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
            cancel_disabled={pending}
            on_cancel={ctx.link().callback(move |_| Msg::Act(revision, Action::Close))}
            on_primary={ctx.link().batch_callback(move |_| action.map(|a|Msg::Act(revision,a)))}>
            <p id="forget-warning" role="status">{message}</p>
            {match &self.state.phase {
                Phase::Ready(p) | Phase::Confirming(p) | Phase::Applied(p) | Phase::ReviewedAfterUnknown(p) => render_impact(p, english, matches!(self.state.phase, Phase::Applied(_))),
                _ => Html::default(),
            }}
        </ForgetDialog>}
    }
}

fn render_impact(preview: &Preview, english: bool, applied: bool) -> Html {
    let tr = |zh: &'static str, en: &'static str| if english { en } else { zh };
    let impact = &preview.impact;
    html! {<>
        <p class="forget-root">{&preview.root_label}</p>
        <dl class="evidence-fields">
            <dt>{if applied {tr("已停用的摘要","Summaries deactivated")} else {tr("将停用的摘要","Summaries to deactivate")}}</dt><dd>{impact.summaries}</dd>
            <dt>{if applied {tr("已撤回的原始来源","Original sources withdrawn")} else {tr("将撤回的原始来源","Sources to withdraw")}}</dt><dd>{impact.sources}</dd>
            <dt>{if applied {tr("已失效的其他派生记录","Other derived records invalidated")} else {tr("将失效的其他派生记录","Other derived records to invalidate")}}</dt><dd>{impact.derived}</dd>
            <dt>{tr("保留的共享来源","Shared sources retained")}</dt><dd>{impact.retained_shared_sources}</dd>
            <dt>{tr("预览版本","Preview version")}</dt><dd style="overflow-wrap:anywhere">{&preview.version}</dd>
        </dl>
    </>}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forget_preview_state::Impact;

    #[test]
    fn preview_and_completion_show_only_reported_scope_with_distinct_tense() {
        let report = Preview {
            version: "E-version-17".into(),
            root_label: "记录原文".into(),
            impact: Impact {
                summaries: 2,
                sources: 1,
                derived: 3,
                retained_shared_sources: 9,
            },
        };
        let preview = format!("{:?}", render_impact(&report, true, false));
        let applied = format!("{:?}", render_impact(&report, true, true));
        assert!(
            preview.contains("Sources to withdraw")
                && !preview.contains("Original sources withdrawn")
        );
        assert!(
            applied.contains("Original sources withdrawn")
                && !applied.contains("Sources to withdraw")
        );
        for language in [false, true] {
            let view = format!("{:?}", render_impact(&report, language, false));
            for provided in ["E-version-17", "记录原文", "2", "1", "3", "9"] {
                assert!(view.contains(provided));
            }
        }
    }
}
