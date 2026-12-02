use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn published_bytes(name: &str) -> Result<Vec<u8>> {
    let index: Value = serde_json::from_str(include_str!(
        "../../../../docs/workstreams/e12_evidence/fixture-files.json"
    ))?;
    let entry = index["files"]
        .as_array()
        .context("published fixture index")?
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .and_then(|path| Path::new(path).file_name())
                == Some(name.as_ref())
        })
        .context("file absent from v1.2 published manifest")?;
    let source = Path::new(file!());
    let support = if source.is_absolute() {
        source
            .parent()
            .context("fixture source location")?
            .to_owned()
    } else {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support")
    };
    let path = support.join("e13_recovery_fixtures").join(name);
    let bytes = fs::read(path)?;
    ensure!(
        entry["bytes"].as_u64() == Some(bytes.len() as u64)
            && entry["sha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "published fixture bytes changed: {name}"
    );
    Ok(bytes)
}

pub fn copy_published(name: &str, dest: &Path) -> Result<()> {
    Ok(fs::write(dest, published_bytes(name)?)?)
}
