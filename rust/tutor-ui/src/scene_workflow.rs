//! Activity-scoped availability and read-only references to the single scene owned by B.
use crate::{motion_adapter, motion_intent::MotionIdentity};
use serde_json::{json, Value};

pub const TASK_VERSION: &str = "companion_scene_task_v1";
const LAST_TASK: &str = "ai-tutor.scene-readback.v1";

pub fn scene_capable(cap: &Value) -> bool {
    cap["available"] == true
        && cap["contract_version"] == TASK_VERSION
        && cap["snapshot_version"] == "companion_scene_snapshot_room_v1"
        && cap["backend_id"] == "kinematic_v1"
        && cap["virtual_only"] == true
        && cap["actuator_execution"] == false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SceneBlock {
    Offline,
    Hidden,
    Recording,
    ReadAloud,
    Teacher,
    Busy,
}

impl SceneBlock {
    pub fn message(self, english: bool) -> &'static str {
        let (zh, en) = match self {
            Self::Offline => ("连接已断开。重新连接后可以核对上一次动作。", "The connection was lost. Reconnect to check the last action."),
            Self::Hidden => ("场景已暂停。回到这个页面后可以查看结果。", "The scene is paused. Return to this page to check the result."),
            Self::Recording => ("正在收音或处理录音。结束本次语音输入后可以继续探索。", "Voice input is in progress. Finish recording or reviewing it to continue exploring."),
            Self::ReadAloud => ("正在准备或朗读回复。朗读结束后可以继续探索。", "A reply is being prepared for playback or read aloud. Explore when it finishes."),
            Self::Teacher => ("教师控制已打开。关闭教师控制后可以继续探索。", "Teacher controls are open. Close them to continue exploring."),
            Self::Busy => ("当前活动正在处理输入或切换。完成后可以继续探索。", "The activity is processing input or changing. Explore when it finishes."),
        };
        if english {
            en
        } else {
            zh
        }
    }
    pub fn id(self) -> &'static str {
        match self {
            Self::Offline => "offline",
            Self::Hidden => "hidden",
            Self::Recording => "recording",
            Self::ReadAloud => "read-aloud",
            Self::Teacher => "teacher",
            Self::Busy => "busy",
        }
    }

    /// B accepts voice, input or privacy. The other product gates combine several causes.
    pub fn bridge_reason(self) -> Option<&'static str> {
        (self == Self::Recording).then_some("voice")
    }
}

pub(crate) fn exact(value: &Value, keys: &[&str]) -> bool {
    value.as_object().is_some_and(|values| {
        values.len() == keys.len() && keys.iter().all(|k| values.contains_key(*k))
    })
}

pub(crate) fn id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| motion_adapter::valid_identifier(s, 96, true))
}

pub(crate) fn counter(value: &Value) -> Option<u64> {
    value.as_u64().filter(|n| *n < (1 << 53))
}

pub(crate) fn identity_matches(value: &Value, expected: &Value) -> bool {
    if value != expected {
        return false;
    }
    let parsed = || {
        MotionIdentity::from_fields(
            value["namespace"].as_str()?,
            value["learner_id"].as_str()?,
            counter(&value["learner_epoch"])?,
            value["session_id"].as_str()?,
            counter(&value["generation"])?,
        )
    };
    parsed().is_some_and(|identity| identity.value() == *value)
}

