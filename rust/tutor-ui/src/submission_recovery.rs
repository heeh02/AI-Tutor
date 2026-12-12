//! A submission journal contains correlation metadata only. Recovery checks a
//! receipt; it never reconstructs a write request or redisplays submitted text.
use crate::{
    forget_preview_state::{
        valid_recovery_impact, DemonstrationLinkCounts, ForgetOwner, ForgetSelection,
    },
    teaching_request_evidence::TeachingRequest,
};
use serde_json::{json, Value};
use std::{cell::Cell, rc::Rc};

pub const READ_PATH: &str = "/api/learning/submissions/status";
const FORGET_READ_PATH: &str = "/api/learning/forget/status";
const SUBMISSION_CONTRACT: &str = "learning_submission_v2";
const FORGET_CONTRACT: &str = "forget_confirmation_v2";
const TAB_PREFIX: &str = "tutor.pending.tab.v2/";
const DEVICE_PREFIX: &str = "tutor.pending.intent.v2/";
const CHOICE_PREFIX: &str = "tutor.pending.choice.v2/";
const HISTORY_KEY: &str = "tutor.recovery.history-entry.v1";

pub fn available(capability: &Value) -> bool {
    capability["available"] == true && capability["contract_version"] == SUBMISSION_CONTRACT
}

pub fn forget_available(capability: &Value) -> bool {
    capability["available"] == true && capability["contract_version"] == FORGET_CONTRACT
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Turn,
    Answer,
    Forget,
}

impl Operation {
    fn name(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Answer => "answer",
            Self::Forget => "forget",
        }
    }

    fn accepts_nonce(self, nonce: &str) -> bool {
        valid_token(nonce, if self == Self::Forget { 128 } else { 96 })
    }
}

pub fn new_nonce(operation: Operation) -> Option<String> {
    random_id(operation.name())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn random_id(_prefix: &str) -> Option<String> {
    None
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn random_id(prefix: &str) -> Option<String> {
    use js_sys::{Function, Reflect, Uint8Array};
    use std::fmt::Write;
    use wasm_bindgen::{JsCast, JsValue};

    let crypto = Reflect::get(&js_sys::global(), &JsValue::from_str("crypto")).ok()?;
    let fill = Reflect::get(&crypto, &JsValue::from_str("getRandomValues"))
        .ok()?
        .dyn_into::<Function>()
        .ok()?;
    let bytes = Uint8Array::new_with_length(16);
    fill.call1(&crypto, bytes.as_ref()).ok()?;
    let mut nonce = format!("{prefix}-");
    for byte in bytes.to_vec() {
        write!(nonce, "{byte:02x}").ok()?;
    }
    Some(nonce)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Status {
    Pending,
    Unknown,
    Accepted,
    Revoked,
    Changed,
}

impl Status {
    pub fn unresolved(self) -> bool {
        matches!(self, Self::Pending | Self::Unknown)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryError {
    Invalid,
    Busy,
    Storage,
}

impl RecoveryError {
    pub fn message(self, english: bool) -> &'static str {
        match (self, english) {
            (Self::Storage, false) => "浏览器未能保存核对记录。请允许此网站使用本机存储，再确认提交。",
            (Self::Storage, true) => "Your browser could not save the recovery record. Allow site storage, then confirm again.",
            (Self::Busy, false) => "上一次提交仍待核对。请先查看其结果。",
            (Self::Busy, true) => "Check your previous submission before starting another.",
            (Self::Invalid, false) => "当前活动或提交内容已变化。请刷新后重新核对。",
            (Self::Invalid, true) => "The activity or submission has changed. Refresh and review it again.",
        }
    }
}

fn exact(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == keys.len() && keys.iter().all(|key| map.contains_key(*key)))
}

fn valid_token(value: &str, byte_limit: usize) -> bool {
    !value.is_empty()
        && value.len() <= byte_limit
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
}

pub(crate) fn valid_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn readable(original: &ForgetOwner, current: &ForgetOwner) -> bool {
    current.valid() && original.same_scope(current) && current.generation >= original.generation
}

fn parse_owner(value: &Value) -> Option<ForgetOwner> {
    let owner = ForgetOwner {
        namespace: value["namespace"].as_str()?.into(),
        learner_id: value["learner_id"].as_str()?.into(),
        learner_epoch: value["learner_epoch"].as_i64()?,
        session_id: value["session_id"].as_str()?.into(),
        activity_id: value["activity_id"].as_str()?.into(),
        generation: value["generation"].as_i64()?,
    };
    (owner.valid() && value == &owner.wire()).then_some(owner)
}

fn scope(operation: Operation, owner: &ForgetOwner) -> String {
    json!([
        operation.name(),
        owner.namespace,
        owner.learner_id,
        owner.learner_epoch,
        owner.session_id,
        owner.activity_id
    ])
    .to_string()
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    operation: Operation,
    owner: ForgetOwner,
    nonce: String,
    digest: String,
    negotiated: bool,
    created_ms: i64,
    forget_target: Option<Value>,
}

fn now_ms() -> i64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64)
    }
}

impl Entry {
    fn stored(&self) -> String {
        json!({"format":2, "operation":self.operation.name(),"identity":self.owner.wire(),
            "nonce":self.nonce,"digest":self.digest,"negotiated":self.negotiated,
            "created_ms":self.created_ms,"forget_target":self.forget_target})
        .to_string()
    }

    fn lookup(&self) -> Value {
        if let Some(target) = &self.forget_target {
            json!({"schema_version":2,"identity":self.owner.wire(),"confirmation_id":self.nonce,
                "mode":target["mode"],"target_id":target["target_id"],"preview_digest":target["preview_digest"]})
        } else {
            json!({"schema_version":2,"identity":self.owner.wire(),"client_submission_id":self.nonce})
        }
    }

    fn parse(raw: &str, operation: Operation, current: &ForgetOwner) -> Option<Self> {
        let value: Value = serde_json::from_str(raw).ok()?;
        if !exact(
            &value,
            &[
                "format",
                "operation",
                "identity",
                "nonce",
                "digest",
                "negotiated",
                "created_ms",
                "forget_target",
            ],
        ) || value["format"] != 2
            || value["operation"] != operation.name()
        {
            return None;
        }
        let forget_target = match &value["forget_target"] {
            Value::Null => None,
            target
                if exact(target, &["mode", "target_id", "preview_digest"])
                    && valid_forget_target(target) =>
            {
                Some(target.clone())
            }
            _ => return None,
        };
        let entry = Self {
            owner: parse_owner(&value["identity"])?,
            nonce: value["nonce"].as_str()?.into(),
            digest: value["digest"].as_str()?.into(),
            negotiated: value["negotiated"].as_bool()?,
            created_ms: value["created_ms"].as_i64().filter(|n| *n >= 0)?,
            forget_target,
            operation,
        };
        (operation.accepts_nonce(&entry.nonce)
            && valid_digest(&entry.digest)
            && (operation == Operation::Forget && entry.negotiated)
                == entry.forget_target.is_some()
            && (!entry.negotiated
                || operation != Operation::Forget
                || hash(&entry.lookup()).as_deref() == Some(&entry.digest))
            && readable(&entry.owner, current))
        .then_some(entry)
    }

    fn device_key(&self) -> String {
        format!(
            "{DEVICE_PREFIX}{}/{}",
            scope(self.operation, &self.owner),
            self.nonce
        )
    }

    fn choice_key(&self) -> String {
        choice_key(&scope(self.operation, &self.owner), &self.nonce)
    }
}

fn choice_key(scope: &str, nonce: &str) -> String {
    format!("{CHOICE_PREFIX}{scope}/{nonce}")
}

// JSON object keys are sorted recursively, independent of a serde_json feature
// selected by another package in the workspace. Floats have no wire meaning here.
fn canonical(value: &Value, out: &mut Vec<u8>) -> Option<()> {
    match value {
        Value::Object(map) => {
            out.push(b'{');
            let mut entries: Vec<_> = map.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            for (index, (key, value)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, key).ok()?;
                out.push(b':');
                canonical(value, out)?;
            }
            out.push(b'}');
        }
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                canonical(item, out)?;
            }
            out.push(b']');
        }
        Value::Number(n) if !n.is_i64() && !n.is_u64() => return None,
        _ => serde_json::to_writer(&mut *out, value).ok()?,
    }
    Some(())
}

fn hash(value: &Value) -> Option<String> {
    let mut bytes = Vec::new();
    canonical(value, &mut bytes)?;
    Some(sha256(&bytes))
}

fn valid_forget_target(body: &Value) -> bool {
    matches!(
        body["mode"].as_str(),
        Some("forget_summary" | "withdraw_source")
    ) && body["target_id"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && id.len() <= 160)
        && body["preview_digest"].as_str().is_some_and(valid_digest)
}

fn valid_origin(origin: &Value) -> bool {
    match origin["kind"].as_str() {
        Some("typed" | "reviewed_text") => exact(origin, &["kind"]),
        Some("confirmed_transcript") => {
            exact(origin, &["kind", "receipt_id"])
                && origin["receipt_id"]
                    .as_str()
                    .is_some_and(|id| valid_token(id, 96))
        }
        _ => false,
    }
}

fn source_ref(value: &Value) -> bool {
    exact(value, &["event_id", "event_version"])
        && value["event_id"].as_str().is_some_and(|id| !id.is_empty())
        && value["event_version"].as_i64().is_some_and(|n| n > 0)
}

fn valid_answer_fields(body: &Value) -> bool {
    let revision = &body["revision"];
    let hint = &body["hint"];
    source_ref(&body["question"])
        && body["text"]
            .as_str()
            .is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 4000)
        && match revision["kind"].as_str() {
            Some("initial") => exact(revision, &["kind"]),
            Some("knowledge_revision" | "transcript_correction") => {
                exact(revision, &["kind", "previous"]) && source_ref(&revision["previous"])
            }
            _ => false,
        }
        && (hint.is_null()
            || (exact(hint, &["turn_id", "generation", "sequence"])
                && hint["turn_id"].as_str().is_some_and(|id| !id.is_empty())
                && hint["generation"].as_i64().is_some_and(|n| n >= 0)
                && (hint["sequence"].is_null()
                    || hint["sequence"].as_i64().is_some_and(|n| n >= 0))))
}

fn prepare(
    op: Operation,
    owner: &ForgetOwner,
    nonce: &str,
    body: &Value,
    v2: bool,
) -> Option<Value> {
    if !owner.valid() || !op.accepts_nonce(nonce) || !body.is_object() {
        return None;
    }
    match op {
        Operation::Turn => {
            if body["client_submission_id"] != nonce
                || body["expected_generation"] != owner.generation
            {
                return None;
            }
            if !v2 {
                return Some(body.clone());
            }
            if !exact(
                body,
                &[
                    "client_submission_id",
                    "expected_generation",
                    "text",
                    "input_origin",
                    "auto_speak",
                ],
            ) || !valid_origin(&body["input_origin"])
                || !body["auto_speak"].is_boolean()
                || body["text"]
                    .as_str()
                    .is_none_or(|text| text.trim().is_empty() || text.chars().count() > 4000)
            {
                return None;
            }
            Some(
                json!({"schema_version":2,"identity":owner.wire(),"client_submission_id":nonce,"text":body["text"],
                "input_origin":body["input_origin"],"auto_speak":body["auto_speak"]}),
            )
        }
        Operation::Answer => {
            if body["identity"] != owner.wire() || body["request_id"] != nonce {
                return None;
            }
            if !v2 {
                let old = body["input"] == json!({"kind":"typed"})
                    && exact(
                        body,
                        &[
                            "identity",
                            "request_id",
                            "question",
                            "text",
                            "input",
                            "revision",
                            "hint",
                        ],
                    );
                let voice = body["contract_version"] == "voice_answer_v1"
                    && exact(
                        body,
                        &[
                            "contract_version",
                            "identity",
                            "request_id",
                            "question",
                            "text",
                            "input",
                            "revision",
                            "hint",
                        ],
                    )
                    && body["input"]["kind"] == "confirmed_transcript"
                    && valid_origin(&body["input"]);
                return (old || voice).then(|| body.clone());
            }
            if !exact(
                body,
                &[
                    "identity",
                    "request_id",
                    "question",
                    "text",
                    "input",
                    "revision",
                    "hint",
                ],
            ) || !valid_origin(&body["input"])
                || !valid_answer_fields(body)
            {
                return None;
            }
            Some(
                json!({"schema_version":2,"identity":owner.wire(),"client_submission_id":nonce,"question":body["question"],
                "text":body["text"],"input_origin":body["input"],"revision":body["revision"],"hint":body["hint"]}),
            )
        }
        Operation::Forget => {
            if !exact(
                body,
                &[
                    "identity",
                    "learner_epoch",
                    "mode",
                    "target_id",
                    "preview_digest",
                ],
            ) || body["identity"] != owner.wire()
                || body["learner_epoch"] != owner.learner_epoch
                || !valid_forget_target(body)
            {
                return None;
            }
            if !v2 {
                return Some(body.clone());
            }
            Some(
                json!({"schema_version":2,"confirmation_id":nonce,"identity":owner.wire(),"mode":body["mode"],
                "target_id":body["target_id"],"preview_digest":body["preview_digest"]}),
            )
        }
    }
}

