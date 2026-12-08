# macOS setup

The supported target is macOS 26+, Apple Silicon, minimum M1/8 GB. Install Rust, Xcode with Swift 6.2+ and a compatible SDK, CMake, Node.js, and pnpm 9.

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

Setup reports actual Microphone and Accessibility authorization. On macOS 27.2, the keyboard/paste permission is named Device Control and Data Access; earlier versions call it Accessibility. Grant both, install the verified local model explicitly, then record a practice sentence. Nothing is pasted during practice. A failed install or empty practice result does not complete setup. No cloud account or key is needed.

Default hotkey: Option+Control. Fn/Globe can be selected in Hotkey settings; disable a conflicting macOS Globe action if needed. Hold or toggle recording. Recording stops at the configured limit (maximum 120 seconds). Bluetooth hardware may need time to switch input profiles.

Settings and models are under `~/Library/Application Support/com.maskedsyntax.VoxFlow/`. Audio is not persisted. History is off unless explicitly enabled. History settings expose retention; the History page exposes export, deletion, latest-result recovery, and retry of a failed recording retained for at most five minutes.

The Privacy blocklist refuses recording in listed applications. Password/secure fields are blocked independently. Manual-edit learning is optional and disabled by default. Diagnostics are prepared locally for review and manual copying; no diagnostic upload runs in the background.

The immediate development target is the owner's Mac mini M4 with 24 GB RAM. The local setup uses US English and the already installed `large-v3-turbo-q5_0` model, with Whisper selected explicitly and prewarming enabled. A local optimized app build does not require the multi-machine production release report:

```sh
pnpm tauri build --bundles app
```

The app bundle is `target/release/bundle/macos/VoxFlow.app`. For an existing installation, keep the same bundle identifier and sign with the exact same certificate identity and designated requirement before replacing `/Applications/VoxFlow.app` so macOS can retain the app's permissions. Back up the old app and settings first. Broad hardware qualification, notarized distribution, and the seven-day release gate are separate from making this personal installation work. See `production-readiness.md` for that later release scope.
