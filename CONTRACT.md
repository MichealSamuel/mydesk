# MyDesk: team contract (Phase 0 → MVP)

MyDesk connects a PC and a phone over the local network, with no internet or
account. You pair by scanning a QR code, then see and control the screen and
move files between the devices.

## Who owns what

| Path | Owner | Builds here? |
| --- | --- | --- |
| `core/` | core agent | yes (`cargo test -p mydesk-core`) |
| `desktop/viewer/` (binary `mydesk`) | desktop agent | yes (Linux here; Windows/macOS in CI) |
| `tools/fakehost/` | desktop agent | yes |
| `android/` (Gradle app + `android/rust` JNI crate) | Android agent | JNI crate: `cargo check` only. App: CI only (Maven/Google hosts blocked here) |
| `CONTRACT.md`, root `Cargo.toml`, `docs/`, `.github/` (shared) | lead (main session) | — |

Only edit files you own. If you need a change in someone else's area, especially
the `mydesk-core` public API, write it in `docs/requests/<your-name>.md` and
keep going against the current API. Don't commit; the lead commits.

Each agent uses its own target dir to avoid lock contention, and one job
(the machine has 2 CPUs):
`CARGO_TARGET_DIR=/home/claude/mydesk/target-<agent> CARGO_BUILD_JOBS=1`.

## Roles and session flow (Phase 0)

- **Listener** = the device showing the QR (Phase 0: the PC). It binds QUIC on UDP 47100.
- **Joiner** = the device scanning the QR (Phase 0: the phone). It dials.
- **Host** = the device being viewed or controlled (Phase 0: the phone).
- **Controller** = the viewer (Phase 0: the PC).

Who dials and who hosts are independent. Session messages decide the host role.

1. The PC shows `PairingOffer::to_uri()` as a QR, plus the fingerprint and device name.
2. The phone scans it and calls `dial(Dial::Pair(offer))`. The core then:
    1. pins the PC key;
    2. sends `PairProof` (HMAC over the TLS exporter);
    3. exchanges `Hello`;
    4. updates both trust stores.
3. The PC (controller) sends `SessionRequest { role: Control }`.
4. The phone shows the **Accept** prompt, then replies `SessionDecision`.
5. The phone starts capture and sends `StreamConfig`, then frames. Each frame is an Annex-B H.264 access unit with a `FrameHeader`.
6. The PC decodes and renders the frames. It sends `Input` (coordinates normalised 0..=65535 over the video frame) and `ReceiverReport`s, and `RequestKeyframe` after loss.
7. Either side can send files at any time: `Session::send_file`, `recv_file_offer`, `accept_file`. Drag and drop sits on top of this.
8. Either side sends `Bye` to end the session. The phone always shows a Stop control.

**Input units:** `Input::Wheel` is in whole notches. `dy = +1` is one notch scrolling up (content moves down); `dx = +1` moves content right (egui's convention). The phone also accepts multiples of 120 (Windows `WHEEL_DELTA`).

Reconnects use `Dial::Known` with pinned keys and need no QR. The phone finds
a paired PC's current address by LAN discovery (UDP 47101, `core/README.md`
"Discovery"); the stored addresses are the fallback.

## Product rules every app follows

- Encrypted always. There is no plaintext mode.
- Every session needs an on-device Accept, and a visible "being controlled" indicator with Stop.
- No accounts, no telemetry.
- Interface: calm and polished, like AnyDesk in spirit but not a copy. One accent colour, light and dark themes. A design spec lands in `docs/design/` and supersedes placeholder UI.

## Later features (design the APIs so they fit)

- **Drag and drop:** PC → phone by dropping onto the phone window; phone → PC from a recent-files drawer, and from Android's Share menu ("MyDesk").
- **Gesture mode (Phase 2):** hand tracking with MediaPipe (Android/desktop) or Apple Vision (iOS). A closed fist "grabs" the selected file or a screenshot; an open palm seen by another paired device's camera "drops" it there. On-device only, camera indicator visible.
- **Shake to send** (Phase 2).
