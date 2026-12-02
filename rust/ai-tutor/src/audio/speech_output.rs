//! One speech owner serializes SAPI and CPAL; network tasks never own devices.
use super::{
    pcm_output::{PcmOutput, PcmStats},
    streaming_tts::{SynthesisOutcome, TtsClient},
    *,
};
#[cfg(windows)]
use windows::{
    Win32::{Media::Speech::*, System::Com::*},
    core::PCWSTR,
};
#[cfg(test)]
#[path = "tts_configuration_tests.rs"]
mod configuration_tests;

#[cfg(windows)]
struct ComGuard;
#[cfg(windows)]
impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
// Drop the voice before uninitializing COM on this same speech-owner thread.
#[cfg(windows)]
struct Sapi {
    voice: ISpVoice,
    _com: ComGuard,
}

#[cfg(windows)]
impl Sapi {
    fn new(info: &Arc<Mutex<Value>>) -> Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let com = ComGuard;
            let voice: ISpVoice = CoCreateInstance(&SpVoice, None, CLSCTX_ALL)?;
            // SAPI's SPFEI macro includes both reserved flag bits. Only the two
            // stream lifecycle notifications are queued; neither owns a pointer parameter.
            let interest = (1u64 << SPEI_RESERVED1.0)
                | (1u64 << SPEI_RESERVED2.0)
                | (1u64 << SPEI_START_INPUT_STREAM.0)
                | (1u64 << SPEI_END_INPUT_STREAM.0);
            voice.SetInterest(interest, interest)?;
            let tokens = voice_tokens(None)?;
            let mut count = 0;
            tokens.GetCount(&mut count)?;
            anyhow::ensure!(count > 0, "Windows SAPI尚未安装本地声音");
            let mut names = vec![];
            for index in 0..count {
                let name = tokens.Item(index)?.GetStringValue(PCWSTR::null())?;
                names.push(name.to_string()?);
                CoTaskMemFree(Some(name.0.cast()));
            }
            patch(info, "voices", json!(names));
            Ok(Self { voice, _com: com })
        }
    }
    fn start(
        &self,
        request: &SpeechRequest,
        generation: &AtomicU64,
        closing: &AtomicBool,
    ) -> Result<Option<u32>> {
        unsafe {
            let choices = voice_tokens(Some(if request.language.starts_with("zh") {
                "Language=804"
            } else {
                "Language=409"
            }))?;
            let selected = choices
                .Item(0)
                .map_err(|_| anyhow!("指定语言的本地声音尚未安装"))?;
            self.voice.SetVoice(&selected)?;
            self.voice.SetRate(request.rate)?;
            let wide: Vec<u16> = request
                .text
                .encode_utf16()
                .filter(|v| *v != 0)
                .chain(Some(0))
                .collect();
            if request.expected != generation.load(Ordering::SeqCst)
                || closing.load(Ordering::SeqCst)
            {
                return Ok(None);
            }
            let mut stream = 0;
            self.voice.Speak(
                PCWSTR(wide.as_ptr()),
                (SPF_ASYNC.0 | SPF_IS_NOT_XML.0 | SPF_PURGEBEFORESPEAK.0) as u32,
                Some(&mut stream),
            )?;
            Ok(Some(stream))
        }
    }
    fn progress(&self, stream: u32) -> Result<(Option<&'static str>, bool)> {
        unsafe {
            let mut status = SPVOICESTATUS::default();
            self.voice.GetStatus(&mut status, std::ptr::null_mut())?;
            if status.ulCurrentStream == stream {
                status.hrLastResult.ok()?;
            }
            let speaking = status.ulCurrentStream == stream
                && status.dwRunningState == SPRS_IS_SPEAKING.0 as u32;
            let mut done =
                status.ulLastStreamQueued == stream && status.dwRunningState == SPRS_DONE.0 as u32;
            let mut start = speaking.then_some("sapi_stream_speaking");
            // Short phrases can start and end between two owner polls. Events
            // survive that interval and carry the stream number returned by Speak.
            loop {
                let mut event = SPEVENT::default();
                let mut fetched = 0;
                self.voice.GetEvents(1, &mut event, &mut fetched)?;
                if fetched == 0 {
                    break;
                }
                if event.ulStreamNum != stream {
                    continue;
                }
                let id = event._bitfield & 0xffff;
                if id == SPEI_START_INPUT_STREAM.0 {
                    start = Some("sapi_start_input_stream");
                }
                if id == SPEI_END_INPUT_STREAM.0 {
                    done = true;
                }
            }
            Ok((start, done))
        }
    }
    fn stop(&self) -> Result<()> {
        unsafe {
            self.voice
                .Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None)?;
        }
        Ok(())
    }
}
#[cfg(windows)]
unsafe fn voice_tokens(filter: Option<&str>) -> Result<IEnumSpObjectTokens> {
    unsafe {
        let category: ISpObjectTokenCategory =
            CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)?;
        category.SetId(SPCAT_VOICES, false)?;
        let filter = filter.map(|v| v.encode_utf16().chain(Some(0)).collect::<Vec<_>>());
        Ok(category.EnumTokens(
            filter
                .as_ref()
                .map(|v| PCWSTR(v.as_ptr()))
                .unwrap_or(PCWSTR::null()),
            PCWSTR::null(),
        )?)
    }
}
// No instance exists on other platforms. The shared command loop can still
// configure PCM, cancel speech and report a failed SAPI fallback normally.
#[cfg(not(windows))]
enum Sapi {}