fn valid_scene_renderer(value: &Value) -> bool {
    motion_adapter::valid_wire_renderer(value)
        || (exact(
            value,
            &["renderer_instance_id", "execution_epoch", "rig_version"],
        ) && id(&value["renderer_instance_id"]).is_some()
            && counter(&value["execution_epoch"]).is_some_and(|v| v > 0)
            && matches!(
                value["rig_version"].as_str(),
                Some("named_actions_v1" | "upper_limb_v1")
            ))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskRef {
    pub owner: Value,
    pub task_id: String,
}

impl TaskRef {
    pub fn from_parts(
        owner: &Value,
        task_id: &Value,
        identity: &Value,
        activity: &str,
    ) -> Option<Self> {
        let task_id = id(task_id)?;
        (exact(
            owner,
            &[
                "protocol_version",
                "expected_identity",
                "scope",
                "renderer",
                "backend",
            ],
        ) && owner["protocol_version"] == TASK_VERSION
            && identity_matches(&owner["expected_identity"], identity)
            && owner["scope"] == json!({"activity_id":activity})
            && id(&owner["scope"]["activity_id"]).is_some()
            && valid_scene_renderer(&owner["renderer"])
            && exact(&owner["backend"], &["kind", "instance_id"])
            && owner["backend"]["kind"] == "kinematic_v1"
            && id(&owner["backend"]["instance_id"]).is_some())
        .then(|| Self {
            owner: owner.clone(),
            task_id: task_id.into(),
        })
    }

    pub fn from_view(view: &Value, identity: &Value, activity: &str) -> Option<Self> {
        if view["virtual_only"] != true || view["actuator_execution"] != false {
            return None;
        }
        let owner = json!({"protocol_version":view["protocol_version"], "expected_identity":view["identity"],
            "scope":view["scope"],"renderer":view["renderer"],"backend":view["backend"]});
        Self::from_parts(&owner, &view["task_id"], identity, activity)
    }

    /// Only a newly bound renderer in this exact activity may read its archived predecessor.
    /// SceneRuntime::recover envelopes that archive in the reader's current owner.
    pub fn read(&self, bound: Option<&Value>) -> Option<ReadRequest> {
        let current = bound.unwrap_or(&self.owner);
        let reader = Self::from_parts(
            current,
            &json!(self.task_id),
            &self.owner["expected_identity"],
            self.owner["scope"]["activity_id"].as_str()?,
        )?;
        let mut body = reader.owner.clone();
        body["task_id"] = json!(self.task_id);
        let path = if current == &self.owner {
            "/api/companion/scene/status"
        } else {
            body["previous_owner"] = self.owner.clone();
            "/api/companion/scene/recover"
        };
        Some(ReadRequest { reader, path, body })
    }
}

#[derive(Clone, PartialEq)]
pub struct ReadRequest {
    pub reader: TaskRef,
    pub path: &'static str,
    pub body: Value,
}

fn tab_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.session_storage().ok()?
}

const MAX_TASK_REFS: usize = 32;

fn stored_tasks(raw: &str) -> Vec<TaskRef> {
    let Some(value) = (raw.len() <= 65_536)
        .then(|| serde_json::from_str::<Value>(raw).ok())
        .flatten()
    else {
        return Vec::new();
    };
    // The first D13 build used one record per tab. Keep it readable after upgrading.
    let rows = value
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(&value));
    rows.iter()
        .take(MAX_TASK_REFS)
        .filter_map(|row| {
            let owner = &row["owner"];
            TaskRef::from_parts(
                owner,
                &row["task_id"],
                &owner["expected_identity"],
                owner["scope"]["activity_id"].as_str()?,
            )
        })
        .collect()
}

fn remember_in(rows: &mut Vec<TaskRef>, task: &TaskRef) {
    let mut predecessor_kept = false;
    rows.retain(|old| {
        if old.owner == task.owner {
            return false;
        }
        if old.owner["scope"] == task.owner["scope"]
            && old.owner["expected_identity"] == task.owner["expected_identity"]
        {
            if predecessor_kept {
                return false;
            }
            predecessor_kept = true;
        }
        true
    });
    rows.insert(0, task.clone());
    rows.truncate(MAX_TASK_REFS);
}

pub fn saved_task(identity: &Value, activity: &str) -> Option<TaskRef> {
    let raw = tab_storage()?.get_item(LAST_TASK).ok()??;
    stored_tasks(&raw).into_iter().find(|task| {
        &task.owner["expected_identity"] == identity
            && task.owner["scope"]["activity_id"] == activity
    })
}

pub fn has_saved_task(identity: &Value, activity: &str) -> bool {
    saved_task(identity, activity).is_some()
}

