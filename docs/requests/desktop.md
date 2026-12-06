# Requests from the desktop agent

Things the desktop viewer needs from `mydesk-core` (or the protocol). The
desktop works around each one today; the workaround is noted.

1. **Quality presets on the wire.** The session toolbar offers Best quality /
   Balanced / Best performance, but there is no `Control` message for it.
   Proposal: `Control::QualityRequest { preset: QualityPreset }` (controller ->
   host), with `QualityPreset { BestQuality, Balanced, BestPerformance }`; the
   host answers with a new `StreamConfig`.
   *Workaround:* the menu is a local no-op and logs the choice.

2. **Addresses for trusted devices.** `TrustedDevice` has no addresses, so
   "Connect" on the PC cannot know where the phone is. Proposal: add
   `last_addrs: Vec<SocketAddr>` to `TrustedDevice`, updated by the core on
   every authenticated session, and say whether phones listen at all in
   Phase 0 (if not, "Connect" should become "ask the phone to reconnect",
   which needs discovery, see 4).
   *Workaround:* the desktop stores the last remote address per device in its
   own settings and dials `Dial::Known` at `<ip>:47100` and the last seen
   address; when that fails it tells the user to open MyDesk on the phone
   (which reconnects with `Dial::Known`, and the listener accepts it).

3. **Updating `last_seen_unix`.** Is the core meant to set
   `TrustedDevice::last_seen_unix` on each session? *Workaround:* the desktop
   sets it on accept and saves the store.

4. **Discovery (design spec "Nearby").** The Home screen has a Nearby card for
   unpaired phones with MyDesk open. Needs an mDNS/UDP-broadcast announce +
   browse API in the core. *Workaround:* the card explains how to pair with
   the QR and says discovery is coming.

5. **Typed pairing code (design spec `NN-NNNNNN`).** Needs the Phase 1 PAKE
   path. *Workaround:* the "Or type this code" row shows "Coming soon".

6. **Listing phone files (design spec Files panel "On the phone · recent").**
   Needs a request/response to list recent photos with thumbnails and fetch
   one. *Workaround:* placeholder tiles labelled "coming soon".

7. **Renaming the device while listening.** `Listener` takes `Hello` at bind
   time; renaming in Settings updates the QR immediately but peers see the new
   name only after restart. Proposal: `Listener::set_hello(Hello)`.

8. **Changing this device's colour while listening.** Same root cause as 7:
   the listener's `Hello` (and so `Hello.color`) is fixed at bind time.
   Settings → "This device's colour" updates the PC's own UI at once and the
   `Hello` used for PC-initiated reconnects (`dial`), but phones that connect
   to the listener see the new slot only after MyDesk restarts.
   `Listener::set_hello(Hello)` would fix both 7 and 8.

9. **Device type in `Hello`.** The v2 avatars have phone, tablet, laptop and
   desktop silhouettes, but `Platform` cannot tell a tablet from a phone or a
   laptop from a desktop. Proposal: `Hello.form_factor: FormFactor { Phone,
   Tablet, Laptop, Desktop, Unknown }` (or fold it into `Platform`).
   *Workaround:* Android/iOS draw as a phone, everything else as a desktop.
