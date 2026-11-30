//! Owner of one single-picture Omni request and its browser audio resources.
use crate::model::AudioTicket;
use std::{cell::Cell, rc::Rc};
use wasm_bindgen::{closure::Closure, JsCast, JsValue};
use wasm_bindgen_futures::{spawn_local, JsFuture};
use web_sys::{Blob, BlobPropertyBag, Event, HtmlAudioElement, Url};
use yew::Callback;

// Same encoded output bound as the production Omni client.
#[path = "../../ai-tutor/src/audio/wav_pcm.rs"]
mod wav_pcm;
use wav_pcm::MAX_WAV_BASE64;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AudioPhase {
    #[default]
    Idle,
    Requesting,
    Ready,
    Starting,
    Playing,
    AutoplayBlocked,
    Completed,
    Interrupted,
    DecodeError,
    RequestFailed,
}

impl AudioPhase {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Requesting => "requesting",
            Self::Ready => "ready",
            Self::Starting => "starting",
            Self::Playing => "playing",
            Self::AutoplayBlocked => "autoplay_blocked",
            Self::Completed => "completed",
            Self::Interrupted => "interrupted",
            Self::DecodeError => "decode_error",
            Self::RequestFailed => "request_failed",
        }
    }

    fn active(self) -> bool {
        matches!(
            self,
            Self::Requesting | Self::Ready | Self::Starting | Self::Playing | Self::AutoplayBlocked
        )
    }
}

#[derive(Debug)]
struct Request {
    id: String,
    owner: AudioTicket,
    epoch: u64,
    pending: Cell<bool>,
}

/// Clones share cancellation with the async frame lookup and inference request.
#[derive(Clone, Debug)]
pub struct BrowserAudioTicket(Rc<Request>);

impl BrowserAudioTicket {
    pub fn request_id(&self) -> &str {
        &self.0.id
    }
    pub fn owner(&self) -> &AudioTicket {
        &self.0.owner
    }
    pub fn pending(&self) -> bool {
        self.0.pending.get()
    }

    fn same(&self, other: &Self) -> bool {
        self.0.epoch == other.0.epoch && Rc::ptr_eq(&self.0, &other.0)
    }
}

#[derive(Clone, Debug)]
struct Attempt {
    source: BrowserAudioTicket,
    number: u64,
}

#[derive(Clone, Copy, Debug)]
enum Signal {
    Started,
    OutputMuted,
    Blocked,
    Ended,
    Interrupted,
    Failed,
}

#[derive(Clone, Debug)]
pub struct PlaybackEvent {
    attempt: Attempt,
    signal: Signal,
}

#[derive(Default)]
struct Lifecycle {
    phase: AudioPhase,
    epoch: u64,
    source: Option<BrowserAudioTicket>,
    attempt: u64,
}

impl Lifecycle {
    fn begin(&mut self, id: String, owner: AudioTicket) -> Option<BrowserAudioTicket> {
        if self.phase.active() || id.is_empty() || owner.session_id.is_empty() {
            return None;
        }
        self.epoch = self.epoch.wrapping_add(1);
        self.attempt = 0;
        let ticket = BrowserAudioTicket(Rc::new(Request {
            id,
            owner,
            epoch: self.epoch,
            pending: Cell::new(true),
        }));
        self.source = Some(ticket.clone());
        self.phase = AudioPhase::Requesting;
        Some(ticket)
    }

    fn is_pending(&self, ticket: &BrowserAudioTicket) -> bool {
        self.phase == AudioPhase::Requesting
            && ticket.pending()
            && self
                .source
                .as_ref()
                .is_some_and(|current| current.same(ticket))
    }

    fn response(&mut self, ticket: &BrowserAudioTicket, phase: AudioPhase) -> bool {
        if !self.is_pending(ticket) {
            return false;
        }
        ticket.0.pending.set(false);
        self.phase = phase;
        if phase != AudioPhase::Ready {
            self.source = None;
        }
        true
    }

