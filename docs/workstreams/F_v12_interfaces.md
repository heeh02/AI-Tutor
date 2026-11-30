# Pro F v1.2 interfaces and compatibility

Base: `011ae88cba0b880bcb41c6d48bdb3986037d6953`. This additive release contract is owned by F. It does not change PM-frozen C1-C4 in `docs/coordination/v1.2/02_FROZEN_CONTRACTS.md`.

## Single writers

- F1: release_source.py, frontend build entry points, candidate/toolchain entry points, their focused tests.
- F2: production installer, install driver/smoke/recovery and their focused tests.
- F3: acceptance runner/preflight, C6 adapter, bounded evidence export and their focused tests.
- Parent F: release_artifacts.py and asset/catalog schemas, CI/portable checks, admission decision, integration and Git.

## Content snapshot and build report v2

UI `build-manifest.json` version 2 retains git, wasm_bindgen_version and files and adds build_mode (`development` or `release`), source_inputs and tools. Native `release-build.json` version 2 adds matching source_inputs and tools. Source snapshot v1 shape:

```json
{
  "schema_version": 1,
  "kind": "build_source_inputs",
  "git": {"sha": "011ae88cba0b880bcb41c6d48bdb3986037d6953", "dirty": false},
  "files": [{"path": "Cargo.lock", "mode": "100644", "size": 0, "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}],
  "sha256": "<SHA-256 of canonical full files array>"
}
```

The row above is a synthetic empty-file schema example, not a real candidate. Production includes the complete selected input inventory, including Cargo.toml, Cargo.lock, frontend/release_assets.json and models/companion/whale-child.json. Paths use canonical relative NFC form, rows sort by path, and case collisions, missing files, symlinks/reparse points and duplicate names fail. Modes are 100644/100755. The digest is SHA-256 of `json.dumps(files,sort_keys=True,separators=(",", ":"),ensure_ascii=True).encode("ascii")`.

Tools map cargo/rustc/wasm_bindgen/node to `{version, sha256}`; bindgen identity is exactly `wasm-bindgen 0.2.100`. Native Windows evidence also identifies msvc_cl, msvc_link, windows_sdk, cmake and libclang. The SDK marker is the selected kernel32.lib. Tool hashes refer to the actual selected implementation, not merely a rustup launcher when resolvable.

Before/after snapshots compare content, not a dirty boolean. This proves the bracketed observations and detects changed inputs; it is not a claim of a hermetic build or arbitrary transient-change monitoring. Release mode requires clean Git and matching native/UI source digests. Development/source-distribution builds remain distinguishable. v1 reports remain readable as byte identity only and never gain v2 source provenance by inference. An independently retained native build-report hash is still required.

## Recoverable installation (additive v1 receipt)

Existing callers and install_result_version=1 remain valid. New `-RecoverOnly` runs journal recovery without installing new bytes. Additive recovery field:

```json
{"recovery":{"schema_version":1,"status":"rolled_back","transaction_id":"<owned transaction>"},"installation":{"status":"recovered"},"verification":{"status":"not_run"}}
```

Recovery statuses: none, staging_discarded, rolled_back, committed, blocked. A blocked recovery preserves journal and backups; it cannot report installation success. The normal transaction must persist recovery intent before mutating live files. User data and foreign processes remain outside transaction ownership.

## Central C6/native microphone adapter

All four previously unbound C rows use this real command shape:

```text
{python} scripts/validation/release_model_batch.py --root {root} --exe {exe} --ui {ui} --manifest {manifest} --manifest-sha256 {manifest_sha256} --output {probe_output} --report {report}
```

The existing central receipt_v1 binding supplies case ID/run ID/freeze/source/executable. Existing C6 scripts stay C-owned. The adapter preserves original selected cases, statuses, input/command/output hashes and cleanup. Microphone capture/reopen invokes the existing native probe; synthetic WAV is never represented as live capture. Unmeasured upstream attempts, actual worker exit, GPU release or confirmed transcript remain explicit missing assertions/dependencies, even when an available subset passes.

