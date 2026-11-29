//! Bounded metadata checks for the configured model bundles. Weight and index
//! contents are read by the owning loader or verifier, never by catalog polls.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    path::Path,
    sync::LazyLock,
};

pub(super) const OMNI_DIR: &str = "models/qwen-omni";
pub(super) const ASR_DIR: &str = "models/speech/Qwen3-ASR-1.7B-7278e1e7";
pub(super) const TTS_DIR: &str = "models/speech/Qwen3-TTS-12Hz-0.6B-CustomVoice";
pub(super) const OMNI_MANIFEST: &str =
    include_str!("../../../../models/qwen-omni/download-manifest.json");
const ASR_MANIFEST: &str = include_str!("../../../../scripts/final-asr/qwen-model.json");
const MANIFEST: &str = "download-manifest.json";
const MANIFEST_LIMIT: u64 = 64 * 1024;

#[derive(Clone, Copy)]
pub(super) struct RequiredFile {
    pub name: &'static str,
    pub bytes: Option<u64>,
}

impl RequiredFile {
    const fn pinned(name: &'static str, bytes: u64) -> Self {
        Self {
            name,
            bytes: Some(bytes),
        }
    }

    const fn nonempty(name: &'static str) -> Self {
        Self { name, bytes: None }
    }

    fn is_weight(self) -> bool {
        matches!(
            Path::new(self.name)
                .extension()
                .and_then(|ext| ext.to_str()),
            Some("safetensors" | "pt" | "bin" | "onnx")
        )
    }
}

#[derive(Deserialize)]
struct PinnedBundle<'a> {
    #[serde(borrow)]
    files: Vec<PinnedRow<'a>>,
}

#[derive(Deserialize)]
struct PinnedRow<'a> {
    path: &'a str,
    #[serde(alias = "size_bytes")]
    bytes: u64,
    runtime_required: Option<bool>,
}

fn pinned_files(source: &'static str) -> impl Iterator<Item = RequiredFile> {
    let bundle: PinnedBundle<'static> =
        serde_json::from_str(source).expect("valid checked-in model asset contract");
    bundle
        .files
        .into_iter()
        .filter(|row| row.runtime_required != Some(false))
        .map(|row| RequiredFile::pinned(row.path, row.bytes))
}

// The downloader requires these runtime assets plus the upstream license.
// Optional release notes and acquisition logs are not model assets.
pub(super) static OMNI_FILES: LazyLock<Vec<RequiredFile>> = LazyLock::new(|| {
    pinned_files(OMNI_MANIFEST)
        .filter(|file| {
            file.name.ends_with(".safetensors")
                || matches!(
                    file.name,
                    "config.json"
                        | "generation_config.json"
                        | "preprocessor_config.json"
                        | "tokenizer.json"
                        | "tokenizer_config.json"
                        | "vocab.json"
                        | "merges.txt"
                        | "model.safetensors.index.json"
                        | "spk_dict.pt"
                        | "LICENSE"
                )
        })
        .chain([RequiredFile::nonempty(MANIFEST)])
        .collect()
});

pub(super) static ASR_FILES: LazyLock<Vec<RequiredFile>> =
    LazyLock::new(|| pinned_files(ASR_MANIFEST).collect());

// scripts/voice-bridge/prepare_demo.py stages these files, even in roots that
// omit the acquisition manifest. Weight lengths are from the LFS pointers at
// Qwen/Qwen3-TTS-12Hz-0.6B-CustomVoice revision 85e237c12c027371202489a0ec509ded67b5e4b5.
pub(super) const TTS_FILES: &[RequiredFile] = &[
    RequiredFile::pinned("model.safetensors", 1_811_626_576),
    RequiredFile::pinned("speech_tokenizer/model.safetensors", 682_293_092),
    RequiredFile::nonempty("config.json"),
    RequiredFile::nonempty("generation_config.json"),
    RequiredFile::nonempty("merges.txt"),
    RequiredFile::nonempty("preprocessor_config.json"),
    RequiredFile::nonempty("tokenizer_config.json"),
    RequiredFile::nonempty("vocab.json"),
    RequiredFile::nonempty("speech_tokenizer/config.json"),
    RequiredFile::nonempty("speech_tokenizer/configuration.json"),
    RequiredFile::nonempty("speech_tokenizer/preprocessor_config.json"),
];

// Byte lengths of the three ONNX objects whose SHA-256 values are pinned in
// scripts/voice-bridge/prepare_conversation_demo.py.
const ZIPFORMER_FILES: &[RequiredFile] = &[
    RequiredFile::pinned("encoder-epoch-99-avg-1.int8.onnx", 181_895_032),
    RequiredFile::pinned("decoder-epoch-99-avg-1.onnx", 13_876_452),
    RequiredFile::pinned("joiner-epoch-99-avg-1.int8.onnx", 3_228_404),
    RequiredFile::nonempty("tokens.txt"),
];

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum AssetState {
    NotApplicable,
    Missing,
    MetadataOnly,
    Incomplete,
    SizeMismatch,
    InvalidManifest,
    Unreadable,
    Present,
}

