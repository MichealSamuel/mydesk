package app.mydesk.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.LinearOutSlowInEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Fill
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import app.mydesk.ThemeId
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.min

/*
 * The three signature renderers of docs/design/v2/THEMES.md §2 and §5:
 * DeviceAvatar, LinkRenderer and PairingHero. They are the only composables
 * that switch on the theme; everything is drawn with Canvas from solid fills,
 * strokes and rounded rects. With reduced motion, pulses, packets and beads
 * become static marks and progress still fills.
 */

enum class DeviceKind { Phone, Tablet, Laptop, Desktop }

/** A device as the renderers draw it. [color] is its slot (0..5), or null when unpaired. */
@Immutable
data class DeviceIdentity(
    val name: String,
    val color: Int?,
    val kind: DeviceKind,
    val online: Boolean = true,
)

/** Which end of a link something travels toward. */
enum class LinkEnd { Start, End }

sealed interface LinkState {
    data object Searching : LinkState

    /** Asking, waiting for Allow (the start device asked). */
    data object Pending : LinkState

    /** Paired, not in a session. */
    data object Idle : LinkState

    /** In a session; [toward] is the controlled (or viewed) device. */
    data class Live(val rttMs: Int?, val fps: Int?, val toward: LinkEnd, val controlling: Boolean) : LinkState

    /** A file in flight toward [toward]; [progress] is 0..1. */
    data class Transfer(val progress: Float, val toward: LinkEnd, val label: String? = null) : LinkState

    /** No frames for a second. */
    data object Stall : LinkState
}

private const val STATIC = -1f

/** 0..1 looping phase, or [STATIC] when not running or when motion is reduced. Read it in draw. */
@Composable
private fun rememberPhase(periodMs: Int, running: Boolean): State<Float> {
    val animate = running && !LocalReducedMotion.current
    return if (animate) {
        val transition = rememberInfiniteTransition(label = "link")
        transition.animateFloat(
            initialValue = 0f,
            targetValue = 1f,
            animationSpec = infiniteRepeatable(tween(periodMs, easing = LinearEasing)),
            label = "phase",
        )
    } else {
        remember { mutableFloatStateOf(STATIC) }
    }
}

private fun kindPath(kind: DeviceKind): String = when (kind) {
    DeviceKind.Phone -> Silhouettes.PHONE
    DeviceKind.Tablet -> Silhouettes.TABLET
    DeviceKind.Laptop -> Silhouettes.LAPTOP
    DeviceKind.Desktop -> Silhouettes.DESKTOP
}

internal fun glyphPath(g: Glyph): String = when (g) {
    Glyph.HalfSun -> "M4 16.5a8 8 0 0 1 16 0Z"
    Glyph.Circle -> "M19 12a7 7 0 1 1-14 0a7 7 0 1 1 14 0Z"
    Glyph.Diamond -> "M12 5.2l6.8 6.8-6.8 6.8-6.8-6.8Z"
    Glyph.Triangle -> "M12 5.5 19 18H5Z"
    Glyph.Square -> "M7 7h10v10H7Z"
    Glyph.Hexagon -> "M12 4.5l6.5 3.75v7.5L12 19.5l-6.5-3.75v-7.5Z"
}

@Composable
private fun rememberPath(d: String): Path = remember(d) { PathParser().parsePathString(d).toPath() }

/** Draws a 24-unit [path] centred in a square of [box] px at the current origin. */
private fun DrawScope.drawUnits(path: Path, color: Color, box: Float, iconPx: Float, strokeUnits: Float?) {
    val s = iconPx / 24f
    val inset = (box - iconPx) / 2f
    translate(inset, inset) {
        scale(s, s, pivot = Offset.Zero) {
            if (strokeUnits == null) {
                drawPath(path, color, style = Fill)
                // Round the corners of diamond, triangle and hexagon like the artboards.
                drawPath(path, color, style = Stroke(width = 2f, join = StrokeJoin.Round))
            } else {
                drawPath(path, color, style = Stroke(width = strokeUnits, cap = StrokeCap.Round, join = StrokeJoin.Round))
            }
        }
    }
}

private fun DrawScope.dashedRoundRect(color: Color, radius: Float, width: Float, topLeft: Offset = Offset.Zero, sz: Size = size) {
    val h = width / 2f
    drawRoundRect(
        color = color,
        topLeft = Offset(topLeft.x + h, topLeft.y + h),
        size = Size(sz.width - width, sz.height - width),
        cornerRadius = CornerRadius(radius),
        style = Stroke(width = width, pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 3.dp.toPx()), 0f)),
    )
}

// ---- DeviceAvatar ------------------------------------------------------------------

/**
 * The device's avatar in the current skin (THEMES.md §2):
 * Precision Light: tint tile with the silhouette stroked in the hue.
 * Night Studio: tint at 12% fill and 35% border, silhouette in the tint.
 * Warm Tactile: solid block with a 3 dp lip and the slot glyph in white.
 * Offline: A and B dim to 50%, C uses its tint fill. Unpaired: dashed outline, neutral glyph.
 */