## Evidence and admission

New public evidence exports contain bounded, redacted derivatives and their hashes; the original local evidence identity is retained. Missing raw evidence is not replaced by an asserted PASS. Candidate admission must audit actual run files, match exact source and package/freeze identities, include every required case, and expose failed, unavailable, skipped and unknown counts. New commits/packages cannot inherit acceptance from an older candidate. Separate internal-software and complete-release policies make remaining model/device checks visible.

V2 module verification uses the pinned build-only ES lexer under Node, including HTML roots and template-interpolated imports. Node is an explicit v2 tool dependency. V1 inspection retains its previous byte-only scope.

Implementation and final examples will be updated in this same branch. This checkpoint records compatibility before shared consumers are changed.

## Optional Windows compiler lifecycle proof (F-owned v1)

The PM C1–C4 and existing C6 interfaces do not change. A native build-report v2 may add `compiler_receipts`, with exactly `native` and `ui`, each containing `{sha256, receipt}`. The SHA identifies the complete original bytes at `compiler-receipts/native.json` or `compiler-receipts/ui.json`; `receipt` is the same parsed record. The two invocations must have different UUIDs. Here is a synthetic shape example, not execution evidence:

```json
{
  "schema_version": 1,
  "kind": "windows_compile_lifecycle",
  "compile_kind": "build",
  "invocation_id": "10000000000040008000000000000001",
  "cargo_argv_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
  "status": "PASS",
  "reason": null,
  "cargo_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
  "linker_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
  "cargo_exit_code": 0,
  "active_at_cargo_exit": 0,
  "active_after_cleanup": 0,
  "cleanup": {"confirmed": true, "job_termination_requested": false},
  "helper": {"disposition": "absent", "pid": null, "sha256": null,
             "wait_ms": 0, "termination_requested": false, "exit_code": null}
}
```

`cargo_argv_sha256` hashes UTF-8 `json.dumps(argv[1:], ensure_ascii=True, allow_nan=False, separators=(',', ':'))`, without a trailing newline. Raw arguments and absolute paths are not copied into this record. `build` and `test_no_run` are the only permitted compile kinds. A consumer that knows the command checks its digest as well as the executable hash. Actual tests run with compiler-lifecycle variables removed.

Only the explicitly owned Windows Job can retire its pre-pinned compiler helper, using one held process handle and matching full image path plus SHA-256. This produces `compiler_helper_retired`, `termination_requested:true`, and the dedicated exit value `17234` (`0x4352`). It is not a natural exit. Unknown members, changed tools, incomplete cleanup and abnormal natural exits remain ERROR. `linker_sha256` identifies the selected host MSVC tool; it alone does not identify the final WASM linker.

Compatibility: historical v1 and v2 records with no optional field retain their existing evidence scope. A v1 report cannot add this v2 proof. A v2 report declaring it must provide both original files and matching embedded records, verified Cargo/linker hashes and successful exits. A missing file, altered byte, reused invocation, additional unregistered receipt or mismatched selected tool is rejected. Exports carry the originals; program installation excludes them. Existing verifiers cannot grant the new lifecycle claim merely because they accept the older report fields.


## Optional compiler failure diagnostics

Portable public command records may include `compiler_failure`. This additive v1 object contains `diagnostics` (at most 32 unique rows), and integer `diagnostic_lines`, `unclassified_lines`, `omitted_lines`, and `oversized_lines` counts. A row has `log_line`, a fixed `tool` label, a standard error `code` or null, fixed symptom `classes`, and at most four registered source `locations`. A location has `file`, `line`, and `column` (null if the diagnostic has no column). For example:

