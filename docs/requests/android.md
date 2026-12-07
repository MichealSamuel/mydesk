# Requests from the Android agent

Things the Android app needs from `mydesk-core` or the protocol. Each has a
workaround in `android/` today.

1. **Addresses for trusted devices** (same as desktop request 2).
   `Dial::Known` needs addresses, `TrustedDevice` has none.
   *Workaround:* the JNI bridge keeps `known_addrs.json` in the app's files
   dir (`{ "<base32 id>": ["ip:port", ...] }`), filled from the scanned offer
   plus `Session::remote_addr()` on every connect, and removed on `forget`.

2. **Downgrade to view only mid-session.** The phone's "Switch to view only"
   button needs a message. *Workaround:* the phone sends a second
   `SessionDecision { accepted: true, granted: Some(ViewOnly), .. }` and stops
   injecting input locally. Please confirm the PC should treat a repeated
   `SessionDecision` as a role change (or add `Control::RoleChanged`).

3. **"Files" permission on the Accept screen.** The design lets the user
   untick "Send and receive files". *Workaround:* the phone auto-rejects
   offers locally for that session. A `granted_files: bool` in
   `SessionDecision` would let the PC grey out its drop target.

4. **Outgoing file ids.** `Session::send_file` picks its id internally, so the
   phone can't match progress to an id. *Workaround:* progress events for
   outgoing files carry the file name and `id: null`. Returning the id (or
   taking one) would help the transfers list.

5. **Typed pairing code** (desktop request 5). *Workaround:* "Type a code
   instead" accepts a pasted `mydesk://` link until the Phase 1 PAKE path.

6. **A frame can be dropped as stale when it arrives after a later
   keyframe.** Each frame is its own uni stream, and `FrameQueue::pop`
   delivers a keyframe at once when nothing is buffered before it. If the
   `CONFIG` frame (seq 0) arrives after the first keyframe (seq 1) was
   popped, it is dropped as stale. The bridge e2e test hit this about 1 run
   in 6, so it now sends the two frames one at a time. On real devices the
   phone prepends SPS/PPS to keyframes, so video still decodes, but the core
   may want to wait briefly for in-flight lower sequence numbers (it already
   tracks `inflight`), or never treat `CONFIG` as stale.

7. **A peer's Bye races the other loops.** On `Control::Bye` the core closes
   the connection right away, so `recv_input` / `recv_file_offer` can fail
   before the app reads the Bye. *Workaround:* the bridge waits 300 ms
   before reporting "Connection lost" from a non-control loop. A
   `Session::closed_reason()` (or delivering Bye before closing) would make
   this exact.

8. **Device type of trusted devices.** Avatars draw a phone, tablet, laptop
   or desktop silhouette (THEMES.md §2), but `TrustedDevice` has no platform.
   *Workaround:* paired devices are drawn as desktops. Storing
   `Hello.platform` (or a form factor) in `TrustedDevice` would fix it.

9. **Presence.** The Send sheet and Your devices show "online"; Phase 0 can
   only say "connected now". A cheap reachability probe for trusted devices
   (or mDNS) would let offline devices be shown as such.

10. **Cancelling an outgoing file.** The Send sheet's Cancel can only hide
    the sheet. `Session::send_file` returning a handle (or taking a
    cancellation token) would allow a real Cancel; it would also fix item 4.

11. **PC: a stale dial failure kicks a live session back to Home.** In
    `desktop/viewer/src/backend.rs`, `Internal::Incoming` sets
    `self.dialing = None` without aborting the dial task. If the PC user
    pressed Connect on the phone (which times out after 10 s, see 12) and
    the phone reconnects meanwhile, the late `Internal::DialFailed` still
    sends `UiEvent::BackHome` plus "Couldn't reach ..." on top of the new
    session. This matches "stop sharing, then reconnect sometimes fails" as
    seen on the PC. Please `abort()` the dial handle in `Incoming` (and in
    `Cmd::Cancel`), and tag `DialFailed` with a dial generation so a stale
    one is ignored.

12. **PC: Connect to a phone cannot work.** The phone never listens (it
    always dials), so the PC's Connect on an Android device waits 10 s and
    fails. Suggest: for `Platform::Android` peers, replace Connect with the
    hint "Open MyDesk on the phone and tap Connect", which now retries for
    about 10 s and shows "trying again" / Cancel.

13. **Core: receive into, and send from, an open file.** `accept_file`
    takes a directory and `send_file` a path, so the phone cannot stream
    into a MediaStore `IS_PENDING` entry or send a `content://` URI without
    a full cache copy. *Workaround:* on Android 11+ (and 8-9 with the
    storage permission) the core writes straight into
    `Download/MyDesk` by path; Android 10 still receives into the cache and
    copies. Outgoing content URIs are still copied to the cache first (the
    copies are now deleted when the batch ends). An `accept_file_to(writer)`
    / `send_reader(name, size, reader)` pair (or taking an fd) would remove
    both copies.

14. **Wheel units in `Input::Wheel`.** The desktop sends whole notches
    (`dy = 1` per notch, positive = scroll up / content moves down; `dx`
    positive = content moves right, as egui). The phone accepts that, and
    also multiples of 120 (Windows `WHEEL_DELTA`). Please pin the unit and
    signs in `CONTRACT.md`.

15. **Fixed on the phone side (for the record).** The bridge used to start
    the session loops before emitting `Connected`, so the PC's immediate
    `SessionRequest` could reach the app first and be dropped: the phone
    never showed Allow and the PC waited forever. `Connected` is now
    emitted first (and the app also keeps an early request), dials can be
    cancelled, a new dial waits for the old `Bye` (up to 1.5 s), and the
    e2e test `reconnect_right_after_stop` covers it.
