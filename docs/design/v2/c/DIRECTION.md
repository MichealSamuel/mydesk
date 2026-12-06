# Direction C: Warm Tactile ("Side by Side")

Artboards: `project/*.dc.html`, laid out in `project/canvas.json`.

## The idea

MyDesk should feel like a well-made object on a desk, not a settings panel. The grounds are warm paper and sand instead of cold grey. The components are chunky and physical: every button and card sits on a solid 3 to 4 px "lip" and presses down onto it. The type is a confident, slightly rounded display face over a clean text face. Colour isn't spread around as decoration. It belongs to **devices**: each paired device owns one bold colour block and a simple geometric avatar, and the brand keeps a single ultramarine for *your* actions. The result is friendly but grown-up, calm enough to sit in for hours, and recognisable from across the room.

## Two devices talking

Every screen is composed as a **pair**: this device's block and that device's block, like two people across a table.

- **Identity.** A device gets its colour and avatar the moment it pairs, assigned in palette order. Office PC is Persimmon with a half-sun, Galaxy S24 is Sea with a circle, iPad Air is Plum with a diamond, and the living room laptop is Ochre with a triangle. Moss and Berry are next. The colour follows the device everywhere: its card, its streamed screen's bezel, its rows in transfer lists, its tab on incoming files.
- **Presence is fill.** Online means a full colour block. Offline means the block fades to its tint. Not paired means a dashed outline with no colour yet. You can read the state without reading any text.
- **The link (the bridge).** A stub reaches out from each block. *Meeting:* the stubs stop short, with the fingerprint "=" badge between them (PC pairing). *Live:* the stubs fuse into one ultramarine bar with white beads that flow toward the controlled device (session header, phone session card). *Transfer:* the bar becomes a track, and a file card leaves the sender's colour and lands in the receiver's (Files panel, Send sheet).
- **Pairing.** On the PC, the QR sits inside a dashed "empty seat" under Office PC's block. When the phone scans it, the Galaxy S24 block slides in from the right (ghost trails show its path) and stops one bridge-width away, with the same fingerprint shown on both blocks. On Allow, the blocks snap together.
- **Control.** The session header always reads as a sentence: Office PC block, live bridge, Galaxy S24 block, then "Controlling Galaxy S24". The streamed phone sits in a Sea bezel, so the screen you are touching is visibly *that* device's. A pill on the stage repeats "Office PC is controlling Galaxy S24".
- **Transfers.** A file dragged out of the PC is a Persimmon card (from Office PC). When it is over the phone, the whole screen floods Sea: "Drop to send to Galaxy S24". On the phone, the incoming file wears a Persimmon "From Office PC" tab.

## Why ultramarine for the brand accent

- **It isn't red.** It stays well away from AnyDesk's red and from our own danger red. Stop must remain unambiguous, and red-ish brands blur that.
- **It is the complement of the warm grounds.** On sand and paper, blue reads crisp and trustworthy, which suits a security-sensitive product, without going cold.
- **It frees the warm hues for devices.** Persimmon, Ochre and Berry can be device identities without competing with the brand. A green accent would have collided with "online", and a coral accent with the device palette and Stop.
- **One meaning.** Ultramarine always means "your action" (primary buttons, switches, the live link), never a device.

The `accent` tweak offers ultramarine, cobalt, indigo and deep teal. Lip, soft and ink shades are derived from it in `renderVals()`.

## Tokens

### Light

| Token | Hex | Role | Contrast notes |
| --- | --- | --- | --- |
| sand (bg) | `#F3EEE6` | window ground | ink 14.3:1, walnut 5.25:1 |
| paper (surface) | `#FFFCF7` | cards, panels, sheets | ink 16.2:1, walnut 5.9:1 |
| oat (inset) | `#EBE4D8` | inset boxes, segmented-control track, neutral chips | walnut 4.8:1 |
| linen (border) | `#E2D9CB` | card borders, card lips, progress track | decorative |
| stone (border-strong) | `#CFC4B3` | secondary button border and lip | decorative (buttons are labelled) |
| dashed | `#8F8374` | "empty seat" and unpaired outlines | 3.2:1 on sand, 3.6:1 on paper (UI) |
| espresso (ink) | `#221E1A` | primary text, icons | see above |
| walnut (ink-muted) | `#6A6157` | secondary text | 4.8 to 5.9:1 on all light grounds |
| ultramarine (accent) | `#3442C6` | primary buttons, switches, live link | white on it 7.7:1; as text on paper 7.5:1 |
| accent-lip | `#232E95` (accent × 32% black) | primary button lip | |
| accent-soft / accent-ink | `#E6E8FA` / `#1F2A8A` | selected chips, active toggles | 9.8:1 |
| fern (success) | `#2E7D4F`, text `#1E5E39` on `#E3F1E7` | online, done | 6.6:1 |
| brick (danger) | `#B3261E`, lip `#7E1A15`, soft `#FBE4E1` / `#8C1D17` | Stop, in-control pill | white on brick 6.5:1 |
| honey (warning) | bg `#FBEFD3`, text `#6B4A00` | scam warning, caution chips | 7.1:1 |
| cocoa (stage) | `#2A2521` | area behind the streamed screen | cream 13:1, fawn 6.6:1 |

