# MyDesk for Android

The phone app for Phase 0. The phone joins by scanning the PC's QR code, then
shares its screen, accepts input, and sends and receives files. Everything
runs over the local network, encrypted, with no account.

```
android/
  app/                 Gradle app module (Kotlin, Jetpack Compose, Material 3)
  rust/                JNI crate `mydesk-android` -> libmydesk_android.so
  third_party/<font>/  OFL licences of the bundled fonts
```

## Build

### Toolchain (verified Nov 2026)

| Piece | Version | Why |
| --- | --- | --- |
| AGP | 9.5.1 | Latest stable. Supports compileSdk up to 37. Has built-in Kotlin, so there is no `kotlin-android` plugin. |
| Gradle (wrapper) | 9.6.0 | The minimum and default Gradle for AGP 9.4 and 9.5. |
| JDK | 17 | Required by AGP 9. |
| Kotlin | 2.4.21 | Pinned with `buildscript { classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.21") }`, the method the AGP 9 release notes give for a KGP newer than the bundled 2.2.10. It matches the Compose compiler plugin 2.4.21. |
| compileSdk | 37 | Compose 1.12 needs compileSdk 37 and AGP 9.1.2 or later. |
| Compose BOM | 2026.08.00 | Compose 1.12. Newer BOMs bring Compose 1.13, which needs compileSdk **37.1**. |
| targetSdk | 36 | See "targetSdk" below. |
| minSdk | 26 | |
| NDK | 28.2.13676358 | AGP 9.5's default. Only used to strip the prebuilt `.so`. |

Libraries: activity-compose 1.13.0, core-ktx 1.19.1, kotlinx-coroutines 1.11.0,
CameraX 1.7.0, and ZXing `core` 3.5.4 (Maven Central, no Play Services).

### Local build (Android Studio and cargo-ndk)

```sh
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
export ANDROID_NDK_HOME=$ANDROID_HOME/ndk/28.2.13676358   # or let cargo-ndk find it
# from the repo root:
CARGO_NDK_PLATFORM=26 cargo ndk -t arm64-v8a -t x86_64 \
    -o android/app/src/main/jniLibs build -p mydesk-android --release
cd android && ./gradlew assembleDebug        # or open android/ in Android Studio
```

If the `.so` is missing, the app still starts. It shows "MyDesk could not
start its secure core" on the Home screen.

### Tests

```sh
cargo test -p mydesk-android
```

This runs the JSON event encoding tests. It also runs `tests/bridge_e2e.rs`,
which drives the bridge against a real core listener on 127.0.0.1. That test
covers:

- pairing by URI, with both colour slots exchanged (`Hello.color`);
- the session request and decision, with Control unticked so the role becomes ViewOnly;
- stream config, frames, the keyframe request and input;
- files in both directions;
- Bye;
- reconnecting by id after `setColor` and `setDeviceName`, which the PC's trust store picks up;
- the link stats (`rtt_ms`, `frames_sent`);
- a local stop with ScreenLocked;
- forget.

CI (`.github/workflows/release.yml`, job `android`) runs these tests, builds
the `.so` with cargo-ndk, then runs `./gradlew assembleDebug lint` and
publishes the APK as `MyDesk.apk` in the GitHub Release "MyDesk build N".

## Design system (v2)

The UI follows `docs/design/v2/THEMES.md`: one layout (direction A's
artboards), three skins.

- **Themes.** `ui/Theme.kt` holds `MyDeskTokens` (colour roles, fonts, type
  scale, radii and lips) for Precision Light, Night Studio and Warm Tactile.
  `MyDeskTheme(choice, systemDark, reducedMotion)` provides them through a
  CompositionLocal plus a matching Material 3 scheme. **Automatic** (the
  default) picks Precision Light or Night Studio from the system.
- **Settings** (`ui/SettingsScreen.kt`, stored by `AppSettings` in
  SharedPreferences): Appearance switches live; "This device's colour" shows
  the six slots in the current skin; the device name override.
- **Signature renderers** (`ui/Signature.kt`, all `Canvas`): `DeviceAvatar`,
  `LinkRenderer` (Searching, Pending, Idle, Live, Transfer(p), Stall) and
  `PairingHero`. They are the only composables that switch on the theme.
  With animations off (animator scale 0) pulses, packets and beads become
  static marks; progress still fills.
- **Device colour.** A random slot is picked at first run. The bridge
  announces it in `Hello.color` (`init(..., color)`, `setColor`), and reports
  peers' slots in `Connected.peerColor` and `trustedDevicesJson[].color`.
- **"Is in control" bar.** `control/ControlPill.kt` builds it as Views for
  the accessibility overlay, in the current skin and, in Warm Tactile, with
  the controller's colour avatar.
