# MyDesk v2 design system: three themes

**Decided by the founder:**
- **Precision Light** is the light theme (direction A, `v2/a`).
- **Night Studio** is the dark theme (direction B, `v2/b`).
- **Warm Tactile** is an extra theme (direction C, `v2/c`).

This file supersedes `docs/design/SPEC.md` (v1). The full rationale, motion and contrast notes for each theme are in `v2/<a|b|c>/DIRECTION.md`. The artboards in `v2/<a|b|c>/*.dc.html` are HTML with inline styles: read exact sizes, copy and geometry from them.

Canvas: https://claude.ai/artifact/7LYd1sWS4ZH4M9dZCGQTrd

## 1. How the three themes fit together

- **One app structure, three skins.** Every screen has the same information, order and behaviour in every theme.
  - Use **direction A's artboards as the canonical layout** for every screen.
  - A theme changes tokens, fonts, shape (radii, borders, lips, shadows), the primary-button style, and three "signature" renderers:
    1. the **link** between two devices;
    2. the **device avatar**;
    3. the **pairing hero**.
- **Theme setting** (Settings → Appearance), stored per device:
  - **Automatic** (default): Precision Light when the OS is light, Night Studio when the OS is dark.
  - **Precision Light**, **Night Studio**, **Warm Tactile**: fixed.
  - Warm Tactile ships its light palette only in v2. Its dark palette is specified in `v2/c/DIRECTION.md` for later.
- Structure the code so a theme is data plus three renderer functions, not `if theme == …` scattered through screens.

## 2. Device identity colour (all themes)

- Every device owns a **colour slot 0–5**. It is picked automatically at first launch (random) and saved. The user can change it in Settings → "This device's colour", where 6 swatches are shown in the current theme's hues.
- The core announces the slot in `Hello.color` (protocol v2). Peers store it as `TrustedDevice.color`, so **a device looks the same colour on every screen, in every theme**. Two devices may share a slot; the name and avatar still tell them apart.
- **Unpaired devices** have no colour: dashed outline, neutral glyph.
- Each theme maps the slots to its own hues:

| Slot | Precision Light (A): hue / tint | Night Studio (B): tint (glyph), tile = tint 12% + border 35% | Warm Tactile (C): block / lip / tint, glyph |
| --- | --- | --- | --- |
| 0 | Tangerine `#C2410C` / `#FFF1E8` | Sky `#7CB4FF` | Persimmon `#AD4217` / `#7F3010` / `#FBE3D6`, half-sun |
| 1 | Plum `#8E3BB0` / `#F6ECFA` | Iris `#B39DFF` | Sea `#0B6B5F` / `#084F46` / `#D5EEE8`, circle |
| 2 | Harbor `#0B6FA8` / `#E7F3FA` | Sand `#E3C37E` | Plum `#7A3F8F` / `#5A2D6A` / `#EEDFF2`, diamond |
| 3 | Moss `#3F7D20` / `#EEF6E8` | Rose `#F49CC2` | Ochre `#8A5A00` / `#664200` / `#F7E7C4`, triangle |
| 4 | Rose `#C02660` / `#FCEAF1` | Coral `#FF9E7A` | Moss `#4D6A1C` / `#384E14` / `#E4EDD2`, square |
| 5 | Ochre `#8A5A00` / `#FBF3E2` | Lime `#B8D86B` | Berry `#A3305C` / `#792343` / `#F8DDE6`, hexagon |

B's Coral and Lime are additions; verify each is at least 3:1 against `#14171E` and adjust lightness if not.

- **Avatar renderer:**
  - **A:** rounded tile (radius = 30% of size) in the tint, with a 1.5 px device-type silhouette (phone, tablet, laptop or desktop) stroked in the hue.
  - **B:** tile filled with the tint at 12% and bordered with the tint at 35%; the silhouette stroked in the tint.
  - **C:** solid block in the block colour with a 3 px lip; the slot glyph in white.
  - Offline: A and B dim to 50% opacity; C uses its tint fill.
- The device's colour also frames its **streamed screen** on PC (a 2 px ring, or the bezel in C) and tags its rows in transfer lists.

## 3. Role tokens

Every screen uses these roles only. The columns are A Light, B Night and C Light.

| Role | Precision Light | Night Studio | Warm Tactile |
| --- | --- | --- | --- |
| bg (window) | `#FAFAFB` | `#0B0D12` | `#F3EEE6` |
| surface (cards, panels) | `#FFFFFF` | `#14171E` | `#FFFCF7` |
| raised (rows, toolbars, sheets) | `#FFFFFF` | `#1C2029` | `#FFFCF7` |
| sunk (inset readouts, code box) | `#F0F1F5` | `#0F1217` | `#EBE4D8` |
| rule (hairline) | `#E3E5EA` | `#272C37` | `#E2D9CB` |
| rule-strong (secondary button border) | `#C9CDD6` | `#383E4B` | `#CFC4B3` |
| control-line (dashed, switch off, link idle) | `#8A90A4` | `#6E7686` | `#8F8374` |
| ink | `#0D1020` | `#ECEEF3` | `#221E1A` |
| ink-2 (secondary text, icons) | `#4A5068` | `#A6AEBD` | `#6A6157` |
| ink-3 (captions, mono metadata) | `#646A80` | `#8A92A2` | `#6A6157` |
| accent (your actions, link) | cobalt `#2B44EB` | signal mint `#5CE1C6` (*live only*, never a large fill) | ultramarine `#3442C6` |
| accent-tint / accent-ink | `#EEF0FE` / `#1F31B8` | `#11302B` / `#5CE1C6` | `#E6E8FA` / `#1F2A8A` |
| primary button (fill / text) | `#2B44EB` / `#FFFFFF` | paper `#ECEEF3` / `#0B0D12` | `#3442C6` / `#FFFFFF`, lip `#232E95` |
| online (dot / text) | `#13A05F` / `#14724A` | `#5CE1C6` / `#5CE1C6` | `#2E7D4F` / `#1E5E39` |
| stop (fill / text on fill / text on surface) | `#C9302A` / `#FFFFFF` / `#C9302A` | `#C9333B` / `#FFFFFF` / `#FF6B6B` | `#B3261E` / `#FFFFFF` / `#B3261E`, lip `#7E1A15` |
| caution (bg / text) | `#FFF4DB` / `#5F4400` | `#2A2213` / `#F2D08A` | `#FBEFD3` / `#6B4A00` |
| stage (behind streamed screen) | `#0E1120` | `#07090C` | `#2A2521` |

