use crate::{
    activity_history_state::{ContinuationIntent, ContinueRequest, HistoricalActivity},
    activity_start::{
        self, ActivityStart, StartAttempt, StartDrafts, StartResponse, StartedActivity,
    },
    api::{
        activity_transition_calls, api, calls, continue_activity, ActivityTransition, ApiResult,
        Call, ContinueResult,
    },
    browser_audio::{AudioPhase, BrowserAudio, BrowserAudioTicket, PlaybackEvent},
    companion_activity::ActivityKind,
    comparison_state::{ComparisonGuard, ComparisonOwner},
    forget_preview_state::{self, ForgetOwner, ForgetSelection},
    i18n::t,
    learning_question::{
        question_voice_supported, AnswerVoice, AnswerVoiceAction, QuestionCapture,
        QuestionRecording,
    },
    model::{
        list, local_activity_owner, recoverable_input, retry_unshown_turns, session_learner, text,
        AudioTicket, ChatViewport, DeliveryRequests, IntentGuard, ModuleDraft, RequestVersion,
    },
    motion_adapter,
    motion_intent::{
        MotionCancelReason, MotionCancellation, MotionIntent, MotionPhase, MotionProtocol,
        MotionScope, MotionTicket,
    },
    motion_session::{self, FrozenMotionContract, MotionEffect, MotionJob, MotionSession},
    navigation::{AppView, RouteListener},
    preview_browser::{hidden, VisibilityListener},
    product_workflow,
    recording_draft::{FinalText, RecordingDraft, RecordingTicket, ReviewKind, SubmittedDraft},
    speech_intent::{SpeechIntent, SpeechKey},
    submission_recovery::{
        self, Attempt as SubmissionAttempt, Operation, Recovery, SavedIntent,
        Status as SubmissionStatus,
    },
    tutor_display::{WholeDisplayOpportunity, WholeReplyKey},
    voice_loop::{
        Device as LoopDevice, LoopKey, Owner as LoopOwner, Phase as LoopPhase, VoiceLoop,
    },
};
use gloo_timers::callback::Timeout;
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
};
use wasm_bindgen::JsCast;
use yew::prelude::*;

#[derive(Clone)]
pub enum Field {
    Input,
    Camera,
    Microphone,
    LoopMicrophone,
    Name,
    Namespace,
    ModuleSource,
    Report,
    Language,
    UiLanguage,
    ReadingLevel,
    SpeechSpeed,
    HelpStyle,
    EditMemory,
}
#[derive(Clone)]
pub enum Action {
    Camera(bool),
    LookAtCamera,
    Track(String),
    ClearTrack,
    Send,
    VoiceSend,
    RecoverInput,
    Switch(String),
    Create,
    Modules,
    ConfirmInventory,
    NewActivity,
    ContinueActivity(HistoricalActivity),
    Finish,
    Settings(Value),
    UiSettings,
    Read(String),
    SpeechStop,
    Stop,
    SaveMemory,
    ConfirmDelete,
    Discover,
    PtzEnable(Value),
    PtzStop,
}
impl Action {
    fn permitted_while_busy(&self) -> bool {
        matches!(
            self,
            Self::Stop | Self::SpeechStop | Self::PtzStop | Self::Discover
        )
    }
}
pub enum Msg {
    AskSceneTutor(Value, String),
    FetchState(bool),
    StateResult(u64, ApiResult),
    Discover,
    Devices(bool, ApiResult),
    LoadMemories,
    Memories(u64, String, ApiResult),
    Field(Field, String),
    Navigate(AppView),
    RouteChanged(AppView),
    ToggleSpeak,
    PageVisibility(bool),
    CloseSegmentSpeech,
    SpeechClosed(u64, SpeechKey, ApiResult),
    ToggleTeacher,
    EscapeFallback,
    OpenModuleConfirmation,
    FocusTodayPlan,
    FocusComposer,
    FocusVoice,
    ConfirmTranscript,
    ChooseActivity(String, ActivityKind),
    ActivityStarted(StartAttempt, StartResponse),
    RetryActivityStart,
    ParkActivityStart,
    DismissActivityDrafts,
    PlanMotion,
    CancelMotion,
    MotionPlanned(MotionTicket, ApiResult),
    MotionExpired(MotionTicket),
    MotionCancelled(MotionCancellation, bool),
    MotionBridgeEvent(MotionScope, Value),
    MotionHttpResult(
        MotionJob,
        Option<product_workflow::MotionMutation>,
        Option<crate::api::MotionApiResult>,
    ),
    MotionTick,
    EditTranscript(String),
    RerecordTranscript,
    VoiceCaptions(bool),
    WholeVisible(String, WholeDisplayOpportunity),
    Module(String, bool),
    FormDone(u64, AudioTicket, String, Option<Value>, ApiResult),
    Action(Action),
    Done(
        u64,
        String,
        Option<AudioTicket>,
        Option<SubmittedDraft>,
        bool,
        ApiResult,
    ),
    TurnWritten(
        u64,
        AudioTicket,
        SubmittedDraft,
        crate::api::TurnWriteResult,
    ),
    ClearError,
    ConversationScrolled(i32, i32, i32),
    ShowLatest,
    OpenHistory,
    CloseHistory,
    ViewActivity(HistoricalActivity),
    RetryContinuation,
    ContinuationDone(u64, ContinueRequest, ContinueResult),
    VoiceBegin,
    VisionDone(u64, BrowserAudioTicket, ApiResult),
    VisionPlayback(PlaybackEvent),
    VisionPlaybackRefresh,
    VoiceEnabled(String, ApiResult),
    VoiceHeartbeat,
    VoiceHeartbeatResult(LoopKey, ApiResult),
    VoiceDrive,
    VoicePause,
    ToggleBargeIn,
    VoiceRecordStart,
    VoiceAudioStatus(RecordingTicket, ApiResult),
    RecordStart,
    RecordStarted(AudioTicket, ApiResult),
    RecordEnd,
    RecordTimeout(AudioTicket, RecordingTicket),
    Transcript(AudioTicket, RecordingTicket, ApiResult),
    AdoptRecordingText(ReviewKind, bool),
    DismissRecordingText(ReviewKind),
    ClearInputDraft,
    Delivered(
        u64,
        AudioTicket,
        String,
        String,
        u64,
        u64,
        String,
        Option<ApiResult>,
    ),
    StreamProgress(String, String),
    StreamComplete(String),
    StreamSync(String, String),
    ComparisonChanged(ComparisonGuard),
    ComparisonSettled(String, String),
    Edit(Value),
    Delete(ForgetOwner, Value),
    CancelDelete,
    OpenForget(ForgetSelection),
    CloseForget,
    ForgetApplied((ForgetOwner, Value)),
    EvidenceRevoked(ForgetOwner),
    LearningSaved,
    CheckSubmission,
    SubmissionChecked(SubmissionAttempt, Result<(u16, Value), String>),
    DismissSubmission,
    DiscoverSubmissions,
    SelectSubmission(SavedIntent),
    QuestionVoice(AnswerVoiceAction),
    QuestionRecordingStarted(QuestionCapture, AudioTicket, ApiResult),
    QuestionRecordingStopped(QuestionCapture, AudioTicket, RecordingTicket, ApiResult),
    QuestionRecordingTimeout(QuestionCapture),
    CancelEdit,
}

pub struct App {
    pub view: AppView,
    pub data: Value,
    pub cameras: Vec<Value>,
    pub microphones: Vec<Value>,
    pub memories: Vec<Value>,
    pub online: bool,
    pub error: String,
    pub busy: String,
    pub input: String,
    pub selected_activity: Option<ActivityKind>,
    pub activity_start: ActivityStart,
    pub motion_intent: MotionIntent,
    pub motion_session: MotionSession,
    motion_readiness: product_workflow::MotionReadiness,
    pub motion_node: NodeRef,
    motion_session_timer: Option<Timeout>,
    motion_mount: Option<String>,
    motion_revision: Rc<Cell<u64>>,
    motion_timer: Option<Timeout>,
    pub voice_captions_open: bool,
    pub camera_id: String,
    pub browser_audio: Rc<RefCell<BrowserAudio>>,
    vision_action_seq: Option<u64>,
    pub microphone_id: String,
    pub auto_speak: bool,
    pub teacher: bool,
    pub name: String,
    pub namespace: String,
    pub inventory: ModuleDraft,
    pub module_source: String,
    pub report_notice: String,
    pub language: String,
    pub ui_language: String,
    pub reading_level: String,
    pub speech_speed: String,
    pub help_style: String,
    pub edit_memory: Option<String>,
    pub edit_text: String,
    memory_edit_return: Option<String>,
    pub delete_target: Option<Value>,
    delete_owner: Option<ForgetOwner>,
    pub forget_selection: Option<ForgetSelection>,
    pub recording: bool,
    pub record_start_pending: bool,
    pub transcribing: bool,
    pub conversation: NodeRef,
    pub composer_input: NodeRef,
    pub memory_edit_input: NodeRef,
    pub voice_button: NodeRef,
    pub teacher_toggle: NodeRef,
    pub module_confirmation: NodeRef,
    pub historical_records: NodeRef,
    focus_request: Option<FocusTarget>,
    scroll_to_top: bool,
    pub chat_viewport: ChatViewport,
    pub history_before: Option<i64>,
    pub historical_activity: Option<HistoricalActivity>,
    pub continuation: ContinuationIntent,
    continuation_seq: Option<u64>,
    pub comparison_focus: u64,
    pub recording_draft: RecordingDraft,
    pub learning_refresh: u64,
    pub evidence_invalidation: u64,
    learning_polled_at_ms: u64,
    pub turn_recovery: Recovery,
    pub scene_teaching_nonce: Option<String>,
    pub saved_submissions: Vec<SavedIntent>,
    submission_attempts: HashMap<u64, (SubmissionAttempt, String, String, u64)>,
    recovery_checked_owner: Option<ForgetOwner>,
    pub answer_voice: AnswerVoice,
    answer_binding: Option<RecordingTicket>,
    answer_ticket: Option<AudioTicket>,
    answer_timer: Option<Timeout>,
    answer_release_pending: bool,
    pub voice_loop: VoiceLoop,
    pub loop_microphone: Option<LoopDevice>,
    pub barge_in_requested: bool,
    loop_timer: Option<Timeout>,
    loop_enable_pending: Option<String>,
    loop_heartbeat_pending: Option<LoopKey>,
    loop_start_ticket: Option<AudioTicket>,
    loop_submit_seq: Option<u64>,
    comparison_guard: Option<ComparisonGuard>,
    comparison_refresh_after: Option<u64>,
    history_scroll: Option<i32>,
    guard: Rc<RefCell<IntentGuard>>,
    record_ticket: Option<AudioTicket>,
    release_pending: bool,
    state_seq: u64,
    state_started_at_ms: u64,
    state_loading: bool,
    state_checked: bool,
    action_seq: u64,
    submission_pending: Option<u64>,
    refresh_after_action: Option<u64>,
    memory_requests: RequestVersion,
    state_timer: Option<Timeout>,
    record_timer: Option<Timeout>,
    shown: VecDeque<String>,
    delivery_pending: DeliveryRequests,
    delivery_attempts: HashMap<String, u8>,
    delivery_retry_blocked: HashSet<String>,
    pending_read: Option<(AudioTicket, u64, String)>,
    voice_auto_read: Option<(String, String)>,
    stream_blocked_request: Option<String>,
    speech_intent: SpeechIntent,
    speech_close_pending: Option<(u64, SpeechKey)>,
    speech_close_seq: u64,
    _visibility: Option<VisibilityListener>,
    _route_listener: Option<RouteListener>,
    _escape_fallback: Option<EscapeFallback>,
}

/// Replacing an unavailable diagnostics panel can move focus to document.body,
/// outside the app root's normal bubbling handler. Keep that one recovery path
/// keyboard-accessible without intercepting events already handled by dialogs.
struct EscapeFallback {
    window: web_sys::Window,
    listener: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::KeyboardEvent)>,
}
impl EscapeFallback {
    fn new(notify: Callback<()>) -> Option<Self> {
        let window = web_sys::window()?;
        let listener = wasm_bindgen::closure::Closure::new(move |event: web_sys::KeyboardEvent| {
            if event.key() == "Escape"
                && !event.default_prevented()
                && event
                    .target()
                    .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
                    .is_some_and(|element| matches!(element.tag_name().as_str(), "BODY" | "HTML"))
            {
                notify.emit(());
            }
        });
        window
            .add_event_listener_with_callback("keydown", listener.as_ref().unchecked_ref())
            .ok()?;
        Some(Self { window, listener })
    }
}
impl Drop for EscapeFallback {
    fn drop(&mut self) {
        let _ = self
            .window
            .remove_event_listener_with_callback("keydown", self.listener.as_ref().unchecked_ref());
    }
}

#[derive(Clone, Copy)]
enum FocusTarget {
    Modules,
    TodayPlan,
    Composer,
    VoiceButton,
    MemoryEdit,
    TeacherToggle,
    HistoricalRecords,
}

fn focus_waits_for_enabled_control(target: Option<FocusTarget>, busy: bool) -> bool {
    busy && matches!(
        target,
        Some(
            FocusTarget::TodayPlan
                | FocusTarget::Composer
                | FocusTarget::VoiceButton
                | FocusTarget::MemoryEdit
        )
    )
}

