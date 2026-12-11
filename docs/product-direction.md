# Spatial companion: current product direction

This is the current product scope. Update this document in place when the scope changes. Maintenance rules live in [AGENTS.md](../AGENTS.md).

## Purpose

A spatial companion that remembers explicit preferences and shared experiences, and can participate in conversation, stories, exploration and learning. Tutoring is one optional activity. A person entering the product should not automatically be treated as a child or a student.

The first focus is a PICO Space Pro companion in Shared Space. A Volumetric WindowContainer hosts the character; the user's conversation continues when they enter the app's own immersive room, if that mode is provided. The initial product does not promise visibility over arbitrary third-party Full Space applications.

## First usable experience

1. Open the installed headset application and see the companion.
2. Speak using the headset microphone and receive text and audio on the headset.
3. See listening, thinking and speaking states that match the actual interaction.
4. Stop a request or playback and start another turn without old output continuing.
5. Explicitly save a name, language or speech preference; reopen the application and see it used.
6. Review and delete that memory; subsequent sessions respect the deletion.
7. Enter or leave a story or learning activity while keeping the same personal context.

The user's development PC and USB cable are not dependencies of this experience. Network inference is acceptable and should be clear in the product. Running every model offline on the headset is a separate performance and deployment project.

## Responsibilities

| Area | Owns |
|---|---|
| PICO client | Native microphone, playback, input, spatial containers, character presentation and application lifecycle |
| Companion core | User/session identity, turn lifetime, activities, durable memory, provenance and business receipts |
| Provider adapters | Model/ASR/TTS connections and their platform-specific configuration |
| Desktop client/host | Existing local-device experience and development tooling |

Use one versioned intent/view-state contract. Each renderer may have its own animation implementation; no renderer should create a second interpretation of memory, activity ownership or request cancellation. Keep per-frame character and headset pose updates local to the client.

The current Rust workspace remains the migration base. Add a service composition that does not start desktop microphone, camera, PTZ or Windows-only provider processes. Preserve existing identifiers and wire fields through adapters while introducing generic profile-facing names.

## PICO source and delivery

The Kotlin/Spatial client lives in [`apps/pico/`](../apps/pico/README.md). It currently implements a Shared Space Volumetric container, the shared character asset and a short headset-local record/replay interaction. It has no second session or memory store. Online companion turns, ASR/TTS and cross-client continuity remain service-integration work; the microphone check is not a conversation.

[`scripts/export_pico_release.py`](../scripts/export_pico_release.py) produces a Gradle-root delivery tree from a fixed source commit and the existing verified character pin. The release repository is generated, not another manually edited product. The export records the source SHA, exporter version and digest, Git file modes, and all payload hashes. Build and device verification instructions live with the client.

The desktop WebXR room is a separate interaction surface for already confirmed replies and draft handoff. It uses the current session snapshot; it does not turn its frames into desktop display receipts or provide headset-local conversation audio.

Adopt useful fork work in coherent slices: character assets first, WebXR interactions as an experience reference, shared browsing as an optional later activity. Preserve source commits and contributor attribution. Adapt to current contracts and the existing release asset inventory.

## Initial scope

- Conversation and adjustable quiet presence.
- Explicit preferences and a small amount of source-backed continuity.
- One optional shared activity, chosen for the first release.
- Shared Space presentation and correct hide/resume behavior.
- Headset audio, visible cancellation and understandable network failure states.

Defer additional render engines, unrestricted cross-app screen reading, arbitrary-game overlays, continuous camera reasoning and fully offline large models until an observed user need and a concrete platform path justify them.

## Release evidence

Use the installed release candidate on a real PICO Space Pro to verify: no-PC operation; coexistence with another Shared Space app; headset-local audio; stop and next turn; own-room transition if offered; background/headset removal and return; memory persistence and deletion; interrupted network recovery.

Report source/fixture checks, emulator behavior and physical headset results separately. Track time to first successful conversation, response latency, voluntary return, useful continuity, interruptions, stability and real inference cost. These are measurements to collect, not current product claims.

## Official platform references

- [Spatial containers and space states](https://developer.picoxr.com/zh/document/spatial-sdk/learn-about-spatial-containers-and-space-states/)
- [Vibe Lab submission requirements, CN](https://developer.picoxr.com/zh/document/distribute/pico-vibelab-requirements/)
- [Current CLI region and release reference](https://developer.picoxr.com/zh/document/pico-cli/command-reference/)

Platform facts were checked on 2026-12-11. Recheck regional distribution requirements when producing a release candidate.
