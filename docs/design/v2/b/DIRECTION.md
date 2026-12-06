# Direction B: Night Studio

MyDesk as a pro tool you leave open all day, like an audio or colour-grading app at night. The surfaces are deep graphite and ink, and lighter surfaces sit higher. Type is quiet: Geist for the UI and Geist Mono for anything a machine produced. Primary buttons are off-white "Paper", not coloured. That leaves one luminous colour, **Signal mint**, free to mean exactly one thing: **something is live right now.** When nothing is connected, the app is almost monochrome. When the phone connects, the link between the two devices lights up. That glow is the brand.

Artboards: `project/*.dc.html` and `project/canvas.json`. Tweaks: `accent` on every board (mint by default; amber, sky and iris are there to compare). `PhoneHome` also has `dark`; switch it off to see the Day (light) theme. `PhoneSend` has `step` (`choose` / `sending`), and its Send and Cancel buttons work in Play.

## Why mint and not amber

- Amber already means "careful" (the scam warning). An amber accent would make every live state look like a warning, or make warnings look routine.
- Mint reads as "carrier signal". It is cool and calm over long sessions, and it is very bright against graphite (11:1 on surfaces), so a 2 px line or a 6 px dot is enough to notice.
- Mint sits well away from Cut red (stop or being controlled) and from all four device tints, so it never gets confused with a device's identity colour.

## Two devices talking: the live channel

1. **Each device has its own colour; the link is mint.** A device gets a tint when it pairs: Office PC is Sky, Galaxy S24 is Iris, Living room laptop is Sand and iPad Air is Rose. The tint is used in the device's avatar tile, the frame around its streamed screen, its half of the fingerprint and its end of every channel line. Tints never show status. An unpaired device (Pixel 8) has a dashed grey tile with "no colour yet".
2. **The split identity bar** (session header, phone session card): this PC on the left, the phone on the right, and between them a channel line that blends Sky into mint into Iris. Above the line sit a 5-bar signal meter and the mono readout `7 ms · 60 fps · direct Wi-Fi`. The "in control" state is the only text set in mint.
3. **Packets.** Transfers are drawn on the channel: a bright leading packet with fading trailing packets shows the direction. Progress bars use the same form. The track runs between the two device tints, the travelled part is mint, and the packet sits at the head (`PcSession` Files panel, `PhoneSend` in-flight card). An incoming file waiting for consent is a packet held at a gate (`PhoneControlled`).
4. **The fingerprint keyline, the handshake.** The 16 hex digits of the fingerprint become 16 bars. The PC draws its half hanging down in Sky (bar = 6 + v·1.6). The phone draws the complementary half rising in Iris (6 + (15−v)·1.6). The two halves only fit together if the fingerprints match. When they do, the halves lock and the thin jagged seam between them lights mint. People can compare a shape at a glance, then confirm with the mono code. `PcHome` shows the PC's half alone ("Your phone draws the other half"). `PcPairing` and `PhoneAccept` show it locked.
5. **Patch bay on PC home.** "Your devices" hangs off a spine that starts at Office PC. A solid branch means reachable and a dashed branch means away, like cables in a studio patch bay.

Being controlled is never made to look pleasant. On the phone, the always-on-top pill uses Cut red with a red Stop. Mint is used only for the channel inside the app.

## Tokens

Night (dark) is the default. Day (light) keeps every role.

