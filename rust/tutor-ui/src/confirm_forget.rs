use crate::{i18n::t, view::icon};
use wasm_bindgen::JsCast;
use web_sys::HtmlElement;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct ConfirmForgetProps {
    pub all: bool,
    pub content: String,
    pub ui_language: String,
    pub busy: bool,
    pub on_cancel: Callback<MouseEvent>,
    pub on_confirm: Callback<MouseEvent>,
}
#[function_component(ConfirmForget)]
pub fn confirm_forget(props: &ConfirmForgetProps) -> Html {
    let language = props.ui_language.as_str();
    html! {<ForgetDialog
        title={t(language,if props.all{"清除这个档案的学习数据？"}else{"忘记这条学习记忆？"}).to_owned()}
        cancel_label={t(language,"取消").to_owned()}
        primary_label={Some(t(language,if props.all{"确认清除档案数据"}else{"确认忘记这条记忆"}).to_owned())}
        primary_disabled={props.busy} danger={true} on_cancel={props.on_cancel.clone()} on_primary={props.on_confirm.clone()}>
        {if props.all{html!{<p><strong>{t(language,"档案：")}</strong>{&props.content}</p>}}else{html!{<p>{&props.content}</p>}}}
        <small id="forget-warning">{t(language,"相关派生记录和本应用创建的对话记录也将清理。此操作无法撤销。")}</small>
    </ForgetDialog>}
}

#[derive(Properties, PartialEq)]
pub(crate) struct ForgetDialogProps {
    pub title: String,
    pub cancel_label: String,
    pub primary_label: Option<String>,
    #[prop_or_default]
    pub primary_disabled: bool,
    #[prop_or_default]
    pub cancel_disabled: bool,
    #[prop_or_default]
    pub danger: bool,
    pub on_cancel: Callback<MouseEvent>,
    pub on_primary: Callback<MouseEvent>,
    pub children: Children,
}

#[function_component(ForgetDialog)]
pub(crate) fn forget_dialog(props: &ForgetDialogProps) -> Html {
    let cancel = use_node_ref();
    let confirm = use_node_ref();
    let dialog = use_node_ref();
    let previous_focus = use_mut_ref(|| {
        web_sys::window()
            .and_then(|window| window.document())
            .and_then(|document| document.active_element())
    });
    {
        let cancel = cancel.clone();
        let previous_focus = previous_focus.clone();
        use_effect_with((), move |_| {
            if let Some(button) = cancel.cast::<HtmlElement>() {
                let _ = button.focus();
            }
            move || {
                if let Some(element) = previous_focus
                    .borrow()
                    .as_ref()
                    .and_then(|element| element.clone().dyn_into::<HtmlElement>().ok())
                {
                    if element.is_connected() {
                        let _ = element.focus();
                        return;
                    }
                }
                // Forgetting can remove the button that opened this dialog.
                if let Some(heading) = web_sys::window()
                    .and_then(|w| w.document())
                    .and_then(|d| d.query_selector("main h1").ok().flatten())
                    .and_then(|n| n.dyn_into::<HtmlElement>().ok())
                {
                    heading.set_tab_index(-1);
                    let _ = heading.focus();
                }
            }
        });
    }
    {
        let dialog = dialog.clone();
        let cancel = cancel.clone();
        use_effect_with(props.cancel_disabled, move |pending| {
            if *pending {
                if let Some(node) = dialog.cast::<HtmlElement>() {
                    let _ = node.focus();
                }
            } else if web_sys::window()
                .and_then(|window| window.document())
                .and_then(|doc| doc.active_element())
                .is_some_and(|node| node.id() == "forget-dialog")
            {
                if let Some(button) = cancel.cast::<HtmlElement>() {
                    let _ = button.focus();
                }
            }
        });
    }
    let onkeydown = {
        let cancel = cancel.clone();
        let confirm = confirm.clone();
        let secondary_enabled = !props.cancel_disabled;
        let primary_enabled = props.primary_label.is_some() && !props.primary_disabled;
        Callback::from(move |event: KeyboardEvent| {
            if event.key() == "Escape" {
                event.prevent_default();
                event.stop_propagation();
                if secondary_enabled {
                    if let Some(button) = cancel.cast::<HtmlElement>() {
                        button.click();
                    }
                }
                return;
            }
            if event.key() != "Tab" {
                return;
            }
            event.prevent_default();
            let cancel_focused = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.active_element())
                .is_some_and(|element| element.id() == "forget-cancel");
            let target = if primary_enabled && (cancel_focused || !secondary_enabled) {
                &confirm
            } else {
                &cancel
            };
            if let Some(button) = target.cast::<HtmlElement>() {
                let _ = button.focus();
            }
        })
    };
    html! {<div class="modal-backdrop" role="presentation"><div id="forget-dialog" ref={dialog} tabindex="-1" class="confirm-modal" role="dialog" aria-modal="true" aria-labelledby="forget-title" aria-describedby="forget-warning" onkeydown={onkeydown}>
        <span class="modal-icon">{icon("trash")}</span><h2 id="forget-title">{&props.title}</h2>
        {for props.children.iter()}
        <div><button id="forget-cancel" type="button" ref={cancel} class="secondary" disabled={props.cancel_disabled} onclick={props.on_cancel.clone()}>{&props.cancel_label}</button>
        {props.primary_label.as_ref().map(|label| html!{<button id="forget-confirm" type="button" ref={confirm} class={if props.danger{"danger-button"}else{"primary"}} disabled={props.primary_disabled} onclick={props.on_primary.clone()}>{label}</button>}).unwrap_or_default()}</div>
    </div></div>}
}
