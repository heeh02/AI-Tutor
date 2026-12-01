# C13 recovery and v1.3 integration continuation

## Source identity

- Integrated A–F workstreams: 081fe2cee0914159a8c9d8523f3602fc43455690.
- Cross-workstream wiring checkpoint: 5364f84a067dbc6471215505b32960918a3b5c65.
- Byte-exact C recovery: [recovery/v1.3-c-partial-20261201](https://github.com/heeh02/AI-Tutor/tree/d2612f6335a1d4d7fdb564b3fc0378ea53b9e88f); six local SHA-256 values and Git blobs verified. Original final C head and candidate were not available on GitHub. The recovery branch is not a build candidate and is not merged wholesale.

## Active subset

Three recovered Python files are installed unchanged, after the local 7-test slice passed. Existing owners do not send the optional work_observation field and therefore receive the old handshake; opt-in observer and per-call UUID correlation are prepared, not advertised as fully integrated Rust ownership. The Rust omni_lifecycle.rs is preserved on the recovery branch only because its original supervisor/transport wiring and tests were not recovered.

The recovered runtime_observations module is compiled through gpu_resource_policy. It is adapted to retire expired pending entries before accepting a finish. The first authenticated model-ready observation for a newly started instance and the exact accepted recording final are hooked to the registry. Cancel/failure endpoints are recorded where the corresponding owner observes them; unfinished entries expire to unknown. RecordingFinal measures capture start to accepted transcript and includes the user's recording duration; it is NOT end-of-speech latency. Unknown ASR endpoint is not guessed. State metrics expose the bounded snapshot, not raw IDs or text. FirstSegment and OutputStart remain uninstrumented; physical audio not measured.

A/B activity-intent route and capability negotiation are wired. D's latest demonstration withdrawal parsing is retained. E demonstration persistence is invoked only for live completed manual tasks; teaching-sourced tasks still require a durable link to the verified original submission, and cross-owner/restart archive never writes a new demonstration. D's narrow public forget reload diagnostics are wired to F without broadening raw log export.

## Actual verification

Local recovered-source SHA-256: 6/6. Python AST: 3/3. Run `python -B scripts/omni-service/test_c13_partial_recovery.py`: 7/7 pass locally (Python 3.13, FastAPI 0.128.2, httpx 0.28.1); actual recovered Python lifecycle, private OS pipe, ASGI route. Model generation, normalized input contract and listener/TLS are test doubles for this slice. No real model, GPU, audio device or Rust compiler was available locally. The exact script blob is pinned in this commit. Do not inherit A/B/D/E/F isolated CI results as an integrated pass. The final integrated CI is separate.

## Next

1. Complete Rust managed-owner negotiation and worker/transport event correlation, preserve unknown delivery and actual worker release rules.
2. Implement teaching_scene_reply_v1 provider decoder and trusted A13 projection from the accepted submission plus current target snapshot; D explicit acceptance, B sole create caller, no implicit execution.
3. Bind persisted teaching demonstrations to the originating live input and selected question; immediate withdrawal should stop only dependent work.
4. Add first-segment and physical-playback-receipt observation hooks, then run the real Windows model/voice batch before release. No simulated output establishes audibility or recognition accuracy.
