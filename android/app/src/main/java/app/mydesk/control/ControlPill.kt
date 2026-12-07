package app.mydesk.control

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.LayerDrawable
import android.hardware.display.DisplayManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Display
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowInsets
import android.view.WindowManager
import android.view.accessibility.AccessibilityManager
import android.widget.LinearLayout
import android.widget.TextView
import androidx.annotation.FontRes
import androidx.compose.ui.graphics.toArgb
import app.mydesk.DisplayUtil
import app.mydesk.R
import app.mydesk.ThemeId
import app.mydesk.ui.tokensFor
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Looks of the "is in control" indicator per skin (THEMES.md §3: red means
 * control, and only control). Colours come from the theme tokens.
 * [showAvatar]: the in-app bar (SessionScreen.ControlBar) shows the
 * controller's avatar in this skin.
 */
data class PillStyle(
    val theme: ThemeId,
    val lipDp: Float,
    val stopOnWhite: Boolean,
    val showAvatar: Boolean,
    @param:FontRes val font: Int,
) {
    companion object {
        fun of(theme: ThemeId): PillStyle = when (theme) {
            ThemeId.Precision -> PillStyle(theme, 0f, stopOnWhite = true, showAvatar = false, font = R.font.instrumentsans_semibold)
            ThemeId.Night -> PillStyle(theme, 0f, stopOnWhite = false, showAvatar = false, font = R.font.geist_semibold)
            ThemeId.Warm -> PillStyle(theme, 2f, stopOnWhite = true, showAvatar = true, font = R.font.figtree_bold)
        }
    }
}

/**
 * The "being controlled" indicator: a TYPE_ACCESSIBILITY_OVERLAY window in
 * the status bar area, never taller than the status bar.
 *
 * - Expanded: a compact pill, top centre: the controller's colour dot, its
 *   name and Stop. The first time it reads "<PC> is in control".
 * - After 4 s it collapses to a small red dot ringed in the controller's
 *   colour, beside the camera cutout (or at the top right without one).
 * - Tapping the dot expands it again for 4 s. Both forms can be dragged
 *   along the top edge; the spot is kept for the session.
 *
 * The window is WRAP_CONTENT and FLAG_NOT_FOCUSABLE (which implies
 * FLAG_NOT_TOUCH_MODAL), so touches outside its own small bounds go to the
 * apps below. The ongoing notification keeps its Stop as the backup.
 * Main thread only.
 */
class ControlOverlay(private val ctx: Context, private val onStop: () -> Unit) {

    private val main = Handler(Looper.getMainLooper())
    private val wm: WindowManager? = ctx.getSystemService(WindowManager::class.java)

    private var root: PillView? = null
    private var params: WindowManager.LayoutParams? = null
    private var key: String? = null
    private var peerName = ""
    private var expanded = true
    private var firstExpansion = true

    /** Where the user dragged it: its centre as a fraction of the screen width (kept across rotation). */
    private var anchor: Float? = null

    private var dot: RingDot? = null
    private var label: TextView? = null
    private var stop: TextView? = null
    private var pillBackground: Drawable? = null

    private var barHeight = 0
    private var screenWidth = 0
    private var cutout: Rect? = null

    private val collapseTask = Runnable { setExpanded(false) }

    val isShowing: Boolean get() = root != null

    /** Shows the indicator for this controller (rebuilt if the peer or skin changed). */
    @SuppressLint("RtlHardcoded") // x is measured from the physical left edge in every locale
    fun show(peerId: String, name: String, color: Int, theme: ThemeId) {
        val k = "$peerId/$name/$color/$theme"
        if (root != null && key == k) return
        val keepAnchor = root != null && key?.substringBefore('/') == peerId
        hide()
        if (!keepAnchor) {
            anchor = null
            firstExpansion = true
        }
        val w = wm ?: return
        peerName = name
        measureScreen()
        val view = build(PillStyle.of(theme), name, color)
        val lp = WindowManager.LayoutParams(
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.LEFT
            y = 0
            title = "MyDesk control indicator"
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                // Lay out in the status bar and beside the camera cutout, not below them.
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                setFitInsetsTypes(0)
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        root = view
        params = lp
        key = k
        expanded = true
        applyState()
        lp.x = targetX(view)
        try {
            w.addView(view, lp)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not show overlay", e)
            root = null
            params = null
            key = null
            return
        }
        scheduleCollapse()
    }

    fun hide() {
        main.removeCallbacks(collapseTask)
        val v = root ?: return
        try {
            wm?.removeView(v)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not remove overlay", e)
        }
        root = null
        params = null
        key = null
        dot = null
        label = null
        stop = null
    }

    /** Rotation or a display change: re-measure the status bar and put it back in place. */
    fun relayout() {
        val v = root ?: return
        measureScreen()
        v.barHeight = barHeight
        applyState()
        update(v)
    }

    // ---- state ------------------------------------------------------------------

    private fun setExpanded(on: Boolean) {
        val v = root ?: return
        main.removeCallbacks(collapseTask)
        if (expanded != on) {
            expanded = on
            applyState()
            update(v)
        }
        if (on) scheduleCollapse()
    }

    private fun scheduleCollapse() {
        main.removeCallbacks(collapseTask)
        if (root != null && expanded) main.postDelayed(collapseTask, collapseDelayMs())
    }

    /** 4 s, or longer when the user asked Accessibility for more time to act. */
    private fun collapseDelayMs(): Long {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val am = ctx.getSystemService(AccessibilityManager::class.java)
            if (am != null) {
                val flags = AccessibilityManager.FLAG_CONTENT_CONTROLS or AccessibilityManager.FLAG_CONTENT_TEXT
                return am.getRecommendedTimeoutMillis(COLLAPSE_MS.toInt(), flags).toLong().coerceAtLeast(COLLAPSE_MS)
            }
        }
        return COLLAPSE_MS
    }

