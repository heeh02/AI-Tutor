//! Proposed optional teaching projection. It authorizes no execution by itself.
use crate::scene_workflow::{counter, exact, id, identity_matches, scene_capable};
use serde_json::{json, Value};

pub const PROPOSAL_VERSION: &str = "companion_scene_proposal_v1";
pub const INTENT_VERSION: &str = "companion_activity_scene_intent_v1";
pub const PROJECTION_VERSION: &str = "companion_teaching_scene_projection_v1";
pub const BRIDGE_VERSION: &str = "companion_teaching_scene_bridge_v1";
const LAST_DECISION: &str = "ai-tutor.scene-decision.v1";

pub fn advertised(scene: &Value) -> bool {
    let extension = &scene["activity_intents"];
    scene_capable(scene)
        && extension["available"] == true
        && extension["contract_version"] == INTENT_VERSION
        && extension["proposal_version"] == PROPOSAL_VERSION
        && extension["source_contract"] == "learning_submission_v2"
        && extension["creator"] == "bound_renderer_bridge"
        && extension["max_steps"] == 64
        && extension["max_replans"] == 4
        && extension["max_task_duration_ms"] == 60_000
        && extension["active_pointing"] == false
        && extension["skills"].as_array().is_some_and(|skills| {
            skills.len() == 2
                && skills.contains(&json!("approach_face"))
                && skills.contains(&json!("approach_face_wave"))
        })
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Review {
    Absent,
    Unavailable,
    Preview { wave: bool, red_block: bool },
}

pub struct TeachingActivity<'a> {
    pub identity: &'a Value,
    pub activity: &'a str,
    pub confirmed_request: Option<&'a str>,
    pub source: &'a Value,
}

fn valid_budget(v: &Value) -> bool {
    exact(v, &["max_steps", "max_replans", "timeout_ms"])
        && counter(&v["max_steps"]).is_some_and(|n| (1..=64).contains(&n))
        && counter(&v["max_replans"]).is_some_and(|n| n <= 4)
        && counter(&v["timeout_ms"]).is_some_and(|n| (1..=60_000).contains(&n))
}

fn target_revision(value: &Value) -> Option<(&str, u64)> {
    exact(value, &["entity_id", "revision"]).then_some(())?;
    Some((
        id(&value["entity_id"])?,
        counter(&value["revision"]).filter(|v| *v > 0)?,
    ))
}

/// The source and request come independently from a verified, live ordinary-turn receipt.
/// All semantic fields and bounds follow the A13_INTENT_PROPOSAL at c71706de.
pub fn review(
    offer: &Value,
    scene: &Value,
    context: &Value,
    current: &TeachingActivity<'_>,
    now_ms: u64,
) -> Review {
    let intent = &offer["activity_intent"];
    if !advertised(scene)
        || context["schema_version"] != BRIDGE_VERSION
        || offer["schema_version"] != PROJECTION_VERSION
        || !identity_matches(&offer["identity"], current.identity)
        || offer["activity_id"] != current.activity
        || id(&offer["activity_id"]).is_none()
        || intent.is_null()
        || id(&intent["opportunity_id"]).is_none()
        || intent["opportunity_id"].as_str() != current.confirmed_request
        || !exact(
            current.source,
            &["client_submission_id", "original_generation"],
        )
        || id(&current.source["client_submission_id"]).is_none()
        || counter(&current.source["original_generation"]).is_none()
        || intent["source"] != *current.source
    {
        return Review::Absent;
    }
    let selection = &intent["proposal"];
    let timely = counter(&offer["issued_at_ms"])
        .zip(counter(&offer["expires_at_ms"]))
        .is_some_and(|(start, end)| start <= now_ms && now_ms < end && end - start <= 60_000);
    if !exact(
        offer,
        &[
            "schema_version",
            "identity",
            "activity_id",
            "scene_instance_id",
            "layout_revision",
            "issued_at_ms",
            "expires_at_ms",
            "activity_intent",
        ],
    ) || !exact(
        intent,
        &[
            "schema_version",
            "opportunity_id",
            "source",
            "expected_target",
            "proposal",
        ],
    ) || intent["schema_version"] != INTENT_VERSION
        || !exact(selection, &["schema_version", "skill", "target", "budget"])
        || selection["schema_version"] != PROPOSAL_VERSION
        || !valid_budget(&selection["budget"])
        || !timely
        || !exact(
            context,
            &[
                "schema_version",
                "scene_instance_id",
                "layout_revision",
                "targets",
            ],
        )
        || id(&context["scene_instance_id"]).is_none()
        || offer["scene_instance_id"] != context["scene_instance_id"]
        || !counter(&context["layout_revision"]).is_some_and(|n| n > 0)
        || offer["layout_revision"] != context["layout_revision"]
    {
        return Review::Unavailable;
    }
    let Some(expected) = target_revision(&intent["expected_target"]) else {
        return Review::Unavailable;
    };
    let Some(targets) = context["targets"]
        .as_array()
        .filter(|items| items.len() <= 128)
    else {
        return Review::Unavailable;
    };
    let mut found = false;
    let mut seen = std::collections::HashSet::new();
    for item in targets {
        let Some(instance) = target_revision(item) else {
            return Review::Unavailable;
        };
        if !seen.insert(instance.0) {
            return Review::Unavailable;
        }
        found |= instance == expected;
    }
    let target = &selection["target"];
    let matches = target == &json!({"entity_id":expected.0})
        || (targets.len() == 1 && target == &json!({"only_target":true}));
    if !found || !matches {
        return Review::Unavailable;
    }
    let wave = match selection["skill"].as_str() {
        Some("approach_face") => false,
        Some("approach_face_wave") => true,
        _ => return Review::Unavailable,
    };
    Review::Preview {
        wave,
        red_block: expected.0 == "red-block",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Accepted,
    Rejected,
    Interrupted,
}

impl Choice {
    fn name(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Interrupted => "interrupted",
        }
    }
}

