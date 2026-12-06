# MyDesk design spec (v1)

Source mockups: `docs/design/mockups/*.dc.html` (HTML; open in a browser or read the inline styles).
Canvas: https://claude.ai/artifact/R8QdmKyJ8HUryyoeJ9ewvF

## Tokens

| Token | Light | Dark (derive; same roles) | Use |
| --- | --- | --- | --- |
| accent | #0E6A8A | #3FA3C4 | primary buttons, focus, active states, brand mark |
| accent-strong | #0A5068 | #7CC3DA | text on accent-soft |
| accent-soft | #E9F2F5 | #16323C | selected nav, icon tiles, chips |
| bg | #F4F6F8 | #0F1318 | window background |
| surface | #FFFFFF | #171C22 | cards, toolbars, side panels |
| surface-muted | #F4F6F8 / #F1F3F6 | #1E242B | inset boxes inside cards |
| border | #E3E7EC | #2A313A | card borders, dividers |
| border-strong | #D5DBE2 | #3A424D | secondary button borders |
| ink | #121820 | #E8ECF0 | primary text |
| ink-muted | #5A6573 | #9AA5B1 | secondary text (passes 4.5:1 on surface) |
| ink-soft | #4A5462 | #B3BCC6 | icons, tertiary buttons |
| success | #1F8A5B (text #17663F on #EEF7F2) | #3DBE84 | online, done |
| danger | #C8362E | #E5574F | Stop, being-controlled pill |
| warning bg/text | #FFF6E5 / #6B4A00 | #3A2E12 / #F2D08A | scam warning |
| video stage | #1A1F26 | same | area behind the remote screen |

Type: Inter (bundle it; fall back to system UI). Sizes: 22/700 page title (-0.3 letter-spacing), 16-18/600 section titles,
15/600 list titles, 14/500 body, 13 secondary, 12/600 uppercase 0.6 tracking for overlines. Monospace (codes, fingerprints): system mono 13-18.

Shape: cards radius 16 (desktop) / 20 (phone), buttons radius 9-10 (desktop) / 12-14 (phone), chips 999.
Spacing steps 4/8/12/16/20/24/28. Card padding 20-24. Shadows: only `0 1px 2px rgba(18,24,32,0.04)` on cards.
Buttons: primary = accent bg + white 600 text; secondary = white + border-strong; danger = #C8362E. Min height 36 desktop, 44 phone.
Icons: simple 2px stroke line icons (Lucide style). No emoji. Motion: 120-180 ms ease-out on hover/press and panel slides only.

## Desktop screens

1. **Home** (`Main.dc.html`)
   - Header (56px): brand mark, then nav (Home · Transfers · Settings), then a green status pill "Local network · No internet needed".
   - Left card "This device":
     - device name with a rename button;
     - a 200px QR on white with a 16px quiet zone;
     - "Scan with MyDesk on your phone", "Code refreshes in m:ss · works once";
     - an inset box with the typed code `NN-NNNNNN` and the fingerprint;
     - a "New code" button.
   - Right column:
     - **Nearby:** discovered, unpaired devices with a Pair button.
     - **Your devices:** a card grid with an online dot, Connect, and Send files or ⋯; a dashed "Add a device" tile.
     - **Recent transfers:** direction icon, name, from/to · size · time.
2. **Session** (`Session.dc.html`)
   - Header: back, device name plus a quality line (`Excellent · 7 ms · 60 fps · direct Wi-Fi`), quality preset menu, Files toggle, Full screen, red Stop.
   - Dark stage with the phone video centred and rounded; a floating vertical bar with Back/Home/Recents/Keyboard.
   - **Drag over the video:** dashed accent outline plus an accent overlay: "Drop to send to <device>", "<n> files · <size> · saves to Downloads/MyDesk".
   - **Right Files panel (300-360px):**
     - phone recent photos grid (drag out to save);
     - transfers with progress bars;
     - a Gesture mode promo/toggle at the bottom.

## Phone screens

3. **Home** (`PhoneHome.dc.html`)
   - Top: brand plus settings.
   - Card "This phone": name and fingerprint, primary "Scan PC code" (56px), secondary "Type a code instead".
   - "Your devices" rows (online dot, Connect).
   - 2-up quick actions: Send to PC, Control my PC.
   - A Gesture mode row with a switch, at the bottom.
4. **Accept prompt** (`PhoneAccept.dc.html`)
   - Full screen, white. A PC icon tile, then "<PC> wants to see and control this phone", then "Paired today · on Wi-Fi '<ssid>'".
   - Fingerprint box: "Check this matches the code on your PC".
   - Permission checkboxes: See screen (locked on), Control, Files.
   - Amber scam warning.
   - Allow (primary, 54px) and Deny (secondary); footnote "Android will ask once more to start screen sharing."
5. **Being controlled** (`PhoneSession.dc.html`)
   - The red pill overlay "● <PC> is in control [Stop]", always on top.
   - A session card with duration, permission chips and "Switch to view only".
   - An incoming file card: Save to Downloads / Decline.
   - A session transfers list.
   - A big red "Stop sharing" button.
6. **Gesture mode** (`Gesture.dc.html`, Phase 2): camera-on chip; hand illustration; "Got it — holding 1 photo"; held file; "Ready to catch" list with the active target highlighted (2px accent border); privacy note; "Drop it back".