impl App {
    fn installed_motion_contract(data: &Value) -> Option<FrozenMotionContract> {
        let advertised = &data["capabilities"]["companion_motion"];
        if !advertised.is_null() {
            return FrozenMotionContract::advertised(advertised);
        }
        FrozenMotionContract::verify(
            option_env!("AI_TUTOR_C1_PM_CONTRACT_SHA"),
            option_env!("AI_TUTOR_INSTALLED_CONTRACT_SHA").unwrap_or(""),
            motion_adapter::C1_VERSION,
            option_env!("AI_TUTOR_B_RENDERER_VERSION").unwrap_or(""),
            option_env!("AI_TUTOR_C1_ROUTES_ASSETS_READY") == Some("1"),
        )
    }
    fn refresh_motion_contract(&mut self, ctx: &Context<Self>) {
        let contract = Self::installed_motion_contract(&self.data);
        if self.motion_session.enabled() != contract.is_some() {
            self.stop_motion(ctx, MotionCancelReason::Preempted);
            self.motion_session = MotionSession::new(contract);
            self.motion_mount = motion_adapter::new_request_id();
        }
    }
    pub fn motion_phase(&self) -> MotionPhase {
        if self.motion_session.enabled() {
            self.motion_session.phase()
        } else {
            self.motion_intent.phase()
        }
    }
    pub fn motion_pending(&self) -> bool {
        if self.motion_session.enabled() {
            self.motion_session.busy()
        } else {
            self.motion_intent.busy()
        }
    }
    pub fn motion_bridge_callback(&self, ctx: &Context<Self>) -> Callback<Value> {
        let scope = self.motion_scope();
        ctx.link().batch_callback(move |event| {
            scope
                .clone()
                .map(|scope| Msg::MotionBridgeEvent(scope, event))
        })
    }
    fn mounted_motion_robot(&self) -> Option<web_sys::Element> {
        let host = self.motion_node.cast::<web_sys::Element>()?;
        host.is_connected().then_some(())?;
        host.query_selector("ai-tutor-robot").ok().flatten()
    }
    fn live_motion_binding(&self) -> Option<Value> {
        let host = self.motion_node.cast::<web_sys::Element>()?;
        host.is_connected().then_some(())?;
        match host.query_selector("ai-tutor-robot").ok()? {
            Some(robot) => motion_session::read_robot_binding(&robot),
            None => Some(Value::Null),
        }
    }
    fn drive_motion_session(&mut self, ctx: &Context<Self>) {
        loop {
            let effects = self.motion_session.take_effects();
            if effects.is_empty() {
                break;
            }
            for effect in effects {
                match effect {
                    MotionEffect::Post {
                        job,
                        request,
                        timeout_ms,
                    } => {
                        let mutation = self.motion_readiness.begin(
                            request.path,
                            &request.body,
                            self.state_seq,
                        );
                        ctx.link().send_future(async move {
                            let result = if let Some(budget) =
                                job.take_timeout_ms(Self::motion_now(), !hidden(), timeout_ms)
                            {
                                Some(crate::api::motion_api(request, budget).await)
                            } else {
                                None
                            };
                            Msg::MotionHttpResult(job, mutation, result)
                        });
                    }
                    MotionEffect::ReadSnapshot {
                        job,
                        page_mount_id,
                        binding,
                    } => {
                        if !job.take_dispatch(Self::motion_now(), !hidden()) {
                            continue;
                        }
                        let snapshot = if self
                            .motion_scope()
                            .is_some_and(|scope| scope.mount_id == page_mount_id)
                        {
                            self.mounted_motion_robot().and_then(|robot| {
                                motion_session::read_robot_snapshot(&robot, &binding)
                            })
                        } else {
                            None
                        };
                        self.motion_session.snapshot_result(
                            job,
                            snapshot.as_ref(),
                            Self::motion_now(),
                        );
                    }
                }
            }
        }
        self.motion_session_timer = None;
        if let Some(deadline) = self.motion_session.next_deadline() {
            let delay = deadline
                .saturating_sub(Self::motion_now())
                .saturating_add(1)
                .min(u32::MAX as u64) as u32;
            let link = ctx.link().clone();
            self.motion_session_timer = Some(Timeout::new(delay, move || {
                link.send_message(Msg::MotionTick)
            }));
        }
    }
    pub fn can_choose_activity(&self) -> bool {
        self.online
            && self.has_session()
            && self.busy.is_empty()
            && !self.activity_transition_pending()
            && !self.comparison_saving()
            && !self.sending_request()
            && !self.recording
            && !self.record_start_pending
            && !self.transcribing
            && !self.answer_capture_active()
            && !matches!(self.answer_voice, AnswerVoice::Review(_))
            && self.recording_draft.review(ReviewKind::Replaced).is_none()
            && self
                .recording_draft
                .review(ReviewKind::Submission)
                .is_none()
            && self.activity_start.held_drafts(&self.data).is_none()
            && self.delete_target.is_none()
            && self.forget_selection.is_none()
            && (self.data["session"]["status"] != "finished"
                || activity_start::available(&self.data))
    }
    fn launch_activity_start(&mut self, ctx: &Context<Self>, attempt: StartAttempt) {
        self.pause_voice_loop(ctx, "user");
        self.stop_motion(ctx, MotionCancelReason::Preempted);
        self.reset_browser_audio();
        self.pending_read = None;
        self.close_segment_speech(ctx, "user");
        ctx.link().send_future(async move {
            let response = activity_start::post(&attempt).await;
            Msg::ActivityStarted(attempt, response)
        });
    }
    fn apply_started_activity(&mut self, ctx: &Context<Self>, started: StartedActivity) {
        if self.activity_start.restore(
            &started,
            &self.data,
            &mut self.input,
            &mut self.recording_draft,
        ) {
            self.selected_activity = Some(started.kind);
            self.navigate(ctx, AppView::Voice, true);
        }
    }
    fn motion_now() -> u64 {
        web_sys::window()
            .and_then(|window| window.performance())
            .map(|clock| clock.now())
            .filter(|now| now.is_finite() && *now >= 0.0)
            .map(|now| now as u64)
            .unwrap_or(u64::MAX)
    }
    fn motion_scope(&self) -> Option<MotionScope> {
        if !matches!(self.view, AppView::Home | AppView::Voice) || hidden() {
            return None;
        }
        MotionScope::capture(
            &self.data,
            self.selected_activity,
            self.motion_mount.as_deref()?,
            None,
        )
    }
    pub fn scene_scope(&self) -> Option<MotionScope> {
        let capability = &self.data["capabilities"]["companion_scene"];
        if !crate::scene_workflow::scene_capable(capability) {
            return None;
        }
        crate::scene_workflow::id(&self.data["session"]["activity_id"])?;
        MotionScope::capture(
            &self.data,
            self.selected_activity,
            self.motion_mount.as_deref()?,
            None,
        )
    }
    pub fn scene_blocked(&self) -> bool {
        self.scene_block_reason().is_some()
    }
    pub fn connecting_first_time(&self) -> bool {
        !self.state_checked
    }
    pub fn scene_block_reason(&self) -> Option<crate::scene_workflow::SceneBlock> {
        use crate::scene_workflow::SceneBlock;
        if !self.online {
            return Some(SceneBlock::Offline);
        }
        if hidden() {
            return Some(SceneBlock::Hidden);
        }
        if self.recording
            || self.record_start_pending
            || self.transcribing
            || self.answer_capture_active()
            || self.data["audio"]["recording"] == true
            || matches!(
                self.data["audio"]["state"].as_str(),
                Some("recording" | "transcribing")
            )
            || matches!(
                self.voice_loop.phase,
                crate::voice_loop::Phase::Starting
                    | crate::voice_loop::Phase::Listening
                    | crate::voice_loop::Phase::Finalizing
            )
        {
            return Some(SceneBlock::Recording);
        }
        if matches!(
            self.data["audio"]["state"].as_str(),
            Some("synthesizing" | "preparing" | "speaking" | "playing")
        ) || matches!(
            self.browser_audio.borrow().phase(),
            AudioPhase::Starting | AudioPhase::Playing
        ) {
            return Some(SceneBlock::ReadAloud);
        }
        if self.teacher {
            return Some(SceneBlock::Teacher);
        }
        (!self.busy.is_empty()
            || self.activity_transition_pending()
            || self.comparison_saving()
            || self.sending_request()
            || self.delete_target.is_some()
            || self.forget_selection.is_some()
            || matches!(
                self.data["session"]["status"].as_str(),
                Some("generating" | "running")
            ))
        .then_some(SceneBlock::Busy)
    }
    pub fn motion_lease_wait(&self) -> bool {
        self.motion_session.enabled() && self.motion_readiness.lease_wait(Self::motion_now())
    }
    pub fn can_plan_motion(&self) -> bool {
        self.online
            && self.scene_block_reason().is_none()
            && self.busy.is_empty()
            && !self.motion_intent.busy()
            && (!self.motion_session.enabled()
                || (self.motion_session.can_start()
                    && self.motion_readiness.ready(Self::motion_now())))
            && self.motion_intent.phase() != MotionPhase::Cancelling
            && !self.activity_transition_pending()
            && !self.comparison_saving()
            && !self.recording
            && !self.record_start_pending
            && !self.transcribing
            && !self.answer_capture_active()
            && self.delete_target.is_none()
            && self.forget_selection.is_none()
            && self.motion_scope().is_some()
    }
    fn dispatch_motion_cancel(&mut self, ctx: &Context<Self>, cancellation: MotionCancellation) {
        self.motion_timer = None;
        self.motion_revision
            .set(self.motion_revision.get().wrapping_add(1));
        ctx.link().send_future(async move {
            let mut confirmed = false;
            for request in cancellation.requests() {
                confirmed = api(request.path, "POST", Some(request.body))
                    .await
                    .is_ok_and(|reply| cancellation.confirmed(&reply));
            }
            Msg::MotionCancelled(cancellation, confirmed)
        });
    }
    fn stop_motion(&mut self, ctx: &Context<Self>, reason: MotionCancelReason) {
        self.motion_session.stop(reason, Self::motion_now());
        self.drive_motion_session(ctx);
        self.motion_timer = None;
        self.motion_revision
            .set(self.motion_revision.get().wrapping_add(1));
        if let Some(cancellation) = self.motion_intent.cancel(reason) {
            self.dispatch_motion_cancel(ctx, cancellation);
        }
    }
    fn rebind_motion(&mut self, ctx: &Context<Self>) {
        let scope = self.motion_scope();
        let world = &self.data["companion"]["world"];
        let predecessor = scope
            .as_ref()
            .filter(|scope| world["identity"] == scope.identity.value())
            .and_then(|_| world["virtual"]["renderer_binding"].as_object())
            .map(|object| Value::Object(object.clone()));
        self.motion_session
            .set_context(scope.clone(), predecessor.as_ref(), Self::motion_now());
        self.drive_motion_session(ctx);
        if let Some(cancellation) = self.motion_intent.rebind(scope.as_ref()) {
            self.dispatch_motion_cancel(ctx, cancellation);
        }
    }
    fn schedule_motion_deadline(&mut self, ctx: &Context<Self>) {
        self.motion_timer = None;
        if let (Some(deadline), Some(ticket)) = (
            self.motion_intent.deadline(),
            self.motion_intent.ticket().cloned(),
        ) {
            let wait = deadline
                .saturating_sub(Self::motion_now())
                .saturating_add(1)
                .min(u32::MAX as u64) as u32;
            let link = ctx.link().clone();
            self.motion_timer = Some(Timeout::new(wait, move || {
                link.send_message(Msg::MotionExpired(ticket))
            }));
        }
    }
    fn loop_owner(&self) -> LoopOwner {
        LoopOwner {
            session: self.session_id(),
            learner: text(&self.data["session"]["learner_id"]),
            language: text(&self.learner()["language"]),
        }
    }
    fn loop_device(&self) -> Option<LoopDevice> {
        let selected = self.loop_microphone.as_ref()?;
        if self.data["audio"]["input_topology_revision"].as_u64() != Some(selected.revision) {
            return None;
        }
        self.microphones
            .iter()
            .filter_map(LoopDevice::parse)
            .find(|device| device == selected)
    }
    pub fn voice_loop_available(&self) -> bool {
        self.data["voice_loop"]["available"] == true && self.segment_speech_enabled()
    }
    pub fn barge_in_available(&self) -> bool {
        self.data["voice_loop"]["barge_in_available"] == true && self.speech_speed == "normal"
    }
    pub fn can_begin_voice_loop(&self) -> bool {
        self.voice_loop_available()
            && (!self.barge_in_requested || self.barge_in_available())
            && !self.voice_loop.active()
            && self.loop_device().is_some()
            && self.online
            && self.has_session()
            && self.data["session"]["status"] != "finished"
            && self.auto_speak
            && self.busy.is_empty()
            && !self.activity_transition_pending()
            && !self.comparison_saving()
            && !self.recording
            && !self.record_start_pending
            && !self.transcribing
            && !self.sending_request()
            && !self.recording_draft.blocks_navigation(&self.input)
            && self.loop_enable_pending.is_none()
            && self.loop_heartbeat_pending.is_none()
            && self.chat_viewport.stream_following()
            && !hidden()
    }