    fn start(&mut self) -> Option<Attempt> {
        if !matches!(self.phase, AudioPhase::Ready | AudioPhase::AutoplayBlocked) {
            return None;
        }
        let source = self.source.clone()?;
        self.attempt = self.attempt.wrapping_add(1);
        self.phase = AudioPhase::Starting;
        Some(Attempt {
            source,
            number: self.attempt,
        })
    }

    fn observe(&mut self, event: &PlaybackEvent) -> bool {
        if self.attempt != event.attempt.number
            || !self
                .source
                .as_ref()
                .is_some_and(|source| source.same(&event.attempt.source))
        {
            return false;
        }
        use AudioPhase::*;
        self.phase = match (self.phase, event.signal) {
            (Starting, Signal::Started) => Playing,
            (Starting, Signal::Blocked) => AutoplayBlocked,
            (Starting, Signal::Ended) => Interrupted,
            (Playing, Signal::Ended) => Completed,
            (Playing, Signal::OutputMuted) => Interrupted,
            (Starting | Playing, Signal::Interrupted) => Interrupted,
            (Starting | Playing, Signal::Failed) => DecodeError,
            _ => return false,
        };
        if !self.phase.active() {
            self.source = None;
        }
        true
    }

    fn stop(&mut self) -> Option<String> {
        let source = self.source.take()?;
        self.phase = AudioPhase::Interrupted;
        source
            .0
            .pending
            .replace(false)
            .then(|| source.request_id().to_owned())
    }
}

struct WavUrl(String);
impl WavUrl {
    fn new(data: &str) -> Option<Self> {
        let bytes = decode_wav(data)?;
        let parts = js_sys::Array::new();
        parts.push(&js_sys::Uint8Array::from(bytes.as_slice()));
        let options = BlobPropertyBag::new();
        options.set_type("audio/wav");
        let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &options).ok()?;
        Url::create_object_url_with_blob(&blob).ok().map(Self)
    }
}
impl Drop for WavUrl {
    fn drop(&mut self) {
        let _ = Url::revoke_object_url(&self.0);
    }
}

struct MediaObservation {
    muted: bool,
    volume: f64,
    paused: bool,
    ended: bool,
    ready_state: u16,
}

impl MediaObservation {
    /// A browser element can prove its playback state and configured output level.
    /// System volume, speakers and sound reaching the listener remain outside its observations.
    fn signal(&self, kind: &str, trusted: bool, playing_seen: &mut bool) -> Option<Signal> {
        if !trusted {
            return None;
        }
        let output_enabled =
            !self.muted && self.volume.is_finite() && self.volume > 0.0 && self.volume <= 1.0;
        match kind {
            "playing" | "volumechange" => {
                if kind == "playing" {
                    *playing_seen = true;
                }
                if !output_enabled {
                    return Some(Signal::OutputMuted);
                }
                (*playing_seen
                    && !self.paused
                    && !self.ended
                    && self.ready_state >= web_sys::HtmlMediaElement::HAVE_CURRENT_DATA)
                    .then_some(Signal::Started)
            }
            "waiting" => {
                *playing_seen = false;
                None
            }
            "ended" if self.ended && output_enabled => Some(Signal::Ended),
            "pause" if self.ended && output_enabled => Some(Signal::Ended),
            "ended" | "pause" => Some(Signal::Interrupted),
            "error" => Some(Signal::Failed),
            _ => None,
        }
    }
}

// Each attempt gets its own element. Events already queued on a rejected
// autoplay attempt cannot be mistaken for events from its gesture retry.
struct Player {
    element: HtmlAudioElement,
    notify: Rc<Callback<PlaybackEvent>>,
    release_waiter: Option<js_sys::Function>,
    _listener: Closure<dyn FnMut(Event)>,
}