```json
{"schema_version":1,"diagnostics":[{"log_line":7,"tool":"rustc","code":"E0425","classes":[],"locations":[{"file":"rust/ai-tutor/src/lib.rs","line":9,"column":5}]}],"diagnostic_lines":1,"unclassified_lines":0,"omitted_lines":0,"oversized_lines":0}
```

This is a synthetic format example. The observation is derived from the original log whose byte count and SHA remain in the enclosing command record. No raw message, source excerpt, environment value or unregistered absolute path is exported. Input is bounded to 16 MiB; incomplete classification remains explicit and does not explain every compiler failure. Diagnostic hints never turn a nonzero compile, failed cleanup or missing output into PASS. Earlier summaries without the optional field retain their original evidence scope.

## Additive live-replacement retirement evidence

New installation probes add these fields to each private `live_upgrade.replacements` row. This synthetic shape describes the claim; it is not a real test result:

```json
{
  "managed_files_verified": 44,
  "retired_program_backup_sha256": {
    "bin/omni-service/engine.py": "1111111111111111111111111111111111111111111111111111111111111111"
  },
  "retired_ui_backup_sha256": {
    "frontend/dist/assets/new-only.js": "2222222222222222222222222222222222222222222222222222222222222222"
  }
}
```

The count is the incoming distribution's verified managed files, including the UI build manifest. A retirement row is emitted only after checking that its active destination is absent and that this transaction's backup still hashes to the outgoing bytes. UI publication replaces the complete managed UI tree. Program retirement is limited to the current installer's registered destinations that were present in the outgoing release and are absent from the incoming release. Historical extensions outside that registry and user data are not implicitly deleted or counted as retired.

The two-version CI consumer independently derives both differences from the pinned distributions and requires exact backup maps for both ordered live replacements. Its public scenario row adds only `retired_program_files` and `retired_ui_files` counts. Older raw and public records remain readable with their previous scope; missing additive fields cannot certify this stronger retirement claim. No PM contract, installation result version or program data layout changes.

The compiler-only Windows entry also resolves `RUSTC` in the project root before invoking the selected Cargo executable. It passes the absolute compiler path in that child environment so dependency-local `rust-toolchain.toml` files cannot select another compiler. Explicit compiler and wrapper configuration remains supported. This changes tool dispatch, not the existing compiler receipt schema or the cleanup rules for actual tests.

## Additive browser diagnostic category

The public `f.release.webgl` row may add `browser_error_code`, for example `"alternating_footsteps_or_contact_shadow_missing"`. The value comes from the already pinned probe result and must match a fixed category declared by the browser probe. Asset names, exception text and other suffixes following `:` are not copied. An unrecognized value is represented only by `browser_error_unclassified:true`. The projection is limited to the frozen `browser_v1` case. It does not expose screenshots, DOM, addresses, user text or credentials, and does not change the original status, exit code, receipt hash or admission result. Historical indexes without this field retain their existing scope.

The same projection applies to an already-started `NOT_RUN / ENV_REQUIRED` browser probe, for example `"browser_did_not_hide_background_tab"`. Its missing browser capability remains a missing test prerequisite; it is not relabeled as a product assertion failure. An unstarted or unauthorized probe does not acquire a diagnostic by inference.

## Visual probe and existing renderer lifecycle

The visual-only browser probe permits two existing same-origin POST paths without granting motion execution or model/device access: `/api/companion/renderer/register`, and mount retirement through `/api/companion/motion/execution/cancel`. Both must carry the exact `expected_identity` independently read from this probe's newly created simulator session. A synthetic identity example is:

```json
{"namespace":"simulator","learner_id":"fixture-learner","learner_epoch":2,"session_id":"fixture-session","generation":3}
```

The origin must be the owned loopback server, the query must be empty, and retirement must have no execution authorization and use one of `hidden`, `unmounted`, `reduced_motion`, `context_lost`, or `character_changed`. Core retains validation of the frozen identity, renderer epoch and rig. Planning, claiming execution, observation for a planned action, inference, devices and remote traffic retain their prior denial. Request bodies and simulator identity remain private. This adapts the probe to the existing PM contract; it does not add a product API.

