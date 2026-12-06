package app.mydesk.control

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.LayerDrawable
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import androidx.annotation.FontRes
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.PathParser
import app.mydesk.R
import app.mydesk.ThemeId
import app.mydesk.ui.glyphPath
import app.mydesk.ui.tokensFor

/**
 * Looks of the "<PC> is in control [Stop]" bar per skin (THEMES.md §3: red
 * means control, and only control). Colours come from the theme tokens.
 */
data class PillStyle(
    val theme: ThemeId,
    val heightDp: Float,
    val radiusDp: Float,
    val lipDp: Float,
    val stopHeightDp: Float,
    val stopRadiusDp: Float,
    val stopOnWhite: Boolean,
    val showAvatar: Boolean,
    @param:FontRes val font: Int,
) {
    companion object {
        fun of(theme: ThemeId): PillStyle = when (theme) {
            ThemeId.Precision -> PillStyle(theme, 52f, 16f, 0f, 36f, 10f, stopOnWhite = true, showAvatar = false, font = R.font.instrumentsans_semibold)
            ThemeId.Night -> PillStyle(theme, 56f, 28f, 0f, 44f, 22f, stopOnWhite = false, showAvatar = false, font = R.font.geist_semibold)
            ThemeId.Warm -> PillStyle(theme, 52f, 26f, 4f, 40f, 20f, stopOnWhite = true, showAvatar = true, font = R.font.figtree_bold)
        }
    }
}

/** Builds the pill as plain Views (it lives in an accessibility overlay window, outside Compose). */
object ControlPill {
    private const val TAG = "ControlPill"

    private fun Context.dp(v: Float): Int =
        TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, resources.displayMetrics).toInt()

    private fun Context.loadFont(@FontRes id: Int): Typeface = try {
        resources.getFont(id)
    } catch (e: RuntimeException) {
        Log.w(TAG, "font missing", e)
        Typeface.DEFAULT_BOLD
    }

    private fun rounded(color: Int, radius: Float, strokeColor: Int? = null, strokePx: Int = 0) = GradientDrawable().apply {
        cornerRadius = radius
        setColor(color)
        if (strokeColor != null && strokePx > 0) setStroke(strokePx, strokeColor)
    }

    fun build(ctx: Context, style: PillStyle, peerName: String, peerColor: Int, onStop: () -> Unit): View {
        val t = tokensFor(style.theme)
        val fill = t.controlBarFill.toArgb()
        val textColor = t.controlBarText.toArgb()
        val radius = ctx.dp(style.radiusDp).toFloat()
        val pillFace = rounded(fill, radius, t.controlBarBorder.takeIf { it.alpha > 0f }?.toArgb(), ctx.dp(1f))
        val pillBackground: Drawable = if (style.lipDp > 0f) {
            val lipPx = ctx.dp(style.lipDp)
            LayerDrawable(arrayOf<Drawable>(rounded(t.stopLip.toArgb(), radius), pillFace)).apply {
                setLayerInset(0, 0, lipPx, 0, 0)
                setLayerInset(1, 0, 0, 0, lipPx)
            }
        } else {
            pillFace
        }
        val face = ctx.loadFont(style.font)
        val label = "$peerName is in control"

        val row = LinearLayout(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = ctx.dp(style.heightDp + style.lipDp)
            setPadding(ctx.dp(if (style.showAvatar) 7f else 16f), 0, ctx.dp(6f), ctx.dp(style.lipDp))
            background = pillBackground
            elevation = ctx.dp(4f).toFloat()
            contentDescription = "$peerName is in control of this phone"
        }

        if (style.showAvatar) {
            val sw = t.swatch(peerColor)
            row.addView(
                AvatarDot(ctx, sw.hue.toArgb(), glyphPath(sw.glyph)),
                LinearLayout.LayoutParams(ctx.dp(38f), ctx.dp(38f)).apply { marginEnd = ctx.dp(10f) },
            )
        } else {
            val dotColor = if (style.theme == ThemeId.Night) t.stopText.toArgb() else textColor
            row.addView(
                LiveDot(ctx, dotColor),
                LinearLayout.LayoutParams(ctx.dp(18f), ctx.dp(18f)).apply { marginEnd = ctx.dp(6f) },
            )
        }

        row.addView(
            TextView(ctx).apply {
                text = label
                setTextColor(textColor)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, if (style.theme == ThemeId.Night) 14f else 15f)
                setTypeface(face)
                maxLines = 1
                ellipsize = android.text.TextUtils.TruncateAt.END
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            },
            LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f).apply { marginEnd = ctx.dp(10f) },
        )

        // Stop: at least 44 dp tall to touch; the visible chip is stopHeightDp.
        val touch = ctx.dp(44f)
        val visible = ctx.dp(style.stopHeightDp)
        val inset = ((touch - visible) / 2).coerceAtLeast(0)
        val chipColor = if (style.stopOnWhite) 0xFFFFFFFF.toInt() else t.stop.toArgb()
        val chipText = when {
            !style.stopOnWhite -> t.onStop.toArgb()
            style.theme == ThemeId.Precision -> 0xFFA32722.toInt() // 7.3:1 on white
            else -> t.stopText.toArgb()
        }
        row.addView(
            TextView(ctx).apply {
                text = ctx.getString(R.string.pill_stop)
                setTextColor(chipText)
                setTextSize(TypedValue.COMPLEX_UNIT_SP, 14f)
                setTypeface(face)
                gravity = Gravity.CENTER
                minHeight = touch
                minWidth = touch
                setPadding(ctx.dp(16f), 0, ctx.dp(16f), 0)
                this.background = InsetDrawable(rounded(chipColor, ctx.dp(style.stopRadiusDp).toFloat()), 0, inset, 0, inset)
                contentDescription = ctx.getString(R.string.pill_stop_description)
                isClickable = true
                setOnClickListener { onStop() }
            },
            LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, touch),
        )
        return row
    }

    /** White dot with a soft halo (A, B). */
    private class LiveDot(ctx: Context, private val color: Int) : View(ctx) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val cx = width / 2f
            val cy = height / 2f
            val r = width / 2f
            paint.color = color
            paint.alpha = 70
            canvas.drawCircle(cx, cy, r * 0.95f, paint)
            paint.alpha = 255
            canvas.drawCircle(cx, cy, r * 0.55f, paint)
        }
    }

    /** The controller's avatar: its block colour, a white ring and its white glyph (C). */
    private class AvatarDot(ctx: Context, private val color: Int, glyph: String) : View(ctx) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val path = try {
            PathParser.createPathFromPathData(glyph)
        } catch (e: RuntimeException) {
            null
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val r = width / 2f
            paint.style = Paint.Style.FILL
            paint.color = 0xFFFFFFFF.toInt()
            canvas.drawCircle(r, r, r, paint)
            paint.color = color
            canvas.drawCircle(r, r, r - resources.displayMetrics.density * 2.5f, paint)
            val p = path ?: return
            val icon = width * 0.47f
            val s = icon / 24f
            canvas.save()
            canvas.translate((width - icon) / 2f, (height - icon) / 2f)
            canvas.scale(s, s)
            paint.color = 0xFFFFFFFF.toInt()
            canvas.drawPath(p, paint)
            canvas.restore()
        }
    }
}
