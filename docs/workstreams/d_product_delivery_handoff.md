# Pro D implementation and acceptance handoff

Date: 2026-11-30 (Asia/Singapore). Task-pack v1.1, continuous implementation.
Branch: `work/d-product-delivery`.
Base: `300de384424175f809d2a4b5b2679971e5176342`.

This is a checkpoint. Development continues with motion UI, browser audio and
forgetting previews; the first slice is not the end of D's work.

## Checkpoint 1: child input and actual text display

Implemented in D-owned files:

- Gallery preview and selection use a stable `ActivityKind`; application guidance
  never replaces or submits the child's draft. Selection is local until C2 is
  frozen and routed. Locale changes preserve the selection and editable text.
- Every ordinary recording final enters an editable review, including when the
  composer was empty. Existing text and transcription remain separately visible;
  keep/replace/append/adopt/rerecord are explicit. Adoption does not submit.
  A confirmation consumes the reviewed final once. Continuous speech still
  requires its existing speech-end permission and an unchanged empty draft.
- Recording while editing/clearing the composer preserves both texts. A lost
  submission response preserves the submitted text and any newer draft, blocks
  automatic resend, and offers explicit checking. Finished sessions still allow
  local review dismissal without invoking a write.
- Draft ownership uses namespace, learner and session. Source-epoch updates
  revoke active work without erasing accepted text. The learner directory is
  resolved against the session namespace; ambiguous legacy IDs are not guessed.
- `WholeTutorDisplay` and `TutorStream` use the same actual DOM visibility and
  two-frame paint gate. Foreground, native details-open, connected body, scroll
  viewport and screen intersection are required. A modal blocks display. The
  exact body/lifetime is rechecked in the tick that sends HTTP. Unmounted old
  voice replies receive no `shown` receipt.
- Whole-reply requests are bounded and keyed by a unique local request sequence;
  an old response after profile A → B → A cannot release a newer request slot.
  No-transport cancellations do not consume the network retry budget. Opening
  Voice returns to current messages, independent of a prior history view.
- The parent page displays one confirmed child utterance even when the legacy
  activity has no goal/title. It does not infer an activity from prompt text.

Existing `/delivery` and stream `/display` wire formats are unchanged. Generated,
shown and speech statuses remain distinct. Whole-reply auto-read continues only
after a genuine text display receipt because the baseline playback route requires
shown text. Audio-only delivery with hidden captions is not fabricated.

## Validation executed for checkpoint 1

Linux x86_64; Rust/Cargo 1.100.1; native Rust/Yew code and wasm32 target. All
records/media in fixtures are synthetic. No model, microphone, speaker or camera
was used.

| Case | Command | Result |
| --- | --- | --- |
| D1-RUST | `cargo test --locked -p tutor-ui --target-dir target/ui --quiet` | 197 passed, 0 failed, 0 ignored, 0 filtered |
| D1-WASM | `cargo check --locked -p tutor-ui --target wasm32-unknown-unknown --target-dir target/ui --quiet` | PASS; one expected unused C2-parser warning while the new contract is not enabled |
| D1-SCRIPT | `node --check scripts/workstreams/d-product-delivery-browser.mjs` | PASS |
| D1-DIFF | `git diff --check` | PASS |
| D1-BROWSER | `CHROME_BIN=/path/to/chrome node scripts/workstreams/d-product-delivery-browser.mjs frontend/dist` | NOT_RUN / ENV_REQUIRED |

`PATH=/home/agent/.cargo/bin:$PATH` locates the installed Rust tools in the current
container. The first native compile exposed old caller signatures; these were
fixed. One subsequent compile hit `No space left on device`; the later full run
above succeeded. Neither failure was hidden by removing tests.

Browser preflight was run once with `node scripts/workstreams/d-product-delivery-browser.mjs --preflight`.
It exited 2 with `WAIT_ENV`: `/usr/bin/chromium` is a launcher whose
`/usr/lib/chromium/chromium` executable is absent; the current checkout lacks its
built `frontend/dist` JS/WASM/CSS assets and a host `wasm-bindgen` 0.2.100 CLI.
The F-owned build process must supply matching assets. Preflight failure is not
a browser test pass.

The replay serves the real built Yew assets with a synthetic same-origin HTTP
fixture and uses real Chromium DOM, native details, scroll, paint and page
visibility. It does not replace visibility/geometry APIs. Scenarios cover
story selection, synthetic recording, explicit/double confirmation, draft
choices, source revisions, uncertain responses, finished-session cleanup,
foreground/background, offscreen captions, old unmounted turns and late
navigation results. Its playback assertions prove UI control/feedback against
the synthetic HTTP fixture, not actual audible playback or Rust Store behavior.

## Specific dependencies and environment acceptance

| Case | Owner | Required action and expected evidence |
| --- | --- | --- |
| D1-C2 | E / PM, then D | Freeze E's start proposal, route the typed transaction and confirmed-input primitive, then enable D's adapter; real HTTP → Store → context must contain one new story instance and the confirmed whale sentence |
| D1-DOM | F / D | Build current assets with matching wasm-bindgen, provide working Chromium (headed or a real virtual display), run the replay; zero receipts while hidden/collapsed/offscreen, one for the current revealed body |
| D1-AUDIO | F / C / D | Authorized speaker and configured TTS; verify actual speech start/end/stop independently of text display |
| D1-ASR | F / C / D | Authorized microphone and configured ASR; verify actual recognition and explicit manual confirmation |
| D1-WINDOWS | F | Run the same slice against a fixed Windows release SHA and asset hashes; Linux tests do not certify Windows |

The C2 compatibility review and exact valid/stale/legacy examples are in
`d_product_delivery_contract.md`. E's proposal was reviewed at
`41f455fd884dc86cc85b340d51aac641bf9da8dc`. No new PM-frozen contract commit or
`integration/companion-next` branch existed at this checkpoint. The branch is
reviewable by comparison against the fixed base; PM owns creation of the target.

## Actual delegation

Three child agents were requested through the available collaboration tool with
`model=gpt-6.2-astra`, `reasoning_effort=max`, `fork_turns=none`, and exclusive
files. The tool has four total slots including the parent and does not list
`ultracode`. Children implemented activity entry, manual recording, and visible
text delivery. The parent integrated app/view/model, reviewed actual diffs,
fixed identity/ABA/modal/history boundaries, and ran the full package checks.
Under v1.1 those same agents continue on motion intent, browser audio, and
forgetting previews. Git operations remain parent-owned.