Both shipped optional adapters, `assets/companion-execution-bridge.js` and `assets/companion-c1-transport.js`, are checked by a same-origin distribution fetch if the app has not loaded them. Their receipts say `distribution_probe`, distinct from `application` requests. Fetching their bytes does not execute either adapter or certify its production integration. The seven visual assertions, asset hashes and existing report/CLI versions remain unchanged.

## Managed Omni bundle versions

The current engine imports the vendored model module. The new F-owned bundle contract therefore requires all five service files plus these four existing source files: `vendor/__init__.py`, `vendor/modeling_qwen2_5_omni_low_VRAM_mode.py`, `vendor/source.json`, and `vendor/QWEN_LICENSE`. They install under `bin/omni-service/`. This repairs packaging of already tracked runtime dependencies; it does not certify real model loading or inference.

The source `scripts/omni-service/requirements-win32.txt` declares the new inventory with exactly one complete line:

```text
# ai-tutor-managed-omni-bundle=2
```

Duplicate declarations or any other marker value are invalid. Version selection comes from the independently pinned clean source checkout and verified bundle, not from how many files happened to arrive. The public installation plan keeps `schema_version:1` and adds integer `omni_bundle_version`; the private staged `program.json` carries the same validated integer into the transaction driver. Synthetic examples (the abbreviated arrays are illustrative, not accepted inventories):

```json
{"schema_version":1,"historical_inventory":false,"omni_bundle_version":2,"programs":["<31 exact managed program paths>"]}
{"schema_version":1,"historical_inventory":false,"omni_bundle_version":1,"programs":["<27 exact paths from the pinned historical five-file source>"]}
{"schema_version":1,"historical_inventory":true,"omni_bundle_version":0,"programs":["<19 exact paths from the pinned pre-Omni source>"]}
```

The old `39386e138f878b611abd3fe2cebfe5bf8e25a593` source has no marker and retains its historical five-file scope; its four vendor source files being present does not make it a version 2 package. The older `35b2f521e6ef750aa34c601aac0cd5c67d1e0f97` package has no Omni inventory. A marked source with only five service files is rejected, including when inspected as a previous release. An unmarked old source with partial service files or an added vendor inventory is rejected. Rewriting a report and supplying its new hash does not override the source contract.

The initializer is an intentionally empty, ordinary tracked file with the SHA-256 of zero bytes. Only its exact managed source/destination names receive the zero-byte exception. Symlinks, other empty files, unregistered nested paths, missing license files and inconsistent source/package bytes remain invalid. The dependency pin for the C-owned TLS runtime is forward preparation only; no package installation or real-model result is inferred from listing it.

## Physical microphone pin and C adapter integrity

Authorization and physical endpoint identity are separate prerequisites. A site operator supplies this explicit context after independently validating the intended endpoint set (synthetic shape only):

```json
{
  "authorizations": ["physical_microphone"],
  "physical_microphone_key_set_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
  "occupancy": {"microphone": "free"}
}
```

The pin is exactly 64 lowercase hexadecimal characters. Missing authorization remains `NOT_AUTHORIZED` without starting a probe. Authorization without a pin remains `ENV_REQUIRED` without starting a probe; malformed pins invalidate the context. Two actual endpoint enumerations must agree with the pre-supplied pin before any capture opens. A mismatch may perform read-only enumeration but must start zero captures and report `ENV_REQUIRED`. The existing native diagnostic receives `--expected-key-set-sha256`; its new `expected_key_set_sha256` observation must agree with both enumerations and the frozen context.