#[cfg(not(windows))]
impl Sapi {
    fn new(_: &Arc<Mutex<Value>>) -> Result<Self> {
        bail!("Windows SAPI声音不可用")
    }
    fn start(&self, _: &SpeechRequest, _: &AtomicU64, _: &AtomicBool) -> Result<Option<u32>> {
        match *self {}
    }
    fn progress(&self, _: u32) -> Result<(Option<&'static str>, bool)> {
        match *self {}
    }
    fn stop(&self) -> Result<()> {
        match *self {}
    }
}

struct AbortTask(tokio::task::JoinHandle<()>);
impl Drop for AbortTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct PcmActive {
    engine_kind: &'static str,
    output: PcmOutput,
    packets: tokio::sync::mpsc::Receiver<Vec<i16>>,
    completion: oneshot::Receiver<std::result::Result<SynthesisOutcome, String>>,
    _task: AbortTask,
    pending: Option<Vec<i16>>,
    provider_metrics: Option<Value>,
    input_closed: bool,
    last_packet: Instant,
}
impl PcmActive {
    fn pump(&mut self) -> Result<()> {
        if self.output.failed() {
            bail!("PCM播放设备发生错误")
        }
        if self.provider_metrics.is_none() {
            match self.completion.try_recv() {
                Ok(Ok(SynthesisOutcome::Completed(metrics))) => {
                    self.provider_metrics = Some(metrics)
                }
                Ok(Ok(SynthesisOutcome::Cancelled)) => bail!("PCM合成已取消"),
                Ok(Err(error)) => bail!(error),
                Err(oneshot::error::TryRecvError::Closed) => bail!("PCM合成任务已关闭"),
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
        }
        loop {
            if self.pending.is_none() {
                match self.packets.try_recv() {
                    Ok(packet) => self.pending = Some(packet),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        self.input_closed = true;
                        break;
                    }
                }
            }
            if !self.output.push(self.pending.as_ref().unwrap())? {
                break;
            }
            self.last_packet = Instant::now();
            self.pending = None;
        }
        if self.input_closed && self.provider_metrics.is_some() && self.pending.is_none() {
            self.output.finish_input()
        }
        Ok(())
    }
}
enum Engine {
    Sapi { stream: u32, observed_start: bool },
    Pcm(PcmActive),
}
struct Active {
    request: SpeechRequest,
    engine: Engine,
    began: Instant,
}

// Only the speech-owner thread publishes these facts; the epoch and playback ID
// also identify the final retired engine after an async observer is cancelled.
fn update_playback(
    info: &Arc<Mutex<Value>>,
    request: &SpeechRequest,
    update: impl FnOnce(&mut Value),
) {
    let mut info = info.lock().unwrap();
    let facts = &mut info["playback_facts"];
    if facts["playback_id"] == request.playback_id && facts["epoch"] == request.expected {
        update(facts);
    }
}

