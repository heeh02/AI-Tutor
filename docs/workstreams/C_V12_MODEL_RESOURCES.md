# C-07 application model resources

The production Omni, managed TTS and final-ASR lifecycle owners now acquire a
single application-project residency lease **before** starting their model
process. The owner keeps it while loading, warming, serving, idling and stopping.
An HTTP cancellation or a dropped waiting future does not release that lease.

## Policy and bounded behavior

The existing `runtime/gpu-resource-policy.json` v1 remains the only policy input.
Absence means `exclusive`. `qwen_pair_12gb_v1` permits exactly one managed Qwen
TTS plus one final ASR role with that same captured mode; it never admits Omni or
CosyVoice alongside either model. Existing WSL distribution pinning still applies.
Editing the disk policy cannot retroactively change an existing lease.

Admission has an eight-entry FIFO. A cancelled, timed-out or dropped queued
future removes only its own entry and never launches its model. The next compatible
entry is admitted after an explicit owner cleanup receipt. Later compatible jobs
cannot pass an older incompatible job indefinitely. There are at most two active
GPU roles, only under the named pair policy; default admission has one.

An unresolved owner dropping its lease produces `cleanup_unknown`, keeps the slot
occupied and blocks replacement models. The ordinary stop path calls
`finish(true)` only after its held owner proves exit. A failed cleanup requires
application recovery and inspection of the original owner; there is no public
force-release operation based only on a timeout or an idle-looking HTTP waiter.

TTS and final-ASR Stop callers wait at most 30 and 45 seconds respectively.
When that wait expires, the supervisor keeps running and retains the lease;
the state remains busy with `cleanup_wait_timed_out`. Repeated Stop calls wait
for the same retained owner. A later validated cleanup receipt can still publish
the terminal state and release residency. A timeout callback cannot replace an
already-published successful receipt with an unconfirmed one. TTS also stores
its gated child owner before writing the bootstrap pipe, so a broken launch pipe
still passes through the same owned cleanup path.

This is process-local arbitration keyed by the canonical project directory. The
application's exclusive project lock and existing WSL resource locks retain their
own scope. It does not reserve the physical GPU against unrelated applications,
measure available VRAM, or assert that a fresh application process has proved a
previous crashed process tree was reclaimed.

## Model preparation facts

| Runtime | Placement / admission | Readiness fact | Release evidence |
|---|---|---|---|
| Omni | GPU, exclusive to other roles | Owned TLS endpoint, real load and warmup reports; inference separately recorded | Held child/interpreter/Job cleanup proof |
| Managed Qwen / Cosy TTS | GPU, exclusive by default; Qwen only may use named pair | Existing fixed bilingual preparation plus installed current audio epoch | Owned WSL supervisor cleanup receipt; device deactivation remains separate |
| Final ASR | GPU, exclusive by default; may use named Qwen pair | Existing strict model preparation and current installed ASR instance | Owned WSL stop receipt with Linux cleanup confirmation |
| Whisper fallback / partial ASR | Existing CPU owner / serialized capture work | Actual load cache and actual recognition evidence, not file existence | Existing worker / capture owner lifecycle |
| BGE embedding | Fixed CPU-only profile, two intra-op / one inter-op thread | Existing strict CPU, dtype, hash and warmup receipt | Existing private owner and Linux process-group receipt |

No new GPU lease is claimed for the fixed CPU profiles. Neither status polling
nor `model_resources::snapshot` initializes a model. Status projects bounded role,
phase, lease ID, queue size and 32 lifecycle events; it contains no learner text,
audio, credentials or model paths. `gpu_memory` remains `unobserved` until a
separate physical measurement supplies evidence.

## Reproduction

```sh
cargo test --locked -p ai-tutor --lib gpu_resource_policy::resources::tests
cargo test --locked -p ai-tutor --lib server::local_speech_runtime::tests::workstation_model_queue_cancel_does_not_launch_or_release_other_resident -- --exact
cargo test --locked -p ai-tutor --lib server::local_speech_runtime::tests
cargo test --locked -p ai-tutor --lib server::final_asr_runtime::tests
```

The Workstation case uses the actual production queue and cancellation owner with
a held Omni residency permit, then cancels a queued TTS preparation. It checks
that no model process was started, the waiting entry retires and the unrelated
Omni resident remains held. The process is a named software test substitute;
these commands do not load weights or prove measured GPU memory return.

WAIT_ENV for the device batch: fixed Windows candidate, installed Omni and WSL
speech/final-ASR bundles, their fingerprinted weights and a GPU host. Run C's
fixed-candidate batch with these resources and record initial/process-loaded/
cancelled/stopped PID and GPU-memory samples. Do not infer model release from a
client timeout. F owns the candidate and evidence index; C owns runtime fixes.
