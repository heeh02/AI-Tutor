# Repository maintenance

This is the authoritative maintenance guide for human contributors and coding agents. CONTRIBUTING and the PR template link here; do not maintain another copy of these rules in workstream documents.

## Product and ownership

The project is growing from AI Tutor into a spatial companion. Tutoring is one optional capability. A companion user should not need a separate PC permanently available; inference may be provided by a server. Desktop and PICO/XR clients should share session, memory and action contracts. Platform adapters own platform-specific input, presentation and device access.

Keep the current Rust workspace during this transition. The backend owns durable session/memory facts and authoritative execution receipts. Each client owns its input, spatial and playback state: Yew and Three.js are current desktop implementations, not permanent requirements for a PICO/Kotlin client. New platform code must state which layer owns its state; it must not silently duplicate a backend store or protocol.

General companion identity and default prompts must not assume every user is a child or learner. Teaching prompts and learning evidence belong to an optional activity. Preserve existing database and wire fields such as `learner_id` through an adapter or a deliberate migration; do not perform a global terminology replacement across stored data and contracts.

Before changing an area, inspect its current source, active callers and relevant tests. Historical workstream reports explain prior decisions but are not the current implementation specification.

## Make the smallest coherent change

- Keep a feature's state, request lifetime, cancellation and cleanup together. Reuse the existing state modules before introducing a new controller or framework.
- Do not keep extending the root App, HTTP dispatch or renderer entrypoint with unrelated workflows. Extract the relevant responsibility when a change materially grows one of these hotspots. File length alone is not a reason to split useful code or tests.
- Keep one maintained contract definition and shared examples for each interface. A necessary native client/service adapter should implement that contract, not create a competing definition. Extend the existing interface before adding a similarly named vNext or parallel validation runner. Temporary compatibility paths need a caller and an exit condition.
- Separate behavior changes from broad renames, formatting and directory moves. Preserve current public entrypoints during an internal extraction.
- Put new runtime frontend assets in the existing release asset inventory, or explicitly account for compile-time embedding. Tests, generated outputs and source assets are different categories.

## Keep the repository navigable

- Update an existing current document when possible. New current architecture or usage documentation is welcome when it has a distinct reader and purpose.
- Do not add per-session progress logs, repeated handoff packs, copied console output, dated success reports or new coordination patch bundles to the source tree. Use the PR discussion for the change narrative and CI artifacts for generated evidence. Keep only a small current summary and links when evidence must remain discoverable.
- Fixed test fixtures belong with the tests that consume them. Do not archive or move a historical-looking file until its runtime reads, include paths, test references and release inventories have been checked.
- Keep generated builds, runtime records, model weights and credentials out of the source repository. Preserve necessary third-party source, license notices and source/version pins.
- Reuse the existing `release_portable.py` modes and relevant direct test commands. A normal change does not need a new acceptance framework, repeated historical manifests or tests that merely duplicate implementation code.

## PICO delivery boundary

Keep the PICO client sources in the authoritative source repository. The current [Vibe Lab CN cloud-build requirements](https://developer.picoxr.com/zh/document/distribute/pico-vibelab-requirements/) require a single-app Gradle project at the delivery repository root and do not allow Node or unrelated build tools during cloud build; recheck the target region's requirements when releasing. Prebuild required Web/WASM/native assets locally and export a deterministic Gradle delivery tree to a dedicated release repository. Generated assets are legitimate in that derived repository; record the source commit, exporter version and file manifest. Do not maintain a second hand-edited copy of application code there. Changes return to source and are exported again. The source-structure checker below is for the source repository, not for that generated delivery tree.

## Work with branches and forks

For a cross-branch change, name the source branch/commit and destination baseline in the PR. Preserve contributor attribution. Port one coherent feature at a time when the fork overlaps current interfaces; do not replace the integrated application with an older fork wholesale.

After a branch's work is incorporated and verified, its owner should close the PR and retire the branch when no unique work remains. Do not delete another contributor's branch or rewrite shared history as part of cleanup. Unmerged work needs an owner and a short next action, not a new permanent integration branch.

## Checks and justified exceptions

Run `scripts/check_repository_structure.py` on the changed files. It does not scan historical debt or run models, devices, credentials or builds. Its size/scope findings ask for a brief explanation and an appropriate decomposition; they are not a demand to split every large file. Its deterministic asset/output findings must be corrected or explicitly accounted for.

Exceptions are normal engineering decisions. Record the affected path, reason, verification and, for a temporary exception, its removal condition in the PR. No separate approval ritual or user confirmation is required. For a documented structural exception, pass `--exception 'path=reason'` to the checker and preserve that invocation in the PR. This acknowledges this check only; it does not bypass build, test, data or access requirements.

When the check runs in GitHub CI with `--pr-event`, put one literal `Structure-exception: path=reason` line per exception in the PR body. It has the same meaning as the CLI option. Exceptions are exact paths, need a reason, and must correspond to a finding in that change; there is no permanent wildcard allowlist.

Editing the PR body reruns the separate, lightweight repository-structure workflow with that updated body. Full release checks run for source revisions; a documentation-only PR-body edit does not repeat them.

Report what changed, the relevant tests actually run, and material unverified behavior. Keep source-level, browser, model and physical-device results distinct. Do not regenerate old evidence under a new commit identity.