pub fn remember_task(task: &TaskRef) -> bool {
    let Some(storage) = tab_storage() else {
        return false;
    };
    let Ok(raw) = storage.get_item(LAST_TASK) else {
        return false;
    };
    let mut rows = raw.as_deref().map(stored_tasks).unwrap_or_default();
    if rows.first() == Some(task) {
        return true;
    }
    remember_in(&mut rows, task);
    let output: Vec<_> = rows
        .iter()
        .map(|row| json!({"owner":row.owner,"task_id":row.task_id}))
        .collect();
    let serialized = json!(output).to_string();
    storage.set_item(LAST_TASK, &serialized).is_ok()
        && storage.get_item(LAST_TASK).ok().flatten().as_deref() == Some(serialized.as_str())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn owner() -> Value {
        json!({"protocol_version":TASK_VERSION,
            "expected_identity":{"namespace":"simulator","learner_id":"demo-1","learner_epoch":2,"session_id":"s-1","generation":4},
            "scope":{"activity_id":"act-1"},"renderer":{"renderer_instance_id":"renderer-1","execution_epoch":1,"rig_version":"wave_stay_v1"},
            "backend":{"kind":"kinematic_v1","instance_id":"scene-1"}})
    }

    #[test]
    fn only_confirmed_voice_input_is_attributed_to_the_b_bridge() {
        assert_eq!(SceneBlock::Recording.bridge_reason(), Some("voice"));
        for reason in [
            SceneBlock::ReadAloud,
            SceneBlock::Teacher,
            SceneBlock::Hidden,
            SceneBlock::Offline,
            SceneBlock::Busy,
        ] {
            assert_eq!(reason.bridge_reason(), None);
        }
    }

    #[test]
    fn original_task_and_same_activity_successor_use_only_readback_routes() {
        let owner = owner();
        let ticket = TaskRef::from_parts(
            &owner,
            &json!("task-17"),
            &owner["expected_identity"],
            "act-1",
        )
        .unwrap();
        let read = ticket.read(None).unwrap();
        assert_eq!(read.path, "/api/companion/scene/status");
        assert_eq!(read.body["task_id"], "task-17");
        assert!(read.body.get("goal").is_none());
        let mut next = owner.clone();
        next["renderer"]["renderer_instance_id"] = json!("renderer-2");
        next["backend"]["instance_id"] = json!("scene-2");
        let recovered = ticket.read(Some(&next)).unwrap();
        assert_eq!(recovered.path, "/api/companion/scene/recover");
        assert_eq!(recovered.body["previous_owner"], owner);
        assert_eq!(recovered.reader.owner, next);
        next["scope"]["activity_id"] = json!("different");
        assert!(ticket.read(Some(&next)).is_none());
        next = owner.clone();
        next["expected_identity"]["generation"] = json!(5);
        assert!(ticket.read(Some(&next)).is_none());
    }

    #[test]
    fn returning_to_an_activity_preserves_its_reference_and_one_retired_owner() {
        let owner = owner();
        let old = TaskRef::from_parts(&owner, &json!("old"), &owner["expected_identity"], "act-1")
            .unwrap();
        let mut tasks = stored_tasks(&json!({"owner":owner,"task_id":"old"}).to_string());
        assert_eq!(tasks, vec![old.clone()]);
        let mut second = old.clone();
        second.owner["scope"]["activity_id"] = json!("different");
        remember_in(&mut tasks, &second);
        let mut next = old.clone();
        next.owner["backend"]["instance_id"] = json!("new-room");
        next.task_id = "new".into();
        remember_in(&mut tasks, &next);
        assert_eq!(tasks, vec![next.clone(), second.clone(), old.clone()]);
        let mut third = next.clone();
        third.owner["renderer"]["renderer_instance_id"] = json!("third");
        remember_in(&mut tasks, &third);
        assert!(tasks.contains(&second) && tasks.contains(&next) && !tasks.contains(&old));
        for n in 0..50 {
            let mut t = old.clone();
            t.owner["scope"]["activity_id"] = json!(format!("activity-{n}"));
            remember_in(&mut tasks, &t);
        }
        assert_eq!(tasks.len(), MAX_TASK_REFS);
    }

    #[test]
    fn non_advertised_scene_versions_and_non_scoped_owner_cannot_enable_controls() {
        let mut cap = json!({"available":true,"contract_version":TASK_VERSION,"snapshot_version":"companion_scene_snapshot_room_v1",
            "backend_id":"kinematic_v1","virtual_only":true,"actuator_execution":false});
        assert!(scene_capable(&cap));
        cap["actuator_execution"] = json!(true);
        assert!(!scene_capable(&cap));
        let mut owner = owner();
        owner["expected_identity"]["activity_id"] = json!("act-1");
        assert!(
            TaskRef::from_parts(&owner, &json!("t"), &owner["expected_identity"], "act-1")
                .is_none()
        );
    }
}