/// Keep only the scope, opportunity and decision. An accepted opportunity stays consumed even
/// if the bridge threw after entering its handler. An accepted marker is never an execution fact.
fn decision_key(proposal: &Value) -> Value {
    json!([
        proposal["identity"],
        proposal["activity_id"],
        proposal["activity_intent"]["opportunity_id"]
    ])
}

const MAX_DECISIONS: usize = 32;

fn decisions(raw: &str) -> Option<Vec<Value>> {
    let value: Value = (raw.len() <= 65_536)
        .then(|| serde_json::from_str(raw).ok())
        .flatten()?;
    if let Some(list) = value.as_array().filter(|rows| rows.len() <= MAX_DECISIONS) {
        return Some(list.clone());
    }
    // A single correlation record was used before per-opportunity storage.
    (value["key"].is_array() && value["choice"].is_string()).then(|| vec![value])
}

fn prior(rows: &[Value], key: &Value) -> Option<Choice> {
    match rows.iter().find(|row| &row["key"] == key)?["choice"].as_str()? {
        "accepted" => Some(Choice::Accepted),
        "rejected" => Some(Choice::Rejected),
        "interrupted" => Some(Choice::Interrupted),
        _ => None,
    }
}

pub fn recalled(proposal: &Value) -> Option<Choice> {
    let stored = web_sys::window()?
        .session_storage()
        .ok()??
        .get_item(LAST_DECISION)
        .ok()??;
    prior(&decisions(&stored)?, &decision_key(proposal))
}

fn add_decision(rows: &mut Vec<Value>, proposal: &Value, choice: Choice, now: u64) -> bool {
    let key = decision_key(proposal);
    if prior(rows, &key).is_some() {
        return false;
    }
    if rows.len() >= MAX_DECISIONS {
        // Keep every unexpired decision. Full live capacity blocks handoff instead of evicting a live opportunity.
        let Some(index) = rows
            .iter()
            .position(|row| counter(&row["expires_at_ms"]).is_some_and(|v| v <= now))
        else {
            return false;
        };
        rows.remove(index);
    }
    rows.push(json!({"key":key,"choice":choice.name(),"expires_at_ms":proposal["expires_at_ms"]}));
    true
}

