# Pro C v1.2: incremental interface checkpoint

Base: `011ae88cba0b880bcb41c6d48bdb3986037d6953`. Branch:
`work/v1.2-c-model-voice-runtime`. The authoritative public baseline remains
`docs/coordination/v1.2/02_FROZEN_CONTRACTS.md`; this document does not declare a
new PM-frozen public protocol. Existing ordinary recording, typed answer,
teaching delivery and capability contracts keep their versions.

## Ownership and compatibility

| Increment | Writer | Consumer / integration owner | Compatibility |
|---|---|---|---|
| Teaching operator permission and dispatch fencing | C1 | Existing C teaching entry; D presents state | Missing local policy preserves explicit startup environment semantics; invalid policy denies fallback |
| Per-instance TLS proof before Omni HTTP bytes | C2 | C Omni runtime; F installs Python dependency | Private managed transport `omni_tls_v2`; old managed process fails closed, no plaintext downgrade |
| Question-bound recording ticket | C3 | E durable answer transaction; PM route; D recording/review UI | Proposed `voice_answer_v1` is additive; ordinary ticket and typed answer remain distinct |
| Model residency admission | Parent C | C owned Omni, managed TTS and final ASR | Existing `gpu-resource-policy.json` v1 stays authoritative; no invented VRAM measurement |
| Fixed-candidate batch commands | C3 + parent | F central matrix and candidate artifacts | C executable results retain PASS/FAIL/WAIT_ENV/WAIT_DEP/NOT_RUN distinctions |

Only the parent makes Git commits. C1 owns teaching policy/provider/delivery;
C2 owns Omni transport/process/Python lifecycle; C3 owns recording/audio and
C-specific probes. Parent owns GPU admission, review, shared-file patch artifacts
and final integration. PM `server.rs`/global state, E Store, D UI, and F manifests
are not edited by parallel writers.

## Connection proof: implemented private transport and failure boundary

The claimed child creates a fresh ephemeral CA/server key pair. Its inherited,
challenge-bound pipe carries the public trust anchor, never the private key:

```json
{"schema_version":1,"event":"bound","instance_id":"4f253219731745f0a2378d955db53ff0","port":18870,"transport":"omni_tls_v2","ca_der":"<bounded base64 DER certificate>"}
```

The parent constructs a dedicated client with only that trust anchor, TLS 1.3,
normal loopback identity verification, no early data, no redirects and no proxy.
Every new or pooled connection belongs to that owner; a reconnect cannot fall
back to a shared or plaintext client. A stranger that replaces the listener can
receive a TLS handshake, but cannot receive HTTP Authorization or teaching body
without proving possession of the current server key. Responses still validate
the owner instance. Owner exit closes admission before cleanup. A stale pipe
challenge, stale certificate, malformed bound frame or foreign listener is a
negative case. An arbitrary process with access to the child's private memory is
outside this local accidental-replacement threat model.

## Question ticket: proposed public addition, not yet frozen

Recording start may carry an explicit target; the final receipt binds the actual
post-start session generation, recording generation and language:

```json
{
  "session_id":"session-example",
  "expected_generation":3,
  "answer_target":{
    "contract_version":"voice_answer_v1",
    "identity":{"namespace":"simulator","learner_id":"learner-example","session_id":"session-example","activity_id":"activity-example","learner_epoch":1,"generation":3},
    "question":{"event_id":"question-example","event_version":1}
  }
}
```

The accepted answer intent contains the unchanged accepted text, intent nonce,
current question/version and `confirmed_transcript` with a server receipt ID.
It does **not** contain a client-supplied original transcript. The server resolves
the original from its owned final. Typed, reviewed/mixed draft and confirmed ASR
are separate source kinds. Ordinary-turn receipts cannot become answer receipts.

E must read a matching durable success receipt **before** consulting an already
consumed live ticket. A replay needs the same full intent digest and identity;
another nonce, changed text/question/source or stale scope is rejected. Fact,
receipt consumption and durable replay result commit in one Store transaction.
No C memory cache is described as durable exactly-once delivery. The concrete [E/PM transaction and route patch](C_V12_E_PM_VOICE_ANSWER_PROPOSED.patch)
and [D recording/review patch](C_V12_D_BROWSER_AUDIO_PROPOSED.patch) are delivered
and tested in an isolated overlay. Until their owners integrate them, the existing
typed-only production answer endpoint remains the frozen behavior.

## Model resource admission: private runtime contract

Model preparation has distinct queued, reserved, loading, warming, resident,
stopping, released and cleanup-unknown facts. A bounded queue admits a role only
under the captured resource policy. The default GPU policy is exclusive; the
named Qwen pair permits only the existing managed Qwen TTS/final-ASR combination.
Omni cannot join that pair. CPU Whisper and BGE retain their existing CPU owners
and limits; they do not claim a GPU permit or imply measured available VRAM.

Cancelling a queued request removes it without spawning a model. Once an owned
process is launched, cancellation signals its owner and retains the permit until
that owner confirms cleanup. Dropping an unresolved lease quarantines its slot;
dropping a waiter is never release proof. State polling does not acquire a permit
or initialize models. Admission concerns this application instance, not an
assertion about unrelated GPU processes or physical device memory.

## Validation boundaries

Portable evidence must exercise real production state/transport code with named
test substitutions. Windows Job, GPU memory, real weights, microphone and actual
audibility remain separate environment cases. [The fixed-candidate batch](C_V12_BATCH.md)
provides exact commands, input hashes and F integration patches. Existing PM integrated results are historical evidence
for their own commits, not automatically PASS results for this branch.
