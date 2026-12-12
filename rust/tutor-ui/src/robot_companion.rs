//! Read-only camera companion. Demo poses never enter a hardware command path.
#[path = "robot_companion_bridge.rs"]
pub mod bridge;
#[path = "robot_companion_scene.rs"]
pub mod scene;

use crate::api::{api, ApiResult};
use crate::view::icon;
use gloo_timers::callback::Interval;
use serde_json::{json, Value};
use wasm_bindgen::JsCast;
use yew::prelude::*;

#[derive(Properties, PartialEq)]
pub struct Props {
    pub ptz: Value,
    pub camera: Value,
    pub audio: Value,
    pub ui_language: String,
    pub generating: bool,
    /// Current five-part companion identity supplied by Home/Voice.
    #[prop_or_default]
    pub motion_identity: Option<Value>,
    /// Absent uses the wave-only rig. An extended virtual rig must be selected explicitly.
    #[prop_or_default]
    pub motion_profile: Option<String>,
    /// An edge issued after receiving the current binding. Never replay it on mount.
    #[prop_or_default]
    pub motion_command: Option<Value>,
    #[prop_or_default]
    pub on_motion_event: Callback<Value>,
}

impl Props {
    fn profile(&self) -> &str {
        self.motion_profile
            .as_deref()
            .unwrap_or(bridge::DEFAULT_PROFILE)
    }
}

pub enum Msg {
    Tick,
    Pose(u64, f64, ApiResult),
    ToggleDemo,
    DemoPose(f64, f64),
    ResetView,
    Greet,
    ToggleCharacter,
    MotionBindingChanged(String),
}

pub struct RobotCompanion {
    pose: Value,
    request_started_at: f64,
    request_epoch: u64,
    pending: bool,
    demo: bool,
    demo_pan: f64,
    demo_tilt: f64,
    character: String,
    node: NodeRef,
    motion: bridge::MotionBridge,
    renderer_state: Value,
    owner_state: Value,
    _timer: Interval,
}

fn readiness_label(state: &Value, english: bool) -> &'static str {
    match (state["state"].as_str(), state["reason"].as_str(), english) {
        (Some("ready"), _, true) => "Your companion is ready to move",
        (Some("ready"), _, false) => "伙伴已经准备好做动作",
        (Some("loading"), _, true) => "Loading your companion…",
        (Some("loading"), _, false) => "正在加载伙伴…",
        (Some("warming"), _, true) => "Preparing smooth movement…",
        (Some("warming"), _, false) => "正在准备流畅的动作…",
        (_, Some("reduced_motion"), true) => "Movement is off because reduced motion is enabled",
        (_, Some("reduced_motion"), false) => "已根据减少动态效果的偏好暂停动作",
        (_, Some("voice"), true) => "Movement will be available after listening or speaking",
        (_, Some("voice"), false) => "聆听或说话结束后可以做动作",
        (_, Some("slow_renderer"), true) => "Movement is paused because rendering is too slow",
        (_, Some("slow_renderer"), false) => "当前设备暂不能流畅播放动作，动作已暂停",
        (_, Some("hidden" | "offscreen" | "zero_area" | "element_hidden"), true) => {
            "Movement pauses while your companion is out of view"
        }
        (_, Some("hidden" | "offscreen" | "zero_area" | "element_hidden"), false) => {
            "伙伴不在可见区域时暂停动作"
        }
        (_, _, true) => "Movement is temporarily unavailable",
        (_, _, false) => "暂时无法做动作",
    }
}

