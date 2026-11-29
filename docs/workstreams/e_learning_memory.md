# Pro E — implementation and verification ledger

Workstream: **E, activity domains and educational memory**.

Base: `300de384424175f809d2a4b5b2679971e5176342`.
Branch: `work/e-learning-memory`.
Initial C2 proposal: `41f455fd884dc86cc85b340d51aac641bf9da8dc`.
The proposal follows PM business semantics v0.1; its wire schema is not yet
PM-frozen. The v1.1 continuous-implementation instruction is being applied:
the C2 checkpoint does not stop the answer-evidence and selective-forget slices.

## C2 checkpoint: code complete, shared entrypoint pending

Status: **READY_INTERFACE**. Store, context, memory/index admission and the
Workstation method are implemented and tested. PM/D must freeze and wire the
new start/confirmed-input fields before claiming the full browser story flow.

- The six selectable domains have immutable session/instance/owner bindings.
  Missing legacy metadata remains `unknown`; old source versions, instance IDs,
  raw memory labels and explicit continuation links are preserved.
- Starts validate namespace, learner epoch, selected session and generation.
  The durable intent receipt prevents duplicate instances and cannot revive an
  abandoned result. Preflight/replay and commit use consistent transactions;
  a competing generating turn cannot masquerade as cancellation.
- Confirmed input stores one exact learner statement and one citing user turn
  atomically. Accepted text, input origin and original ASR transcript are distinct.
  Application guidance creates no child event. Both model-facing projections
  exclude the unaccepted ASR transcript while retaining it locally as provenance.
- Story domains reach teaching and memory-consolidation inputs, continuation,
  default retrieval, new memory writes and parent titles. Ordinary typed domains
  do not acquire a rover-inventory requirement on resume or reset.
- Same-kind instances remain isolated. Lexical and semantic candidates still
  require current/selected ancestor identity or live authorized preference
  sources. Corrections keep the original activity's domain. Old fixed scope
  labels do not classify a legacy session or grant domain-only retrieval.
- Full erasure clears archived kind choices and start receipts, preserves only
  a valid live application selection, and works even with a corrupt historical
  activity binding. The legacy selective DELETE semantics are not switched here.

## C2 actual validation

Environment: Linux x86_64, Rust/Cargo 1.100.1; local C/C++, CMake, libclang 19
and ALSA linking. Synthetic profiles/media and temporary SQLite only. No real
model, camera, microphone, PTZ or browser interaction was used.

| Command / layer | Result | Scope |
|---|---|---|
| `cargo test --locked --offline -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference` | **705 passed, 0 failed, 6 ignored, 1 filtered** | Actual full backend library at C2 checkpoint |
| `python rust/ai-tutor/tests/run_activity_domain_tests.py` | **74 passed, 0 failed, 0 ignored; 10 targets** | Original integration sources against the actual library, locked dependencies |
| Exact Windows payload regression | Passed unknown/story × 4,000 quotation/emoji inputs | Command serialization budget, not a Windows execution claim |
| `git diff --check` | Passed | Changed files only |
| Original `cargo test --locked --offline -p ai-tutor --test activity_continuation --test education_provenance --test product_workflow` | **FAILED before test execution** | Existing auto-discovered `ptz-read-probe` imports Windows-only APIs on Linux |

The integration runner creates an external temporary Cargo test package. It
references the original test source paths and the actual ai-tutor library,
preserves the copied dependency lock, verifies versions/sources/checksums, then
runs with `--locked --offline`. It does not edit repository manifests, lockfiles,
tests or production logic. It excludes the unrelated auto-discovered executables
that prevent Linux's ordinary integration command from starting. F owns their
portable build gating. The earlier two assertion failures in context were fixed:
added activity metadata now fits the existing Windows budget, and legacy exact
observation sources retain their compatible input path. Neither test was removed.

Exact environment additions used in this workspace:

```bash
export PATH="/home/agent/.cargo/bin:/workspace/scratch/f36f4f3513b3/build-tools/cmake/data/bin:$PATH"
export LIBCLANG_PATH=/usr/lib/llvm-19/lib
export PKG_CONFIG_PATH=/workspace/scratch/f36f4f3513b3/native-build/lib/pkgconfig
export CARGO_BUILD_JOBS=3
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG=0
export CARGO_INCREMENTAL=0
cargo test --locked --offline -p ai-tutor --lib -- --test-threads=4 --skip vision::tests::native_face_model_contract_and_blank_inference
python rust/ai-tutor/tests/run_activity_domain_tests.py
```

On another machine set the native-tool paths to its installed equivalents.
The script's `--prepare-only` checks the host dependency setup without compiling.

## Registered E ownership and shared wiring

E adds `store/activity_selection.rs` and the dedicated business-test runner
`tests/run_activity_domain_tests.py`; these are not shared build/release scripts.
E owns the modified Store submodules, context/recall/memory semantics,
activity-history handler, parent projection and their tests. No changes are made
to `server.rs`, `lib.rs`, `main.rs`, UI, Cargo manifests/lock or release files.

See [C2 proposal](e_c2_activity_contract_v1.md) and
[precise PM/D wiring and replay steps](e_c2_wiring_v1.md).

| Item | Owner / status | Remaining action |
|---|---|---|
| C2 JSON/route freeze and one-arm start route | PM — WAIT_DEP | Freeze proposal and call `app.start_activity(data)` |
| Confirmed source/ticket/mixed-draft submission | PM + D, recording runtime with C — WAIT_DEP | Joint wire schema, ticket ownership and explicit submit behavior |
| Activity cards, parent title and actual visible delivery | D — WAIT_DEP | Consume stable IDs and trusted title; browser confirmation |
| `integration/companion-next` | PM — WAIT_DEP at C2 checkpoint | Create specified integration branch; then E opens its PR there |
| Linux integration command's Windows diagnostic bins | F — WAIT_DEP | Gate platform-specific executables; original command remains a recorded build failure |
| Browser M1 | PM + D + F — NOT_RUN | Requires integrated route/UI and actual published assets; replay in wiring note |
| Native Windows package and fixed face model test | F — WAIT_ENV | Windows runner, runtime/model assets; run the unfiltered resource test |
| Actual ASR/TTS/LLM quality and device behavior | C + F — WAIT_ENV | Configured approved providers/weights/devices, fixed candidate SHA |

No general tutor retry/replay, mastery inference, physical confirmation or
browser visibility is claimed from this software evidence. The exact original
ASR text is not sent to a model after the child has accepted different words.

## Agents and continuation queue

The session exposed four total slots. Three children were requested as
`gpt-6.2-astra` / `max` with `fork_turns=none`; `ultracode` was not an available
effort value. The parent reviewed actual diffs and owns registration, transactions,
integration, test execution and Git publication.

1. Activity lineage/embedding owner: continuation, source-domain and index gates;
   next implements selective-forget preview/commit and explicit dependency graph.
2. Context/parent owner: model/parent projections, Workstation start, wiring note;
   next reviews cross-slice compatibility.
3. Business regression owner: real SQLite/HTTP source tests; next implements
   explicit question/answer/hint evidence and semantic candidate gates.

The next slice records will append actual code, results and remaining owner
dependencies here. Missing shared wiring delays its own acceptance only.