`context_sha256` hashes the runner's canonical JSON serialization (sorted keys, ASCII escaping, two-space indentation, trailing LF), not the operator file's incidental whitespace. The private `environment.json` contains the validated pin and has its own byte SHA bound into run-start and run evidence. Ambient `AI_TUTOR_ACCEPTANCE_PHYSICAL_MICROPHONE_KEY_SET_SHA256`, `AI_TUTOR_C_SLOT_FILE`, and `AI_TUTOR_C_SLOT_SHA256` do not authorize a run and are removed from child environments. Only the explicitly authorized microphone row receives the validated pin. Public evidence does not copy endpoint identifiers or raw audio.

The four existing C acceptance rows retain F's independent producer-evidence recheck and their frozen semantics. Replacing an argv with another C entry point cannot bypass that check or silently claim a different cold-start scenario. Incompatible definitions are rejected before starting model/device work. Historical frozen definitions and receipts retain their original scope; they cannot acquire a later physical-identity or full-case PASS claim by re-indexing. This is an F adapter extension, not a change to PM-frozen C1–C4 or C6.

## Windows test inputs and auxiliary executables

Byte-pinned research fixtures and model indexes must preserve their original LF bytes on Windows checkout. Scoped Git attributes may enforce those bytes without changing the historical expected hashes. A model manifest absent from Git remains an explicit, named prerequisite: absence may exclude only its exact dependent test; a present file with the wrong SHA is an input error, and a correct file restores execution. Existing observed failures remain recorded as failures.

The Kimi process tests require the ordinary `io-fixture` executable adjacent to the Cargo test output. The portable runner must build and hash that dependency through the same owned compiler lifecycle before running those tests; a test harness with the same target name is not the ordinary executable. Its compile exit and resulting executable hash are retained separately. No production test assertion is weakened by this preparation.

If Cargo's actual libtest layout does not match the existing helper lookup, only that backend library harness and its verified helper may be copied into a private temporary layout that satisfies the lookup. Both copies must match the original Cargo artifacts before and after execution, retain the same working directory and test arguments, and be removed after the run. Other harnesses stay at their original locations. Private reports retain original Cargo paths; the optional public `results.backend.windows_io_fixture` object exposes only fixed labels, hashes and observed cleanup:

```json
{
  "source": "rust/ai-tutor/src/bin/io-fixture.rs",
  "sha256": "1111111111111111111111111111111111111111111111111111111111111111",
  "bytes": 1234,
  "harness_source": "rust/ai-tutor/src/lib.rs",
  "harness_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
  "compile_receipt_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
  "execution_layout": "private_copy",
  "verified_after_execution": true,
  "private_copy_removed": true
}
```

This is a synthetic format example. `execution_layout` is `cargo` when the actual original layout already matches; `private_copy_removed` is then null. A failed compile, changed artifact or unconfirmed cleanup cannot yield this successful proof. Older summaries without this optional object do not claim preparation of the helper.

## Exact upstream Omni metadata checkout bytes

The service validates all 22 rows of `models/qwen-omni/download-manifest.json` by size and SHA-256; those rows also match the fixed upstream `file-list.json`. Checkout conversion must preserve the declared upstream bytes for each already tracked metadata file. Besides the model index, the exact LF paths are `LICENSE`, `README.md`, `added_tokens.json`, `chat_template.jinja`, `config.json`, `generation_config.json`, `merges.txt`, `preprocessor_config.json`, `quantize_config.json`, `special_tokens_map.json`, and `tokenizer_config.json` under that model directory. These are individually registered attributes, not a text conversion rule for model binaries.

`quant_log.csv` is the deliberate exception: the upstream record requires 9,067 bytes with CRLF, whereas the normalized Git blob is 8,870 bytes with LF. Its individual attribute is `text eol=crlf` on both operating systems. Validation compares filtered checkout bytes with both original upstream records; it does not rewrite either record or assume every Git blob is itself the upstream byte sequence. The build snapshot continues to hash the actual physical inputs.