| Token | Night | Day | Role | Contrast notes |
|---|---|---|---|---|
| bg | `#0B0D12` | `#F2F3F6` | window | |
| surface | `#14171E` | `#FFFFFF` | cards, panels, header | |
| raised | `#1C2029` | `#FFFFFF` + shadow | rows, toolbars, secondary buttons, sheets | Day separates layers with a 1 px line and a `0 1px 2px` shadow instead of lightness |
| overlay | `#252A35` | `#FFFFFF` | top-most: pressed toggles, buttons on raised | |
| inset | `#0F1217` | `#EBEDF1` | wells: code box, channel bar | |
| line | `#272C37` | `#DFE2E8` | hairlines (decorative) | |
| line-strong | `#383E4B` | `#C9CED7` | borders on secondary buttons | the label identifies the button, so 3:1 is not needed |
| control-line | `#6E7686` | `#646C7B` | switch off-track, dashed unpaired tile | 3.93 on surface, 3.57 on raised; 5.29 on white |
| text | `#ECEEF3` | `#0E1117` | primary text | 15.5 on surface / 18.9 on white |
| text-muted | `#A6AEBD` | `#4B5363` | secondary text, icons | 8.0 surface, 7.3 raised, 6.4 overlay / 7.7 white, 6.6 inset |
| text-faint | `#8A92A2` | `#646C7B` | captions, mono metadata | 5.7 surface, 5.2 raised / 5.3 white, 4.5 inset (minimum) |
| paper (primary fill) | `#ECEEF3`, text `#0B0D12` | `#0E1117`, text `#FFFFFF` | primary buttons, selected radio | 16.7 / 18.9 |
| **signal** (accent) | `#5CE1C6` | `#007A64` | **live only**: link, online dot, packets, in-control text, locked seam | 11.1 surface, 10.1 raised; Day 5.3 white, 4.8 bg. Never a large fill |
| signal-on | `#04221C` | `#FFFFFF` | text on a signal fill, if ever needed | 10.4 / 5.3 |
| signal-soft | signal at 12–15% (`#11302B` on surface) | `#DCF4EE`, text `#00614F` | Live chip | 8.8 / 6.5 |
| signal-glow | signal at 45% | none | soft shadow on live elements | decorative only |
| cut (danger text) | `#FF6B6B` / `#FF8A8A` on cut-soft | `#C4282F` | stop, being-controlled pill | 6.5 surface; 7.6 on cut-soft / 5.7 white |
| cut-fill | `#C9333B`, text `#FFFFFF` | `#C4282F`, text `#FFFFFF` | Stop, Stop sharing | 5.2 / 5.7; fill vs surface 3.4 |
| cut-soft | `#2C1417` | `#FDECEC` | control pill background | text on it 14.8 |
| caution | `#F2D08A` on `#2A2213`, icon `#F4BE5E`, border `#4A3B1C` | `#6E4A00` on `#FFF3DA` | scam warning | 10.6 / 7.2 |
| tint Sky | `#7CB4FF` | `#2763C9` | Office PC | 8.4 surface / 5.7 white |
| tint Iris | `#B39DFF` | `#6B4DD6` | Galaxy S24 | 7.8 / 5.7 |
| tint Sand | `#E3C37E` | `#876418` | Living room laptop | 10.6 / 5.4 |
| tint Rose | `#F49CC2` | `#B23F75` | iPad Air | 8.9 / 5.4 |
| tint tile | tint at 12% fill + tint at 35% border | tint at 8% + 30% | avatar tiles | the glyph is the tint itself (passes 3:1 for UI glyphs) |
| video stage | `#07090C` | `#07090C` | behind the streamed screen | stays dark in both themes |

Accent tweak options, all tested against `#14171E` with `#04221C` on fill: mint `#5CE1C6` 11.1, amber `#F2B85B` 10.1, sky `#8FB8FF` 8.9, iris `#C3A6FF` 8.7. Day pairs: `#007A64`, `#8A5A00`, `#2459C4`, `#5B3FD0` (all 5.3 or more on white). If amber is chosen, the caution colour should move to a hue further from it.

Shape: desktop cards 18, rows 14, buttons 10; phone cards 20–22, buttons 12–16; chips 999. Spacing 4/6/8/10/12/14/16/20/24/28. Hit targets are at least 36 desktop and 44 phone.

## Fonts (Google Fonts, SIL OFL 1.1)

- **Geist** 400/500/600: all UI. Display 30/600 (−0.8), title 20/600 (−0.3), section 17/600, item 15/600, body 14/400, caption 12–13, overline 12/600 uppercase +0.8.
- **Geist Mono** 400/500: codes (`28-604913` at 18–22/500, +1.5 tracking), fingerprint groups, latency, fps, sizes, timers (`12:41` at 30/500), Wi-Fi names. Never use it for sentences.
- Fallbacks: `Inter, system-ui` and `ui-monospace, Menlo`. Bundle the TTFs in both apps.

## Component notes

