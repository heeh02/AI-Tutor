use std::time::Instant;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    CompanionIdentity, execution::MotionExecutionKernel, motion::LITE_RIG_VERSION,
    motion_execution_capabilities,
};

const TARGET_MAX_AGE_MS: f64 = 400.0;
const IMAGE_SPACE: &str = "normalized_image_unmirrored";
const DEVICE_SPACE: &str = "windows_native_pan_tilt_degrees";

struct TargetDirection {
    horizontal: &'static str,
    vertical: &'static str,
    yaw_deg: i32,
    pitch_deg: i32,
    remaining_ms: f64,
}

impl TargetDirection {
    fn perception(&self) -> Value {
        json!({
            "space":IMAGE_SPACE, "horizontal":self.horizontal, "vertical":self.vertical,
            "distance":"unknown", "identity":"not_established", "three_dimensional_position":null
        })
    }

    fn virtual_hint(&self) -> Value {
        // Nominal screen-relative pose in the neutral, front-facing lite rig. Raw X
        // increases right, raw Y increases down. These are virtual angles only.
        json!({
            "transform_version":"image_band_to_lite_neck_v1", "source_space":IMAGE_SPACE,
            "space":"virtual_neck_degrees_right_up", "yaw_deg":self.yaw_deg,
            "pitch_deg":self.pitch_deg, "remaining_ms_at_snapshot":self.remaining_ms
        })
    }
}

fn age_ms(value: &Value) -> Option<f64> {
    value.as_f64().filter(|age| age.is_finite() && *age >= 0.0)
}

fn camera_session_id(camera: &Value) -> Option<&str> {
    camera["camera_session_id"].as_str().filter(|id| {
        !id.is_empty()
            && id.len() <= 128
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
    })
}

fn selected_direction(camera: &Value) -> Option<TargetDirection> {
    let age = age_ms(&camera["frame_age_ms"])?.max(age_ms(&camera["selected_last_seen_age_ms"])?);
    if camera["state"] != "running"
        || camera["selected_status"] != "visible"
        || camera["association_ambiguous"] != false
        || camera_session_id(camera).is_none()
        || camera["frame_id"].as_u64().is_none()
        || camera["target_generation"].as_u64().is_none()
        || camera["selection_generation"].as_u64().is_none()
        || age >= TARGET_MAX_AGE_MS
    {
        return None;
    }
    let key = camera["selected_track_key"]
        .as_str()
        .filter(|key| !key.is_empty())?;
    let mut matches = camera["tracks"]
        .as_array()?
        .iter()
        .filter(|track| track["track_key"].as_str() == Some(key));
    let track = matches.next()?;
    if matches.next().is_some()
        || !matches!(
            track.get("association_ambiguous"),
            None | Some(Value::Bool(false))
        )
    {
        return None;
    }
    let [x1, y1, x2, y2] = track["box"].as_array()?.as_slice() else {
        return None;
    };
    let coordinate = |v: &Value| v.as_f64().filter(|x| (0.0..=1.0).contains(x));
    let (x1, y1, x2, y2) = (
        coordinate(x1)?,
        coordinate(y1)?,
        coordinate(x2)?,
        coordinate(y2)?,
    );
    if x1 >= x2 || y1 >= y2 {
        return None;
    }
    let x = (x1 + x2) / 2.0;
    let y = (y1 + y2) / 2.0;
    let (horizontal, yaw_deg) = if x < 0.38 {
        ("left", -20)
    } else if x > 0.62 {
        ("right", 20)
    } else {
        ("center", 0)
    };
    let (vertical, pitch_deg) = if y < 0.38 {
        ("up", 12)
    } else if y > 0.62 {
        ("down", -12)
    } else {
        ("center", 0)
    };
    Some(TargetDirection {
        horizontal,
        vertical,
        yaw_deg,
        pitch_deg,
        remaining_ms: TARGET_MAX_AGE_MS - age,
    })
}

