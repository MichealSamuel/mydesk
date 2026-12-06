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