    fn observe_barge_in_adoption(
        &mut self,
        ctx: &Context<Self>,
        key: &LoopKey,
        value: &Value,
    ) -> bool {
        let mut next = self.voice_loop.clone();
        let binding = match next.adopt_barge_in(key, value) {
            Ok(Some(binding)) => binding,
            Ok(None) => return true,
            Err(()) => return false,
        };
        if hidden()
            || !self.auto_speak
            || !self.chat_viewport.stream_following()
            || self.recording
            || self.record_start_pending
            || self.transcribing
            || self.activity_transition_pending()
            || self.comparison_saving()
            || self.recording_draft.blocks_navigation(&self.input)
            || self.session_id() != binding.session_id
        {
            return false;
        }
        self.recording_draft.observe(
            &binding.session_id,
            &self.gallery_owner(),
            binding.session_generation,
            &binding.language,
        );
        self.guard.borrow_mut().invalidate();
        let ticket = self.guard.borrow().capture();
        if !self.recording_draft.begin(ticket.clone(), &self.input) {
            return false;
        }
        if !self.recording_draft.bind(&ticket, binding.clone()) {
            self.recording_draft.cancel_recording();
            return false;
        }
        self.stream_blocked_request = value["barge_in_adoption"]["from_request_id"]
            .as_str()
            .map(str::to_owned);
        self.voice_loop = next;
        self.record_ticket = Some(ticket.clone());
        self.recording = true;
        self.record_start_pending = false;
        self.release_pending = false;
        self.loop_start_ticket = None;
        let link = ctx.link().clone();
        self.record_timer = Some(Timeout::new(22_000, move || {
            link.send_message(Msg::RecordTimeout(ticket, binding))
        }));
        ctx.link().send_message(Msg::FetchState(true));
        true
    }
    fn stop_loop_key(key: LoopKey, reason: String) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = api(
                &key.path("stop"),
                "POST",
                Some(json!({"loop_epoch":key.epoch,"reason":reason})),
            )
            .await;
        });
    }
    fn pause_voice_loop(&mut self, ctx: &Context<Self>, reason: &str) {
        if !self.voice_loop.active() {
            return;
        }
        let key = self.voice_loop.pause(reason);
        self.loop_timer = None;
        self.close_segment_speech(
            ctx,
            match reason {
                "hidden" => "hidden",
                "history" => "history",
                _ => "user",
            },
        );
        if self.recording || self.record_start_pending {
            let binding = self.recording_draft.active_binding();
            self.guard.borrow_mut().invalidate();
            self.clear_recording();
            if let Some(binding) = binding {
                Self::discard_bound_recording(binding);
            }
        }
        if let Some(key) = key {
            Self::stop_loop_key(key, reason.into());
        }
    }
    fn schedule_voice_heartbeat(&mut self, ctx: &Context<Self>) {
        if self.voice_loop.active() && self.voice_loop.key().is_some() {
            let link = ctx.link().clone();
            self.loop_timer = Some(Timeout::new(1000, move || {
                link.send_message(Msg::VoiceHeartbeat)
            }));
        }
    }
    pub fn session_id(&self) -> String {
        text(&self.data["session"]["session_id"])
    }
    pub fn learner(&self) -> Value {
        session_learner(&self.data)
    }
    pub fn simulator(&self) -> bool {
        self.data["session"]["namespace"] == "simulator"
            || (self.data["session"]["namespace"].is_null()
                && self.learner()["namespace"] == "simulator")
    }
    pub fn has_session(&self) -> bool {
        !self.session_id().is_empty()
    }
    pub fn gallery_owner(&self) -> String {
        local_activity_owner(&self.data)
    }
    pub fn display_owner(&self) -> String {
        json!([self.gallery_owner(), self.learner()["epoch"]]).to_string()
    }
    pub fn forget_owner(&self) -> ForgetOwner {
        let learner = self.learner();
        ForgetOwner {
            namespace: text(&learner["namespace"]),
            learner_id: text(&learner["learner_id"]),
            learner_epoch: learner["epoch"].as_i64().unwrap_or(-1),
            session_id: self.session_id(),
            activity_id: text(&self.data["session"]["activity_id"]),
            generation: self.data["session"]["generation"].as_i64().unwrap_or(-1),
        }
    }
    pub fn answer_owner(&self) -> Option<ForgetOwner> {
        let owner = self.forget_owner();
        let cap = &self.data["capabilities"]["learning_answers"];
        (owner.valid()
            && cap["available"] == true
            && cap["contract_version"] == "learning_answers_v1")
            .then_some(owner)
    }
    pub fn submission_unresolved(&self) -> bool {
        self.turn_recovery
            .status()
            .is_some_and(SubmissionStatus::unresolved)
    }
    pub fn answer_capture_active(&self) -> bool {
        matches!(
            self.answer_voice,
            AnswerVoice::Starting(_) | AnswerVoice::Recording(_) | AnswerVoice::Finalizing(_)
        )
    }
    pub fn confirmed_input_supported(&self) -> bool {
        let cap = &self.data["capabilities"]["confirmed_input"];
        cap["available"] == true && cap["contract_version"] == "confirmed_input_v1"
    }
    fn question_capture_current(&self, capture: &QuestionCapture) -> bool {
        let current = self.forget_owner();
        current.namespace == capture.owner.namespace
            && current.learner_id == capture.owner.learner_id
            && current.learner_epoch == capture.owner.learner_epoch
            && current.session_id == capture.owner.session_id
            && current.activity_id == capture.owner.activity_id
            && current.generation >= capture.owner.generation
            && self.data["session"]["status"] != "finished"
    }
    fn cancel_question_capture(&mut self) {
        let capture = self.answer_voice.capture().cloned();
        if self.answer_ticket.take().is_some() {
            self.guard.borrow_mut().invalidate();
        }
        self.answer_timer = None;
        self.answer_release_pending = false;
        if let Some(binding) = self.answer_binding.take() {
            if let Some(capture) = capture {
                Self::discard_question_recording(capture, binding);
            }
        }
        self.answer_voice = AnswerVoice::Idle;
    }
    fn check_submission(&mut self, ctx: &Context<Self>) {
        if !self.online || hidden() {
            return;
        }
        let owner = self.forget_owner();
        let cap = submission_recovery::available(&self.data["capabilities"]["submission_recovery"]);
        let Some(attempt) = self.turn_recovery.begin_read(&owner, cap) else {
            return;
        };
        self.recovery_checked_owner = Some(owner);
        ctx.link().send_future(async move {
            let result = if attempt.live() {
                crate::api::request(attempt.read_path(), "POST", Some(attempt.read_body())).await
            } else {
                Err(String::new())
            };
            Msg::SubmissionChecked(attempt, result)
        });
    }
    pub fn forget_supported(&self) -> bool {
        forget_preview_state::supported(&self.data["capabilities"]["selective_forget"])
    }
    pub fn forget_available(&self) -> bool {
        self.online && self.forget_supported()
    }
    fn open_forget(&mut self, ctx: &Context<Self>, selection: ForgetSelection) -> bool {
        if !self.forget_available()
            || selection.owner != self.forget_owner()
            || !self.busy.is_empty()
            || self.comparison_saving()
            || self.activity_transition_pending()
            || self.sending_request()
            || self.recording
            || self.record_start_pending
            || self.transcribing
            || self.forget_selection.is_some()
        {
            return false;
        }
        self.stop_browser_audio();
        self.pause_voice_loop(ctx, "user");
        self.close_segment_speech(ctx, "user");
        self.delete_target = None;
        self.delete_owner = None;
        self.forget_selection = Some(selection);
        true
    }
    pub fn comparison_owner(&self) -> ComparisonOwner {
        ComparisonOwner {
            learner: text(&self.data["session"]["learner_id"]),
            session: self.session_id(),
            simulated: self.simulator(),
        }
    }
    pub fn comparison_saving(&self) -> bool {
        self.comparison_refresh_after.is_some()
            || self
                .comparison_guard
                .as_ref()
                .is_some_and(|guard| guard.owner == self.comparison_owner() && guard.saving)
    }
    pub fn caption_ticket(&self) -> Option<RecordingTicket> {
        self.recording_draft
            .active_binding()
            .filter(|_| self.recording || self.transcribing)
    }
    pub fn sending_request(&self) -> bool {
        self.submission_pending.is_some()
    }
    pub fn stop_available(&self) -> bool {
        self.browser_audio.borrow().active()
            || self.answer_capture_active()
            || self.motion_pending()
            || self.recording
            || self.record_start_pending
            || self.transcribing
            || self.sending_request()
            || self.voice_loop.active()
            || self.pending_read.is_some()
            || matches!(
                self.data["session"]["status"].as_str(),
                Some("generating" | "running")
            )
            || matches!(
                self.data["audio"]["state"].as_str(),
                Some("synthesizing" | "preparing" | "speaking" | "playing")
            )
    }
    fn set_input(&mut self, value: String) {
        if value.is_empty() {
            self.recording_draft.reset_composer_origin();
        }
        self.recording_draft.edited();
        self.input = value;
    }
    fn expected_generation(&self) -> u64 {
        self.recording_draft.expected_generation(
            &self.session_id(),
            self.data["session"]["generation"].as_u64().unwrap_or(0),
        )
    }
    fn discard_bound_recording(binding: RecordingTicket) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = api("/api/audio/record/discard", "POST", Some(binding.payload())).await;
        });
    }
    fn discard_question_recording(capture: QuestionCapture, binding: RecordingTicket) {
        let Some(payload) = capture.bound_payload(&binding) else {
            return;
        };
        wasm_bindgen_futures::spawn_local(async move {
            let _ = api("/api/audio/record/discard", "POST", Some(payload)).await;
        });
    }
    pub fn segment_speech_enabled(&self) -> bool {
        self.data["tutor_delivery"]["mode"] == "segments"
            && self.data["tutor_delivery"]["segment_speech"] == "after_display"
    }
    fn navigate(&mut self, ctx: &Context<Self>, next: AppView, update_history: bool) -> bool {
        if next == self.view {
            return false;
        }
        if self.recording
            || self.record_start_pending
            || self.transcribing
            || self.answer_capture_active()
            || matches!(self.answer_voice, AnswerVoice::Review(_))
        {
            self.error = t(&self.ui_language, "请先结束录音并处理转写，再切换页面。").to_owned();
            if !update_history {
                self.view.write_history(true);
            }
            return true;
        }
        self.stop_motion(ctx, MotionCancelReason::Unmounted);
        self.cancel_question_capture();
        self.reset_browser_audio();
        self.pause_voice_loop(ctx, "navigation");
        self.close_segment_speech(ctx, "navigation");
        self.pending_read = None;
        self.perform(ctx, Action::SpeechStop);
        self.view = next;
        self.motion_mount = motion_adapter::new_request_id();
        self.rebind_motion(ctx);
        self.scroll_to_top = true;
        if next == AppView::Voice {
            // Voice always presents the current reply, independently of an
            // earlier conversation-history view.
            self.chat_viewport.set_history(false);
            self.chat_viewport.show_latest();
            self.history_before = None;
            self.history_scroll = None;
            self.historical_activity = None;
            self.focus_request = Some(FocusTarget::VoiceButton);
        }
        if update_history {
            next.write_history(false);
        }
        if next == AppView::Records && self.has_session() && self.busy.is_empty() {
            ctx.link().send_message(Msg::LoadMemories);
        }
        true
    }

    pub fn stream_ack_enabled(&self) -> bool {
        self.delete_target.is_none()
            && self.forget_selection.is_none()
            && self.teaching_surface()
            && SpeechKey::from_head(&self.session_id(), &self.data["session"]["tutor_stream"])
                .is_none_or(|key| self.speech_intent.allows_ack(&key))
    }
    pub fn stream_speech_status(&self) -> Option<String> {
        let key = SpeechKey::from_head(&self.session_id(), &self.data["session"]["tutor_stream"])?;
        self.speech_intent.status(&key, &self.ui_language)
    }
    pub fn stream_speech_close_available(&self) -> bool {
        SpeechKey::from_head(&self.session_id(), &self.data["session"]["tutor_stream"])
            .is_some_and(|key| self.speech_intent.can_close(&key))
    }
    fn drive_speech_close(&mut self, ctx: &Context<Self>) {
        if self.speech_close_pending.is_some() {
            return;
        }
        let Some(job) = self.speech_intent.close_job() else {
            return;
        };
        self.speech_close_seq = self.speech_close_seq.wrapping_add(1);
        let seq = self.speech_close_seq;
        self.speech_close_pending = Some((seq, job.key.clone()));
        ctx.link().send_future(async move {
            let result = api(
                &job.key.close_path(),
                "POST",
                Some(json!({"generation":job.key.generation,"reason":job.reason})),
            )
            .await;
            Msg::SpeechClosed(seq, job.key, result)
        });
    }
    fn close_segment_speech(&mut self, ctx: &Context<Self>, reason: &'static str) {
        self.speech_intent.close(reason);
        self.drive_speech_close(ctx);
    }
    fn sync_speech_intent(&mut self, ctx: &Context<Self>) {
        self.speech_intent
            .observe(&self.session_id(), &self.data["session"]["tutor_stream"]);
        if hidden() {
            self.speech_intent.close("hidden");
        } else if self.chat_viewport.history_open() {
            self.speech_intent.close("history");
        } else if !self.auto_speak {
            self.speech_intent.close("auto_speak_off");
        }
        self.drive_speech_close(ctx);
    }
    pub fn stream_display_enabled(&self) -> bool {
        let head = &self.data["session"]["tutor_stream"];
        self.teaching_surface()
            && (self.view != AppView::Voice || self.voice_captions_open)
            && self.delete_target.is_none()
            && self.forget_selection.is_none()
            && self.chat_viewport.stream_following()
            && !self.comparison_saving()
            && !self.activity_transition_pending()
            && head["generation"] == self.data["session"]["generation"]
            && head["request_id"]
                .as_str()
                .is_some_and(|request| self.stream_blocked_request.as_deref() != Some(request))
    }
    fn teaching_surface(&self) -> bool {
        matches!(self.view, AppView::Conversation | AppView::Voice) ||
            (self.view == AppView::Scene && self.scene_teaching_nonce.as_deref().is_some_and(|nonce|
                self.turn_recovery.nonce() == Some(nonce)
                && self.turn_recovery.teaching_scene_origin(&self.forget_owner()).is_some()))
    }
    fn automatic_speech_enabled(&self) -> bool {
        !hidden()
            && !self.activity_transition_pending()
            && !self.chat_viewport.history_open()
            && matches!(self.view, AppView::Conversation | AppView::Voice)
            && self.auto_speak
            && !self.comparison_saving()
            && self.data["tutor_delivery"]["automatic_speech"] != false
    }
    fn autoplay_completed_stream(&mut self, ctx: &Context<Self>, previous_sid: &str) {
        if self.view != AppView::Voice
            || self.segment_speech_enabled()
            || hidden()
            || !self.auto_speak
            || self.comparison_saving()
            || self.activity_transition_pending()
        {
            return;
        }
        let stream = &self.data["session"]["tutor_stream"];
        let sid = self.session_id();
        let tid = text(&stream["turn_id"]);
        if sid.is_empty()
            || stream["session_id"] != sid
            || stream["phase"] != "completed"
            || stream["final_validated"] != true
            || tid.is_empty()
        {
            return;
        }
        if self.state_seq == 1 || sid != previous_sid {
            self.voice_auto_read = Some((sid, tid));
            return;
        }
        if self
            .voice_auto_read
            .as_ref()
            .is_some_and(|(session, turn)| session == &sid && turn == &tid)
            || !self.busy.is_empty()
        {
            return;
        }
        let generation = self.data["session"]["generation"].as_u64().unwrap_or(0);
        if !list(&self.data["session"]["turns"]).iter().any(|turn| {
            turn["turn_id"] == tid
                && turn["role"] == "assistant"
                && turn["status"] == "shown"
                && turn["generation"] == generation
        }) {
            return;
        }
        self.voice_auto_read = Some((sid, tid.clone()));
        if self.busy.is_empty() {
            self.perform(ctx, Action::Read(tid));
        }
    }

    fn retry_current_display(&mut self) {
        if !self.teaching_surface() {
            return;
        }
        retry_unshown_turns(
            &self.data["session"]["turns"],
            &self.shown,
            &self.delivery_pending,
            &mut self.delivery_attempts,
            &mut self.delivery_retry_blocked,
        );
    }
    pub fn whole_display_enabled(&self) -> bool {
        self.teaching_surface()
            && (self.view != AppView::Voice || self.voice_captions_open)
            && self.delete_target.is_none()
            && self.forget_selection.is_none()
            && !hidden()
            && !self.chat_viewport.history_open()
            && !self.comparison_saving()
            && !self.activity_transition_pending()
            && self.busy.is_empty()
            && !self.sending_request()
    }
    pub fn whole_delivery_requestable(&self, tid: &str) -> bool {
        !self.shown.iter().any(|shown| shown == tid)
            && !self.delivery_pending.contains(tid)
            && !self.delivery_retry_blocked.contains(tid)
            && self.delivery_attempts.get(tid).copied().unwrap_or(0) < 2
    }
    pub fn draft_edit_disabled(&self) -> bool {
        !self.has_session()
            || self.data["session"]["status"] == "finished"
            || self.activity_transition_pending()
            || self.comparison_saving()
    }
    pub fn input_disabled(&self) -> bool {
        self.draft_edit_disabled()
            || self.submission_unresolved()
            || self.answer_capture_active()
            || matches!(self.answer_voice, AnswerVoice::Review(_))
            || (!self.voice_loop.active()
                && (self.recording || self.record_start_pending || self.transcribing))
    }
    pub fn activity_transition_pending(&self) -> bool {
        self.activity_start.pending()
            || self.continuation.request.is_some()
            || matches!(
                self.busy.as_str(),
                "结束活动" | "新建活动" | "切换档案" | "创建档案" | "继续活动"
            )
    }
    fn launch_continuation(&mut self, ctx: &Context<Self>, request: ContinueRequest) {
        self.action_seq = self.action_seq.wrapping_add(1);
        let seq = self.action_seq;
        self.continuation_seq = Some(seq);
        self.refresh_after_action = None;
        self.busy = "继续活动".into();
        self.error.clear();
        ctx.link().send_future(async move {
            let result = continue_activity(&request.path(), request.payload()).await;
            Msg::ContinuationDone(seq, request, result)
        });
    }
    fn cancel_vision_request(request_id: String) {
        wasm_bindgen_futures::spawn_local(async move {
            let _ = api(
                "/api/omni/cancel",
                "POST",
                Some(json!({"request_id":request_id})),
            )
            .await;
        });
    }
    fn stop_browser_audio(&mut self) {
        // Revoke the shared request ticket before any async cancel is sent.
        if let Some(request_id) = self.browser_audio.borrow_mut().stop() {
            Self::cancel_vision_request(request_id);
        }
        if self.vision_action_seq.take() == Some(self.action_seq) {
            self.busy.clear();
        }
    }
    fn reset_browser_audio(&mut self) {
        self.stop_browser_audio();
        self.browser_audio.borrow_mut().reset();
    }
    /// Called by the DOM click callback, before Yew's scheduled update runs.
    pub fn vision_play_click(&self, ctx: &Context<Self>) -> Callback<MouseEvent> {
        let audio = self.browser_audio.clone();
        let guard = self.guard.clone();
        let owner = guard.borrow().capture();
        let link = ctx.link().clone();
        Callback::from(move |event: MouseEvent| {
            let connected = event
                .target()
                .and_then(|node| node.dyn_into::<web_sys::Element>().ok())
                .and_then(|node| node.closest("button.play-vision-button").ok().flatten())
                .is_some_and(|node| node.is_connected() && !node.has_attribute("disabled"));
            if !connected || hidden() || !guard.borrow().valid(&owner) {
                return;
            }
            if audio.borrow_mut().play(link.callback(Msg::VisionPlayback)) {
                link.send_message(Msg::VisionPlaybackRefresh);
            }
        })
    }
    fn invalidate_audio(&mut self) {
        self.stop_browser_audio();
        self.cancel_question_capture();
        let recording = self.recording_draft.active_binding();
        // The same actions also cancel/replace the current teaching request.
        // Revoke display receipts immediately, before the server call returns.
        self.stream_blocked_request = self.data["session"]["tutor_stream"]["request_id"]
            .as_str()
            .map(str::to_owned);
        self.guard.borrow_mut().invalidate();
        self.clear_recording();
        self.pending_read = None;
        if let Some(binding) = recording {
            Self::discard_bound_recording(binding);
        }
    }
    fn clear_recording(&mut self) {
        self.recording = false;
        self.transcribing = false;
        self.record_timer = None;
        self.record_ticket = None;
        self.recording_draft.cancel_recording();
    }
    fn launch(
        &mut self,
        ctx: &Context<Self>,
        label: &str,
        items: Vec<Call>,
        ticket: Option<AudioTicket>,
        restore: Option<SubmittedDraft>,
        refresh_memory: bool,
    ) {
        self.action_seq += 1;
        self.refresh_after_action = None;
        let seq = self.action_seq;
        self.busy = label.into();
        self.error.clear();
        let label = label.to_owned();
        ctx.link().send_future(async move {
            Msg::Done(
                seq,
                label,
                ticket,
                restore,
                refresh_memory,
                calls(items).await,
            )
        });
    }
    fn form_payload(&self) -> Option<Value> {
        self.inventory.payload(if self.simulator() {
            "simulated"
        } else {
            &self.module_source
        })
    }
    fn append_report_call(&self, items: &mut Vec<Call>, payload: &Option<Value>) {
        if let Some(payload) = payload {
            items.push(Call::post(
                format!(
                    "/api/activities/{}/events",
                    text(&self.data["session"]["activity_id"])
                ),
                payload.clone(),
            ));
        }
    }
    fn launch_form(
        &mut self,
        ctx: &Context<Self>,
        label: &str,
        items: Vec<Call>,
        payload: Option<Value>,
    ) {
        self.action_seq += 1;
        self.refresh_after_action = None;
        let seq = self.action_seq;
        let ticket = self.guard.borrow().capture();
        self.busy = label.into();
        self.error.clear();
        self.report_notice.clear();
        let label = label.to_owned();
        ctx.link().send_future(async move {
            Msg::FormDone(seq, ticket, label, payload, calls(items).await)
        });
    }
    fn perform(&mut self, ctx: &Context<Self>, action: Action) {
        // A later click must not replace the result owner of an in-flight save
        // or profile switch. Stop controls remain available at all times.
        if (!self.busy.is_empty() || self.comparison_saving()) && !action.permitted_while_busy() {
            return;
        }
        if self.continuation.request.is_some() && !action.permitted_while_busy() {
            return;
        }
        if self.activity_start.pending() && !action.permitted_while_busy() {
            return;
        }
        if matches!(
            &action,
            Action::Finish
                | Action::NewActivity
                | Action::Switch(_)
                | Action::Create
                | Action::ContinueActivity(_)
        ) && self.sending_request()
        {
            self.error = t(
                &self.ui_language,
                "请先等待本次发送结果，再切换档案或活动。",
            )
            .to_owned();
            return;
        }
        if matches!(
            &action,
            Action::Finish
                | Action::NewActivity
                | Action::Switch(_)
                | Action::Create
                | Action::ContinueActivity(_)
        ) && self.recording_draft.blocks_navigation(&self.input)
        {
            self.error = t(
                &self.ui_language,
                "请先处理输入草稿和未采用文字，再切换档案或活动。",
            )
            .to_owned();
            return;
        }
        if matches!(
            &action,
            Action::Finish
                | Action::NewActivity
                | Action::Switch(_)
                | Action::Create
                | Action::ContinueActivity(_)
        ) && self
            .comparison_guard
            .as_ref()
            .is_some_and(|guard| guard.blocks_navigation(&self.comparison_owner()))
        {
            self.comparison_focus = self.comparison_focus.wrapping_add(1);
            self.error = t(
                &self.ui_language,
                "请先保存或清空比较草稿，再切换档案或活动。",
            )
            .to_owned();
            return;
        }
        if matches!(&action, Action::SaveMemory | Action::ConfirmDelete) {
            self.chat_viewport.set_history(false);
            self.history_scroll = None;
            self.history_before = None;
        }
        if matches!(&action, Action::ContinueActivity(_)) {
            if self.recording || self.record_start_pending || self.transcribing {
                self.error = t(
                    &self.ui_language,
                    "请先结束录音并处理转写，再继续过去的活动。",
                )
                .to_owned();
                return;
            }
            if self.form_payload().is_some() {
                self.teacher = true;
                self.stop_motion(ctx, MotionCancelReason::Preempted);
                self.error = t(
                    &self.ui_language,
                    "请先保存当前模块或观察报告，再继续过去的活动。",
                )
                .to_owned();
                return;
            }
        }
        if matches!(action, Action::SpeechStop)
            && self.voice_loop.active()
            && (self.recording || self.record_start_pending || self.transcribing)
        {
            // The baseline playback/stop route also discards loop recording.
            // Keep the live capture and its heartbeat; make its result manual.
            self.stop_browser_audio();
            self.pending_read = None;
            self.recording_draft.edited();
            return;
        }
        if matches!(
            &action,
            Action::Send
                | Action::LookAtCamera
                | Action::RecoverInput
                | Action::Switch(_)
                | Action::Create
                | Action::Modules
                | Action::ConfirmInventory
                | Action::NewActivity
                | Action::ContinueActivity(_)
                | Action::Finish
                | Action::Settings(_)
                | Action::Read(_)
                | Action::SpeechStop
                | Action::Stop
                | Action::SaveMemory
                | Action::ConfirmDelete
        ) {
            self.pause_voice_loop(ctx, "user");
        }
        let sid = self.session_id();
        let learner = self.learner();
        let lid = text(&learner["learner_id"]);
        let cancel = || Call::post(format!("/api/sessions/{sid}/cancel"), json!({}));
        if matches!(
            &action,
            Action::Stop
                | Action::Switch(_)
                | Action::Create
                | Action::NewActivity
                | Action::ContinueActivity(_)
                | Action::Finish
                | Action::Send
                | Action::VoiceSend
                | Action::Modules
                | Action::Settings(_)
                | Action::ConfirmDelete
                | Action::SaveMemory
        ) {
            self.stop_motion(ctx, MotionCancelReason::Preempted);
        }
        match action {
            Action::ContinueActivity(source) => {
                if source.learner != lid || !source.finished || sid.is_empty() {
                    return;
                }
                let request = ContinueRequest {
                    source,
                    current_session: sid.clone(),
                    generation: self.expected_generation(),
                    nonce: format!(
                        "continue-{:x}-{:x}",
                        js_sys::Date::now() as u64,
                        (js_sys::Math::random() * u64::MAX as f64) as u64
                    ),
                };
                if !self.continuation.begin(request.clone()) {
                    return;
                }
                self.invalidate_audio();
                self.launch_continuation(ctx, request);
            }
            Action::PtzEnable(payload) => self.launch(
                ctx,
                "启用物理跟随",
                vec![Call::post("/api/ptz/enable", payload)],
                None,
                None,
                false,
            ),
            Action::PtzStop => self.launch(
                ctx,
                "云台停止",
                vec![Call::post("/api/ptz/stop", json!({}))],
                None,
                None,
                false,
            ),
            Action::Discover => ctx.link().send_message(Msg::Discover),
            Action::LookAtCamera => {
                if self.view != AppView::Voice
                    || hidden()
                    || lid.is_empty()
                    || self.input_disabled()
                    || self.data["teaching"]["provider"] != "qwen_omni"
                    || self.data["teaching"]["available"] != true
                    || self.data["camera"]["state"] != "running"
                {
                    return;
                }
                self.invalidate_audio();
                let owner = self.guard.borrow().capture();
                self.action_seq = self.action_seq.wrapping_add(1);
                let seq = self.action_seq;
                let request_id = format!(
                    "vision-{:x}-{:x}",
                    js_sys::Date::now() as u64,
                    (js_sys::Math::random() * u64::MAX as f64) as u64
                );
                let Some(ticket) = self.browser_audio.borrow_mut().begin(request_id, owner) else {
                    return;
                };
                self.vision_action_seq = Some(seq);
                self.refresh_after_action = None;
                self.busy = if self.ui_language == "en" {
                    "Xiao Yu is looking"
                } else {
                    "小宇正在看"
                }
                .into();
                self.error.clear();
                let language = self.ui_language.clone();
                ctx.link().send_future(async move {
                    let result = async {
                        if !ticket.pending() { return Err(String::new()); }
                        api("/api/audio/playback/stop", "POST", Some(json!({}))).await?;
                        if !ticket.pending() { return Err(String::new()); }
                        let frame = api("/api/camera/frame-meta", "GET", None).await?;
                        if !ticket.pending() { return Err(String::new()); }
                        let camera_session_id = text(&frame["camera_session_id"]);
                        let frame_id = frame["frame_id"].as_u64()
                            .ok_or_else(|| if language == "en" { "No fresh camera frame" } else { "当前没有新鲜画面" }.to_owned())?;
                        if frame["preview_available"] != true || camera_session_id.is_empty() {
                            return Err(if language == "en" { "The camera frame is no longer available" } else { "当前画面已不可用，请再试一次" }.to_owned());
                        }
                        let (system, question) = if language == "en" {
                            ("You are Xiao Yu, a warm companion for a child. Describe only what is directly visible in this one explicitly submitted image in simple spoken English. Do not identify anyone, infer emotions, give a score, or control devices. Keep the answer under 70 words.",
                             "What can you see here? Tell me one interesting detail.")
                        } else {
                            ("你是小宇，一位温暖的儿童伙伴。只用简单、适合朗读的中文描述这张由孩子明确提交的单张图片里直接可见的内容。不要识别身份、推断情绪、评分或控制设备。回答不超过70字。",
                             "你看到了什么？告诉我一个有趣的细节。")
                        };
                        api("/api/omni/infer", "POST", Some(json!({
                            "request_id":ticket.request_id(),"learner_id":lid,
                            "messages":[{"role":"system","content":system},{"role":"user","content":question}],
                            "modalities":["text","audio"],"audio":{"voice":"Chelsie","format":"wav"},"max_tokens":160,
                            "include_current_frame":true,"camera_session_id":camera_session_id,"frame_id":frame_id
                        }))).await
                    }.await;
                    Msg::VisionDone(seq, ticket, result)
                });
            }
            Action::Camera(open) => {
                self.launch(
                    ctx,
                    if open { "关闭相机" } else { "连接相机" },
                    vec![Call::post(
                        if open {
                            "/api/camera/close"
                        } else {
                            "/api/camera/open"
                        },
                        if self.camera_id.is_empty() {
                            json!({})
                        } else {
                            json!({"device_id":self.camera_id})
                        },
                    )],
                    None,
                    None,
                    false,
                );
            }
            Action::Track(key) => self.launch(
                ctx,
                "选择视觉目标",
                vec![Call::post("/api/tracking/select", json!({"track_key":key}))],
                None,
                None,
                false,
            ),
            Action::ClearTrack => self.launch(
                ctx,
                "清除目标",
                vec![Call::post("/api/tracking/clear", json!({}))],
                None,
                None,
                false,
            ),
            Action::RecoverInput => {
                if self.input.trim().is_empty() && !self.input_disabled() {
                    if let Some(input) = recoverable_input(&self.data["session"]) {
                        self.recording_draft.mark_reviewed_text();
                        self.set_input(input);
                    }
                }
            }
            action @ (Action::Send | Action::VoiceSend) => {
                let automatic = matches!(action, Action::VoiceSend);
                if automatic
                    && (hidden()
                        || !self.auto_speak
                        || !self.online
                        || !self.chat_viewport.stream_following()
                        || !self.segment_speech_enabled())
                {
                    self.pause_voice_loop(ctx, "submission_blocked");
                    return;
                }
                if self.input_disabled()
                    || self.sending_request()
                    || self.input.trim().is_empty()
                    || self.recording_draft.has_reviews()
                {
                    return;
                }
                let expected_generation = self.expected_generation();
                self.invalidate_audio();
                let ticket = self.guard.borrow().capture();
                // Empty checking is separate: preserve exactly what was confirmed.
                let input = self.input.clone();
                let Some(nonce) = submission_recovery::new_nonce(Operation::Turn) else {
                    self.error = if self.ui_language == "en" {
                        "Your browser could not prepare a unique submission. Your draft is kept."
                    } else {
                        "浏览器未能建立唯一提交编号，草稿仍保留。"
                    }
                    .into();
                    return;
                };
                let mut payload = json!({"text":input,"auto_speak":self.auto_speak,
                    "client_submission_id":nonce,"expected_generation":expected_generation});
                let capability = &self.data["capabilities"]["confirmed_input"];
                if !automatic
                    && capability["available"] == true
                    && capability["contract_version"] == "confirmed_input_v1"
                {
                    payload["input_origin"] = self.recording_draft.input_origin(
                        &sid,
                        expected_generation,
                        self.learner()["epoch"].as_i64().unwrap_or(-1),
                    );
                }
                if automatic {
                    let Some(extra) = self.voice_loop.submission_payload(&nonce) else {
                        return;
                    };
                    for (key, value) in extra.as_object().expect("voice submission object") {
                        payload[key] = value.clone();
                    }
                    payload["auto_speak"] = json!(true);
                }
                let mut owner = self.forget_owner();
                owner.generation = i64::try_from(expected_generation).unwrap_or(-1);
                let advertised = submission_recovery::available(
                    &self.data["capabilities"]["submission_recovery"],
                );
                let attempt = match self
                    .turn_recovery
                    .begin(&owner, &nonce, &payload, advertised)
                {
                    Ok(attempt) => attempt,
                    Err(error) => {
                        self.error = error.message(self.ui_language == "en").into();
                        if automatic {
                            self.pause_voice_loop(ctx, "submission_blocked");
                        }
                        return;
                    }
                };
                let Some(payload) = attempt.write_body(&payload) else {
                    self.turn_recovery.finish_write(&attempt, false, None);
                    return;
                };
                if self.data["tutor_delivery"]["mode"] == "segments" {
                    self.speech_intent.begin(&sid, nonce.clone());
                    if hidden() {
                        self.speech_intent.close("hidden");
                    } else if self.chat_viewport.history_open() {
                        self.speech_intent.close("history");
                    }
                }
                self.set_input(String::new());
                let submitted = self.recording_draft.submitted(input.clone());
                self.action_seq = self.action_seq.wrapping_add(1);
                let seq = self.action_seq;
                self.refresh_after_action = None;
                self.busy = "发送中".into();
                self.error.clear();
                self.submission_attempts.insert(
                    seq,
                    (attempt.clone(), sid.clone(), nonce, expected_generation),
                );
                let guard = self.guard.clone();
                ctx.link().send_future(async move {
                    let result = if attempt.live() && guard.borrow().valid(&ticket) {
                        crate::api::submit_turn(&format!("/api/sessions/{sid}/turns"), payload)
                            .await
                    } else {
                        crate::api::TurnWriteResult::NeverDispatched
                    };
                    Msg::TurnWritten(seq, ticket, submitted, result)
                });
                self.submission_pending = Some(seq);
                if automatic {
                    self.loop_submit_seq = Some(seq);
                }
            }
            Action::Switch(id) => {
                if id.is_empty() {
                    return;
                }
                self.invalidate_audio();
                self.launch(
                    ctx,
                    "切换档案",
                    vec![
                        Call::post("/api/audio/playback/stop", json!({})),
                        Call::post("/api/sessions", json!({"learner_id":id,"resume":true})),
                    ],
                    None,
                    None,
                    true,
                );
            }
            Action::Create => {
                if self.name.trim().is_empty() {
                    return;
                }
                self.invalidate_audio();
                self.action_seq += 1;
                self.refresh_after_action = None;
                let seq = self.action_seq;
                self.busy = "创建档案".into();
                self.error.clear();
                let payload = json!({"name":self.name.trim(),"language":"zh","help_style":"one_step","namespace":self.namespace});
                ctx.link().send_future(async move {
                    let result = async {
                        let learner = api("/api/learners", "POST", Some(payload)).await?;
                        let id = text(&learner["learner_id"]);
                        if id.is_empty() {
                            return Err("服务未返回有效的档案编号".into());
                        }
                        api(
                            "/api/sessions",
                            "POST",
                            Some(json!({"learner_id":id,"resume":true})),
                        )
                        .await
                    }
                    .await;
                    Msg::Done(seq, "创建档案".into(), None, None, true, result)
                });
            }
            Action::ConfirmInventory => {
                self.inventory.modules_dirty = true;
                self.perform(ctx, Action::Modules);
            }
            Action::Modules => {
                if sid.is_empty() || self.data["session"]["status"] == "finished" {
                    return;
                }
                let payload = self.form_payload();
                if payload.is_none() {
                    return;
                }
                self.invalidate_audio();
                let mut items = vec![cancel()];
                self.append_report_call(&mut items, &payload);
                self.launch_form(ctx, "保存活动报告", items, payload);
            }
            Action::NewActivity => {
                if sid.is_empty() {
                    return;
                }
                self.invalidate_audio();
                let finished = self.data["session"]["status"] == "finished";
                let payload = if finished { None } else { self.form_payload() };
                let items = activity_transition_calls(
                    &sid,
                    &text(&self.data["session"]["activity_id"]),
                    &lid,
                    finished,
                    payload.clone(),
                    ActivityTransition::NewActivity,
                );
                self.launch_form(ctx, "新建活动", items, payload);
            }
            Action::Finish => {
                if sid.is_empty() || self.data["session"]["status"] == "finished" {
                    return;
                }
                self.invalidate_audio();
                let payload = self.form_payload();
                let items = activity_transition_calls(
                    &sid,
                    &text(&self.data["session"]["activity_id"]),
                    &lid,
                    false,
                    payload.clone(),
                    ActivityTransition::Finish,
                );
                self.launch_form(ctx, "结束活动", items, payload);
            }
            Action::Settings(payload) => {
                if sid.is_empty() {
                    return;
                }
                if payload.get("speech_speed").is_none() {
                    self.invalidate_audio();
                }
                self.launch(
                    ctx,
                    "更新教学设置",
                    vec![Call::post(format!("/api/sessions/{sid}/settings"), payload)],
                    None,
                    None,
                    false,
                );
            }
            Action::UiSettings => {
                self.launch(
                    ctx,
                    "更新界面语言",
                    vec![Call::post(
                        "/api/ui/preferences",
                        json!({"ui_language":self.ui_language}),
                    )],
                    None,
                    None,
                    false,
                );
            }
            Action::Read(tid) => {
                self.stop_browser_audio();
                if sid.is_empty() {
                    return;
                }
                if list(&self.data["session"]["turns"]).iter().any(|turn| {
                    turn["turn_id"] == tid
                        && crate::tutor_stream_state::is_stream_turn(turn)
                        && turn["stream_phase"] != "completed"
                }) {
                    return;
                }
                let ticket = self.guard.borrow().capture();
                self.launch(
                    ctx,
                    "本地播报",
                    vec![Call::post(
                        "/api/audio/playback",
                        json!({"session_id":sid,"turn_id":tid}),
                    )],
                    Some(ticket),
                    None,
                    false,
                );
            }
            Action::SpeechStop => {
                self.stop_browser_audio();
                self.close_segment_speech(ctx, "user");
                // A speech-only stop must not orphan a live microphone/ASR ticket.
                if !self.recording
                    && !self.record_start_pending
                    && !self.transcribing
                    && !self.answer_capture_active()
                {
                    self.guard.borrow_mut().invalidate();
                }
                self.launch(
                    ctx,
                    "停止播报",
                    vec![Call::post("/api/audio/playback/stop", json!({}))],
                    None,
                    None,
                    false,
                );
            }
            Action::Stop => {
                self.close_segment_speech(ctx, "user");
                self.recording_draft.revoke_receipts();
                self.invalidate_audio();
                let mut items = vec![Call::post("/api/audio/playback/stop", json!({}))];
                if !sid.is_empty() {
                    items.push(cancel());
                }
                self.launch(ctx, "停止中", items, None, None, false);
            }
            Action::SaveMemory => {
                if let Some(mid) = self.edit_memory.clone() {
                    if self.edit_text.trim().is_empty() {
                        return;
                    }
                    self.invalidate_audio();
                    self.launch(
                        ctx,
                        "更正记忆",
                        vec![Call::patch(
                            format!("/api/learners/{lid}/memories/{mid}"),
                            json!({"content":self.edit_text.trim()}),
                        )],
                        None,
                        None,
                        true,
                    );
                }
            }
            Action::ConfirmDelete => {
                if self.delete_owner.as_ref() != Some(&self.forget_owner()) {
                    self.delete_target = None;
                    self.delete_owner = None;
                    return;
                }
                if let Some(target) = self.delete_target.clone() {
                    // A capability transition cannot reinterpret an open legacy dialog.
                    if target["all"] != true && self.forget_supported() {
                        self.delete_target = None;
                        self.delete_owner = None;
                        return;
                    }
                    self.invalidate_audio();
                    let path = if target["all"] == true {
                        format!("/api/learners/{lid}/data")
                    } else {
                        format!(
                            "/api/learners/{lid}/memories/{}",
                            text(&target["memory_id"])
                        )
                    };
                    self.launch(ctx, "清理记录", vec![Call::delete(path)], None, None, true);
                }
            }
        }
    }
}