fn camera_pose(camera: &Value) -> Option<Value> {
    // CameraService already derived this display sample from the capture owner's
    // validated native readback. Require its provenance before projecting the axes.
    let pose = &camera["pose"];
    let epoch = camera_session_id(camera)?;
    let seq = pose["sample_seq"].as_u64().filter(|n| *n > 0)?;
    let age = pose["sample_age_ms"].as_u64()?;
    let limit = crate::camera_pose::DISPLAY_POSE_MAX_AGE_MS;
    if camera["state"] != "running"
        || pose["camera_session_id"] != epoch
        || pose["pose_source"] != "controller_readback"
        || pose["freshness"] != "fresh"
        || pose["active"] != true
        || pose["connected"] != true
        || pose["read_only"] != true
        || pose["coordinate_system"] != DEVICE_SPACE
        || age > limit
        || age_ms(&camera["frame_age_ms"])? > limit as f64
    {
        return None;
    }
    let pan = pose["pan_deg"]
        .as_i64()
        .filter(|v| (-180..=180).contains(v))?;
    let tilt = pose["tilt_deg"]
        .as_i64()
        .filter(|v| (-90..=90).contains(v))?;
    Some(
        json!({"pan_deg":pan,"tilt_deg":tilt,"coordinate_system":DEVICE_SPACE,
        "sample_seq":seq,"sample_age_ms":age,"read_only":true,"encoder_verified":false}),
    )
}

// A registered renderer reports pose and progress independently of planning.
// Keep the registry facts (binding, rig and mount state), as well as unknown
// top-level facts, in the digest. Legacy unbound worlds retain their original checks.
pub(super) fn clear_renderer_samples(world: &mut Value) -> bool {
    let runtime_removed = world
        .as_object_mut()
        .is_some_and(|fields| fields.remove("execution_runtime").is_some());
    let Some(virtual_state) = world.get_mut("virtual").and_then(Value::as_object_mut) else {
        return runtime_removed;
    };
    if !virtual_state
        .get("renderer_binding")
        .is_some_and(Value::is_object)
    {
        return runtime_removed;
    }
    let mut changed = runtime_removed;
    for key in [
        "position",
        "yaw_deg",
        "observation",
        "active_plan",
        "previous_mount_action",
    ] {
        if let Some(value) = virtual_state.get_mut(key) {
            changed |= !value.is_null();
            *value = Value::Null;
        }
    }
    changed
}

pub(super) fn planning_revision(world: &Value) -> Option<String> {
    let mut facts = world.clone();
    facts.as_object_mut()?.remove("world_revision");
    clear_renderer_samples(&mut facts);
    let perception = facts.get_mut("perception")?.as_object_mut()?;
    perception.remove("frame_id");
    perception.remove("frame_age_ms");
    if let Some(pose) = perception.get_mut("camera_pose")?.as_object_mut() {
        pose.remove("sample_seq");
        pose.remove("sample_age_ms");
    }
    if let Some(hint) = facts
        .get_mut("virtual")?
        .get_mut("attention_hint")?
        .as_object_mut()
    {
        hint.remove("remaining_ms_at_snapshot");
    }
    Some(format!(
        "world_{:x}",
        Sha256::digest(facts.to_string().as_bytes())
    ))
}

pub fn world_snapshot(
    identity: Option<&CompanionIdentity>,
    camera: &Value,
    renderer: &str,
) -> Value {
    let mut world = build_world(identity, camera, renderer, Value::Null);
    world["execution_runtime"] = json!({"schema_version":"motion_runtime_projection_v1",
        "capabilities":motion_execution_capabilities(),"recovery":null,"diagnostics":null});
    world
}

pub fn world_snapshot_with_execution(
    identity: &CompanionIdentity,
    camera: &Value,
    kernel: &mut MotionExecutionKernel,
    now: Instant,
) -> Value {
    let mut world = planning_world_with_execution(identity, camera, kernel, now);
    world["execution_runtime"] = json!({"schema_version":"motion_runtime_projection_v1",
        "capabilities":motion_execution_capabilities(),
        "recovery":kernel.recovery_projection(identity, now),
        "diagnostics":kernel.diagnostics_for(identity, now)});
    world
}

/// The same planning facts without constructing local recovery/diagnostic views.
/// Claim's original start window includes this work, so keep the fast path bounded.
pub fn planning_world_with_execution(
    identity: &CompanionIdentity,
    camera: &Value,
    kernel: &mut MotionExecutionKernel,
    now: Instant,
) -> Value {
    build_world(
        Some(identity),
        camera,
        "lite",
        kernel.world_projection(identity, now),
    )
}