impl Player {
    fn new(url: &WavUrl, attempt: Attempt, notify: Callback<PlaybackEvent>) -> Option<Self> {
        let element = HtmlAudioElement::new().ok()?;
        let notify = Rc::new(notify);
        let weak = Rc::downgrade(&notify);
        let mut playing_seen = false;
        let listener = Closure::<dyn FnMut(Event)>::new(move |event: Event| {
            let Some(notify) = weak.upgrade() else {
                return;
            };
            let Some(audio) = event
                .current_target()
                .and_then(|target| target.dyn_into::<HtmlAudioElement>().ok())
            else {
                return;
            };
            let observation = MediaObservation {
                muted: audio.muted(),
                volume: audio.volume(),
                paused: audio.paused(),
                ended: audio.ended(),
                ready_state: audio.ready_state(),
            };
            let Some(signal) =
                observation.signal(&event.type_(), event.is_trusted(), &mut playing_seen)
            else {
                return;
            };
            notify.emit(PlaybackEvent {
                attempt: attempt.clone(),
                signal,
            });
        });
        let function = Some(listener.as_ref().unchecked_ref());
        element.set_onplaying(function);
        element.set_onvolumechange(function);
        element.set_onwaiting(function);
        element.set_onended(function);
        element.set_onpause(function);
        element.set_onerror(function);
        element.set_src(&url.0);
        Some(Self {
            element,
            notify,
            release_waiter: None,
            _listener: listener,
        })
    }

    fn play(&mut self) -> Result<js_sys::Promise, JsValue> {
        let playing = self.element.play()?;
        // Wake the Rust task on teardown even if this browser leaves the
        // original play() promise unsettled after the source is detached.
        let released = js_sys::Promise::new(&mut |resolve, _| self.release_waiter = Some(resolve));
        let waits = js_sys::Array::new();
        waits.push(&playing);
        waits.push(&released);
        Ok(js_sys::Promise::race(&waits))
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.element.set_onplaying(None);
        self.element.set_onvolumechange(None);
        self.element.set_onwaiting(None);
        self.element.set_onended(None);
        self.element.set_onpause(None);
        self.element.set_onerror(None);
        let _ = self.element.pause();
        let _ = self.element.remove_attribute("src");
        self.element.load();
        if let Some(release) = self.release_waiter.take() {
            let _ = release.call0(&JsValue::UNDEFINED);
        }
    }
}

fn rejection(error: &JsValue) -> Signal {
    let name = js_sys::Reflect::get(error, &JsValue::from_str("name"))
        .ok()
        .and_then(|value| value.as_string());
    match name.as_deref() {
        Some("NotAllowedError") => Signal::Blocked,
        Some("AbortError") => Signal::Interrupted,
        _ => Signal::Failed,
    }
}

#[derive(Default)]
pub struct BrowserAudio {
    lifecycle: Lifecycle,
    player: Option<Player>,
    wav: Option<WavUrl>,
}

impl BrowserAudio {
    pub fn phase(&self) -> AudioPhase {
        self.lifecycle.phase
    }
    pub fn active(&self) -> bool {
        self.phase().active()
    }
    pub fn begin(&mut self, request_id: String, owner: AudioTicket) -> Option<BrowserAudioTicket> {
        self.lifecycle.begin(request_id, owner)
    }
    pub fn is_pending(&self, ticket: &BrowserAudioTicket) -> bool {
        self.lifecycle.is_pending(ticket)
    }
    pub fn fail_request(&mut self, ticket: &BrowserAudioTicket) -> bool {
        self.lifecycle.response(ticket, AudioPhase::RequestFailed)
    }
    pub fn load(&mut self, ticket: &BrowserAudioTicket, data: &str) -> bool {
        if !self.is_pending(ticket) {
            return false;
        }
        self.wav = WavUrl::new(data);
        let phase = if self.wav.is_some() {
            AudioPhase::Ready
        } else {
            AudioPhase::DecodeError
        };
        self.lifecycle.response(ticket, phase)
    }

    /// Call directly in the click handler for a blocked autoplay retry.
    pub fn play(&mut self, notify: Callback<PlaybackEvent>) -> bool {
        let Some(attempt) = self.lifecycle.start() else {
            return false;
        };
        if crate::preview_browser::hidden() {
            let _ = self.stop();
            return true;
        }
        let Some(mut player) = self
            .wav
            .as_ref()
            .and_then(|url| Player::new(url, attempt.clone(), notify))
        else {
            return self.observe(PlaybackEvent {
                attempt,
                signal: Signal::Failed,
            });
        };
        // The blocked promise may settle long after cancellation. A weak
        // notification drops even the reference to the old page on release.
        let weak = Rc::downgrade(&player.notify);
        let promise = player.play();
        self.player = Some(player);
        match promise {
            Ok(promise) => spawn_local(async move {
                let result = JsFuture::from(promise).await;
                if let (Err(error), Some(notify)) = (result, weak.upgrade()) {
                    notify.emit(PlaybackEvent {
                        attempt,
                        signal: rejection(&error),
                    });
                }
            }),
            Err(error) => {
                self.observe(PlaybackEvent {
                    attempt,
                    signal: rejection(&error),
                });
            }
        }
        true
    }