fn now() -> f64 {
    crate::preview_browser::now()
}
fn visible() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_some_and(|d| !d.hidden())
}
fn fresh(pose: &Value, elapsed_ms: f64) -> bool {
    pose["pose_source"] == "controller_readback"
        && pose["freshness"] == "fresh"
        && pose["active"] == true
        && pose["connected"] == true
        && elapsed_ms.is_finite()
        && elapsed_ms >= 0.0
        && ["sample_age_ms", "frame_age_ms"].iter().all(|key| {
            pose[*key]
                .as_f64()
                .is_some_and(|age| age.is_finite() && age >= 0.0 && age + elapsed_ms <= 1000.0)
        })
        && pose["pan_deg"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v.abs() <= 180.0)
        && pose["tilt_deg"]
            .as_f64()
            .is_some_and(|v| v.is_finite() && v.abs() <= 90.0)
}
fn awaiting_pose(camera: &Value) -> Value {
    // General state responses have no per-pose transport timing. Wait for the
    // timed pose poll before presenting them as current device feedback.
    json!({"camera_session_id":camera["camera_session_id"],
        "connected":camera["state"] == "running", "active":false,
        "freshness":"unavailable", "pose_source":"unknown"})
}
fn response_pose(camera: &Value, mut pose: Value) -> Value {
    let expected = &camera["camera_session_id"];
    if expected.as_str().is_none_or(str::is_empty) || pose["camera_session_id"] != *expected {
        // The scalar endpoint may observe a reconnect before the general-state
        // poll. Its new session invalidates both the old display and JS cache.
        pose["active"] = json!(false);
        pose["freshness"] = json!("unavailable");
    }
    pose
}
fn render_pose(pose: &Value, elapsed_ms: f64) -> Value {
    let live = fresh(pose, elapsed_ms);
    json!({"pan_deg":if live {pose["pan_deg"].clone()} else {Value::Null},
        "tilt_deg":if live {pose["tilt_deg"].clone()} else {Value::Null},
        "neutral_pan_deg":0,"neutral_tilt_deg":0,"pan_sign":-1,"tilt_sign":1,
        "source":if live {"feedback"} else {"unknown"},"fresh":live,
        "connected":pose["connected"]==true,"revision":pose["revision"],
        "camera_session_id":pose["camera_session_id"]})
}
fn degrees(value: f64) -> String {
    if value.abs() < 0.05 {
        "0°".into()
    } else {
        format!("{value:+.0}°")
    }
}

fn mood(props: &Props) -> &'static str {
    if props.audio["recording"] == true {
        "listening"
    } else if matches!(props.audio["state"].as_str(), Some("speaking" | "playing")) {
        "speaking"
    } else if matches!(
        props.audio["state"].as_str(),
        Some("synthesizing" | "preparing")
    ) || props.generating
    {
        "thinking"
    } else {
        "idle"
    }
}

impl RobotCompanion {
    fn refresh_motion(&mut self, ctx: &Context<Self>, reason: &str) {
        let props = ctx.props();
        if let Some(identity) = props.motion_identity.as_ref() {
            let blocked = if !visible() {
                Some("hidden")
            } else if self.character != "robot" {
                Some("character_changed")
            } else if mood(props) != "idle" {
                Some("voice")
            } else {
                None
            };
            // The document's hidden flag can change before the element handles visibilitychange.
            // Stop synchronously so a genuine interruption can reach the original callback.
            if let Some(reason) = blocked {
                self.motion.invalidate(reason, &props.on_motion_event);
            }
            self.motion.refresh(
                blocked.is_none().then_some(identity),
                props.profile(),
                reason,
                &props.on_motion_event,
            );
        }
    }

    fn refresh_motion_state(&mut self, ctx: &Context<Self>) -> bool {
        let renderer = self.motion.renderer_state();
        let owner = self.motion.owner_state();
        let changed = renderer != self.renderer_state || owner != self.owner_state;
        if renderer != self.renderer_state {
            self.renderer_state = renderer;
            ctx.props()
                .on_motion_event
                .emit(json!({"kind":"renderer_state","state":self.renderer_state}));
        }
        if owner != self.owner_state {
            self.owner_state = owner;
            ctx.props()
                .on_motion_event
                .emit(json!({"kind":"owner_state","state":self.owner_state}));
        }
        changed
    }
}