impl Component for App {
    type Message = Msg;
    type Properties = ();
    fn create(ctx: &Context<Self>) -> Self {
        ctx.link().send_message(Msg::FetchState(true));
        ctx.link().send_message(Msg::Discover);
        let route_listener = RouteListener::new(ctx.link().callback(Msg::RouteChanged));
        Self {
            view: AppView::current(),
            data: json!({"learners":[],"session":null,"camera":{},"kimi":{},"audio":{},"metrics":{}}),
            cameras: vec![],
            microphones: vec![],
            memories: vec![],
            online: false,
            error: String::new(),
            busy: String::new(),
            input: String::new(),
            selected_activity: None,
            activity_start: ActivityStart::default(),
            motion_intent: MotionIntent::default(),
            motion_session: MotionSession::default(),
            motion_readiness: product_workflow::MotionReadiness::default(),
            motion_node: NodeRef::default(),
            motion_session_timer: None,
            motion_mount: motion_adapter::new_request_id(),
            motion_revision: Rc::new(Cell::new(0)),
            motion_timer: None,
            voice_captions_open: true,
            camera_id: String::new(),
            browser_audio: Rc::new(RefCell::new(BrowserAudio::default())),
            vision_action_seq: None,
            microphone_id: String::new(),
            auto_speak: true,
            teacher: false,
            name: String::new(),
            namespace: "real".into(),
            inventory: ModuleDraft::default(),
            module_source: "operator_confirmed".into(),
            report_notice: String::new(),
            language: "zh".into(),
            ui_language: "zh".into(),
            reading_level: "standard".into(),
            speech_speed: "normal".into(),
            help_style: "one_step".into(),
            edit_memory: None,
            edit_text: String::new(),
            memory_edit_return: None,
            delete_target: None,
            delete_owner: None,
            forget_selection: None,
            recording: false,
            record_start_pending: false,
            transcribing: false,
            conversation: NodeRef::default(),
            composer_input: NodeRef::default(),
            memory_edit_input: NodeRef::default(),
            voice_button: NodeRef::default(),
            teacher_toggle: NodeRef::default(),
            module_confirmation: NodeRef::default(),
            historical_records: NodeRef::default(),
            focus_request: None,
            scroll_to_top: false,
            chat_viewport: ChatViewport::default(),
            history_before: None,
            historical_activity: None,
            continuation: ContinuationIntent::default(),
            continuation_seq: None,
            comparison_focus: 0,
            recording_draft: RecordingDraft::default(),
            learning_refresh: 0,
            evidence_invalidation: 0,
            learning_polled_at_ms: 0,
            turn_recovery: Recovery::new(Operation::Turn),
            scene_teaching_nonce: None,
            saved_submissions: Vec::new(),
            submission_attempts: HashMap::new(),
            recovery_checked_owner: None,
            answer_voice: AnswerVoice::Idle,
            answer_binding: None,
            answer_ticket: None,
            answer_timer: None,
            answer_release_pending: false,
            voice_loop: VoiceLoop::default(),
            loop_microphone: None,
            barge_in_requested: false,
            loop_timer: None,
            loop_enable_pending: None,
            loop_heartbeat_pending: None,
            loop_start_ticket: None,
            loop_submit_seq: None,
            comparison_guard: None,
            comparison_refresh_after: None,
            history_scroll: None,
            guard: Rc::new(RefCell::new(IntentGuard::default())),
            record_ticket: None,
            release_pending: false,
            state_seq: 0,
            state_started_at_ms: 0,
            state_loading: false,
            state_checked: false,
            action_seq: 0,
            submission_pending: None,
            refresh_after_action: None,
            memory_requests: RequestVersion::default(),
            state_timer: None,
            record_timer: None,
            shown: VecDeque::new(),
            delivery_pending: DeliveryRequests::default(),
            delivery_attempts: HashMap::new(),
            delivery_retry_blocked: HashSet::new(),
            pending_read: None,
            voice_auto_read: None,
            stream_blocked_request: None,
            speech_intent: SpeechIntent::default(),
            speech_close_pending: None,
            speech_close_seq: 0,
            _visibility: VisibilityListener::new(ctx.link().callback(Msg::PageVisibility)),
            _route_listener: route_listener,
            _escape_fallback: EscapeFallback::new(ctx.link().callback(|_| Msg::EscapeFallback)),
        }
    }
    fn update(&mut self, ctx: &Context<Self>, msg: Msg) -> bool {
        match msg {
            Msg::VoiceBegin => {
                if !self.can_begin_voice_loop() {
                    return false;
                }
                let Some(device) = self.loop_device() else {
                    return false;
                };
                let client_id = format!(
                    "loop-{}-{:016x}",
                    js_sys::Date::now() as u64,
                    (js_sys::Math::random() * u64::MAX as f64) as u64
                );
                let sid = self.session_id();
                let payload = self.voice_loop.begin(
                    self.loop_owner(),
                    device,
                    self.expected_generation(),
                    client_id.clone(),
                    self.barge_in_requested,
                );
                self.loop_enable_pending = Some(client_id.clone());
                ctx.link().send_future(async move {
                    Msg::VoiceEnabled(
                        client_id,
                        api(
                            &format!("/api/sessions/{sid}/voice-loop/enable"),
                            "POST",
                            Some(payload),
                        )
                        .await,
                    )
                });
            }
            Msg::VoiceEnabled(client_id, result) => {
                if self.loop_enable_pending.as_ref() != Some(&client_id) {
                    return false;
                }
                self.loop_enable_pending = None;
                match result {
                    Ok(value) if self.voice_loop.enabled(&client_id, &value) => {
                        if !self.voice_loop.active() {
                            if let Some(key) = self.voice_loop.key() {
                                Self::stop_loop_key(key, "cancelled".into());
                            }
                        } else {
                            self.schedule_voice_heartbeat(ctx);
                            ctx.link().send_message(Msg::VoiceDrive);
                        }
                    }
                    Err(error) => {
                        self.pause_voice_loop(ctx, "enable_failed");
                        self.error = error;
                    }
                    Ok(_) => self.pause_voice_loop(ctx, "enable_failed"),
                }
            }
            Msg::VoicePause => self.pause_voice_loop(ctx, "user"),
            Msg::ToggleBargeIn => {
                if self.voice_loop.active() {
                    return false;
                }
                if self.barge_in_requested {
                    self.barge_in_requested = false;
                } else if self.barge_in_available() {
                    self.barge_in_requested = true;
                }
            }
            Msg::VoiceHeartbeat => {
                self.loop_timer = None;
                if !self.voice_loop.active() || self.loop_heartbeat_pending.is_some() {
                    return false;
                }
                let Some(key) = self.voice_loop.key() else {
                    return false;
                };
                let Some(payload) = self.voice_loop.heartbeat_payload() else {
                    return false;
                };
                self.loop_heartbeat_pending = Some(key.clone());
                ctx.link().send_future(async move {
                    let result = api(&key.path("heartbeat"), "POST", Some(payload)).await;
                    Msg::VoiceHeartbeatResult(key, result)
                });
                return false;
            }
            Msg::VoiceHeartbeatResult(key, result) => {
                if self.loop_heartbeat_pending.as_ref() != Some(&key) {
                    return false;
                }
                self.loop_heartbeat_pending = None;
                if !self.voice_loop.active() || self.voice_loop.key().as_ref() != Some(&key) {
                    return true;
                }
                let previous = self.voice_loop.phase;
                let was_monitoring = self.voice_loop.monitoring;
                match result {
                    Ok(value) => {
                        if !self.observe_barge_in_adoption(ctx, &key, &value)
                            || !self.voice_loop.heartbeat(&key, &value)
                            || value["phase"] == "paused"
                        {
                            self.pause_voice_loop(ctx, "permission_lost");
                        } else {
                            if self.voice_loop.needs_reply_ack() {
                                ctx.link().send_message(Msg::VoiceHeartbeat);
                            } else {
                                self.schedule_voice_heartbeat(ctx);
                            }
                            if self.voice_loop.phase == LoopPhase::Armed {
                                ctx.link().send_message(Msg::VoiceDrive);
                            }
                        }
                    }
                    _ => self.pause_voice_loop(ctx, "permission_lost"),
                }
                return previous != self.voice_loop.phase
                    || was_monitoring != self.voice_loop.monitoring;
            }
            Msg::VoiceDrive => {
                if self.voice_loop.phase != LoopPhase::Armed {
                    return false;
                }
                if hidden()
                    || !self.auto_speak
                    || !self.chat_viewport.stream_following()
                    || self.recording_draft.blocks_navigation(&self.input)
                    || self.comparison_saving()
                {
                    self.pause_voice_loop(ctx, "user");
                } else if self.busy.is_empty()
                    && !self.sending_request()
                    && !self.record_start_pending
                    && !self.recording
                    && !self.transcribing
                {
                    ctx.link().send_message(Msg::VoiceRecordStart);
                }
            }
            Msg::VoiceAudioStatus(binding, result) => {
                if !self.voice_loop.active()
                    || self.recording_draft.active_binding().as_ref() != Some(&binding)
                {
                    return false;
                }
                match result {
                    Ok(value) => {
                        if let Some(reason) = self
                            .voice_loop
                            .endpoint(&binding, &value["recording_endpoint"])
                        {
                            if reason == "speech_end" {
                                // Finish under this already checked ticket, before
                                // another UI event can replace the recording.
                                <Self as Component>::update(self, ctx, Msg::RecordEnd);
                            } else if reason == "duration_limit" {
                                // Preserve the full captured result for explicit review;
                                // a time limit is never a speech-end send permission.
                                <Self as Component>::update(self, ctx, Msg::RecordEnd);
                                self.recording_draft.edited();
                                // Keep the lease only while finishing the captured
                                // result. Pausing the server now would discard ASR.
                                // The unchanged-text gate is already revoked above.
                            } else {
                                self.pause_voice_loop(ctx, &reason);
                            }
                            return true;
                        }
                        if value["recording_generation"].as_u64()
                            != Some(binding.recording_generation)
                        {
                            self.pause_voice_loop(ctx, "recording_changed");
                            return true;
                        }
                    }
                    Err(_) => {
                        self.pause_voice_loop(ctx, "network");
                        return true;
                    }
                }
                return false;
            }
            Msg::FetchState(force) => {
                if self.state_loading && !force {
                    return false;
                }
                self.state_timer = None;
                self.state_loading = true;
                self.state_seq += 1;
                self.state_started_at_ms = Self::motion_now();
                let seq = self.state_seq;
                ctx.link().send_future(async move {
                    Msg::StateResult(seq, api("/api/state", "GET", None).await)
                });
                return false;
            }
            Msg::StateResult(seq, result) => {
                if seq != self.state_seq {
                    return false;
                }
                self.state_loading = false;
                self.state_checked = true;
                match result {
                    Ok(data) => {
                        if self
                            .comparison_refresh_after
                            .is_some_and(|required| seq >= required)
                        {
                            self.comparison_refresh_after = None;
                        }
                        let old_sid = self.session_id();
                        let old_input_owner = self.forget_owner();
                        let old_pending_nonce = self.turn_recovery.nonce().map(str::to_owned);
                        let old_learner = self.learner();
                        let reconnected = !self.online;
                        let old_generation = self.data["session"]["generation"].clone();
                        let old_stream = self.data["session"]["tutor_stream"].clone();
                        let had_continuation = self.continuation.request.is_some();
                        self.continuation.observe(&data["session"]);
                        if had_continuation && self.continuation.request.is_none() {
                            self.continuation_seq = None;
                            if self.busy == "继续活动" {
                                self.busy.clear();
                                self.refresh_after_action = None;
                            }
                        }
                        let old_owner = self.gallery_owner();
                        let old_motion_scope = self.motion_scope();
                        self.data = data;
                        self.refresh_motion_contract(ctx);
                        let started_activity = self.activity_start.observe(&self.data);
                        let refreshed_learner = self.learner();
                        if old_learner["learner_id"] == refreshed_learner["learner_id"]
                            && old_learner["epoch"] != refreshed_learner["epoch"]
                        {
                            if let Some(activity) = &mut self.historical_activity {
                                activity.invalidate_cached_title();
                            }
                        }
                        if let Some(key) = self.voice_loop.key() {
                            let echo = self.data["voice_loop"].clone();
                            if !self.observe_barge_in_adoption(ctx, &key, &echo) {
                                self.pause_voice_loop(ctx, "permission_lost");
                            }
                        }
                        self.chat_viewport
                            .observe(&self.session_id(), &self.data["session"]["turns"]);
                        self.sync_speech_intent(ctx);
                        let stream = &self.data["session"]["tutor_stream"];
                        if old_sid == self.session_id()
                            && !self.chat_viewport.stream_following()
                            && stream["request_id"].is_string()
                            && stream["request_id"] == old_stream["request_id"]
                            && stream["revision"].as_u64() > old_stream["revision"].as_u64()
                        {
                            // Hidden/offscreen streaming does not poll locally.
                            // A changed head offers a return entry without scroll.
                            self.chat_viewport.content_changed();
                        }
                        self.delivery_retry_blocked.clear();
                        let current_turns: HashSet<String> = list(&self.data["session"]["turns"])
                            .iter()
                            .filter(|turn| turn["generation"] == self.data["session"]["generation"])
                            .map(|turn| text(&turn["turn_id"]))
                            .collect();
                        self.delivery_attempts
                            .retain(|id, _| current_turns.contains(id));
                        self.delivery_pending.retain(&current_turns);
                        self.online = true;
                        let sid = self.session_id();
                        self.guard.borrow_mut().set_session(&sid);
                        let generation = self.data["session"]["generation"].as_u64().unwrap_or(0);
                        let language = text(&self.learner()["language"]);
                        if self
                            .voice_loop
                            .owner_changed(&self.loop_owner(), generation)
                            || (self.voice_loop.active()
                                && (!self.segment_speech_enabled()
                                    || self.data["voice_loop"]["available"] != true))
                        {
                            self.pause_voice_loop(ctx, "owner_changed");
                        }
                        let previous_recording = self.recording_draft.active_binding();
                        let owner_changed = old_owner != self.gallery_owner();
                        let sources_changed = old_learner["epoch"] != refreshed_learner["epoch"];
                        let owner = self.forget_owner();
                        if !old_input_owner.same_scope(&owner) {
                            if let Some(nonce) = old_pending_nonce {
                                self.recording_draft
                                    .retire_submission(&nonce, &mut self.input);
                            }
                            self.saved_submissions.clear();
                        }
                        if let Err(error) = self.turn_recovery.restore(&owner) {
                            if owner.valid() {
                                self.error = error.message(self.ui_language == "en").into();
                            }
                        }
                        if owner_changed {
                            self.saved_submissions.clear();
                        }
                        if reconnected {
                            self.recovery_checked_owner = None;
                        }
                        if self.submission_unresolved()
                            && self.recovery_checked_owner.as_ref() != Some(&owner)
                        {
                            ctx.link().send_message(Msg::CheckSubmission);
                        }
                        let now = Self::motion_now();
                        if owner.valid()
                            && product_workflow::learning_refresh_due(
                                self.learning_polled_at_ms,
                                now,
                                owner_changed || sources_changed,
                            )
                        {
                            self.learning_polled_at_ms = now;
                            self.learning_refresh = self.learning_refresh.wrapping_add(1);
                            if !hidden() {
                                let supported = submission_recovery::available(
                                    &self.data["capabilities"]["submission_recovery"],
                                );
                                if let Some(attempt) =
                                    self.turn_recovery.begin_accepted_read(&owner, supported)
                                {
                                    ctx.link().send_future(async move {
                                        let result = if attempt.live() {
                                            crate::api::request(
                                                attempt.read_path(),
                                                "POST",
                                                Some(attempt.read_body()),
                                            )
                                            .await
                                        } else {
                                            Err(String::new())
                                        };
                                        Msg::SubmissionChecked(attempt, result)
                                    });
                                }
                            }
                        }
                        if let Some(capture) = self.answer_voice.capture() {
                            let media_retired =
                                self.answer_binding.as_ref().is_some_and(|binding| {
                                    self.data["audio"]["recording_generation"]
                                        .as_u64()
                                        .is_some_and(|generation| {
                                            generation > binding.recording_generation
                                                || (generation == binding.recording_generation
                                                    && language != binding.language)
                                        })
                                });
                            let expected_max = self
                                .answer_binding
                                .as_ref()
                                .and_then(|binding| i64::try_from(binding.session_generation).ok())
                                .unwrap_or_else(|| capture.owner.generation.saturating_add(1));
                            if !self.question_capture_current(capture)
                                || owner.generation > expected_max
                                || media_retired
                            {
                                self.cancel_question_capture();
                            }
                        }
                        if owner_changed
                            || sources_changed
                            || old_generation != self.data["session"]["generation"]
                            || self.data["session"]["status"] == "finished"
                        {
                            self.stop_motion(ctx, MotionCancelReason::Preempted);
                            self.motion_mount = motion_adapter::new_request_id();
                            self.reset_browser_audio();
                        }
                        let stale_capture = self.recording_draft.observe(
                            &sid,
                            &self.gallery_owner(),
                            generation,
                            &language,
                        );
                        self.recording_draft.observe_receipts(
                            refreshed_learner["epoch"].as_i64().unwrap_or(-1),
                            self.data["audio"]["recording_generation"].as_u64(),
                        );
                        if sources_changed {
                            // Source revisions revoke active work, while accepted
                            // child-owned text survives normal preference updates.
                            self.guard.borrow_mut().invalidate();
                            self.pending_read = None;
                            self.delivery_pending.clear();
                            self.delivery_attempts.clear();
                            self.delivery_retry_blocked.clear();
                        }
                        if stale_capture || sources_changed {
                            self.guard.borrow_mut().invalidate();
                            self.clear_recording();
                            if let Some(binding) = previous_recording {
                                Self::discard_bound_recording(binding);
                            }
                        }
                        self.inventory
                            .sync(&sid, &self.data["session"]["state"]["modules"]);
                        if sid != old_sid || owner_changed {
                            self.selected_activity = None;
                            self.shown.clear();
                            self.delivery_pending.clear();
                            self.delivery_attempts.clear();
                            self.delivery_retry_blocked.clear();
                            self.guard.borrow_mut().invalidate();
                            self.pending_read = None;
                            self.barge_in_requested = false;
                            self.comparison_guard = None;
                            self.comparison_refresh_after = None;
                            self.memory_requests.advance();
                            self.set_input(String::new());
                            self.report_notice.clear();
                            self.recording = false;
                            self.transcribing = false;
                            self.record_timer = None;
                            self.clear_recording();
                            self.module_source = if self.simulator() {
                                "simulated"
                            } else {
                                "operator_confirmed"
                            }
                            .into();
                            self.memories.clear();
                            self.history_before = None;
                            self.history_scroll = None;
                            self.historical_activity = None;
                            self.edit_memory = None;
                            self.delete_target = None;
                            self.delete_owner = None;
                            self.forget_selection = None;
                        }
                        if self.busy != "更新教学设置" || sid != old_sid {
                            let learner = self.learner();
                            self.language = if text(&learner["language"]).starts_with("en") {
                                "en"
                            } else {
                                "zh"
                            }
                            .into();
                            self.help_style =
                                learner["help_style"].as_str().unwrap_or("one_step").into();
                            self.reading_level =
                                crate::i18n::reading_level(&learner["reading_level"]).into();
                            self.speech_speed =
                                crate::i18n::speech_speed(&learner["speech_speed"]).into();
                        }
                        if self.busy != "更新界面语言" {
                            self.ui_language = crate::i18n::ui_language(
                                &self.data["ui_preferences"]["ui_language"],
                            )
                            .into();
                        }
                        if sid != old_sid || old_generation != self.data["session"]["generation"] {
                            ctx.link().send_message(Msg::LoadMemories);
                        }
                        self.autoplay_completed_stream(ctx, &old_sid);
                        if !self.activity_start.pending()
                            && (activity_start::available(&self.data)
                                || sid != old_sid
                                || owner_changed)
                        {
                            self.selected_activity = self.data["session"]["activity_kind"]
                                .as_str()
                                .and_then(ActivityKind::from_id);
                        }
                        if let Some(started) = started_activity {
                            self.apply_started_activity(ctx, started);
                        }
                        if old_motion_scope != self.motion_scope() {
                            self.stop_motion(ctx, MotionCancelReason::Preempted);
                            self.motion_mount = motion_adapter::new_request_id();
                        }
                        self.rebind_motion(ctx);
                        self.motion_session.observe_world(
                            &self.data["companion"]["world"],
                            self.state_started_at_ms,
                            Self::motion_now(),
                        );
                        self.drive_motion_session(ctx);
                        self.motion_readiness.observe_state(
                            seq,
                            &self.data["companion"]["world"],
                            self.motion_session.motion_identity().as_ref(),
                            Self::motion_now(),
                        );
                    }
                    Err(error) => {
                        self.online = false;
                        self.pause_voice_loop(ctx, "network");
                        self.error = error;
                    }
                }
                if self
                    .refresh_after_action
                    .is_some_and(|required| seq >= required)
                {
                    self.busy.clear();
                    self.refresh_after_action = None;
                    if let Some((ticket, generation, tid)) = self.pending_read.take() {
                        if self.automatic_speech_enabled()
                            && !self.chat_viewport.history_open()
                            && self.online
                            && self.guard.borrow().valid(&ticket)
                            && self.data["session"]["generation"].as_u64() == Some(generation)
                        {
                            self.perform(ctx, Action::Read(tid));
                        }
                    }
                }
                let link = ctx.link().clone();
                self.state_timer = Some(Timeout::new(1000, move || {
                    link.send_message(Msg::FetchState(false))
                }));
            }
            Msg::Discover => {
                ctx.link().send_future(async {
                    Msg::Devices(true, api("/api/devices/cameras", "GET", None).await)
                });
                ctx.link().send_future(async {
                    Msg::Devices(false, api("/api/audio/devices", "GET", None).await)
                });
                return false;
            }
            Msg::Devices(camera, result) => match result {
                Ok(value) => {
                    let values = if value.is_array() {
                        list(&value)
                    } else {
                        list(&value["devices"])
                    };
                    if camera {
                        self.cameras = values;
                    } else {
                        self.microphones = values;
                    }
                }
                Err(error) => self.error = error,
            },
            Msg::LoadMemories => {
                let seq = self.memory_requests.advance();
                let id = text(&self.learner()["learner_id"]);
                if id.is_empty() {
                    self.memories.clear();
                } else {
                    ctx.link().send_future(async move {
                        let result =
                            api(&format!("/api/learners/{id}/memories"), "GET", None).await;
                        Msg::Memories(seq, id, result)
                    });
                }
                return false;
            }
            Msg::Memories(seq, id, result) => {
                if !self.memory_requests.current(seq) || id != text(&self.learner()["learner_id"]) {
                    return false;
                }
                match result {
                    Ok(value) => self.memories = list(&value),
                    Err(error) => self.error = error,
                }
            }
            Msg::Navigate(view) => return self.navigate(ctx, view, true),
            Msg::RouteChanged(view) => return self.navigate(ctx, view, false),
            Msg::Field(field, value) => match field {
                Field::Input => {
                    if self.activity_start.pending() {
                        return false;
                    }
                    self.pause_voice_loop(ctx, "edited");
                    if self.recording_draft.composer_has_reviewed_text() {
                        self.recording_draft.mark_reviewed_text();
                    }
                    self.set_input(value);
                }
                Field::LoopMicrophone => {
                    self.pause_voice_loop(ctx, "device_changed");
                    self.loop_microphone = self
                        .microphones
                        .iter()
                        .filter_map(LoopDevice::parse)
                        .find(|device| device.key == value);
                }
                Field::Camera => self.camera_id = value,
                Field::Microphone => {
                    self.pause_voice_loop(ctx, "device_changed");
                    self.microphone_id = value;
                }
                Field::Name => self.name = value,
                Field::Namespace => self.namespace = value,
                Field::ModuleSource => self.module_source = value,
                Field::Report => {
                    self.inventory.report = value;
                    self.report_notice.clear();
                }
                Field::EditMemory => self.edit_text = value,
                Field::UiLanguage => {
                    if !self.busy.is_empty() {
                        return false;
                    }
                    self.ui_language = value;
                    self.perform(ctx, Action::UiSettings);
                }
                Field::ReadingLevel => {
                    if !self.busy.is_empty() {
                        return false;
                    }
                    self.reading_level = value;
                    self.perform(
                        ctx,
                        Action::Settings(json!({"reading_level":self.reading_level})),
                    );
                }
                Field::SpeechSpeed => {
                    if !self.busy.is_empty() {
                        return false;
                    }
                    self.speech_speed = value;
                    self.perform(
                        ctx,
                        Action::Settings(json!({"speech_speed":self.speech_speed})),
                    );
                }
                Field::Language => {
                    if !self.busy.is_empty() {
                        return false;
                    }
                    self.language = value;
                    self.perform(ctx, Action::Settings(json!({"language":self.language})));
                }
                Field::HelpStyle => {
                    if !self.busy.is_empty() {
                        return false;
                    }
                    self.help_style = value;
                    self.perform(ctx, Action::Settings(json!({"help_style":self.help_style})));
                }
            },
            Msg::ToggleSpeak => {
                self.auto_speak = !self.auto_speak;
                if !self.auto_speak {
                    self.pause_voice_loop(ctx, "auto_speak_off");
                    self.pending_read = None;
                    self.close_segment_speech(ctx, "auto_speak_off");
                }
                // Re-enabling is a preference for the next submit only.
            }
            Msg::PageVisibility(page_hidden) => {
                if page_hidden {
                    if self.answer_capture_active() {
                        self.cancel_question_capture();
                    }
                    self.stop_motion(ctx, MotionCancelReason::Hidden);
                    self.motion_mount = motion_adapter::new_request_id();
                    self.rebind_motion(ctx);
                    self.stop_browser_audio();
                    self.pending_read = None;
                    self.pause_voice_loop(ctx, "hidden");
                    self.close_segment_speech(ctx, "hidden");
                    if self.recording || self.transcribing || self.record_start_pending {
                        let binding = self.recording_draft.active_binding();
                        self.guard.borrow_mut().invalidate();
                        self.clear_recording();
                        if let Some(binding) = binding {
                            Self::discard_bound_recording(binding);
                        }
                    }
                } else {
                    self.rebind_motion(ctx);
                    self.drive_speech_close(ctx);
                    ctx.link().send_message(Msg::FetchState(true));
                }
            }
            Msg::CloseSegmentSpeech => {
                self.pause_voice_loop(ctx, "user");
                self.close_segment_speech(ctx, "user");
            }
            Msg::SpeechClosed(seq, key, result) => {
                if self.speech_close_pending.as_ref() != Some(&(seq, key.clone())) {
                    return false;
                }
                self.speech_close_pending = None;
                self.speech_intent.closed(&key, result.as_ref().ok());
                // Retry the same failed close on the ordinary state poll, not
                // a tight error loop. A newer owner can use the released slot.
                if self
                    .speech_intent
                    .close_job()
                    .is_some_and(|job| job.key != key)
                {
                    self.drive_speech_close(ctx);
                }
            }
            Msg::ToggleTeacher => {
                self.teacher = !self.teacher;
                if self.teacher {
                    self.stop_motion(ctx, MotionCancelReason::Preempted);
                    self.scroll_to_top = true;
                } else {
                    self.focus_request = Some(FocusTarget::TeacherToggle);
                }
            }
            Msg::EscapeFallback => {
                if !self.teacher
                    || self.delete_target.is_some()
                    || self.edit_memory.is_some()
                    || self.forget_selection.is_some()
                {
                    return false;
                }
                self.teacher = false;
                self.focus_request = Some(FocusTarget::TeacherToggle);
            }
            Msg::OpenModuleConfirmation => {
                self.teacher = true;
                self.stop_motion(ctx, MotionCancelReason::Preempted);
                self.focus_request = Some(FocusTarget::Modules);
            }
            Msg::FocusTodayPlan => {
                self.focus_request = Some(FocusTarget::TodayPlan);
            }
            Msg::FocusComposer => {
                self.navigate(ctx, AppView::Conversation, true);
                self.focus_request = Some(FocusTarget::Composer);
            }
            Msg::AskSceneTutor(identity, activity) => {
                if self.view != AppView::Scene || self.scene_blocked() || self.input_disabled()
                    || !self.input.trim().is_empty() || self.recording_draft.has_reviews()
                    || !self.scene_scope().is_some_and(|scope| scope.identity.value()==identity && scope.activity_id==activity) {
                    return false;
                }
                self.recording_draft.reset_composer_origin();
                self.set_input(if self.ui_language=="en" {
                    "Please walk up to the red block, face it, and wave. Then ask me which object you faced."
                } else {"请小宇走到红积木前，面向它挥手，再让我说说它朝向哪件物体。"}.into());
                let previous = self.action_seq;
                self.perform(ctx,Action::Send);
                if self.action_seq != previous {
                    self.scene_teaching_nonce=self.turn_recovery.nonce().map(str::to_owned);
                }
            }
            Msg::FocusVoice => {
                self.navigate(ctx, AppView::Voice, true);
            }
            Msg::ChooseActivity(owner, kind) => {
                if self.view != AppView::Activities || owner != self.gallery_owner() {
                    return false;
                }
                if !self.can_choose_activity() {
                    self.error =
                        t(&self.ui_language, "当前活动尚未准备好，请稍后再试。").to_owned();
                    return true;
                }
                if !self.busy.is_empty() {
                    return false;
                }
                if activity_start::available(&self.data) {
                    if self.form_payload().is_some()
                        || self
                            .comparison_guard
                            .as_ref()
                            .is_some_and(|guard| guard.blocks_navigation(&self.comparison_owner()))
                    {
                        self.error = t(
                            &self.ui_language,
                            "请先保存当前模块或观察报告，再继续过去的活动。",
                        )
                        .to_owned();
                        return true;
                    }
                    let drafts = StartDrafts {
                        typed: self.input.clone(),
                        typed_reviewed: !self.input.is_empty()
                            && self.recording_draft.composer_has_reviewed_text(),
                        transcript: self
                            .recording_draft
                            .review(ReviewKind::Transcript)
                            .map(str::to_owned),
                    };
                    if let Some(attempt) = self.activity_start.begin(&self.data, kind, drafts) {
                        self.launch_activity_start(ctx, attempt);
                    }
                    return true;
                }
                self.pause_voice_loop(ctx, "edited");
                // Keep application guidance separate from both child-owned text slots.
                // C2 selection HTTP is enabled only after the E/PM contract freeze.
                self.selected_activity = Some(kind);
                self.navigate(ctx, AppView::Voice, true);
            }
            Msg::ActivityStarted(attempt, response) => {
                if let Some(started) = self.activity_start.complete(&attempt, response, &self.data)
                {
                    self.apply_started_activity(ctx, started);
                }
                ctx.link().send_message(Msg::FetchState(true));
            }
            Msg::RetryActivityStart => {
                if self.online {
                    if let Some(attempt) = self.activity_start.retry(&self.data) {
                        self.launch_activity_start(ctx, attempt);
                    }
                }
            }
            Msg::ParkActivityStart => {
                self.activity_start.park_unknown(&self.data);
            }
            Msg::DismissActivityDrafts => {
                self.activity_start.dismiss_held(&self.data);
            }
            Msg::PlanMotion => {
                if !self.can_plan_motion() {
                    return false;
                }
                if self.motion_session.enabled() {
                    self.motion_session.start(
                        "Plan a virtual wave while staying in place for 1200 milliseconds.",
                        Self::motion_now(),
                    );
                    self.drive_motion_session(ctx);
                    return true;
                }
                let (Some(scope), Some(request_id)) =
                    (self.motion_scope(), motion_adapter::new_request_id())
                else {
                    return false;
                };
                let now = Self::motion_now();
                if now == u64::MAX {
                    return false;
                }
                let Some(ticket) = self.motion_intent.begin(
                    scope,
                    MotionProtocol::LegacyPlanOnly,
                    request_id,
                    now,
                ) else {
                    return false;
                };
                let Some(request) = ticket.plan_request(
                    "Plan a virtual wave while staying in place for 1200 milliseconds.",
                ) else {
                    return false;
                };
                self.motion_revision
                    .set(self.motion_revision.get().wrapping_add(1));
                let revision = self.motion_revision.get();
                let live = self.motion_revision.clone();
                self.schedule_motion_deadline(ctx);
                ctx.link().send_future(async move {
                    let result = if live.get() == revision {
                        api(request.path, "POST", Some(request.body)).await
                    } else {
                        Err(String::new())
                    };
                    Msg::MotionPlanned(ticket, result)
                });
            }
            Msg::CancelMotion => self.stop_motion(ctx, MotionCancelReason::ExplicitCancel),
            Msg::MotionPlanned(ticket, result) => {
                self.rebind_motion(ctx);
                let now = Self::motion_now();
                if !self
                    .motion_intent
                    .plan_result(&ticket, result.as_ref().map_err(|_| ()), now)
                {
                    return false;
                }
                if let Some(cancellation) = self.motion_intent.expire(now) {
                    self.dispatch_motion_cancel(ctx, cancellation);
                }
                self.schedule_motion_deadline(ctx);
            }
            Msg::MotionExpired(ticket) => {
                if self.motion_intent.ticket() != Some(&ticket) {
                    return false;
                }
                if let Some(cancellation) = self.motion_intent.expire(Self::motion_now()) {
                    self.dispatch_motion_cancel(ctx, cancellation);
                }
                self.schedule_motion_deadline(ctx);
            }
            Msg::MotionCancelled(cancellation, confirmed) => {
                return self.motion_intent.cancelled(&cancellation, confirmed);
            }
            Msg::MotionBridgeEvent(scope, event) => {
                let now = Self::motion_now();
                if event["kind"] == "binding" {
                    let live = self.live_motion_binding();
                    self.motion_session
                        .binding_event(&scope, &event, live.as_ref(), now);
                } else {
                    self.motion_session.bridge_event(&scope, &event, now);
                }
                self.drive_motion_session(ctx);
            }
            Msg::MotionHttpResult(job, mutation, result) => {
                if let Some(mutation) = mutation {
                    self.motion_readiness.settle(
                        mutation,
                        result.is_some(),
                        result.as_ref().and_then(|reply| reply.as_ref().ok()),
                        self.state_seq,
                        Self::motion_now(),
                    );
                }
                if let Some(result) = result {
                    self.motion_session.http_result(
                        job,
                        result.as_ref().map_err(|err| *err),
                        Self::motion_now(),
                    );
                    self.drive_motion_session(ctx);
                }
                if self.motion_readiness.needs_refresh() {
                    ctx.link().send_message(Msg::FetchState(true));
                }
            }
            Msg::MotionTick => {
                self.motion_session.tick(Self::motion_now());
                self.drive_motion_session(ctx);
            }
            Msg::Module(id, checked) => {
                self.inventory.set_module(&id, checked);
                self.report_notice.clear();
            }
            Msg::VisionDone(seq, ticket, result) => {
                if !self.browser_audio.borrow().is_pending(&ticket) {
                    return false;
                }
                if self.vision_action_seq == Some(seq) {
                    self.vision_action_seq = None;
                    if self.action_seq == seq {
                        self.busy.clear();
                    }
                }
                if !self.guard.borrow().valid(ticket.owner())
                    || self.view != AppView::Voice
                    || hidden()
                {
                    self.stop_browser_audio();
                    return true;
                }
                match result {
                    Ok(value) => {
                        if value["request_id"] != ticket.request_id() {
                            Self::cancel_vision_request(ticket.request_id().to_owned());
                            self.browser_audio.borrow_mut().fail_request(&ticket);
                            self.error = if self.ui_language == "en" {
                                "The audio response did not match this request. Please try again."
                            } else {
                                "声音结果与本次请求不匹配，请重试。"
                            }
                            .into();
                            return true;
                        }
                        if let Some(data) = value["choices"][0]["message"]["audio"]["data"].as_str()
                        {
                            self.browser_audio.borrow_mut().load(&ticket, data);
                            self.browser_audio
                                .borrow_mut()
                                .play(ctx.link().callback(Msg::VisionPlayback));
                        } else {
                            self.browser_audio.borrow_mut().fail_request(&ticket);
                            self.error = t(&self.ui_language, "小宇这次没有说出答案，请再试一次。")
                                .to_owned();
                        }
                    }
                    Err(error) => {
                        // A transport timeout does not prove inference exited.
                        Self::cancel_vision_request(ticket.request_id().to_owned());
                        self.browser_audio.borrow_mut().fail_request(&ticket);
                        self.error = error;
                    }
                }
            }
            Msg::VisionPlayback(event) => {
                return self.browser_audio.borrow_mut().observe(event);
            }
            Msg::VisionPlaybackRefresh => self.error.clear(),
            Msg::FormDone(seq, ticket, label, payload, result) => {
                if seq == self.action_seq {
                    self.refresh_after_action = Some(self.state_seq + 1);
                }
                ctx.link().send_message(Msg::FetchState(true));
                ctx.link().send_message(Msg::LoadMemories);
                if !self.guard.borrow().valid(&ticket) {
                    return false;
                }
                match result {
                    Ok(_) => {
                        if let Some(payload) = payload {
                            self.inventory.saved(&ticket.session_id, &payload);
                            self.report_notice = if payload.get("modules").is_some() {
                                "模块确认已保存；观察报告按填写内容记录。"
                            } else {
                                "本次观察已保存，当前模块保持原有报告。"
                            }
                            .into();
                        }
                    }
                    Err(error) => self.error = format!("{label}未完成，草稿已保留：{error}"),
                }
            }
            Msg::Action(action) => self.perform(ctx, action),
            Msg::RetryContinuation => {
                if self.recording_draft.blocks_navigation(&self.input)
                    || self.form_payload().is_some()
                    || self
                        .comparison_guard
                        .as_ref()
                        .is_some_and(|guard| guard.blocks_navigation(&self.comparison_owner()))
                {
                    self.error = t(
                        &self.ui_language,
                        "请先处理输入草稿和未采用文字，再切换档案或活动。",
                    )
                    .to_owned();
                    return true;
                }
                let Some(request) = self.continuation.retry() else {
                    return false;
                };
                self.launch_continuation(ctx, request);
            }
            Msg::ContinuationDone(seq, request, result) => {
                if self.continuation_seq != Some(seq)
                    || self.continuation.request.as_ref() != Some(&request)
                {
                    return false;
                }
                self.continuation_seq = None;
                match result {
                    ContinueResult::Applied(value)
                        if value["learner_id"] == request.source.learner
                            && value["client_submission_id"] == request.nonce
                            && value["session_id"] == value["session"]["session_id"]
                            && value["activity_id"] == value["session"]["activity_id"]
                            && request.recognizes(&value["session"]) =>
                    {
                        self.continuation.clear(&request);
                    }
                    ContinueResult::Rejected(_detail) => {
                        self.continuation.clear(&request);
                        self.error =
                            t(&self.ui_language, "请求未被接受，请核对当前活动。").to_owned();
                    }
                    ContinueResult::Unknown(error) => {
                        self.continuation.unknown(&request);
                        self.error = error;
                    }
                    ContinueResult::Applied(_) => {
                        self.continuation.unknown(&request);
                    }
                }
                if self.action_seq == seq {
                    self.refresh_after_action = Some(self.state_seq.wrapping_add(1));
                }
                ctx.link().send_message(Msg::FetchState(true));
            }
            Msg::TurnWritten(seq, ticket, submitted, mut result) => {
                let mut restore = Some(submitted);
                if matches!(
                    &result,
                    crate::api::TurnWriteResult::NeverDispatched
                        | crate::api::TurnWriteResult::RejectedBeforeWrite(_)
                ) {
                    if let Some((attempt, _, nonce, _)) = self.submission_attempts.remove(&seq) {
                        if attempt.owner().same_scope(&self.forget_owner()) {
                            let submitted = restore.take().expect("original submission");
                            self.recording_draft.failed_bound_submission(
                                &nonce,
                                submitted,
                                &mut self.input,
                            );
                            self.recording_draft
                                .restore_rejected_submission(&nonce, &mut self.input);
                        } else {
                            restore = None;
                        }
                        if let Err(error) = self.turn_recovery.retire_original(&attempt) {
                            let cleanup = error.message(self.ui_language == "en");
                            let message = match &result {
                                crate::api::TurnWriteResult::RejectedBeforeWrite(rejection) => {
                                    format!("{rejection} · {cleanup}")
                                }
                                _ => cleanup.into(),
                            };
                            result = crate::api::TurnWriteResult::Unknown(message);
                        }
                    }
                }
                let result = match result {
                    crate::api::TurnWriteResult::Accepted(value) => Ok(value),
                    crate::api::TurnWriteResult::RejectedBeforeWrite(error)
                    | crate::api::TurnWriteResult::Unknown(error) => Err(error),
                    crate::api::TurnWriteResult::NeverDispatched => Err(String::new()),
                };
                return <Self as Component>::update(
                    self,
                    ctx,
                    Msg::Done(seq, "发送中".into(), Some(ticket), restore, true, result),
                );
            }
            Msg::Done(seq, label, ticket, restore, refresh_memory, mut result) => {
                let mut local_action_visible = false;
                if label == "发送中" {
                    let mut unresolved_nonce = None;
                    let mut local_action = false;
                    if let Some((attempt, sid, nonce, generation)) =
                        self.submission_attempts.remove(&seq)
                    {
                        let verified = result.as_ref().is_ok_and(|value| {
                            product_workflow::turn_acknowledged(value, &sid, &nonce, generation)
                        });
                        if !attempt.advertised()
                            && result
                                .as_ref()
                                .is_ok_and(product_workflow::legacy_local_action)
                        {
                            local_action = true;
                            let original = attempt.owner();
                            let current = self.forget_owner();
                            local_action_visible = original.same_scope(&current)
                                || (original.namespace == current.namespace
                                    && original.learner_id == current.learner_id
                                    && original.session_id == current.session_id
                                    && original.activity_id == current.activity_id
                                    && original.learner_epoch.checked_add(1)
                                        == Some(current.learner_epoch)
                                    && result.as_ref().is_ok_and(|value| {
                                        value["local_action"] == "已删除该档案的记忆与活动记录"
                                    }));
                            if let Err(error) = self.turn_recovery.retire_original(&attempt) {
                                result = Err(error.message(self.ui_language == "en").into());
                            }
                        } else if self.turn_recovery.finish_write(
                            &attempt,
                            verified,
                            result.as_ref().ok(),
                        ) {
                            if self.submission_unresolved() {
                                unresolved_nonce = Some(nonce);
                                self.recovery_checked_owner = None;
                                if result.is_ok() {
                                    result = Err(if self.ui_language == "en" {
                                    "The reply does not confirm this submission. Check its saved result before sending again."
                                } else { "回包未能确认这次提交，请先核对已保存的结果。" }.into());
                                }
                            }
                        }
                    }
                    if self.loop_submit_seq == Some(seq) {
                        self.loop_submit_seq = None;
                        if local_action {
                            self.pause_voice_loop(ctx, "local_action");
                        } else if self.voice_loop.active()
                            && !result
                                .as_ref()
                                .is_ok_and(|value| self.voice_loop.submitted(value))
                        {
                            self.pause_voice_loop(ctx, "submission_unknown");
                            if result.is_ok() {
                                result =
                                    Err("发送回执无法与本轮核对，请检查对话记录后再决定是否发送。"
                                        .into());
                            }
                        }
                    }
                    if self.submission_pending == Some(seq) {
                        self.submission_pending = None;
                    }
                    if self.voice_loop.needs_reply_ack() {
                        ctx.link().send_message(Msg::VoiceHeartbeat);
                    }
                    // Stop can replace the busy action without revoking the
                    // user's submitted text. Owner revision still rejects ABA.
                    if result.is_err() {
                        if let (Some(submitted), Some(nonce)) = (restore, unresolved_nonce) {
                            self.recording_draft.failed_bound_submission(
                                &nonce,
                                submitted,
                                &mut self.input,
                            );
                        }
                    }
                    if let (Some(ticket), Ok(value)) = (&ticket, &result) {
                        self.speech_intent.submitted(&ticket.session_id, value);
                        self.drive_speech_close(ctx);
                    }
                }
                if seq != self.action_seq {
                    return label == "发送中";
                }
                self.refresh_after_action = Some(self.state_seq + 1);
                let current = ticket
                    .as_ref()
                    .map(|t| self.guard.borrow().valid(t))
                    .unwrap_or(true)
                    || local_action_visible;
                if current {
                    match result {
                        Ok(value) => {
                            if label == "创建档案" {
                                self.name.clear();
                            }
                            if label == "更正记忆" {
                                self.edit_memory = None;
                            }
                            if label == "清理记录" {
                                self.delete_target = None;
                            }
                            if let Some(message) = value["local_action"].as_str() {
                                self.error = message.into();
                            }
                        }
                        Err(error) => {
                            self.error = error;
                        }
                    }
                }
                ctx.link().send_message(Msg::FetchState(true));
                if refresh_memory {
                    ctx.link().send_message(Msg::LoadMemories);
                }
            }
            Msg::ClearError => self.error.clear(),
            Msg::EditTranscript(text) => {
                if self.activity_start.pending() {
                    return false;
                }
                if self.input_disabled() || !self.busy.is_empty() {
                    return false;
                }
                self.pause_voice_loop(ctx, "edited");
                return self.recording_draft.edit_transcript(text);
            }
            Msg::RerecordTranscript => {
                if self.activity_start.pending() {
                    return false;
                }
                if self.input_disabled() || !self.busy.is_empty() {
                    return false;
                }
                self.recording_draft.dismiss(ReviewKind::Transcript);
                self.focus_request = Some(FocusTarget::VoiceButton);
            }
            Msg::VoiceCaptions(open) => {
                if self.voice_captions_open == open {
                    return false;
                }
                self.voice_captions_open = open;
                if open {
                    self.retry_current_display();
                }
            }
            Msg::ConfirmTranscript => {
                self.pause_voice_loop(ctx, "edited");
                if self.sending_request()
                    || self.input_disabled()
                    || !self.busy.is_empty()
                    || self
                        .recording_draft
                        .review(ReviewKind::Transcript)
                        .is_none()
                {
                    return false;
                }
                let supported = self.confirmed_input_supported();
                let epoch = self.learner()["epoch"].as_i64().unwrap_or(-1);
                match self
                    .recording_draft
                    .confirm_review(&self.input, supported, epoch)
                {
                    Ok(Some(text)) => {
                        self.set_input(text);
                        self.perform(ctx, Action::Send);
                    }
                    Ok(None) => return false,
                    Err(()) => {
                        self.error = t(
                            &self.ui_language,
                            "合并后超过4000字，请先精简草稿；未采用文字仍已保留。",
                        )
                        .to_owned();
                    }
                }
            }
            Msg::AdoptRecordingText(kind, append) => {
                if self.activity_start.pending() {
                    return false;
                }
                self.pause_voice_loop(ctx, "edited");
                if self.input_disabled() || !self.busy.is_empty() {
                    return false;
                }
                let supported = self.confirmed_input_supported();
                let epoch = self.learner()["epoch"].as_i64().unwrap_or(-1);
                match self
                    .recording_draft
                    .adopt_review(kind, append, &self.input, supported, epoch)
                {
                    Ok(Some(text)) => self.set_input(text),
                    Ok(None) => return false,
                    Err(()) => {
                        self.error = t(
                            &self.ui_language,
                            "合并后超过4000字，请先精简草稿；未采用文字仍已保留。",
                        )
                        .to_owned()
                    }
                }
            }
            Msg::DismissRecordingText(kind) => {
                if self.activity_start.pending() {
                    return false;
                }
                self.recording_draft.dismiss(kind);
            }
            Msg::ClearInputDraft => {
                if self.activity_start.pending() {
                    return false;
                }
                self.pause_voice_loop(ctx, "edited");
                self.set_input(String::new());
            }
            Msg::ComparisonChanged(guard) => {
                if guard.owner != self.comparison_owner() {
                    return false;
                }
                if guard.saving {
                    self.pause_voice_loop(ctx, "user");
                }
                if guard.saving
                    && !self
                        .comparison_guard
                        .as_ref()
                        .is_some_and(|previous| previous.saving)
                {
                    self.guard.borrow_mut().invalidate();
                    self.pending_read = None;
                }
                self.comparison_guard = Some(guard);
            }
            Msg::ComparisonSettled(learner, session) => {
                if session != self.session_id() || self.data["session"]["learner_id"] != learner {
                    return false;
                }
                // A failed transport may have saved server-side. Keep teaching
                // receipts gated until the subsequent current state is known.
                self.comparison_refresh_after = Some(self.state_seq.wrapping_add(1));
                ctx.link().send_message(Msg::FetchState(true));
            }
            Msg::StreamComplete(sid) => {
                self.autoplay_completed_stream(ctx, &sid);
            }
            Msg::StreamProgress(sid, tid) => {
                if sid != self.session_id()
                    || self.data["session"]["tutor_stream"]["turn_id"] != tid
                {
                    return false;
                }
                self.chat_viewport.content_changed();
            }
            Msg::StreamSync(sid, request) => {
                if sid == self.session_id()
                    && self.data["session"]["tutor_stream"]["request_id"] == request
                {
                    ctx.link().send_message(Msg::FetchState(true));
                }
                return false;
            }
            Msg::ConversationScrolled(top, height, client) => {
                let changed = self.chat_viewport.scrolled(top, height, client);
                if self.voice_loop.active() && !self.chat_viewport.stream_following() {
                    self.pause_voice_loop(ctx, "history");
                    return true;
                }
                return changed;
            }
            Msg::ShowLatest => {
                self.history_scroll = None;
                self.retry_current_display();
                self.chat_viewport.show_latest();
            }
            Msg::OpenHistory => {
                if !self.busy.is_empty() || self.chat_viewport.history_open() {
                    return false;
                }
                let Some(before) = self.data["session"]["history_before"].as_i64() else {
                    return false;
                };
                self.history_before = Some(before);
                self.historical_activity = None;
                self.history_scroll = self
                    .conversation
                    .cast::<web_sys::HtmlElement>()
                    .map(|node| node.scroll_top());
                self.chat_viewport.set_history(true);
                self.close_segment_speech(ctx, "history");
                self.pending_read = None;
                // Stop audio only; retain the activity, composer and any active
                // recording ticket. Hidden new replies remain undelivered.
                self.perform(ctx, Action::SpeechStop);
            }
            Msg::ViewActivity(activity) => {
                if activity.learner != text(&self.learner()["learner_id"]) || !self.busy.is_empty()
                {
                    return false;
                }
                self.history_before = None;
                self.historical_activity = Some(activity);
                self.history_scroll = self
                    .conversation
                    .cast::<web_sys::HtmlElement>()
                    .map(|node| node.scroll_top());
                self.chat_viewport.set_history(true);
                self.close_segment_speech(ctx, "history");
                self.pending_read = None;
                self.perform(ctx, Action::SpeechStop);
                self.focus_request = Some(FocusTarget::HistoricalRecords);
                self.navigate(ctx, AppView::Conversation, true);
            }
            Msg::CloseHistory => {
                self.retry_current_display();
                self.chat_viewport.set_history(false);
                self.historical_activity = None;
            }
            Msg::QuestionVoice(action) => match action {
                AnswerVoiceAction::Start(capture) => {
                    if !question_voice_supported(&self.data["capabilities"])
                        || capture.owner != self.forget_owner()
                        || !self.online
                        || hidden()
                        || !self.busy.is_empty()
                        || self.activity_transition_pending()
                        || self.recording
                        || self.record_start_pending
                        || self.transcribing
                        || self.answer_capture_active()
                        || matches!(self.answer_voice, AnswerVoice::Review(_))
                        || self.sending_request()
                        || self.submission_unresolved()
                        || self.comparison_saving()
                        || self.recording_draft.has_reviews()
                        || self.data["session"]["status"] == "finished"
                    {
                        return false;
                    }
                    self.cancel_question_capture();
                    self.pause_voice_loop(ctx, "user");
                    self.stop_motion(ctx, MotionCancelReason::Preempted);
                    self.close_segment_speech(ctx, "user");
                    self.stop_browser_audio();
                    self.recording_draft.revoke_receipts();
                    self.guard.borrow_mut().invalidate();
                    let ticket = self.guard.borrow().capture();
                    self.answer_ticket = Some(ticket.clone());
                    self.answer_voice = AnswerVoice::Starting(capture.clone());
                    self.answer_release_pending = false;
                    self.error.clear();
                    let guard = self.guard.clone();
                    let payload = capture.start_payload(self.microphone_id.parse::<u32>().ok());
                    ctx.link().send_future(async move {
                        let result = async {
                            api("/api/audio/playback/stop", "POST", Some(json!({}))).await?;
                            if !guard.borrow().valid(&ticket) {
                                return Err(String::new());
                            }
                            api("/api/audio/record/start", "POST", Some(payload)).await
                        }
                        .await;
                        Msg::QuestionRecordingStarted(capture, ticket, result)
                    });
                }
                AnswerVoiceAction::Stop(capture) => {
                    if self.answer_voice.capture() != Some(&capture) {
                        return false;
                    }
                    if matches!(self.answer_voice, AnswerVoice::Starting(_)) {
                        self.answer_release_pending = true;
                        return false;
                    }
                    if !matches!(self.answer_voice, AnswerVoice::Recording(_)) {
                        return false;
                    }
                    let (Some(ticket), Some(binding)) =
                        (self.answer_ticket.clone(), self.answer_binding.clone())
                    else {
                        return false;
                    };
                    if !self.guard.borrow().valid(&ticket)
                        || !self.question_capture_current(&capture)
                    {
                        self.cancel_question_capture();
                        return true;
                    }
                    self.answer_voice = AnswerVoice::Finalizing(capture.clone());
                    self.answer_timer = None;
                    let Some(payload) = capture.bound_payload(&binding) else {
                        self.cancel_question_capture();
                        return true;
                    };
                    ctx.link().send_future(async move {
                        let result = api("/api/audio/record/stop", "POST", Some(payload)).await;
                        Msg::QuestionRecordingStopped(capture, ticket, binding, result)
                    });
                }
                AnswerVoiceAction::Cancel(capture) => {
                    if self.answer_voice.capture() != Some(&capture) {
                        return false;
                    }
                    self.cancel_question_capture();
                }
            },
            Msg::QuestionRecordingStarted(capture, ticket, result) => {
                let same_capture = self.answer_ticket.as_ref() == Some(&ticket)
                    && self.answer_voice == AnswerVoice::Starting(capture.clone());
                if !same_capture
                    || !self.guard.borrow().valid(&ticket)
                    || !self.question_capture_current(&capture)
                    || hidden()
                {
                    if let Ok(value) = result {
                        if let Some(binding) = RecordingTicket::parse(&value) {
                            Self::discard_question_recording(capture, binding);
                        }
                    }
                    if same_capture {
                        self.cancel_question_capture();
                    }
                    return same_capture;
                }
                match result {
                    Ok(value) => {
                        let binding = RecordingTicket::parse(&value);
                        if !binding
                            .as_ref()
                            .is_some_and(|binding| capture.matches_start(binding, &value))
                        {
                            if let Some(binding) = binding {
                                Self::discard_question_recording(capture.clone(), binding);
                            }
                            self.cancel_question_capture();
                            self.answer_voice = AnswerVoice::Unavailable(capture);
                            return true;
                        }
                        self.answer_binding = binding;
                        self.answer_voice = AnswerVoice::Recording(capture.clone());
                        let timeout_capture = capture.clone();
                        let link = ctx.link().clone();
                        self.answer_timer = Some(Timeout::new(20_000, move || {
                            link.send_message(Msg::QuestionRecordingTimeout(timeout_capture))
                        }));
                        if self.answer_release_pending {
                            ctx.link()
                                .send_message(Msg::QuestionVoice(AnswerVoiceAction::Stop(capture)));
                        }
                        ctx.link().send_message(Msg::FetchState(true));
                    }
                    Err(error) => {
                        self.cancel_question_capture();
                        self.answer_voice = AnswerVoice::Unavailable(capture);
                        self.error = error;
                    }
                }
            }
            Msg::QuestionRecordingTimeout(capture) => {
                if self.answer_voice == AnswerVoice::Recording(capture.clone()) {
                    ctx.link()
                        .send_message(Msg::QuestionVoice(AnswerVoiceAction::Stop(capture)));
                }
                return false;
            }
            Msg::QuestionRecordingStopped(capture, ticket, binding, result) => {
                let same_capture = self.answer_ticket.as_ref() == Some(&ticket)
                    && self.answer_binding.as_ref() == Some(&binding)
                    && self.answer_voice == AnswerVoice::Finalizing(capture.clone());
                if !same_capture
                    || !self.guard.borrow().valid(&ticket)
                    || !self.question_capture_current(&capture)
                    || hidden()
                {
                    if same_capture {
                        self.cancel_question_capture();
                    }
                    return same_capture;
                }
                let review = result
                    .as_ref()
                    .ok()
                    .and_then(|value| QuestionRecording::from_final(&capture, &binding, value));
                if let Some(review) = review {
                    self.answer_ticket = None;
                    self.answer_voice = AnswerVoice::Review(review);
                } else {
                    self.cancel_question_capture();
                    self.answer_voice = AnswerVoice::Unavailable(capture);
                    self.error = result.err().filter(|message| !message.is_empty()).unwrap_or_else(|| if self.ui_language == "en" {
                        "This recording could not be confirmed for the current question. Your text draft is kept."
                    } else { "未能确认这段录音属于当前题目，文字草稿仍保留。" }.into());
                }
                ctx.link().send_message(Msg::FetchState(true));
            }
            msg @ (Msg::RecordStart | Msg::VoiceRecordStart) => {
                let automatic = matches!(msg, Msg::VoiceRecordStart);
                if !automatic {
                    self.pause_voice_loop(ctx, "user");
                }
                if !self.has_session()
                    || !self.busy.is_empty()
                    || self.comparison_saving()
                    || self.activity_transition_pending()
                    || self.record_start_pending
                    || self.recording
                    || self.transcribing
                    || self.answer_capture_active()
                    || matches!(self.answer_voice, AnswerVoice::Review(_))
                    || hidden()
                    || self
                        .recording_draft
                        .review(ReviewKind::Transcript)
                        .is_some()
                    || self.data["session"]["status"] == "finished"
                {
                    return false;
                }
                self.stop_browser_audio();
                self.stop_motion(ctx, MotionCancelReason::Preempted);
                self.cancel_question_capture();
                let automatic_payload = if automatic {
                    let Some(payload) = self.voice_loop.start_payload() else {
                        return false;
                    };
                    Some(payload)
                } else {
                    None
                };
                self.guard.borrow_mut().invalidate();
                let ticket = self.guard.borrow().capture();
                if !self.recording_draft.begin(ticket.clone(), &self.input) {
                    if automatic {
                        self.pause_voice_loop(ctx, "edited");
                    }
                    return false;
                }
                if automatic {
                    self.loop_start_ticket = Some(ticket.clone());
                }
                self.record_ticket = Some(ticket.clone());
                self.record_start_pending = true;
                self.release_pending = false;
                self.error.clear();
                let guard = self.guard.clone();
                let microphone = self.microphone_id.parse::<u32>().ok();
                let expected_generation = self.expected_generation();
                ctx.link().send_future(async move {
                    let result = async {
                        if !automatic { api("/api/audio/playback/stop", "POST", Some(json!({}))).await?; }
                        if !guard.borrow().valid(&ticket) {
                            return Err(String::new());
                        }
                        let mut payload = automatic_payload.unwrap_or_else(|| json!({"session_id":ticket.session_id,"expected_generation":expected_generation}));
                        if let Some(id) = microphone.filter(|_| !automatic) {
                            payload["device_id"] = json!(id);
                        }
                        api("/api/audio/record/start", "POST", Some(payload)).await
                    }
                    .await;
                    Msg::RecordStarted(ticket, result)
                });
            }
            Msg::RecordStarted(ticket, result) => {
                let automatic = self.loop_start_ticket.as_ref() == Some(&ticket);
                if automatic {
                    self.loop_start_ticket = None;
                }
                self.record_start_pending = false;
                if !self.guard.borrow().valid(&ticket)
                    || !self.recording_draft.is_start(&ticket)
                    || hidden()
                {
                    if let Ok(value) = result {
                        if let Some(binding) = RecordingTicket::parse(&value) {
                            Self::discard_bound_recording(binding);
                        }
                    }
                    if self.recording_draft.is_start(&ticket) {
                        self.clear_recording();
                    }
                    if automatic {
                        self.pause_voice_loop(ctx, "start_failed");
                    }
                    return true;
                }
                match result {
                    Ok(value) => {
                        let Some(binding) = RecordingTicket::parse(&value) else {
                            self.error = t(
                                &self.ui_language,
                                "录音响应缺少有效编号，请停止后重新录音。",
                            )
                            .to_owned();
                            self.pause_voice_loop(ctx, "start_failed");
                            self.clear_recording();
                            return true;
                        };
                        if !self.recording_draft.bind(&ticket, binding.clone()) {
                            Self::discard_bound_recording(binding);
                            self.clear_recording();
                            self.error =
                                t(&self.ui_language, "录音请求已过期，请重新录音。").to_owned();
                            self.pause_voice_loop(ctx, "start_failed");
                            return true;
                        }
                        if automatic
                            && (!self.voice_loop.start_echo_matches(&value)
                                || !self.voice_loop.started(&binding))
                        {
                            Self::discard_bound_recording(binding);
                            self.clear_recording();
                            self.pause_voice_loop(ctx, "start_failed");
                            return true;
                        }
                        self.recording = true;
                        let link = ctx.link().clone();
                        self.record_timer = Some(Timeout::new(
                            if automatic { 22_000 } else { 20_000 },
                            move || link.send_message(Msg::RecordTimeout(ticket, binding)),
                        ));
                        ctx.link().send_message(Msg::FetchState(true));
                        if self.release_pending {
                            ctx.link().send_message(Msg::RecordEnd);
                        }
                    }
                    Err(error) => {
                        self.clear_recording();
                        if !error.is_empty() {
                            self.error = error;
                        }
                    }
                }
                if automatic && self.voice_loop.phase == LoopPhase::Starting {
                    self.pause_voice_loop(ctx, "start_failed");
                }
            }
            Msg::RecordTimeout(ticket, binding) => {
                if self.voice_loop.active()
                    && self.guard.borrow().valid(&ticket)
                    && self.recording_draft.matches(&ticket, &binding)
                {
                    // The owner publishes the authoritative terminal after dropping
                    // its input. A UI timer alone must never authorize auto-send.
                    self.pause_voice_loop(ctx, "duration_limit");
                    return true;
                }
                if self.guard.borrow().valid(&ticket)
                    && self.recording_draft.matches(&ticket, &binding)
                {
                    return <Self as Component>::update(self, ctx, Msg::RecordEnd);
                }
                return false;
            }
            Msg::RecordEnd => {
                if self.voice_loop.active() && self.voice_loop.phase != LoopPhase::Finalizing {
                    self.pause_voice_loop(ctx, "user");
                    return true;
                }
                if !self.recording {
                    if self.record_start_pending {
                        self.release_pending = true;
                    }
                    return false;
                }
                let Some(ticket) = self.record_ticket.clone() else {
                    return false;
                };
                let Some(binding) = self.recording_draft.active_binding() else {
                    return false;
                };
                if !self.guard.borrow().valid(&ticket) {
                    Self::discard_bound_recording(binding);
                    self.clear_recording();
                    return true;
                }
                self.recording = false;
                self.transcribing = true;
                self.record_timer = None;
                ctx.link().send_future(async move {
                    let payload = binding.payload();
                    Msg::Transcript(
                        ticket,
                        binding,
                        api("/api/audio/record/stop", "POST", Some(payload)).await,
                    )
                });
            }
            Msg::Transcript(ticket, binding, result) => {
                if !self.guard.borrow().valid(&ticket)
                    || !self.recording_draft.matches(&ticket, &binding)
                {
                    return false;
                }
                self.transcribing = false;
                match result {
                    Ok(value) => {
                        if RecordingTicket::parse(&value).as_ref() != Some(&binding) {
                            self.error =
                                t(&self.ui_language, "录音请求已过期，请重新录音。").to_owned();
                            self.clear_recording();
                        } else if let Some(error) = value["error"].as_str() {
                            if !error.is_empty() {
                                self.error = error.into();
                            }
                            self.clear_recording();
                        } else if let Some(text) =
                            value["text"].as_str().filter(|v| !v.trim().is_empty())
                        {
                            let continuous_ready = self.voice_loop.final_ready(&binding);
                            let final_text = self.recording_draft.finish(
                                &ticket,
                                &binding,
                                text.into(),
                                &self.input,
                                continuous_ready,
                            );
                            if final_text == FinalText::Held {
                                self.recording_draft.bind_review_receipt(&binding, &value);
                            }
                            self.record_ticket = None;
                            if let FinalText::AutoSubmit(text) = final_text {
                                self.set_input(text);
                                self.perform(ctx, Action::VoiceSend);
                                if self.voice_loop.phase != LoopPhase::Submitting {
                                    self.pause_voice_loop(ctx, "submission_blocked");
                                }
                            } else {
                                self.pause_voice_loop(ctx, "edited");
                            }
                        } else {
                            self.error = t(
                                &self.ui_language,
                                "没有识别到清楚的语音，请重录或输入文字。",
                            )
                            .to_owned();
                            self.clear_recording();
                        }
                    }
                    Err(error) => {
                        self.error = error;
                        self.clear_recording();
                    }
                }
                if self.voice_loop.phase == LoopPhase::Finalizing {
                    self.pause_voice_loop(ctx, "transcript_unavailable");
                }
            }
            Msg::WholeVisible(owner, opportunity) => {
                let key = opportunity.binding.clone();
                if owner != self.display_owner()
                    || !self.whole_display_enabled()
                    || !self.whole_delivery_requestable(&key.turn)
                    || !opportunity.still_visible()
                    || !list(&self.data["session"]["turns"]).iter().any(|turn| {
                        WholeReplyKey::from_turn(&self.data["session"], turn).as_ref() == Some(&key)
                    })
                {
                    return false;
                }
                let Some(sequence) = self.delivery_pending.begin(&key.turn) else {
                    return false;
                };
                *self.delivery_attempts.entry(key.turn.clone()).or_default() += 1;
                let ticket = self.guard.borrow().capture();
                let guard = self.guard.clone();
                let display_revision = self.chat_viewport.display_revision();
                ctx.link().send_future(async move {
                    // A queued UI message is not a receipt. Recheck the precise
                    // body and component lifetime in the tick that sends HTTP.
                    let can_send = guard.borrow().valid(&ticket) && opportunity.still_visible();
                    let result = if can_send {
                        Some(
                            api(
                                &format!("/api/sessions/{}/delivery", key.session),
                                "POST",
                                Some(json!({"turn_id":key.turn,"status":"shown"})),
                            )
                            .await,
                        )
                    } else {
                        None
                    };
                    Msg::Delivered(
                        sequence,
                        ticket,
                        owner,
                        key.session,
                        key.generation,
                        display_revision,
                        key.turn,
                        result,
                    )
                });
            }
            Msg::Delivered(
                sequence,
                ticket,
                owner,
                sid,
                generation,
                display_revision,
                tid,
                result,
            ) => {
                if !self.delivery_pending.complete(&tid, sequence) {
                    return false;
                }
                // An old profile's response cannot release another profile's slot.
                if owner != self.display_owner()
                    || sid != self.session_id()
                    || self.data["session"]["generation"].as_u64() != Some(generation)
                {
                    return false;
                }
                match result {
                    None => {
                        // No transport was attempted; a later genuine display
                        // opportunity may use the same bounded retry budget.
                        if let Some(attempts) = self.delivery_attempts.get_mut(&tid) {
                            *attempts = attempts.saturating_sub(1);
                        }
                    }
                    Some(Ok(_)) => {
                        self.shown.push_back(tid.clone());
                        while self.shown.len() > 256 {
                            self.shown.pop_front();
                        }
                        if self.guard.borrow().valid(&ticket)
                            && self.automatic_speech_enabled()
                            && self.chat_viewport.automatic_read_current(display_revision)
                        {
                            if self.busy.is_empty() {
                                self.perform(ctx, Action::Read(tid));
                            } else {
                                self.pending_read = Some((ticket, generation, tid));
                            }
                        }
                    }
                    Some(Err(error)) => {
                        self.delivery_retry_blocked.insert(tid);
                        self.error = error;
                    }
                }
            }
            Msg::Edit(memory) => {
                if self.edit_memory.is_some() || !self.busy.is_empty() {
                    return false;
                }
                self.edit_memory = Some(text(&memory["memory_id"]));
                self.edit_text = text(&memory["content"]);
                self.memory_edit_return = None;
                self.focus_request = Some(FocusTarget::MemoryEdit);
            }
            Msg::Delete(owner, memory) => {
                if owner != self.forget_owner() || !self.busy.is_empty() {
                    return false;
                }
                if memory["all"] != true && self.forget_supported() {
                    return ForgetSelection::summary(&owner, &memory)
                        .is_some_and(|selection| self.open_forget(ctx, selection));
                }
                self.delete_owner = Some(owner);
                self.delete_target = Some(memory);
            }
            Msg::CancelDelete => {
                self.delete_target = None;
                self.delete_owner = None;
            }
            Msg::OpenForget(selection) => return self.open_forget(ctx, selection),
            Msg::LearningSaved => {
                self.learning_refresh = self.learning_refresh.wrapping_add(1);
                ctx.link().send_message(Msg::FetchState(true));
            }
            Msg::EvidenceRevoked(owner) => {
                let current = self.forget_owner();
                if !owner.valid()
                    || !owner.same_scope(&current)
                    || current.generation < owner.generation
                {
                    return false;
                }
                self.evidence_invalidation = self.evidence_invalidation.wrapping_add(1);
                self.learning_refresh = self.learning_refresh.wrapping_add(1);
            }
            Msg::CheckSubmission => self.check_submission(ctx),
            Msg::SubmissionChecked(attempt, result) => {
                let previous = self.turn_recovery.status();
                let (status, reply) = result.unwrap_or((0, Value::Null));
                if !self.turn_recovery.finish_read(&attempt, status, &reply) {
                    return false;
                }
                if previous == Some(SubmissionStatus::Accepted)
                    && self.turn_recovery.status() == Some(SubmissionStatus::Accepted)
                {
                    return true;
                }
                if matches!(
                    self.turn_recovery.status(),
                    Some(SubmissionStatus::Accepted | SubmissionStatus::Revoked)
                ) {
                    self.recording_draft
                        .retire_submission(attempt.nonce(), &mut self.input);
                }
                if previous != Some(SubmissionStatus::Revoked)
                    && self.turn_recovery.status() == Some(SubmissionStatus::Revoked)
                {
                    self.evidence_invalidation = self.evidence_invalidation.wrapping_add(1);
                }
                ctx.link().send_message(Msg::FetchState(true));
            }
            Msg::DismissSubmission => {
                if self.sending_request() {
                    return false;
                }
                let nonce = self.turn_recovery.nonce().map(str::to_owned);
                match self.turn_recovery.dismiss() {
                    Ok(()) => {
                        if let Some(nonce) = nonce {
                            self.recording_draft
                                .retire_submission(&nonce, &mut self.input);
                        }
                        self.saved_submissions.clear();
                        self.recovery_checked_owner = None;
                    }
                    Err(error) => self.error = error.message(self.ui_language == "en").into(),
                }
            }
            Msg::DiscoverSubmissions => {
                match self.turn_recovery.saved_intents(&self.forget_owner()) {
                    Ok(saved) => self.saved_submissions = saved,
                    Err(error) => self.error = error.message(self.ui_language == "en").into(),
                }
            }
            Msg::SelectSubmission(saved) => {
                if self.sending_request() {
                    return false;
                }
                match self
                    .turn_recovery
                    .select_saved(&self.forget_owner(), &saved)
                {
                    Ok(()) => {
                        self.saved_submissions.clear();
                        self.check_submission(ctx);
                    }
                    Err(error) => self.error = error.message(self.ui_language == "en").into(),
                }
            }
            Msg::CloseForget => self.forget_selection = None,
            Msg::ForgetApplied((owner, impact)) => {
                let current = self.forget_owner();
                if !owner.same_scope(&current) || current.generation < owner.generation {
                    return false;
                }
                self.learning_refresh = self.learning_refresh.wrapping_add(1);
                self.evidence_invalidation = self.evidence_invalidation.wrapping_add(1);
                if self.turn_recovery.reconcile_withdrawal(&current, &impact) {
                    if let Some(nonce) = self.turn_recovery.nonce().map(str::to_owned) {
                        self.recording_draft
                            .retire_submission(&nonce, &mut self.input);
                    }
                    self.recovery_checked_owner = None;
                    ctx.link().send_message(Msg::CheckSubmission);
                }
                let affected = |turn: &str| {
                    impact["turn_ids"]
                        .as_array()
                        .is_some_and(|ids| ids.iter().any(|id| id == turn))
                };
                if self
                    .pending_read
                    .as_ref()
                    .is_some_and(|(_, _, tid)| affected(tid))
                {
                    self.pending_read = None;
                }
                if self
                    .voice_auto_read
                    .as_ref()
                    .is_some_and(|(_, tid)| affected(tid))
                {
                    self.voice_auto_read = None;
                }
                ctx.link().send_message(Msg::FetchState(true));
                ctx.link().send_message(Msg::LoadMemories);
            }
            Msg::CancelEdit => {
                if let Some(id) = self.edit_memory.take() {
                    self.memory_edit_return = Some(id);
                    self.edit_text.clear();
                }
            }
        }
        true
    }
    fn rendered(&mut self, _ctx: &Context<Self>, _first: bool) {
        if let Some(document) = web_sys::window().and_then(|window| window.document()) {
            if let Some(root) = document.document_element() {
                let _ = root.set_attribute(
                    "lang",
                    if self.ui_language == "en" {
                        "en"
                    } else {
                        "zh-CN"
                    },
                );
            }
            document.set_title(if self.ui_language == "en" {
                "AI Tutor · Learning companion"
            } else {
                "AI Tutor · 儿童成长陪伴空间"
            });
        }
        if self.scroll_to_top {
            self.scroll_to_top = false;
            if let Some(window) = web_sys::window() {
                window.scroll_to_with_x_and_y(0.0, 0.0);
            }
        }
        // These explicit navigation requests reveal existing controls only;
        // they do not change drafts, current facts, devices or lesson requests.
        if !focus_waits_for_enabled_control(self.focus_request, !self.busy.is_empty()) {
            if let Some(target) = self.focus_request.take() {
                let reference = match target {
                    FocusTarget::Modules => &self.module_confirmation,
                    FocusTarget::TodayPlan | FocusTarget::Composer => &self.composer_input,
                    FocusTarget::VoiceButton => &self.voice_button,
                    FocusTarget::MemoryEdit => &self.memory_edit_input,
                    FocusTarget::TeacherToggle => &self.teacher_toggle,
                    FocusTarget::HistoricalRecords => &self.historical_records,
                };
                if let Some(node) = reference.cast::<web_sys::HtmlElement>() {
                    if matches!(target, FocusTarget::VoiceButton) {
                        let options = web_sys::FocusOptions::new();
                        options.set_prevent_scroll(true);
                        let _ = node.focus_with_options(&options);
                    } else {
                        node.scroll_into_view();
                        let _ = node.focus();
                    }
                }
            }
        }
        if let Some(id) = self.memory_edit_return.take() {
            if let Some(element) = web_sys::window()
                .and_then(|window| window.document())
                .and_then(|document| document.get_element_by_id(&format!("memory-edit-{id}")))
                .and_then(|element| element.dyn_into::<web_sys::HtmlElement>().ok())
            {
                let _ = element.focus();
            }
        }
        if !matches!(self.view, AppView::Conversation | AppView::Voice) {
            return;
        }
        if self.chat_viewport.history_open()
            || self.comparison_saving()
            || self.activity_transition_pending()
        {
            return;
        }
        if let Some(top) = self.history_scroll.take() {
            if let Some(conversation) = self.conversation.cast::<web_sys::HtmlElement>() {
                conversation.set_scroll_top(top);
            }
        }
        if self.chat_viewport.take_scroll_request() {
            if let Some(conversation) = self.conversation.cast::<web_sys::HtmlElement>() {
                conversation.set_scroll_top(conversation.scroll_height());
            }
        }
        // WholeTutorDisplay owns display evidence for the actual mounted body.
        // Parent rendering alone must never acknowledge unmounted/hidden turns.
    }
    fn destroy(&mut self, ctx: &Context<Self>) {
        self.stop_motion(ctx, MotionCancelReason::Unmounted);
        self.stop_browser_audio();
        self.cancel_question_capture();
        if let Some(binding) = self.recording_draft.active_binding() {
            Self::discard_bound_recording(binding);
        }
        self.guard.borrow_mut().invalidate();
    }
    fn view(&self, ctx: &Context<Self>) -> Html {
        self.render_app(ctx)
    }
}