    pub fn observe(&mut self, event: PlaybackEvent) -> bool {
        if !self.lifecycle.observe(&event) {
            return false;
        }
        match self.phase() {
            AudioPhase::AutoplayBlocked => {
                self.player = None;
            }
            AudioPhase::Completed | AudioPhase::Interrupted | AudioPhase::DecodeError => {
                self.player = None;
                self.wav = None;
            }
            _ => {}
        }
        true
    }

    /// Returns the ID to cancel remotely only while inference is pending.
    pub fn stop(&mut self) -> Option<String> {
        let cancel = self.lifecycle.stop();
        self.player = None;
        self.wav = None;
        cancel
    }
    /// A new page/profile must not inherit a terminal status from its predecessor.
    /// The host sends the scoped cancel returned by `stop` before resetting.
    pub fn reset(&mut self) {
        self.stop();
        self.lifecycle.phase = AudioPhase::Idle;
    }
}

impl Drop for BrowserAudio {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// The Omni service writes RIFF/WAVE with 24 kHz PCM16 samples. Walk chunks so
// optional metadata can be present without treating truncation as speech.
fn decode_wav(data: &str) -> Option<Vec<u8>> {
    let encoded = data.as_bytes();
    if encoded.len() > MAX_WAV_BASE64 || encoded.len() < 60 || encoded.len() % 4 != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(encoded.len() / 4 * 3);
    let last = encoded.len() / 4 - 1;
    for (i, chunk) in encoded.chunks_exact(4).enumerate() {
        let a = base64_value(chunk[0])?;
        let b = base64_value(chunk[1])?;
        bytes.push(a << 2 | b >> 4);
        if chunk[2] == b'=' {
            if i != last || chunk[3] != b'=' || b & 15 != 0 {
                return None;
            }
            break;
        }
        let c = base64_value(chunk[2])?;
        bytes.push(b << 4 | c >> 2);
        if chunk[3] == b'=' {
            if i != last || c & 3 != 0 {
                return None;
            }
            break;
        }
        bytes.push(c << 6 | base64_value(chunk[3])?);
    }
    valid_pcm_wav(&bytes).then_some(bytes)
}

fn base64_value(value: u8) -> Option<u8> {
    match value {
        b'A'..=b'Z' => Some(value - b'A'),
        b'a'..=b'z' => Some(value - b'a' + 26),
        b'0'..=b'9' => Some(value - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

fn valid_pcm_wav(bytes: &[u8]) -> bool {
    wav_pcm::validate(bytes).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(state: &mut Lifecycle) -> BrowserAudioTicket {
        state
            .begin(
                "vision-1".into(),
                AudioTicket {
                    session_id: "session".into(),
                    epoch: 3,
                },
            )
            .unwrap()
    }
    fn ready(state: &mut Lifecycle) -> BrowserAudioTicket {
        let ticket = request(state);
        assert!(state.response(&ticket, AudioPhase::Ready));
        assert!(!ticket.pending());
        ticket
    }
    fn event(attempt: &Attempt, signal: Signal) -> PlaybackEvent {
        PlaybackEvent {
            attempt: attempt.clone(),
            signal,
        }
    }

    #[test]
    fn a_new_page_clears_terminal_feedback_without_reviving_old_media() {
        let mut audio = BrowserAudio::default();
        ready(&mut audio.lifecycle);
        let old = audio.lifecycle.start().unwrap();
        assert!(audio.observe(event(&old, Signal::Started)));
        assert!(audio.observe(event(&old, Signal::Ended)));
        assert_eq!(audio.phase(), AudioPhase::Completed);
        audio.reset();
        assert_eq!(audio.phase(), AudioPhase::Idle);
        assert!(!audio.observe(event(&old, Signal::Started)));
        let pending = request(&mut audio.lifecycle);
        assert_eq!(audio.stop().as_deref(), Some(pending.request_id()));
        audio.reset();
        assert!(!pending.pending());
        assert!(!audio.fail_request(&pending));
        assert_eq!(audio.phase(), AudioPhase::Idle);
    }

    #[test]
    fn cancellation_during_frame_lookup_revokes_the_request_and_returns_its_id_once() {
        let mut state = Lifecycle::default();
        let first = request(&mut state);
        assert!(first.pending());
        assert!(state
            .begin("duplicate".into(), first.owner().clone())
            .is_none());
        assert_eq!(state.stop().as_deref(), Some("vision-1"));
        assert!(!first.pending());
        assert_eq!(state.stop(), None);
        let second = request(&mut state);
        assert!(!state.response(&first, AudioPhase::Ready));
        assert!(state.is_pending(&second));
        assert!(state.response(&second, AudioPhase::RequestFailed));
        assert_eq!(state.phase, AudioPhase::RequestFailed);
        assert!(!state.response(&second, AudioPhase::Ready));
    }

    #[test]
    fn malformed_audio_and_request_failure_are_distinct_and_stale_responses_do_neither() {
        let mut audio = BrowserAudio::default();
        let owner = AudioTicket {
            epoch: 4,
            session_id: "s".into(),
        };
        let first = audio.begin("a".into(), owner.clone()).unwrap();
        assert!(audio.load(&first, "truncated"));
        assert_eq!(audio.phase(), AudioPhase::DecodeError);
        let second = audio.begin("b".into(), owner).unwrap();
        assert!(!audio.load(&first, "truncated"));
        assert_eq!(audio.phase(), AudioPhase::Requesting);
        assert!(audio.fail_request(&second));
        assert_eq!(audio.phase(), AudioPhase::RequestFailed);
        assert!(!audio.active());
    }

    #[test]
    fn denied_autoplay_retries_only_with_a_new_attempt_and_ignores_old_callbacks() {
        let mut state = Lifecycle::default();
        ready(&mut state);
        let first = state.start().unwrap();
        assert_eq!(state.phase, AudioPhase::Starting);
        assert!(state.start().is_none());
        assert!(state.observe(&event(&first, Signal::Blocked)));
        assert!(!state.observe(&event(&first, Signal::Started)));
        let retry = state.start().unwrap();
        assert!(!state.observe(&event(&first, Signal::Ended)));
        assert!(!state.observe(&event(&first, Signal::Failed)));
        assert!(state.observe(&event(&retry, Signal::Started)));
        assert!(!state.observe(&event(&retry, Signal::Started)));
        assert_eq!(state.phase, AudioPhase::Playing);
        assert!(state.observe(&event(&retry, Signal::Ended)));
        assert!(!state.observe(&event(&retry, Signal::Interrupted)));
        assert_eq!(state.phase, AudioPhase::Completed);
    }

    #[test]
    fn stop_and_late_play_settlement_cannot_replace_a_new_source_or_reopen_a_player() {
        let mut state = Lifecycle::default();
        ready(&mut state);
        let old = state.start().unwrap();
        assert_eq!(state.stop(), None); // The remote inference already returned.
        assert_eq!(state.phase, AudioPhase::Interrupted);
        ready(&mut state);
        let new = state.start().unwrap();
        assert!(!state.observe(&event(&old, Signal::Started)));
        assert!(!state.observe(&event(&old, Signal::Blocked)));
        assert!(!state.observe(&event(&old, Signal::Ended)));
        assert_eq!(state.phase, AudioPhase::Starting);
        assert!(state.observe(&event(&new, Signal::Failed)));
        assert!(!state.observe(&event(&new, Signal::Started)));
        assert_eq!(state.phase, AudioPhase::DecodeError);
    }

    #[test]
    fn ended_without_playing_never_counts_as_completed_and_pause_interrupts() {
        let mut state = Lifecycle::default();
        ready(&mut state);
        let clip = state.start().unwrap();
        assert!(state.observe(&event(&clip, Signal::Ended)));
        assert!(!state.observe(&event(&clip, Signal::Started)));
        assert_eq!(state.phase, AudioPhase::Interrupted);
        ready(&mut state);
        let interrupted = state.start().unwrap();
        state.observe(&event(&interrupted, Signal::Started));
        assert!(state.observe(&event(&interrupted, Signal::Interrupted)));
        assert!(!state.observe(&event(&interrupted, Signal::Ended)));
        assert_eq!(state.phase, AudioPhase::Interrupted);
    }

    #[test]
    fn browser_output_requires_native_playing_and_nonmuted_positive_volume() {
        let mut state = Lifecycle::default();
        ready(&mut state);
        let attempt = state.start().unwrap();
        let mut playing = false;
        let mut media = MediaObservation {
            muted: true,
            volume: 1.0,
            paused: false,
            ended: false,
            ready_state: 4,
        };
        assert!(media.signal("playing", false, &mut playing).is_none());
        assert!(!playing);
        assert!(!state.observe(&event(
            &attempt,
            media.signal("playing", true, &mut playing).unwrap()
        )));
        media.muted = false;
        for volume in [0.0, f64::NAN] {
            media.volume = volume;
            assert!(!state.observe(&event(
                &attempt,
                media.signal("volumechange", true, &mut playing).unwrap()
            )));
        }
        assert_eq!(state.phase, AudioPhase::Starting);
        media.volume = 0.5;
        assert!(media.signal("waiting", true, &mut playing).is_none());
        assert!(media.signal("volumechange", true, &mut playing).is_none());
        media.ready_state = 1;
        assert!(media.signal("playing", true, &mut playing).is_none());
        media.ready_state = 4;
        assert!(state.observe(&event(
            &attempt,
            media.signal("playing", true, &mut playing).unwrap()
        )));
        media.volume = 0.0;
        assert!(state.observe(&event(
            &attempt,
            media.signal("volumechange", true, &mut playing).unwrap()
        )));
        assert_eq!(state.phase, AudioPhase::Interrupted);
        media.ended = true;
        assert!(!state.observe(&event(
            &attempt,
            media.signal("ended", true, &mut playing).unwrap()
        )));
    }

    #[test]
    fn accepts_the_service_pcm_format_and_rejects_malformed_or_empty_data_before_allocation_of_a_url(
    ) {
        // A real PCM16 WAV containing two 24 kHz mono samples.
        let encoded = "UklGRigAAABXQVZFZm10IBAAAAABAAEAwF0AAIC7AAACABAAZGF0YQQAAAAAAIAA";
        let bytes = decode_wav(encoded).unwrap();
        assert_eq!(bytes.len(), 48);
        for invalid in [
            "data:audio/wav;base64,",
            &encoded[..encoded.len() - 4],
            &encoded.replace('Q', "?"),
            &encoded.replace('Q', "="),
        ] {
            assert!(decode_wav(invalid).is_none());
        }
        let mut bad = bytes.clone();
        bad[24] ^= 1; // Sample rate conflicts with the producer's 24 kHz.
        assert!(!valid_pcm_wav(&bad));
        let mut silent = bytes.clone();
        silent[44..].fill(0);
        assert!(!valid_pcm_wav(&silent));
        let mut stereo = bytes.clone();
        stereo[22..24].copy_from_slice(&2_u16.to_le_bytes());
        assert!(!valid_pcm_wav(&stereo));
        let mut empty = bytes[..44].to_vec();
        empty[4..8].copy_from_slice(&36_u32.to_le_bytes());
        empty[40..44].copy_from_slice(&0_u32.to_le_bytes());
        assert!(!valid_pcm_wav(&empty));
        let mut with_padding = bytes.clone();
        with_padding.splice(36..36, *b"JUNK\x01\0\0\0x\0");
        let size = (with_padding.len() - 8) as u32;
        with_padding[4..8].copy_from_slice(&size.to_le_bytes());
        assert!(valid_pcm_wav(&with_padding));
    }
}