### Dark (same roles)

| Token | Hex | Contrast notes |
| --- | --- | --- |
| night (bg) | `#1A1714` | cream 15.3:1, fawn 7.8:1 |
| hearth (surface) | `#24201C` | cream 13.9:1, fawn 7.1:1 |
| ember (inset) | `#2E2924` | cream 12.4:1, fawn 6.3:1 |
| seam (border) | `#3A342D` | decorative; card lip `#0F0D0B` |
| cream (ink) | `#F3EDE4` | |
| fawn (ink-muted) | `#B5AA9C` | |
| iris (accent) | `#8D98FF` | text on hearth 6.2:1; button label espresso `#221E1A` on iris 6.4:1 |
| mint (success) | `#5DC48A` | 7.5:1 on hearth |
| coral (danger) | `#F0766B` | 5.8:1 on hearth; label night on coral 6.4:1 |
| amber (warning) | bg `#3A2E12`, text `#F2D08A` | 9.0:1 |

### Device palette (identity, not decoration)

| Name | Block (light and dark) | Lip | Tint (offline) | Ink on tint | Glyph text on dark surfaces | White on block |
| --- | --- | --- | --- | --- | --- | --- |
| Persimmon | `#AD4217` | `#7F3010` | `#FBE3D6` | `#8A3212` (6.7:1) | `#E58A5F` (6.3:1) | 5.9:1 |
| Sea | `#0B6B5F` | `#084F46` | `#D5EEE8` | `#08544B` (7.2:1) | `#3FB3A2` (6.3:1) | 6.4:1 |
| Plum | `#7A3F8F` | `#5A2D6A` | `#EEDFF2` | `#5E2E70` (7.8:1) | `#C48AD9` (6.2:1) | 7.2:1 |
| Ochre | `#8A5A00` | `#664200` | `#F7E7C4` | `#6B4500` (6.9:1) | `#D9A441` (7.2:1) | 5.9:1 |
| Moss | `#4D6A1C` | `#384E14` | `#E4EDD2` | `#3A5115` | `#9BBF5E` (7.7:1) | 6.2:1 |
| Berry | `#A3305C` | `#792343` | `#F8DDE6` | `#7E2447` | `#E57FA5` (6.1:1) | 6.7:1 |

Rules:
- Text on a block is white (primary) or the block's tint (secondary). Persimmon tint on Persimmon is 4.8:1, Sea tint on Sea is 5.25:1. Never use translucent white for text on a block: it drops below 4.5:1.
- Avatar tiles inside a block use the lip colour.
- In dark mode, blocks keep their deep fill (white text still passes) and the lip becomes `#0F0D0B`. Blocks against night are about 3:1, so they read as shapes. Device names always sit inside them.
- Colours are told apart by lightness as well as hue, and always paired with a distinct glyph shape, so colour-blind users still get a unique avatar.

## Type

All three faces are Google Fonts under the OFL. Bundle the TTFs in both apps.

- **Rubik** 500/600 for display and titles (34 to 40 hero, 26 to 28 device names, 17 to 20 section titles; tracking −0.3 to −0.8 px). Its softened corners give the "rounded, confident" voice without going childish.
- **Figtree** 400 to 700 for UI and body (15 body, 14 to 16 labels at 700, 13 captions, 12 uppercase overlines at 0.8 px tracking).
- **JetBrains Mono** 500/600 for codes and fingerprints (13 to 20). Its zero and O are unambiguous, which matters for fingerprint comparison.

Fallbacks: system-ui and ui-monospace.

## Components

### Shared geometry

- Radii: blocks and cards 24 to 28 (PC) and 22 to 28 (phone); buttons 13 to 16 (PC) and 15 to 20 (phone); avatar tiles about 0.32 × size; chips 999.
- Spacing: 4, 8, 12, 16, 20, 24, 28.
- Lip: primary 3 to 4 px in accent-lip; secondary 3 px in stone; cards 3 to 4 px in linen; device blocks 4 to 6 px in the device lip. A lip is a **solid offset rect, not a blur**.
- Hit targets: at least 44 px on PC, 48 to 56 px for main actions on phone.

