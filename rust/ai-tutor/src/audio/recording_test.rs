//! Deterministic fake owner: no microphone, output device, or recognition model.
use super::*;

pub(crate) struct TestRecordingOwner {
    capture: mpsc::Receiver<CaptureCommand>,
    speech: mpsc::Receiver<SpeechCommand>,
    info: Arc<Mutex<Value>>,
    pub starts: usize,
    pub stops: usize,
    pub discards: usize,
    pub hold_stop: bool,
    pub samples: Vec<f32>,
    browser_pcm: bool,
    stream: Option<streaming_asr::CaptureStream>,
    pending_stop: Option<Response<Captured>>,
}
impl TestRecordingOwner {
    pub(crate) fn enable_browser_pcm(&mut self) {
        self.browser_pcm = true;
        self.samples = vec![0.2; 8000];
    }

    pub(crate) fn pump(&mut self) {
        for command in self.speech.try_iter() {
            match command {
                SpeechCommand::Stop(_, reply) => {
                    let _ = reply.send(Ok(()));
                }
                SpeechCommand::Quit => {}
                _ => panic!("recording fixture must never synthesize or configure speech"),
            }
        }
        for command in self.capture.try_iter() {
            match command {
                CaptureCommand::Start(device, mode, token, streaming, reply) => {
                    if self.browser_pcm {
                        assert!(self.stream.is_none() && streaming.is_some());
                        self.stream = streaming;
                    } else {
                        assert!(streaming.is_none(), "fixture must not call an ASR service");
                    }
                    let InputSelection::Legacy(device) = device else {
                        panic!("fake owner has no native devices")
                    };
                    assert_eq!(mode, EndpointMode::Manual);
                    self.starts += 1;
                    patch(&self.info, "recording", json!(true));
                    let _ = reply.send(Ok(json!({"device_id":device.unwrap_or(0),
                        "sample_rate":16000,"recording_generation":token,"endpoint_mode":mode})));
                }
                CaptureCommand::Stop(_, reply) => {
                    self.stops += 1;
                    patch(&self.info, "recording", json!(false));
                    if self.hold_stop {
                        assert!(self.pending_stop.replace(reply).is_none());
                    } else {
                        let _ = reply.send(Ok(Captured {
                            samples: self.samples.clone(),
                            rate: 16000,
                            streaming: self
                                .stream
                                .take()
                                .map(|stream| stream.finish(&self.samples, 16000)),
                            input_binding: None,
                            endpoint_receipt: None,
                        }));
                    }
                }
                CaptureCommand::Discard(_) => {
                    self.stream.take();
                    self.discards += 1;
                    patch(&self.info, "recording", json!(false));
                }
                CaptureCommand::Monitor(..)
                | CaptureCommand::RenewMonitor(..)
                | CaptureCommand::PromoteMonitor(..)
                | CaptureCommand::StopMonitor(..) => {
                    panic!("half-duplex fixture does not enable barge-in")
                }
                CaptureCommand::Devices(reply) if self.browser_pcm => {
                    let _ = reply.send(Ok(json!([{"index":0,"name":"Synthetic manual input"}])));
                }
                CaptureCommand::Devices(_) => panic!("fixture must not enumerate devices"),
                CaptureCommand::Quit => {}
            }
        }
    }
    pub(crate) fn release_stop(&mut self) {
        self.pending_stop
            .take()
            .expect("a stopped capture is waiting")
            .send(Ok(Captured {
                samples: self.samples.clone(),
                rate: 16000,
                streaming: None,
                input_binding: None,
                endpoint_receipt: None,
            }))
            .ok();
    }
}
impl AudioService {
    pub(crate) fn recording_test_channel(root: PathBuf) -> (Self, TestRecordingOwner) {
        let (mut audio, speech) = Self::configuration_test_channel(0);
        let (send, receive) = mpsc::sync_channel(AUDIO_QUEUE_CAPACITY);
        audio.root = root;
        audio.capture = send;
        patch(&audio.info, "recording", json!(false));
        let owner = TestRecordingOwner {
            capture: receive,
            speech: speech.0,
            info: audio.info.clone(),
            starts: 0,
            stops: 0,
            discards: 0,
            hold_stop: false,
            samples: vec![],
            browser_pcm: false,
            stream: None,
            pending_stop: None,
        };
        (audio, owner)
    }
}

#[tokio::test]
#[ignore = "requires a pinned Whisper model and a synthetic 16 kHz mono PCM fixture"]
async fn synthetic_neural_voice_through_recording_and_real_whisper() -> Result<()> {
    whisper_rs::install_logging_hooks();
    let root = PathBuf::from(std::env::var("AI_TUTOR_TRIAL_MODEL_ROOT")?);
    let file = PathBuf::from(std::env::var("AI_TUTOR_TRIAL_PCM16")?);
    let language = std::env::var("AI_TUTOR_TRIAL_LANGUAGE")?;
    anyhow::ensure!(matches!(language.as_str(), "zh" | "en"));
    let size = file.metadata()?.len();
    anyhow::ensure!(size % 2 == 0 && (16_000..=640_000).contains(&size));
    let bytes = std::fs::read(file)?;
    let (service, mut owner) = AudioService::recording_test_channel(root);
    owner.samples = bytes.chunks_exact(2).map(|p| i16::from_le_bytes([p[0],p[1]]) as f32 / 32768.0).collect();
    let task = async {
        service.start_recording(None).await?;
        service.stop_recording(&language).await
    };
    tokio::pin!(task);
    let result = tokio::time::timeout(Duration::from_secs(90), async {
        loop {
            tokio::select! {
                value = &mut task => return value,
                _ = tokio::time::sleep(Duration::from_millis(3)) => owner.pump(),
            }
        }
    }).await??;
    anyhow::ensure!(result["requires_confirmation"] == true && result["text"].as_str().is_some_and(|t| !t.is_empty()));
    anyhow::ensure!(owner.starts == 1 && owner.stops == 1);
    println!("synthetic_whisper_result={result}");
    Ok(())
}
