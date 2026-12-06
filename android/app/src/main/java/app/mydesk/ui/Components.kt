package app.mydesk.ui

import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.DateFormat
import java.util.Date
import java.util.Locale

/*
 * Themed building blocks. Everything reads MyDeskTheme.tokens; the only
 * per-theme differences here are data (colours, radii, lips, flags).
 */

/** A solid lip under the element (Warm Tactile); reserves its height below. */
fun Modifier.lip(lip: Dp, color: Color, radius: Dp): Modifier =
    if (lip <= 0.dp || color == Color.Transparent) {
        this
    } else {
        this
            .padding(bottom = lip)
            .drawBehind {
                drawRoundRect(color, topLeft = Offset(0f, lip.toPx()), size = size, cornerRadius = CornerRadius(radius.toPx()))
            }
    }

/**
 * A border only when [width] > 0 and [color] is visible. (A 0.dp border is not
 * "no border" in Compose: it draws a hairline.)
 */
fun Modifier.borderIf(width: Dp, color: Color, shape: androidx.compose.ui.graphics.Shape): Modifier =
    if (width > 0.dp && color != Color.Transparent) border(width, color, shape) else this

/** Dashed rounded outline (empty seats, unpaired and coming-soon rows). */
fun Modifier.dashedBorder(width: Dp, color: Color, radius: Dp): Modifier = drawBehind {
    val w = width.toPx()
    drawRoundRect(
        color = color,
        topLeft = Offset(w / 2, w / 2),
        size = Size(size.width - w, size.height - w),
        cornerRadius = CornerRadius(radius.toPx()),
        style = Stroke(width = w, pathEffect = PathEffect.dashPathEffect(floatArrayOf(5.dp.toPx(), 4.dp.toPx()), 0f)),
    )
}

/** Card: surface, 1 dp rule border, the theme's radius and (Warm Tactile) lip. */
@Composable
fun MdCard(
    modifier: Modifier = Modifier,
    radius: Dp = MyDeskTheme.tokens.shapes.card,
    padding: PaddingValues = PaddingValues(18.dp),
    spacing: Dp = 16.dp,
    fill: Color = MyDeskTheme.tokens.surface,
    border: Color = MyDeskTheme.tokens.rule,
    content: @Composable ColumnScope.() -> Unit,
) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(radius)
    Column(
        modifier
            .fillMaxWidth()
            .lip(t.shapes.cardLip, t.rule, radius)
            .clip(shape)
            .background(fill)
            .borderIf(1.dp, border, shape)
            .padding(padding),
        verticalArrangement = Arrangement.spacedBy(spacing),
        content = content,
    )
}

/** Section label (A: mono 11 caps; B, C: 12 caps), e.g. "YOUR DEVICES". */
@Composable
fun SectionLabel(text: String, modifier: Modifier = Modifier, color: Color = MyDeskTheme.tokens.labelInk) {
    Text(text.uppercase(Locale.getDefault()), modifier = modifier, style = MyDeskTheme.tokens.type.sectionLabel, color = color)
}

enum class ButtonKind { Primary, Secondary, Tonal, Quiet, Stop }

/**
 * Button in the current skin: flat (A, B) or sitting on a lip that the face
 * presses into (C). [height] is the face height; a lip adds to it.
 */
