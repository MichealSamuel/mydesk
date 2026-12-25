# Optional screen sharing + the floating duck (contract)

User asks (Dec 24):
1. "The screen share option: make it an option. You can either share and
   control, or not. Not that it is always a must."
2. "Add an accessibility button: if I'm out of the app it sticks to the screen,
   so instead of the dot I can stop from there, send files and do other
   things. Similar to Android's accessibility button, but our own design: a
   duck peeking from the edge of the screen."

## Part A: share modes (core, bridge, PC, phone session flow)

Three ways a session can run, chosen on the phone's Accept screen and
changeable during the session:

| Mode | Screen video | PC input | Files |
|---|---|---|---|
| Files only | no | no | yes |
| Screen only (view) | yes | no | yes (if files allowed) |
| Screen and control | yes | yes | yes (if files allowed) |

- Accept screen: a "Share my screen" switch (on by default) above the
  existing "Allow control" and "Allow files" switches. Control is only
  possible with screen on (turning screen off turns control off and disables
  that switch). Files only = no MediaProjection consent prompt at all.
- During a session the phone can stop screen sharing but keep the session
  for files ("Stop screen sharing"), and stop control ("Switch to view only",
  exists). Starting screen sharing again from Files only: a "Share screen"
  button on the phone's session screen (needs the MediaProjection consent, so
  only from the app UI). The PC cannot force screen or control on.
- The PC shows a files-only session properly: no black video area or
  "waiting for video"; a calm files view (the Files panel, drag and drop to
  send, transfers) with the phone's name, and it switches live when the phone
  starts or stops its screen. The PC home "Connect" flow is unchanged
  (sessions start from the phone).
- Wire: append to the END of enums only (postcard indexes). E.g. a new
  `Role::FilesOnly` (after Control) for `SessionDecision.granted`, and a
  control message telling the PC that the screen stopped/started (or reuse
  StreamConfig + a new `ScreenStopped`). PROTO_VERSION is already 3 in this
  release cycle and nobody has v3 installed with other peers, so no bump needed
  unless the core author prefers one.

### Kotlin API that Part B (the duck) relies on: FIXED

In `app.mydesk.core.MyDeskCore` / `Connection`:

```kotlin
// Connection.Sharing gains a field, added LAST with a default so existing
// constructor calls keep compiling:
data class Sharing(val peer: Peer, val control: Boolean, val files: Boolean,
                   val sinceMs: Long, val screen: Boolean = true) : Connection

fun stopScreenShare()      // screen -> files only; keeps the session; also ends control
fun switchToViewOnly()     // exists: ends control, keeps screen
fun stopSession(reason: Int = StopReason.USER_STOP)   // exists
fun sendUris(uris: List<Uri>, texts: List<String> = emptyList(), target: TrustedDevice? = null): Boolean  // exists
fun fileControl(id: Long, action: Int)  // exists (FileAction.PAUSE/RESUME/CANCEL)
fun transferSummary(): TransferSummary? // exists
val connection: StateFlow<Connection>   // exists
```

Part A owns: core/, android/rust/, desktop/, tools/, and in android/app:
core/MyDeskCore.kt, core/CoreEvent.kt, core/NativeBridge.kt,
capture/ScreenCaptureService.kt, ui/AcceptScreen.kt, ui/SessionScreen.kt,
ui/HomeScreen.kt, ui/MainActivity.kt.

## Part B: the floating duck (Kotlin only)

- While a session is live (any mode) and MyDesk is not in the foreground, an
  original cartoon duck "peeks" from the screen edge: docked half off-screen
  like Android's accessibility floating button, draggable along the edges,
  snaps to the nearest side, fades to ~60% after a few idle seconds, never
  covers the status bar. It replaces the red pill/dot.
- Safety cue: while the PC is controlling, the duck must still make that
  obvious (e.g. a red ring/badge, red dot on its chest, small "in control"
  label when expanded). Never hide control.
- Tap: the duck pops out and a small menu (our design system, all three
  themes) offers, depending on state: Stop session (red), Stop control,
  Stop screen sharing, Send files (system picker -> MyDeskCore.sendUris),
  the active transfer with progress + Pause/Resume + Cancel, Open MyDesk.
  Tap outside or the duck again to close. Long-press-drag to move.
- How it is drawn: an overlay window. Use TYPE_ACCESSIBILITY_OVERLAY from the
  running ControlService when available (no extra permission); otherwise
  TYPE_APPLICATION_OVERLAY if "Display over other apps" is granted; otherwise
  no duck (the notification still has Stop). Settings: "Floating duck" switch
  (on by default) and a row to grant "Display over other apps" when needed.
- The duck artwork is OUR OWN original vector drawing (Compose Canvas / paths
  or a vector drawable): a round white duck with an orange beak and feet,
  peeking around the edge, maybe one wing waving. Do not copy the reference
  meme image the user sent; only the idea (cute white cartoon duck) carries over.
  Small idle animation (blink, little head bob) that respects reduced motion.

Part B owns: android/app control/ (ControlPill.kt may be replaced by the duck,
ControlService.kt hookup), new files for the duck and a file-picker activity,
ui/SettingsScreen.kt, ui/Icons.kt (additions only), AndroidManifest.xml
(additions), res/ (additions). It must NOT edit Part A's files; it codes
against the fixed API above.