### egui (PC)

- **Tactile button.** Paint `rect_filled(r.translate(0, lip), radius, lip_color)`, then `rect_filled(r.translate(0, press_y), radius, fill)`. `press_y` animates 0 → 3 px on press (`ctx.animate_value_with_time`, 0.09 s in, 0.16 s out) and the fill darkens 8%. On hover, lift 1 px. No blur or shadow tessellation is needed.
- **Device block.** `Frame` with the device fill and rounding 24 to 32, plus a lip rect behind it. The avatar is a rounded rect with an epaint shape: half-disc as a `PathShape` arc, circle, diamond as a rotated rect polygon, rounded triangle, pill, clover as 4 circles.
- **Bridge.** A plain rect between two blocks. Live beads are 2 to 3 circles whose x is `(t * speed + i / n).fract()`. Request a repaint only while a session is live (about 30 Hz is enough for beads).
- **Dashed seat and unpaired outline.** `Shape::dashed_line` along a rounded-rect path, or 4 straight dashed edges plus quarter arcs. dash 6, gap 5, 2 px.
- **QR.** A 25 × 25 module grid of `rect_filled` cells with 2 px corner rounding and a 16 px white quiet zone.
- **Drop overlay.** While an external drag hovers the stream (`ctx.input(|i| i.raw.hovered_files)`), fill the stream rect with the device colour at 100%, draw a white dashed inset border, then the icon tile and labels. Don't blur.
- **Stage.** Solid cocoa. The phone bezel is the device colour, 10 px wide, rounding 44.

### Jetpack Compose (phone)

- **Tactile button.** A `Box` with a lip `Box` offset `y = 4.dp`, and the face offset by `animateDpAsState(if (pressed) 3.dp else 0.dp)` driven by `MutableInteractionSource.collectIsPressedAsState()`. Use `RoundedCornerShape(18.dp)`. Add haptics (`HapticFeedbackType.TextHandleMove`) on press and a `LongPress` tick when the blocks snap.
- **Device identity.** `data class DeviceIdentity(val name: String, val swatch: Swatch, val glyph: Glyph)`. Swatch carries block, lip, tint, tintInk and onDark. Render glyphs in a `Canvas`.
- **In-control indicator.** A `TYPE_APPLICATION_OVERLAY` pill: brick fill, the controller's avatar with a 2.5 dp white ring, and a white Stop. Always on top. Never theme it with device colours alone: red means "someone else is driving".
- **Share sheet.** `ModalBottomSheet` with a 32 dp top radius. The device list is a radio group. The selected device turns into its full colour block, offline devices are dashed and disabled. After Send, the button stays pressed ("Sending to Office PC") and the travel card appears under it.
- **Switches.** Material3 `Switch` recoloured: track accent when on, white thumb, walnut outline when off.

## Motion

Use these motions sparingly and keep each purposeful. Everything respects reduce-motion: fall back to cross-fades and no beads.

- **Pairing (meet → snap).** On QR scan, the phone block slides in from the right over 420 ms (ease-out-back, 1.06 overshoot). Two ghost outlines trail it and fade by 300 ms. The stubs extend to their meeting length. On Allow, the gap closes in 220 ms, the stubs fuse into the ultramarine bridge, and both blocks dip 3 px onto their lips together, like a pressed button: a 90 ms dip and a 160 ms return. The "Paired" step chip fills green. On Deny or Cancel, the phone block slides back out and fades.
- **Live link.** The beads move along the bridge toward the controlled device at a calm, constant pace (about one bead per 1.2 s). On high latency (over 60 ms) they slow and the quality line turns honey. If the link drops, the bar splits back into stubs.
- **Transfer.** The file card lifts off the sender block (scale 1.0 → 1.04, tilt 6°, lip grows to 5 px), rides the track in the sender's colour, and on completion drops into the receiver block with a 3 px dip. The track fill behind it is the true progress. Multiple files fan out and travel staggered by 80 ms.
- **Drop target.** When a drag enters the phone stream, the device-colour overlay fades in over 120 ms and the dashed border marches slowly (1 px every 60 ms).
- **Press.** Every tappable surface dips onto its lip (90 ms in, 160 ms out). That one consistent physical response is what makes the app feel tactile.

## Open questions

- With more than 6 paired devices, colours repeat. I propose that glyph and colour cycle independently (6 × 6 = 36 unique pairs).
- Should users be able to pick their device's colour after pairing?
- Phone-to-phone or PC-to-PC pairs: the composition holds, but the session layout needs a desktop-stream variant.
