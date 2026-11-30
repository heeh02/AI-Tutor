//! Product-level checks shared by the page and its recovery affordances.
use serde_json::Value;

/// An immediate legacy acknowledgement proves only this exact submission.
/// A later matching line of text or the latest request is not a receipt.
pub fn turn_acknowledged(value: &Value, session: &str, nonce: &str, generation: u64) -> bool {
    value["session_id"] == session
        && value["client_submission_id"] == nonce
        && value["request_id"].as_str().is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 96
                && id
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.:".contains(&byte))
        })
        && value["generation"]
            .as_u64()
            .is_some_and(|next| matches!(next.checked_sub(generation), Some(1 | 2)))
}

/// The frozen legacy route has two synchronous local commands. Receiving this
/// exact reply proves that command's response, never a saved turn or teaching.
pub fn legacy_local_action(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.len() == 2 && map.contains_key("request_id"))
        && value["request_id"].is_null()
        && matches!(value["local_action"].as_str(), Some(
            "已删除该档案的记忆与活动记录"
            | "请在学习记忆中选择具体条目并忘记，或发送“忘记全部记忆”。本次请求未发送远程模型。"
        ))
}

/// Questions can change without advancing the teaching generation. Polling the
/// question reader at a bounded cadence also observes changes from another tab.
pub fn learning_refresh_due(previous: u64, now: u64, owner_changed: bool) -> bool {
    owner_changed || previous == 0 || now.saturating_sub(previous) >= 10_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn immediate_turn_ack_requires_this_nonce_and_a_new_generation() {
        let ack = json!({"session_id":"s","client_submission_id":"nonce-a","request_id":"r","generation":8});
        assert!(turn_acknowledged(&ack, "s", "nonce-a", 7));
        for (field, value) in [
            ("session_id", json!("other")),
            ("client_submission_id", json!("nonce-b")),
            ("request_id", Value::Null),
            ("request_id", json!("  ")),
            ("generation", json!(7)),
            ("generation", json!(8.5)),
            ("generation", json!(700000)),
        ] {
            let mut stale = ack.clone();
            stale[field] = value;
            assert!(!turn_acknowledged(&stale, "s", "nonce-a", 7));
        }
        assert!(!turn_acknowledged(
            &json!({"text":"same words"}),
            "s",
            "nonce-a",
            7
        ));
    }

    #[test]
    fn local_command_response_is_not_a_teaching_acknowledgement() {
        let response = json!({"request_id":null,"local_action":"已删除该档案的记忆与活动记录"});
        assert!(legacy_local_action(&response));
        assert!(!turn_acknowledged(&response, "s", "n", 1));
        assert!(!legacy_local_action(
            &json!({"request_id":null,"local_action":"success"})
        ));
        assert!(!legacy_local_action(
            &json!({"local_action":"已删除该档案的记忆与活动记录"})
        ));
    }

    #[test]
    fn same_generation_external_changes_have_a_bounded_read_refresh() {
        assert!(!learning_refresh_due(1_000, 10_999, false));
        assert!(learning_refresh_due(1_000, 11_000, false));
        assert!(learning_refresh_due(1_000, 1_001, true));
        assert!(!learning_refresh_due(10_000, 9_000, false));
    }
}
