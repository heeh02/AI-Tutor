//! Bounded, content-free measurements. Observations never release model/device owners.
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const MAX_ROOTS: usize = 64;
const MAX_ACTIVE: usize = 64;
const MAX_SAMPLES: usize = 512;
const MAX_SEEN: usize = 1024;
const MAX_AGE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Metric { ModelReady, RecordingFinal, FirstSegment, OutputStart }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Endpoint {
    Omni, DeepSeek, Kimi, Whisper, StreamingAsr, FinalAsr, NativePcm, Sapi,
    BrowserMedia, Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Temperature { Cold, Warm, Unclassified }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Outcome { Observed, Cancelled, Failed, Unknown, ConsumerClosed }
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
enum Layer { RuntimeUnclassified, SoftwareSynthetic }

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Group { metric: Metric, endpoint: Endpoint, temperature: Temperature, layer: Layer }
struct Pending { start: Instant, group: Group }
struct Sample { group: Group, outcome: Outcome, elapsed_ms: f64 }
struct Domain {
    pending: HashMap<String, Pending>,
    seen: HashSet<String>,
    seen_order: VecDeque<String>,
    samples: VecDeque<Sample>,
    evicted: u64,
    refused: u64,
    last_used: Instant,
}
impl Domain {
    fn new(now: Instant) -> Self {
        Self { pending: HashMap::new(), seen: HashSet::new(), seen_order: VecDeque::new(),
            samples: VecDeque::new(), evicted: 0, refused: 0, last_used: now }
    }
    fn begin(&mut self, key: String, group: Group, now: Instant) -> bool {
        self.expire(now);
        self.last_used = now;
        if self.pending.contains_key(&key) || self.seen.contains(&key) { return false; }
        if self.pending.len() >= MAX_ACTIVE {
            self.refused = self.refused.saturating_add(1);
            return false;
        }
        self.pending.insert(key, Pending { start: now, group });
        true
    }
    fn finish(&mut self, key: &str, endpoint: Option<Endpoint>, outcome: Outcome, now: Instant) -> bool {
        let Some(mut pending) = self.pending.remove(key) else { return false; };
        self.last_used = now;
        if let Some(endpoint) = endpoint { pending.group.endpoint = endpoint; }
        self.seen.insert(key.to_owned());
        self.seen_order.push_back(key.to_owned());
        while self.seen_order.len() > MAX_SEEN {
            if let Some(old) = self.seen_order.pop_front() { self.seen.remove(&old); }
        }
        if self.samples.len() == MAX_SAMPLES {
            self.samples.pop_front();
            self.evicted = self.evicted.saturating_add(1);
        }
        self.samples.push_back(Sample { group: pending.group, outcome,
            elapsed_ms: now.saturating_duration_since(pending.start).as_secs_f64() * 1000.0 });
        true
    }
    fn expire(&mut self, now: Instant) {
        let expired: Vec<_> = self.pending.iter()
            .filter(|(_, p)| now.saturating_duration_since(p.start) >= MAX_AGE)
            .map(|(k, _)| k.clone()).collect();
        for key in expired { self.finish(&key, None, Outcome::Unknown, now); }
    }
    fn snapshot(&self) -> Value {
        let mut groups: BTreeMap<Group, Vec<&Sample>> = BTreeMap::new();
        for sample in &self.samples { groups.entry(sample.group).or_default().push(sample); }
        let groups: Vec<_> = groups.into_iter().map(|(group, samples)| {
            let mut durations: Vec<_> = samples.iter().filter(|s| s.outcome == Outcome::Observed)
                .map(|s| s.elapsed_ms).collect();
            durations.sort_by(f64::total_cmp);
            let mut outcomes: BTreeMap<Outcome, usize> = BTreeMap::new();
            for sample in &samples { *outcomes.entry(sample.outcome).or_default() += 1; }
            let latency = if durations.is_empty() { Value::Null } else {
                let rank = |percent: usize| durations[(durations.len() * percent).div_ceil(100) - 1];
                json!({"n":durations.len(),"min":durations[0],"p50":rank(50),"p95":rank(95),
                    "max":durations[durations.len()-1],"mean":durations.iter().sum::<f64>()/durations.len() as f64})
            };
            json!({"metric":group.metric,"endpoint":group.endpoint,"temperature":group.temperature,
                "layer":group.layer,"samples":samples.len(),"observed":durations.len(),
                "outcomes":outcomes,"latency_ms":latency})
        }).collect();
        json!({"contract_version":"runtime_observations_v1","clock":"monotonic",
            "physical_output_measured":false,"environment":{"os":std::env::consts::OS,"arch":std::env::consts::ARCH},
            "source_binding":"requires_candidate_and_environment_manifest",
            "active":self.pending.len(),"active_limit":MAX_ACTIVE,"sample_limit":MAX_SAMPLES,
            "deduplication_window":MAX_SEEN,"retained_samples":self.samples.len(),
            "evicted_samples":self.evicted,"refused_measurements":self.refused,"groups":groups})
    }
}
static DOMAINS: OnceLock<Mutex<BTreeMap<PathBuf, Domain>>> = OnceLock::new();

fn key(raw: &str, generation: u64, metric: Metric) -> Option<String> {
    if raw.is_empty() || raw.len() > 1024 { return None; }
    let mut digest = Sha256::new();
    digest.update(b"ai-tutor/runtime-observation/v1\0");
    digest.update(serde_json::to_vec(&metric).ok()?);
    digest.update(generation.to_be_bytes());
    digest.update(raw.as_bytes());
    Some(format!("{:x}", digest.finalize()))
}

/// A missing directory or exhausted observation budget cannot block product work.
pub(crate) fn begin(root: &Path, raw: &str, generation: u64, metric: Metric,
    endpoint: Endpoint, temperature: Temperature) -> bool {
    let (Ok(root), Some(key)) = (root.canonicalize(), key(raw, generation, metric)) else { return false; };
    let now = Instant::now();
    let mut domains = DOMAINS.get_or_init(|| Mutex::new(BTreeMap::new())).lock().unwrap();
    if !domains.contains_key(&root) && domains.len() >= MAX_ROOTS {
        for domain in domains.values_mut() { domain.expire(now); }
        let oldest = domains.iter().filter(|(_, d)| d.pending.is_empty())
            .min_by_key(|(_, d)| d.last_used).map(|(p, _)| p.clone());
        let Some(oldest) = oldest else { return false; };
        domains.remove(&oldest);
    }
    domains.entry(root).or_insert_with(|| Domain::new(now)).begin(key,
        Group { metric, endpoint, temperature, layer: Layer::RuntimeUnclassified }, now)
}

pub(crate) fn finish(root: &Path, raw: &str, generation: u64, metric: Metric, outcome: Outcome) -> bool {
    finish_inner(root, raw, generation, metric, None, outcome)
}
pub(crate) fn finish_with_endpoint(root: &Path, raw: &str, generation: u64, metric: Metric,
    endpoint: Endpoint, outcome: Outcome) -> bool {
    finish_inner(root, raw, generation, metric, Some(endpoint), outcome)
}

/// Retire an unfinished measurement when its owning future is dropped. A
/// measurement completed by a validated receipt has already left the registry.
pub(crate) struct Measurement<'a> {
    root: &'a Path,
    id: &'a str,
    generation: u64,
    metric: Metric,
}
impl<'a> Measurement<'a> {
    pub(crate) fn start(root: &'a Path, id: &'a str, generation: u64, metric: Metric) -> Option<Self> {
        begin(root,id,generation,metric,Endpoint::Unknown,Temperature::Unclassified)
            .then(|| Self {root,id,generation,metric})
    }
    pub(crate) fn end(&self, outcome: Outcome) {
        finish(self.root,self.id,self.generation,self.metric,outcome);
    }
}
impl Drop for Measurement<'_> {
    fn drop(&mut self) { self.end(Outcome::Unknown); }
}
fn finish_inner(root: &Path, raw: &str, generation: u64, metric: Metric,
    endpoint: Option<Endpoint>, outcome: Outcome) -> bool {
    let (Some(domains), Ok(root), Some(key)) = (DOMAINS.get(), root.canonicalize(), key(raw, generation, metric)) else { return false; };
    let mut domains = domains.lock().unwrap();
    let Some(domain) = domains.get_mut(&root) else { return false; };
    let now = Instant::now();
    domain.expire(now);
    domain.finish(&key, endpoint, outcome, now)
}
pub(crate) fn snapshot(root: &Path) -> Value {
    let Some(domains) = DOMAINS.get() else { return Domain::new(Instant::now()).snapshot(); };
    let Ok(root) = root.canonicalize() else { return Domain::new(Instant::now()).snapshot(); };
    let mut domains = domains.lock().unwrap();
    let Some(domain) = domains.get_mut(&root) else { return Domain::new(Instant::now()).snapshot(); };
    domain.expire(Instant::now());
    domain.snapshot()
}