**Rules for all themes:**
- **Red means control,** and only control: Stop, Stop sharing, and the on-phone "is in control" bar.
- **The accent means your actions and the link.** In Night Studio the primary button is paper-coloured and mint is reserved for live states.

## 4. Type and shape

| | Precision Light | Night Studio | Warm Tactile |
| --- | --- | --- | --- |
| UI font | Instrument Sans 400–700 | Geist 400–600 | Figtree 400–700 (body), Rubik 500/600 (display and titles) |
| Mono (codes, fingerprints, latency) | JetBrains Mono 400–600 | Geist Mono 400/500 | JetBrains Mono 500/600 |
| Card radius (desktop / phone) | 16 / 20 | 18 / 20–22 | 20 / 24, with a 3–4 px solid lip |
| Button radius (desktop / phone) | 10 / 12–16 | 10 / 12–16 | 12 / 16, presses 2 px into its lip |
| Elevation | flat, 1 px rule borders; shadow only on floating things | lighter surfaces sit higher; soft accent glow only on live elements | lips instead of shadows |
| Section label | mono 11 uppercase +0.08em, e.g. `01 — This PC` | 12/600 uppercase +0.8 | 12 uppercase +0.8 Figtree |

All fonts are Google Fonts under the OFL. Bundle the TTFs. Type scales are in each DIRECTION.md.

## 5. Signature renderers

Each renderer has the same API and these states: `Searching`, `Pending` (asking, waiting for Allow), `Idle` (paired, not in session), `Live { controller, controlled, rtt_ms, fps }`, and `Transfer { from, to, progress 0..1 }`.

| State | A: link line | B: live channel | C: bridge |
| --- | --- | --- | --- |
| Searching | 1 px dashed control-line | dashed control-line, no meter | the two stubs, far apart |
| Pending | cobalt from the asker to the midpoint, grey after it; a cobalt dot travels from the asker | the fingerprint keyline: two bar halves (PC in its tint hanging down, phone rising), seam grey | the stubs stop short, with the fingerprint "=" badge between them |
| Idle | 1 px grey hairline, slow grey pulse every 4 s | thin line from tint to tint | thin linen bar |
| Live | 2 px cobalt with an arrowhead toward the controlled device; the pulse travels every 1.6 s; mono readout `7 ms · 60 fps` on the line | split identity bar: PC tint, then mint, then phone tint; 5-bar signal meter plus mono readout; "in control" in mint | the stubs fuse into one ultramarine bar with white beads flowing toward the controlled device |
| Transfer(p) | the line fills cobalt from sender to receiver up to p, with the thumbnail on the head | the track between the tints; the travelled part is mint, with a bright head packet and fading trail packets | the track; a file card in the sender's colour slides toward the receiver's block |
| Stall (no frames for 1 s) | the line turns grey and the pulse stops | mint goes to control-line and the meter shows 0 bars | the beads stop and the bar desaturates |

**Pairing hero (PC pairing screen and phone Accept screen):**
- **A:** the two avatars, half-drawn link, fingerprint readout, and an optional colour picker.
- **B:** the fingerprint keyline lock-in, with the mono code below.
- **C:** the two blocks, one bridge-width apart, then snapping together on Allow.

**Reduced motion:** pulses, packets and beads become static marks; progress still fills.

## 6. Screens (canonical layouts: `v2/a/*.dc.html`)

- **PC Home:** "01 — This PC" identity with the QR (2 px accent crop marks in A), typed code and fingerprint; Nearby; Your devices; Recent transfers.
- **PC Pairing:** shown the moment a phone scans; its own screen, replacing v1's modal.
- **PC Session:** header with the link renderer; stage with the streamed phone in its colour ring or bezel; phone nav bar; drag-over overlay ("Drop to send to <device>"); Files panel with transfers on the link renderer.
- **Phone Home, Phone Accept, Phone Controlled, Phone Send** (Android share sheet, `ModalBottomSheet`).

Gesture mode stays "coming soon" in v2.

## 7. Engineering notes

- **egui:** solid fills, strokes, rounded rects and dashed lines only; no blur.
  - A's trail and B's packet trail are about 8 segments with alpha going from 0 to 1.
  - B's glow is a 2–3 ring alpha halo.
  - C's lip is a second rect offset 3 px down, and the press state moves the face down 2 px.
  - Animate with `ctx.request_repaint_after` only while something is live. Idle screens must not repaint continuously.
- **Compose:** one `MyDeskTheme(theme)` providing a `MyDeskTokens` CompositionLocal, plus `DeviceAvatar`, `LinkRenderer` and `PairingHero` composables that switch on the theme.
