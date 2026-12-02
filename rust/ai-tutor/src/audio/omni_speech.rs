use super::streaming_tts::{PACKET_SAMPLES, SynthesisOutcome, TtsClient, wait_cancelled};
use anyhow::{Result, anyhow, bail};
use futures_util::future::BoxFuture;
use serde_json::json;
use std::sync::{Arc, atomic::AtomicU64};
use tokio::sync::mpsc;

/// The teaching owner supplies the authenticated connection to its own process.
pub(crate) type OmniReader =
    Arc<dyn Fn(String, f32) -> BoxFuture<'static, Result<Vec<u8>>> + Send + Sync>;

/// Preserve the exact text while keeping each local synthesis request bounded.
pub(crate) fn bounded_speech_chunks(text: &str) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut remaining = text;
    while !remaining.is_empty() {
        let mut end = 0;
        let mut preferred = None;
        for (at, character) in remaining
            .char_indices()
            .take(crate::kimi::tutor_segments::MAX_SEGMENT_CHARS)
        {
            end = at + character.len_utf8();
            if character.is_whitespace()
                || matches!(
                    character,
                    '.' | ','
                        | '!'
                        | '?'
                        | ';'
                        | ':'
                        | '\u{2026}'
                        | '。'
                        | '，'
                        | '！'
                        | '？'
                        | '；'
                        | '：'
                        | '、'
                )
            {
                preferred = Some(end);
            }
        }
        let split = if end == remaining.len() {
            end
        } else {
            preferred.unwrap_or(end)
        };
        pieces.push(remaining[..split].to_owned());
        remaining = &remaining[split..];
    }
    pieces
}

#[derive(Clone)]
pub(super) enum PcmVoice {
    Streaming(Arc<TtsClient>),
    Omni(OmniReader),
}
impl PcmVoice {
    pub(super) fn supports(&self, text: &str, rate: i32) -> bool {
        use crate::kimi::tutor_segments::{MAX_REPLY_CHARS, MAX_SEGMENT_CHARS};
        let characters = text.chars().count();
        match self {
            Self::Omni(_) => {
                matches!(rate, -2 | 0 | 2) && (1..=MAX_REPLY_CHARS).contains(&characters)
            }
            Self::Streaming(_) => rate == 0 && characters <= MAX_SEGMENT_CHARS,
        }
    }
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
        rate: i32,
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
                let speed = match rate {
                    -2 => 0.85,
                    0 => 1.0,
                    2 => 1.2,
                    _ => bail!("omni_speech_speed_invalid"),
                };
                let produce = async {
                    let mut chunks = bounded_speech_chunks(text)
                        .into_iter()
                        .filter(|s| !s.trim().is_empty());
                    let first = chunks.next().ok_or_else(|| anyhow!("omni_speech_empty"))?;
                    let mut wav = read(first, speed).await?;
                    let mut bytes = 0;
                    let mut count = 0;
                    loop {
                        let pcm = super::wav_pcm::samples(&wav).map_err(anyhow::Error::msg)?;
                        bytes += pcm.len();
                        count += 1;
                        if let Some(next) = chunks.next() {
                            // The current, verified waveform can already reach the device
                            // while the owner synthesizes the next part of this same read.
                            let (_, next_wav) =
                                tokio::try_join!(send_pcm(pcm, &packets), read(next, speed))?;
                            wav = next_wav;
                        } else {
                            send_pcm(pcm, &packets).await?;
                            break;
                        }
                    }
                    Ok(SynthesisOutcome::Completed(
                        json!({"model":"qwen2_5_omni","sample_rate":24000,
                        "pcm_bytes":bytes,"synthesis_parts":count,"speed":speed,"validation":"verbatim_text","speaker_output_measured":false}),
                    ))
                };
                tokio::select! {
                    biased;
                    _ = wait_cancelled(&epoch, expected) => Ok(SynthesisOutcome::Cancelled),
                    _ = packets.closed() => Ok(SynthesisOutcome::Cancelled),
                    result = produce => result,
                }
            }
        }
    }
}