fn build_world(
    identity: Option<&CompanionIdentity>,
    camera: &Value,
    renderer: &str,
    projection: Value,
) -> Value {
    let owner = identity.map(CompanionIdentity::as_value);
    let rig = (renderer == "lite").then_some(LITE_RIG_VERSION);
    let epoch = camera_session_id(camera);
    let selected = camera["selected_status"].as_str().filter(|s| {
        matches!(
            *s,
            "visible" | "temporarily_lost" | "unselected" | "unavailable"
        )
    });
    let selection_generation = camera["selection_generation"].as_u64();
    let target_generation = camera["target_generation"].as_u64();
    let direction = selected_direction(camera);
    let target = direction.as_ref().map(TargetDirection::perception);
    let hint = direction
        .as_ref()
        .filter(|_| rig.is_some())
        .map(TargetDirection::virtual_hint);
    let pose = camera_pose(camera);
    let mut world = json!({
        "protocol_version":1, "identity":owner,
        "world_revision_scope":"planning_projection", "rig_version":rig, "renderer":renderer,
        "virtual":{
            "authority":"browser_renderer", "position":null, "yaw_deg":null, "active_plan":null,
            "attention_hint":hint, "note":"virtual_pose_not_yet_shared_with_core"
        },
        "perception":{
            "capture_running":camera["state"] == "running",
            "camera_session_id":epoch, "frame_id":camera["frame_id"].as_u64(),
            "frame_age_ms":age_ms(&camera["frame_age_ms"]), "selected_status":selected,
            "selection_generation":selection_generation, "target_generation":target_generation,
            "target":target, "camera_pose":pose
        },
        "execution":{"virtual_only":true,"actuator_execution":false}
    });
    if let Value::Object(projection) = projection {
        let virtual_state = world["virtual"]
            .as_object_mut()
            .expect("virtual world object");
        virtual_state.extend(projection);
        virtual_state.insert(
            "note".into(),
            json!("root_pose_is_last_accepted_browser_report"),
        );
    }
    world["world_revision"] = json!(
        planning_revision(&world).expect("world projection has perception and virtual fields")
    );
    world
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Value {
        json!({"state":"running","camera_session_id":"camera-a","frame_id":7,
            "frame_age_ms":50,"selected_last_seen_age_ms":50,"selection_generation":1,"target_generation":2,"selected_status":"visible","selected_track_key":"opaque-track",
            "association_ambiguous":false,"tracks":[{"track_key":"opaque-track","association_ambiguous":false,"box":[0.05,0.4,0.2,0.7]}],
            "pose":{"pose_source":"controller_readback","freshness":"fresh","active":true,
                "connected":true,"pan_deg":12,"tilt_deg":-3,"read_only":true,
                "camera_session_id":"camera-a","coordinate_system":DEVICE_SPACE,"sample_seq":3,"sample_age_ms":80}})
    }

    #[test]
    fn world_projects_direction_without_inventing_identity_or_position() {
        let world = world_snapshot(None, &camera(), "lite");
        assert_eq!(world["perception"]["target"]["horizontal"], "left");
        assert_eq!(world["perception"]["target"]["distance"], "unknown");
        assert!(world["perception"]["target"]["three_dimensional_position"].is_null());
        assert_eq!(world["perception"]["camera_pose"]["pan_deg"], 12);
        assert!(!world.to_string().contains("opaque-track"));
        assert_eq!(world["execution"]["actuator_execution"], false);
    }

    #[test]
    fn stale_ambiguous_or_malformed_targets_cannot_drive_attention() {
        for (field, value) in [
            ("frame_age_ms", json!(400)),
            ("selected_status", json!("temporarily_lost")),
            ("association_ambiguous", json!(true)),
        ] {
            let mut input = camera();
            input[field] = value;
            assert!(world_snapshot(None, &input, "lite")["perception"]["target"].is_null());
        }
        let mut input = camera();
        input["tracks"][0]["box"] = json!([0.8, 0.2, 0.4, 0.7]);
        assert!(world_snapshot(None, &input, "lite")["perception"]["target"].is_null());
        input = camera();
        input["pose"]["freshness"] = json!("stale");
        assert!(world_snapshot(None, &input, "lite")["perception"]["camera_pose"].is_null());
    }

    #[test]
    fn projection_expires_the_observation_and_uses_only_unmirrored_image_directions() {
        let mut c = camera();
        c["tracks"][0]["box"] = json!([0.65, 0.0, 0.9, 0.3]);
        c["selected_last_seen_age_ms"] = json!(310.0);
        c["preview_mirrored"] = json!(true);
        let world = world_snapshot(None, &c, "lite");
        let hint = &world["virtual"]["attention_hint"];
        assert_eq!(hint["yaw_deg"], 20);
        assert_eq!(hint["pitch_deg"], 12);
        assert_eq!(hint["source_space"], IMAGE_SPACE);
        assert_eq!(hint["remaining_ms_at_snapshot"].as_f64(), Some(90.0));
        assert_eq!(world["perception"]["camera_pose"]["tilt_deg"], -3);
        assert!(world_snapshot(None, &c, "unknown")["virtual"]["attention_hint"].is_null());

        let mut bottom_left = c.clone();
        bottom_left["tracks"][0]["box"] = json!([0.05, 0.7, 0.2, 0.95]);
        let left = world_snapshot(None, &bottom_left, "lite");
        assert_eq!(left["virtual"]["attention_hint"]["yaw_deg"], -20);
        assert_eq!(left["virtual"]["attention_hint"]["pitch_deg"], -12);
        let mut center = c.clone();
        center["tracks"][0]["box"] = json!([0.4, 0.4, 0.6, 0.6]);
        let neutral = world_snapshot(None, &center, "lite");
        assert_eq!(neutral["virtual"]["attention_hint"]["yaw_deg"], 0);
        assert_eq!(neutral["virtual"]["attention_hint"]["pitch_deg"], 0);
        for (pointer, invalid) in [
            ("/selected_last_seen_age_ms", json!(400)),
            ("/frame_age_ms", json!(-1)),
            ("/camera_session_id", Value::Null),
            ("/frame_id", json!("7")),
            ("/selected_track_key", json!("")),
            ("/association_ambiguous", Value::Null),
            ("/tracks/0/association_ambiguous", json!(true)),
            ("/target_generation", Value::Null),
        ] {
            let mut bad = c.clone();
            *bad.pointer_mut(pointer).unwrap() = invalid;
            assert!(
                world_snapshot(None, &bad, "lite")["virtual"]["attention_hint"].is_null(),
                "{pointer}"
            );
        }
        let duplicate = c["tracks"][0].clone();
        c["tracks"].as_array_mut().unwrap().push(duplicate);
        assert!(world_snapshot(None, &c, "lite")["perception"]["target"].is_null());
    }

    #[test]
    fn native_pose_must_belong_to_the_current_capture_and_display_contract() {
        for (pointer, bad) in [
            ("/state", json!("closed")),
            ("/pose/camera_session_id", json!("other")),
            ("/pose/read_only", json!(false)),
            ("/pose/coordinate_system", json!("virtual")),
            ("/pose/sample_age_ms", json!(1001)),
            ("/pose/sample_seq", json!(0)),
            ("/pose/pan_deg", json!(181)),
            ("/pose/tilt_deg", json!("7")),
        ] {
            let mut c = camera();
            *c.pointer_mut(pointer).unwrap() = bad;
            assert!(
                world_snapshot(None, &c, "lite")["perception"]["camera_pose"].is_null(),
                "{pointer}"
            );
        }
    }

    #[test]
    fn revision_tracks_planning_facts_across_polls_captures_and_learners() {
        let c = camera();
        let base = world_snapshot(None, &c, "lite");
        assert_eq!(base["rig_version"], LITE_RIG_VERSION);
        assert_eq!(base["world_revision_scope"], "planning_projection");
        assert!(
            base["world_revision"]
                .as_str()
                .unwrap()
                .starts_with("world_")
        );
        let mut next = c.clone();
        next["frame_id"] = json!(8);
        next["frame_age_ms"] = json!(110);
        next["pose"]["sample_age_ms"] = json!(125);
        next["pose"]["sample_seq"] = json!(4);
        let same = world_snapshot(None, &next, "lite");
        assert_eq!(base["world_revision"], same["world_revision"]);
        assert_ne!(
            base["perception"]["frame_id"],
            same["perception"]["frame_id"]
        );
        for (pointer, change) in [
            ("/camera_session_id", json!("camera-b")),
            ("/target_generation", json!(9)),
            ("/selection_generation", json!(9)),
            ("/selected_last_seen_age_ms", json!(400)),
            ("/tracks/0/box", json!([0.7, 0.4, 0.9, 0.7])),
            ("/pose/pan_deg", json!(13)),
            ("/pose/sample_age_ms", json!(1001)),
        ] {
            let mut changed = c.clone();
            *changed.pointer_mut(pointer).unwrap() = change;
            assert_ne!(
                base["world_revision"],
                world_snapshot(None, &changed, "lite")["world_revision"],
                "{pointer}"
            );
        }
        let id = CompanionIdentity::from_session(
            "real",
            &json!({"namespace":"real","learner_id":"l","session_id":"s","generation":0}),
            &json!({"namespace":"real","learner_id":"l","epoch":0}),
        )
        .unwrap();
        assert_ne!(
            base["world_revision"],
            world_snapshot(Some(&id), &c, "lite")["world_revision"]
        );
        let unknown = world_snapshot(None, &c, "unknown");
        assert!(unknown["rig_version"].is_null());
        assert_ne!(base["world_revision"], unknown["world_revision"]);
    }
}