fn pcm_progress(
    info: &Arc<Mutex<Value>>,
    request: &mut SpeechRequest,
    pcm: &PcmActive,
    stats: &PcmStats,
) {
    update_playback(info, request, |facts| {
        facts["synthesized"] = json!(pcm.provider_metrics.is_some());
        facts["playable"] = json!(stats.source_has_signal);
        if stats.callback_signal_frames > 0 {
            facts["started"] = json!(true);
            facts["start_observation"] = json!("nonzero_device_callback_frame");
        }
    });
    if stats.callback_signal_frames > 0 {
        start_receipt(request, pcm.engine_kind, "first_callback_submission");
    }
}

fn retired(
    info: &Arc<Mutex<Value>>,
    request: &SpeechRequest,
    completed: bool,
    engine: &str,
    stats: &PcmStats,
) {
    update_playback(info, request, |facts| {
        facts["completed"] = json!(completed);
        facts["interrupted"] = json!(!completed);
        facts["engine_retired"] = json!(true);
        facts["engine_kind"] = json!(engine);
        facts["tail_callback_observed"] = json!(stats.tail_callback_observed);
        facts["predicted_output_drained"] = json!(stats.predicted_output_drained);
    });
}

fn start_receipt(request: &mut SpeechRequest, engine_kind: &'static str, milestone: &'static str) {
    if let Some(started) = request.started.take() {
        let _ = started.send(SpeechStarted {
            playback_id: request.playback_id.clone(),
            epoch: request.expected,
            engine_kind,
            milestone,
        });
    }
}
fn finish_request(
    request: SpeechRequest,
    state: SpeechEnd,
    engine_kind: &'static str,
    stats: PcmStats,
    reason: Option<String>,
) {
    let _ = request.response.send(Ok(SpeechOutcome {
        playback_id: request.playback_id,
        epoch: request.expected,
        state,
        engine_kind,
        callback_submitted_frames: stats.callback_submitted_frames,
        predicted_output_drained: state == SpeechEnd::Completed && stats.predicted_output_drained,
        speaker_output_measured: false,
        reason,
    }));
}
fn finish_active(
    mut active: Active,
    completed: bool,
    reason: Option<String>,
    sapi: Option<&Sapi>,
    info: &Arc<Mutex<Value>>,
) -> Result<()> {
    let (engine, stats) = match active.engine {
        Engine::Pcm(mut pcm) => {
            let stats = pcm.output.stop();
            pcm_progress(info, &mut active.request, &pcm, &stats);
            patch(info, "pcm_playback", json!(stats));
            (pcm.engine_kind, stats)
        }
        Engine::Sapi { .. } => {
            if !completed {
                if let Some(sapi) = sapi {
                    sapi.stop()?;
                }
            }
            ("sapi", PcmStats::default())
        }
    };
    retired(info, &active.request, completed, engine, &stats);
    patch(info, "speech_ms", json!(active.began.elapsed().as_millis()));
    patch(info, "state", json!("idle"));
    finish_request(
        active.request,
        if completed {
            SpeechEnd::Completed
        } else {
            SpeechEnd::Interrupted
        },
        engine,
        stats,
        reason,
    );
    Ok(())
}
fn fallback_allowed(submitted: u64, expected: u64, current: u64, closing: bool) -> bool {
    submitted == 0 && expected == current && !closing
}
fn stop_targets_active(stop_epoch: u64, active_epoch: u64, current_epoch: u64) -> bool {
    stop_epoch == current_epoch && active_epoch != stop_epoch
}
pub(super) fn configure_tts_slot(
    client: &mut Option<PcmVoice>,
    request: TtsConfigurationRequest,
    current_epoch: u64,
    busy: bool,
    closing: bool,
) -> Option<TtsConfigurationReceipt> {
    // A timed-out/cancelled installer must not change a client later in the queue.
    if request.response.is_closed() {
        return None;
    }
    // Cancellation cannot return between this token check and the client swap.
    // The marker lets a later cancellation distinguish an already committed install.
    let mut committed = request
        .preparation
        .as_ref()
        .map(|token| token.committed.lock().unwrap());
    let reason = if closing {
        "closing"
    } else if request
        .preparation
        .as_ref()
        .is_some_and(|token| token.epoch.load(Ordering::SeqCst) != token.expected)
    {
        "preparation_cancelled"
    } else if request.expected != current_epoch {
        "stale_epoch"
    } else if busy {
        "busy"
    } else if request.client.is_some() {
        "installed"
    } else {
        "disabled"
    };
    let applied = matches!(reason, "installed" | "disabled");
    if applied {
        *client = request.client;
        if let (Some(token), Some(committed)) = (&request.preparation, committed.as_mut()) {
            **committed = Some(token.expected);
        }
    }
    drop(committed);
    let receipt = TtsConfigurationReceipt {
        applied,
        reason,
        epoch: current_epoch,
        engine_kind: client.as_ref().map(|c| c.engine_kind()),
    };
    let _ = request.response.send(Ok(receipt.clone()));
    Some(receipt)
}
fn start_sapi(
    request: SpeechRequest,
    sapi: Option<&Sapi>,
    info: &Arc<Mutex<Value>>,
    generation: &AtomicU64,
    closing: &AtomicBool,
) -> Option<Active> {
    let result = sapi
        .ok_or_else(|| anyhow!("当前没有可用的朗读声音，请查看本地语音状态。"))
        .and_then(|sapi| sapi.start(&request, generation, closing));
    match result {
        Ok(Some(stream)) => {
            patch(info, "tts_provider", json!("Windows SAPI / Rust COM"));
            patch(info, "state", json!("synthesizing"));
            update_playback(info, &request, |facts| facts["engine_kind"] = json!("sapi"));
            Some(Active {
                request,
                engine: Engine::Sapi {
                    stream,
                    observed_start: false,
                },
                began: Instant::now(),
            })
        }
        Ok(None) => {
            retired(info, &request, false, "none", &PcmStats::default());
            finish_request(
                request,
                SpeechEnd::Interrupted,
                "none",
                PcmStats::default(),
                Some("stale_before_sapi_start".into()),
            );
            patch(info, "state", json!("idle"));
            None
        }
        Err(error) => {
            retired(info, &request, false, if sapi.is_some() { "sapi" } else { "none" }, &PcmStats::default());
            patch(info, "error", json!(error.to_string()));
            patch(info, "state", json!("idle"));
            let _ = request.response.send(Err(error.to_string()));
            None
        }
    }
}

