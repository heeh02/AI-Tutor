//! Shared validation for workstation JSON requests.
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;

pub(super) fn allowed_keys(value: &Value, keys: &[&str]) -> Result<()> {
    let object = value.as_object().ok_or_else(|| anyhow!("需要JSON对象"))?;
    ensure!(
        object.keys().all(|k| keys.contains(&k.as_str())),
        "存在未允许的字段"
    );
    Ok(())
}
pub(super) fn text<'a>(value: &'a Value, key: &str, min: usize, max: usize) -> Result<&'a str> {
    let result = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("缺少字段 {key}"))?;
    ensure!(
        (min..=max).contains(&result.chars().count()),
        "字段 {key} 长度不符合要求"
    );
    Ok(result)
}
