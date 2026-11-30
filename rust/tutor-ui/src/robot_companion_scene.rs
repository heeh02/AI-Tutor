//! Dedicated one-canvas scene. The current activity owns every virtual motion request.
use serde_json::Value;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct SceneProps {
    pub identity: Value,
    pub activity_id: String,
    pub ui_language: String,
    pub blocked: bool,
    pub on_close: Callback<()>,
}

#[function_component(CompanionScene)]
pub fn companion_scene(props: &SceneProps) -> Html {
    let english = props.ui_language == "en";
    let close = props.on_close.reform(|_: MouseEvent| ());
    let identity = props.identity.to_string();
    let owner = format!("{}:{}", identity, props.activity_id);
    html! {
        <section class="companion-scene-activity" aria-label={if english {"Scene activity"} else {"场景活动"}}>
            <ai-tutor-scene-demo key={owner} identity={identity} activity-id={props.activity_id.clone()}
                lang={props.ui_language.clone()} blocked={props.blocked.to_string()}/>
            <button type="button" class="text-button" onclick={close} data-scene-close="true">
                {if english {"Return home"} else {"返回首页"}}
            </button>
        </section>
    }
}