@Composable
fun DeviceAvatar(device: DeviceIdentity, side: Dp, modifier: Modifier = Modifier) {
    val t = MyDeskTheme.tokens
    val sw = device.color?.let { t.swatch(it) }
    val silhouette = rememberPath(kindPath(device.kind))
    val glyph = rememberPath(glyphPath(sw?.glyph ?: Glyph.Circle))
    val warmLip = if (t.id == ThemeId.Warm && sw != null && device.online) 3.dp else 0.dp
    val dim = sw != null && !device.online && t.id != ThemeId.Warm
    Canvas(
        modifier
            .size(width = side, height = side + warmLip)
            .alpha(if (dim) 0.5f else 1f),
    ) {
        val box = side.toPx()
        val r = box * t.shapes.tileFraction
        val faceSize = Size(box, box)
        when (t.id) {
            ThemeId.Precision -> if (sw == null) {
                drawRoundRect(t.surface, size = faceSize, cornerRadius = CornerRadius(r))
                dashedRoundRect(t.controlLine, r, 1.5.dp.toPx(), sz = faceSize)
                drawUnits(silhouette, t.ink2, box, box * 0.55f, 1.5f)
            } else {
                drawRoundRect(sw.tint, size = faceSize, cornerRadius = CornerRadius(r))
                drawUnits(silhouette, sw.hue, box, box * 0.55f, if (box > 56.dp.toPx()) 1.4f else 1.5f)
            }
            ThemeId.Night -> if (sw == null) {
                dashedRoundRect(t.controlLine, r, 1.dp.toPx(), sz = faceSize)
                drawUnits(silhouette, t.controlLine, box, box * 0.48f, 1.8f)
            } else {
                drawRoundRect(sw.tint, size = faceSize, cornerRadius = CornerRadius(r))
                val bw = 1.dp.toPx()
                drawRoundRect(
                    sw.lip,
                    topLeft = Offset(bw / 2, bw / 2),
                    size = Size(box - bw, box - bw),
                    cornerRadius = CornerRadius(r),
                    style = Stroke(bw),
                )
                drawUnits(silhouette, sw.hue, box, box * 0.48f, 1.8f)
            }
            ThemeId.Warm -> when {
                sw == null -> {
                    dashedRoundRect(t.controlLine, r, 1.5.dp.toPx(), sz = faceSize)
                    drawUnits(glyph, t.controlLine, box, box * 0.5f, 2f)
                }
                device.online -> {
                    drawRoundRect(sw.lip, topLeft = Offset(0f, warmLip.toPx()), size = faceSize, cornerRadius = CornerRadius(r))
                    drawRoundRect(sw.hue, size = faceSize, cornerRadius = CornerRadius(r))
                    drawUnits(glyph, Color.White, box, box * 0.55f, null)
                }
                else -> {
                    drawRoundRect(sw.tint, size = faceSize, cornerRadius = CornerRadius(r))
                    drawUnits(glyph, sw.hue, box, box * 0.5f, null)
                }
            }
        }
    }
}

