use super::streaming_tts::{PACKET_SAMPLES, SynthesisOutcome, TtsClient, wait_cancelled};
use anyhow::{Result, anyhow};
use futures_util::future::BoxFuture;
use serde_json::json;
use std::sync::{Arc, atomic::AtomicU64};
use tokio::sync::mpsc;

/// The teaching owner supplies the authenticated connection to its own process.
pub(crate) type OmniReader =
    Arc<dyn Fn(String) -> BoxFuture<'static, Result<Vec<u8>>> + Send + Sync>;

#[derive(Clone)]
pub(super) enum PcmVoice {
    Streaming(Arc<TtsClient>),
    Omni(OmniReader),
}
impl PcmVoice {
    pub(super) fn engine_kind(&self) -> &'static str {
        match self {
            Self::Streaming(c) => c.engine_kind(),
            Self::Omni(_) => "omni_pcm",
        }
    }
    pub(super) fn provider_name(&self) -> &'static str {
        match self {
            Self::Streaming(c) => c.provider_name(),
            Self::Omni(_) => "Qwen2.5-Omni local speech",
        }
    }
    pub(super) async fn synthesize(
        &self,
        text: &str,
        language: &str,
        epoch: Arc<AtomicU64>,
        expected: u64,
        packets: mpsc::Sender<Vec<i16>>,
    ) -> Result<SynthesisOutcome> {
        match self {
            Self::Streaming(c) => {
                c.synthesize(text, language, "normal", epoch, expected, packets)
                    .await
            }
            Self::Omni(read) => {
                let produce = async {
                    let wav = read(text.to_owned()).await?;
                    let pcm = super::wav_pcm::samples(&wav).map_err(anyhow::Error::msg)?;
                    for chunk in pcm.chunks(PACKET_SAMPLES * 2) {
                        let samples = chunk
                            .chunks_exact(2)
                            .map(|v| i16::from_le_bytes([v[0], v[1]]))
                            .collect();
                        packets
                            .send(samples)
                            .await
                            .map_err(|_| anyhow!("omni_speech_consumer_closed"))?;
                    }
                    Ok(SynthesisOutcome::Completed(
                        json!({"model":"qwen2_5_omni","sample_rate":24000,
                        "pcm_bytes":pcm.len(),"validation":"verbatim_text","speaker_output_measured":false}),
                    ))
                };
                tokio::select! {
                    biased;
                    _ = wait_cancelled(&epoch, expected) => Ok(SynthesisOutcome::Cancelled),
                    result = produce => result,
                }
            }
        }
    }
}
