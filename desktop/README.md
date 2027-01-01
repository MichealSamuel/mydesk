# MyDesk desktop (`mydesk`)

The PC side of MyDesk: shows the pairing QR, listens on the local network,
and views and controls a paired phone. No internet or account is needed.

Crates:

- `desktop/viewer`: the app (`mydesk`), built with eframe/egui (glow renderer).
- `tools/fakehost`: `mydesk-fakehost`, a fake phone host for tests.
- `tools/e2e.sh`: an end-to-end test of the two against each other.

## Design: three themes

The UI follows the v2 design system (`docs/design/v2/THEMES.md`): one layout
(direction A's artboards) and three skins, switchable live in
Settings → Appearance and saved in `settings.json`:

- **Automatic** (default): Precision Light when the OS is light, Night Studio when it is dark.
- **Precision Light**, **Night Studio**, **Warm Tactile**.

Each device has an identity colour slot (0–5). This PC picks one at random on
first launch (Settings → "This device's colour" changes it) and announces it in
`Hello.color`; peers' slots come from their `Hello` and the trust store. Each
theme maps a slot to its own hue, so a device looks the same on every screen.

Settings → Appearance also has **Reduce motion**: pulses, packets and beads
become static marks; progress still fills.

## Screenshots

Captured under Xvfb from the real app talking to `mydesk-fakehost`
(`tools/fakehost/shoot-v2.sh`), in `docs/screenshots/v2/`, for each theme
(`precision-light`, `night-studio`, `warm-tactile`):

- `home-<theme>.png`: Home (This PC, Nearby, Your devices, Recent transfers).
- `pairing-<theme>.png`: a new phone waiting for Allow.
- `session-offer-<theme>.png`: the live session with a file offer.
- `session-<theme>.png`: a transfer in progress in the Files panel.
- `session-drop-<theme>.png`: the drag-over overlay.
- `settings-<theme>.png`, `transfers-<theme>.png`.
- `browse-<theme>.png`, `browse-music-<theme>.png`, `browse-panel-<theme>.png`:
  the phone browser (`docs/BROWSE.md`) in a files-only session (photos with
  a selection, music) and in a screen session's Files panel. `ONLY=browse
  tools/fakehost/shoot-v2.sh` takes just these.

The v1 screenshots in `docs/screenshots/*.png` are kept for comparison.

## Build

You need Rust (stable, 1.80 or newer) and a C compiler. The H.264 decoder
(`openh264`, BSD-2) is compiled from source with `cc`. `nasm` is optional: if
present it is used for the SIMD paths, otherwise plain C is used.

```sh
cargo build --release -p mydesk-desktop      # -> target/release/mydesk(.exe)
cargo run --release -p mydesk-desktop        # run it
```

### Windows

Install the MSVC build tools ("Desktop development with C++") and Rust from
rustup.rs. Then run `cargo build --release -p mydesk-desktop`. The binary is
`target\release\mydesk.exe`.

### macOS

Run `xcode-select --install` for the C toolchain, then build as above. The
first launch may need right-click → Open, because the binary is unsigned.

### Linux

Install the X11/Wayland/GL development packages that winit and glow need. On
Debian or Ubuntu:

```sh
sudo apt-get install libx11-dev libxcursor-dev libxrandr-dev libxi-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libgl1-mesa-dev nasm
```

## Run

```sh
mydesk                          # the app
mydesk --name "Office PC"       # set the device name
mydesk --config-dir /tmp/md     # use a separate identity / trust store
```

Phone flow: open MyDesk on the phone, tap **Scan PC code**, and scan the QR on
the Home screen. Allow the session on the phone. The phone's screen then
appears in the window. Click, scroll and type to control it. Drop files on the
window to send them. Files from your paired phone are saved straight to your
Downloads folder (you can change the folder in Settings). Turn off Settings →
**Automatically accept files from your devices** to get a toast with
**Accept** for each file instead. While a file you sent waits for the phone,
the Files panel shows "Waiting for … to accept…"; transfers in flight show
their speed (MB/s) and the time left, and say so when no data has arrived
for 5 s.

**Browsing the phone** (`docs/BROWSE.md`, needs MyDesk with protocol 5 on
the phone): the Files panel shows the phone's Photos, Videos, Music and
shared Files. In a screen session it starts with a **Browse <phone>** button
the first time (the phone asks its user), then by itself for that phone;
the expand button opens a large view in place of the screen. A files-only
session shows it in the middle. Pick an album (or open folders, with
breadcrumbs), scroll for more (pages of 100), click / Ctrl-click /
Shift-click to select, then **Save to PC**: the items come through the normal
file queue into the download folder, accepted without asking because this PC
asked. Double-click saves and opens one. Thumbnails are fetched a few at a
time for what is on screen and kept in memory (LRU, 300).

State lives in the OS config dir (`~/.config/MyDesk`,
`%APPDATA%\MyDesk`, or `~/Library/Application Support/MyDesk`):
`identity.der` (device key), `trusted-devices.json`, and `settings.json`.

### Firewall: allow UDP 47100

MyDesk listens on **UDP port 47100** (QUIC). If that port is busy it falls
back to a random port, which is shown in Settings. The phone must be able to
reach it on the local network:

- **Windows:** on first launch, Windows Defender Firewall asks for access.
  Allow it on **Private** networks. To allow it by hand, run in an admin
  PowerShell:
  `New-NetFirewallRule -DisplayName "MyDesk" -Direction Inbound -Protocol UDP -LocalPort 47100 -Action Allow -Profile Private`
- **macOS:** allow incoming connections for `mydesk` when asked, or under
  System Settings → Network → Firewall → Options.
- **Linux:** for ufw, run `sudo ufw allow 47100/udp`; for firewalld, run
  `sudo firewall-cmd --add-port=47100/udp --permanent && sudo firewall-cmd --reload`.

Guest and "isolated" Wi-Fi networks often block traffic between devices. Use a
home or office network.

## Headless mode and tests

`mydesk --headless` runs the same listener and controller flow with no window,
for tests:

```sh
mydesk --headless --bind 127.0.0.1:0 --config-dir /tmp/pc \
  --frames 120 --send-file ./a.bin --download-dir /tmp/pc-dl --expect-files 1
```

It does the following:

1. Prints `URI mydesk://…`.
2. Accepts one session and requests control.
3. Decodes N frames, then sends scripted input (pointer, wheel, key, text, Back) and the files.
4. Accepts incoming files.
5. Prints a JSON summary line (frames decoded, fps, mean frame interval, RTT, files with SHA-256).
6. Exits 0 on success.

The fake phone, `mydesk-fakehost --uri <uri>` (or `URI …` on stdin), does the
following:

1. Pairs (`Dial::Pair`), or reconnects with `--reconnect` (`Dial::Known`).
2. Accepts the session.
3. Streams a 720×1280 H.264 test pattern with a frame counter.
4. Logs each input as `INPUT …`.
5. Accepts files; `--send-file` sends one.
6. Serves a synthetic media library to the PC's browser (`library.rs`:
   photos in three albums, videos, music, a shared-folder tree, generated
   JPEG thumbnails) and answers fetches with generated files (`FETCH_SENT`
   lines). `--browse-deny`, `--browse-no-permission`, `--browse-no-folders`,
   `--no-files`, `--browse-delay-ms` and `--browse-max-page` show the other
   states, loading and paging.

`mydesk --headless --browse-test` lists every category, decodes 6
thumbnails and fetches 3 photos; the summary's `browse` field reports them
(`tools/e2e.sh` phase `browse` checks them against `FETCH_SENT`).

The end-to-end test builds both, runs them on 127.0.0.1 (pairing, then a
reconnect), and checks frames, input and SHA-256 of files both ways:

```sh
tools/e2e.sh                    # PROFILE=debug, FRAMES=…, KEEP=1 are supported
```

`tools/bigfile.sh` sends a 500 MB file from the fake phone while it streams
video (8 Mbit/s) and the PC sends input probes every 20 ms, plus 20 MB the
other way, through `mydesk-netsim`: a UDP relay that behaves like a phone
hotspot (30 Mbit/s shared, 1 MB buffer, dips to 15 Mbit/s 2 s in every 6).
It asserts the longest video gap (< 180 ms; typically 110-150 ms, the old
core froze for 0.7-1.5 s) and input latency (p95 < 50 ms
pointer, < 100 ms keys), and prints the file throughput. `NETSIM=0` runs on
plain loopback; see the script header for the other knobs.

To try the GUI without a phone, run `mydesk --print-uri`, then pipe its
stdout to `mydesk-fakehost`.

## Code map

| File | What |
| --- | --- |
| `src/theme.rs` | The design system: `Theme` (role tokens, slot hues, type scale, shape, layout switches) for Precision Light, Night Studio and Warm Tactile; `ThemeId::resolve` (Automatic); bundled fonts. |
| `src/sig.rs` | The signature renderers, one set per theme: `avatar`, `link` (Searching / Pending / Idle / Live / Transfer / Stall) and `pairing_hero`, plus the logo. The only place that dispatches on the theme. |
| `src/widgets.rs`, `src/icons.rs` | Theme-driven buttons (with lips and press), chips, switch, section labels; Lucide-style line icons painted with egui shapes. |
| `src/app.rs` | App state, backend events, theme resolution and the frame loop. |
| `src/app/home.rs` | Home: This PC (QR, code, fingerprint), Nearby, Your devices, Recent transfers. |
| `src/app/pairing.rs` | Pairing screen, from the phone connecting until its decision (then the Allow transition). |
| `src/app/session_ui.rs` | Session: header with the live link, stage, phone frame, nav bar, drop overlay, Files panel. |
| `src/app/browser.rs` | The phone browser: tabs, album picker / breadcrumbs, paged grid and rows, thumbnail LRU, selection, Save to PC, states. |
| `src/app/pages.rs`, `src/app/chrome.rs` | Transfers and Settings pages; header, toasts, spinner. |
| `src/backend.rs` | Network thread: the listener, accepting and dialing, and the session lifecycle. Talks to the UI over channels. |
| `src/session.rs` | Controller session driver: frames to the decoder, receiver reports, keyframe requests, input, and files. |
| `src/video.rs` | openh264 decode on a worker thread, YUV to RGBA, a latest-frame mailbox, and stats. |
| `src/input.rs` | Letterboxing, 0..=65535 normalisation, and the egui key to USB HID usage table. |
| `src/headless.rs` | `--headless` test mode. |

Motion only repaints while something moves: the live pulse (every 1.6 s),
the pairing handshake and transitions, transfer packets and beads. A screen
with nothing moving repaints at most once a second (the QR countdown).

Fonts (all SIL Open Font License 1.1, licence files next to them in
`assets/fonts/`): Instrument Sans, Geist, Geist Mono, Figtree, Rubik and
JetBrains Mono. Each is one variable TTF from `google/fonts`, instanced per
weight with egui's `FontTweak` variation coordinates (about 1.1 MB in all).

`mydesk-fakehost` options used by the screenshots: `--color <0-5>` (its
identity colour), `--throttle-kbps` (slow transfers down), `--send-file-delay-ms`
and `--accept-delay-ms`.
