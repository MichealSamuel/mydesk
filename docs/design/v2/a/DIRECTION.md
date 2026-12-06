# Direction A: Precision Light

## The idea

MyDesk as a well-made instrument. The surface is light, quiet and exact: near-white canvas, hairline rules instead of heavy cards, a mono "spec label" (`01 — This PC`) heading each zone, and type that does the work of hierarchy. Against that calm there is exactly one saturated colour, **Signal Cobalt `#2B44EB`**, and it only appears where something is happening between two devices: the link, the primary action, progress. Everything else is ink and paper. Devices get the warmth: each paired device wears its own colour, so a screen full of grey UI still reads at a glance as "Office PC and Galaxy S24".

**Why cobalt.** It is as far from AnyDesk red and the v1 teal as a usable accent can be. It reads as "signal" and "electric" without being neon. White text on it scores 6.7:1, so it can carry buttons at any size. It also sits apart from every avatar hue (none are blue-violet), so "the link" never gets confused with "a device". Harbor, the one blue-ish avatar, is a green-leaning ocean blue and is never next to cobalt in a way that matters.

## Two devices talking: the link line

One motif carries the relationship everywhere. It is drawn like a dimension line on a technical drawing: **avatar, tick, line, tick, avatar**, with a mono readout sitting on the line (`7 ms · 60 fps`, `handshake · direct Wi-Fi`, `62%`).

| State | Line | Pulse | Where |
|---|---|---|---|
| Searching | 1 px dashed `line` grey; unpaired avatar is graphite with a dashed edge | none | Nearby (Pixel 8) |
| Pairing / pending | solid cobalt from the asking side up to the middle, grey hairline for the rest. The link is literally half-drawn until someone taps Allow | cobalt dot travels from the side that asked | PC pairing, phone Accept |
| Paired, idle | 1 px grey hairline | slow grey pulse | brand board; device lists can adopt it |
| In control | 2 px cobalt, arrowhead points at the controlled device | cobalt dot with soft halo travels toward the controlled device | PC session header, phone session card |
| Transferring | the line *fills* in cobalt from sender to receiver, so progress is the line itself; the file thumbnail rides the head | head = progress point | PC Files panel, phone Send sheet, recent transfers (finished = full line plus arrow) |

Supporting moves:
- **Identity colour is earned at pairing.** Unpaired devices are graphite with a dashed outline. During pairing the PC offers the free colours and says "Galaxy S24 will appear in Tangerine". From then on that colour is identical on both devices.
- **The streamed phone is framed in its own colour.** In the PC session the phone video has a 2 px Tangerine ring and a "Galaxy S24" tag, so you always know whose screen you are touching.
- **Control is always red, never cobalt.** Red `Stop` and the on-phone "Office PC is in control" bar are the only red in the system.

## Tokens

Contrast is WCAG 2.x, measured on the surface each pair actually appears on.

### Light (default)

| Token | Hex | Role | Contrast notes |
|---|---|---|---|
| canvas | `#FAFAFB` | window background | |
| surface | `#FFFFFF` | panels, cards, header | |
| sunk | `#F0F1F5` | inset readouts (fingerprint box), neutral icon tiles | |
| rule | `#E3E5EA` | hairlines, card borders | decorative only |
| rule-strong | `#C9CDD6` | secondary-button border, dashed add/offline edges | boundary only; button labels carry the meaning |
| line | `#8A90A4` | link line, ticks, unpaired dashed edge, switch track | 3.18 on surface, 3.05 on canvas (UI glyph ≥ 3) |
| ink | `#0D1020` | primary text, QR modules | 18.9 on surface |
| ink-2 | `#4A5068` | secondary text, icons | 7.96 surface, 7.05 sunk |
| ink-3 | `#646A80` | mono spec labels, timestamps | 5.36 surface, 5.14 canvas, 4.75 sunk, 4.73 cobalt-tint |
| cobalt | `#2B44EB` | primary buttons, link, progress, focus | white on it 6.71; as text 6.71 surface, 5.95 sunk |
| cobalt-tint | `#EEF0FE` | selected rows, pressed toggles, chips, action tiles | |
| cobalt-deep | `#1F31B8` | text and icons on cobalt-tint | 8.46 on tint, 9.59 on surface |
| online | `#14724A` text, `#13A05F` dot, `#E8F4EE` chip | online, done, delivered | text 5.94 surface, 5.26 chip; dot 3.38 |
| stop | `#C9302A` | Stop, in-control bar, Stop sharing | white on it 5.33; `#A32722` text on the white Stop chip 7.32 |
| caution | bg `#FFF4DB`, text `#5F4400`, icon `#6A4A00` | scam warning | 8.31 / 7.41 |
| stage | `#0E1120`, toolbar `#1A1E2E` | area behind streamed screen | icons `#E3E5EA` 13.1; drop outline `#8A9AFF` 7.28; device ring uses the dark avatar hue (Tangerine `#FB8A4C` 7.90) |