**egui (PC)**
- Everything here is solid fills, 1 px strokes, rounded rects and one linear gradient. The channel line is a 2 px rect with a 3-stop horizontal gradient (Sky to signal to Iris). Paint it as a mesh with vertex colours, or as three segments.
- Glow: draw the shape once more underneath with `Shadow { blur: 10–12, spread: 0, color: signal @ 45% }`. Only on live elements: online dot, channel line, leading packet, drop target. Turn it off in Day.
- Keyline: 16 bars from `fp.chars()`. For each column, draw one rect filled signal (the seam), then the top bar in the PC tint and the bottom bar in the phone tint. The seam is whatever stays visible. Corners: radius 0 on the seam side, 2 on the outer side.
- Split identity bar: `inset` frame, radius 14, 6 px padding. Left node (tile + name), a centre column that fills the remaining space (meter + mono text on top, channel underneath), and the right node mirrored. Keep the meter 5 bars × 3 px with heights 4–12, all signal at "Excellent". Drop to 3 bars in `text-muted` when the link degrades, with no glow.
- Drop target: a 2 px dashed signal stroke (egui `Shape::dashed_line` around the rounded rect), a `#07090C` overlay at 80%, and an inner glow from a large-blur inset shadow, or skip it.
- Streamed screen frame: 4 px `raised` bezel plus a 1 px border in the phone's tint at 35%.

**Compose (phone)**
- `MaterialTheme` with a custom `ColorScheme`: `primary` = paper and `onPrimary` = bg. Keep `signal` outside the scheme, in a `LocalMyDeskColors` CompositionLocal, so Material components can't pick it up by accident.
- Glow: `Modifier.shadow(elevation, shape, ambientColor = signal, spotColor = signal)` on API 28 and up, or `drawBehind` with a blurred circle. Fall back to no glow.
- Keyline: one `Canvas` drawing 16 `drawRect` calls per half. Share the height function with the PC through a small spec (6 + v·k, k = height/37.5) so both sides draw identical shapes.
- The control pill is a `TYPE_APPLICATION_OVERLAY` window with a 56 dp height and a 44 dp Stop button. It must stay legible over any app, so it carries its own `cut-soft` fill and border.
- The share sheet is a `ModalBottomSheet` with `containerColor = raised`. The device list uses a radio group, and offline devices are `enabled = false` with a dashed tile.

## Motion

Live motion is limited to the channel, so the rest of the UI stays still and can be used for hours.

- **Live link:** the channel line breathes slowly: glow opacity 35% to 55% over a 2.4 s sine cycle. The meter bars only animate when the quality level changes (150 ms height ease). The online dot does not pulse; it is steady and glowing.
- **Transfer:** packets travel along the channel from sender to receiver, roughly one new packet every 400 ms with a linear 900 ms crossing, and the trailing packets fade from 60% to 30%. Speed does not encode throughput; the percentage does. On completion, the last packet merges into the receiver's tile and the tile's border flashes the tint (200 ms) before settling. On cancel, packets fade where they are (150 ms).
- **Pairing handshake:** (1) After the scan, the phone's half slides up from 24 px below, its bars staggered 15 ms apart (≈ 400 ms total, ease-out). (2) The halves close the gap (180 ms, ease-in-out). (3) The seam lights: signal fills in from left to right (240 ms), and one soft glow pulse runs across the keyline. (4) The channel lines on both sides then draw outward towards the two device tiles (300 ms). If the fingerprints do not match, the halves stop 6 px apart, the seam stays dark, and the copy changes to an error. There is no shake.
- **In control:** when control starts, "You're in control" fades in under the phone name and the channel glow steps up once. Stop runs it in reverse: the channel drains from the middle outwards (250 ms), and both ends go back to their plain tints.
- Respect reduced motion: replace every movement with a 120 ms opacity change, and draw packets as a static row.

## Light theme

Day is fully specified in the table and shown on the Brand board: palette, buttons, a card, and a live dot in Day signal. `PhoneHome` renders it when the `dark` tweak is off. Day primary is an ink fill. Signal drops to `#007A64`, keeps its "live only" meaning, and never glows. Elevation comes from line plus shadow instead of lightness.

## Open questions

- Should the device tint be chosen automatically at pairing, as shown, or by the user from the four (later eight) tints?
- When both an iPad and a phone are live at once, does the PC show two stacked identity bars, or one bar with a device switcher?
- Is Geist acceptable, or does the founder prefer a face with more personality for the wordmark only?