/** Warm Tactile device block: the device colour with its lip, glyph tile and (optionally) the name. */
@Composable
private fun DeviceBlock(
    device: DeviceIdentity,
    modifier: Modifier,
    height: Dp,
    radius: Dp,
    showName: Boolean,
    nameAtBottom: Boolean = false,
) {
    val t = MyDeskTheme.tokens
    val sw = device.color?.let { t.swatch(it) }
    val glyph = rememberPath(glyphPath(sw?.glyph ?: Glyph.Circle))
    val lip = 4.dp
    val face = sw?.hue ?: t.sunk
    val tile = sw?.lip ?: t.ruleStrong
    val onFace = if (sw != null) Color.White else t.ink
    Box(modifier.height(height + lip)) {
        Canvas(Modifier.fillMaxSize()) {
            val r = CornerRadius(radius.toPx())
            val h = height.toPx()
            drawRoundRect(sw?.lip ?: t.ruleStrong, topLeft = Offset(0f, lip.toPx()), size = Size(size.width, h), cornerRadius = r)
            drawRoundRect(face, size = Size(size.width, h), cornerRadius = r)
            // Glyph tile, top-left (or centred when there is no name).
            val tileSize = min(36.dp.toPx(), h - 16.dp.toPx())
            val pad = if (showName) 8.dp.toPx() else (size.width - tileSize) / 2f
            val top = if (showName && nameAtBottom) 12.dp.toPx() else (h - tileSize) / 2f
            translate(if (showName && nameAtBottom) 12.dp.toPx() else pad, top) {
                drawRoundRect(tile, size = Size(tileSize, tileSize), cornerRadius = CornerRadius(12.dp.toPx()))
                drawUnits(glyph, Color.White, tileSize, tileSize * 0.55f, null)
            }
        }
        if (showName) {
            val nameMod = if (nameAtBottom) {
                Modifier.align(Alignment.BottomStart).padding(start = 12.dp, end = 10.dp, bottom = lip + 12.dp)
            } else {
                Modifier.align(Alignment.CenterStart).padding(start = 52.dp, end = 10.dp, bottom = lip)
            }
            Text(
                device.name,
                modifier = nameMod,
                style = t.type.bodyStrong.copy(fontSize = 14.sp, lineHeight = 17.sp),
                color = onFace,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

// ---- LinkRenderer ------------------------------------------------------------------

private fun readout(state: LinkState): String? = when (state) {
    LinkState.Searching -> "searching"
    LinkState.Pending -> "waiting for you"
    LinkState.Idle -> null
    is LinkState.Live -> listOfNotNull(state.rttMs?.let { "$it ms" }, state.fps?.let { "$it fps" })
        .joinToString(" · ").ifEmpty { "live" }
    is LinkState.Transfer -> state.label ?: "${(state.progress.coerceIn(0f, 1f) * 100).toInt()}%"
    LinkState.Stall -> "no frames"
}

private fun describe(state: LinkState, start: DeviceIdentity, end: DeviceIdentity): String {
    val a = start.name
    val b = end.name
    return when (state) {
        LinkState.Searching -> "Looking for $b"
        LinkState.Pending -> "$a is asking to link with $b"
        LinkState.Idle -> "$a and $b are paired"
        is LinkState.Live -> "$a is linked to $b" + (readout(state)?.let { ", $it" } ?: "")
        is LinkState.Transfer -> {
            val (from, to) = if (state.toward == LinkEnd.End) a to b else b to a
            "Sending from $from to $to, ${readout(state)}"
        }
        LinkState.Stall -> "$a and $b: the link has stalled"
    }
}

/**
 * Two devices and the link between them, in the current skin (THEMES.md §5):
 * Precision Light's dimension line, Night Studio's live channel or Warm
 * Tactile's bridge. [start] is drawn on the left.
 */
@Composable
fun LinkRenderer(state: LinkState, start: DeviceIdentity, end: DeviceIdentity, modifier: Modifier = Modifier) {
    val desc = describe(state, start, end)
    val m = modifier.fillMaxWidth().semantics(mergeDescendants = true) { contentDescription = desc }
    when (MyDeskTheme.tokens.id) {
        ThemeId.Precision -> PrecisionLink(state, start, end, m)
        ThemeId.Night -> NightLink(state, start, end, m)
        ThemeId.Warm -> if (state is LinkState.Transfer) WarmTransfer(state, start, end, m) else WarmLink(state, start, end, m)
    }
}

/** Precision Light pulse: a dot with a tint halo and a fading trail behind it. */
private fun DrawScope.pulse(x: Float, y: Float, dir: Float, color: Color, halo: Color, minX: Float, maxX: Float, trail: Boolean) {
    if (trail) {
        val len = 40.dp.toPx()
        val seg = len / 8f
        for (i in 0 until 8) {
            val sx = x - dir * (len - i * seg)
            val ex = sx + dir * seg
            val a = (i + 1) / 8f
            val lo = min(sx, ex).coerceIn(minX, maxX)
            val hi = maxOf(sx, ex).coerceIn(minX, maxX)
            if (hi > lo) drawLine(color.copy(alpha = a * 0.9f), Offset(lo, y), Offset(hi, y), 3.dp.toPx(), StrokeCap.Round)
        }
    }
    drawCircle(halo, radius = 9.dp.toPx(), center = Offset(x, y))
    drawCircle(color, radius = 5.dp.toPx(), center = Offset(x, y))
}

private fun DrawScope.arrowHead(tipX: Float, y: Float, dir: Float, color: Color) {
    val l = 7.dp.toPx()
    val w = 4.5.dp.toPx()
    val p = Path().apply {
        moveTo(tipX, y)
        lineTo(tipX - dir * l, y - w)
        lineTo(tipX - dir * l, y + w)
        close()
    }
    drawPath(p, color)
}

private fun easeInOut(x: Float): Float = FastOutSlowInEasing.transform(x.coerceIn(0f, 1f))

@Composable
private fun PrecisionLink(state: LinkState, start: DeviceIdentity, end: DeviceIdentity, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val period = when (state) {
        is LinkState.Live -> 1600
        LinkState.Pending -> 1100
        LinkState.Idle -> 4000
        is LinkState.Transfer -> 900
        else -> 0
    }
    val phase by rememberPhase(period, period > 0)
    val label = readout(state)
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        DeviceAvatar(start, 44.dp)
        Box(Modifier.weight(1f).height(44.dp)) {
            Canvas(Modifier.fillMaxSize().padding(horizontal = 4.dp)) {
                val y = size.height / 2f
                val x0 = 2.dp.toPx()
                val x1 = size.width - 2.dp.toPx()
                val mid = (x0 + x1) / 2f
                val tick = 5.5.dp.toPx()
                val thin = 1.dp.toPx()
                val thick = 2.dp.toPx()
                fun ticks(c: Color) {
                    drawLine(c, Offset(x0, y - tick), Offset(x0, y + tick), thin)
                    drawLine(c, Offset(x1, y - tick), Offset(x1, y + tick), thin)
                }
                val p = phase
                when (state) {
                    LinkState.Searching -> {
                        ticks(t.controlLine)
                        drawLine(
                            t.controlLine, Offset(x0, y), Offset(x1, y), thin,
                            pathEffect = PathEffect.dashPathEffect(floatArrayOf(4.dp.toPx(), 4.dp.toPx()), 0f),
                        )
                    }
                    LinkState.Pending -> {
                        drawLine(t.controlLine, Offset(mid, y), Offset(x1, y), thin)
                        drawLine(t.accent, Offset(x0, y), Offset(mid, y), thick)
                        ticks(t.controlLine)
                        val x = if (p == STATIC) mid else x0 + (mid - x0) * LinearOutSlowInEasing.transform(p)
                        pulse(x, y, 1f, t.accent, t.accentTint, x0, mid, p != STATIC)
                    }
                    LinkState.Idle -> {
                        drawLine(t.controlLine, Offset(x0, y), Offset(x1, y), thin)
                        ticks(t.controlLine)
                        // One slow grey pulse every 4 s (travel 1.2 s, then rest).
                        if (p != STATIC && p < 0.3f) {
                            val x = x0 + (x1 - x0) * easeInOut(p / 0.3f)
                            drawCircle(t.controlLine, radius = 3.dp.toPx(), center = Offset(x, y))
                        }
                    }
                    is LinkState.Live -> {
                        val dir = if (state.toward == LinkEnd.End) 1f else -1f
                        val from = if (dir > 0) x0 else x1
                        val to = if (dir > 0) x1 else x0
                        drawLine(t.accent, Offset(x0, y), Offset(x1, y), thick)
                        ticks(t.accent)
                        arrowHead(to - dir * 1.dp.toPx(), y, dir, t.accent)
                        // 900 ms travel every 1.6 s.
                        when {
                            p == STATIC -> pulse(mid, y, dir, t.accent, t.accentTint, x0, x1, false)
                            p < 0.5625f -> pulse(from + (to - from) * easeInOut(p / 0.5625f), y, dir, t.accent, t.accentTint, x0, x1, true)
                            else -> Unit
                        }
                    }
                    is LinkState.Transfer -> {
                        val dir = if (state.toward == LinkEnd.End) 1f else -1f
                        val from = if (dir > 0) x0 else x1
                        val head = from + (x1 - x0) * dir * state.progress.coerceIn(0f, 1f)
                        drawLine(t.controlLine, Offset(x0, y), Offset(x1, y), thin)
                        drawLine(t.accent, Offset(from, y), Offset(head, y), thick)
                        ticks(t.controlLine)
                        if (p != STATIC) {
                            // The file rides the head: accent ring, white border, tint face.
                            val s = 26.dp.toPx()
                            val hx = head.coerceIn(x0 + s / 2, x1 - s / 2)
                            drawRoundRect(t.accent, Offset(hx - s / 2, y - s / 2), Size(s, s), CornerRadius(7.dp.toPx()))
                            val b = 2.dp.toPx()
                            drawRoundRect(t.surface, Offset(hx - s / 2 + b, y - s / 2 + b), Size(s - 2 * b, s - 2 * b), CornerRadius(6.dp.toPx()))
                            val c = 4.dp.toPx()
                            drawRoundRect(t.accentTint, Offset(hx - s / 2 + c, y - s / 2 + c), Size(s - 2 * c, s - 2 * c), CornerRadius(4.dp.toPx()))
                        }
                    }
                    LinkState.Stall -> {
                        drawLine(t.controlLine, Offset(x0, y), Offset(x1, y), thick)
                        ticks(t.controlLine)
                    }
                }
            }
            if (label != null && state !is LinkState.Transfer) {
                Text(
                    label,
                    modifier = Modifier.align(Alignment.TopCenter),
                    style = t.type.monoSmall,
                    color = if (state is LinkState.Live) t.accentInk else t.ink3,
                    maxLines = 1,
                )
            }
        }
        DeviceAvatar(end, 44.dp)
    }
}

/** Night Studio signal meter: 5 bars, 3 dp wide, 4-12 dp tall. */
@Composable
private fun SignalMeter(bars: Int) {
    val t = MyDeskTheme.tokens
    val lit = if (bars >= 4) t.accent else t.ink2
    Canvas(Modifier.size(width = 23.dp, height = 12.dp)) {
        val w = 3.dp.toPx()
        val gap = 2.dp.toPx()
        for (i in 0 until 5) {
            val h = (4 + i * 2).dp.toPx()
            drawRoundRect(
                if (i < bars) lit else t.rule,
                topLeft = Offset(i * (w + gap), size.height - h),
                size = Size(w, h),
                cornerRadius = CornerRadius(1.dp.toPx()),
            )
        }
    }
}

private fun meterBars(rttMs: Int?): Int = when {
    rttMs == null -> 4
    rttMs < 30 -> 5
    rttMs < 60 -> 4
    rttMs < 120 -> 3
    else -> 2
}

@Composable
private fun NightLink(state: LinkState, start: DeviceIdentity, end: DeviceIdentity, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val sa = start.color?.let { t.swatch(it).hue } ?: t.controlLine
    val ea = end.color?.let { t.swatch(it).hue } ?: t.controlLine
    val period = when (state) {
        is LinkState.Live -> 2400
        is LinkState.Transfer -> 900
        else -> 0
    }
    val phase by rememberPhase(period, period > 0)
    Row(modifier, verticalAlignment = Alignment.CenterVertically) {
        DeviceAvatar(start, 36.dp)
        Column(
            Modifier.weight(1f).padding(horizontal = 10.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                when (state) {
                    is LinkState.Live -> SignalMeter(meterBars(state.rttMs))
                    LinkState.Stall -> SignalMeter(0)
                    else -> Unit
                }
                readout(state)?.let { Text(it, style = t.type.monoSmall, color = t.ink2, maxLines = 1) }
                if (state is LinkState.Live && state.controlling) {
                    Text("in control", style = t.type.monoSmall, color = t.accent, maxLines = 1)
                }
            }
            Canvas(Modifier.fillMaxWidth().height(12.dp)) {
                val y = size.height / 2f
                val w = size.width
                val line = 2.dp.toPx()
                val p = phase
                when (state) {
                    LinkState.Searching -> drawLine(
                        t.controlLine, Offset(0f, y), Offset(w, y), 1.5.dp.toPx(),
                        pathEffect = PathEffect.dashPathEffect(floatArrayOf(5.dp.toPx(), 4.dp.toPx()), 0f),
                    )
                    LinkState.Pending -> {
                        drawLine(sa, Offset(0f, y), Offset(w * 0.45f, y), line)
                        drawLine(t.controlLine, Offset(w * 0.45f, y), Offset(w * 0.55f, y), 1.dp.toPx())
                        drawLine(ea, Offset(w * 0.55f, y), Offset(w, y), line)
                    }
                    LinkState.Idle -> drawLine(Brush.horizontalGradient(listOf(sa, ea)), Offset(0f, y), Offset(w, y), 1.dp.toPx())
                    is LinkState.Live -> {
                        // Breathing glow: 35% to 55% over 2.4 s.
                        val glow = if (p == STATIC) 0.45f else 0.35f + 0.2f * (0.5f - 0.5f * cos(2f * PI.toFloat() * p))
                        drawLine(t.accent.copy(alpha = glow * 0.25f), Offset(0f, y), Offset(w, y), 8.dp.toPx(), StrokeCap.Round)
                        drawLine(t.accent.copy(alpha = glow * 0.5f), Offset(0f, y), Offset(w, y), 4.dp.toPx(), StrokeCap.Round)
                        drawLine(
                            Brush.horizontalGradient(0f to sa, 0.3f to t.accent, 0.7f to t.accent, 1f to ea),
                            Offset(0f, y), Offset(w, y), line, StrokeCap.Round,
                        )
                    }
                    is LinkState.Transfer -> {
                        val dir = if (state.toward == LinkEnd.End) 1f else -1f
                        val from = if (dir > 0) 0f else w
                        val head = from + w * dir * state.progress.coerceIn(0f, 1f)
                        drawLine(Brush.horizontalGradient(listOf(sa.copy(alpha = 0.4f), ea.copy(alpha = 0.4f))), Offset(0f, y), Offset(w, y), line)
                        drawLine(t.accent, Offset(from, y), Offset(head, y), line)
                        val ph = 8.dp.toPx()
                        val pw = 14.dp.toPx()
                        val hx = head.coerceIn(pw / 2, w - pw / 2)
                        if (p != STATIC) {
                            // Trailing packets fade from 60% to 30%; a new one leaves the sender every crossing.
                            val gap = 12.dp.toPx()
                            for (i in 1..2) {
                                val x = hx - dir * gap * i
                                drawRoundRect(
                                    t.accent.copy(alpha = if (i == 1) 0.6f else 0.35f),
                                    Offset(x - 3.dp.toPx(), y - 3.dp.toPx()), Size(6.dp.toPx(), 6.dp.toPx()), CornerRadius(2.dp.toPx()),
                                )
                            }
                            val fx = from + (hx - from) * p
                            drawRoundRect(
                                t.accent.copy(alpha = 0.3f),
                                Offset(fx - 3.dp.toPx(), y - 3.dp.toPx()), Size(6.dp.toPx(), 6.dp.toPx()), CornerRadius(2.dp.toPx()),
                            )
                            drawRoundRect(
                                t.accent.copy(alpha = 0.3f),
                                Offset(hx - pw / 2 - 3.dp.toPx(), y - ph / 2 - 3.dp.toPx()), Size(pw + 6.dp.toPx(), ph + 6.dp.toPx()), CornerRadius(5.dp.toPx()),
                            )
                        }
                        drawRoundRect(t.accent, Offset(hx - pw / 2, y - ph / 2), Size(pw, ph), CornerRadius(3.dp.toPx()))
                    }
                    LinkState.Stall -> drawLine(t.controlLine, Offset(0f, y), Offset(w, y), line)
                }
            }
        }
        DeviceAvatar(end, 36.dp)
    }
}

@Composable
private fun WarmLink(state: LinkState, start: DeviceIdentity, end: DeviceIdentity, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val live = state as? LinkState.Live
    val phase by rememberPhase(2400, live != null)
    val sa = start.color?.let { t.swatch(it).hue } ?: t.controlLine
    val ea = end.color?.let { t.swatch(it).hue } ?: t.controlLine
    Column(modifier, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Row(verticalAlignment = Alignment.Top) {
            DeviceBlock(start, Modifier.weight(1f), 52.dp, 18.dp, showName = true)
            Canvas(Modifier.width(34.dp).height(52.dp)) {
                val y = size.height / 2f
                val w = size.width
                when (state) {
                    LinkState.Searching -> {
                        val s = 6.dp.toPx()
                        drawRect(sa.copy(alpha = 0.6f), Offset(0f, y - s / 2), Size(s, s))
                        drawRect(ea.copy(alpha = 0.6f), Offset(w - s, y - s / 2), Size(s, s))
                    }
                    LinkState.Pending -> {
                        val s = 9.dp.toPx()
                        val h = 10.dp.toPx()
                        drawRect(sa, Offset(0f, y - h / 2), Size(s, h))
                        drawRect(ea, Offset(w - s, y - h / 2), Size(s, h))
                        drawCircle(t.surface, 8.dp.toPx(), Offset(w / 2, y))
                        drawCircle(t.ruleStrong, 8.dp.toPx(), Offset(w / 2, y), style = Stroke(1.dp.toPx()))
                        val bar = 3.5.dp.toPx()
                        drawLine(t.ink, Offset(w / 2 - bar, y - 2.dp.toPx()), Offset(w / 2 + bar, y - 2.dp.toPx()), 1.5.dp.toPx(), StrokeCap.Round)
                        drawLine(t.ink, Offset(w / 2 - bar, y + 2.dp.toPx()), Offset(w / 2 + bar, y + 2.dp.toPx()), 1.5.dp.toPx(), StrokeCap.Round)
                    }
                    LinkState.Idle -> drawRect(t.rule, Offset(0f, y - 2.dp.toPx()), Size(w, 4.dp.toPx()))
                    is LinkState.Live, LinkState.Stall -> {
                        val h = 10.dp.toPx()
                        drawRect(if (state == LinkState.Stall) t.controlLine else t.accent, Offset(0f, y - h / 2), Size(w, h))
                        val r = 2.5.dp.toPx()
                        val toward = live?.toward ?: LinkEnd.Start
                        val p = phase
                        for (i in 0 until 2) {
                            val f = if (p == STATIC || live == null) (i + 1) / 3f else (p + i / 2f) % 1f
                            val x = if (toward == LinkEnd.End) r + (w - 2 * r) * f else w - r - (w - 2 * r) * f
                            drawCircle(Color.White.copy(alpha = if (live == null) 0.55f else 1f), r, Offset(x, y))
                        }
                    }
                    is LinkState.Transfer -> Unit // drawn by WarmTransfer
                }
            }
            DeviceBlock(end, Modifier.weight(1f), 52.dp, 18.dp, showName = true)
        }
        if (live != null) {
            readout(state)?.let {
                Text(it, modifier = Modifier.align(Alignment.CenterHorizontally), style = t.type.monoSmall, color = t.ink2)
            }
        }
    }
}

@Composable
private fun WarmTransfer(state: LinkState.Transfer, start: DeviceIdentity, end: DeviceIdentity, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val phase by rememberPhase(1200, true)
    val sender = if (state.toward == LinkEnd.End) start else end
    val senderColor = sender.color?.let { t.swatch(it).hue } ?: t.controlLine
    Row(modifier, verticalAlignment = Alignment.Top) {
        DeviceBlock(start, Modifier.width(56.dp), 60.dp, 20.dp, showName = false)
        Canvas(Modifier.weight(1f).height(64.dp)) {
            val y = 30.dp.toPx()
            val w = size.width
            val th = 8.dp.toPx()
            drawRect(t.rule, Offset(0f, y - th / 2), Size(w, th))
            val dir = if (state.toward == LinkEnd.End) 1f else -1f
            val from = if (dir > 0) 0f else w
            val head = from + w * dir * state.progress.coerceIn(0f, 1f)
            drawRect(t.accent, Offset(min(from, head), y - th / 2), Size(abs(head - from), th))
            if (phase != STATIC) {
                // The file card, in the sender's colour, rides the head; it bobs gently.
                val s = 30.dp.toPx()
                val hx = head.coerceIn(s / 2, w - s / 2)
                val bob = 1.5.dp.toPx() * cos(2f * PI.toFloat() * phase)
                val top = y - s / 2 + bob
                drawRoundRect(t.ruleStrong, Offset(hx - s / 2, top + 3.dp.toPx()), Size(s, s), CornerRadius(9.dp.toPx()))
                drawRoundRect(t.surface, Offset(hx - s / 2, top), Size(s, s), CornerRadius(9.dp.toPx()))
                val b = 2.5.dp.toPx()
                drawRoundRect(senderColor, Offset(hx - s / 2 + b, top + b), Size(s - 2 * b, s - 2 * b), CornerRadius(7.dp.toPx()))
            }
        }
        DeviceBlock(end, Modifier.width(56.dp), 60.dp, 20.dp, showName = false)
    }
}

// ---- PairingHero -------------------------------------------------------------------

/**
 * The pairing moment on the Accept screen (THEMES.md §5): [peer] (the asker,
 * left) and [me]. [linked] turns true on Allow:
 * Precision Light draws the grey half of the link in cobalt; Night Studio
 * lights the fingerprint keyline's seam; Warm Tactile snaps the blocks together.
 */
@Composable
fun PairingHero(peer: DeviceIdentity, me: DeviceIdentity, fingerprint: String, linked: Boolean, modifier: Modifier = Modifier) {
    val desc = if (linked) "${peer.name} is linked to ${me.name}" else "${peer.name} is asking to link with ${me.name}"
    val m = modifier.fillMaxWidth().semantics(mergeDescendants = true) { contentDescription = desc }
    when (MyDeskTheme.tokens.id) {
        ThemeId.Precision -> PrecisionHero(peer, me, linked, m)
        ThemeId.Night -> NightHero(peer, me, fingerprint, linked, m)
        ThemeId.Warm -> WarmHero(peer, me, linked, m)
    }
}

@Composable
private fun PrecisionHero(peer: DeviceIdentity, me: DeviceIdentity, linked: Boolean, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val drawn by animateFloatAsState(if (linked) 1f else 0f, tween(240), label = "drawn")
    val phase by rememberPhase(1100, !linked)
    Row(modifier, verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        HeroAvatar(peer, Modifier.width(72.dp))
        Box(Modifier.weight(1f).height(60.dp)) {
            Canvas(Modifier.fillMaxSize()) {
                val y = 30.dp.toPx()
                val w = size.width
                val split = w * (0.55f + 0.45f * drawn)
                drawLine(t.ruleStrong, Offset(split, y), Offset(w, y), 2.dp.toPx())
                drawLine(t.accent, Offset(0f, y), Offset(split, y), 2.dp.toPx())
                val p = phase
                if (!linked) {
                    val x = if (p == STATIC) split else split * LinearOutSlowInEasing.transform(p)
                    pulse(x, y, 1f, t.accent, t.accentTint, 0f, split, p != STATIC)
                }
            }
            Text(
                if (linked) "linked" else "waiting for you",
                modifier = Modifier.align(Alignment.TopEnd).padding(top = 41.dp),
                style = t.type.monoSmall,
                color = t.ink3,
            )
        }
        HeroAvatar(me, Modifier.width(72.dp))
    }
}

@Composable
private fun HeroAvatar(device: DeviceIdentity, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        DeviceAvatar(device, 60.dp)
        Text(
            device.name,
            style = t.type.small.copy(fontWeight = t.type.itemTitle.fontWeight),
            color = t.ink,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** 16 hex digits of a fingerprint like `4F2A-91C3-0B7E-55D1` (missing digits read as 0). */
private fun fingerprintDigits(fp: String): IntArray {
    val hex = fp.filter { it.isLetterOrDigit() }.take(16)
    return IntArray(16) { i -> hex.getOrNull(i)?.digitToIntOrNull(16) ?: 0 }
}

@Composable
private fun NightHero(peer: DeviceIdentity, me: DeviceIdentity, fingerprint: String, linked: Boolean, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val pcTint = peer.color?.let { t.swatch(it).hue } ?: t.controlLine
    val phoneTint = me.color?.let { t.swatch(it).hue } ?: t.controlLine
    val digits = remember(fingerprint) { fingerprintDigits(fingerprint) }
    // Lock-in: the phone's half rises into place, then the seam lights (THEMES.md §5, B).
    var appeared by remember { mutableStateOf(false) }
    LaunchedEffect(Unit) { appeared = true }
    val join by animateFloatAsState(if (appeared) 1f else 0f, tween(400, easing = FastOutSlowInEasing), label = "join")
    val seam by animateFloatAsState(if (appeared) 1f else 0f, tween(240, delayMillis = 420), label = "seam")
    val glow by animateFloatAsState(if (linked) 0.45f else 0.25f, tween(240), label = "glow")
    Column(modifier, verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            DeviceAvatar(peer, 48.dp)
            Canvas(Modifier.weight(1f).height(2.dp)) {
                drawRect(Brush.horizontalGradient(listOf(pcTint, t.accent)))
            }
            Canvas(Modifier.size(width = 166.dp, height = 47.dp)) {
                val r = CornerRadius(10.dp.toPx())
                drawRoundRect(t.accent.copy(alpha = glow * 0.5f), Offset(-3.dp.toPx(), -3.dp.toPx()), Size(size.width + 6.dp.toPx(), size.height + 6.dp.toPx()), CornerRadius(13.dp.toPx()))
                drawRoundRect(t.surface, cornerRadius = r)
                drawRoundRect(t.accent.copy(alpha = 0.25f), cornerRadius = r, style = Stroke(1.dp.toPx()))
                val pad = 6.dp.toPx()
                val colW = 7.dp.toPx()
                val colGap = 2.dp.toPx()
                val groupGap = 6.dp.toPx()
                val h = 35.dp.toPx()
                val unit = h / 35f // artboard units: bars are 4 + v * 1.6 at a 35 dp keyline
                val rise = (1f - join) * 24.dp.toPx()
                val seamColor = androidx.compose.ui.graphics.lerp(t.controlLine, t.accent, seam)
                for (i in 0 until 16) {
                    val g = i / 4
                    val x = pad + g * (4 * colW + 3 * colGap + groupGap) + (i % 4) * (colW + colGap)
                    val v = digits[i]
                    val top = (4f + v * 1.6f) * unit
                    val bottom = (4f + (15 - v) * 1.6f) * unit
                    drawRect(seamColor, Offset(x, pad), Size(colW, h))
                    drawRect(pcTint, Offset(x, pad), Size(colW, top))
                    drawRect(phoneTint.copy(alpha = join), Offset(x, pad + h - bottom + rise), Size(colW, bottom - rise.coerceAtMost(bottom)))
                }
            }
            Canvas(Modifier.weight(1f).height(2.dp)) {
                drawRect(Brush.horizontalGradient(listOf(t.accent, phoneTint)))
            }
            DeviceAvatar(me, 48.dp)
        }
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(peer.name, style = t.type.monoSmall, color = t.ink2, maxLines = 1)
            Text(me.name.lowercase(), style = t.type.monoSmall, color = t.ink2, maxLines = 1)
        }
    }
}

@Composable
private fun WarmHero(peer: DeviceIdentity, me: DeviceIdentity, linked: Boolean, modifier: Modifier) {
    val t = MyDeskTheme.tokens
    val haptics = LocalHapticFeedback.current
    val snap by animateFloatAsState(if (linked) 1f else 0f, tween(220, easing = FastOutSlowInEasing), label = "snap")
    val dip = remember { Animatable(0f) }
    LaunchedEffect(linked) {
        if (linked) {
            haptics.performHapticFeedback(HapticFeedbackType.LongPress)
            dip.animateTo(3f, tween(90))
            dip.animateTo(0f, tween(160))
        }
    }
    val peerHue = peer.color?.let { t.swatch(it).hue } ?: t.controlLine
    val gap = 66.dp * (1f - snap) + 14.dp * snap
    Row(modifier.height(122.dp), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.Center) {
        DeviceBlock(peer, Modifier.width(140.dp).offset(y = dip.value.dp), 96.dp, 24.dp, showName = true, nameAtBottom = true)
        Canvas(Modifier.width(gap).height(20.dp)) {
            val y = size.height / 2f
            if (snap < 1f) {
                val a = 1f - snap
                val r = 4.dp.toPx()
                for (i in 0 until 3) {
                    drawCircle(peerHue.copy(alpha = a * (1f - i * 0.35f)), r, Offset(size.width / 2 - 20.dp.toPx() + i * 13.dp.toPx(), y))
                }
            }
            if (snap > 0f) {
                val h = 10.dp.toPx()
                drawRect(t.accent.copy(alpha = snap), Offset(0f, y - h / 2), Size(size.width, h))
            }
        }
        DeviceBlock(me, Modifier.width(96.dp).offset(y = dip.value.dp), 118.dp, 26.dp, showName = true, nameAtBottom = true)
    }
}

// ---- brand mark --------------------------------------------------------------------

/** The MyDesk mark in the current skin (two devices and the link between them). */
@Composable
fun BrandMark(side: Dp, modifier: Modifier = Modifier) {
    val t = MyDeskTheme.tokens
    Canvas(modifier.size(side)) {
        when (t.id) {
            ThemeId.Precision -> scale(size.width / 40f, pivot = Offset.Zero) {
                drawRoundRect(t.ink, Offset(2f, 9f), Size(17f, 13f), CornerRadius(2.5f), style = Stroke(2.4f))
                drawLine(t.ink, Offset(7.5f, 27f), Offset(13.5f, 27f), 2.4f, StrokeCap.Round)
                drawLine(t.accent, Offset(19f, 15.5f), Offset(28f, 15.5f), 2.4f)
                drawCircle(t.accent, 2.4f, Offset(23.5f, 15.5f))
                drawRoundRect(t.accent, Offset(28f, 7f), Size(10f, 19f), CornerRadius(2.5f))
            }
            ThemeId.Night -> scale(size.width / 32f, pivot = Offset.Zero) {
                val p = Path().apply {
                    moveTo(11f, 6f); lineTo(7f, 6f); quadraticTo(4f, 6f, 4f, 9f); lineTo(4f, 23f); quadraticTo(4f, 26f, 7f, 26f); lineTo(11f, 26f)
                    moveTo(21f, 6f); lineTo(25f, 6f); quadraticTo(28f, 6f, 28f, 9f); lineTo(28f, 23f); quadraticTo(28f, 26f, 25f, 26f); lineTo(21f, 26f)
                }
                drawPath(p, t.ink, style = Stroke(2.6f, cap = StrokeCap.Round))
                drawCircle(t.accent, 3.4f, Offset(16f, 16f))
            }
            ThemeId.Warm -> scale(size.width / 36f, pivot = Offset.Zero) {
                drawRoundRect(t.accent, Offset(1f, 10f), Size(18f, 16f), CornerRadius(5f))
                drawRoundRect(t.ink, Offset(23f, 5f), Size(12f, 26f), CornerRadius(4f))
                drawRoundRect(t.accent, Offset(16f, 16f), Size(10f, 4f), CornerRadius(2f))
            }
        }
    }
}