### Dark (same roles)

| Token | Hex | Contrast notes |
|---|---|---|
| canvas | `#0B0D14` | |
| surface | `#141722` | |
| sunk | `#1B1F2C` | |
| rule | `#262B3B` | decorative |
| line | `#8A90A4` | 5.62 on surface (same grey both themes) |
| ink | `#ECEEF5` | 15.4 on surface |
| ink-2 | `#A3A9BC` | 7.62 surface, 7.00 sunk |
| ink-3 | `#8C93A8` | 5.83 surface |
| cobalt | `#7E8FFF` | as text 6.18 on surface; button label `#0B0D14` on it 6.71 |
| cobalt-tint / deep | `#1E2445` / `#C7CEFF` | 9.83 |
| online | `#4CCB8A` | 8.69 |
| stop | fill `#C9302A` (white 5.33); text `#FF6B61` | 6.40 on surface |
| caution | bg `#2E2612`, text `#F2CF7E` | 9.99 |

### Device avatar palette

Tile = tint fill, silhouette = 1.5 px stroke in the hue. Six hues, tuned to similar perceived weight, none blue-violet (reserved for cobalt), none pure red (reserved for Stop).

| Name | Light hue / tint | Stroke on tint | Dark hue / tint | Stroke on tint |
|---|---|---|---|---|
| Tangerine | `#C2410C` / `#FFF1E8` | 4.69 | `#FB8A4C` / `#2A1D1A` | 6.86 |
| Plum | `#8E3BB0` / `#F6ECFA` | 5.38 | `#CF8BEB` / `#251B2E` | 6.70 |
| Harbor | `#0B6FA8` / `#E7F3FA` | 4.83 | `#5CB6E8` / `#14243A` | 6.93 |
| Moss | `#3F7D20` / `#EEF6E8` | 4.56 | `#8BC96A` / `#18261A` | 8.01 |
| Rose | `#C02660` / `#FCEAF1` | 4.93 | `#F07AA6` / `#2A1824` | 6.41 |
| Ochre | `#8A5A00` / `#FBF3E2` | 5.37 | `#E0B04A` / `#262113` | 8.00 |
| Unpaired | `#4A5068` on surface, 1.5 px dashed `line` edge | 7.96 | `#A3A9BC`, dashed `line` | 7.62 |

Mock assignments: Office PC = Plum, Galaxy S24 = Tangerine, iPad Air = Harbor, Living room laptop = Moss, Pixel 8 = unpaired.

## Fonts (Google Fonts, OFL)

- **Instrument Sans** (400–700, variable): all UI and display. A crisp grotesk with slightly condensed proportions that holds up at 13 px and looks engineered at 40 px with tight tracking.
- **JetBrains Mono** (400–600): codes, fingerprints, latency readouts, timestamps, and the uppercase spec labels. Unambiguous `0/O` and `1/l` matter for fingerprints.

| Style | Size / line | Weight | Tracking |
|---|---|---|---|
| Display | 40/44 | 600 | −0.03em |
| Title | 28/32 (phone 24/28) | 600 | −0.02em |
| Heading | 18/24 | 600 | −0.01em |
| Body | 15/22 | 400 | 0 |
| UI / list title | 14–16 | 600 | 0 |
| Caption | 13/18 | 400–500 | 0 |
| Spec label | mono 11/14, uppercase | 500 | +0.08em |
| Code | mono 22 (typed code), 20–24 (fingerprint readout) | 500 | +0.03–0.06em |

## Component notes

**Shared geometry.** Radii: buttons 10 (desktop) / 12–16 (phone), cards 16 / 20–22, avatar tiles at about 30% of their size (44 → 13, 88 → 26), chips 999. Spacing steps 4/6/8/10/12/14/16/20/24/28/36/44. Shadows are reserved for things that float (drag ghost, drop card, the in-control bar). Cards are flat with a 1 px `rule` border.