async fn send_pcm(pcm: &[u8], packets: &mpsc::Sender<Vec<i16>>) -> Result<()> {
    for bytes in pcm.chunks(PACKET_SAMPLES * 2) {
        let frames = bytes
            .chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect();
        packets
            .send(frames)
            .await
            .map_err(|_| anyhow!("omni_speech_consumer_closed"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Mutex, atomic::Ordering};
    use tokio::time::{Duration, timeout};

    fn wav(value: i16) -> Vec<u8> {
        let data = value.to_le_bytes().repeat(PACKET_SAMPLES * 4);
        let mut bytes = b"RIFF".to_vec();
        bytes.extend((data.len() as u32 + 36).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend([1, 0, 1, 0]);
        bytes.extend(24000u32.to_le_bytes());
        bytes.extend(48000u32.to_le_bytes());
        bytes.extend([2, 0, 16, 0]);
        bytes.extend(b"data");
        bytes.extend((data.len() as u32).to_le_bytes());
        bytes.extend(data);
        bytes
    }

    #[tokio::test]
    async fn long_read_keeps_speed_order_and_one_output_stream() -> Result<()> {
        let text = format!("{}。{}。", "彩".repeat(240), "虹".repeat(180));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let reads = seen.clone();
        let voice = PcmVoice::Omni(Arc::new(move |part, speed| {
            let mut reads = reads.lock().unwrap();
            reads.push((part, speed));
            let index = reads.len() as i16;
            Box::pin(async move { Ok(wav(index)) })
        }));
        assert!(voice.supports(&text, -2));
        assert!(!voice.supports(&"字".repeat(1601), 0));
        let epoch = Arc::new(AtomicU64::new(7));
        let (tx, mut rx) = mpsc::channel(1);
        let task = voice.synthesize(&text, "zh", -2, epoch, 7, tx);
        let receive = async {
            let mut values = Vec::new();
            while let Some(packet) = rx.recv().await {
                values.extend(packet);
            }
            values
        };
        let (end, samples) = tokio::join!(task, receive);
        let SynthesisOutcome::Completed(metrics) = end? else {
            panic!("read was cancelled")
        };
        let seen = seen.lock().unwrap();
        assert_eq!(seen.iter().map(|v| v.0.as_str()).collect::<String>(), text);
        assert!(
            seen.iter()
                .all(|(part, speed)| part.chars().count() <= 320 && *speed == 0.85)
        );
        assert_eq!(metrics["synthesis_parts"], 2);
        assert_eq!(samples[..4 * PACKET_SAMPLES], vec![1; 4 * PACKET_SAMPLES]);
        assert_eq!(samples[4 * PACKET_SAMPLES..], vec![2; 4 * PACKET_SAMPLES]);
        Ok(())
    }

    #[tokio::test]
    async fn stop_cancels_prefetch_while_prior_audio_is_backpressured() -> Result<()> {
        let (called, mut calls) = mpsc::unbounded_channel();
        let voice = PcmVoice::Omni(Arc::new(move |part, _| {
            called.send(part.clone()).unwrap();
            Box::pin(async move {
                if part.starts_with('雨') {
                    std::future::pending().await
                } else {
                    Ok(wav(1))
                }
            })
        }));
        let epoch = Arc::new(AtomicU64::new(3));
        let running = epoch.clone();
        let (tx, mut rx) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            let text = format!("{}。{}", "云".repeat(240), "雨".repeat(180));
            voice.synthesize(&text, "zh", 2, running, 3, tx).await
        });
        assert!(
            timeout(Duration::from_secs(2), calls.recv())
                .await?
                .unwrap()
                .starts_with('云')
        );
        assert!(
            timeout(Duration::from_secs(2), calls.recv())
                .await?
                .unwrap()
                .starts_with('雨')
        );
        epoch.store(4, Ordering::SeqCst);
        assert!(matches!(
            timeout(Duration::from_secs(2), task).await???,
            SynthesisOutcome::Cancelled
        ));
        while let Some(packet) = rx.recv().await {
            assert!(packet.iter().all(|v| *v == 1));
        }
        Ok(())
    }
}