The tracked `tokenizer.json` is an LFS pointer whose object identifier agrees with the required 11,421,870-byte tokenizer. Line-ending attributes cannot materialize it. Actual tokenizer content, weight shards and the model repository's own missing metadata still require the pinned downloader and a complete runtime validation. Passing the checkout tests therefore does not certify model readiness or inference.

## Versioned browser failure stage

The `39386e13` WebGL failure's generic timeout category spans several waits, so it cannot identify the failing scene. New probe records may declare `browser_diagnostic_version:1` and add `failure_stage` when a failure occurs. The central reader derives the optional `observed.browser_failure_stage` only from that versioned, independently hashed original record. Public failed or already-started environment/executor rows may expose `browser_failure_stage`, for example `"home_robot_visible"` or `"activities_navigation"`.

Stage values belong to a fixed allowlist describing code locations: initial navigation and mounting, pose/render readiness, gait, reduced-motion and visibility checks, character switching, navigation/remounting, narrow layout, screenshots, and optional distribution fetches. They are assigned around the actual operation and never derived from an exception, selector, URL, DOM, returned request value or user text. Unknown values are not copied. The existing timeout, seven visual assertions, network scope, original error category, cleanup proof and verdict remain unchanged.

Compatibility: records without the new declaration keep their existing observed structure when audited; no stage is inferred from a later implementation. A later public index cannot retroactively explain the `39386e13` failure. The new field is bounded diagnostic evidence, not proof of its ultimate product root cause and not a change to PM contracts or `browser_v1`.

## Program-only uninstall and recovery (F-owned extension)

A frozen candidate may be removed with the additive, mutually exclusive command `scripts/install-rust.ps1 -UninstallProgram -ProjectRoot D -SourceCheckout S -BundleDirectory B -CandidateManifestSha256 H1 -BuildReportSha256 H2 [-PythonExecutable P]`. The candidate and native build pins, source verification and trusted install-plan validation are the same as installation. This does not change PM's C1–C4/C6 or the meaning of the existing install/recover flags.

The removal inventory is exactly the verified candidate's native files, registered program resources, UI files and UI build manifest. Each existing managed file must match that candidate before any move and again under the project/service locks. Unknown files and directories are not recursively deleted. SQLite, policy, credentials, models, logs, prior backups and empty directories remain. Any installer-owned state record must truthfully describe removal without changing unrelated runtime state; its exact transaction treatment is documented with the implementation.

Removal moves verified files into the current transaction's own backup directory and rechecks every backup hash. Existing schema-1 removal entries (`remove=true,new=null`) and transaction durability rules remain authoritative. A crash before commit is recovered by `-RecoverOnly` to the previous bytes; a committed removal stays removed and retains its verified backup. An active product may be stopped only through the existing directory/descriptor/PID/connected-listener ownership checks. A second installed instance must remain usable.

Synthetic successful response (the count is an example, not an observed result):

```json
{
  "uninstall_result_version": 1,
  "uninstallation": {
    "status": "removed", "phase": "complete", "removed_files": 68,
    "backup": "<private transaction backup path>", "reason": null
  },
  "bundle": {
    "candidate_manifest_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
    "build_report_sha256": "2222222222222222222222222222222222222222222222222222222222222222"
  },
  "recovery": {"schema_version": 1, "status": "none", "transaction_id": null},
  "exit_code": 0
}
```

If every managed file is already absent, the checked result is `already_absent/complete`, zero removed files, null backup, exit 0. Partial absence, altered bytes or redirected paths fail before removal. No synthetic successful install/verification field is added to an uninstall result.

Failure status/phase pairs are `not_removed/candidate_validation`, `not_removed/preflight`, `not_removed/lock`, `not_removed/normal_stop`, `not_removed/recovery`, `rolled_back/replace`, and `rollback_incomplete/replace`, all exit 1. Fixed reason labels are `invalid_bundle`, `inventory_mismatch`, `install_locked`, `service_busy`, `replace_failed`, or `recovery_required`. Private diagnostic detail is not automatically public evidence. A present file with a wrong hash is an integrity failure, never `already_absent`.

