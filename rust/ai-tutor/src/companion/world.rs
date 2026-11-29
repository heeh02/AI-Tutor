use serde_json::{Value, json};

use super::CompanionIdentity;

fn band(value: f64) -> &'static str {
    if value < 0.38 {
        "low"
    } else if value > 0.62 {
        "high"
    } else {
        "center"
    }
}

fn selected_direction(camera: &Value) -> Value {
    let fresh = camera["state"] == "running"
        && camera["selected_status"] == "visible"
        && camera["association_ambiguous"] != true
        && camera["frame_age_ms"]
            .as_f64()
            .is_some_and(|age| age.is_finite() && (0.0..400.0).contains(&age));
    if !fresh {
        return Value::Null;
    }
    let selected = camera["selected_track_key"].as_str().unwrap_or("");
    let target = camera["tracks"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|track| track["track_key"].as_str().unwrap_or("") == selected);
    let Some(bounds) = target.and_then(|track| track["box"].as_array()) else {
        return Value::Null;
    };
    let Ok(bounds) = <&[Value; 4]>::try_from(bounds.as_slice()) else {
        return Value::Null;
    };
    let Some([x1, y1, x2, y2]) = bounds
        .each_ref()
        .map(Value::as_f64)
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|v| <[f64; 4]>::try_from(v).ok())
    else {
        return Value::Null;
    };
    if ![x1, y1, x2, y2]
        .into_iter()
        .all(|v| v.is_finite() && (0.0..=1.0).contains(&v))
        || x2 <= x1
        || y2 <= y1
    {
        return Value::Null;
    }
    let x = (x1 + x2) / 2.0;
    let y = (y1 + y2) / 2.0;
    json!({
        "space":"normalized_image_unmirrored",
        "horizontal":if x < 0.38 {"left"} else if x > 0.62 {"right"} else {"center"},
        "vertical":match band(y) {"low"=>"up","high"=>"down",_=>"center"},
        "distance":"unknown",
        "identity":"not_established",
        "three_dimensional_position":null,
    })
}

pub fn world_snapshot(
    identity: Option<&CompanionIdentity>,
    camera: &Value,
    renderer: &str,
) -> Value {
    let pose = &camera["pose"];
    let fresh_pose = pose["pose_source"] == "controller_readback"
        && pose["freshness"] == "fresh"
        && pose["active"] == true
        && pose["connected"] == true;
    json!({
        "protocol_version":1,
        "identity":identity.map(CompanionIdentity::as_value),
        "world_revision":null,
        "renderer":renderer,
        "virtual":{
            "authority":"browser_renderer",
            "position":null,
            "yaw_deg":null,
            "active_plan":null,
            "note":"virtual_pose_not_yet_shared_with_core"
        },
        "perception":{
            "camera_session_id":camera["camera_session_id"],
            "frame_id":camera["frame_id"],
            "frame_age_ms":camera["frame_age_ms"],
            "selected_status":camera["selected_status"],
            "target":selected_direction(camera),
            "camera_pose":if fresh_pose {json!({
                "pan_deg":pose["pan_deg"],"tilt_deg":pose["tilt_deg"],
                "coordinate_system":"windows_native_pan_tilt_degrees",
                "read_only":true,"encoder_verified":false
            })} else {Value::Null}
        },
        "execution":{"virtual_only":true,"actuator_execution":false}
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera() -> Value {
        json!({"state":"running","camera_session_id":"camera-a","frame_id":7,
            "frame_age_ms":50,"selected_status":"visible","selected_track_key":"opaque-track",
            "association_ambiguous":false,"tracks":[{"track_key":"opaque-track","box":[0.05,0.4,0.2,0.7]}],
            "pose":{"pose_source":"controller_readback","freshness":"fresh","active":true,
                "connected":true,"pan_deg":12,"tilt_deg":-3}})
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
}