- **Send sheet.** `files/ShareActivity` hosts `SendSheet`, a
  `ModalBottomSheet`: choose a device, Send, and the file travels along the
  link (`MyDeskCore.outgoing`).

### Fonts

All SIL OFL 1.1; licences in `third_party/<family>/OFL.txt`. Static TTFs
in `app/src/main/res/font`:

| Family | Weights | Source |
| --- | --- | --- |
| Instrument Sans | 400, 500, 600, 700 | github.com/Instrument/instrument-sans `fonts/ttf` |
| Geist | 400, 500, 600 | github.com/vercel/geist-font `fonts/Geist/ttf` |
| Geist Mono | 400, 500 | github.com/vercel/geist-font `fonts/GeistMono/ttf` |
| Figtree | 400, 500, 600, 700 | github.com/erikdkennedy/figtree `fonts/ttf` |
| Rubik | 500, 600 | google/fonts `ofl/rubik/Rubik[wght].ttf`, instanced to static weights with fontTools `varLib.instancer` |
| JetBrains Mono | 400, 500, 600 | github.com/JetBrains/JetBrainsMono `fonts/ttf` |

## How it fits together

- **`NativeBridge`** (Kotlin) is the JNI surface of the crate (`android/rust/src/lib.rs`).
  - Calls use an opaque `Long` handle that indexes a registry, so a stale handle is an error and never a dangling pointer.
  - One shared tokio runtime runs everything.
  - Results come back as JSON events from `pollEvent`.
  - Panics are caught at the boundary (`EnvUnowned::with_env` plus guarded tasks) and become `Error` events. Only `init` throws.
- **`MyDeskCore`** owns the handle. An event thread posts events to the main thread, which updates the `StateFlow`s the UI reads.
- **Session flow:**
  1. The phone scans the QR, then calls `dialUri`, and `Connected` comes back.
  2. The PC sends `SessionRequest`, and the full-screen **Accept** prompt appears.
  3. On Allow, Android shows the MediaProjection consent. On API 34+ the app calls `createConfigForDefaultDisplay()`, so the user can't pick single-app capture.
  4. The app then sends `sendDecision(true, allowControl)` and starts `ScreenCaptureService`.
- **`ScreenCaptureService`** is a foreground service of type `mediaProjection`.
  - The order is: `startForeground`, then `getMediaProjection`, then `registerCallback`, then a single `createVirtualDisplay`.
  - The encoder is H.264 with Surface input. Settings:
    - long side at most 1920, sizes aligned to what the codec supports;
    - about 8 Mbps at 1080p, scaled by pixel count;
    - `KEY_PRIORITY` 0 and `KEY_LATENCY` 1;
    - `KEY_MAX_B_FRAMES` 0 and `KEY_PREPEND_HEADER_TO_SYNC_FRAMES` on API 29+;
    - an I-frame interval of 60 s, with keyframes on request through `PARAMETER_KEY_REQUEST_SYNC_FRAME`;
    - `KEY_REPEAT_PREVIOUS_FRAME_AFTER` of 100 ms.
  - If the encoder rejects the full format, it retries with only the basic keys.
  - The codec config goes out as a `CONFIG` frame, and is prepended to any keyframe that doesn't start with an SPS.
  - On rotation or resize, the service builds a new encoder and points the same VirtualDisplay at it with `resize` and `setSurface`.
  - When `MediaProjection.Callback.onStop` fires (status bar chip, screen lock on Android 15 QPR1+), the service sends Bye: `ScreenLocked` if the keyguard is showing, `UserStop` otherwise.