**egui (PC)**
- Everything is solid fills, 1 px strokes and rounded rects. No blur anywhere.
- *Avatar*: `rect_filled(tint, rounding)` plus the silhouette as a `PathShape` stroke (1.5 px at 24 px; scale stroke with size). The silhouettes are 4 path strings (phone, tablet, laptop, desktop) in the artboards' `P` object; convert them once to point lists.
- *Link line*: `line_segment` in `line` or cobalt; ticks are 1 × 11 px segments; the pulse is a filled circle (r 4–5) with a cobalt-tint ring (r +3), plus a 40–64 px trail built from about 8 segments fading alpha from 0 to 1 (no gradient shader needed). The readout is a mono label on a surface-coloured rounded rect that masks the line.
- *Pending line*: draw cobalt from 0 to 50%, `line` grey from 50% to 100%.
- *Transfer progress*: same primitive with cobalt from 0 to p and grey from p to 1; the head dot sits at p.
- *QR*: draw modules as `rect_filled` on a 25 × 25 grid; the four crop marks are 2 px cobalt L-paths 20 px long, 18 px outside the code.
- *Drop target*: dashed rounded outline (`Shape::dashed_line` along the rounded rect, `#8A9AFF` 2 px) + `rgba(43,68,235,0.16)` overlay + a white card.
- Nav tabs use a 2 px cobalt underline, not a pill.

**Compose (phone)**
- Build `DeviceAvatar(device, size)` once: `Box(Modifier.size().background(tint, RoundedCornerShape(size*0.3)))` with an `ImageVector` silhouette tinted in the hue. Unpaired: `Modifier.dashedBorder(1.5.dp, line)`.
- `LinkLine(from, to, state, progress)` as a `Canvas`: `drawLine` for the line and ticks, `drawCircle` for the head and halo, `Brush.horizontalGradient` for the trail.
- In-control indicator: a `TYPE_APPLICATION_OVERLAY` window, height 52 dp, `stop` fill, white text, white "Stop" chip with `#A32722` label. It is never translucent.
- Accept screen: the checkboxes sit in 44 dp touch targets; See screen is shown checked and locked (ink-3 fill, lock glyph).
- Share sheet: `ModalBottomSheet`, 28 dp top radius. Offline devices stay listed but are disabled, with the avatar shown as a dashed outline in its own hue.
- Min touch target 44 dp; primary buttons 54–56 dp.

## Motion

Calm by default: everything is 120–180 ms ease-out except the link, which is the only thing allowed to move continuously.

- **Live link (in control).** One cobalt pulse travels from controller to controlled every 1.6 s (900 ms travel, ease-in-out, then rest). Optional: tie the period to latency (faster when RTT drops). When frames stop for more than 1 s the pulse halts and the line turns `line` grey, so you can see a stall before the video freezes.
- **Idle paired link.** A grey pulse every 4 s; nothing else moves on home screens.
- **Pairing.** (1) When the phone scans, the Galaxy S24 tile fades in from the right with a dashed edge (200 ms). (2) The handshake pulse runs right to left continuously (about 1.1 s per pass, ease-out). The PC side of the line is already cobalt and the phone side stays grey. (3) On Allow, the grey half is drawn in cobalt from the centre outward (240 ms), the dashed edge on the phone tile becomes solid and fills with its chosen colour (180 ms), and one final pulse runs the full length. Then the screen hands over to the session. (4) Cancel or Deny retracts the cobalt half back to the PC (200 ms) and the phone tile fades to graphite.
- **Transfer.** The line fills from sender to receiver with the progress, and the file thumbnail rides the head. On completion the receiver avatar does a single 1.0 → 1.06 → 1.0 scale (160 ms) and gets a count badge. Then the line relaxes back to a hairline over 400 ms.
- **Drag over phone video.** The outline and overlay fade in in 120 ms; the drop card rises 4 px.
- **Reduced motion.** Pulses become a static dot at the line's midpoint. Progress still fills, without the travelling head.

## Files

- `project/Brand.dc.html`: logo, light and dark palette, type scale, controls, avatar system, link-line states.
- `project/PcHome.dc.html`, `PcPairing.dc.html` (animated handshake pulse; the colour swatches are clickable), `PcSession.dc.html`.
- `project/PhoneHome.dc.html`, `PhoneAccept.dc.html`, `PhoneControlled.dc.html`, `PhoneSend.dc.html` (interactive: Cancel returns to the Send step, Send shows the in-flight state).
- Every artboard exposes one `accent` tweak. Its tint and deep tones are derived in `renderVals()`. The artboards are drawn in light; dark tokens are specified above and shown on the brand board.
