//! Production sources that moved out of the desktop, context and provider entry files.
macro_rules! sources {
    ($($path:literal),+ $(,)?) => {
        &[$(($path, include_bytes!(concat!("../", $path)))),+]
    };
}

pub(super) const WORKSTATION: &[(&str, &[u8])] = sources![
    "server/auth.rs",
    "server/http.rs",
    "server/request.rs",
    "server/routes/companion.rs",
    "server/routes/devices.rs",
    "server/routes/learning.rs",
    "server/routes/omni.rs",
    "server/routes/profiles.rs",
    "server/routes/sessions.rs",
    "server/routes/workstation.rs",
    "server/routes.rs",
    "server/state.rs",
    "server/turns.rs",
];

pub(super) const CONTEXT: &[(&str, &[u8])] =
    sources!["context/history.rs", "context/recall.rs", "context/task.rs",];

pub(super) const PROVIDER: &[(&str, &[u8])] = sources!["kimi/calls.rs",];
