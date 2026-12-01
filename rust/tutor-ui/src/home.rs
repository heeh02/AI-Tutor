use crate::{
    companion_activity::{ActivityKind, ACTIVITIES},
    robot_companion::RobotCompanion,
    view::icon,
};
use serde_json::Value;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct RobotHomeProps {
    pub ptz: Value,
    pub camera: Value,
    pub audio: Value,
    pub ui_language: String,
    pub generating: bool,
    pub has_session: bool,
    pub learner_name: String,
    pub simulator: bool,
    pub on_chat: Callback<MouseEvent>,
    pub on_profile: Callback<MouseEvent>,
    pub motion_node: NodeRef,
    pub motion_identity: Option<Value>,
    pub motion_command: Option<Value>,
    pub on_motion_event: Callback<Value>,
}

#[function_component(RobotHome)]
pub fn robot_home(props: &RobotHomeProps) -> Html {
    let en = props.ui_language == "en";
    let avatar = props.learner_name.chars().next().unwrap_or('?').to_string();
    let (talk_action, talk_label) = match (props.has_session, en) {
        (true, true) => (props.on_chat.clone(), "Start talking"),
        (true, false) => (props.on_chat.clone(), "开始对话"),
        (false, true) => (props.on_profile.clone(), "Choose a learner to start"),
        (false, false) => (props.on_profile.clone(), "选择学习者开始对话"),
    };
    html! {
        <section class="robot-home" id="learning-space" aria-label={if en {"AI Tutor home"} else {"AI Tutor 首页"}}>
            <h1 class="visually-hidden">{if en {"AI Tutor companion for children"} else {"AI Tutor 儿童成长陪伴空间"}}</h1>
            <button class="home-profile" type="button" onclick={props.on_profile.clone()} title={if en {"Parent center"} else {"家长中心"}}>
                <span class="home-profile-avatar">{avatar}</span>
                <span class="home-profile-copy"><small>{if en {"Child"} else {"孩子"}}</small><strong>{&props.learner_name}</strong></span>
                <span class="home-profile-arrow">{icon("chevron")}</span>
            </button>
            <div class="home-robot-scene has-room" ref={props.motion_node.clone()}>
                <div class="home-room-layer" aria-hidden="true"><ai-tutor-room/></div>
                <RobotCompanion ptz={props.ptz.clone()} camera={props.camera.clone()} audio={props.audio.clone()} ui_language={props.ui_language.clone()} generating={props.generating}
                    motion_identity={props.motion_identity.clone()} motion_command={props.motion_command.clone()} on_motion_event={props.on_motion_event.clone()}/>
            </div>
            <div class="home-primary-actions">
                <button class="primary home-talk-button" type="button" onclick={talk_action}><span class="home-action-icon">{icon("mic")}</span><span>{talk_label}</span></button>
            </div>
        </section>
    }
}

#[derive(Properties, PartialEq)]
pub struct ActivityGalleryProps {
    pub ui_language: String,
    pub disabled: bool,
    pub has_draft: bool,
    pub selected: Option<ActivityKind>,
    pub on_select: Callback<ActivityKind>,
}

pub enum GalleryMessage {
    Preview(ActivityKind),
    Start,
}

pub struct ActivityGallery {
    preview: ActivityKind,
}

impl ActivityGallery {
    fn new(selected: Option<ActivityKind>) -> Self {
        Self {
            preview: selected.unwrap_or(ActivityKind::Story),
        }
    }

    fn choose(&mut self, props: &ActivityGalleryProps, message: GalleryMessage) -> bool {
        match message {
            GalleryMessage::Preview(kind) => {
                let changed = self.preview != kind;
                self.preview = kind;
                changed
            }
            GalleryMessage::Start => {
                if !props.disabled {
                    props.on_select.emit(self.preview);
                }
                false
            }
        }
    }
}

impl Component for ActivityGallery {
    type Properties = ActivityGalleryProps;
    type Message = GalleryMessage;

    fn create(ctx: &Context<Self>) -> Self {
        Self::new(ctx.props().selected)
    }

    fn update(&mut self, ctx: &Context<Self>, message: Self::Message) -> bool {
        self.choose(ctx.props(), message)
    }

