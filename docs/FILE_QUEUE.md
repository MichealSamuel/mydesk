# File queue, pause and cancel (contract)

Why: a user sent a whole anime season (about 24 files, several GB) from one
device to the other. Every accepted file streamed at the same time, so each got
a sliver of the hotspot: the ETA read about 34 hours, and files started failing
with red "not sending" errors (stall timeouts with so many streams at once).
Users also want to pause and cancel transfers.

## Behaviour

1. **One file at a time per direction.** All offers in a batch are still sent
   at once (so the receiver can Save/Decline them all up front), but data is
   sent for one accepted file at a time, in the order picked. The next file
   starts by itself as soon as the previous one finishes, fails or is
   cancelled. Applies to every sender (PC and phone) because it lives in core.
2. **Queued files never time out.** A file accepted but waiting for its turn
   waits as long as the session is alive (no FILE_START_TIMEOUT while queued).
3. **Pause / resume** from either side, for any file (waiting for accept,
   queued or sending). A paused file gives up its turn: the next queued file
   starts. On resume it rejoins the queue (it continues from where it stopped
   when it gets its turn again; the data stream stays open, no restart from 0).
   No stall timeouts apply while paused (either side).
4. **Cancel** from either side, for any file, at any stage. The other side is
   told, the file is removed from both lists, a partial incoming file is
   deleted. A cancel is not an error: UIs show it as "Cancelled" (grey), not red.
5. Both devices always agree on each file's state: a pause or cancel on one side
   shows on the other within about a second.

## Wire protocol (core/src/proto.rs)

New `Control` variant, appended at the very END of the enum (after `Bye`) so
existing variant indexes don't move:

```rust
FileControl { id: u64, action: FileAction },
pub enum FileAction { Pause, Resume, Cancel }
```

## Core API (mydesk-core, Session)

- `send_file_from` / `send_file` keep working. New: an outgoing file's id is
  known to the caller from the start (e.g. `Session::new_file_id()` plus a
  `send_file_*` variant that takes the id), so UIs can pause/cancel it.
- `Session::file_control(id, FileAction) -> Result<()>`: works for outgoing and
  incoming ids; applies locally and tells the peer.
- A way for callers to learn each transfer's state changes (waiting, queued,
  active, paused (by me or by peer), done, failed, cancelled (by me or by
  peer)), e.g. a richer progress callback or a status enum. Core author's
  choice; keep it simple.
- Errors for cancellation are recognisable (e.g. a typed error or
  `transport::is_cancelled(&err)`), so callers don't show them as failures.

## Phone bridge (android/rust) <-> Kotlin (android/app): FIXED, both sides code to this

JSON events (all ids are signed 64-bit numbers, written with the existing
`jlong` helpers in events.rs; Kotlin reads them with `getLong`):

| Event | Fields | Notes |
|---|---|---|
| `FileOffer` | `id, name, size, mime` | unchanged |
| `FileProgress` | `id, name, bytes, total, outgoing, state` | `id` is now ALWAYS set, outgoing too. `state` is one of `"waiting"` (offered, waiting for the receiver to accept), `"queued"`, `"active"`, `"paused"`. Sent on every state change and at least every 250 ms while active |
| `FilePaused` | not used | (state lives in FileProgress) |
| `FileSaved` | `id, name, path` | unchanged |
| `FileSent` | `id, name` | `id` added |
| `FileFailed` | `id, name, outgoing, msg, cancelled, byPeer` | `id` now ALWAYS set. `cancelled: true` = cancelled (show grey "Cancelled", or "Cancelled on VIRUSIA" when `byPeer`), not an error |

`FileProgress` with `state: "paused"` also carries `pausedByPeer: Boolean`.

JNI (NativeBridge.kt / android/rust/src/lib.rs):

```kotlin
/** action: 0 = pause, 1 = resume, 2 = cancel. Returns null or an error message. */
@JvmStatic external fun fileControl(handle: Long, id: Long, action: Int): String?
```

`sendFile` / `sendFileFd` keep their signatures. The first event for each
outgoing file is a `FileProgress` with `state: "waiting"` and its id, emitted
right after the offer is sent, before any accept; Kotlin keys outgoing files by
that id from then on (not by name).

## UIs

- PC transfer cards and phone transfer cards: Pause/Resume and Cancel buttons
  (icons with labels or tooltips; the design system in docs/design/v2/THEMES.md).
  States shown: "Waiting for <device> to accept", "Queued", sending with speed
  and time left, "Paused" / "Paused on <device>", "Cancelled" / "Cancelled on
  <device>", done, failed.
- Time left for a queued batch counts only the active file (no 34 h ETAs).
- Phone notification for an active transfer gets Pause and Cancel actions.