    /** Shows the pill or the dot form, sized to the status bar. */
    private fun applyState() {
        val v = root ?: return
        val h = barHeight
        val l = label
        val s = stop
        val d = dot
        if (expanded) {
            v.background = pillBackground
            val padStart = (h * 0.22f).roundToInt().coerceAtLeast(dp(4f))
            v.setPadding(padStart, 0, dp(2f), 0)
            l?.visibility = View.VISIBLE
            s?.visibility = View.VISIBLE
            l?.text = if (firstExpansion) "$peerName is in control" else peerName
            l?.setTextSize(TypedValue.COMPLEX_UNIT_PX, minOf(dp(13f).toFloat(), h * 0.46f))
            s?.setTextSize(TypedValue.COMPLEX_UNIT_PX, minOf(dp(12.5f).toFloat(), h * 0.44f))
            l?.maxWidth = (screenWidth * 0.45f).toInt()
            d?.layoutParams = LinearLayout.LayoutParams(dotSize(h, small = true), dotSize(h, small = true)).apply {
                marginEnd = dp(6f)
            }
            v.contentDescription = "$peerName is in control of this phone"
        } else {
            firstExpansion = false
            v.background = null
            v.setPadding(0, 0, 0, 0)
            l?.visibility = View.GONE
            s?.visibility = View.GONE
            // The touch area is the whole status bar height; the dot inside it is small.
            d?.layoutParams = LinearLayout.LayoutParams(h, h)
            v.contentDescription = "$peerName is in control of this phone. Double tap to show Stop."
        }
        d?.compact = !expanded
        d?.invalidate()
        v.requestLayout()
    }

    private fun dotSize(h: Int, small: Boolean): Int =
        if (small) (h * 0.5f).roundToInt().coerceIn(dp(8f), dp(14f)) else h

    private fun update(v: View) {
        val lp = params ?: return
        lp.x = targetX(v)
        try {
            wm?.updateViewLayout(v, lp)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not move overlay", e)
        }
    }

    // ---- geometry ---------------------------------------------------------------

    private fun measureWidth(v: View): Int {
        v.measure(
            View.MeasureSpec.makeMeasureSpec(screenWidth, View.MeasureSpec.AT_MOST),
            View.MeasureSpec.makeMeasureSpec(barHeight, View.MeasureSpec.EXACTLY),
        )
        return v.measuredWidth
    }

    /** Left edge of the window: the user's spot, else top centre (pill) or beside the cutout (dot). */
    private fun targetX(v: View): Int {
        val w = measureWidth(v)
        val maxX = (screenWidth - w).coerceAtLeast(0)
        val a = anchor
        if (a != null) return (a * screenWidth - w / 2f).roundToInt().coerceIn(0, maxX)
        val gap = dp(6f)
        val cut = cutout
        val x = if (expanded) {
            val centred = (screenWidth - w) / 2
            if (cut != null && centred < cut.right && centred + w > cut.left && cut.width() < screenWidth / 3) {
                // Keep the text out from under a centred camera: right of it, or left of it.
                when {
                    cut.right + gap + w <= screenWidth -> cut.right + gap
                    cut.left - gap - w >= 0 -> cut.left - gap - w
                    else -> centred
                }
            } else {
                centred
            }
        } else if (cut != null && cut.right + w <= screenWidth) {
            cut.right + gap / 2
        } else {
            screenWidth - w - dp(4f)
        }
        return x.coerceIn(0, maxX)
    }