#[cfg(test)]
mod ui_control_tests {
    use super::*;

    #[test]
    fn navigation_focus_waits_for_enabled_controls() {
        for target in [
            FocusTarget::TodayPlan,
            FocusTarget::Composer,
            FocusTarget::VoiceButton,
            FocusTarget::MemoryEdit,
        ] {
            assert!(focus_waits_for_enabled_control(Some(target), true));
            assert!(!focus_waits_for_enabled_control(Some(target), false));
        }
        for target in [
            FocusTarget::Modules,
            FocusTarget::TeacherToggle,
            FocusTarget::HistoricalRecords,
        ] {
            assert!(!focus_waits_for_enabled_control(Some(target), true));
        }
        assert!(!focus_waits_for_enabled_control(None, true));
    }

    #[test]
    fn stop_controls_remain_available_while_conflicting_mutations_wait() {
        for action in [
            Action::Stop,
            Action::SpeechStop,
            Action::PtzStop,
            Action::Discover,
        ] {
            assert!(action.permitted_while_busy());
        }
        for action in [
            Action::Send,
            Action::Switch("b".into()),
            Action::Create,
            Action::Settings(json!({"language":"en"})),
            Action::UiSettings,
            Action::NewActivity,
            Action::ContinueActivity(HistoricalActivity {
                learner: "l".into(),
                session: "past".into(),
                activity: "past-activity".into(),
                goal: "A past goal".into(),
                title_stale: false,
                created_at: String::new(),
                finished: true,
                continued_from: Value::Null,
            }),
            Action::Finish,
            Action::Modules,
            Action::SaveMemory,
            Action::ConfirmDelete,
            Action::Read("turn".into()),
        ] {
            assert!(!action.permitted_while_busy());
        }
    }
}