- **`ControlService`** ("MyDesk control") is an AccessibilityService.
  Its "is in control" overlay is described under Design system above.
  - Pointer coordinates (0..65535 over the frame) map to the real display size.
  - Pointer input is streamed and never waits for gesture callbacks. A left press dispatches a held stroke at once (`willContinue = true`); moves are coalesced into `continueStroke` segments of 16-50 ms that the system queues back to back (it schedules a continuation after the last queued event); the release ends the chain. So a click is a tap on release, a held press is a real long press (the app's own timeout), and a drag released while moving flings. Points are whole pixels so each segment starts exactly where the last ended. If the chain is cancelled (a finger touched the phone), a click still becomes a plain tap.
  - The wheel becomes a scroll swipe. Right click is Back and middle click is Home.
  - `System` actions use `performGlobalAction`. Lock needs API 28. Volume uses AudioManager.
  - Keyboard, API 33+: the service sets `flagInputMethodEditor` and uses its own `InputMethod` (`getInputMethod().currentInputConnection`): `commitText` for text, `sendKeyEvent` for Backspace, Delete, Tab, arrows, Home/End, Page Up/Down and Ctrl shortcuts, and `performEditorAction` for Enter in single-line fields. Esc is Back.
  - Below API 33, or with no input connection, typed characters are coalesced and inserted at the cursor with `ACTION_SET_TEXT` on a refreshed node (cached nodes were stale, which lost characters); arrows use the movement-granularity actions, Ctrl+A/C/X/V the selection and clipboard actions.
  - The wheel becomes a short swipe per batch of notches (about a tenth of the screen per notch, plus the touch slop), ending with a 60 ms still hold so lists don't fling. It never starts in the status bar or gesture navigation area.
  - While control is granted, it shows the red **"<PC> is in control [Stop]"** bar. It is a `TYPE_ACCESSIBILITY_OVERLAY` window, so no `SYSTEM_ALERT_WINDOW` permission is needed. When the service is off, the session screen draws the bar itself.
- **Files:**
  - Incoming offers show as cards (Save to Downloads / Decline), plus a notification when the app is in the background.
  - The core writes the file straight into `Download/MyDesk` by path on Android 11+ (any file type is allowed there without a permission; checked with a test file) and on 8-9 with the storage permission; it is then indexed with `MediaScannerConnection`. Android 10 (no path access) receives into the cache and `FileSaver` copies it through MediaStore (`IS_PENDING` 1, then 0). Free space is checked before accepting (the file size, twice on Android 10, plus 64 MB).
  - `files/TransferService` (foreground service of type `dataSync`, with a partial wake lock and a Wi-Fi lock) runs while any file is received, saved or sent, with a silent progress notification (at most one update a second). It is started from the Save / Send taps, while the app is visible, and stops itself when nothing is left. On Android 15+ it stops on `onTimeout` (6 h a day for dataSync).
  - Session screen: "Send files to PC" (document picker) and a hint about the Share menu. Home leaves the session running, with a slim "Connected to Office PC · Stop" banner that reopens it.
  - The share target "Send to PC with MyDesk" (`ACTION_SEND` / `ACTION_SEND_MULTIPLE`, any MIME type) opens the Send sheet; the "Send to PC" tile opens the document picker. Both copy content URIs into the cache (after a free space check), then call `sendFile`; the copies are deleted when the batch ends. If the chosen PC isn't connected, the app reconnects to it first. Both work during a session.
- **Reconnect.** Connect on a paired PC retries with backoff (0.3 to 4 s) for about 10 s, showing "not answering yet, trying again" with Cancel. The bridge emits `Connected` before starting the session loops (so the PC's immediate `SessionRequest` can't arrive first), a new dial waits up to 1.5 s for the previous connection's `Bye`, and `stop` cancels a dial in flight.
  - "Online" means connected right now: Phase 0 has no presence probe. Paired PCs with a known address can be chosen (the app reconnects); PCs without one are listed but disabled.

## Permissions and why

| Permission | Why |
| --- | --- |
| `INTERNET`, `ACCESS_NETWORK_STATE` | QUIC over UDP to the PC on the LAN. There is no internet traffic. |
| `CAMERA` | Scanning the pairing QR. It's requested when the scanner opens. |
| `POST_NOTIFICATIONS` (13+) | Session requests, incoming files, and the "being controlled" notification with Stop. There's an explainer first. |
| `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_MEDIA_PROJECTION` | Screen capture service. Android 14+ requires the typed permission. |
| `FOREGROUND_SERVICE_DATA_SYNC`, `WAKE_LOCK` | `TransferService` keeps long file transfers alive with the screen off or the app in the background. |
| `REQUEST_IGNORE_BATTERY_OPTIMIZATIONS` | Optional prompt, with an explanation, so Doze doesn't pause long sessions. Note that Google Play restricts this permission. If a Play reviewer objects, switch to `ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS`. |
| `WRITE_EXTERNAL_STORAGE` (maxSdk 28) | Saving received files to Downloads on Android 8-9. If it's denied, files go to app-specific storage. |
| `BIND_ACCESSIBILITY_SERVICE` (on the service) | Remote input. There's a prominent in-app disclosure first (Play policy). |
| `ACCESS_LOCAL_NETWORK` (API 37) | **Not declared yet**, see below. |

### targetSdk and Android 17 local network access

Verified on developer.android.com/privacy-and-security/local-network-permission:

- Android 17 (API 37) adds the runtime permission
  `android.permission.ACCESS_LOCAL_NETWORK`. It is dangerous and in the
  NEARBY_DEVICES group.
- It is enforced only for apps that **target** 37 or higher, and it covers
  all LAN traffic, UDP included.
- Apps that target 36 or lower get it implicitly with `INTERNET`, and the docs
  say not to declare it.
- `NEARBY_WIFI_DEVICES` was the Android 16 opt-in path. It's replaced by
  `ACCESS_LOCAL_NETWORK` and isn't used here.

So targetSdk is **36** for Phase 0. That is also the current Play requirement.
The runtime flow is already written: `LocalNetwork.kt` plus an explainer
dialog before scanning, reconnecting or typing a code. It switches on by
itself once `targetSdk = 37`. To make that change, also uncomment the
permission in `AndroidManifest.xml` and test the denied path, where the PC is
unreachable and Android returns `EPERM`.

## Known limits

- **Consent every session.** Android 14+ requires a fresh MediaProjection
  consent for each session (one `createVirtualDisplay` per token). The Accept
  prompt says "Android will ask once more".
- **Capture stops on lock.** On Android 15 QPR1+ locking the screen ends
  projection. The PC then gets `Bye(ScreenLocked)`, and the PC must ask again.
- **Accessibility restrictions.**
  - Sideloaded APKs on Android 13+ need "Allow restricted settings" (App
    info, then ⋮) before the service can be enabled. The disclosure dialog
    explains this and links to App info.
  - On Android 17, **Advanced Protection Mode** revokes Accessibility access
    for apps that aren't accessibility tools. MyDesk declares
    `isAccessibilityTool="false"`, so remote *control* is unavailable while
    APM is on. Viewing still works.
- **Keyboard.** Text and the editing keys above are handled; other keys (F-keys, media keys) and IME composition come later.
- **The "being controlled" pill needs the accessibility service.** For
  view-only sessions, the ongoing notification and the system's
  screen-sharing chip are the indicators.
- **Typed short codes** (`NN-NNNNNN`) need the Phase 1 PAKE. "Type a code
  instead" says so ("coming soon") and accepts a pasted `mydesk://` link for now.
- **Sending can't be cancelled** mid-file (no core API); the Send sheet's
  button hides the sheet and the transfer carries on.
- **Gesture mode and "Control my PC"** are shown as "coming soon".
- **iPhone isn't covered here.** iOS allows neither screen capture of other
  apps (outside a broadcast extension) nor input injection, so the phone as
  host is Android-only.

## APIs to double-check on the first CI build

The app could not be compiled in the authoring sandbox (no Google Maven or
Android SDK). `kotlinc` 2.4.21 parses every source file without syntax
errors, but without the Android and AndroidX jars it cannot check types.
APIs were checked against the androidx-main sources on GitHub.

Fixed since the first version:

- KGP is pinned on the buildscript classpath (AGP 9 release notes), not left to plugin resolution.
- CI pre-installs `platforms;android-37` (non-fatal; AGP also downloads it).
- The Gradle wrapper jar's SHA-256 matches Gradle 8.14.x in setup-gradle's checksum list, so wrapper validation passes.
- `ModalBottomSheet` is still `@ExperimentalMaterial3Api` on androidx-main: the Send sheet opts in.
- `Modifier.border(0.dp, …)` draws a hairline in Compose, so zero borders are skipped (`borderIf`).
- The bridge test no longer races two frame streams, and a peer's `Bye` reason is no longer hidden by "Connection lost" (300 ms grace).

Still to watch, most likely first:

1. **SDK and dependency resolution.** `compileSdk = 37` with BOM 2026.08.00 (Compose 1.12, Material3 1.4.0 per the BOM mapping page).
2. **Compose and Material 3 API drift.** Calls use long-standing APIs (`Canvas`, `DrawScope`, `PathParser().parsePathString().toPath()`, `addPathNodes`, `ImageVector.Builder`, `rememberInfiniteTransition`, `selectable`/`toggleable`, `OutlinedTextFieldDefaults.colors`, `darkColorScheme(surfaceContainer…)`). Material3 1.4 could still differ from androidx-main in parameter names.
3. **Lint** (advisory in CI). Expect warnings about hard-coded strings in Compose and possibly `ObsoleteSdkInt`.
4. **Nullability of overrides.** `AccessibilityService.onAccessibilityEvent(event: AccessibilityEvent?)` and the `GestureResultCallback` overrides are declared nullable.
5. **androidx.core APIs.** `ServiceCompat.startForeground(service, id, notification, type)`, `IntentCompat.getParcelableExtra` / `getParcelableArrayListExtra`, `WindowCompat.getInsetsController`, `androidx.core.graphics.PathParser.createPathFromPathData`.
6. **Fonts.** Rubik's static files are instanced from the variable font (named "Rubik Medium" / "Rubik SemiBold"); Compose picks them by the declared `FontWeight`, so the internal names don't matter.
7. **Encoder behaviour.** `MediaFormat.KEY_LATENCY` (API 26, encoder only) is rejected by some vendor encoders at configure time. That is handled by the minimal-format retry.