pub(super) fn run(
    root: PathBuf,
    runtime: Option<tokio::runtime::Handle>,
    receiver: mpsc::Receiver<SpeechCommand>,
    info: Arc<Mutex<Value>>,
    generation: Arc<AtomicU64>,
    closing: Arc<AtomicBool>,
    defer_initial_tts: bool,
    reference: Option<Arc<render_reference::RenderReference>>,
    omni: Option<crate::audio::OmniReader>,
) -> Result<()> {
    // Missing SAPI/voices must not prevent an explicitly configured PCM backend.
    let allow_sapi = crate::local_speech::LocalSpeechPolicy::load(&root)
        .is_ok_and(|policy| !policy.disable_sapi);
    let sapi = if allow_sapi { Sapi::new(&info).ok() } else { None };
    patch(&info, "sapi_allowed", json!(allow_sapi));
    patch(&info, "sapi_available", json!(sapi.is_some()));
    if sapi.is_none() {
        patch(&info, "tts_provider", json!("unavailable"));
    }
    let descriptor = root.join("runtime/tts-service.json");
    let mut client = if !defer_initial_tts && descriptor.exists() {
        match TtsClient::from_descriptor(&descriptor) {
            Ok(client) => Some(PcmVoice::Streaming(Arc::new(client))),
            Err(error) => {
                patch(&info, "tts_fallback_reason", json!(error.to_string()));
                None
            }
        }
    } else {
        omni.map(PcmVoice::Omni)
    };
    patch(
        &info,
        "tts_configured_engine",
        json!(client.as_ref().map(|c| c.engine_kind())),
    );
    let mut active: Option<Active> = None;
    loop {
        if closing.load(Ordering::SeqCst) {
            if let Some(old) = active.take() {
                finish_active(old, false, Some("closed".into()), sapi.as_ref(), &info)?;
            }
            break;
        }
        if active.as_ref().is_some_and(|a| {
            a.request.expected != generation.load(Ordering::SeqCst)
                || match &a.engine {
                    Engine::Pcm(pcm) if pcm.engine_kind == "omni_pcm" => pcm.last_packet.elapsed(),
                    _ => a.began.elapsed(),
                } > Duration::from_secs(90)
        }) {
            finish_active(
                active.take().unwrap(),
                false,
                Some("cancelled_or_timed_out".into()),
                sapi.as_ref(),
                &info,
            )?;
        }
        let mut failed = None;
        let mut completed = false;
        if let Some(current) = active.as_mut() {
            match &mut current.engine {
                Engine::Sapi {
                    stream,
                    observed_start,
                } => match sapi.as_ref().unwrap().progress(*stream) {
                    Ok((start, done)) => {
                        if let Some(observation) = start.filter(|_| !*observed_start) {
                            *observed_start = true;
                            update_playback(&info, &current.request, |facts| {
                                facts["playable"] = json!(true);
                                facts["started"] = json!(true);
                                facts["start_observation"] = json!(observation);
                            });
                            // Frozen v1 storage token; emit only on observation of this stream running.
                            start_receipt(&mut current.request, "sapi", "sapi_speak_accepted");
                            patch(&info, "state", json!("speaking"));
                        }
                        if done {
                            if *observed_start {
                                completed = true;
                            } else {
                                failed = Some("sapi_ended_without_observed_start".into());
                            }
                        }
                    }
                    Err(error) => failed = Some(error.to_string()),
                },
                Engine::Pcm(pcm) => {
                    if let Err(error) = pcm.pump() {
                        failed = Some(error.to_string())
                    }
                    let stats = pcm.output.stats();
                    pcm_progress(&info, &mut current.request, pcm, &stats);
                    if stats.callback_signal_frames > 0 {
                        patch(&info, "state", json!("speaking"));
                    }
                    if let Some(metrics) = &pcm.provider_metrics {
                        patch(&info, "tts_transport", metrics.clone())
                    }
                    if failed.is_none() && pcm.output.drained() {
                        if stats.callback_signal_frames > 0 {
                            completed = true;
                        } else {
                            failed = Some("pcm_no_nonzero_device_frame".into());
                        }
                    }
                }
            }
        }
        if let Some(error) = failed {
            let mut old = active.take().unwrap();
            match old.engine {
                Engine::Pcm(mut pcm) => {
                    // Stop/join first. Checking zero before quiescing would race
                    // the callback and could replay already submitted audio.
                    let stats = pcm.output.stop();
                    let engine_kind = pcm.engine_kind;
                    pcm_progress(&info, &mut old.request, &pcm, &stats);
                    drop(pcm);
                    patch(&info, "pcm_playback", json!(stats));
                    if sapi.is_some() && fallback_allowed(
                        stats.callback_submitted_frames,
                        old.request.expected,
                        generation.load(Ordering::SeqCst),
                        closing.load(Ordering::SeqCst),
                    ) {
                        patch(&info, "tts_fallback_reason", json!(error));
                        if let Some(reference) = &reference {
                            reference.mark_unavailable();
                        }
                        active =
                            start_sapi(old.request, sapi.as_ref(), &info, &generation, &closing);
                    } else {
                        let request = old.request;
                        retired(&info, &request, false, engine_kind, &stats);
                        patch(&info, "state", json!("idle"));
                        patch(&info, "error", json!(error));
                        finish_request(
                            request,
                            SpeechEnd::Interrupted,
                            engine_kind,
                            stats,
                            Some("pcm_failed_after_submission_or_cancelled".into()),
                        );
                    }
                }
                engine @ Engine::Sapi { .. } => finish_active(
                    Active {
                        request: old.request,
                        engine,
                        began: old.began,
                    },
                    false,
                    Some(error),
                    sapi.as_ref(),
                    &info,
                )?,
            }
        } else if completed {
            let done = active.take().unwrap();
            let valid = done.request.expected == generation.load(Ordering::SeqCst)
                && !closing.load(Ordering::SeqCst);
            finish_active(
                done,
                valid,
                (!valid).then(|| "cancelled_before_completion".into()),
                sapi.as_ref(),
                &info,
            )?;
        }
        match receiver.recv_timeout(Duration::from_millis(20)) {
            Ok(SpeechCommand::Speak(request)) => {
                if request.expected != generation.load(Ordering::SeqCst)
                    || closing.load(Ordering::SeqCst)
                {
                    finish_request(
                        request,
                        SpeechEnd::Interrupted,
                        "none",
                        PcmStats::default(),
                        Some("stale_request".into()),
                    );
                    continue;
                }
                if let Some(old) = active.take() {
                    finish_active(old, false, Some("replaced".into()), sapi.as_ref(), &info)?;
                }
                {
                    let mut status = info.lock().unwrap();
                    status["playback_facts"] = json!({"contract_version":"speech_output_v1",
                        "playback_id":request.playback_id,"epoch":request.expected,"queued":true,
                        "synthesized":false,"playable":false,"started":false,"completed":false,
                        "interrupted":false,"engine_retired":false,"tail_callback_observed":false,
                        "predicted_output_drained":false,"speaker_output_measured":false});
                    status["playback_id"] = json!(request.playback_id);
                    status["playback_epoch"] = json!(request.expected);
                    status["tts_transport"] = Value::Null;
                    status["pcm_playback"] = Value::Null;
                    status["error"] = Value::Null;
                }
                if client.as_ref().is_some_and(|voice| voice.supports(&request.text, request.rate)) {
                    if let (Some(voice), Some(runtime)) = (client.clone(), &runtime) {
                        match PcmOutput::open(
                            generation.clone(),
                            request.expected,
                            closing.clone(),
                            reference.clone(),
                        ) {
                            Ok(output) => {
                                let (send, packets) = tokio::sync::mpsc::channel(6);
                                let (done, completion) = oneshot::channel();
                                let engine_kind = voice.engine_kind();
                                let provider_name = voice.provider_name();
                                let epoch = generation.clone();
                                let expected = request.expected;
                                let text = request.text.clone();
                                let language = request.language.clone();
                                let rate = request.rate;
                                let task = runtime.spawn(async move {
                                    let result = voice
                                        .synthesize(
                                            &text, &language, rate, epoch, expected, send,
                                        )
                                        .await
                                        .map_err(|e| e.to_string());
                                    let _ = done.send(result);
                                });
                                patch(
                                    &info,
                                    "tts_provider",
                                    json!(format!("{provider_name} / Rust CPAL")),
                                );
                                patch(&info, "tts_fallback_reason", Value::Null);
                                patch(&info, "state", json!("synthesizing"));
                                active = Some(Active {
                                    request,
                                    engine: Engine::Pcm(PcmActive {
                                        engine_kind,
                                        output,
                                        packets,
                                        completion,
                                        _task: AbortTask(task),
                                        pending: None,
                                        provider_metrics: None,
                                        input_closed: false,
                                        last_packet: Instant::now(),
                                    }),
                                    began: Instant::now(),
                                });
                                continue;
                            }
                            Err(error) => {
                                patch(&info, "tts_fallback_reason", json!(error.to_string()))
                            }
                        }
                    }
                } else if client.is_some() {
                    patch(
                        &info,
                        "tts_fallback_reason",
                        json!(if request.rate != 0 {
                            "speed_requires_sapi"
                        } else {
                            "segment_exceeds_local_pcm_bound"
                        }),
                    );
                }
                // Stop may race device initialization. Recheck before starting fallback.
                if request.expected == generation.load(Ordering::SeqCst)
                    && !closing.load(Ordering::SeqCst)
                {
                    if let Some(reference) = &reference {
                        reference.mark_unavailable();
                    }
                    active = start_sapi(request, sapi.as_ref(), &info, &generation, &closing)
                } else {
                    retired(&info, &request, false, "none", &PcmStats::default());
                    finish_request(
                        request,
                        SpeechEnd::Interrupted,
                        "none",
                        PcmStats::default(),
                        Some("stale_before_start".into()),
                    )
                }
            }
            Ok(SpeechCommand::Stop(stop_epoch, response)) => {
                if active.as_ref().is_some_and(|a| {
                    stop_targets_active(
                        stop_epoch,
                        a.request.expected,
                        generation.load(Ordering::SeqCst),
                    )
                }) {
                    finish_active(
                        active.take().unwrap(),
                        false,
                        Some("stopped".into()),
                        sapi.as_ref(),
                        &info,
                    )?;
                }
                let _ = response.send(Ok(()));
            }
            Ok(SpeechCommand::ConfigureTts(request)) => {
                if let Some(receipt) = configure_tts_slot(
                    &mut client,
                    request,
                    generation.load(Ordering::SeqCst),
                    active.is_some(),
                    closing.load(Ordering::SeqCst),
                ) {
                    if receipt.applied {
                        patch(&info, "tts_configured_engine", json!(receipt.engine_kind));
                    }
                }
            }
            Ok(SpeechCommand::Quit) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(old) = active.take() {
                    finish_active(old, false, Some("closed".into()), sapi.as_ref(), &info)?;
                }
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disabled_system_voice_never_starts_while_neural_voice_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("runtime")).unwrap();
        std::fs::write(dir.path().join("runtime/local-speech-policy.json"),
            br#"{"protocol_version":1,"mode":"managed","warmup":"synthetic_bilingual","managed":{"engine":"qwen","distribution":"Ubuntu"},"disable_sapi":true}"#).unwrap();
        let info = Arc::new(Mutex::new(json!({})));
        let (send, receiver) = mpsc::sync_channel(2);
        let (response, outcome) = oneshot::channel();
        let (started, receipt) = oneshot::channel();
        send.send(SpeechCommand::Speak(SpeechRequest {
            playback_id: "synthetic".into(),
            text: "fixture".into(),
            language: "en".into(),
            expected: 1,
            rate: 0,
            started: Some(started),
            response,
        }))
        .unwrap();
        send.send(SpeechCommand::Quit).unwrap();
        run(
            dir.path().into(),
            None,
            receiver,
            info.clone(),
            Arc::new(AtomicU64::new(1)),
            Arc::new(AtomicBool::new(false)),
            true,
            None,
            None,
        )
        .unwrap();
        assert!(outcome.blocking_recv().unwrap().is_err());
        assert!(receipt.blocking_recv().is_err());
        let status = info.lock().unwrap();
        assert_eq!(status["state"], "idle");
        assert_eq!(status["sapi_available"], false);
        assert_eq!(status["sapi_allowed"], false);
        assert_eq!(status["tts_provider"], "unavailable");
    }

    #[test]
    fn delayed_stop_never_purges_a_new_request_in_the_new_epoch() {
        assert!(stop_targets_active(2, 1, 2));
        assert!(!stop_targets_active(2, 2, 2));
        assert!(!stop_targets_active(2, 3, 3));
        assert!(!stop_targets_active(2, 1, 3));
    }
    #[test]
    fn new_speak_queued_before_an_old_stop_survives_the_command_reordering() {
        let (send, receive) = mpsc::sync_channel(2);
        let (response, _) = oneshot::channel();
        send.send(SpeechCommand::Speak(SpeechRequest {
            playback_id: "new".into(),
            text: "synthetic".into(),
            language: "en".into(),
            rate: 0,
            expected: 2,
            started: None,
            response,
        }))
        .unwrap();
        let (response, _) = oneshot::channel();
        send.send(SpeechCommand::Stop(2, response)).unwrap();
        let mut active_epoch = None;
        while let Ok(command) = receive.try_recv() {
            match command {
                SpeechCommand::Speak(request) => active_epoch = Some(request.expected),
                SpeechCommand::Stop(stop, _) => {
                    if active_epoch.is_some_and(|active| stop_targets_active(stop, active, 2)) {
                        active_epoch = None
                    }
                }
                SpeechCommand::Quit | SpeechCommand::ConfigureTts(_) => unreachable!(),
            }
        }
        assert_eq!(active_epoch, Some(2));
    }
    #[test]
    fn partial_or_silent_pcm_submission_and_cancellation_forbid_whole_text_fallback() {
        assert!(fallback_allowed(0, 2, 2, false));
        assert!(!fallback_allowed(1, 2, 2, false));
        assert!(!fallback_allowed(480, 2, 2, false));
        assert!(!fallback_allowed(0, 2, 3, false));
        assert!(!fallback_allowed(0, 2, 2, true));
    }
    #[tokio::test]
    async fn actual_start_receipt_is_once_and_distinguishes_submission_from_sapi_acceptance() {
        let (started, receive) = oneshot::channel();
        let (response, _) = oneshot::channel();
        let mut request = SpeechRequest {
            playback_id: "synthetic".into(),
            text: "fixture".into(),
            language: "en".into(),
            rate: 0,
            expected: 4,
            started: Some(started),
            response,
        };
        start_receipt(&mut request, "qwen_pcm", "first_callback_submission");
        start_receipt(&mut request, "sapi", "sapi_speak_accepted");
        let receipt = receive.await.unwrap();
        assert_eq!(receipt.epoch, 4);
        assert_eq!(receipt.engine_kind, "qwen_pcm");
        assert_eq!(receipt.milestone, "first_callback_submission");
    }
}