pub(crate) fn output_endpoint(kind: &str) -> Endpoint {
    match kind { "pcm" | "http_pcm" | "local_tts" | "qwen_pcm" | "cosy_pcm" | "omni_pcm" | "http_fixture_pcm" => Endpoint::NativePcm,
        "sapi" => Endpoint::Sapi, "browser" => Endpoint::BrowserMedia, _ => Endpoint::Unknown }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn group(endpoint: Endpoint, temperature: Temperature) -> Group {
        Group { metric: Metric::FirstSegment, endpoint, temperature, layer: Layer::SoftwareSynthetic }
    }
    #[test]
    fn duplicates_old_generations_and_private_identifiers_cannot_change_measurements() {
        let now = Instant::now(); let mut domain = Domain::new(now);
        let old = key("PRIVATE_CHILD_TEXT", 1, Metric::FirstSegment).unwrap();
        let current = key("PRIVATE_CHILD_TEXT", 2, Metric::FirstSegment).unwrap();
        assert!(domain.begin(current.clone(), group(Endpoint::Omni,Temperature::Cold), now));
        assert!(!domain.begin(current.clone(), group(Endpoint::Omni,Temperature::Cold), now+Duration::from_millis(50)));
        assert!(!domain.finish(&old,None,Outcome::Observed,now));
        assert!(domain.finish(&current,None,Outcome::Observed,now+Duration::from_millis(100)));
        assert!(!domain.finish(&current,None,Outcome::Observed,now+Duration::from_millis(500)));
        let report=domain.snapshot();
        assert_eq!(report["groups"][0]["latency_ms"]["p50"],100.0);
        assert_eq!(report["retained_samples"],1);
        assert!(!report.to_string().contains("PRIVATE_CHILD_TEXT"));
        assert!(!report.to_string().contains(&current));
    }
    #[test]
    fn successful_distributions_separate_failed_cold_warm_and_output_endpoints() {
        let now=Instant::now(); let mut domain=Domain::new(now);
        for (id,elapsed,outcome,endpoint,temperature) in [
            ("one",10,Outcome::Observed,Endpoint::Omni,Temperature::Cold),
            ("two",30,Outcome::Observed,Endpoint::Omni,Temperature::Cold),
            ("three",900,Outcome::Cancelled,Endpoint::Omni,Temperature::Cold),
            ("warm",1,Outcome::Observed,Endpoint::Omni,Temperature::Warm),
            ("pcm",50,Outcome::Observed,Endpoint::NativePcm,Temperature::Unclassified)] {
            assert!(domain.begin(id.into(),group(endpoint,temperature),now));
            assert!(domain.finish(id,None,outcome,now+Duration::from_millis(elapsed)));
        }
        let report=domain.snapshot();let rows=report["groups"].as_array().unwrap();
        assert_eq!(rows.len(),3);
        let cold=rows.iter().find(|r|r["temperature"]=="cold").unwrap();
        assert_eq!(cold["samples"],3);assert_eq!(cold["observed"],2);
        assert_eq!(cold["outcomes"]["cancelled"],1);
        assert_eq!(cold["latency_ms"],json!({"n":2,"min":10.0,"p50":10.0,"p95":30.0,"max":30.0,"mean":20.0}));
    }
    #[test]
    fn stalled_measurement_is_unknown_without_releasing_any_runtime_owner() {
        let now=Instant::now();let mut domain=Domain::new(now);
        for n in 0..MAX_ACTIVE { assert!(domain.begin(n.to_string(),group(Endpoint::Unknown,Temperature::Unclassified),now)); }
        assert!(!domain.begin("overflow".into(),group(Endpoint::Omni,Temperature::Cold),now));
        domain.expire(now+MAX_AGE);
        let report=domain.snapshot();assert_eq!(report["active"],0);
        assert_eq!(report["groups"][0]["outcomes"]["unknown"],MAX_ACTIVE);
        assert!(report["groups"][0]["latency_ms"].is_null());
        assert!(!domain.finish("0",None,Outcome::Observed,now+MAX_AGE));
    }
    #[test]
    fn window_is_bounded_and_final_endpoint_comes_from_the_receipt() {
        let now=Instant::now();let mut domain=Domain::new(now);
        for n in 0..(MAX_SAMPLES+3) {
            let id=n.to_string();domain.begin(id.clone(),group(Endpoint::Unknown,Temperature::Unclassified),now);
            assert!(domain.finish(&id,Some(Endpoint::Sapi),Outcome::Observed,now+Duration::from_millis(5)));
        }
        let report=domain.snapshot();assert_eq!(report["retained_samples"],MAX_SAMPLES);
        assert_eq!(report["evicted_samples"],3);assert_eq!(report["groups"][0]["endpoint"],"sapi");
    }
}