#[derive(Debug, Serialize)]
pub(super) struct Assets {
    pub state: AssetState,
    basis: &'static str,
    missing_files: Vec<&'static str>,
    size_mismatch_files: Vec<&'static str>,
}

impl Assets {
    pub fn not_applicable() -> Self {
        Self {
            state: AssetState::NotApplicable,
            basis: "not_applicable",
            missing_files: Vec::new(),
            size_mismatch_files: Vec::new(),
        }
    }

    pub fn installed(&self) -> Option<bool> {
        match self.state {
            AssetState::NotApplicable => None,
            AssetState::Present => Some(true),
            _ => Some(false),
        }
    }
}

pub(super) fn inspect(
    directory: &Path,
    files: &[RequiredFile],
    optional_marker: Option<&str>,
    basis: &'static str,
) -> Assets {
    let mut missing_files = Vec::new();
    let mut size_mismatch_files = Vec::new();
    let mut found_weight = false;
    let mut found_file = false;
    let mut unreadable = false;
    for file in files {
        match fs::metadata(directory.join(file.name)) {
            Ok(metadata) if metadata.is_file() => {
                found_file = true;
                found_weight |= file.is_weight();
                if metadata.len() == 0 || file.bytes.is_some_and(|bytes| metadata.len() != bytes) {
                    size_mismatch_files.push(file.name);
                }
            }
            Ok(_) => missing_files.push(file.name),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                missing_files.push(file.name);
            }
            Err(_) => unreadable = true,
        }
    }
    let state = if unreadable {
        AssetState::Unreadable
    } else if !found_weight {
        if found_file || optional_marker.is_some_and(|name| directory.join(name).is_file()) {
            AssetState::MetadataOnly
        } else {
            AssetState::Missing
        }
    } else if !size_mismatch_files.is_empty() {
        AssetState::SizeMismatch
    } else if !missing_files.is_empty() {
        AssetState::Incomplete
    } else {
        AssetState::Present
    };
    Assets {
        state,
        basis,
        missing_files,
        size_mismatch_files,
    }
}

// Only read the small installed acquisition record when the fixed assets are
// all present. Local records never supply filesystem paths or expected sizes.
fn complete_omni_record(directory: &Path, files: &[RequiredFile]) -> Option<bool> {
    let file = File::open(directory.join(MANIFEST)).ok()?;
    if file.metadata().ok()?.len() > MANIFEST_LIMIT {
        return Some(false);
    }
    let mut bytes = Vec::new();
    file.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Some(false);
    }
    let Ok(record) = serde_json::from_slice::<Value>(&bytes) else {
        return Some(false);
    };
    if record["repository"] != "Qwen/Qwen2.5-Omni-7B-GPTQ-Int4"
        || record["revision"] != "4347b3de777bc27f62a096927d72735c1a0376a7"
        || record["metadata_only"] != false
    {
        return Some(false);
    }
    let Some(rows) = record["files"].as_array() else {
        return Some(false);
    };
    Some(
        files
            .iter()
            .filter(|file| file.bytes.is_some())
            .all(|expected| {
                let mut matching = rows.iter().filter(|row| row["path"] == expected.name);
                matching
                    .next()
                    .is_some_and(|row| row["bytes"].as_u64() == expected.bytes)
                    && matching.next().is_none()
            }),
    )
}

pub(super) fn omni_assets(directory: &Path, files: &[RequiredFile]) -> Assets {
    let mut assets = inspect(directory, files, None, "pinned_file_sizes");
    if assets.state == AssetState::Present {
        assets.state = match complete_omni_record(directory, files) {
            Some(true) => AssetState::Present,
            Some(false) => AssetState::InvalidManifest,
            None => AssetState::Unreadable,
        };
    }
    assets
}

pub(super) fn whisper(root: &Path) -> Assets {
    // models/whisper-rust-manifest.json pins the single GGML artifact.
    inspect(
        &root.join("models"),
        &[RequiredFile::pinned("ggml-base.bin", 147_951_465)],
        Some("whisper-rust-manifest.json"),
        "pinned_file_sizes",
    )
}

pub(super) fn zipformer(root: &Path) -> Assets {
    inspect(
        &root.join(crate::local_asr::MODEL_DIRECTORY),
        ZIPFORMER_FILES,
        Some(MANIFEST),
        "pinned_weight_sizes_and_required_files",
    )
}

pub(super) fn qwen_asr(root: &Path) -> Assets {
    inspect(
        &root.join(ASR_DIR),
        &ASR_FILES,
        Some(MANIFEST),
        "pinned_file_sizes",
    )
}

pub(super) fn qwen_tts(root: &Path) -> Assets {
    inspect(
        &root.join(TTS_DIR),
        TTS_FILES,
        Some(MANIFEST),
        "pinned_weight_sizes_and_required_files",
    )
}
