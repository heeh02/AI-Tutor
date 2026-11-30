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