    fn view(&self, ctx: &Context<Self>) -> Html {
        let props = ctx.props();
        let en = props.ui_language == "en";
        let preview = self.preview.metadata();
        html! {
            <section class="activity-gallery activity-page" id="activity-gallery" aria-labelledby="activity-gallery-title">
                <header class="activity-page-heading">
                    <h1 id="activity-gallery-title">{if en {"Activities"} else {"活动"}}</h1>
                </header>
                {if props.has_draft {html!{<p class="activity-draft-note" role="status">{if en {"You can keep editing your draft on the voice page."} else {"开始活动后，可以在语音页继续编辑你的草稿。"}}</p>}} else {Html::default()}}
                <div class="activity-page-grid" role="group" aria-label={if en {"Choose an activity to preview"} else {"选择一个活动查看预览"}}>
                    {for ACTIVITIES.iter().map(|activity| {
                        let kind = activity.kind;
                        let id = kind.id();
                        let selected = self.preview == kind;
                        let choose = ctx.link().callback(move |_| GalleryMessage::Preview(kind));
                        html! {
                            <button key={id} type="button" class={classes!("activity-card",selected.then_some("selected"),(kind == ActivityKind::Story).then_some("featured"))} data-activity={id} aria-pressed={selected.to_string()} aria-controls="activity-preview" onclick={choose}>
                                <span class={classes!("activity-icon",format!("activity-{id}"))}>{icon(activity.icon)}</span>
                                <span class="activity-copy"><strong>{activity.title(en)}</strong><small>{activity.description(en)}</small></span>
                                <span class="activity-choice-status">{if selected {html!{<>{icon("check")}{if en {"Previewing"} else {"预览中"}}</>}} else {html!{<>{if en {"Preview"} else {"查看"}}{icon("arrow")}</>}}}</span>
                            </button>
                        }
                    })}
                </div>
                <section class="activity-preview" id="activity-preview" aria-labelledby="activity-preview-title">
                    <span class={classes!("activity-preview-icon",format!("activity-{}", self.preview.id()))}>{icon(preview.icon)}</span>
                    <div class="activity-preview-copy" aria-live="polite">
                        <small>{if en {"Activity preview"} else {"活动预览"}}</small>
                        <h2 id="activity-preview-title">{preview.title(en)}</h2>
                        <p class="activity-prompt">{preview.description(en)}</p>
                        <details class="activity-prompt-details"><summary>{if en {"How the tutor will guide you"} else {"小宇会怎样陪你"}}</summary><p>{preview.prompt(en)}</p></details>
                    </div>
                    <button class="primary activity-start" type="button" disabled={props.disabled} onclick={ctx.link().callback(|_| GalleryMessage::Start)}>
                        {if en {"Start activity"} else {"开始活动"}}{icon("arrow")}
                    </button>
                </section>
            </section>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    #[test]
    fn preview_is_local_and_start_keeps_its_kind_across_language_and_draft_changes() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let received = Rc::clone(&starts);
        let mut props = ActivityGalleryProps {
            selected: Some(ActivityKind::Play),
            ui_language: "zh".into(),
            has_draft: false,
            disabled: false,
            on_select: Callback::from(move |kind| received.borrow_mut().push(kind)),
        };
        let mut gallery = ActivityGallery::new(props.selected);
        assert_eq!(gallery.preview, ActivityKind::Play);
        assert!(gallery.choose(&props, GalleryMessage::Preview(ActivityKind::Story)));
        assert!(starts.borrow().is_empty());

        props.ui_language = "en".into();
        props.has_draft = true;
        assert_eq!(
            gallery.preview.metadata().title(true),
            "Interactive stories"
        );
        gallery.choose(&props, GalleryMessage::Start);
        assert_eq!(*starts.borrow(), [ActivityKind::Story]);
    }

    #[test]
    fn unavailable_start_emits_nothing_and_does_not_lose_the_preview() {
        let starts = Rc::new(RefCell::new(Vec::new()));
        let received = Rc::clone(&starts);
        let mut props = ActivityGalleryProps {
            selected: None,
            ui_language: "en".into(),
            has_draft: true,
            disabled: true,
            on_select: Callback::from(move |kind| received.borrow_mut().push(kind)),
        };
        let mut gallery = ActivityGallery::new(props.selected);
        assert_eq!(gallery.preview, ActivityKind::Story);
        gallery.choose(&props, GalleryMessage::Preview(ActivityKind::Feelings));
        gallery.choose(&props, GalleryMessage::Start);
        assert!(starts.borrow().is_empty());

        props.disabled = false;
        gallery.choose(&props, GalleryMessage::Start);
        assert_eq!(*starts.borrow(), [ActivityKind::Feelings]);
    }
}
