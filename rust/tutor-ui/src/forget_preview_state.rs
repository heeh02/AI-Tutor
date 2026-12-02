//! The Store returns the affected dependency graph and compares its digest at commit.
use crate::submission_recovery::valid_digest;
use serde_json::{json, Value};

pub fn supported(capability: &Value) -> bool {
    capability["contract_version"] == "selective_forget_v1" && capability["available"] == true
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetOwner {
    pub namespace: String,
    pub learner_id: String,
    pub learner_epoch: i64,
    pub session_id: String,
    pub activity_id: String,
    pub generation: i64,
}
impl ForgetOwner {
    pub fn wire(&self) -> Value {
        json!({"namespace":self.namespace,"learner_id":self.learner_id,
            "learner_epoch":self.learner_epoch,"session_id":self.session_id,
            "activity_id":self.activity_id,"generation":self.generation})
    }
    pub fn valid(&self) -> bool {
        matches!(self.namespace.as_str(), "real" | "simulator")
            && self.learner_epoch >= 0
            && self.generation >= 0
            && !self.session_id.is_empty()
            && !self.activity_id.is_empty()
            && !matches!(self.learner_id.as_str(), "" | "." | "..")
    }
    pub fn same_scope(&self, other: &Self) -> bool {
        self.same_profile(other)
            && self.session_id == other.session_id
            && self.activity_id == other.activity_id
            && self.learner_epoch == other.learner_epoch
    }
    fn same_profile(&self, other: &Self) -> bool {
        self.namespace == other.namespace && self.learner_id == other.learner_id
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ForgetRoot {
    Summary {
        memory_id: String,
    },
    Source {
        event_id: String,
        event_version: u64,
    },
}
impl ForgetRoot {
    pub(crate) fn operation(&self) -> &'static str {
        match self {
            Self::Summary { .. } => "forget_summary",
            Self::Source { .. } => "withdraw_source",
        }
    }
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Summary { memory_id } => memory_id,
            Self::Source { event_id, .. } => event_id,
        }
    }
    pub(crate) fn version(&self) -> Option<u64> {
        match self {
            Self::Summary { .. } => None,
            Self::Source { event_version, .. } => Some(*event_version),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForgetSelection {
    pub owner: ForgetOwner,
    pub root: ForgetRoot,
    pub label: String,
}
impl ForgetSelection {
    pub fn summary(owner: &ForgetOwner, memory: &Value) -> Option<Self> {
        let memory_id = memory["memory_id"].as_str()?;
        (owner.valid()
            && !memory_id.trim().is_empty()
            && memory["status"] == "active"
            && memory["learner_id"] == owner.learner_id)
            .then(|| Self {
                owner: owner.clone(),
                label: memory["content"].as_str().unwrap_or("").into(),
                root: ForgetRoot::Summary {
                    memory_id: memory_id.to_owned(),
                },
            })
    }
    pub fn source(owner: &ForgetOwner, evidence: &Value, source: &Value) -> Option<Self> {
        Self::summary(owner, &evidence["memory"])?;
        let event_id = source["event_id"].as_str()?;
        let event_version = source["event_version"].as_u64()?;
        if evidence["namespace"] != owner.namespace
            || source["learner_id"] != owner.learner_id
            || source["event_status"] != "active"
            || event_id.is_empty()
            || event_version == 0
            || !evidence["sources"].as_array()?.contains(source)
            || !evidence["source_links"].as_array()?.iter().any(|link| {
                link["event_id"] == event_id
                    && link["event_version"].as_u64() == Some(event_version)
            })
        {
            return None;
        }
        Some(Self {
            owner: owner.clone(),
            label: ["text", "report", "correction"]
                .iter()
                .find_map(|key| source["content"][*key].as_str())
                .unwrap_or("")
                .into(),
            root: ForgetRoot::Source {
                event_id: event_id.to_owned(),
                event_version,
            },
        })
    }
    fn wire(&self) -> Value {
        json!({"identity":self.owner.wire(), "mode":self.root.operation(),"target_id":self.root.id()})
    }
    fn echoed_by(&self, value: &Value) -> bool {
        value["schema_version"] == 1
            && value["identity"] == self.owner.wire()
            && value["namespace"] == self.owner.namespace
            && value["learner_id"] == self.owner.learner_id
            && value["learner_epoch"].as_i64() == Some(self.owner.learner_epoch)
            && value["mode"] == self.root.operation()
            && value["target_id"] == self.root.id()
            && match self.root.version() {
                Some(version) => value["target_event_version"].as_u64() == Some(version),
                None => value["target_event_version"].is_null(),
            }
    }
}

/// Counts are calculated per returned Store category. Categories can overlap.
pub(crate) const IMPACT_FIELDS: &[(&str, &str, &str)] = &[
    ("memories", "摘要", "Summaries"),
    ("source_event_ids", "原始来源", "Original sources"),
    ("turn_ids", "对话回合", "Conversation turns"),
    (
        "answer_event_ids_losing_context",
        "失去依据的作答",
        "Answers losing context",
    ),
    (
        "sessions_cancelling_pending_work",
        "将取消待处理工作的活动",
        "Activities with pending work to cancel",
    ),
    (
        "affected_provider_requests",
        "需要取消的模型请求",
        "Model requests to cancel",
    ),
    ("tutor_segments", "教学分段", "Tutor segments"),
    ("summary_dependencies", "摘要依赖", "Summary dependencies"),
    (
        "state_fields",
        "状态受影响的活动",
        "Activities with state changes",
    ),
    ("embedding_indexes", "记忆索引项", "Memory index entries"),
    ("job_ids", "记忆任务", "Memory jobs"),
    ("candidate_ids", "待审记忆项", "Memory candidates"),
    ("comparison_ids", "实验对照", "Experiment comparisons"),
    ("continuation_session_ids", "续做活动", "Continuations"),
    ("tutor_streams", "教学输出流", "Tutor streams"),
    (
        "provider_request_ids",
        "模型调用记录",
        "Model request records",
    ),
];

pub(crate) const EXTENDED_IMPACT_FIELDS: &[(&str, &str, &str)] = &[
    (
        "request_inputs",
        "实际被模型使用的依据",
        "Inputs used in model requests",
    ),
    (
        "hint_receipts",
        "失效的提示显示记录",
        "Displayed hint records invalidated",
    ),
    (
        "active_job_attempts",
        "正在处理的记忆任务",
        "Active memory job attempts",
    ),
    (
        "submission_receipts",
        "受撤回影响的原话或作答回执",
        "Submission receipts affected by withdrawal",
    ),
    (
        "teaching_outbox",
        "受影响的教学任务",
        "Affected teaching tasks",
    ),
];

fn extended_graph(impact: &Value) -> bool {
    let id = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    EXTENDED_IMPACT_FIELDS.iter().all(|(field, _, _)| {
        impact[*field].as_array().is_some_and(|rows| {
            rows.iter().all(|r| match *field {
                "request_inputs" => {
                    id(&r["request_id"])
                        && id(&r["input_kind"])
                        && id(&r["input_id"])
                        && (r["event_version"].is_null() || r["event_version"].is_i64())
                }
                "hint_receipts" => {
                    id(&r["turn_id"])
                        && id(&r["question_event_id"])
                        && r["sequence"].as_i64().is_some_and(|v| v >= -1)
                        && (r["preceding_answer_id"].is_null() || id(&r["preceding_answer_id"]))
                }
                "active_job_attempts" => {
                    id(&r["job_id"]) && r["attempt_no"].is_u64() && id(&r["status"])
                }
                "submission_receipts" => {
                    [
                        "request_id",
                        "client_submission_id",
                        "session_id",
                        "activity_id",
                        "event_id",
                        "turn_id",
                    ]
                    .iter()
                    .all(|f| id(&r[*f]))
                        && r["event_version"].as_i64().is_some_and(|v| v > 0)
                        && r["status"] == "accepted"
                }
                "teaching_outbox" => {
                    id(&r["request_id"])
                        && id(&r["session_id"])
                        && id(&r["status"])
                        && r["version"].is_u64()
                }
                _ => false,
            })
        })
    })
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct DemonstrationLinkCounts {
    questions: usize,
    whole_hints: usize,
    hint_segments: usize,
}

impl DemonstrationLinkCounts {
    /// Only call this on the validated graph. The receipt retains these counts
    /// in memory so a recovered confirmation can explain the same impact.
    pub(crate) fn from_impact(impact: &Value) -> Option<Self> {
        let rows = impact["demonstration_links"].as_array()?;
        let mut counts = Self {
            questions: 0,
            whole_hints: 0,
            hint_segments: 0,
        };
        for row in rows {
            if row["hint_turn_id"] == "" {
                counts.questions += 1;
            } else if row["hint_sequence"] == -1 {
                counts.whole_hints += 1;
            } else {
                counts.hint_segments += 1;
            }
        }
        Some(counts)
    }

    pub(crate) fn summary(&self, english: bool) -> String {
        let Self {
            questions,
            whole_hints,
            hint_segments,
        } = self;
        let total = questions + whole_hints + hint_segments;
        if english {
            format!("{total} total (question links {questions}, displayed whole hints {whole_hints}, displayed hint segments {hint_segments})")
        } else {
            format!("共 {total} 条（绑定题目 {questions} 条，已显示的整条提示 {whole_hints} 条，已显示的提示分段 {hint_segments} 条）")
        }
    }
}

fn validate_demonstration_links(
    impact: &Value,
    owner: &ForgetOwner,
    target_version: Option<u64>,
) -> Option<()> {
    use std::collections::{HashMap, HashSet};
    use std::hash::Hash;

    fn bind<K: Eq + Hash, V: Copy + PartialEq>(map: &mut HashMap<K, V>, key: K, value: V) -> bool {
        *map.entry(key).or_insert(value) == value
    }
    fn id(value: &Value) -> Option<&str> {
        value
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 160 && !s.chars().any(char::is_control))
    }
    fn version(value: &Value) -> Option<i64> {
        value.as_i64().filter(|v| *v > 0)
    }
    let Some(value) = impact.get("demonstration_links") else {
        return Some(());
    };
    let links = value
        .as_array()
        .filter(|rows| (1..=4096).contains(&rows.len()))?;
    let source = impact["source_event_ids"].get(0).and_then(Value::as_str);
    let affected: HashMap<_, _> = impact["affected_turns"]
        .as_array()?
        .iter()
        .filter_map(|turn| Some((turn["turn_id"].as_str()?, turn)))
        .collect();
    let mut receipts = HashMap::new();
    for r in impact["hint_receipts"].as_array()? {
        let key = (
            r["turn_id"].as_str()?,
            r["sequence"].as_i64()?,
            r["question_event_id"].as_str()?,
        );
        if receipts
            .insert(key, r.get("preceding_answer_id")?)
            .is_some()
        {
            return None;
        }
    }

    // Earlier sessions are valid historical evidence. Each session still has
    // one activity, and each event has one session, version and educational role.
    let mut activities = HashMap::from([(owner.session_id.as_str(), owner.activity_id.as_str())]);
    let mut sources = HashMap::new();
    let mut questions = HashMap::new();
    let mut turns = HashMap::new();
    let mut texts = HashMap::new();
    let mut seen = HashSet::new();
    for row in links {
        let demo = row["event_id"].as_str()?;
        let session = id(&row["session_id"])?;
        let activity = id(&row["activity_id"])?;
        let question = id(&row["question_event_id"])?;
        let question_version = version(&row["question_version"])?;
        let hint = row["hint_turn_id"].as_str()?;
        let sequence = row["hint_sequence"].as_i64()?;
        let generation = row.get("hint_generation")?;
        let text_digest = row.get("hint_digest")?;
        let answer_id = row.get("preceding_answer_id")?;
        let answer_version = row.get("preceding_answer_version")?;
        // All fourteen fields are read, including explicit nulls. An extra or
        // renamed column cannot silently enter a previously understood receipt.
        if row.as_object()?.len() != 14
            || row["namespace"] != owner.namespace
            || row["learner_id"] != owner.learner_id
            || row["event_version"].as_i64() != Some(1)
            || !valid_digest(demo.strip_prefix("event_scene_")?)
            || question.starts_with("event_scene_")
            || !bind(&mut activities, session, activity)
            || !bind(&mut questions, demo, question)
            || !seen.insert((demo, question, hint, sequence))
        {
            return None;
        }
        let answer = if answer_id.is_null() && answer_version.is_null() {
            None
        } else {
            let event = id(answer_id).filter(|s| !s.starts_with("event_scene_"))?;
            Some((event, version(answer_version)?, "answer"))
        };
        let mut direct = impact["teaching_demonstrations"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|origin| {
                origin["event_id"] == demo
                    && origin["session_id"] == session
                    && origin["activity_id"] == activity
            });
        for (event, ver, role) in [
            (demo, 1, "demonstration"),
            (question, question_version, "question"),
        ]
        .into_iter()
        .chain(answer)
        {
            if !bind(&mut sources, event, (session, ver, role)) {
                return None;
            }
            if source == Some(event) {
                if target_version.is_some_and(|v| v != ver as u64) {
                    return None;
                }
                direct = true;
            }
        }
        let turn = affected.get(hint);
        if !direct && turn.is_none() {
            return None;
        }
        if hint.is_empty() {
            if sequence != -1 || !generation.is_null() || !text_digest.is_null() || answer.is_some()
            {
                return None;
            }
        } else {
            let generation = generation.as_i64().filter(|g| *g >= 0)?;
            let digest = text_digest.as_str().filter(|d| valid_digest(d))?;
            if id(&row["hint_turn_id"]).is_none()
                || !(-1..12).contains(&sequence)
                || (session == owner.session_id && generation > owner.generation)
                || !bind(&mut turns, hint, (session, generation))
                || !bind(&mut texts, (hint, sequence), digest)
                || turn.is_some_and(|t| {
                    t["session_id"] != session
                        || t["generation"].as_i64() != Some(generation)
                        || t["role"] != "assistant"
                })
            {
                return None;
            }
            // The Store includes a shown hint in the withdrawal graph when
            // its turn, question or preceding answer is affected. Removing
            // the demonstration alone can leave that independent hint intact.
            let linked_receipt = receipts.get(&(hint, sequence, question)).copied();
            if (turn.is_some() || source != Some(demo) || linked_receipt.is_some())
                && linked_receipt != Some(answer_id)
            {
                return None;
            }
        }
    }
    Some(())
}

pub(crate) fn valid_recovery_impact(
    impact: &Value,
    mode: &str,
    target_id: &str,
    owner: &ForgetOwner,
    source_version: Option<u64>,
) -> bool {
    graph_is_complete(impact, owner, source_version)
        && extended_graph(impact)
        && graph_matches_target(impact, mode, target_id)
}
fn graph_matches_target(impact: &Value, mode: &str, target_id: &str) -> bool {
    let Some(sources) = impact["source_event_ids"].as_array() else {
        return false;
    };
    let Some(memories) = impact["memories"].as_array() else {
        return false;
    };
    let chosen = memories
        .iter()
        .filter(|r| r["reason"] == "selected_summary")
        .collect::<Vec<_>>();
    match mode {
        "forget_summary" => sources.is_empty() && chosen.len() == 1 && chosen[0]["id"] == target_id,
        "withdraw_source" => sources.len() == 1 && sources[0] == target_id && chosen.is_empty(),
        _ => false,
    }
}

// Entries are record bindings, not counts supplied by a client. A truncated
// turn binding would make it impossible to describe or retire the right work.
fn graph_is_complete(impact: &Value, owner: &ForgetOwner, target_version: Option<u64>) -> bool {
    use std::collections::HashSet;
    let id = |v: &Value| v.as_str().is_some_and(|s| !s.trim().is_empty());
    let rows = |key: &str| {
        impact[key]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default()
    };
    if !IMPACT_FIELDS
        .iter()
        .all(|(key, _, _)| impact[*key].is_array())
        || !impact["affected_turns"].is_array()
    {
        return false;
    }
    let Some(fields) = impact.as_object() else {
        return false;
    };
    if !fields.keys().all(|f| {
        f == "affected_turns"
            || f == "demonstration_links"
            || f == "teaching_demonstrations"
            || IMPACT_FIELDS
                .iter()
                .chain(EXTENDED_IMPACT_FIELDS)
                .any(|(name, _, _)| name == f)
    }) {
        return false;
    }
    if (fields.contains_key("demonstration_links")
        || fields.contains_key("teaching_demonstrations")
        || EXTENDED_IMPACT_FIELDS
            .iter()
            .any(|(f, _, _)| fields.contains_key(*f)))
        && !extended_graph(impact)
    {
        return false;
    }
    if let Some(value) = fields.get("teaching_demonstrations") {
        let Some(items) = value
            .as_array()
            .filter(|v| !v.is_empty() && v.len() <= 4096)
        else {
            return false;
        };
        let mut seen = HashSet::new();
        for item in items {
            let Some(eid) = item["event_id"].as_str() else {
                return false;
            };
            if item.as_object().is_none_or(|o| o.len() != 9)
                || item["namespace"] != owner.namespace
                || item["learner_id"] != owner.learner_id
                || item["event_version"] != 1
                || !eid.strip_prefix("event_scene_").is_some_and(valid_digest)
                || !seen.insert(eid)
                || !id(&item["source_event_id"])
                || !id(&item["request_id"])
                || !id(&item["activity_id"])
                || !id(&item["session_id"])
                || item["source_version"]
                    .as_u64()
                    .is_none_or(|v| v == 0 || target_version.is_some_and(|expected| expected != v))
                || rows("source_event_ids").first() != Some(&item["source_event_id"])
                || (item["session_id"] == owner.session_id
                    && item["activity_id"] != owner.activity_id)
                || !rows("submission_receipts").iter().any(|r| {
                    r["request_id"] == item["request_id"]
                        && r["event_id"] == item["source_event_id"]
                        && r["event_version"] == item["source_version"]
                        && r["session_id"] == item["session_id"]
                        && r["activity_id"] == item["activity_id"]
                })
            {
                return false;
            }
        }
    }
    for key in [
        "source_event_ids",
        "turn_ids",
        "answer_event_ids_losing_context",
        "sessions_cancelling_pending_work",
        "job_ids",
        "candidate_ids",
        "comparison_ids",
        "continuation_session_ids",
        "provider_request_ids",
    ] {
        let mut seen = HashSet::new();
        if !rows(key).iter().all(|v| id(v) && seen.insert(v.as_str())) {
            return false;
        }
    }
    let turns = rows("turn_ids")
        .iter()
        .filter_map(Value::as_str)
        .collect::<HashSet<_>>();
    let mut bound = HashSet::new();
    if !rows("affected_turns").iter().all(|r| {
        id(&r["turn_id"])
            && bound.insert(r["turn_id"].as_str().unwrap())
            && id(&r["session_id"])
            && r["request_id"].is_string()
            && r["generation"].as_i64().is_some_and(|g| g >= 0)
            && id(&r["role"])
            && id(&r["status"])
    }) || turns != bound
    {
        return false;
    }
    let mut mids = HashSet::new();
    if !rows("memories").iter().all(|m| {
        id(&m["id"])
            && mids.insert(m["id"].as_str())
            && ((m["reason"] == "cites_teaching_demonstration"
                && fields.contains_key("teaching_demonstrations"))
                || matches!(
                    m["reason"].as_str(),
                    Some(
                        "selected_summary"
                            | "cites_source"
                            | "derived_from_summary"
                            | "answer_evidence_withdrawn"
                    )
                ))
    }) {
        return false;
    }
    for (key, fields) in [
        (
            "summary_dependencies",
            &["derived_memory_id", "input_memory_id"][..],
        ),
        ("embedding_indexes", &["memory_id", "model_key"][..]),
        (
            "affected_provider_requests",
            &["request_id", "session_id"][..],
        ),
        (
            "tutor_streams",
            &["request_id", "turn_id", "session_id", "reason"][..],
        ),
        ("tutor_segments", &["request_id", "reason"][..]),
    ] {
        if !rows(key).iter().all(|r| fields.iter().all(|f| id(&r[*f]))) {
            return false;
        }
    }
    rows("state_fields")
        .iter()
        .all(|r| id(&r["session_id"]) && r["fields"].as_array().is_some_and(|f| f.iter().all(id)))
        && ["affected_provider_requests", "tutor_streams"]
            .iter()
            .all(|key| {
                rows(key)
                    .iter()
                    .all(|r| r["generation"].as_i64().is_some_and(|g| g >= 0))
            })
        && rows("tutor_segments")
            .iter()
            .all(|r| r["sequence"].is_u64())
        && validate_demonstration_links(impact, owner, target_version).is_some()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Preview {
    pub(crate) version: String,
    pub(crate) root_label: String,
    pub(crate) impact: Value,
}
impl Preview {
    fn parse(selection: &ForgetSelection, committed: bool, value: &Value) -> Option<Self> {
        if !selection.echoed_by(value)
            || if committed {
                value["committed"] != true
            } else {
                value.get("committed").is_some()
            }
        {
            return None;
        }
        let version = value["preview_digest"].as_str()?;
        if !valid_digest(version) {
            return None;
        }
        let impact = &value["impact"];
        if !graph_is_complete(impact, &selection.owner, selection.root.version()) {
            return None;
        }
        if !graph_matches_target(impact, selection.root.operation(), selection.root.id()) {
            return None;
        }
        Some(Self {
            version: version.into(),
            root_label: selection.label.clone(),
            impact: impact.clone(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ImpactProblem {
    Limit {
        records: u64,
        rounds: u64,
        bytes: u64,
    },
    InconsistentSources,
}

impl ImpactProblem {
    fn from_response(status: u16, value: &Value) -> Option<Self> {
        if status != 409 || value.get("preview") != Some(&Value::Null) {
            return None;
        }
        let limit = |key: &str| value[key].as_u64().filter(|n| *n > 0);
        match (value["code"].as_str()?, value["action"].as_str()?) {
            ("impact_limit_exceeded", "review_scope") => Some(Self::Limit {
                records: limit("max_records")?,
                rounds: limit("max_dependency_rounds")?,
                bytes: limit("max_preview_bytes")?,
            }),
            ("inconsistent_source_links", "inspect_sources") => Some(Self::InconsistentSources),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    OtherConfirmation,
    Inactive,
    Idle,
    Loading,
    Ready(Preview),
    Confirming(Preview),
    Applied(Preview),
    Stale,
    Unavailable,
    Incomplete(ImpactProblem),
    TargetUnavailable,
    Unknown,
    MissingAfterUnknown,
    Recovered,
    ChangedElsewhere,
    Revoked,
    ReviewedAfterUnknown(Preview),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    sequence: u64,
    selection: ForgetSelection,
    version: Option<String>,
}
impl Request {
    pub(crate) fn is_commit(&self) -> bool {
        self.version.is_some()
    }
    pub(crate) fn owner(&self) -> &ForgetOwner {
        &self.selection.owner
    }
    pub(crate) fn path(&self) -> String {
        let action = if self.version.is_some() {
            "commit"
        } else {
            "preview"
        };
        format!("/api/learning/forget/{action}")
    }
    pub(crate) fn body(&self) -> Value {
        let mut body = self.selection.wire();
        if let Some(version) = &self.version {
            body["learner_epoch"] = json!(self.selection.owner.learner_epoch);
            body["preview_digest"] = json!(version);
        }
        body
    }
}

pub(crate) struct ForgetState {
    selection: ForgetSelection,
    current: ForgetOwner,
    enabled: bool,
    selection_revoked: bool,
    sequence: u64,
    inspect_only: bool,
    reconcile_generation: bool,
    pub(crate) phase: Phase,
}
impl ForgetState {
    pub(crate) fn new(selection: ForgetSelection, current: ForgetOwner, enabled: bool) -> Self {
        let selection_revoked = selection.owner != current;
        let mut state = Self {
            selection,
            current,
            enabled,
            selection_revoked,
            sequence: 0,
            inspect_only: false,
            reconcile_generation: false,
            phase: Phase::Inactive,
        };
        if state.bound() {
            state.phase = Phase::Idle;
        }
        state
    }
    fn bound(&self) -> bool {
        self.enabled
            && !self.selection_revoked
            && self.current.valid()
            && (self.current == self.selection.owner
                || (self.reconcile_generation
                    && self.current.same_scope(&self.selection.owner)
                    && self.current.generation >= self.selection.owner.generation))
    }
    pub(crate) fn bind(
        &mut self,
        selection: &ForgetSelection,
        current: &ForgetOwner,
        enabled: bool,
    ) {
        if &self.selection == selection && &self.current == current && self.enabled == enabled {
            return;
        }
        let same_intent = self.selection == *selection
            && !self.selection_revoked
            && self.current.same_scope(current)
            && current.generation >= self.current.generation;
        if same_intent
            && matches!(
                self.phase,
                Phase::OtherConfirmation
                    | Phase::Confirming(_)
                    | Phase::Applied(_)
                    | Phase::Recovered
                    | Phase::ChangedElsewhere
                    | Phase::Revoked
                    | Phase::MissingAfterUnknown
                    | Phase::Unknown
                    | Phase::ReviewedAfterUnknown(_)
            )
        {
            // The commit can cancel active work and advance generation before its HTTP reply.
            // Keep the original ticket. A transport change grants no new permission to write.
            self.reconcile_generation |= self.current.generation != current.generation;
            self.current = current.clone();
            self.enabled = enabled;
            return;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.selection_revoked =
            (self.selection == *selection && self.selection_revoked) || selection.owner != *current;
        self.inspect_only = self.selection == *selection && self.inspect_only;
        self.reconcile_generation = false;
        self.selection = selection.clone();
        self.current = current.clone();
        self.enabled = enabled;
        self.phase = if self.bound() {
            if self.inspect_only {
                Phase::Unknown
            } else {
                Phase::Idle
            }
        } else {
            Phase::Inactive
        };
    }
    pub(crate) fn unresolved(&mut self) {
        self.inspect_only = true;
        self.phase = Phase::Unknown;
    }
    pub(crate) fn recovered(&mut self, status: crate::submission_recovery::Status) {
        use crate::submission_recovery::Status;
        self.inspect_only = true;
        self.phase = match status {
            Status::Accepted => Phase::Recovered,
            Status::Changed => Phase::ChangedElsewhere,
            Status::Revoked => Phase::Revoked,
            _ => Phase::Unknown,
        };
    }
    fn issue(&mut self, version: Option<String>) -> Request {
        self.sequence = self.sequence.wrapping_add(1);
        Request {
            sequence: self.sequence,
            selection: ForgetSelection {
                owner: self.current.clone(),
                ..self.selection.clone()
            },
            version,
        }
    }
    pub(crate) fn preview(&mut self) -> Option<Request> {
        if !self.bound()
            || !matches!(
                self.phase,
                Phase::Idle | Phase::Stale | Phase::Unavailable | Phase::Unknown
            )
        {
            return None;
        }
        self.phase = Phase::Loading;
        Some(self.issue(None))
    }
    pub(crate) fn revision(&self) -> u64 {
        self.sequence
    }
    pub(crate) fn confirm(&mut self, revision: u64) -> Option<Request> {
        let Phase::Ready(preview) = &self.phase else {
            return None;
        };
        if !self.bound() || self.inspect_only || revision != self.sequence {
            return None;
        }
        let version = preview.version.clone();
        self.phase = Phase::Confirming(preview.clone());
        Some(self.issue(Some(version)))
    }
    pub(crate) fn cancel(&mut self) -> bool {
        if matches!(self.phase, Phase::Confirming(_)) {
            return false;
        }
        self.sequence = self.sequence.wrapping_add(1);
        self.phase = Phase::Inactive;
        true
    }
    pub(crate) fn receive(&mut self, req: &Request, result: Result<(u16, Value), String>) -> bool {
        let live_commit = req.is_commit()
            && self.current.same_scope(&req.selection.owner)
            && self.current.generation >= req.selection.owner.generation
            && !self.selection_revoked;
        if (!self.bound() && !live_commit)
            || self.selection.root != req.selection.root
            || self.sequence != req.sequence
        {
            return false;
        }
        let accepts_result = matches!((&self.phase, &req.version), (Phase::Loading, None))
            || matches!((&self.phase,&req.version),(Phase::Confirming(expected),Some(version)) if &expected.version == version);
        if let Some(problem) = result
            .as_ref()
            .ok()
            .and_then(|(status, value)| ImpactProblem::from_response(*status, value))
            .filter(|_| accepts_result)
        {
            self.phase = Phase::Incomplete(problem);
            return true;
        }
        match (&self.phase, &req.version) {
            (Phase::Loading, None) => {
                let preview = match result {
                    Ok((200, value)) => Preview::parse(&req.selection, false, &value),
                    Ok((409, value)) if value["code"] == "target_unavailable" => {
                        self.phase = if self.inspect_only {
                            Phase::MissingAfterUnknown
                        } else {
                            Phase::TargetUnavailable
                        };
                        return true;
                    }
                    _ => None,
                };
                self.phase = match (preview, self.inspect_only) {
                    (Some(preview), false) => Phase::Ready(preview),
                    (Some(preview), true) => Phase::ReviewedAfterUnknown(preview),
                    (None, false) => Phase::Unavailable,
                    (None, true) => Phase::Unknown,
                };
            }
            (Phase::Confirming(expected), Some(version)) if version == &expected.version => {
                self.phase = match result {
                    Ok((200, value))
                        if Preview::parse(&req.selection, true, &value).as_ref()
                            == Some(expected) =>
                    {
                        Phase::Applied(expected.clone())
                    }
                    Ok((409, value)) if value["code"] == "stale_preview" => Phase::Stale,
                    Ok((409, value)) if value["code"] == "target_unavailable" => {
                        Phase::TargetUnavailable
                    }
                    // An unrecognized or incomplete result cannot establish that a write failed.
                    _ => {
                        self.inspect_only = true;
                        Phase::Unknown
                    }
                };
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner() -> ForgetOwner {
        ForgetOwner {
            namespace: "simulator".into(),
            learner_id: "l1".into(),
            learner_epoch: 7,
            session_id: "s1".into(),
            activity_id: "a1".into(),
            generation: 4,
        }
    }
    fn summary(owner: &ForgetOwner) -> ForgetSelection {
        ForgetSelection::summary(
            owner,
            &json!({"learner_id":owner.learner_id,"memory_id":"A","status":"active"}),
        )
        .unwrap()
    }
    fn state() -> ForgetState {
        ForgetState::new(summary(&owner()), owner(), true)
    }
    fn digest(label: &str) -> String {
        let bytes: Vec<_> = label.bytes().cycle().take(32).collect();
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }
    fn snapshot(request: &Request, status: &str, version: &str) -> Value {
        let choice = &request.selection;
        let mut impact = json!({"affected_turns":[]});
        for (field, _, _) in IMPACT_FIELDS {
            impact[*field] = json!([]);
        }
        match &choice.root {
            ForgetRoot::Summary { memory_id } => {
                impact["memories"] = json!([{"id":memory_id,"reason":"selected_summary"}]);
            }
            ForgetRoot::Source { event_id, .. } => impact["source_event_ids"] = json!([event_id]),
        }
        let mut value = json!({"schema_version":1,"identity":choice.owner.wire(),
            "namespace":choice.owner.namespace,"learner_id":choice.owner.learner_id,
            "learner_epoch":choice.owner.learner_epoch,"mode":choice.root.operation(),
            "target_id":choice.root.id(),"target_event_version":choice.root.version(),
            "preview_digest":digest(version),"impact":impact});
        if status == "applied" {
            value["committed"] = json!(true);
        }
        value
    }
    fn ready(state: &mut ForgetState, version: &str) -> u64 {
        let req = state.preview().unwrap();
        assert!(req.path().ends_with("/forget/preview"));
        assert!(!req
            .body()
            .as_object()
            .unwrap()
            .contains_key("preview_digest"));
        assert!(state.receive(&req, Ok((200, snapshot(&req, "previewed", version)))));
        assert!(matches!(state.phase, Phase::Ready(_)));
        state.revision()
    }

    #[test]
    fn only_the_complete_named_capability_enables_the_new_protocol() {
        let cap = json!({"contract_version":"selective_forget_v1","available":true});
        assert!(supported(&cap));
        for field in ["contract_version", "available"] {
            let mut partial = cap.clone();
            partial.as_object_mut().unwrap().remove(field);
            assert!(!supported(&partial));
        }
        assert!(!supported(&Value::Null));
    }

    #[test]
    fn original_source_needs_the_explicit_live_evidence_and_its_versioned_link() {
        let fixture: Value =
            serde_json::from_str(include_str!("../fixtures/memory-evidence-20261104.json"))
                .unwrap();
        let evidence = &fixture["records"][0]["response"];
        let owner = ForgetOwner {
            namespace: "real".into(),
            learner_id: evidence["memory"]["learner_id"].as_str().unwrap().into(),
            learner_epoch: 4,
            ..owner()
        };
        let source = &evidence["sources"][0];
        let root = ForgetSelection::source(&owner, evidence, source)
            .unwrap()
            .root;
        assert_eq!(
            (root.id(), root.version()),
            (
                source["event_id"].as_str().unwrap(),
                source["event_version"].as_u64()
            )
        );
        let mut changed = evidence.clone();
        changed["source_links"][0]["event_version"] = json!(909);
        assert!(ForgetSelection::source(&owner, &changed, source).is_none());
        let mut unknown_source = source.clone();
        unknown_source["event_id"] = json!("same-text-other-source");
        assert!(ForgetSelection::source(&owner, evidence, &unknown_source).is_none());
        let mut other = owner.clone();
        other.namespace = "simulator".into();
        assert!(ForgetSelection::source(&other, evidence, source).is_none());
        assert!(ForgetSelection::source(&owner, evidence, &evidence["memory"]).is_none());
    }

    #[test]
    fn cancel_is_read_only_and_a_late_result_cannot_reopen_confirmation() {
        let mut state = state();
        assert!(state.confirm(0).is_none());
        let req = state.preview().unwrap();
        assert!(state.preview().is_none());
        assert!(state.cancel());
        assert!(!state.receive(&req, Ok((200, snapshot(&req, "previewed", "x")))));
        assert!(state.confirm(req.sequence).is_none());
    }

    #[test]
    fn confirmed_impact_is_server_reported_and_clicks_cannot_repeat_the_write() {
        let mut state = state();
        let revision = ready(&mut state, "opaque");
        let req = state.confirm(revision).unwrap();
        assert_eq!(req.path(), "/api/learning/forget/commit");
        assert_eq!(req.body()["preview_digest"], digest("opaque"));
        assert!(state.confirm(revision).is_none());
        assert!(!state.cancel());
        assert!(state.receive(&req, Ok((200, snapshot(&req, "applied", "opaque")))));
        let Phase::Applied(actual) = &state.phase else {
            panic!("applied receipt missing")
        };
        assert_eq!(actual.impact["memories"].as_array().unwrap().len(), 1);
        assert_eq!(actual.impact["source_event_ids"], json!([]));
        assert!(!state.receive(&req, Ok((200, snapshot(&req, "applied", "opaque")))));
    }

    #[test]
    fn completed_receipt_survives_disconnect_and_reconnect_only_for_its_profile() {
        let mut state = state();
        let owner = owner();
        let selection = summary(&owner);
        let version = ready(&mut state, "applied-before-disconnect");
        let req = state.confirm(version).unwrap();
        let receipt = snapshot(&req, "applied", "applied-before-disconnect");
        assert!(state.receive(&req, Ok((200, receipt))));
        let confirmed = state.phase.clone();
        for enabled in [false, true] {
            state.bind(&selection, &owner, enabled);
            assert_eq!(state.phase, confirmed);
            assert!(state.preview().is_none());
            assert!(state.confirm(state.revision()).is_none());
        }
        let other = ForgetOwner {
            learner_id: "l2".into(),
            ..owner.clone()
        };
        state.bind(&selection, &other, true);
        state.bind(&selection, &owner, true);
        assert_eq!(state.phase, Phase::Inactive);
        assert!(state.preview().is_none());
    }

    #[test]
    fn state_poll_before_our_commit_response_preserves_only_the_original_confirmation() {
        let mut state = state();
        let original = owner();
        let selection = summary(&original);
        let revision = ready(&mut state, "graph");
        let req = state.confirm(revision).unwrap();
        let newer = ForgetOwner {
            generation: original.generation + 1,
            ..original.clone()
        };
        state.bind(&selection, &newer, true);
        assert!(matches!(state.phase, Phase::Confirming(_)));
        assert_eq!(state.revision(), req.sequence);
        assert!(state.confirm(revision).is_none() && state.preview().is_none());
        let mut wrong = snapshot(&req, "applied", "graph");
        wrong["identity"] = newer.wire();
        assert!(state.receive(&req, Ok((200, wrong))));
        assert_eq!(state.phase, Phase::Unknown);
        let read = state.preview().unwrap();
        assert_eq!(read.body()["identity"], newer.wire());
        assert!(state.receive(&read, Ok((409, json!({"code":"target_unavailable"})))));
        assert_eq!(state.phase, Phase::MissingAfterUnknown);
        assert!(state.confirm(state.revision()).is_none());

        let mut state = ForgetState::new(selection.clone(), original.clone(), true);
        let revision = ready(&mut state, "graph");
        let req = state.confirm(revision).unwrap();
        state.bind(&selection, &newer, true);
        assert!(state.receive(&req, Ok((200, snapshot(&req, "applied", "graph")))));
        assert!(matches!(state.phase, Phase::Applied(_)));
        assert!(!state.receive(&req, Ok((200, snapshot(&req, "applied", "graph")))));
    }

    #[test]
    fn changed_and_unknown_are_distinct_read_only_results_for_the_same_intent() {
        let mut state = state();
        let rev = ready(&mut state, "old");
        let write = state.confirm(rev).unwrap();
        assert!(state.receive(&write, Err("lost".into())));
        for (status, expected) in [
            (crate::submission_recovery::Status::Unknown, Phase::Unknown),
            (
                crate::submission_recovery::Status::Changed,
                Phase::ChangedElsewhere,
            ),
            (
                crate::submission_recovery::Status::Accepted,
                Phase::Recovered,
            ),
            (crate::submission_recovery::Status::Revoked, Phase::Revoked),
        ] {
            state.recovered(status);
            assert_eq!(state.phase, expected);
            assert!(state.confirm(state.revision()).is_none());
        }
    }
    #[test]
    fn stale_version_requires_new_preview_and_a_new_click() {
        let mut state = state();
        let old = ready(&mut state, "before-dependency-change");
        let apply = state.confirm(old).unwrap();
        assert!(state.receive(&apply, Ok((409, json!({"code":"stale_preview"})))));
        assert!(state.confirm(old).is_none());
        let new = ready(&mut state, "fresh-version");
        assert!(state.confirm(old).is_none());
        assert_eq!(
            state.confirm(new).unwrap().body()["preview_digest"],
            digest("fresh-version")
        );
    }

    #[test]
    fn unknown_confirmation_can_be_inspected_but_never_resent_by_this_flow() {
        for response in [
            Err("lost".into()),
            Ok((500, Value::Null)),
            Ok((200, json!({"status":"applied"}))),
        ] {
            let mut state = state();
            let old = ready(&mut state, "v1");
            let req = state.confirm(old).unwrap();
            assert!(state.receive(&req, response));
            assert_eq!(state.phase, Phase::Unknown);
            assert!(state.confirm(state.revision()).is_none());
            let inspect = state.preview().unwrap();
            assert!(inspect.path().ends_with("/preview"));
            assert!(state.receive(
                &inspect,
                Ok((200, snapshot(&inspect, "previewed", "still-present")))
            ));
            assert!(matches!(state.phase, Phase::ReviewedAfterUnknown(_)));
            assert!(state.confirm(state.revision()).is_none());
        }
    }

    #[test]
    fn owner_aba_and_new_source_version_drop_old_packets_and_buttons() {
        let mut state = state();
        let old = ready(&mut state, "v1");
        let apply = state.confirm(old).unwrap();
        let other = ForgetOwner {
            learner_id: "l2".into(),
            ..owner()
        };
        state.bind(&summary(&owner()), &other, true);
        state.bind(&summary(&owner()), &owner(), true);
        assert!(!state.receive(&apply, Ok((200, snapshot(&apply, "applied", "v1")))));
        assert!(state.preview().is_none());
        assert!(state.confirm(old).is_none());
        let source = |version| ForgetSelection {
            label: "original wording".into(),
            owner: owner(),
            root: ForgetRoot::Source {
                event_id: "x".into(),
                event_version: version,
            },
        };
        state.bind(&source(1), &owner(), true);
        let read = state.preview().unwrap();
        state.bind(&source(2), &owner(), true);
        assert!(!state.receive(&read, Ok((200, snapshot(&read, "previewed", "old-source")))));
        let current = ready(&mut state, "second-source");
        assert!(state.confirm(old).is_none());
        let req = state.confirm(current).unwrap();
        assert_eq!(
            req.body(),
            json!({"identity":owner().wire(),"mode":"withdraw_source","target_id":"x","learner_epoch":7,"preview_digest":digest("second-source")})
        );
    }

    #[test]
    fn mismatched_roots_identities_or_incomplete_counts_never_authorize_a_write() {
        for (field, value) in [
            ("namespace", json!("real")),
            ("learner_id", json!("else")),
            ("learner_epoch", json!(8)),
            ("target_id", json!("B")),
            ("identity", json!({"generation":-1})),
            ("mode", json!("withdraw_source")),
            ("impact", json!({"summaries":1})),
            ("preview_digest", json!("")),
            ("committed", json!(true)),
        ] {
            let mut state = state();
            let req = state.preview().unwrap();
            let mut response = snapshot(&req, "previewed", "one");
            response[field] = value;
            assert!(state.receive(&req, Ok((200, response))));
            assert_eq!(state.phase, Phase::Unavailable, "{field}");
            assert!(state.confirm(state.revision()).is_none());
        }
    }

    #[test]
    fn missing_turn_bindings_or_unknown_summary_reasons_cannot_authorize_confirmation() {
        let mut state = state();
        let req = state.preview().unwrap();
        let mut value = snapshot(&req, "previewed", "x");
        value["impact"]["turn_ids"] = json!(["t"]);
        assert!(Preview::parse(&req.selection, false, &value).is_none());
        value["impact"]["affected_turns"] = json!([{"turn_id":"t","session_id":"s","request_id":"r","role":"assistant","status":"shown","generation":0}]);
        assert!(Preview::parse(&req.selection, false, &value).is_some());
        value["impact"]["memories"][0]["reason"] = json!("guess");
        assert!(Preview::parse(&req.selection, false, &value).is_none());
    }
    #[test]
    fn rejected_incomplete_graphs_keep_server_limits_and_cannot_be_confirmed() {
        let mut flow = state();
        let req = flow.preview().unwrap();
        let issue = json!({"code":"impact_limit_exceeded","action":"review_scope","preview":null,"max_records":97,"max_dependency_rounds":9,"max_preview_bytes":30000});
        assert!(flow.receive(&req, Ok((409, issue.clone()))));
        assert_eq!(
            flow.phase,
            Phase::Incomplete(ImpactProblem::Limit {
                records: 97,
                rounds: 9,
                bytes: 30000
            })
        );
        assert!(flow.confirm(flow.revision()).is_none());
        let mut malformed = issue;
        malformed["max_preview_bytes"] = json!("30000");
        assert!(ImpactProblem::from_response(409, &malformed).is_none());
        let mut replacement = state();
        let revision = ready(&mut replacement, "v");
        let commit = replacement.confirm(revision).unwrap();
        assert!(replacement.receive(&commit,Ok((409,json!({"code":"inconsistent_source_links","action":"inspect_sources","preview":null})))));
        assert_eq!(
            replacement.phase,
            Phase::Incomplete(ImpactProblem::InconsistentSources)
        );
        assert!(replacement.confirm(replacement.revision()).is_none());
    }

    fn demonstration_preview() -> (ForgetSelection, Value) {
        let selection = ForgetSelection {
            owner: owner(),
            root: ForgetRoot::Source {
                event_id: "q-old".into(),
                event_version: 3,
            },
            label: String::new(),
        };
        let mut flow = ForgetState::new(selection.clone(), owner(), true);
        let request = flow.preview().unwrap();
        let mut reply = snapshot(&request, "preview", "v");
        let graph = &mut reply["impact"];
        for (field, _, _) in EXTENDED_IMPACT_FIELDS {
            graph[*field] = json!([]);
        }
        let bound = json!({"event_id":"event_scene_b99f3626c0ff52b5c5263b016c02a64828d0a16c0f7145b5c091c41271bc666a", "event_version":1,
            "namespace":"simulator","learner_id":"l1","session_id":"s-old","activity_id":"a-old",
            "question_event_id":"q-old","question_version":3, "hint_turn_id":"","hint_generation":null,
            "hint_sequence":-1,"hint_digest":null,"preceding_answer_id":null,"preceding_answer_version":null});
        let mut whole = bound.clone();
        whole["hint_turn_id"] = json!("whole");
        whole["hint_generation"] = json!(6);
        whole["hint_digest"] = json!("b".repeat(64));
        let mut segment = whole.clone();
        segment["hint_turn_id"] = json!("turn-segment");
        segment["hint_sequence"] = json!(0);
        segment["hint_digest"] =
            json!("8e9fd21bbd071526d2f3119db606210dbe42b1998b215c42b77b9cd91e5040c5");
        segment["preceding_answer_id"] = json!("prior");
        segment["preceding_answer_version"] = json!(2);
        graph["turn_ids"] = json!(["whole", "turn-segment"]);
        graph["affected_turns"] = json!(["whole","turn-segment"].map(|id| json!({"turn_id":id,"session_id":"s-old","generation":6,"request_id":"","role":"assistant","status":"shown"})));
        graph["hint_receipts"] = json!([
            {"turn_id":"whole","sequence":-1,"question_event_id":"q-old","preceding_answer_id":null},
            {"turn_id":"turn-segment","sequence":0,"question_event_id":"q-old","preceding_answer_id":"prior"}]);
        graph["demonstration_links"] = json!([bound, whole, segment]);
        (selection, reply)
    }

    #[test]
    fn teaching_demonstration_withdrawal_binds_selected_input_and_receipt() {
        let (selection, mut reply) = demonstration_preview();
        let impact = &mut reply["impact"];
        let event = impact["demonstration_links"][0]["event_id"].clone();
        let edge = json!({"event_id":event,"event_version":1,"namespace":"simulator","learner_id":"l1","session_id":"s-old",
            "activity_id":"a-old","request_id":"author-request","source_event_id":"q-old","source_version":3});
        impact["teaching_demonstrations"] = json!([edge]);
        impact["submission_receipts"] = json!([{"status":"accepted","request_id":"author-request","client_submission_id":"input",
            "session_id":"s-old","activity_id":"a-old","event_id":"q-old","event_version":3,"turn_id":"child-turn"}]);
        impact["demonstration_links"] = json!([impact["demonstration_links"][0]]);
        impact["demonstration_links"][0]["question_event_id"] = json!("separate-learning-question");
        let accepts = |value: &Value| {
            let parsed = Preview::parse(&selection, false, value).is_some();
            let mut committed = value.clone();
            committed["committed"] = json!(true);
            assert_eq!(
                Preview::parse(&selection, true, &committed).is_some(),
                parsed
            );
            assert_eq!(
                valid_recovery_impact(
                    &value["impact"],
                    "withdraw_source",
                    "q-old",
                    &selection.owner,
                    Some(3)
                ),
                parsed
            );
            parsed
        };
        assert!(accepts(&reply));
        for (field, value) in [
            ("namespace", json!("real")),
            ("request_id", json!("foreign")),
            ("activity_id", json!("wrong")),
            ("source_version", json!(2)),
            ("source_event_id", json!("other")),
            ("event_id", json!("unproven")),
            ("learner_id", json!("l2")),
        ] {
            let mut changed = reply.clone();
            changed["impact"]["teaching_demonstrations"][0][field] = value;
            assert!(!accepts(&changed), "{field}");
        }
        let mut changed = reply.clone();
        changed["impact"]["submission_receipts"] = json!([]);
        assert!(!accepts(&changed));
        changed = reply.clone();
        changed["impact"]["teaching_demonstrations"] = json!([edge, edge]);
        assert!(!accepts(&changed));
    }

    #[test]
    fn demonstration_links_bind_the_owner_versions_and_displayed_turns() {
        let (selection, reply) = demonstration_preview();
        let links = reply["impact"]["demonstration_links"].clone();
        let accepts = |value: &Value| {
            let parsed = Preview::parse(&selection, false, value).is_some();
            let mut committed = value.clone();
            committed["committed"] = json!(true);
            assert_eq!(
                Preview::parse(&selection, true, &committed).is_some(),
                parsed
            );
            let recovered = valid_recovery_impact(
                &value["impact"],
                "withdraw_source",
                "q-old",
                &selection.owner,
                selection.root.version(),
            );
            (parsed, recovered)
        };
        let mut without_links = reply.clone();
        without_links["impact"]
            .as_object_mut()
            .unwrap()
            .remove("demonstration_links");
        assert_eq!(accepts(&without_links), (true, true));
        assert_eq!(accepts(&reply), (true, true));
        for (row, field, value) in [
            (0, "namespace", json!("real")),
            (0, "learner_id", json!("l2")),
            (0, "activity_id", json!("foreign")),
            (0, "event_id", json!("q-old")),
            (0, "event_version", json!(2)),
            (0, "question_version", json!(0)),
            (0, "hint_sequence", json!(0)),
            (0, "hint_digest", json!("c".repeat(64))),
            (0, "kind", json!("played")),
            (1, "hint_generation", json!(5)),
            (1, "hint_digest", json!("B".repeat(64))),
            (1, "hint_sequence", json!(12)),
            (1, "preceding_answer_id", json!("prior")),
            (2, "preceding_answer_version", json!(null)),
            (2, "preceding_answer_version", json!(0)),
            (2, "preceding_answer_id", json!("q-old")),
        ] {
            let mut bad = reply.clone();
            bad["impact"]["demonstration_links"][row][field] = value;
            assert_eq!(accepts(&bad), (false, false), "{row} {field}");
        }
        for malformed in [Value::Null, json!([]), json!([links[0], links[0]])] {
            let mut bad = reply.clone();
            bad["impact"]["demonstration_links"] = malformed;
            assert_eq!(accepts(&bad), (false, false));
        }
        let mut missing = reply.clone();
        missing["impact"]["demonstration_links"][0]
            .as_object_mut()
            .unwrap()
            .remove("hint_digest");
        assert_eq!(accepts(&missing), (false, false));
        let mut missing_evidence = reply.clone();
        for (field, _, _) in EXTENDED_IMPACT_FIELDS {
            missing_evidence["impact"]
                .as_object_mut()
                .unwrap()
                .remove(*field);
        }
        assert_eq!(accepts(&missing_evidence), (false, false));
        let mut no_previous_version_witness = reply.clone();
        no_previous_version_witness["impact"]["hint_receipts"][0]
            .as_object_mut()
            .unwrap()
            .remove("preceding_answer_id");
        assert_eq!(accepts(&no_previous_version_witness), (false, false));
        let mut wrong_turn = reply.clone();
        wrong_turn["impact"]["affected_turns"][1]["role"] = json!("user");
        assert_eq!(accepts(&wrong_turn), (false, false));
        let mut substituted = reply.clone();
        substituted["impact"]["hint_receipts"][1]["preceding_answer_id"] =
            json!("different-answer");
        assert_eq!(accepts(&substituted), (false, false));
        let mut detached = reply.clone();
        detached["impact"]["demonstration_links"] = json!([links[0]]);
        detached["impact"]["demonstration_links"][0]["question_event_id"] = json!("other-question");
        assert_eq!(accepts(&detached), (false, false));
        let mut summary = reply["impact"].clone();
        summary["source_event_ids"] = json!([]);
        summary["memories"] = json!([{"id":"A","reason":"selected_summary"}]);
        summary["demonstration_links"] = json!([links[1], links[2]]);
        assert!(valid_recovery_impact(
            &summary,
            "forget_summary",
            "A",
            &selection.owner,
            None
        ));
        summary["demonstration_links"] = links.clone();
        assert!(!valid_recovery_impact(
            &summary,
            "forget_summary",
            "A",
            &selection.owner,
            None
        ));
        let mut foreign = selection.owner.clone();
        foreign.learner_id = "other".into();
        assert!(!valid_recovery_impact(
            &reply["impact"],
            "withdraw_source",
            "q-old",
            &foreign,
            None
        ));
        let mut changed = reply.clone();
        for row in changed["impact"]["demonstration_links"]
            .as_array_mut()
            .unwrap()
        {
            row["question_version"] = json!(4);
        }
        assert_eq!(accepts(&changed), (false, false));
    }

    #[test]
    fn confirming_a_demonstration_graph_requires_the_original_digest_and_every_reviewed_link() {
        let (selection, preview) = demonstration_preview();
        for change in ["none", "digest", "link"] {
            let mut state = ForgetState::new(selection.clone(), owner(), true);
            let read = state.preview().unwrap();
            assert!(state.receive(&read, Ok((200, preview.clone()))));
            let confirm = state.confirm(state.revision()).unwrap();
            let mut reply = preview.clone();
            reply["committed"] = json!(true);
            if change == "digest" {
                reply["preview_digest"] = json!(digest("different preview"));
            } else if change == "link" {
                // The replacement is well-formed and has precisely the same counts.
                reply["impact"]["demonstration_links"][2]["hint_digest"] = json!("c".repeat(64));
            }
            assert!(state.receive(&confirm, Ok((200, reply))));
            if change == "none" {
                assert!(matches!(state.phase, Phase::Applied(_)));
            } else {
                assert_eq!(state.phase, Phase::Unknown);
                assert!(state.confirm(state.revision()).is_none());
            }
        }
    }

    #[test]
    fn withdrawing_the_demonstration_can_leave_the_displayed_tutor_turns_intact() {
        let (selection, reply) = demonstration_preview();
        let mut graph = reply["impact"].clone();
        let demo = graph["demonstration_links"][0]["event_id"]
            .as_str()
            .unwrap()
            .to_owned();
        graph["source_event_ids"] = json!([demo]);
        graph["affected_turns"] = json!([]);
        graph["turn_ids"] = json!([]);
        graph["hint_receipts"] = json!([]);
        for link in graph["demonstration_links"].as_array_mut().unwrap() {
            link["session_id"] = json!(selection.owner.session_id);
            link["activity_id"] = json!(selection.owner.activity_id);
            if link["hint_turn_id"] != "" {
                link["hint_generation"] = json!(selection.owner.generation);
            }
        }
        assert!(valid_recovery_impact(
            &graph,
            "withdraw_source",
            &demo,
            &selection.owner,
            Some(1)
        ));
        graph["demonstration_links"][1]["hint_generation"] = json!(selection.owner.generation + 1);
        assert!(!valid_recovery_impact(
            &graph,
            "withdraw_source",
            &demo,
            &selection.owner,
            Some(1)
        ));
    }

    #[test]
    fn recovery_graph_requires_the_complete_extended_graph_and_exact_root() {
        let mut flow = state();
        let request = flow.preview().unwrap();
        let mut graph = snapshot(&request, "preview", "v")["impact"].clone();
        assert!(!valid_recovery_impact(
            &graph,
            "forget_summary",
            "A",
            &owner(),
            None
        ));
        for (field, _, _) in EXTENDED_IMPACT_FIELDS {
            graph[*field] = json!([]);
        }
        assert!(valid_recovery_impact(
            &graph,
            "forget_summary",
            "A",
            &owner(),
            None
        ));
        assert!(!valid_recovery_impact(
            &graph,
            "withdraw_source",
            "A",
            &owner(),
            None
        ));
        let mut malformed = graph.clone();
        malformed["submission_receipts"] =
            json!([{"status":"accepted","client_submission_id":"anything"}]);
        assert!(!valid_recovery_impact(
            &malformed,
            "forget_summary",
            "A",
            &owner(),
            None
        ));
        graph["future_destructive_effect"] = json!([]);
        assert!(!valid_recovery_impact(
            &graph,
            "forget_summary",
            "A",
            &owner(),
            None
        ));
    }

    #[test]
    fn changed_confirm_counts_or_token_do_not_establish_the_result() {
        for (field, replacement) in [
            ("preview_digest", json!("unrelated")),
            (
                "impact",
                json!({
                    "summaries": 2, "sources": 0, "derived": 2, "retained_shared_sources": 1
                }),
            ),
        ] {
            let mut state = state();
            let click = ready(&mut state, "v");
            let req = state.confirm(click).unwrap();
            let mut reply = snapshot(&req, "applied", "v");
            reply[field] = replacement;
            assert!(state.receive(&req, Ok((200, reply))));
            assert_eq!(state.phase, Phase::Unknown);
            let inspect = state.preview().unwrap();
            assert!(state.receive(&inspect, Err("offline".to_owned())));
            assert_eq!(state.phase, Phase::Unknown);
            assert!(state.confirm(state.revision()).is_none());
        }
    }
}