The additive `uninstall` smoke scenario is separate from the existing fresh/upgrade/rollback/recovery scenarios and the frozen 31-row central batch. Its private receipt must bind the current source/package/build pins, actually compare all removed and backed-up files, preserve measured protected-state hashes, record normal process ownership/cleanup, and exercise interrupted recovery and idempotent repetition. Public projection may expose only reverified hashes, fixed labels and measured counts. Historical receipts do not gain this new coverage. Test fixture data and real candidate/process results remain distinct.

### Public uninstall projection

The additive exporter option `--uninstall-report R` is mutually exclusive with `--install-report R`; existing install exports keep their format. The new path uses the same checked root, bundle and independent candidate/build pins and publishes only `public-uninstall.json` into a new directory. It does not export a distributable or convert a fresh-install receipt into removal evidence.

The private `uninstall.sequence` has the ordered labels `installed`, `interrupted_replacing`, `recovered_rollback`, `interrupted_committed`, `recovered_commit`, `already_absent`, `live_removed`. Independent rechecking must bind both backup maps to the exact inventory, the eight protected fixture hashes to their original values, each interrupted installer to its actual owned-process receipt, and the two running products to distinct PIDs and ports. A restored uncommitted removal and a durable committed removal are different outcomes.

Synthetic public example (all identifiers and counts are illustrative):

```json
{
  "schema_version": 1, "kind": "public_program_uninstall", "scenario": "uninstall", "status": "PASS",
  "run_id": "11111111111111111111111111111111", "case_id": "manual_install_uninstall",
  "source_sha": "1111111111111111111111111111111111111111", "source_input_attestation": "MATCHED",
  "source_inputs_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
  "candidate_manifest_sha256": "2222222222222222222222222222222222222222222222222222222222222222",
  "build_report_sha256": "3333333333333333333333333333333333333333333333333333333333333333",
  "executable_sha256": "4444444444444444444444444444444444444444444444444444444444444444",
  "ui_manifest_sha256": "5555555555555555555555555555555555555555555555555555555555555555",
  "uninstall_report_sha256": "6666666666666666666666666666666666666666666666666666666666666666",
  "managed_inventory_sha256": "7777777777777777777777777777777777777777777777777777777777777777",
  "clean_machine_observed": false, "cleanup_confirmed": true, "protected_files_verified": 8,
  "stages": [
    {"operation":"recover_uncommitted_removal","status":"rolled_back","interrupted_after_files":1,"restored_files":68},
    {"operation":"recover_committed_removal","status":"committed","remaining_files":0,"backup_files_verified":68},
    {"operation":"repeat_uninstall","status":"already_absent","removed_files":0},
    {"operation":"live_uninstall","status":"removed","removed_files":68,"backup_files_verified":68,"owned_instances_stopped":1,"other_instances_still_serving":1}
  ]
}
```

`source_inputs_sha256` follows the existing fresh-export UI input-snapshot field; the verifier independently requires the native and UI source attestations to match the pinned clean source. `managed_inventory_sha256` is SHA-256 of UTF-8 `json.dumps(bundle.expected,sort_keys=True,separators=(',',':'),ensure_ascii=True)`, without a trailing newline. Managed-file and backup counts are derived from those verified maps, not accepted from an aggregate claim.

Negative cases reject with exit 3 and publish no success marker: a missing/extra backup entry; an old candidate, fresh receipt or arbitrary case ID; a changed protected fixture; shared PID/port identities; absent ordered stages; an unconfirmed or forced product stop; boolean values passed as numeric exit codes; changed receipt/package bytes. Original maps, private paths, PID/port numbers, per-file protected hashes and diagnostics are not projected. Historical installation and recovery summaries retain their original coverage.
