# C2 Omni inference ownership and cancellation

Code baseline `300de384424175f809d2a4b5b2679971e5176342`. The C producer proposal is in `C_MODEL_VOICE_RUNTIME_CONTRACT_V1.md` at `35d8410a69d9f40648a5372198c1205dde08f379`. The PM wire-contract SHA is pending. The Rust workstation owner and the private Python sidecar use these additive fields on this work branch.

## Admission, expiry and shutdown

Both POST routes submit work to one service-owned thread. FIFO waiters compete for one permit. The caller can abandon its own result at any point. Only completion of the private worker future returns the permit. Load and warmup use the same ownership discipline. Model construction starts inside the FastAPI lifespan.

| Observation | Service behavior |
|---|---|
| Cancellation, disconnect or expiry while queued | Remove the waiter. No call to the engine. |
| Cancellation, disconnect or expiry during generation | Invalidate the caller immediately. Keep the active work ID and its permit until return or exception. Discard the late result. |
| Cancellation during the narrow handoff to the thread | A concurrent Future can confirm that an operation still pending in the executor never started. This records `admission_revoked` with `before_engine_entry`. |
| Engine return or exception | Record `engine_exited` with `returned` or `failed`. The next eligible waiter may then record its own `admitted` event. |
| Graceful sidecar shutdown | Invalidate queued and active callers, wait for the owned load, warmup or generation, then release model references and join cleanup. `stopping` remains visible while cleanup runs, including after the lifespan waiter is cancelled. |
| Workstation shutdown | The Rust owner terminates its own child handle and waits for OS exit. `stopped` and `process_exit_confirmed: true` follow a successful wait. A five-second caller timeout leaves the monitor owned and exposes `stop_timeout` if exit remains unconfirmed. |

`OmniEngine.generate` clears failed generation frames and runs allocator cache cleanup in `finally`. The `engine_exited` observation covers synchronous function exit. Device kernel activity, allocator measurements and process-level VRAM recovery require a separate GPU observation. Graceful Python teardown and forced workstation child exit have distinct evidence.

## Private service protocol and workstation cache

The existing successful chat JSON, validated speech WAV, health fields, bearer authentication and request JSON remain compatible. Both POST routes accept a relative budget in `X-AI-Tutor-Timeout-Ms`. The service starts the clock before reading the JSON. Missing means 300000 ms. One to six ASCII decimal digits may represent 0–300000, with 0 expiring before dispatch. Malformed input returns HTTP 400 `invalid_timeout`. The Rust method `infer_with_timeout(payload, remaining)` reduces the budget for local preparation, floors it to wire milliseconds and caps it at 300 s. Less than 1 ms fails locally without sending. `infer(payload)` uses the 300 s default.

| HTTP observation | Code |
|---|---|
| Deadline exceeded | 504 `deadline_exceeded` |
| Client disconnect observed after the body | 499 `client_disconnected`; an already closed socket has no recipient |
| Service draining | 503 `service_stopping` |
| Eight pending waiters already occupy the private queue | 503 `service_busy` |
| Unexpected failure of the connection monitor | 500 `inference_failed`, telemetry reason `receive_failed` |

`GET /v1/models` includes `x_ai_tutor.runtime` for the authenticated client after startup. `instance_id` is the sidecar's UUID. `work_id`, monotonic `seq` and `elapsed_ms` are local to that instance. `active` carries the work ID, operation and caller-cancellation flag. `queued` counts waiting jobs. The most recent 64 events contain fixed codes and numerics. A reader comparing samples should check the instance and detect any sequence gap. Expiry during body reception or validation can precede assignment of a work ID.

The Rust owner authenticates with its existing per-process credential. Readiness checks occur at startup and subsequent observations run two seconds after each completed ready-state poll, with a two-second HTTP budget and 32 KiB body limit. Existing workstation state reads a cached `foreground.service.runtime` sample with its adjacent `runtime_observed_at`. Only known fields and codes reach this projection. Temporary unreachability clears readiness and preserves the sample timestamp. An older healthy sidecar with no runtime extension still supplies its ordinary readiness. Motion routing passes the remainder of its original deadline and handles `omni_deadline` before considering fallback.

## Reproduction and results

From the repository root, use the prepared Omni environment for the existing audio-contract dependencies. The lifecycle suite needs FastAPI and Uvicorn and uses the Python standard library for synthetic WAV generation. Native Rust prerequisites are the same as the workstream's other library tests.

```bash
python -m unittest discover -s scripts/omni-service -p 'test_*.py' -v
cargo test --locked -p ai-tutor --lib foreground_provider::omni::tests
```

Linux Python 3.12.14, FastAPI 0.141.1 and Uvicorn 0.52.1 ran 28 Python tests successfully, with zero failures and skips. This includes the 11 baseline contract cases and 17 C2 cases. One case runs real HTTP/1.1 over an ephemeral loopback socket. The remainder exercise the actual ASGI routes, scheduler and cleanup with a blocking engine double. The Unix-only Rust ownership case starts two ordinary test children, observes the owner's exit and checks that the unrelated child remains live.

In an independent repeat of the loopback case, run `d3d7cb5c-15bf-40e6-ac18-3ece68fccb77` observed instance `8950f03b05be4242bf3b20b70ef1b9be`. The first HTTP client closed its socket during speech generation. The next client received its own chat completion with HTTP 200. Maximum simultaneous fake engine calls was 1.

| Seq | Work | Operation | Event | Reason | ms since instance start |
|---:|---:|---|---|---|---:|
| 5 | 3 | speech | admitted | | 17 |
| 6 | 3 | speech | caller_cancelled | disconnect, running | 17 |
| 7 | 3 | speech | engine_exited | returned | 21 |
| 8 | 4 | chat | admitted | | 22 |
| 9 | 4 | chat | engine_exited | returned | 22 |

The elapsed values describe this one synthetic run. The deterministic assertions use work IDs, order and concurrency. Other cases cover queued cancellation with zero engine calls, deadline in queue and generation, shutdown during load/warmup/generation, an interrupted shutdown waiter, failed startup, engine exceptions, dispatch failures, queue overflow and old-result isolation.

**WAIT_ENV** requires F's exclusive Windows/GPU slot, the pinned complete Omni weights and the candidate executable and service versions. Run the C3 `voice --case tts-cancel-recover` probe against the owned isolated service, alongside the product motion cancellation/recovery case in `C3_layered_probes.md`. Compare the same-instance sequence and the new successful output, then record PID/port and VRAM while resident-idle and after owned-process exit. Hardware stopping, memory recovery and human listening remain separate verification items.