pub fn remember(proposal: &Value, choice: Choice) -> bool {
    let Some(storage) = web_sys::window().and_then(|w| w.session_storage().ok().flatten()) else {
        return false;
    };
    let Ok(raw) = storage.get_item(LAST_DECISION) else {
        return false;
    };
    let Some(mut rows) = raw
        .as_deref()
        .map(decisions)
        .unwrap_or_else(|| Some(Vec::new()))
    else {
        return false;
    };
    if !add_decision(&mut rows, proposal, choice, js_sys::Date::now() as u64) {
        return false;
    }
    let serialized = json!(rows).to_string();
    storage.set_item(LAST_DECISION, &serialized).is_ok()
        && storage.get_item(LAST_DECISION).ok().flatten().as_deref() == Some(serialized.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Value, Value, Value, Value, Value) {
        let identity = crate::scene_workflow::tests::owner()["expected_identity"].clone();
        let scene = json!({"available":true,"contract_version":"companion_scene_task_v1","backend_id":"kinematic_v1",
            "snapshot_version":"companion_scene_snapshot_room_v1","virtual_only":true,"actuator_execution":false,
            "activity_intents":{"available":true,"proposal_version":PROPOSAL_VERSION,"contract_version":INTENT_VERSION,
             "source_contract":"learning_submission_v2","creator":"bound_renderer_bridge",
             "skills":["approach_face","approach_face_wave"],"max_steps":64,"max_replans":4,
             "max_task_duration_ms":60000,"active_pointing":false}});
        let context = json!({"schema_version":BRIDGE_VERSION,"scene_instance_id":"scene-1","layout_revision":1,
            "targets":[{"entity_id":"red-block","revision":1}]});
        let source = json!({"client_submission_id":"input-1","original_generation":2});
        let offer = json!({"schema_version":PROJECTION_VERSION,"identity":identity,"activity_id":"act-1",
            "scene_instance_id":"scene-1","layout_revision":1,"issued_at_ms":1_800_000_000_000u64,"expires_at_ms":1_800_000_060_000u64,
            "activity_intent":{"schema_version":INTENT_VERSION,"opportunity_id":"teach-17","source":source,"expected_target":{"entity_id":"red-block","revision":1},
                "proposal":{"schema_version":PROPOSAL_VERSION,"skill":"approach_face_wave","target":{"entity_id":"red-block"},
                    "budget":{"max_steps":16,"max_replans":2,"timeout_ms":20000}}}});
        (identity, source, scene, context, offer)
    }

    #[test]
    fn activity_advertisement_requires_the_complete_a13_contract() {
        let (_, _, scene, _, _) = setup();
        assert!(advertised(&scene));
        for (field, value) in [
            ("available", json!(false)),
            ("contract_version", json!("unknown")),
            ("proposal_version", json!("unknown")),
            ("source_contract", json!("unknown")),
            ("creator", json!("model")),
            ("max_steps", json!(65)),
            ("max_replans", json!(5)),
            ("max_task_duration_ms", json!(60001)),
            ("active_pointing", json!(true)),
            ("skills", json!(["approach_face", "approach_face"])),
        ] {
            let mut changed = scene.clone();
            changed["activity_intents"][field] = value;
            assert!(!advertised(&changed), "accepted incompatible field {field}");
        }
        let mut old = scene.clone();
        old.as_object_mut().unwrap().remove("activity_intents");
        old["teaching_intents"] = json!({"available":true,"intent_version":INTENT_VERSION,
            "proposal_version":PROPOSAL_VERSION,"bridge_version":BRIDGE_VERSION,"decision_mode":"explicit"});
        assert!(!advertised(&old));
    }

    #[test]
    fn decisions_survive_interleaved_opportunities_and_never_evict_a_live_acceptance() {
        let (_, _, _, _, mut offer) = setup();
        let original = offer.clone();
        let mut rows = Vec::new();
        assert!(add_decision(&mut rows, &offer, Choice::Accepted, 1));
        let accepted = decision_key(&offer);
        for i in 1..MAX_DECISIONS {
            offer["activity_intent"]["opportunity_id"] = json!(format!("offer-{i}"));
            assert!(add_decision(&mut rows, &offer, Choice::Rejected, 1));
        }
        assert_eq!(prior(&rows, &accepted), Some(Choice::Accepted));
        offer["activity_intent"]["opportunity_id"] = json!("another");
        assert!(!add_decision(&mut rows, &offer, Choice::Accepted, 1));
        assert!(!add_decision(&mut rows, &original, Choice::Accepted, 1));
        rows[1]["expires_at_ms"] = json!(2);
        assert!(add_decision(&mut rows, &offer, Choice::Rejected, 3));
        assert_eq!(prior(&rows, &accepted), Some(Choice::Accepted));
    }

    #[test]
    fn preview_requires_a_current_receipt_renderer_target_and_complete_capability() {
        let (identity, source, mut scene, context, offer) = setup();
        let check = |v: &Value, cap: &Value, ctx: &Value, req: Option<&str>, time: u64| {
            review(
                v,
                cap,
                ctx,
                &TeachingActivity {
                    identity: &identity,
                    activity: "act-1",
                    confirmed_request: req,
                    source: &source,
                },
                time,
            )
        };
        let time = 1_800_000_000_000;
        assert_eq!(
            check(&offer, &scene, &context, Some("teach-17"), time),
            Review::Preview {
                wave: true,
                red_block: true
            }
        );
        for request in [None, Some("old-request")] {
            assert_eq!(
                check(&offer, &scene, &context, request, time),
                Review::Absent
            );
        }
        assert_eq!(
            check(&offer, &scene, &Value::Null, Some("teach-17"), time),
            Review::Absent
        );
        for (field, value) in [
            ("scene_instance_id", json!("new")),
            ("layout_revision", json!(2)),
            ("targets", json!([])),
            ("targets", json!([{"entity_id":"red-block","revision":2}])),
        ] {
            let mut changed = context.clone();
            changed[field] = value;
            assert_eq!(
                check(&offer, &scene, &changed, Some("teach-17"), time),
                Review::Unavailable
            );
        }
        let mut other = offer.clone();
        other["activity_intent"]["source"]["client_submission_id"] = json!("different-input");
        assert_eq!(
            check(&other, &scene, &context, Some("teach-17"), time),
            Review::Absent
        );
        assert_eq!(
            check(&offer, &scene, &context, Some("teach-17"), time + 60_000),
            Review::Unavailable
        );
        scene["activity_intents"]["contract_version"] = Value::Null;
        assert_eq!(
            check(&offer, &scene, &context, Some("teach-17"), time),
            Review::Absent
        );
    }

    #[test]
    fn a13_selection_rejects_ambiguity_authority_confused_skills_and_out_of_budget_values() {
        let (identity, source, scene, context, offer) = setup();
        let check = |p: &Value, ctx: &Value| {
            review(
                p,
                &scene,
                ctx,
                &TeachingActivity {
                    identity: &identity,
                    activity: "act-1",
                    confirmed_request: Some("teach-17"),
                    source: &source,
                },
                1_800_000_000_002,
            )
        };
        for (path, value) in [
            ("target", json!({"entity_id":"whale"})),
            ("target", json!({"entity_id":["red-block","low-post"]})),
            ("skill", json!("grasp")),
            ("execution_token", json!("grant")),
            ("x", json!(0.5)),
        ] {
            let mut wrong = offer.clone();
            wrong["activity_intent"]["proposal"][path] = value;
            assert_eq!(check(&wrong, &context), Review::Unavailable);
        }
        for (field, value) in [
            ("max_steps", json!(65)),
            ("max_steps", json!(1.0)),
            ("max_replans", json!(5)),
            ("timeout_ms", json!(60_001)),
        ] {
            let mut wrong = offer.clone();
            wrong["activity_intent"]["proposal"]["budget"][field] = value;
            assert_eq!(check(&wrong, &context), Review::Unavailable);
        }
        let mut only = offer.clone();
        only["activity_intent"]["proposal"]["target"] = json!({"only_target":true});
        only["activity_intent"]["proposal"]["skill"] = json!("approach_face");
        assert_eq!(
            check(&only, &context),
            Review::Preview {
                wave: false,
                red_block: true
            }
        );
        let mut ambiguous = context.clone();
        ambiguous["targets"] =
            json!([{"entity_id":"red-block","revision":1},{"entity_id":"blue-block","revision":1}]);
        assert_eq!(check(&only, &ambiguous), Review::Unavailable);
        only["activity_intent"] = Value::Null;
        assert_eq!(check(&only, &context), Review::Absent);
    }
}
