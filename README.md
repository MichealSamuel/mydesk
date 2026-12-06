# MyDesk

See and control your phone from your PC, and move files between them, over your
local network. No internet, no account, no servers. You pair by scanning a QR code.

Status: **Phase 0 prototype**. The desktop app and the core are tested end to
end here against a simulated phone. The Android app is written but has not yet
been compiled or run on a device.

## What's here

| Folder | What | Status |
| --- | --- | --- |
| `core/` | Rust core: device keys, QR pairing, encrypted QUIC transport, video/input/file channels | 18 tests pass |
| `desktop/viewer/` | Desktop app `mydesk` (Windows, macOS, Linux; egui) | Builds and runs on Linux; Windows/macOS via CI |
| `tools/fakehost/` | Fake phone for testing without a device | Used by `tools/e2e.sh` |
| `android/` | Android app (Kotlin, Compose) + Rust JNI bridge | Bridge: 15 tests pass. App: compile it in CI or Android Studio |
| `docs/design/` | Design spec + mockups | [Canvas](https://claude.ai/artifact/R8QdmKyJ8HUryyoeJ9ewvF) |
| `docs/screenshots/` | Real screenshots of the desktop app | |
| `CONTRACT.md` | Roles, session flow, ownership | |

## Try it

```bash
# Desktop app (needs Rust 1.80+)
cargo run --release -p mydesk-desktop

# Full end-to-end test: desktop app against the fake phone
bash tools/e2e.sh
```

Android: see `android/README.md` (Android Studio, or `cargo ndk` + `./gradlew assembleDebug`).
Push this repo to GitHub and the workflows in `.github/workflows/` build Windows, macOS
and Linux binaries plus the Android APK.

Allow UDP port 47100 in the PC's firewall (private networks).

## Licence

Not decided yet. Do not publish.
