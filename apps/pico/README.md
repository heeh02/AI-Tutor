# 小澜 · PICO Shared Space

The native launcher opens a Volumetric WindowContainer and loads the original 小澜 GLB with its embedded textures. Its toolbar offers a headset microphone check. Tap to grant microphone access, then tap again to record. Finish within ten seconds or let the timer finish, then replay or discard the clip. Moving the container out of sight, leaving the activity or closing the window discards both recording and playback. Returning starts with an idle microphone.

The PICO client owns these transient presentation and device states. This slice runs locally. The microphone check plays the user's own recording. Online conversation, ASR/TTS and memory require the companion service and its authenticated client media contract.

## Build from source

Run from the AI-Tutor source root. The first command checks or prepares the existing model pins. The exporter reads application sources, licenses and the model pin from Git. Run the exporter from the desired source revision. Use a new output path for each export.

```sh
python scripts/validation/release_download_assets.py --root . --download
python scripts/export_pico_release.py ../pico-delivery --source HEAD
cd ../pico-delivery
./gradlew assembleRelease
```

To use an already prepared model cache, pass `--assets /path/to/models/companion` to the exporter. The GLB contains both base-color textures; no desktop texture override is required. Always build the exported directory to include the verified model. To edit in Android Studio, open the source project and rebuild the export when testing changes.

## Build the generated delivery repository

At the generated repository root, run `./gradlew assembleRelease` with Android platform 36, Build Tools 35.0.0 and JDK 17. Gradle resolves public Android, Kotlin and PICO dependencies. The app targets API 35 and ships arm64. The single unsigned release APK is written under `app/build/outputs/apk/release/`. Vibe Lab handles release signing.

`release-provenance.json` records the source commit, the exporter version and digest, the model pin digest, and SHA-256 plus Git modes for all payload files. The manifest excludes itself. Apply changes in the source repository and regenerate the delivery tree. The development package name is `io.github.heeh02.aicompanion`; confirm ownership before the first platform submission. See [third-party notices](THIRD_PARTY.md).

When staging a generated delivery repository for Vibe Lab, set the launcher's executable bit in the Git index. On Windows the filesystem can omit that bit even when the export manifest records it. Run these commands at the delivery root before committing, and check that the last command reports `100755` for `gradlew` so the Linux builder can launch it.

```sh
git add .
git update-index --chmod=+x -- gradlew
git ls-files --stage -- gradlew
```

On a PICO Space Pro, verify cold launch, model appearance, coexistence with another window, device microphone permission, record/replay/cancel, and hide/return with no old audio. A successful Android build does not exercise the headset's spatial compositor or media devices.