impl Component for RobotCompanion {
    type Message = Msg;
    type Properties = Props;
    fn create(ctx: &Context<Self>) -> Self {
        let link = ctx.link().clone();
        let character = web_sys::window()
            .and_then(|window| window.local_storage().ok().flatten())
            .and_then(|storage| {
                storage
                    .get_item("ai-tutor-companion-character")
                    .ok()
                    .flatten()
            })
            .filter(|value| value == "robot" || value == "whale")
            .unwrap_or_else(|| "robot".into());
        Self {
            pose: awaiting_pose(&ctx.props().camera),
            request_started_at: now(),
            request_epoch: 0,
            pending: false,
            demo: false,
            demo_pan: 0.0,
            demo_tilt: 0.0,
            character,
            node: NodeRef::default(),
            motion: bridge::MotionBridge::default(),
            renderer_state: json!({"state":"loading","reason":null}),
            owner_state: Value::Null,
            _timer: Interval::new(200, move || link.send_message(Msg::Tick)),
        }
    }
    fn changed(&mut self, ctx: &Context<Self>, old: &Props) -> bool {
        let props = ctx.props();
        if props.motion_identity != old.motion_identity || props.profile() != old.profile() {
            self.motion
                .invalidate("profile_changed", &old.on_motion_event);
        } else if mood(props) != "idle" && mood(old) == "idle" {
            self.motion.invalidate("voice", &props.on_motion_event);
        }
        if props.motion_command != old.motion_command {
            if let Some(command) = props.motion_command.as_ref() {
                self.motion.command(command, now(), &props.on_motion_event);
            }
        }
        if ctx.props().camera["camera_session_id"] != old.camera["camera_session_id"]
            || ctx.props().camera["state"] != old.camera["state"]
        {
            self.request_epoch += 1;
            self.pending = false;
            self.pose = awaiting_pose(&ctx.props().camera);
            self.request_started_at = now();
        }
        true
    }
    fn rendered(&mut self, ctx: &Context<Self>, _first: bool) {
        let props = ctx.props();
        let host = props
            .motion_identity
            .as_ref()
            .and_then(|_| self.node.cast());
        self.motion.attach(
            host,
            ctx.link().callback(Msg::MotionBindingChanged),
            &props.on_motion_event,
        );
        self.refresh_motion(ctx, "binding_changed");
        if self.motion.renderer_state() != self.renderer_state
            || self.motion.owner_state() != self.owner_state
        {
            ctx.link()
                .send_message(Msg::MotionBindingChanged("state_changed".into()));
        }
    }
    fn destroy(&mut self, ctx: &Context<Self>) {
        self.motion
            .invalidate("unmounted", &ctx.props().on_motion_event);
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::Tick => {
                self.motion.expire(now());
                if !visible() {
                    return false;
                }
                if !self.pending && ctx.props().camera["state"] == "running" {
                    self.pending = true;
                    let epoch = self.request_epoch;
                    let started_at = now();
                    let link = ctx.link().clone();
                    wasm_bindgen_futures::spawn_local(async move {
                        link.send_message(Msg::Pose(
                            epoch,
                            started_at,
                            api("/api/camera/pose", "GET", None).await,
                        ));
                    });
                }
                // Expire a once-fresh pose even if the next request never returns.
                !self.demo
                    && self.pose["active"] == true
                    && !fresh(&self.pose, now() - self.request_started_at)
            }
            Msg::Pose(epoch, started_at, result) => {
                if epoch != self.request_epoch {
                    return false;
                }
                self.pending = false;
                match result {
                    Ok(pose) => {
                        self.pose = response_pose(&ctx.props().camera, pose);
                        // Charge the full round trip conservatively; starting a
                        // new age clock at receipt would revive delayed samples.
                        self.request_started_at = started_at;
                    }
                    Err(_) => {
                        self.pose["active"] = json!(false);
                        self.pose["freshness"] = json!("stale");
                    }
                }
                true
            }
            Msg::ToggleDemo => {
                self.demo = !self.demo;
                self.demo_pan = 0.0;
                self.demo_tilt = 0.0;
                true
            }
            Msg::DemoPose(pan, tilt) => {
                if !self.demo {
                    return false;
                }
                self.demo_pan = pan;
                self.demo_tilt = tilt;
                true
            }
            Msg::ResetView => {
                if let Some(node) = self.node.cast::<web_sys::HtmlElement>() {
                    if let Ok(method) = js_sys::Reflect::get(node.as_ref(), &"resetView".into()) {
                        if let Some(method) = method.dyn_ref::<js_sys::Function>() {
                            let _ = method.call0(node.as_ref());
                        }
                    }
                }
                false
            }
            Msg::ToggleCharacter => {
                self.motion
                    .invalidate("character_changed", &ctx.props().on_motion_event);
                self.character = if self.character == "robot" {
                    "whale".into()
                } else {
                    "robot".into()
                };
                if let Some(storage) =
                    web_sys::window().and_then(|window| window.local_storage().ok().flatten())
                {
                    let _ = storage.set_item("ai-tutor-companion-character", &self.character);
                }
                true
            }
            Msg::Greet => {
                if let Some(node) = self.node.cast::<web_sys::HtmlElement>() {
                    if let Ok(method) = js_sys::Reflect::get(node.as_ref(), &"greet".into()) {
                        if let Some(method) = method.dyn_ref::<js_sys::Function>() {
                            let _ = method.call0(node.as_ref());
                        }
                    }
                }
                false
            }
            Msg::MotionBindingChanged(reason) => {
                self.refresh_motion(ctx, &reason);
                self.refresh_motion_state(ctx)
            }
        }
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        let en = ctx.props().ui_language == "en";
        let companion_name = if self.character == "whale" {
            "小澜"
        } else {
            "小宇"
        };
        let live = fresh(&self.pose, now() - self.request_started_at);
        let (pose, pan, tilt) = if self.demo {
            (
                json!({"pan_deg":self.demo_pan,"tilt_deg":self.demo_tilt,
                "neutral_pan_deg":0,"neutral_tilt_deg":0,"pan_sign":-1,"tilt_sign":1,
                "source":"demo","connected":false,"fresh":true,
                "camera_session_id":self.pose["camera_session_id"],
                "revision":format!("demo:{}:{}",self.demo_pan,self.demo_tilt)}),
                degrees(self.demo_pan),
                degrees(self.demo_tilt),
            )
        } else {
            (
                render_pose(&self.pose, now() - self.request_started_at),
                if live {
                    degrees(self.pose["pan_deg"].as_f64().unwrap())
                } else {
                    "—".into()
                },
                if live {
                    degrees(self.pose["tilt_deg"].as_f64().unwrap())
                } else {
                    "—".into()
                },
            )
        };
        let camera_running = ctx.props().camera["state"] == "running";
        let status = if self.demo {
            if en {
                "Demo movement".to_owned()
            } else {
                "演示动作".to_owned()
            }
        } else if ctx.props().audio["recording"] == true {
            if en {
                "I'm listening".to_owned()
            } else {
                "我在认真听".to_owned()
            }
        } else if ctx.props().generating {
            if en {
                "Let me think…".to_owned()
            } else {
                "让我想一想…".to_owned()
            }
        } else if matches!(
            ctx.props().audio["state"].as_str(),
            Some("speaking" | "playing")
        ) {
            if en {
                "Sharing an idea".to_owned()
            } else {
                "说给你听".to_owned()
            }
        } else if live {
            if en {
                format!(
                    "{} is with you",
                    if self.character == "whale" {
                        "Xiao Lan"
                    } else {
                        "Xiao Yu"
                    }
                )
            } else {
                format!("{companion_name}在陪着你")
            }
        } else if camera_running {
            if en {
                format!(
                    "{} is ready",
                    if self.character == "whale" {
                        "Xiao Lan"
                    } else {
                        "Xiao Yu"
                    }
                )
            } else {
                format!("{companion_name}准备好了")
            }
        } else {
            if en {
                format!(
                    "{} is ready",
                    if self.character == "whale" {
                        "Xiao Lan"
                    } else {
                        "Xiao Yu"
                    }
                )
            } else {
                format!("{companion_name}准备好了")
            }
        };
        let source = if self.demo {
            if en {
                "Local preview · no device movement"
            } else {
                "本地体验 · 不控制设备"
            }
        } else if live {
            if en {
                "Live controller readback"
            } else {
                "来自设备控制器的实时反馈"
            }
        } else if camera_running {
            if en {
                "No fresh feedback · holding the last pose"
            } else {
                "暂无新鲜反馈，保留上次姿态"
            }
        } else {
            if en {
                "Connect a camera to sync your companion"
            } else {
                "连接摄像头，让伙伴同步真实转动"
            }
        };
        let mood = mood(ctx.props());
        html! {
            <div class={classes!("robot-companion",self.demo.then_some("is-demo"),live.then_some("is-live"))} data-pose-source={if self.demo {"demo"} else if live {"controller_readback"} else {"unknown"}}>
                <style>{include_str!("../../../frontend/robot-companion.css")}</style>
                <div class="robot-topline"><span class="robot-presence"><i/>{status}</span>
                    <button class="robot-character-switch" onclick={ctx.link().callback(|_|Msg::ToggleCharacter)} title={if en {"Switch companion"} else {"切换陪伴伙伴"}} aria-label={if en {"Switch companion"} else {"切换陪伴伙伴"}}>{icon("sparkle")}<span>{if en {"Switch"} else {"换伙伴"}}</span></button>
                    <button class="robot-reset" onclick={ctx.link().callback(|_|Msg::ResetView)} title={if en {"Reset viewing angle"} else {"恢复观察视角"}} aria-label={if en {"Reset viewing angle"} else {"恢复观察视角"}}>{icon("refresh")}</button>
                </div>
                <div class="robot-canvas-wrap"><ai-tutor-robot ref={self.node.clone()} pose={pose.to_string()} mood={mood} character={self.character.clone()} lang={if en {"en"} else {"zh"}} aria-label={if en {"3D companion showing camera orientation"} else {"显示摄像头转动姿态的3D伙伴"}}/></div>
                <div class="robot-view-hint">{if en {"Drag to look around · double-click to reset"} else {"拖动看看小宇 · 双击恢复视角"}}</div>
                {if ctx.props().motion_identity.is_some() && self.character == "robot" {
                    html!{<p class="robot-source-note robot-readiness-status" role="status" aria-live="polite" style="pointer-events:none;font-size:0.8rem;color:#284a66"
                        data-renderer-state={self.renderer_state["state"].as_str().unwrap_or("unavailable").to_owned()}
                        data-motion-owner-phase={self.owner_state["phase"].as_str().unwrap_or("retired").to_owned()}>
                        {readiness_label(&self.renderer_state, en)}
                    </p>}
                } else {Html::default()}}
                <details class="robot-motion-panel">
                    <summary onclick={ctx.link().callback(|_|Msg::Greet)} title={if en {"Tap the robot to say hello, or try a pose"} else {"轻点机器人打个招呼，或体验动作"}}>{icon("hand")}<span>{if en {"Say hello".to_owned()} else {format!("和{companion_name}互动")}}</span>{icon("chevron")}</summary>
                    <div class="robot-motion-content">
                        <div class="robot-pose-strip">
                            <div class="robot-angle"><span>{if en {"PAN"} else {"水平转动"}}</span><strong>{pan}</strong></div>
                            <div class="robot-angle"><span>{if en {"TILT"} else {"抬头低头"}}</span><strong>{tilt}</strong></div>
                            <button class={classes!("robot-demo-toggle",self.demo.then_some("selected"))} aria-pressed={self.demo.to_string()} onclick={ctx.link().callback(|_|Msg::ToggleDemo)}>{if self.demo {if en {"Back to live"} else {"回到真实同步"}} else if en {"Try a pose"} else {"体验动作"}}</button>
                        </div>
                        <p class="robot-source-note" role="status">{source}</p>
                        {if self.demo {html!{<div class="robot-demo-poses" aria-label={if en {"Demo poses only"} else {"仅演示姿态"}}>
                            <button onclick={ctx.link().callback(|_|Msg::DemoPose(25.0,0.0))}>{if en {"Look left"} else {"向左看"}}</button>
                            <button onclick={ctx.link().callback(|_|Msg::DemoPose(0.0,18.0))}>{if en {"Look up"} else {"抬抬头"}}</button>
                            <button onclick={ctx.link().callback(|_|Msg::DemoPose(-25.0,0.0))}>{if en {"Look right"} else {"向右看"}}</button>
                            <button onclick={ctx.link().callback(|_|Msg::DemoPose(0.0,0.0))}>{if en {"Hello!"} else {"看这里"}}</button>
                        </div>}} else {Html::default()}}
                    </div>
                </details>
            </div>
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_current_controller_feedback_drives_the_live_robot() {
        let mut pose = json!({"pose_source":"controller_readback","freshness":"fresh","active":true,"connected":true,"pan_deg":17,"tilt_deg":24,"sample_age_ms":100,"frame_age_ms":80,"revision":"a:2"});
        let view = render_pose(&pose, 50.0);
        assert_eq!(view["source"], "feedback");
        assert_eq!(view["pan_deg"], 17);
        assert_eq!(view["tilt_deg"], 24);
        assert_eq!(view["pan_sign"], -1);
        assert_eq!(view["tilt_sign"], 1);
        assert_eq!(render_pose(&pose, 901.0)["source"], "unknown");
        pose["pose_source"] = json!("commanded");
        assert!(render_pose(&pose, 0.0)["pan_deg"].is_null());
        pose["pose_source"] = json!("controller_readback");
        pose["connected"] = json!(false);
        assert_eq!(render_pose(&pose, 0.0)["source"], "unknown");
    }

    #[test]
    fn transport_delay_and_frame_age_cannot_revive_stale_feedback() {
        let mut pose = json!({"pose_source":"controller_readback","freshness":"fresh","active":true,"connected":true,"pan_deg":17,"tilt_deg":24,"sample_age_ms":100,"frame_age_ms":80});
        // A response created at t=0 arrives at t=1200, below the API timeout.
        assert_eq!(render_pose(&pose, 1200.0)["source"], "unknown");
        pose["sample_age_ms"] = json!(20);
        pose["frame_age_ms"] = json!(990);
        assert_eq!(render_pose(&pose, 10.0)["source"], "feedback");
        assert_eq!(render_pose(&pose, 20.0)["source"], "unknown");
    }

    #[test]
    fn unmeasured_state_snapshots_wait_for_the_timed_pose_poll() {
        let camera = json!({"state":"running","camera_session_id":"b",
            "pose":{"pose_source":"controller_readback","freshness":"fresh",
                "active":true,"connected":true,"pan_deg":40,"tilt_deg":10,
                "sample_age_ms":0,"frame_age_ms":0}});
        let view = render_pose(&awaiting_pose(&camera), 0.0);
        assert_eq!(view["source"], "unknown");
        assert_eq!(view["camera_session_id"], "b");
        assert!(view["pan_deg"].is_null());
    }

    #[test]
    fn new_camera_response_invalidates_the_old_live_display_immediately() {
        let camera = json!({"state":"running","camera_session_id":"a"});
        let pose = json!({"camera_session_id":"b","pose_source":"controller_readback",
            "freshness":"fresh","active":true,"connected":true,"pan_deg":17,
            "tilt_deg":24,"sample_age_ms":20,"frame_age_ms":20});
        let accepted = response_pose(&camera, pose);
        let view = render_pose(&accepted, 0.0);
        assert_eq!(view["source"], "unknown");
        assert_eq!(view["camera_session_id"], "b");
        assert!(view["pan_deg"].is_null());
    }
}