@Composable
fun MdButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    kind: ButtonKind = ButtonKind.Primary,
    height: Dp = 56.dp,
    enabled: Boolean = true,
    icon: ImageVector? = null,
    radius: Dp? = null,
    fontSize: Int? = null,
    iconSize: Dp = 20.dp,
    fill: Boolean = true,
    leading: (@Composable () -> Unit)? = null,
) {
    val t = MyDeskTheme.tokens
    val small = height < 50.dp
    val r = radius ?: if (small) t.shapes.smallButton else t.shapes.button
    val shape = RoundedCornerShape(r)
    val quietText = kind == ButtonKind.Quiet && t.quietIsText
    val face: Color
    val content: Color
    val border: Color
    val lipColor: Color
    when (kind) {
        ButtonKind.Primary -> {
            face = t.primary; content = t.onPrimary; border = Color.Transparent; lipColor = t.primaryLip
        }
        ButtonKind.Secondary -> {
            face = t.secondaryFill; content = t.ink; border = t.secondaryBorder; lipColor = t.secondaryBorder
        }
        ButtonKind.Tonal -> {
            face = t.tonalFill; content = t.tonalInk; border = Color.Transparent; lipColor = t.tonalLip
        }
        ButtonKind.Quiet -> if (quietText) {
            face = Color.Transparent; content = t.accentInk; border = Color.Transparent; lipColor = Color.Transparent
        } else {
            face = t.secondaryFill; content = t.ink; border = t.secondaryBorder; lipColor = t.secondaryBorder
        }
        ButtonKind.Stop -> {
            face = t.stop; content = t.onStop; border = Color.Transparent; lipColor = t.stopLip
        }
    }
    val lip = when {
        lipColor == Color.Transparent -> 0.dp
        small -> (t.shapes.buttonLip - 1.dp).coerceAtLeast(0.dp)
        else -> t.shapes.buttonLip
    }
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val dip by animateDpAsState(if (pressed && lip > 0.dp) lip - 1.dp else 0.dp, label = "press")
    Box(modifier.alpha(if (enabled) 1f else 0.45f).lip(lip, lipColor, r)) {
        Row(
            Modifier
                .offset(y = dip)
                .then(if (fill) Modifier.fillMaxWidth() else Modifier)
                .height(height)
                .clip(shape)
                .background(face)
                .borderIf(if (lip > 0.dp) 1.5.dp else 1.dp, border, shape)
                .clickable(
                    interactionSource = interaction,
                    indication = LocalIndication.current,
                    enabled = enabled,
                    role = Role.Button,
                    onClick = onClick,
                )
                .padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center,
        ) {
            if (leading != null) {
                leading()
                Spacer(Modifier.width(10.dp))
            } else if (icon != null) {
                Icon(icon, contentDescription = null, tint = content, modifier = Modifier.size(iconSize))
                Spacer(Modifier.width(if (small) 8.dp else 10.dp))
            }
            val style = t.type.button
            Text(
                text,
                style = if (fontSize != null) style.copy(fontSize = fontSize.sp) else if (small) style.copy(fontSize = 15.sp) else style,
                color = content,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
fun StatusDot(color: Color, size: Dp = 7.dp) {
    Box(Modifier.size(size).clip(CircleShape).background(color))
}

/** "● On this Wi-Fi" (online) or plain secondary text. */
@Composable
fun StatusLine(text: String, online: Boolean, modifier: Modifier = Modifier) {
    val t = MyDeskTheme.tokens
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        if (online) StatusDot(t.onlineDot)
        Text(text, style = t.type.caption, color = if (online) t.onlineText else t.ink2, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
fun Chip(text: String) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(999.dp)
    Text(
        text,
        modifier = Modifier
            .clip(shape)
            .background(t.chipFill)
            .borderIf(1.dp, t.chipBorder, shape)
            .padding(horizontal = 11.dp, vertical = 5.dp),
        style = t.type.caption.copy(fontWeight = t.type.itemTitle.fontWeight),
        color = t.chipInk,
        maxLines = 1,
    )
}

/** The scam warning and other cautions. */
@Composable
fun CautionNote(text: String, modifier: Modifier = Modifier) {
    val t = MyDeskTheme.tokens
    val shape = RoundedCornerShape(t.shapes.box)
    Row(
        modifier
            .fillMaxWidth()
            .clip(shape)
            .background(t.cautionBg)
            .borderIf(1.dp, t.cautionBorder, shape)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(MdIcons.Warning, contentDescription = null, tint = t.cautionIcon, modifier = Modifier.padding(top = 1.dp).size(18.dp))
        Text(text, style = t.type.caption, color = t.cautionText)
    }
}

/** Rounded icon tile (quick actions, file rows). */
@Composable
fun IconTile(icon: ImageVector, size: Dp = 40.dp, fill: Color = MyDeskTheme.tokens.accentTint, tint: Color = MyDeskTheme.tokens.accent) {
    Box(
        Modifier.size(size).clip(RoundedCornerShape(size * 0.3f)).background(fill),
        contentAlignment = Alignment.Center,
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(size / 2))
    }
}

/**
 * The visual of a permission toggle: a checkbox (A) or a switch (B, C).
 * [locked] shows it on and unchangeable (See screen).
 */
@Composable
fun ToggleMark(checked: Boolean, locked: Boolean = false) {
    val t = MyDeskTheme.tokens
    if (locked && !t.toggleIsCheckbox) {
        Row(
            Modifier
                .clip(RoundedCornerShape(999.dp))
                .background(t.sunk)
                .padding(horizontal = 10.dp, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp),
        ) {
            Icon(MdIcons.Lock, contentDescription = null, tint = t.ink2, modifier = Modifier.size(12.dp))
            Text("Always on", style = t.type.small.copy(fontWeight = t.type.itemTitle.fontWeight), color = t.ink2)
        }
        return
    }
    if (t.toggleIsCheckbox) {
        val fill = when {
            locked -> t.ink3
            checked -> t.accent
            else -> Color.Transparent
        }
        Box(
            Modifier
                .size(22.dp)
                .clip(RoundedCornerShape(7.dp))
                .background(fill)
                .borderIf(1.5.dp, if (checked || locked) Color.Transparent else t.controlLine, RoundedCornerShape(7.dp)),
            contentAlignment = Alignment.Center,
        ) {
            if (locked) {
                Icon(MdIcons.Lock, contentDescription = null, tint = Color.White, modifier = Modifier.size(13.dp))
            } else if (checked) {
                Icon(MdIcons.Check, contentDescription = null, tint = Color.White, modifier = Modifier.size(13.dp))
            }
        }
    } else {
        SwitchMark(checked)
    }
}

/** A 52 x 32 switch: on = primary track (B paper, C ultramarine), off = outlined. */
@Composable
fun SwitchMark(checked: Boolean, enabled: Boolean = true) {
    val t = MyDeskTheme.tokens
    val track = if (checked) (if (t.isDark) t.primary else t.accent) else Color.Transparent
    val thumb = if (checked) (if (t.isDark) t.onPrimary else Color.White) else t.controlLine
    Canvas(Modifier.size(width = 52.dp, height = 32.dp).alpha(if (enabled) 1f else 0.6f)) {
        val h = size.height
        val r = CornerRadius(h / 2)
        if (checked) {
            drawRoundRect(track, cornerRadius = r)
        } else {
            val w = 2.dp.toPx()
            drawRoundRect(t.controlLine, Offset(w / 2, w / 2), Size(size.width - w, h - w), r, style = Stroke(w))
        }
        val tr = if (checked) 12.dp.toPx() else 10.dp.toPx()
        val cx = if (checked) size.width - 4.dp.toPx() - tr else 6.dp.toPx() + tr
        drawCircle(thumb, tr, Offset(cx, h / 2))
    }
}

/** Radio mark for device choice. */
@Composable
fun RadioMark(selected: Boolean) {
    val t = MyDeskTheme.tokens
    Canvas(Modifier.size(22.dp)) {
        val r = size.minDimension / 2
        if (selected) {
            drawCircle(t.selectedBorder, r)
            drawCircle(if (t.isDark) t.raised else t.surface, r - 6.dp.toPx())
        } else {
            drawCircle(t.sunk, r)
            drawCircle(t.controlLine, r - 0.75.dp.toPx(), style = Stroke(1.5.dp.toPx()))
        }
    }
}

/** A screen header: back arrow (optional), title. */
@Composable
fun ScreenHeader(title: String, onBack: (() -> Unit)?) {
    val t = MyDeskTheme.tokens
    Row(
        Modifier.fillMaxWidth().height(48.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        if (onBack != null) {
            Box(
                Modifier
                    .size(44.dp)
                    .clip(RoundedCornerShape(t.shapes.smallButton))
                    .clickable(role = Role.Button, onClickLabel = "Back", onClick = onBack),
                contentAlignment = Alignment.Center,
            ) {
                Icon(MdIcons.ArrowLeft, contentDescription = "Back", tint = t.ink, modifier = Modifier.size(20.dp))
            }
        }
        Text(title, style = t.type.heading, color = t.ink)
    }
}

fun formatSize(bytes: Long): String = when {
    bytes >= 1L shl 30 -> String.format(Locale.US, "%.1f GB", bytes / (1L shl 30).toDouble())
    bytes >= 1L shl 20 -> String.format(Locale.US, "%.1f MB", bytes / (1L shl 20).toDouble())
    bytes >= 1L shl 10 -> String.format(Locale.US, "%.0f KB", bytes / (1L shl 10).toDouble())
    else -> "$bytes B"
}

/** "today", "yesterday", "3 days ago", or a date. */
fun relativeDay(unixSeconds: Long): String {
    val days = ((System.currentTimeMillis() / 1000 - unixSeconds) / 86_400).coerceAtLeast(0)
    return when (days) {
        0L -> "today"
        1L -> "yesterday"
        in 2L..13L -> "$days days ago"
        else -> DateFormat.getDateInstance(DateFormat.MEDIUM).format(Date(unixSeconds * 1000))
    }
}

/** "12:41" or "1:02:03". */
fun formatDuration(ms: Long): String {
    val s = (ms / 1000).coerceAtLeast(0)
    val h = s / 3600
    val m = (s % 3600) / 60
    val sec = s % 60
    return if (h > 0) String.format(Locale.US, "%d:%02d:%02d", h, m, sec) else String.format(Locale.US, "%d:%02d", m, sec)
}