#[cfg(test)]
fn request_digest(op: Operation, owner: &ForgetOwner, nonce: &str, body: &Value) -> Option<String> {
    hash(&prepare(op, owner, nonce, body, true)?)
}

// FIPS 180-4 SHA-256. The UI crate has no hash dependency. Keep this synchronous
// so the check, metadata save and one-time dispatch claim share one UI action.
pub(crate) fn sha256(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut hash: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut padded = input.to_vec();
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&((input.len() as u64) * 8).to_be_bytes());
    for block in padded.chunks_exact(64) {
        let mut words = [0u32; 64];
        for (word, chunk) in words.iter_mut().zip(block.chunks_exact(4)) {
            *word = u32::from_be_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        }
        for i in 16..64 {
            let x = words[i - 15];
            let y = words[i - 2];
            let s0 = x.rotate_right(7) ^ x.rotate_right(18) ^ (x >> 3);
            let s1 = y.rotate_right(17) ^ y.rotate_right(19) ^ (y >> 10);
            words[i] = words[i - 16]
                .wrapping_add(s0)
                .wrapping_add(words[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = hash;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choose = (e & f) ^ (!e & g);
            let t1 = h
                .wrapping_add(s1)
                .wrapping_add(choose)
                .wrapping_add(K[i])
                .wrapping_add(words[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (slot, n) in hash.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *slot = slot.wrapping_add(n);
        }
    }
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for word in hash {
        write!(&mut hex, "{word:08x}").expect("writing to String");
    }
    hex
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Area {
    Tab,
    Device,
}

trait Store {
    fn prepare_tab(&self) -> Result<(), RecoveryError> {
        Ok(())
    }
    fn get(&self, area: Area, key: &str) -> Result<Option<String>, RecoveryError>;
    fn put(&self, area: Area, key: &str, value: &str) -> Result<(), RecoveryError>;
    fn remove(&self, area: Area, key: &str) -> Result<(), RecoveryError>;
    fn keys(&self, area: Area) -> Result<Vec<String>, RecoveryError>;
}

struct BrowserStore;

/// Session storage is cloned on window.open. Only the original browsing
/// history may automatically reopen a checkpoint. All copies remain readable.
fn prepare_history(
    store: &dyn Store,
    entries: Option<(&str, &[String])>,
    reload: bool,
) -> Result<(), RecoveryError> {
    let previous = store.get(Area::Tab, HISTORY_KEY)?;
    let same_context = match (entries, previous.as_ref()) {
        (Some((_, keys)), Some(key)) => keys.contains(key),
        _ => reload,
    };
    if !same_context {
        for key in store.keys(Area::Tab)? {
            let is_activity = key.starts_with(crate::activity_start::CHECKPOINT_PREFIX);
            let scope = key.strip_prefix(TAB_PREFIX);
            if scope.is_none() && !is_activity {
                continue;
            }
            let Some(raw) = store.get(Area::Tab, &key)? else {
                continue;
            };
            if let Some(scope) = scope {
                let value: Option<Value> = serde_json::from_str(&raw).ok();
                let nonce = value
                    .as_ref()
                    .and_then(|v| v["nonce"].as_str())
                    .filter(|t| valid_token(t, 128));
                if let Some(nonce) = nonce {
                    store.put(Area::Tab, &choice_key(scope, nonce), &raw)?;
                }
                store.remove(Area::Tab, &key)?;
            } else {
                match crate::activity_start::detached_checkpoint(&raw) {
                    Some(held) if held != raw => store.put(Area::Tab, &key, &held)?,
                    None => store.remove(Area::Tab, &key)?,
                    _ => {}
                }
            }
        }
    }
    if let Some((current, _)) = entries {
        if previous.as_deref() != Some(current) {
            // Copied write checkpoints have already been detached. Updating
            // the history hint is optional, including on a read-only reload.
            let _ = store.put(Area::Tab, HISTORY_KEY, current);
        }
    }
    Ok(())
}

#[cfg(target_arch = "wasm32")]
impl BrowserStore {
    fn navigation_entries(window: &web_sys::Window) -> Option<(String, Vec<String>)> {
        use js_sys::{Array, Function, Reflect};
        use wasm_bindgen::JsCast;
        let nav = Reflect::get(window, &"navigation".into()).ok()?;
        let current = Reflect::get(&nav, &"currentEntry".into()).ok()?;
        let key = Reflect::get(&current, &"key".into()).ok()?.as_string()?;
        let list = Reflect::get(&nav, &"entries".into())
            .ok()?
            .dyn_into::<Function>()
            .ok()?;
        let entries = list.call0(&nav).ok()?.dyn_into::<Array>().ok()?;
        let keys: Vec<_> = entries
            .iter()
            .filter_map(|entry| Reflect::get(&entry, &"key".into()).ok()?.as_string())
            .collect();
        (!key.is_empty() && keys.contains(&key)).then_some((key, keys))
    }

    fn object(area: Area) -> Result<wasm_bindgen::JsValue, RecoveryError> {
        let window = web_sys::window().ok_or(RecoveryError::Storage)?;
        let name = match area {
            Area::Tab => "sessionStorage",
            Area::Device => "localStorage",
        };
        let storage = js_sys::Reflect::get(window.as_ref(), &name.into())
            .map_err(|_| RecoveryError::Storage)?;
        if storage.is_object() {
            Ok(storage)
        } else {
            Err(RecoveryError::Storage)
        }
    }

    fn method(
        storage: &wasm_bindgen::JsValue,
        name: &str,
    ) -> Result<js_sys::Function, RecoveryError> {
        use wasm_bindgen::JsCast;
        js_sys::Reflect::get(storage, &name.into())
            .ok()
            .and_then(|v| v.dyn_into().ok())
            .ok_or(RecoveryError::Storage)
    }
}

#[cfg(target_arch = "wasm32")]
impl Store for BrowserStore {
    fn prepare_tab(&self) -> Result<(), RecoveryError> {
        thread_local! { static PREPARED: Cell<bool> = const { Cell::new(false) }; }
        PREPARED.with(|prepared| {
            if prepared.get() {
                return Ok(());
            }
            let window = web_sys::window().ok_or(RecoveryError::Storage)?;
            let entries = Self::navigation_entries(&window);
            let reload = window
                .performance()
                .and_then(|performance| {
                    let entry = performance.get_entries_by_type("navigation").get(0);
                    js_sys::Reflect::get(&entry, &"type".into())
                        .ok()?
                        .as_string()
                })
                .as_deref()
                == Some("reload");
            prepare_history(
                self,
                entries
                    .as_ref()
                    .map(|(id, keys)| (id.as_str(), keys.as_slice())),
                reload,
            )?;
            prepared.set(true);
            Ok(())
        })
    }
    fn get(&self, area: Area, key: &str) -> Result<Option<String>, RecoveryError> {
        let store = Self::object(area)?;
        let value = Self::method(&store, "getItem")?
            .call1(&store, &key.into())
            .map_err(|_| RecoveryError::Storage)?;
        if value.is_null() {
            Ok(None)
        } else {
            value.as_string().map(Some).ok_or(RecoveryError::Storage)
        }
    }
    fn put(&self, area: Area, key: &str, value: &str) -> Result<(), RecoveryError> {
        let store = Self::object(area)?;
        Self::method(&store, "setItem")?
            .call2(&store, &key.into(), &value.into())
            .map_err(|_| RecoveryError::Storage)?;
        if self.get(area, key)?.as_deref() == Some(value) {
            Ok(())
        } else {
            Err(RecoveryError::Storage)
        }
    }
    fn remove(&self, area: Area, key: &str) -> Result<(), RecoveryError> {
        let store = Self::object(area)?;
        Self::method(&store, "removeItem")?
            .call1(&store, &key.into())
            .map_err(|_| RecoveryError::Storage)?;
        if self.get(area, key)?.is_none() {
            Ok(())
        } else {
            Err(RecoveryError::Storage)
        }
    }
    fn keys(&self, area: Area) -> Result<Vec<String>, RecoveryError> {
        let store = Self::object(area)?;
        let count = js_sys::Reflect::get(&store, &"length".into())
            .ok()
            .and_then(|n| n.as_f64())
            .ok_or(RecoveryError::Storage)?;
        let method = Self::method(&store, "key")?;
        let mut keys = Vec::new();
        for index in 0..(count as u32) {
            let value = method
                .call1(&store, &index.into())
                .map_err(|_| RecoveryError::Storage)?;
            if let Some(key) = value.as_string() {
                keys.push(key);
            }
        }
        Ok(keys)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Store for BrowserStore {
    fn get(&self, _: Area, _: &str) -> Result<Option<String>, RecoveryError> {
        Err(RecoveryError::Storage)
    }
    fn put(&self, _: Area, _: &str, _: &str) -> Result<(), RecoveryError> {
        Err(RecoveryError::Storage)
    }
    fn remove(&self, _: Area, _: &str) -> Result<(), RecoveryError> {
        Err(RecoveryError::Storage)
    }
    fn keys(&self, _: Area) -> Result<Vec<String>, RecoveryError> {
        Err(RecoveryError::Storage)
    }
}

pub(crate) fn tab_get(key: &str) -> Result<Option<String>, RecoveryError> {
    BrowserStore.prepare_tab()?;
    BrowserStore.get(Area::Tab, key)
}
pub(crate) fn tab_set(key: &str, value: &str) -> Result<(), RecoveryError> {
    BrowserStore.prepare_tab()?;
    BrowserStore.put(Area::Tab, key, value)
}
pub(crate) fn tab_remove(key: &str) -> Result<(), RecoveryError> {
    BrowserStore.prepare_tab()?;
    BrowserStore.remove(Area::Tab, key)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedIntent(Entry);

impl SavedIntent {
    pub fn nonce(&self) -> &str {
        &self.0.nonce
    }
    pub fn generation(&self) -> i64 {
        self.0.owner.generation
    }
    pub fn created_ms(&self) -> i64 {
        self.0.created_ms
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    entry: Entry,
    current: ForgetOwner,
    selected_source_version: Option<u64>,
    live: Rc<Cell<bool>>,
    write: bool,
    used: Rc<Cell<bool>>,
}

impl Attempt {
    /// The six fields captured by the original write, including its generation.
    pub fn owner(&self) -> &ForgetOwner {
        &self.entry.owner
    }
    pub fn nonce(&self) -> &str {
        &self.entry.nonce
    }
    pub fn advertised(&self) -> bool {
        self.entry.negotiated
    }
    pub fn live(&self) -> bool {
        self.live.get()
    }

    /// Only the original explicit action has a write permit. Clones share it.
    /// Recomputing protects against substituting another text, receipt or hint.
    pub fn write_body(&self, body: &Value) -> Option<Value> {
        if !self.write || !self.live() || self.used.get() {
            return None;
        }
        let body = prepare(
            self.entry.operation,
            &self.entry.owner,
            &self.entry.nonce,
            body,
            self.entry.negotiated,
        )?;
        if hash(&body).as_deref() != Some(&self.entry.digest) {
            return None;
        }
        self.used.set(true);
        Some(body)
    }

    pub fn read_path(&self) -> &'static str {
        if self.entry.operation == Operation::Forget {
            FORGET_READ_PATH
        } else {
            READ_PATH
        }
    }

    pub fn read_body(&self) -> Value {
        self.entry.lookup()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct SubmissionFact {
    id: String,
    request_id: String,
    event_id: String,
    event_version: i64,
    turn_id: String,
    generation: i64,
}

impl SubmissionFact {
    fn matches_impact(&self, row: &Value) -> bool {
        row["request_id"] == self.request_id
            && row["event_id"] == self.event_id
            && row["event_version"] == self.event_version
            && row["turn_id"] == self.turn_id
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Verified {
    status: Status,
    submission: Option<SubmissionFact>,
    teaching_request: Option<TeachingRequest>,
    scene_allowed: bool,
    forget_links: Option<DemonstrationLinkCounts>,
}

// Store::receipt_projection checks the live fact and returns metadata only.
// It binds the six-field original identity through the strict DTO digest. A
// read callback also requires the exact live attempt and current tab scope.
fn receipt(
    attempt: &Attempt,
    value: &Value,
    current: &ForgetOwner,
    read: bool,
) -> Option<Verified> {
    let entry = &attempt.entry;
    if value["schema_version"] != 2 || !readable(&entry.owner, current) {
        return None;
    }
    if !value["replayed"].is_boolean() || (read && value["replayed"] != true) {
        return None;
    }
    if entry.operation == Operation::Forget {
        let target = entry.forget_target.as_ref()?;
        let mut keys = vec![
            "schema_version",
            "confirmation_id",
            "identity",
            "mode",
            "target_id",
            "preview_digest",
            "status",
            "committed",
            "generation_after",
            "replayed",
            "impact",
        ];
        if !read && value["replayed"] == false && value.get("runtime_cleanup").is_some() {
            if !value["runtime_cleanup"].is_object() {
                return None;
            }
            keys.push("runtime_cleanup");
        }
        if !exact(value, &keys)
            || value["identity"] != entry.owner.wire()
            || value["confirmation_id"] != entry.nonce
            || value["mode"] != target["mode"]
            || value["target_id"] != target["target_id"]
            || value["preview_digest"] != target["preview_digest"]
            || value["status"] != "committed"
            || value["committed"] != true
            || value["generation_after"].as_i64()? < entry.owner.generation
            || !valid_recovery_impact(
                &value["impact"],
                target["mode"].as_str()?,
                target["target_id"].as_str()?,
                &entry.owner,
                attempt.selected_source_version,
            )
        {
            return None;
        }
        return Some(Verified {
            status: Status::Accepted,
            submission: None,
            teaching_request: None,
            scene_allowed: false,
            forget_links: DemonstrationLinkCounts::from_impact(&value["impact"]),
        });
    }
    let keys = [
        "schema_version",
        "submission_id",
        "client_submission_id",
        "kind",
        "payload_digest",
        "original_generation",
        "generation",
        "request_id",
        "event_id",
        "event_version",
        "turn_id",
        "status",
        "teaching",
        "replayed",
    ];
    if !exact(value, &keys)
        || value["kind"] != entry.operation.name()
        || value["client_submission_id"] != entry.nonce
        || value["payload_digest"] != entry.digest
        || value["original_generation"] != entry.owner.generation
        || !["submission_id", "request_id", "event_id", "turn_id"]
            .iter()
            .all(|key| value[*key].as_str().is_some_and(|id| valid_token(id, 96)))
        || value["event_version"].as_i64()? <= 0
        || !exact(&value["teaching"], &["state"])
    {
        return None;
    }
    let delta = value["generation"]
        .as_i64()?
        .checked_sub(entry.owner.generation)?;
    match entry.operation {
        Operation::Turn
            if matches!(delta, 1 | 2)
                && matches!(
                    value["teaching"]["state"].as_str(),
                    Some(
                        "pending"
                            | "claimed"
                            | "sending"
                            | "completed"
                            | "failed"
                            | "cancelled"
                            | "unknown"
                            | "revoked"
                    )
                ) => {}
        Operation::Answer if delta == 0 && value["teaching"]["state"] == "not_requested" => {}
        _ => return None,
    }
    let status = match value["status"].as_str()? {
        "accepted" => Status::Accepted,
        "revoked"
            if entry.operation == Operation::Turn && value["teaching"]["state"] != "revoked" =>
        {
            return None;
        }
        "revoked" => Status::Revoked,
        _ => return None,
    };
    let teaching_request = if status == Status::Accepted && entry.operation == Operation::Turn {
        TeachingRequest::from_receipt(&entry.owner, value)
    } else {
        None
    };
    let scene_allowed = teaching_request.is_some() && value["teaching"]["state"] != "revoked";
    Some(Verified {
        status,
        submission: Some(SubmissionFact {
            id: value["submission_id"].as_str()?.to_owned(),
            request_id: value["request_id"].as_str()?.to_owned(),
            event_id: value["event_id"].as_str()?.to_owned(),
            event_version: value["event_version"].as_i64()?,
            turn_id: value["turn_id"].as_str()?.to_owned(),
            generation: value["generation"].as_i64()?,
        }),
        teaching_request,
        scene_allowed,
        forget_links: None,
    })
}

pub struct Recovery {
    operation: Operation,
    store: Rc<dyn Store>,
    owner: Option<ForgetOwner>,
    entry: Option<Entry>,
    status: Option<Status>,
    // A transient read failure hides the outcome but keeps the immutable
    // receipt identifiers available for the next comparison in this tab.
    verified: Option<Verified>,
    withdrawal_confirmed: bool,
    unreadable: bool,
    volatile_read: bool,
    write: Option<Rc<Cell<bool>>>,
    read: Option<Rc<Cell<bool>>>,
}

impl Recovery {
    pub fn new(operation: Operation) -> Self {
        Self::with_store(operation, Rc::new(BrowserStore))
    }

    fn with_store(operation: Operation, store: Rc<dyn Store>) -> Self {
        Self {
            operation,
            store,
            owner: None,
            entry: None,
            status: None,
            verified: None,
            withdrawal_confirmed: false,
            unreadable: false,
            volatile_read: false,
            write: None,
            read: None,
        }
    }

    pub fn status(&self) -> Option<Status> {
        self.status
    }
    pub fn nonce(&self) -> Option<&str> {
        self.entry.as_ref().map(|entry| entry.nonce.as_str())
    }
    fn current_receipt(&self) -> Option<&Verified> {
        self.verified
            .as_ref()
            .filter(|v| self.status == Some(v.status))
    }
    pub fn result_id(&self) -> Option<&str> {
        let verified = self
            .current_receipt()
            .filter(|v| v.status == Status::Accepted)?;
        if self.operation == Operation::Forget && self.negotiated() {
            return self.nonce();
        }
        Some(&verified.submission.as_ref()?.id)
    }
    pub(crate) fn teaching_request(&self) -> Option<&TeachingRequest> {
        self.current_receipt()?.teaching_request.as_ref()
    }
    pub(crate) fn forget_demonstration_impact(&self, english: bool) -> Option<String> {
        let counts = self
            .current_receipt()?
            .forget_links
            .as_ref()?
            .summary(english);
        Some(if english {
            format!("Affected demonstration links — {counts}.")
        } else {
            format!("受影响的演示关联{counts}。")
        })
    }
    pub(crate) fn teaching_scene_origin(&self, current: &ForgetOwner) -> Option<(String, Value)> {
        let entry = self.entry.as_ref()?;
        let fact = self
            .current_receipt()
            .filter(|v| v.scene_allowed)?
            .submission
            .as_ref()?;
        (self.owner.as_ref().is_some_and(|last| readable(last, current))
            && current.generation == fact.generation)
            .then(|| (fact.request_id.clone(), json!({"client_submission_id":entry.nonce,"original_generation":entry.owner.generation})))
    }
    pub(crate) fn answer_event(&self) -> Option<(&str, i64)> {
        let fact = self.current_receipt()?.submission.as_ref()?;
        (self.operation == Operation::Answer)
            .then_some((fact.event_id.as_str(), fact.event_version))
    }
    pub(crate) fn read_checkpoint_warning(&self, english: bool) -> Option<&'static str> {
        self.volatile_read.then_some(if english {
            "Keep this tab open to check the receipt. Your browser could not keep its reference after a reload."
        } else {
            "请保留这个标签页以核对原回执。浏览器未能保存刷新后找回它所需的信息。"
        })
    }
    pub(crate) fn matches_forget_selection(&self, selection: &ForgetSelection) -> bool {
        self.entry.as_ref().is_some_and(|entry| {
            readable(&entry.owner, &selection.owner)
                && entry.forget_target.as_ref().is_some_and(|target| {
                    target["mode"] == selection.root.operation()
                        && target["target_id"] == selection.root.id()
                })
        })
    }
    pub fn negotiated(&self) -> bool {
        self.entry.as_ref().is_some_and(|entry| entry.negotiated)
    }
    pub fn can_read(&self) -> bool {
        self.status.is_some_and(Status::unresolved)
            && self.negotiated()
            && self.write.is_none()
            && self.read.is_none()
    }

    fn tab_key(&self, owner: &ForgetOwner) -> String {
        format!("{TAB_PREFIX}{}", scope(self.operation, owner))
    }

    fn invalidate(slot: &mut Option<Rc<Cell<bool>>>) {
        if let Some(live) = slot.take() {
            live.set(false);
        }
    }

    fn reset(&mut self) {
        Self::invalidate(&mut self.write);
        Self::invalidate(&mut self.read);
        self.owner = None;
        self.unreadable = false;
        self.volatile_read = false;
        self.entry = None;
        self.status = None;
        self.verified = None;
        self.withdrawal_confirmed = false;
    }

    /// Same-activity poll bumps can be the effect of the write currently in
    /// flight. A switch away and back must still invalidate both old attempts.
    pub fn restore(&mut self, owner: &ForgetOwner) -> Result<(), RecoveryError> {
        if !owner.valid() {
            self.reset();
            return Err(RecoveryError::Invalid);
        }
        if self.owner.as_ref() == Some(owner) {
            return if self.unreadable {
                Err(RecoveryError::Invalid)
            } else {
                Ok(())
            };
        }
        // A different epoch has its own checkpoint, even within the same
        // session and activity. A lower generation is stale only in this scope.
        if let Some(previous) = self
            .owner
            .as_ref()
            .filter(|previous| previous.same_scope(owner))
        {
            if owner.generation < previous.generation {
                return Err(RecoveryError::Invalid);
            }

            Self::invalidate(&mut self.read);
            // A completed result describes the receipt at confirmation time.
            // A later poll by itself neither revokes it nor reopens its write.
            self.owner = Some(owner.clone());
            return if self.unreadable {
                Err(RecoveryError::Invalid)
            } else {
                Ok(())
            };
        }
        self.reset();
        self.store.prepare_tab()?;
        let raw = self.store.get(Area::Tab, &self.tab_key(owner))?;
        self.owner = Some(owner.clone());
        if let Some(raw) = raw {
            self.status = Some(Status::Unknown);
            self.entry = Entry::parse(&raw, self.operation, owner);
            if self.entry.is_none() {
                self.unreadable = true;
                return Err(RecoveryError::Invalid);
            }
        }
        Ok(())
    }

    /// A verified forget commit lists the receipts withdrawn by its transaction.
    /// Retire callbacks started before it, then check the original receipt again.
    pub(crate) fn reconcile_withdrawal(&mut self, current: &ForgetOwner, impact: &Value) -> bool {
        let Some(entry) = &self.entry else {
            return false;
        };
        if self.operation == Operation::Forget
            || !entry.negotiated
            || self.status == Some(Status::Revoked)
            || !self
                .owner
                .as_ref()
                .is_some_and(|last| readable(last, current))
            || !impact["submission_receipts"]
                .as_array()
                .is_some_and(|rows| {
                    rows.iter().any(|row| {
                        row["status"] == "accepted"
                            && row["client_submission_id"] == entry.nonce
                            && row["session_id"] == entry.owner.session_id
                            && row["activity_id"] == entry.owner.activity_id
                            && self
                                .verified
                                .as_ref()
                                .and_then(|v| v.submission.as_ref())
                                .is_none_or(|fact| fact.matches_impact(row))
                    })
                })
        {
            return false;
        }
        self.owner = Some(current.clone());
        Self::invalidate(&mut self.write);
        Self::invalidate(&mut self.read);
        self.withdrawal_confirmed = true;
        self.keep_for_read();
        self.apply(None);
        true
    }

    /// After a closed tab, the user can explicitly pick a saved intent. A
    /// newly opened tab never takes ownership of somebody else's write.
    pub fn saved_intents(&self, owner: &ForgetOwner) -> Result<Vec<SavedIntent>, RecoveryError> {
        if !owner.valid() {
            return Err(RecoveryError::Invalid);
        }
        self.store.prepare_tab()?;
        let scope = scope(self.operation, owner);
        let mut entries = Vec::new();
        for (area, prefix) in [(Area::Device, DEVICE_PREFIX), (Area::Tab, CHOICE_PREFIX)] {
            let prefix = format!("{prefix}{scope}/");
            for key in self
                .store
                .keys(area)?
                .into_iter()
                .filter(|key| key.starts_with(&prefix))
            {
                if let Some(entry) = self
                    .store
                    .get(area, &key)?
                    .and_then(|raw| Entry::parse(&raw, self.operation, owner))
                {
                    let correct_key = if area == Area::Device {
                        entry.device_key()
                    } else {
                        entry.choice_key()
                    };
                    let saved = SavedIntent(entry);
                    if key == correct_key && !entries.contains(&saved) {
                        entries.push(saved);
                    }
                }
            }
        }
        entries.sort_by(|a, b| {
            b.created_ms()
                .cmp(&a.created_ms())
                .then_with(|| a.nonce().cmp(b.nonce()))
        });
        Ok(entries)
    }

    pub fn select_saved(
        &mut self,
        owner: &ForgetOwner,
        saved: &SavedIntent,
    ) -> Result<(), RecoveryError> {
        self.restore(owner)?;
        if self.write.is_some()
            || (self.read.is_some() && self.status != Some(Status::Accepted))
            || (self.status.is_some_and(Status::unresolved)
                && self.entry.as_ref().is_some_and(|e| e != &saved.0))
        {
            return Err(RecoveryError::Busy);
        }
        let entry = &saved.0;
        let raw = entry.stored();
        if entry.operation != self.operation
            || !readable(&entry.owner, owner)
            || (self
                .store
                .get(Area::Device, &entry.device_key())?
                .as_deref()
                != Some(&raw)
                && self.store.get(Area::Tab, &entry.choice_key())?.as_deref() != Some(&raw))
        {
            return Err(RecoveryError::Invalid);
        }
        self.check_tab_checkpoint(owner)?;
        // The record was just verified in device storage or the detached
        // choices. A denied tab write still permits this explicit status read.
        let _ = self.store.put(Area::Tab, &self.tab_key(owner), &raw);
        Self::invalidate(&mut self.read);
        if self.entry.as_ref() != Some(entry) {
            self.verified = None;
            self.withdrawal_confirmed = false;
        }
        self.entry = Some(entry.clone());
        self.status = Some(Status::Unknown);
        self.volatile_read = false;
        Ok(())
    }

    pub fn begin(
        &mut self,
        owner: &ForgetOwner,
        nonce: &str,
        body: &Value,
        advertised: bool,
    ) -> Result<Attempt, RecoveryError> {
        self.restore(owner)?;
        // E v2 currently specifies only manually confirmed input. Continuous
        // voice keeps its original, authenticated loop tag and audio generation.
        let negotiated = advertised
            && (self.operation != Operation::Turn
                || (body.get("input_origin").is_some()
                    && body.get("voice_loop").is_none()
                    && body.get("recording_generation").is_none()));
        let dto = prepare(self.operation, owner, nonce, body, negotiated)
            .ok_or(RecoveryError::Invalid)?;
        let digest = hash(&dto).ok_or(RecoveryError::Invalid)?;
        if self.status.is_some_and(Status::unresolved) {
            return Err(RecoveryError::Busy);
        }
        if self.entry.as_ref().is_some_and(|e| e.nonce == nonce) {
            return Err(RecoveryError::Invalid);
        }
        self.check_tab_checkpoint(owner)?;
        let entry = Entry {
            operation: self.operation,
            owner: owner.clone(),
            nonce: nonce.into(),
            digest,
            negotiated,
            created_ms: now_ms(),
            forget_target: (negotiated && self.operation==Operation::Forget).then(||json!({"mode":dto["mode"],"target_id":dto["target_id"],"preview_digest":dto["preview_digest"]})),
        };
        let key = entry.device_key();
        // Even identical stored metadata is a previous action: only read it.
        if self.store.get(Area::Device, &key)?.is_some()
            || self.store.get(Area::Tab, &entry.choice_key())?.is_some()
        {
            return Err(RecoveryError::Invalid);
        }
        if self.entry.is_some() {
            self.dismiss()?;
        }
        let raw = entry.stored();
        self.store.put(Area::Device, &key, &raw)?;
        if let Err(error) = self.store.put(Area::Tab, &self.tab_key(owner), &raw) {
            let _ = self.store.remove(Area::Device, &key);
            return Err(error);
        }
        let live = Rc::new(Cell::new(true));
        self.write = Some(live.clone());
        self.entry = Some(entry.clone());
        self.status = Some(Status::Pending);
        self.verified = None;
        self.withdrawal_confirmed = false;
        Ok(Attempt {
            entry,
            current: owner.clone(),
            selected_source_version: None,
            live,
            write: true,
            used: Rc::default(),
        })
    }

    /// Two mounted components may have opened the same tab journal at
    /// different times. An older view cannot replace a newer pending pointer.
    fn check_tab_checkpoint(&self, owner: &ForgetOwner) -> Result<(), RecoveryError> {
        if let Some(raw) = self.store.get(Area::Tab, &self.tab_key(owner))? {
            if self
                .entry
                .as_ref()
                .is_none_or(|entry| raw != entry.stored())
            {
                return Err(RecoveryError::Busy);
            }
        }
        Ok(())
    }

    pub fn begin_read(&mut self, owner: &ForgetOwner, advertised: bool) -> Option<Attempt> {
        self.restore(owner).ok()?;
        if !advertised || !self.can_read() {
            return None;
        }
        if self.volatile_read {
            self.keep_for_read();
        }
        self.read_attempt(owner)
    }

    pub(crate) fn begin_selected_forget_read(
        &mut self,
        owner: &ForgetOwner,
        selection: &ForgetSelection,
        advertised: bool,
    ) -> Option<Attempt> {
        self.restore(owner).ok()?;
        if !self.matches_forget_selection(selection) {
            return None;
        }
        let mut attempt = self.begin_read(owner, advertised)?;
        // A dialog can still identify the chosen source version. An older
        // journal by itself has only the original target and preview digest.
        attempt.selected_source_version = selection.root.version();
        Some(attempt)
    }

    /// Verify that a previously saved answer or turn still has its source.
    /// A verified withdrawal in another tab may leave the generation unchanged.
    pub(crate) fn begin_accepted_read(
        &mut self,
        owner: &ForgetOwner,
        advertised: bool,
    ) -> Option<Attempt> {
        self.restore(owner).ok()?;
        if !advertised
            || self.operation == Operation::Forget
            || !self.negotiated()
            || self.status != Some(Status::Accepted)
            || self.write.is_some()
            || self.read.is_some()
        {
            return None;
        }
        self.read_attempt(owner)
    }

    pub(crate) fn cancel_accepted_read(&mut self) {
        if self.status == Some(Status::Accepted) {
            Self::invalidate(&mut self.read);
        }
    }

    /// An activity's evidence changed, but this notice does not identify which
    /// receipt was withdrawn. Retire an older read and verify the same intent
    /// again without treating the notice itself as a revoked receipt.
    pub(crate) fn invalidate_read_result(&mut self) -> bool {
        if self.operation == Operation::Forget
            || !self.negotiated()
            || self.write.is_some()
            || !matches!(self.status, Some(Status::Accepted | Status::Unknown))
        {
            return false;
        }
        Self::invalidate(&mut self.read);
        self.keep_for_read();
        self.apply(None);
        true
    }

    fn read_attempt(&mut self, owner: &ForgetOwner) -> Option<Attempt> {
        let entry = self.entry.clone()?;
        let live = Rc::new(Cell::new(true));
        self.read = Some(live.clone());
        Some(Attempt {
            entry,
            current: owner.clone(),
            selected_source_version: None,
            live,
            write: false,
            used: Rc::default(),
        })
    }

    fn is_attempt(&self, attempt: &Attempt, write: bool) -> bool {
        let slot = if write { &self.write } else { &self.read };
        write == attempt.write
            && attempt.live()
            && self.entry.as_ref() == Some(&attempt.entry)
            && slot
                .as_ref()
                .is_some_and(|live| Rc::ptr_eq(live, &attempt.live))
    }

    fn apply(&mut self, value: Option<Verified>) {
        let status = value.as_ref().map_or(Status::Unknown, |v| v.status);
        self.status = Some(status);
        if let Some(verified) = value {
            self.withdrawal_confirmed |= status == Status::Revoked;
            self.verified = Some(verified);
        }
        if !status.unresolved() {
            self.volatile_read = false;
            if let Some(entry) = &self.entry {
                // The server result is authoritative even when cleanup fails.
                // Any leftover metadata is text-free and reopens as unknown.
                let _ = self.remove_entry(entry);
            }
        }
    }

    pub fn finish_write(
        &mut self,
        attempt: &Attempt,
        verified_legacy: bool,
        reply: Option<&Value>,
    ) -> bool {
        if !self.is_attempt(attempt, true) {
            return false;
        }
        Self::invalidate(&mut self.write);
        let verified = if attempt.advertised() {
            reply
                .and_then(|value| receipt(attempt, value, self.owner.as_ref()?, false))
                .filter(|v| {
                    v.status != Status::Accepted
                        || reply
                            .and_then(|r| {
                                r[if self.operation == Operation::Forget {
                                    "generation_after"
                                } else {
                                    "generation"
                                }]
                                .as_i64()
                            })
                            .zip(self.owner.as_ref())
                            .is_some_and(|(result, now)| result >= now.generation)
                })
        } else if verified_legacy
            && reply.is_some()
            && self
                .owner
                .as_ref()
                .is_some_and(|now| now.learner_epoch == attempt.entry.owner.learner_epoch)
        {
            Some(Verified {
                status: Status::Accepted,
                submission: None,
                teaching_request: None,
                scene_allowed: false,
                forget_links: None,
            })
        } else {
            None
        };
        self.apply(verified);
        true
    }

    pub fn finish_read(&mut self, attempt: &Attempt, status: u16, reply: &Value) -> bool {
        if !self.is_attempt(attempt, false) || self.owner.as_ref() != Some(&attempt.current) {
            return false;
        }
        Self::invalidate(&mut self.read);
        let verified = (status == 200)
            .then(|| receipt(attempt, reply, &attempt.current, true))
            .flatten()
            .filter(|v| !self.withdrawal_confirmed || v.status == Status::Revoked)
            .filter(|v| {
                self.verified
                    .as_ref()
                    .and_then(|old| old.submission.as_ref())
                    .is_none_or(|old| v.submission.as_ref() == Some(old))
            });
        if verified.is_none() && self.status == Some(Status::Accepted) {
            self.keep_for_read();
        }
        self.apply(verified);
        true
    }

    /// Preserve the original, text-free lookup before starting an uncertain
    /// recheck. A different mounted component may own this tab's newest pointer.
    fn keep_for_read(&mut self) {
        let Some(entry) = &self.entry else { return };
        let raw = entry.stored();
        let keep = |area, key: &str| match self.store.get(area, key) {
            Ok(Some(present)) => present == raw,
            Ok(None) => self.store.put(area, key, &raw).is_ok(),
            Err(_) => false,
        };
        let on_device = keep(Area::Device, &entry.device_key());
        let in_tab = keep(Area::Tab, &self.tab_key(&entry.owner));
        self.volatile_read = !(in_tab || on_device || keep(Area::Tab, &entry.choice_key()));
    }

    fn remove_entry(&self, entry: &Entry) -> Result<(), RecoveryError> {
        let raw = entry.stored();
        for (area, key) in [
            (Area::Device, entry.device_key()),
            (Area::Tab, self.tab_key(&entry.owner)),
            (Area::Tab, entry.choice_key()),
        ] {
            if self.store.get(area, &key)?.as_deref() == Some(raw.as_str()) {
                self.store.remove(area, &key)?;
            }
        }
        Ok(())
    }

    /// Retire this original write when dispatch was skipped or its exact
    /// synchronous local-command reply arrived. A caller may receive either
    /// after the UI switched scope. Neither case confirms a saved submission.
    pub fn retire_original(&mut self, attempt: &Attempt) -> Result<(), RecoveryError> {
        if !attempt.write || attempt.entry.operation != self.operation {
            return Err(RecoveryError::Invalid);
        }
        if self.entry.as_ref() == Some(&attempt.entry) {
            // A storage exception must not leave a queued original write live.
            Self::invalidate(&mut self.write);
            Self::invalidate(&mut self.read);
            self.status = Some(Status::Unknown);
            self.verified = None;
            self.dismiss()
        } else {
            self.remove_entry(&attempt.entry)
        }
    }

    /// Release only this nonce. The server operation is unaffected.
    pub fn dismiss(&mut self) -> Result<(), RecoveryError> {
        if let Some(entry) = &self.entry {
            self.remove_entry(entry)?;
        } else if self.unreadable {
            if let Some(owner) = &self.owner {
                self.store.remove(Area::Tab, &self.tab_key(owner))?;
            }
        }
        self.unreadable = false;
        self.volatile_read = false;
        Self::invalidate(&mut self.write);
        Self::invalidate(&mut self.read);
        self.entry = None;
        self.status = None;
        self.verified = None;
        self.withdrawal_confirmed = false;
        Ok(())
    }
}

impl Drop for Recovery {
    fn drop(&mut self) {
        Self::invalidate(&mut self.write);
        Self::invalidate(&mut self.read);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    type Items = Rc<RefCell<BTreeMap<String, String>>>;

    #[derive(Default)]
    struct TestStore {
        tab: Items,
        device: Items,
        fail_tab: Cell<bool>,
        fail_device: Cell<bool>,
        fail_remove_tab: Cell<bool>,
    }
    impl TestStore {
        fn items(&self, area: Area) -> &Items {
            match area {
                Area::Tab => &self.tab,
                Area::Device => &self.device,
            }
        }
        fn another_tab(&self) -> Rc<Self> {
            Rc::new(Self {
                device: self.device.clone(),
                ..Self::default()
            })
        }
    }
    impl Store for TestStore {
        fn get(&self, area: Area, key: &str) -> Result<Option<String>, RecoveryError> {
            Ok(self.items(area).borrow().get(key).cloned())
        }
        fn put(&self, area: Area, key: &str, value: &str) -> Result<(), RecoveryError> {
            if area == Area::Tab && self.fail_tab.get()
                || area == Area::Device && self.fail_device.get()
            {
                return Err(RecoveryError::Storage);
            }
            self.items(area)
                .borrow_mut()
                .insert(key.into(), value.into());
            Ok(())
        }
        fn remove(&self, area: Area, key: &str) -> Result<(), RecoveryError> {
            if area == Area::Tab && self.fail_remove_tab.get() {
                return Err(RecoveryError::Storage);
            }
            self.items(area).borrow_mut().remove(key);
            Ok(())
        }
        fn keys(&self, area: Area) -> Result<Vec<String>, RecoveryError> {
            Ok(self.items(area).borrow().keys().cloned().collect())
        }
    }

    fn original() -> ForgetOwner {
        ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "child-a".into(),
            learner_epoch: 3,
            session_id: "s1".into(),
            activity_id: "a1".into(),
            generation: 7,
        }
    }
    fn turn() -> Value {
        json!({"client_submission_id":"turn-01","text":"  海风\n","auto_speak":false,"expected_generation":7,"input_origin":{"kind":"typed"}})
    }
    fn response(a: &Attempt, state: &str, result: Value) -> Value {
        let id = result["result_id"].as_str().unwrap_or("submission-one");
        let generation = result["generation"]
            .as_i64()
            .unwrap_or(a.current.generation);
        if a.entry.operation == Operation::Forget {
            let mut rec = a.read_body();
            rec["status"] = json!(state);
            rec["committed"] = json!(state == "committed");
            rec["generation_after"] = json!(generation);
            rec["replayed"] = json!(true);
            let mut impact = json!({"affected_turns":[]});
            for (key, _, _) in crate::forget_preview_state::IMPACT_FIELDS
                .iter()
                .chain(crate::forget_preview_state::EXTENDED_IMPACT_FIELDS)
            {
                impact[*key] = json!([]);
            }
            impact["source_event_ids"] = json!([rec["target_id"].clone()]);
            rec["impact"] = impact;
            return rec;
        }
        json!({"schema_version":2,"kind":a.entry.operation.name(),"client_submission_id":a.entry.nonce,"payload_digest":a.entry.digest,
            "original_generation":a.entry.owner.generation, "generation":generation,"status":state,
            "submission_id":id,"request_id":"request-1","event_id":"event-1","event_version":1,"turn_id":"turn-a",
            "replayed":true,"teaching":{"state":if a.entry.operation==Operation::Answer {"not_requested"} else if state=="revoked" {"revoked"} else {"pending"}}})
    }
    fn wait_for_read(recovery: &mut Recovery, owner: &ForgetOwner) -> Attempt {
        let write = recovery.begin(owner, "turn-01", &turn(), true).unwrap();
        assert!(write.write_body(&turn()).is_some());
        assert!(recovery.finish_write(&write, false, None));
        recovery.begin_read(owner, true).unwrap()
    }

    #[test]
    fn sha_vectors_and_unicode_digest_match_the_documented_wire() {
        assert_eq!(
            sha256(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            request_digest(Operation::Turn, &original(), "turn-01", &turn()).as_deref(),
            Some("59955a0b51de04b2ef3ac35a3f1d8086dfeb665805b6e79e141a98d5b5e0603d")
        );
        let mut altered = turn();
        altered["text"] = json!("海风");
        assert_ne!(
            request_digest(Operation::Turn, &original(), "turn-01", &turn()),
            request_digest(Operation::Turn, &original(), "turn-01", &altered)
        );
        altered["option"] = json!(0.5);
        assert!(request_digest(Operation::Turn, &original(), "turn-01", &altered).is_none());
    }

    #[test]
    fn browser_refusal_blocks_dispatch_and_corrupt_metadata_has_a_scoped_repair() {
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        store.fail_tab.set(true);
        assert_eq!(
            flow.begin(&original(), "turn-01", &turn(), true)
                .unwrap_err(),
            RecoveryError::Storage
        );
        assert_eq!(flow.status(), None);
        assert!(store.device.borrow().is_empty());
        store.fail_tab.set(false);
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        store
            .put(
                Area::Tab,
                &flow.tab_key(&original()),
                "old or malformed data",
            )
            .unwrap();
        assert_eq!(flow.restore(&original()), Err(RecoveryError::Invalid));
        assert_eq!(flow.status(), Some(Status::Unknown));
        assert!(flow.begin(&original(), "turn-01", &turn(), true).is_err());
        let mut foreign = original();
        foreign.learner_id = "sibling".into();
        flow.restore(&foreign).unwrap();
        assert_eq!(flow.status(), None);
        assert_eq!(flow.restore(&original()), Err(RecoveryError::Invalid));
        flow.dismiss().unwrap();
        assert!(flow.begin(&original(), "turn-01", &turn(), true).is_ok());
    }

    #[test]
    fn one_write_claim_cannot_substitute_content_or_origins_and_v1_never_probes() {
        let mut flow = Recovery::with_store(Operation::Turn, Rc::new(TestStore::default()));
        let old = flow.begin(&original(), "turn-01", &turn(), false).unwrap();
        let mut altered = turn();
        altered["input_origin"] = json!({"kind":"reviewed_text"});
        assert!(old.write_body(&altered).is_none());
        assert_eq!(old.write_body(&turn()).unwrap(), turn());
        assert!(old.clone().write_body(&turn()).is_none());
        assert!(flow.finish_write(&old, false, Some(&json!({"detail":"duplicate"}))));
        assert_eq!(flow.status(), Some(Status::Unknown));
        assert!(flow.begin_read(&original(), true).is_none());
        assert_eq!(
            flow.begin(&original(), "turn-01", &altered, false)
                .unwrap_err(),
            RecoveryError::Busy
        );
    }

    #[test]
    fn refresh_keeps_only_metadata_then_reads_the_bound_result_across_its_own_generation() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let write = flow.begin(&owner, "turn-01", &turn(), true).unwrap();
        assert_eq!(
            write.write_body(&turn()).unwrap(),
            json!({"schema_version":2,"identity":owner.wire(),"client_submission_id":"turn-01","text":"  海风\n","input_origin":{"kind":"typed"},"auto_speak":false})
        );
        for area in [Area::Tab, Area::Device] {
            for raw in store.items(area).borrow().values() {
                assert!(
                    !raw.contains("海风")
                        && !raw.contains("input_origin")
                        && !raw.contains("receipt_id")
                );
            }
        }
        drop(flow);
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let mut current = owner.clone();
        current.generation += 1;
        flow.restore(&current).unwrap();
        assert_eq!(flow.status(), Some(Status::Unknown));
        let read = flow.begin_read(&current, true).unwrap();
        assert!(read.write_body(&turn()).is_none());
        assert_eq!(read.read_path(), READ_PATH);
        assert_eq!(
            read.read_body(),
            json!({"schema_version":2,"identity":owner.wire(),"client_submission_id":"turn-01"})
        );
        let receipt = response(
            &read,
            "accepted",
            json!({"result_id":"request-1","generation":8}),
        );
        assert!(flow.finish_read(&read, 200, &receipt));
        assert_eq!(flow.result_id(), Some("request-1"));
        assert_eq!(flow.status(), Some(Status::Accepted));
        assert!(store.tab.borrow().is_empty() && store.device.borrow().is_empty());
        current.generation += 1;
        flow.restore(&current).unwrap();
        assert_eq!(flow.status(), Some(Status::Accepted));
    }

    #[test]
    fn read_rejects_bad_envelopes_and_old_callbacks_after_a_to_b_to_a() {
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, Rc::new(TestStore::default()));
        let stale_read = wait_for_read(&mut flow, &owner);
        let current = ForgetOwner {
            generation: 8,
            ..owner.clone()
        };
        flow.restore(&current).unwrap();
        assert!(!stale_read.live());
        let mut read = flow.begin_read(&current, true).unwrap();
        for (path, replacement) in [
            ("/original_generation", json!(6)),
            ("/payload_digest", json!("wrong")),
            ("/teaching/state", json!("unverified")),
            ("/turn_id", Value::Null),
            ("/event_version", json!(0)),
            ("/client_submission_id", json!("other")),
            ("/status", json!("not_known")),
            ("/generation", json!(10)),
            ("/replayed", json!(false)),
        ] {
            let mut value = response(&read, "accepted", json!({"result_id":"r1","generation":8}));
            *value.pointer_mut(path).unwrap() = replacement;
            assert!(flow.finish_read(&read, 200, &value));
            assert_eq!(flow.status(), Some(Status::Unknown));
            read = flow.begin_read(&current, true).unwrap();
        }
        let mut value = response(&read, "revoked", Value::Null);
        value["old_text"] = json!("must never be read from a revoked response");
        assert!(flow.finish_read(&read, 200, &value));
        assert_eq!(flow.status(), Some(Status::Unknown));
        let read = flow.begin_read(&current, true).unwrap();
        let mut other = current.clone();
        other.activity_id = "another".into();
        flow.restore(&other).unwrap();
        flow.restore(&current).unwrap();
        let fresh = flow.begin_read(&current, true).unwrap();
        assert!(!flow.finish_read(
            &read,
            200,
            &response(
                &read,
                "accepted",
                json!({"result_id":"late","generation":7})
            )
        ));
        assert!(flow.finish_read(&fresh, 200, &response(&fresh, "revoked", Value::Null)));
        assert_eq!(flow.status(), Some(Status::Revoked));
        assert_eq!(flow.result_id(), None);
    }

    #[test]
    fn two_tabs_with_same_forget_preview_recover_only_their_own_outcome() {
        let store = Rc::new(TestStore::default());
        let other = store.another_tab();
        let owner = original();
        let body = json!({"identity":owner.wire(),"mode":"withdraw_source","target_id":"evt-x","learner_epoch":3,"preview_digest":"a".repeat(64)});
        let mut a = Recovery::with_store(Operation::Forget, store.clone());
        let mut b = Recovery::with_store(Operation::Forget, other.clone());
        let first = a.begin(&owner, "forget-a", &body, true).unwrap();
        assert!(first.write_body(&body).is_some());
        b.restore(&owner).unwrap();
        assert_eq!(b.status(), None);
        let second = b.begin(&owner, "forget-b", &body, true).unwrap();
        assert!(second.write_body(&body).is_some());
        a.finish_write(&first, false, None);
        b.finish_write(&second, false, None);
        let a_read = a.begin_read(&owner, true).unwrap();
        let b_read = b.begin_read(&owner, true).unwrap();
        assert_eq!(a_read.read_path(), FORGET_READ_PATH);
        assert_eq!(
            a_read.read_body(),
            json!({"schema_version":2,"identity":owner.wire(),"confirmation_id":"forget-a","mode":"withdraw_source","target_id":"evt-x","preview_digest":"a".repeat(64)})
        );
        let a_receipt = response(&a_read, "committed", json!({"generation":7}));
        assert!(b.finish_read(&b_read, 200, &a_receipt));
        assert_eq!(b.status(), Some(Status::Unknown));
        assert!(a.finish_read(&a_read, 200, &a_receipt));
        assert_eq!(a.status(), Some(Status::Accepted));
        let b_read = b.begin_read(&owner, true).unwrap();
        let mut not_found = b_read.read_body();
        not_found["status"] = json!("not_found");
        assert!(b.finish_read(&b_read, 200, &not_found));
        assert_eq!(b.status(), Some(Status::Unknown));
        let b_read = b.begin_read(&owner, true).unwrap();
        assert!(b.finish_read(&b_read, 409, &json!({"code":"target_unavailable"})));
        assert_eq!(b.status(), Some(Status::Unknown));
    }

    #[test]
    fn a_new_tab_must_select_a_saved_intent_and_can_only_read_it() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut a = Recovery::with_store(Operation::Turn, store.clone());
        let _read = wait_for_read(&mut a, &owner);
        let mut other = Recovery::with_store(Operation::Turn, store.another_tab());
        other.restore(&owner).unwrap();
        assert!(other.begin_read(&owner, true).is_none());
        let entries = other.saved_intents(&owner).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].generation(), 7);
        let mut sibling = owner.clone();
        sibling.learner_id = "sibling".into();
        assert!(other.saved_intents(&sibling).unwrap().is_empty());
        assert!(other.select_saved(&sibling, &entries[0]).is_err());
        other.select_saved(&owner, &entries[0]).unwrap();
        let read = other.begin_read(&owner, true).unwrap();
        assert!(!read.write);
        assert!(read.write_body(&turn()).is_none());
    }

    #[test]
    fn copied_session_storage_requires_selection_and_preserves_the_openers_journal() {
        let original_tab = Rc::new(TestStore::default());
        let owner = original();
        let original_history = vec!["original-page".to_owned()];
        prepare_history(
            &*original_tab,
            Some(("original-page", &original_history)),
            false,
        )
        .unwrap();
        let mut writer = Recovery::with_store(Operation::Turn, original_tab.clone());
        let original_read = wait_for_read(&mut writer, &owner);
        let tab_key = writer.tab_key(&owner);
        let pointer = original_tab.get(Area::Tab, &tab_key).unwrap().unwrap();

        let copy = original_tab.another_tab();
        *copy.tab.borrow_mut() = original_tab.tab.borrow().clone();
        let new_history = vec!["new-window".to_owned()];
        prepare_history(&*copy, Some(("new-window", &new_history)), false).unwrap();
        let mut reader = Recovery::with_store(Operation::Turn, copy.clone());
        assert!(reader.begin_read(&owner, true).is_none());
        assert_eq!(copy.get(Area::Tab, &tab_key).unwrap(), None);
        assert_eq!(
            original_tab.get(Area::Tab, &tab_key).unwrap(),
            Some(pointer.clone())
        );
        assert!(original_read.live());
        let entries = reader.saved_intents(&owner).unwrap();
        assert_eq!(entries.len(), 1);
        // Even if the other tab closes its device-wide reminder, this tab still
        // has its copied metadata as an explicit read-only choice.
        original_tab
            .remove(Area::Device, &entries[0].0.device_key())
            .unwrap();
        let mut changed = turn();
        changed["text"] = json!("different body");
        assert_eq!(
            reader.begin(&owner, "turn-01", &changed, true).unwrap_err(),
            RecoveryError::Invalid
        );
        reader.select_saved(&owner, &entries[0]).unwrap();
        let read = reader.begin_read(&owner, true).unwrap();
        assert!(read.write_body(&turn()).is_none());
        assert_eq!(read.read_body(), original_read.read_body());
        prepare_history(&*copy, Some(("new-window", &new_history)), true).unwrap();
        assert_eq!(
            copy.get(Area::Tab, &tab_key).unwrap(),
            Some(pointer.clone())
        );
        prepare_history(&*original_tab, None, true).unwrap();
        assert_eq!(
            original_tab.get(Area::Tab, &tab_key).unwrap(),
            Some(pointer)
        );
    }

    #[test]
    fn stale_mounted_observer_cannot_displace_an_in_flight_tab_pointer() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut observer = Recovery::with_store(Operation::Turn, store.clone());
        observer.restore(&owner).unwrap();
        let mut writer = Recovery::with_store(Operation::Turn, store.clone());
        let write = writer.begin(&owner, "turn-01", &turn(), true).unwrap();
        let mut second_body = turn();
        second_body["client_submission_id"] = json!("turn-two");
        assert_eq!(
            observer
                .begin(&owner, "turn-two", &second_body, true)
                .unwrap_err(),
            RecoveryError::Busy
        );
        let saved = writer.saved_intents(&owner).unwrap().pop().unwrap();
        assert_eq!(
            writer.select_saved(&owner, &saved),
            Err(RecoveryError::Busy)
        );
        assert!(write.write_body(&turn()).is_some());
        assert_eq!(
            store.get(Area::Tab, &writer.tab_key(&owner)).unwrap(),
            Some(write.entry.stored())
        );
    }

    #[test]
    fn withdrawal_rechecks_the_accepted_receipt_and_retires_older_results() {
        let owner = original();
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let first = wait_for_read(&mut flow, &owner);
        let saved = response(&first, "accepted", json!({"generation":8}));
        assert!(flow.finish_read(&first, 200, &saved));
        assert!(flow.teaching_request().is_some());
        let current = ForgetOwner {
            generation: 8,
            ..owner.clone()
        };
        assert_eq!(
            flow.teaching_scene_origin(&current),
            Some((
                "request-1".into(),
                json!({"client_submission_id":"turn-01","original_generation":7})
            ))
        );
        assert_ne!(flow.result_id(), Some("request-1"));
        assert!(flow.teaching_scene_origin(&owner).is_none());
        let row = json!({"request_id":"request-1","client_submission_id":"turn-01","session_id":"s1","activity_id":"a1",
            "event_id":"event-1","event_version":1,"turn_id":"turn-a","status":"accepted"});
        assert!(!flow.reconcile_withdrawal(&owner, &json!({"teaching_outbox":[row]})));
        let mut other = owner.clone();
        other.activity_id = "a2".into();
        let impact = json!({"submission_receipts":[row]});
        assert!(!flow.reconcile_withdrawal(&other, &impact));
        let mut unrelated = impact.clone();
        unrelated["submission_receipts"][0]["event_version"] = json!(2);
        assert!(!flow.reconcile_withdrawal(&owner, &unrelated));
        assert_eq!(flow.status(), Some(Status::Accepted));
        assert!(flow.reconcile_withdrawal(&owner, &impact));
        assert_eq!(flow.status(), Some(Status::Unknown));
        let mut reloaded = Recovery::with_store(Operation::Turn, store.clone());
        let resumed = reloaded.begin_read(&owner, true).unwrap();
        assert_eq!(resumed.read_body(), first.read_body());
        assert_eq!(resumed.entry.digest, first.entry.digest);
        assert!(resumed.write_body(&turn()).is_none());
        assert!(!store.tab.borrow().values().any(|raw| raw.contains("海风")));
        assert!(flow.teaching_request().is_none());
        assert!(flow.teaching_scene_origin(&current).is_none());
        let stale = flow.begin_read(&owner, true).unwrap();
        assert!(flow.reconcile_withdrawal(&owner, &impact));
        assert!(!flow.finish_read(&stale, 200, &saved));
        let selected = flow.saved_intents(&owner).unwrap().pop().unwrap();
        flow.select_saved(&owner, &selected).unwrap();
        let after_withdrawal = flow.begin_read(&owner, true).unwrap();
        assert!(flow.finish_read(&after_withdrawal, 200, &saved));
        assert_eq!(flow.status(), Some(Status::Unknown));
        assert!(flow.result_id().is_none() && flow.teaching_request().is_none());
        assert!(flow.teaching_scene_origin(&current).is_none());
        let check = flow.begin_read(&owner, true).unwrap();
        assert!(check.write_body(&turn()).is_none());
        assert_eq!(check.read_body(), first.read_body());
        assert!(flow.finish_read(
            &check,
            200,
            &response(&check, "revoked", json!({"generation":8}))
        ));
        assert_eq!(flow.status(), Some(Status::Revoked));
        assert!(!flow.reconcile_withdrawal(&owner, &impact));
    }

    #[test]
    fn retries_of_one_nonce_remain_bound_to_the_first_verified_receipt() {
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, Rc::new(TestStore::default()));
        let initial = wait_for_read(&mut flow, &owner);
        let saved = response(&initial, "accepted", json!({"generation":8}));
        assert!(flow.finish_read(&initial, 200, &saved));
        let read = flow.begin_accepted_read(&owner, true).unwrap();
        assert!(flow.finish_read(&read, 503, &Value::Null));

        let selected = flow.saved_intents(&owner).unwrap().pop().unwrap();
        flow.select_saved(&owner, &selected).unwrap();
        for (field, replacement) in [
            ("submission_id", json!("other-submission")),
            ("request_id", json!("other-request")),
            ("event_id", json!("other-event")),
            ("event_version", json!(2)),
            ("turn_id", json!("other-turn")),
            ("generation", json!(9)),
        ] {
            let read = flow.begin_read(&owner, true).unwrap();
            let mut changed = response(&read, "revoked", json!({"generation":8}));
            changed[field] = replacement;
            assert!(flow.finish_read(&read, 200, &changed));
            assert_eq!(flow.status(), Some(Status::Unknown), "{field}");
            assert!(flow.result_id().is_none() && flow.teaching_request().is_none());
        }
        let read = flow.begin_read(&owner, true).unwrap();
        assert!(flow.finish_read(&read, 200, &saved));
        assert_eq!(flow.result_id(), Some("submission-one"));
    }

    #[test]
    fn an_evidence_notice_fences_the_old_read_without_claiming_this_receipt_was_revoked() {
        let owner = original();
        let body = json!({"identity":owner.wire(),"request_id":"answer-1","question":{"event_id":"q","event_version":1},
            "text":"my new answer","input":{"kind":"typed"},"revision":{"kind":"initial"},"hint":null});
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Answer, store.clone());
        let write = flow.begin(&owner, "answer-1", &body, true).unwrap();
        assert!(!flow.invalidate_read_result());
        assert!(write.write_body(&body).is_some());
        let saved = response(&write, "accepted", json!({}));
        assert!(flow.finish_write(&write, false, Some(&saved)));
        let old_read = flow.begin_accepted_read(&owner, true).unwrap();
        assert!(flow.invalidate_read_result());
        assert!(!old_read.live());
        assert!(!flow.finish_read(&old_read, 200, &saved));
        assert_eq!(flow.status(), Some(Status::Unknown));
        assert!(flow.answer_event().is_none());
        assert!(!store
            .device
            .borrow()
            .values()
            .any(|raw| raw.contains("my new answer")));

        let fresh = flow.begin_read(&owner, true).unwrap();
        assert_eq!(fresh.read_body(), old_read.read_body());
        assert!(fresh.write_body(&body).is_none());
        assert!(flow.finish_read(&fresh, 200, &saved));
        assert_eq!(flow.status(), Some(Status::Accepted));

        assert!(flow.invalidate_read_result());
        let fresh = flow.begin_read(&owner, true).unwrap();
        let revoked = response(&fresh, "revoked", json!({}));
        assert!(flow.finish_read(&fresh, 200, &revoked));
        assert_eq!(flow.status(), Some(Status::Revoked));
        assert!(!flow.invalidate_read_result());
        assert_eq!(flow.status(), Some(Status::Revoked));
    }

    #[test]
    fn two_tabs_recheck_the_same_accepted_answer_after_withdrawal_without_a_generation_bump() {
        let owner = original();
        let body = json!({"identity":owner.wire(),"request_id":"answer-1","question":{"event_id":"q","event_version":1},
            "text":"my answer","input":{"kind":"typed"},"revision":{"kind":"initial"},"hint":null});
        let store = Rc::new(TestStore::default());
        let mut writer = Recovery::with_store(Operation::Answer, store.clone());
        let mut second = Recovery::with_store(Operation::Answer, store.another_tab());
        let action = writer.begin(&owner, "answer-1", &body, true).unwrap();
        assert!(action.write_body(&body).is_some());
        assert!(second.begin_accepted_read(&owner, true).is_none());
        let chosen = second.saved_intents(&owner).unwrap().pop().unwrap();
        second.select_saved(&owner, &chosen).unwrap();
        let selected = second.begin_read(&owner, true).unwrap();
        let saved = response(&selected, "accepted", json!({}));
        assert!(writer.finish_write(&action, false, Some(&saved)));
        assert!(second.finish_read(&selected, 200, &saved));
        let removed = response(&selected, "revoked", json!({}));
        for tab in [&mut writer, &mut second] {
            assert_eq!(tab.answer_event(), Some(("event-1", 1)));
            assert!(tab.begin_accepted_read(&owner, false).is_none());
            let original_check = tab.begin_accepted_read(&owner, true).unwrap();
            assert!(tab.begin_accepted_read(&owner, true).is_none());
            assert!(original_check.write_body(&body).is_none());
            assert_eq!(original_check.read_body(), selected.read_body());
            assert!(tab.finish_read(&original_check, 200, &saved));
            let check = tab.begin_accepted_read(&owner, true).unwrap();
            assert!(tab.finish_read(&check, 200, &removed));
            assert_eq!(tab.status(), Some(Status::Revoked));
            assert!(tab.begin_accepted_read(&owner, true).is_none());
        }
        assert!(store.device.borrow().is_empty());
    }

    #[test]
    fn readonly_history_marker_and_selected_device_record_still_allow_the_original_status_read() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let first = wait_for_read(&mut flow, &owner);
        store.put(Area::Tab, HISTORY_KEY, "previous").unwrap();
        store.fail_tab.set(true);
        let history = vec!["previous".to_owned(), "current".to_owned()];
        prepare_history(&*store, Some(("current", &history)), true).unwrap();
        let mut reloaded = Recovery::with_store(Operation::Turn, store.clone());
        assert_eq!(
            reloaded.begin_read(&owner, true).unwrap().read_body(),
            first.read_body()
        );
        let other_store = store.another_tab();
        other_store.fail_tab.set(true);
        let mut other = Recovery::with_store(Operation::Turn, other_store);
        let saved = other.saved_intents(&owner).unwrap().pop().unwrap();
        other.select_saved(&owner, &saved).unwrap();
        assert!(other
            .begin_read(&owner, true)
            .unwrap()
            .write_body(&turn())
            .is_none());
    }

    #[test]
    fn failed_recheck_preserves_the_original_and_never_replaces_another_editors_pointer() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut older = Recovery::with_store(Operation::Turn, store.clone());
        let first = wait_for_read(&mut older, &owner);
        let saved = response(&first, "accepted", json!({"generation":8}));
        assert!(older.finish_read(&first, 200, &saved));
        let check = older.begin_accepted_read(&owner, true).unwrap();
        let mut new_editor = Recovery::with_store(Operation::Turn, store.clone());
        let mut new_body = turn();
        new_body["client_submission_id"] = json!("turn-new");
        new_body["text"] = json!("new independent draft");
        let new_action = new_editor
            .begin(&owner, "turn-new", &new_body, true)
            .unwrap();
        let mut mismatched = saved.clone();
        mismatched["request_id"] = json!("other-request");
        assert!(older.finish_read(&check, 200, &mismatched));
        assert_eq!(older.status(), Some(Status::Unknown));
        assert!(older.teaching_request().is_none());
        assert_eq!(
            store.get(Area::Tab, &older.tab_key(&owner)).unwrap(),
            Some(new_action.entry.stored())
        );
        assert_eq!(
            store.get(Area::Device, &first.entry.device_key()).unwrap(),
            Some(first.entry.stored())
        );
        assert!(new_action.write_body(&new_body).is_some());
        let retry = older.begin_read(&owner, true).unwrap();
        assert_eq!(retry.read_body(), first.read_body());
        assert!(older.finish_read(&retry, 200, &saved));
        let volatile = older.begin_accepted_read(&owner, true).unwrap();
        store.fail_device.set(true);
        store.fail_tab.set(true);
        assert!(older.finish_read(&volatile, 0, &Value::Null));
        assert!(older.read_checkpoint_warning(false).is_some());
        store.fail_device.set(false);
        let retry = older.begin_read(&owner, true).unwrap();
        assert!(older.read_checkpoint_warning(false).is_none());
        assert_eq!(retry.read_body(), first.read_body());
        assert!(older.finish_read(
            &retry,
            200,
            &response(&retry, "revoked", json!({"generation":8}))
        ));
        assert_eq!(
            store.get(Area::Tab, &older.tab_key(&owner)).unwrap(),
            Some(new_action.entry.stored())
        );
    }

    #[test]
    fn a_forget_receipt_belongs_to_its_original_target_and_operation() {
        use crate::forget_preview_state::ForgetRoot;
        let owner = original();
        let body = json!({"identity":owner.wire(),"mode":"withdraw_source","target_id":"a","learner_epoch":3,"preview_digest":"a".repeat(64)});
        let mut flow = Recovery::with_store(Operation::Forget, Rc::new(TestStore::default()));
        let write = flow.begin(&owner, "consent", &body, true).unwrap();
        assert!(flow.finish_write(&write, false, None));
        let mut selection = ForgetSelection {
            owner: owner.clone(),
            root: ForgetRoot::Source {
                event_id: "a".into(),
                event_version: 1,
            },
            label: "same words".into(),
        };
        assert!(flow.matches_forget_selection(&selection));
        selection.root = ForgetRoot::Source {
            event_id: "b".into(),
            event_version: 1,
        };
        assert!(!flow.matches_forget_selection(&selection));
        selection.root = ForgetRoot::Summary {
            memory_id: "a".into(),
        };
        assert!(!flow.matches_forget_selection(&selection));
    }

    #[test]
    fn recovered_forget_links_check_the_selected_version_and_expose_only_approved_counts() {
        use crate::forget_preview_state::ForgetRoot;
        let owner = original();
        let store = Rc::new(TestStore::default());
        let body = json!({"identity":owner.wire(),"mode":"withdraw_source","target_id":"q-old",
            "learner_epoch":owner.learner_epoch,"preview_digest":"a".repeat(64)});
        let mut original_tab = Recovery::with_store(Operation::Forget, store.clone());
        let write = original_tab
            .begin(&owner, "forget-graph", &body, true)
            .unwrap();
        assert!(write.write_body(&body).is_some());
        let mut accepted = response(&write, "committed", json!({}));
        accepted["impact"]["demonstration_links"] = json!([{
            "event_id":format!("event_scene_{}", "b".repeat(64)),"event_version":1,
            "namespace":owner.namespace,"learner_id":owner.learner_id,
            "session_id":owner.session_id,"activity_id":owner.activity_id,
            "question_event_id":"q-old","question_version":3,
            "hint_turn_id":"","hint_generation":null,"hint_sequence":-1,"hint_digest":null,
            "preceding_answer_id":null,"preceding_answer_version":null}]);
        assert!(original_tab.finish_write(&write, false, None));
        drop(original_tab);
        for area in [Area::Tab, Area::Device] {
            for raw in store.items(area).borrow().values() {
                assert!(!raw.contains("event_scene_") && !raw.contains("demonstration_links"));
            }
        }
        let mut recovered = Recovery::with_store(Operation::Forget, store);
        let mut selection = ForgetSelection {
            owner: owner.clone(),
            label: "Earlier question".into(),
            root: ForgetRoot::Source {
                event_id: "q-old".into(),
                event_version: 4,
            },
        };
        let changed = recovered
            .begin_selected_forget_read(&owner, &selection, true)
            .unwrap();
        assert!(recovered.finish_read(&changed, 200, &accepted));
        assert_eq!(recovered.status(), Some(Status::Unknown));
        assert!(recovered.forget_demonstration_impact(false).is_none());
        selection.root = ForgetRoot::Source {
            event_id: "q-old".into(),
            event_version: 3,
        };
        let wrong_digest = recovered
            .begin_selected_forget_read(&owner, &selection, true)
            .unwrap();
        let mut substituted = accepted.clone();
        substituted["preview_digest"] = json!("c".repeat(64));
        assert!(recovered.finish_read(&wrong_digest, 200, &substituted));
        assert_eq!(recovered.status(), Some(Status::Unknown));
        let correct = recovered
            .begin_selected_forget_read(&owner, &selection, true)
            .unwrap();
        assert_eq!(correct.read_body(), write.read_body());
        assert!(correct.write_body(&body).is_none());
        assert!(recovered.finish_read(&correct, 200, &accepted));
        assert_eq!(recovered.status(), Some(Status::Accepted));
        let zh = recovered.forget_demonstration_impact(false).unwrap();
        let en = recovered.forget_demonstration_impact(true).unwrap();
        assert!(zh.contains("共 1 条（绑定题目 1 条"));
        assert!(en.contains("1 total (question links 1"));
        assert!(!zh.contains("event_scene_") && !en.contains("q-old"));
    }

    #[test]
    fn consumed_answer_receipt_and_question_are_in_the_digest_but_never_in_the_journal() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let body = json!({"identity":owner.wire(),"request_id":"ans-a","question":{"event_id":"question-one","event_version":1},
            "text":" 2/5 ","input":{"kind":"confirmed_transcript","receipt_id":"secret-final-receipt"},
            "revision":{"kind":"initial"},"hint":null});
        let mut flow = Recovery::with_store(Operation::Answer, store.clone());
        let write = flow.begin(&owner, "ans-a", &body, true).unwrap();
        let mut other = body.clone();
        other["question"]["event_version"] = json!(2);
        assert!(write.write_body(&other).is_none());
        assert!(write.write_body(&body).is_some());
        for raw in store.device.borrow().values() {
            for s in ["secret-final-receipt", "2/5", "question-one"] {
                assert!(!raw.contains(s));
            }
        }
        drop(flow);
        let mut flow = Recovery::with_store(Operation::Answer, store);
        let read = flow.begin_read(&owner, true).unwrap();
        assert!(!read
            .read_body()
            .to_string()
            .contains("secret-final-receipt"));
        assert!(flow.finish_read(
            &read,
            200,
            &response(
                &read,
                "accepted",
                json!({"result_id":"answer-event","generation":7})
            )
        ));
        assert_eq!(flow.result_id(), Some("answer-event"));
    }
    #[test]
    fn published_e_v2_samples_match_the_store_digest_and_v1_voice_never_changes_shape() {
        let mut owner = original();
        owner.namespace = "simulator".into();
        owner.learner_id = "sim_child".into();
        owner.learner_epoch = 0;
        owner.session_id = "session_story".into();
        owner.activity_id = "activity_story".into();
        let turn = json!({"client_submission_id":"story_input_1","text":" 让小鲸鱼去找月亮\n","auto_speak":false,"expected_generation":7,"input_origin":{"kind":"typed"}});
        assert_eq!(
            request_digest(Operation::Turn, &owner, "story_input_1", &turn).as_deref(),
            Some("b8419c551332649cfd47fa5cbe9a38956d407f0fbdbc944712ae4263850c8042")
        );
        owner.session_id = "session_math".into();
        owner.activity_id = "activity_math".into();
        owner.generation = 3;
        let mut answer = json!({"identity":owner.wire(),"request_id":"answer_1","question":{"event_id":"question_1","event_version":1},"text":" 2/5 ",
            "input":{"kind":"confirmed_transcript","receipt_id":"recording_server_1"},"revision":{"kind":"initial"},"hint":null});
        assert_eq!(
            request_digest(Operation::Answer, &owner, "answer_1", &answer).as_deref(),
            Some("e1fe51f16a515c1b0ae093fd8c4178afdc6af05519cfa54f1de7e5a40fc84829")
        );
        assert!(prepare(Operation::Answer, &owner, "answer_1", &answer, false).is_none());
        answer["contract_version"] = json!("voice_answer_v1");
        assert_eq!(
            prepare(Operation::Answer, &owner, "answer_1", &answer, false).as_ref(),
            Some(&answer)
        );
        assert!(prepare(Operation::Answer, &owner, "answer_1", &answer, true).is_none());
        answer["input"]["transcript"] = json!("self reported");
        assert!(prepare(Operation::Answer, &owner, "answer_1", &answer, false).is_none());
    }

    #[test]
    fn confirmed_legacy_ack_releases_both_records_and_other_epochs_cannot_read_pending_success() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let write = flow.begin(&owner, "turn-01", &turn(), false).unwrap();
        assert_eq!(write.write_body(&turn()).unwrap(), turn());
        assert!(flow.finish_write(
            &write,
            true,
            Some(&json!({"request_id":"legacy","client_submission_id":"turn-01"}))
        ));
        assert_eq!(flow.status(), Some(Status::Accepted));
        let mut reloaded = Recovery::with_store(Operation::Turn, store.clone());
        reloaded.restore(&owner).unwrap();
        assert_eq!(reloaded.status(), None);
        let read = wait_for_read(&mut reloaded, &owner);
        let other = ForgetOwner {
            learner_epoch: owner.learner_epoch + 1,
            ..owner.clone()
        };
        reloaded.restore(&other).unwrap();
        assert_eq!(reloaded.status(), None);
        assert!(reloaded.saved_intents(&other).unwrap().is_empty());
        assert!(!reloaded.finish_read(
            &read,
            200,
            &response(&read, "revoked", json!({"generation":8}))
        ));
    }

    #[test]
    fn late_local_command_retires_its_original_epoch_while_the_new_epoch_can_write() {
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let original = original();
        let previous = flow.begin(&original, "turn-01", &turn(), false).unwrap();
        assert_eq!(previous.owner(), &original);
        assert!(!flow.negotiated());
        let new_owner = ForgetOwner {
            learner_epoch: original.learner_epoch + 1,
            generation: 0,
            ..original.clone()
        };
        let mut next = turn();
        next["expected_generation"] = json!(new_owner.generation);
        // The scopes are separate even if the new write happened to reuse a nonce.
        let current = flow.begin(&new_owner, "turn-01", &next, true).unwrap();
        assert!(!previous.live());
        assert_eq!(current.owner(), &new_owner);
        assert!(flow.negotiated());
        flow.retire_original(&previous).unwrap();
        assert!(current.live());
        assert_eq!(flow.status(), Some(Status::Pending));
        assert!(flow.saved_intents(&original).unwrap().is_empty());
        assert_eq!(flow.saved_intents(&new_owner).unwrap().len(), 1);
        assert!(store
            .get(Area::Tab, &flow.tab_key(&original))
            .unwrap()
            .is_none());
        assert_eq!(
            store.get(Area::Tab, &flow.tab_key(&new_owner)).unwrap(),
            Some(current.entry.stored())
        );
        assert!(current.write_body(&next).is_some());
    }

    #[test]
    fn late_retirement_compares_the_full_snapshot_and_only_accepts_original_writes() {
        let store = Rc::new(TestStore::default());
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let old = flow.begin(&owner, "turn-01", &turn(), true).unwrap();
        flow.dismiss().unwrap();
        let mut changed = turn();
        changed["text"] = json!("independently written");
        let current = flow.begin(&owner, "turn-01", &changed, true).unwrap();
        flow.retire_original(&old).unwrap();
        assert!(current.live());
        assert_eq!(flow.saved_intents(&owner).unwrap().len(), 1);
        assert_eq!(
            store.get(Area::Tab, &flow.tab_key(&owner)).unwrap(),
            Some(current.entry.stored())
        );
        assert!(flow.finish_write(&current, false, None));
        let read = flow.begin_read(&owner, true).unwrap();
        assert_eq!(flow.retire_original(&read), Err(RecoveryError::Invalid));
        let mut answers = Recovery::with_store(Operation::Answer, store.clone());
        assert_eq!(
            answers.retire_original(&current),
            Err(RecoveryError::Invalid)
        );
        assert!(read.live());
        flow.retire_original(&current).unwrap();
        assert!(!read.live());
        assert_eq!(flow.status(), None);
        assert!(store.device.borrow().is_empty() && store.tab.borrow().is_empty());
    }

    #[test]
    fn skipped_write_stays_revoked_if_storage_cleanup_requires_a_retry() {
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Turn, store.clone());
        let write = flow.begin(&original(), "turn-01", &turn(), false).unwrap();
        store.fail_remove_tab.set(true);
        assert_eq!(flow.retire_original(&write), Err(RecoveryError::Storage));
        assert!(!write.live());
        assert!(write.write_body(&turn()).is_none());
        assert_eq!(flow.status(), Some(Status::Unknown));
        assert_eq!(store.tab.borrow().len(), 1);
        store.fail_remove_tab.set(false);
        flow.retire_original(&write).unwrap();
        assert_eq!(flow.status(), None);
        assert!(store.tab.borrow().is_empty());
    }

    #[test]
    fn continuous_voice_keeps_authenticated_v1_loop_fields_even_on_a_v2_workstation() {
        let mut body = turn();
        body.as_object_mut().unwrap().remove("input_origin");
        body["voice_loop"] = json!({"loop_id":"owner","round":2});
        body["recording_generation"] = json!(21);
        body["auto_speak"] = json!(true);
        let mut flow = Recovery::with_store(Operation::Turn, Rc::new(TestStore::default()));
        let attempt = flow.begin(&original(), "turn-01", &body, true).unwrap();
        assert!(!attempt.advertised());
        assert_eq!(attempt.write_body(&body).as_ref(), Some(&body));
    }

    #[test]
    fn e_route_advertisements_gate_facts_and_forget_separately() {
        let submission = json!({"available":true,"contract_version":"learning_submission_v2"});
        let forget = json!({"available":true,"contract_version":"forget_confirmation_v2"});
        assert!(available(&submission));
        assert!(!forget_available(&submission));
        assert!(forget_available(&forget));
        assert!(!available(&forget));
        for cap in [
            Value::Null,
            json!({"available":true,"contract_version":"submission_recovery_v1"}),
            json!({"available":true,"contract_version":"submission_recovery_v2","schema_version":2}),
            json!({"available":false,"contract_version":"learning_submission_v2"}),
            json!({"available":"true","contract_version":"forget_confirmation_v2"}),
            json!({"available":true,"schema_version":2}),
        ] {
            assert!(!available(&cap));
            assert!(!forget_available(&cap));
        }
    }

    #[test]
    fn forget_shared_example_has_the_server_digest_and_confirmation_id_limit() {
        let owner = ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "learner-example".into(),
            learner_epoch: 0,
            session_id: "session-example".into(),
            activity_id: "activity-example".into(),
            generation: 9,
        };
        let body = json!({"identity":owner.wire(),"learner_epoch":0,"mode":"withdraw_source",
            "target_id":"event-example","preview_digest":"0123456789abcdef".repeat(4)});
        assert_eq!(
            request_digest(Operation::Forget, &owner, "tabA-consent-7", &body).as_deref(),
            Some("4e597e32b44e71ff8669c0c346c8e82baac68a01208b182a036cf6772ec96b54")
        );
        let id = "a".repeat(128);
        let store = Rc::new(TestStore::default());
        let mut flow = Recovery::with_store(Operation::Forget, store.clone());
        assert!(flow.begin(&owner, &id, &body, true).is_ok());
        drop(flow);
        let mut reloaded = Recovery::with_store(Operation::Forget, store);
        assert_eq!(reloaded.begin_read(&owner, true).unwrap().nonce(), id);
        assert!(!Operation::Forget.accepts_nonce(&"a".repeat(129)));
        assert!(!Operation::Answer.accepts_nonce(&id) && !Operation::Turn.accepts_nonce(&id));
    }

    #[test]
    fn a_revoked_teaching_task_does_not_erase_an_independent_accepted_submission() {
        let owner = original();
        let mut flow = Recovery::with_store(Operation::Turn, Rc::new(TestStore::default()));
        let read = wait_for_read(&mut flow, &owner);
        let mut reply = response(&read, "accepted", json!({"generation":9}));
        for state in [
            "pending",
            "claimed",
            "sending",
            "completed",
            "failed",
            "cancelled",
            "unknown",
            "revoked",
        ] {
            reply["teaching"]["state"] = json!(state);
            assert_eq!(
                receipt(&read, &reply, &owner, true).unwrap().status,
                Status::Accepted
            );
        }
        reply["status"] = json!("revoked");
        assert_eq!(
            receipt(&read, &reply, &owner, true).unwrap().status,
            Status::Revoked
        );
        reply["teaching"]["state"] = json!("sending");
        assert!(receipt(&read, &reply, &owner, true).is_none());
    }
}