    private fun measureScreen() {
        screenWidth = DisplayUtil.realSize(ctx).width
        barHeight = statusBarHeight().coerceIn(dp(18f), dp(40f))
        cutout = topCutout()
        root?.barHeight = barHeight
    }

    /** Height of the status bar (and top cutout) in px. */
    @SuppressLint("DiscouragedApi", "InternalInsetResource")
    private fun statusBarHeight(): Int {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                val insets = wm?.currentWindowMetrics?.windowInsets
                    ?.getInsetsIgnoringVisibility(WindowInsets.Type.statusBars() or WindowInsets.Type.displayCutout())
                if (insets != null && insets.top > 0) return insets.top
            } catch (e: RuntimeException) {
                Log.w(TAG, "window metrics unavailable", e)
            }
        }
        val id = ctx.resources.getIdentifier("status_bar_height", "dimen", "android")
        if (id != 0) {
            val px = ctx.resources.getDimensionPixelSize(id)
            if (px > 0) return px
        }
        return dp(24f)
    }

    /** The camera cutout on the top edge, in screen px, if any (API 29+). */
    private fun topCutout(): Rect? {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) return null
        return try {
            val display = ctx.getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY)
            val rect = display?.cutout?.boundingRectTop
            if (rect == null || rect.isEmpty) null else Rect(rect)
        } catch (e: RuntimeException) {
            null
        }
    }

    // ---- views ------------------------------------------------------------------

    private fun dp(v: Float): Int =
        TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, ctx.resources.displayMetrics).roundToInt()

    private fun loadFont(@FontRes id: Int): Typeface = try {
        ctx.resources.getFont(id)
    } catch (e: RuntimeException) {
        Log.w(TAG, "font missing", e)
        Typeface.DEFAULT_BOLD
    }

    private fun rounded(color: Int, radius: Float, strokeColor: Int? = null, strokePx: Int = 0) = GradientDrawable().apply {
        cornerRadius = radius
        setColor(color)
        if (strokeColor != null && strokePx > 0) setStroke(strokePx, strokeColor)
    }

    private fun build(style: PillStyle, name: String, color: Int): PillView {
        val t = tokensFor(style.theme)
        val h = barHeight
        val radius = h / 2f
        val fill = t.controlBarFill.toArgb()
        val textColor = t.controlBarText.toArgb()
        val border = t.controlBarBorder.takeIf { it.alpha > 0f }?.toArgb()
        val face = rounded(fill, radius, border, dp(1f))
        pillBackground = if (style.lipDp > 0f) {
            // Warm Tactile: a thin lip under the face, inside the bar height.
            val lipPx = dp(style.lipDp)
            LayerDrawable(arrayOf<Drawable>(rounded(t.stopLip.toArgb(), radius), face)).apply {
                setLayerInset(0, 0, lipPx, 0, 0)
                setLayerInset(1, 0, 0, 0, lipPx)
            }
        } else {
            face
        }
        val font = loadFont(style.font)

        val view = PillView(ctx).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            barHeight = h
            isClickable = true
            setOnClickListener { setExpanded(true) }
            onDragStart = { main.removeCallbacks(collapseTask) }
            onDrag = { dx -> dragBy(dx) }
            onDragEnd = { endDrag() }
            onPress = { if (this@ControlOverlay.expanded) main.removeCallbacks(collapseTask) }
            onRelease = { if (this@ControlOverlay.expanded) scheduleCollapse() }
        }

        val ring = t.swatch(color).hue.toArgb()
        val core = t.stop.toArgb()
        val d = RingDot(ctx, core, ring).apply { importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO }
        view.addView(d, LinearLayout.LayoutParams(dotSize(h, small = true), dotSize(h, small = true)))

        val l = TextView(ctx).apply {
            setTextColor(textColor)
            setTypeface(font)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            includeFontPadding = false
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
        view.addView(l, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply {
            marginEnd = dp(6f)
        })

        // Stop: the whole bar height is its touch area; the visible chip is inset.
        val chipColor = if (style.stopOnWhite) 0xFFFFFFFF.toInt() else t.stop.toArgb()
        val chipText = when {
            !style.stopOnWhite -> t.onStop.toArgb()
            style.theme == ThemeId.Precision -> 0xFFA32722.toInt() // 7.3:1 on white
            else -> t.stopText.toArgb()
        }
        val lip = if (style.lipDp > 0f) dp(style.lipDp) else 0
        val inset = ((h - lip) * 0.14f).roundToInt().coerceAtLeast(dp(2f))
        val chipRadius = (h - lip - 2 * inset) / 2f
        val s = TextView(ctx).apply {
            text = ctx.getString(R.string.pill_stop)
            setTextColor(chipText)
            setTypeface(font)
            gravity = Gravity.CENTER
            includeFontPadding = false
            maxLines = 1
            setPadding(dp(10f), 0, dp(10f), lip)
            background = InsetDrawable(rounded(chipColor, chipRadius), 0, inset, 0, inset + lip)
            contentDescription = ctx.getString(R.string.pill_stop_description)
            isClickable = true
            setOnClickListener { onStop() }
        }
        view.addView(s, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.MATCH_PARENT))

        dot = d
        label = l
        stop = s
        return view
    }

    private var dragStartX = 0

    private fun dragBy(dx: Float) {
        val v = root ?: return
        val lp = params ?: return
        if (!v.dragging) return
        val maxX = (screenWidth - v.width).coerceAtLeast(0)
        lp.x = (dragStartX + dx).roundToInt().coerceIn(0, maxX)
        try {
            wm?.updateViewLayout(v, lp)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not drag overlay", e)
        }
    }

    private fun endDrag() {
        val v = root ?: return
        val lp = params ?: return
        if (screenWidth > 0) anchor = ((lp.x + v.width / 2f) / screenWidth).coerceIn(0f, 1f)
        if (expanded) scheduleCollapse()
    }

    /**
     * The overlay's root: exactly [barHeight] tall, and it steals a horizontal
     * drag from its children (so the pill can be dragged from Stop too).
     */
    private inner class PillView(context: Context) : LinearLayout(context) {
        var barHeight = 0
        var dragging = false
        var onDragStart: () -> Unit = {}
        var onDrag: (Float) -> Unit = {}
        var onDragEnd: () -> Unit = {}
        var onPress: () -> Unit = {}
        var onRelease: () -> Unit = {}
        private val slop = ViewConfiguration.get(context).scaledTouchSlop
        private var downRawX = 0f

        override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
            val h = if (barHeight > 0) View.MeasureSpec.makeMeasureSpec(barHeight, View.MeasureSpec.EXACTLY) else heightMeasureSpec
            super.onMeasure(widthMeasureSpec, h)
        }

        private fun track(ev: MotionEvent): Boolean {
            when (ev.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downRawX = ev.rawX
                    dragging = false
                    dragStartX = params?.x ?: 0
                    onPress()
                }
                MotionEvent.ACTION_MOVE -> if (!dragging && abs(ev.rawX - downRawX) > slop) {
                    dragging = true
                    // Restart from here so the window does not jump by the slop.
                    downRawX = ev.rawX
                    dragStartX = params?.x ?: 0
                    onDragStart()
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> onRelease()
            }
            return dragging
        }

        override fun onInterceptTouchEvent(ev: MotionEvent): Boolean = track(ev)

        @SuppressLint("ClickableViewAccessibility") // clicks still go through performClick()
        override fun onTouchEvent(ev: MotionEvent): Boolean {
            val wasDragging = dragging
            track(ev)
            if (dragging) {
                when (ev.actionMasked) {
                    MotionEvent.ACTION_MOVE -> onDrag(ev.rawX - downRawX)
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> {
                        dragging = false
                        onDragEnd()
                    }
                }
                if (!wasDragging) {
                    // The drag starts now: cancel the press so no click fires.
                    val cancel = MotionEvent.obtain(ev)
                    cancel.action = MotionEvent.ACTION_CANCEL
                    super.onTouchEvent(cancel)
                    cancel.recycle()
                }
                return true
            }
            return super.onTouchEvent(ev)
        }

        override fun performClick(): Boolean = super.performClick()
    }

    /** A red dot ringed in the controller's colour, with a soft halo so it reads on any status bar. */
    private class RingDot(ctx: Context, private val core: Int, private val ring: Int) : View(ctx) {
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private val density = ctx.resources.displayMetrics.density

        /** Collapsed: the view is the full touch square and the dot is drawn small in its centre. */
        var compact = false

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val cx = width / 2f
            val cy = height / 2f
            val outer = if (compact) minOf(7f * density, minOf(width, height) / 2f - density) else minOf(width, height) / 2f
            val ringWidth = (outer * 0.32f).coerceAtLeast(1.5f * density)
            paint.style = Paint.Style.FILL
            if (compact) {
                paint.color = 0x40000000
                canvas.drawCircle(cx, cy, outer + density, paint)
                paint.color = 0xFFFFFFFF.toInt()
                canvas.drawCircle(cx, cy, outer + density * 0.5f, paint)
            }
            paint.color = ring
            canvas.drawCircle(cx, cy, outer, paint)
            paint.color = core
            canvas.drawCircle(cx, cy, outer - ringWidth, paint)
        }
    }

    companion object {
        private const val TAG = "ControlOverlay"
        private const val COLLAPSE_MS = 4000L
    }
}
