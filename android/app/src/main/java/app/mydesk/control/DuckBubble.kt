package app.mydesk.control

import android.animation.ValueAnimator
import android.annotation.SuppressLint
import android.app.Activity
import android.app.Application
import android.content.Context
import android.content.Intent
import android.content.res.ColorStateList
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Outline
import android.graphics.Paint
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.graphics.drawable.RippleDrawable
import android.hardware.display.DisplayManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.text.TextUtils
import android.util.Log
import android.util.TypedValue
import android.view.Display
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewOutlineProvider
import android.view.WindowInsets
import android.view.WindowManager
import android.view.animation.DecelerateInterpolator
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.FontRes
import androidx.compose.ui.graphics.toArgb
import androidx.core.graphics.PathParser
import app.mydesk.AppSettings
import app.mydesk.DisplayUtil
import app.mydesk.R
import app.mydesk.ThemeId
import app.mydesk.core.Connection
import app.mydesk.core.FileAction
import app.mydesk.core.MyDeskCore
import app.mydesk.core.TransferSummary
import app.mydesk.ui.MainActivity
import app.mydesk.ui.MyDeskTokens
import app.mydesk.ui.tokensFor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** What the duck and its menu show (one live session). */
internal data class DuckState(
    val peerName: String,
    val peerColor: Int,
    val control: Boolean,
    val screen: Boolean,
    val files: Boolean,
    val theme: ThemeId,
)

/**
 * The floating duck (docs/SESSION_MODES.md, part B). While a session is live
 * in any mode and no MyDesk screen is in front, a duck peeks from the screen
 * edge; tapping it opens a small menu: stop, stop control, stop screen
 * sharing, send files, the transfer with Pause/Resume/Cancel, open MyDesk.
 *
 * Where it is drawn: an accessibility overlay of the running ControlService
 * (no extra permission), else an application overlay if "Display over other
 * apps" is allowed, else nowhere (the notification keeps its Stop). While the
 * PC is in control and the duck can't show, ControlService's red pill does
 * the job instead, so control is never invisible. Main thread only.
 */
@SuppressLint("StaticFieldLeak") // holds the Application and its own overlay only
object DuckBubble {
    private const val TAG = "DuckBubble"

    /** Leaving MyDesk: wait this long, so a rotation (stop, then start) doesn't flash the duck. */
    private const val SHOW_DELAY_MS = 450L

    private var app: Application? = null
    private val main = Handler(Looper.getMainLooper())
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var startedActivities = 0
    private var appInFront = false
    private var overlay: DuckOverlay? = null
    private val leftApp = Runnable {
        appInFront = false
        refresh()
    }

    val isShowing: Boolean get() = overlay?.isShowing == true

    /** From MyDeskApp.onCreate (after MyDeskCore.start). */
    fun install(application: Application) {
        if (app != null) return
        app = application
        application.registerActivityLifecycleCallbacks(object : Application.ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                startedActivities++
                main.removeCallbacks(leftApp)
                if (!appInFront) {
                    appInFront = true
                    refresh()
                }
            }

            override fun onActivityStopped(activity: Activity) {
                startedActivities = (startedActivities - 1).coerceAtLeast(0)
                if (startedActivities == 0) {
                    main.removeCallbacks(leftApp)
                    main.postDelayed(leftApp, SHOW_DELAY_MS)
                }
            }

            override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) = Unit
            override fun onActivityResumed(activity: Activity) = Unit
            override fun onActivityPaused(activity: Activity) = Unit
            override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) = Unit
            override fun onActivityDestroyed(activity: Activity) = Unit
        })
        scope.launch { MyDeskCore.connection.collect { refresh() } }
        scope.launch { AppSettings.floatingDuck.collect { refresh() } }
        scope.launch { AppSettings.theme.collect { refresh() } }
        scope.launch { MyDeskCore.outgoing.collect { refreshTransfer() } }
        scope.launch { MyDeskCore.incoming.collect { refreshTransfer() } }
        scope.launch { MyDeskCore.incomingRate.collect { refreshTransfer() } }
    }

    /** Session, setting, theme, foreground or ControlService changed: show, move or hide the duck. */
    fun refresh() {
        val a = app
        if (a == null) {
            ControlService.instance?.showPill(MyDeskCore.controllingPeer() != null)
            return
        }
        val sharing = MyDeskCore.connection.value as? Connection.Sharing
        val service = ControlService.instance
        val want = sharing != null && AppSettings.floatingDuck.value && !appInFront
        val host: Context? = when {
            !want -> null
            service != null -> service
            Settings.canDrawOverlays(a) -> a
            else -> null
        }
        if (sharing == null || host == null) {
            overlay?.hide()
            overlay = null
        } else {
            val current = overlay
            val o = if (current != null && current.host === host) {
                current
            } else {
                current?.hide()
                DuckOverlay(host, accessibility = host === service).also { overlay = it }
            }
            val state = DuckState(
                peerName = sharing.peer.name,
                peerColor = sharing.peer.color,
                control = sharing.control,
                screen = sharing.screen,
                files = sharing.files,
                theme = AppSettings.currentThemeId(a),
            )
            o.show(state, MyDeskCore.transferSummary())
            if (!o.isShowing) overlay = null // the window could not be added
        }
        // The red pill is the fallback cue: only while control runs and the duck isn't on screen.
        ControlService.instance?.showPill(sharing?.control == true && !isShowing)
    }

    /** A transfer moved on: the duck's ring and the open menu follow. */
    private fun refreshTransfer() {
        val o = overlay ?: return
        o.setTransfer(MyDeskCore.transferSummary())
    }

    /** ControlService is going away: take the duck off its window, then show it elsewhere if possible. */
    fun serviceGone(service: ControlService) {
        val o = overlay
        if (o != null && o.host === service) {
            o.hide()
            overlay = null
        }
        main.post { refresh() }
    }

    internal fun openApp(ctx: Context) {
        val i = Intent(ctx, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        launch(ctx, i)
    }

    internal fun pickFiles(ctx: Context) {
        launch(ctx, Intent(ctx, DuckSendActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }

    private fun launch(ctx: Context, i: Intent) {
        // Allowed from the background: a bound accessibility service, or a visible overlay with "Display over other apps".
        try {
            ctx.startActivity(i)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not open MyDesk", e)
            Toast.makeText(ctx.applicationContext, "Could not open MyDesk", Toast.LENGTH_SHORT).show()
        }
    }
}

/** The fonts and colours of the menu in the current skin. */
private class Look(val t: MyDeskTokens, val body: Typeface, val strong: Typeface)

/** The parts of the menu whose change needs a rebuild (the transfer's text updates in place). */
private data class MenuKey(val state: DuckState?, val transfer: Boolean, val transferControls: Boolean)

private enum class Kind { Stop, Tonal, Secondary }

/**
 * The duck's overlay window. Closed, the window is exactly the duck (56 dp),
 * docked with [PEEK_HIDDEN] of it past the left or right edge. Open, it grows
 * to hold the fully shown duck and the menu card beside it, and watches for
 * outside touches to close. FLAG_NOT_FOCUSABLE (which implies
 * NOT_TOUCH_MODAL) means touches outside it always reach the app below.
 */
private class DuckOverlay(val host: Context, private val accessibility: Boolean) {

    private val ui: Context = uiContext(host, accessibility)
    private val wm: WindowManager? = ui.getSystemService(WindowManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private val density = ui.resources.displayMetrics.density
    private val size = dp(DUCK_DP)
    private val slop = ViewConfiguration.get(ui).scaledTouchSlop

    private var root: DuckRoot? = null
    private var lp: WindowManager.LayoutParams? = null
    private var duck: DuckView? = null
    private var card: View? = null
    private var menuOpen = false
    private var menuKey: MenuKey? = null
    private var state: DuckState? = null
    private var transfer: TransferSummary? = null
    private var lookCache: Look? = null

    // The transfer block of the open menu, updated in place.
    private var transferTitle: TextView? = null
    private var transferText: TextView? = null
    private var transferBar: BarView? = null
    private var pauseButton: TextView? = null

    private var right = true
    private var yFrac = 0.35f
    private var screenW = 0
    private var topLimit = 0
    private var bottomLimit = 0
    private var reduced = false

    private var dragging = false
    private var downX = 0f
    private var downY = 0f
    private var dragX = 0
    private var dragY = 0
    private var snap: ValueAnimator? = null
    private var wave: ValueAnimator? = null
    private var beats = 0

    private val fadeTask = Runnable { fade() }
    private val beatTask = Runnable { beat() }
    private val unblink = Runnable { duck?.blink = false }

    val isShowing: Boolean get() = root != null

    fun show(s: DuckState, t: TransferSummary?) {
        val old = state
        state = s
        transfer = t
        if (root == null) {
            attach()
            return
        }
        val d = duck
        if (old?.theme != s.theme && d != null) style(d)
        d?.controlled = s.control
        d?.progress = progressOf(t)
        describe()
        // Control starting or stopping brings the duck back to full strength.
        if (old?.control != s.control) wake()
        if (menuOpen) syncMenu()
    }

    fun setTransfer(t: TransferSummary?) {
        if (root == null) return
        transfer = t
        duck?.progress = progressOf(t)
        if (menuOpen) syncMenu()
    }

    fun hide() {
        main.removeCallbacks(fadeTask)
        main.removeCallbacks(beatTask)
        main.removeCallbacks(unblink)
        snap?.cancel()
        snap = null
        wave?.cancel()
        wave = null
        val r = root ?: return
        r.animate().cancel()
        try {
            wm?.removeView(r)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not remove the duck", e)
        }
        root = null
        lp = null
        duck = null
        card = null
        menuOpen = false
        menuKey = null
        clearTransferViews()
    }

    // ---- window -----------------------------------------------------------------

    @SuppressLint("RtlHardcoded", "ClickableViewAccessibility") // x is from the physical left edge; taps go through performClick()
    private fun attach() {
        val w = wm ?: return
        val s = state ?: return
        reduced = AppSettings.isReducedMotion(host)
        right = AppSettings.duckRight()
        yFrac = AppSettings.duckY()
        measureScreen()

        val d = DuckView(ui)
        style(d)
        d.facingLeft = right
        d.controlled = s.control
        d.progress = progressOf(transfer)
        d.isClickable = true
        d.setOnClickListener { if (menuOpen) closeMenu() else openMenu() }
        d.setOnTouchListener { v, ev -> onDuckTouch(v, ev) }

        val r = DuckRoot(ui, onOutside = { closeMenu() }, onConfig = { main.post { onConfigChanged() } })
        r.orientation = LinearLayout.HORIZONTAL
        // The window's geometry is physical left/right, whatever the language.
        r.layoutDirection = View.LAYOUT_DIRECTION_LTR
        r.clipChildren = false
        r.clipToPadding = false
        r.addView(d, LinearLayout.LayoutParams(size, size))

        val type = if (accessibility) {
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY
        } else {
            WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY
        }
        val p = WindowManager.LayoutParams(
            size,
            size,
            type,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or
                WindowManager.LayoutParams.FLAG_NOT_TOUCH_MODAL or
                WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or
                WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
                WindowManager.LayoutParams.FLAG_HARDWARE_ACCELERATED,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.LEFT
            title = "MyDesk duck"
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                // Screen coordinates: not pushed around by the bars or the camera cutout.
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                setFitInsetsTypes(0)
            } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        // It slides in from past the edge (or just appears with reduced motion).
        p.x = if (reduced) dockedX() else if (right) screenW else -size
        p.y = duckY()
        root = r
        lp = p
        duck = d
        try {
            w.addView(r, p)
        } catch (e: RuntimeException) {
            // BadTokenException, or "Display over other apps" was just revoked.
            Log.w(TAG, "could not show the duck", e)
            root = null
            lp = null
            duck = null
            return
        }
        describe()
        animateX(dockedX())
        scheduleFade()
        beats = 0
        scheduleBeat(HELLO_MS)
    }

    private fun push() {
        val r = root ?: return
        val p = lp ?: return
        try {
            wm?.updateViewLayout(r, p)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not move the duck", e)
        }
    }

    private fun onConfigChanged() {
        if (root == null) return
        // Rotation: close the menu and dock again at the same relative height.
        if (menuOpen) closeMenu()
        measureScreen()
        lp?.x = dockedX()
        lp?.y = duckY()
        push()
        // "Automatic" follows the system dark mode, which is a configuration change too.
        DuckBubble.refresh()
    }

    // ---- geometry ---------------------------------------------------------------

    private fun dp(v: Float): Int = (v * density).roundToInt()

    private fun hidden(): Int = (size * PEEK_HIDDEN).roundToInt()

    private fun dockedX(): Int = if (right) screenW - size + hidden() else -hidden()

    private fun maxY(): Int = max(topLimit, bottomLimit - size)

    private fun duckY(): Int = topLimit + (yFrac.coerceIn(0f, 1f) * (maxY() - topLimit)).roundToInt()

    private fun measureScreen() {
        val real = DisplayUtil.realSize(ui)
        screenW = real.width
        val (top, bottom) = barInsets(real.width, real.height)
        // Never over the status bar (or the navigation bar).
        topLimit = top + dp(8f)
        bottomLimit = real.height - bottom - dp(8f)
    }

    /** Status bar (with the top cutout) and navigation bar heights in px. */
    @SuppressLint("DiscouragedApi", "InternalInsetResource")
    private fun barInsets(width: Int, height: Int): Pair<Int, Int> {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            try {
                val insets = wm?.currentWindowMetrics?.windowInsets?.getInsetsIgnoringVisibility(
                    WindowInsets.Type.statusBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.navigationBars(),
                )
                if (insets != null && insets.top > 0) return insets.top to insets.bottom
            } catch (e: RuntimeException) {
                Log.w(TAG, "window metrics unavailable", e)
            }
        }
        val res = ui.resources
        fun dimen(name: String): Int {
            val id = res.getIdentifier(name, "dimen", "android")
            return if (id != 0) res.getDimensionPixelSize(id) else 0
        }
        val status = dimen("status_bar_height").coerceAtLeast(dp(24f))
        // In landscape the navigation bar is usually at a side, not the bottom.
        val nav = if (height >= width) dimen("navigation_bar_height") else 0
        return status to nav
    }

    // ---- touch ------------------------------------------------------------------

    private fun onDuckTouch(v: View, ev: MotionEvent): Boolean {
        val p = lp ?: return false
        when (ev.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = ev.rawX
                downY = ev.rawY
                dragging = false
                v.isPressed = true
                wake()
            }
            MotionEvent.ACTION_MOVE -> {
                val dx = ev.rawX - downX
                val dy = ev.rawY - downY
                if (!dragging && !menuOpen && hypot(dx, dy) > slop) {
                    dragging = true
                    v.isPressed = false
                    snap?.cancel()
                    // Start from here so the duck does not jump by the slop.
                    downX = ev.rawX
                    downY = ev.rawY
                    dragX = p.x
                    dragY = p.y
                } else if (dragging) {
                    p.x = (dragX + dx).roundToInt().coerceIn(-hidden(), screenW - size + hidden())
                    p.y = (dragY + dy).roundToInt().coerceIn(topLimit, maxY())
                    push()
                }
            }
            MotionEvent.ACTION_UP -> {
                v.isPressed = false
                if (dragging) {
                    dragging = false
                    endDrag()
                } else {
                    v.performClick()
                }
            }
            MotionEvent.ACTION_CANCEL -> {
                v.isPressed = false
                if (dragging) {
                    dragging = false
                    endDrag()
                }
            }
        }
        return true
    }

    /** Snap to the nearer side edge and remember the spot. */
    private fun endDrag() {
        val p = lp ?: return
        right = p.x + size / 2 > screenW / 2
        val range = maxY() - topLimit
        yFrac = if (range > 0) (p.y - topLimit).toFloat() / range else 0f
        AppSettings.setDuckPosition(right, yFrac)
        duck?.facingLeft = right
        animateX(dockedX())
        scheduleFade()
    }

    private fun animateX(to: Int) {
        val p = lp ?: return
        snap?.cancel()
        snap = null
        if (reduced || p.x == to) {
            p.x = to
            push()
            return
        }
        val a = ValueAnimator.ofInt(p.x, to).setDuration(SNAP_MS)
        a.interpolator = DecelerateInterpolator()
        a.addUpdateListener { anim ->
            val q = lp ?: return@addUpdateListener
            q.x = anim.animatedValue as Int
            push()
        }
        snap = a
        a.start()
    }

    // ---- idle: fade, blink, wave ----------------------------------------------------

    private fun scheduleFade() {
        main.removeCallbacks(fadeTask)
        if (root != null && !menuOpen) main.postDelayed(fadeTask, IDLE_MS)
    }

    private fun fade() {
        val r = root ?: return
        if (menuOpen || dragging) return
        // Under control it stays more visible: the red rim is the safety cue.
        val target = if (state?.control == true) 0.85f else 0.6f
        r.animate().alpha(target).setDuration(if (reduced) 0L else FADE_MS).start()
    }

    private fun wake() {
        val r = root ?: return
        r.animate().cancel()
        r.alpha = 1f
        scheduleFade()
    }

    private fun scheduleBeat(delayMs: Long) {
        main.removeCallbacks(beatTask)
        if (!reduced && root != null) main.postDelayed(beatTask, delayMs)
    }

    /** Every few seconds a blink; every third beat (and on arrival) a wave with a little hop. */
    private fun beat() {
        val d = duck ?: return
        beats++
        if (beats % 3 == 1) {
            waveOnce()
        } else {
            d.blink = true
            main.postDelayed(unblink, BLINK_MS)
        }
        scheduleBeat(BEAT_MS)
    }

    private fun waveOnce() {
        if (duck == null) return
        wave?.cancel()
        val a = ValueAnimator.ofFloat(0f, 1f, 0.25f, 1f, 0f).setDuration(WAVE_MS)
        a.addUpdateListener { anim -> duck?.wing = anim.animatedValue as Float }
        wave = a
        a.start()
    }

    // ---- look ---------------------------------------------------------------------

    private fun look(): Look {
        val theme = state?.theme ?: ThemeId.Precision
        val cached = lookCache
        if (cached != null && cached.t.id == theme) return cached
        val (body, strong) = when (theme) {
            ThemeId.Precision -> R.font.instrumentsans_regular to R.font.instrumentsans_semibold
            ThemeId.Night -> R.font.geist_regular to R.font.geist_semibold
            ThemeId.Warm -> R.font.figtree_medium to R.font.figtree_bold
        }
        return Look(tokensFor(theme), font(body), font(strong)).also { lookCache = it }
    }

    private fun font(@FontRes id: Int): Typeface = try {
        ui.resources.getFont(id)
    } catch (e: RuntimeException) {
        Log.w(TAG, "font missing", e)
        Typeface.DEFAULT
    }

    private fun style(d: DuckView) {
        val t = look().t
        d.plateColor = t.raised.toArgb()
        d.rimColor = t.ruleStrong.toArgb()
        d.stopColor = t.stop.toArgb()
        d.accentColor = t.accent.toArgb()
        d.invalidate()
    }

    private fun describe() {
        val d = duck ?: return
        val s = state ?: return
        d.contentDescription = if (s.control) {
            "${s.peerName} is in control of this phone. MyDesk menu"
        } else {
            "MyDesk menu, connected to ${s.peerName}"
        }
    }

    private fun progressOf(t: TransferSummary?): Float = if (t == null || t.percent < 0) -1f else t.percent / 100f

    // ---- menu -----------------------------------------------------------------------

    private fun openMenu() {
        if (root == null || state == null) return
        menuOpen = true
        snap?.cancel()
        snap = null
        main.removeCallbacks(fadeTask)
        root?.animate()?.cancel()
        root?.alpha = 1f
        rebuildMenu()
        val c = card ?: return
        if (!reduced) {
            c.alpha = 0f
            c.scaleX = 0.94f
            c.scaleY = 0.94f
            c.animate().alpha(1f).scaleX(1f).scaleY(1f).setDuration(POP_MS).start()
        }
    }

    private fun closeMenu() {
        if (!menuOpen) return
        menuOpen = false
        menuKey = null
        clearTransferViews()
        val r = root ?: return
        val d = duck ?: return
        val p = lp ?: return
        card?.animate()?.cancel()
        card = null
        r.removeAllViews()
        r.setPadding(0, 0, 0, 0)
        r.addView(d, LinearLayout.LayoutParams(size, size))
        p.width = size
        p.height = size
        p.x = dockedX()
        p.y = duckY()
        p.flags = p.flags and WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH.inv()
        push()
        scheduleFade()
    }

    private fun syncMenu() {
        val key = MenuKey(state, transfer != null, transfer?.controlId != null)
        if (key != menuKey) {
            rebuildMenu()
            return
        }
        val t = transfer ?: return
        transferTitle?.text = t.title
        transferText?.text = t.text
        transferBar?.fraction = progressOf(t)
        pauseButton?.text = if (t.paused) "Resume" else "Pause"
    }

    /** Builds the card and lays out the open window: [duck][card] on the left edge, [card][duck] on the right. */
    private fun rebuildMenu() {
        val r = root ?: return
        val d = duck ?: return
        val p = lp ?: return
        val s = state ?: return
        menuKey = MenuKey(s, transfer != null, transfer?.controlId != null)
        clearTransferViews()
        card?.animate()?.cancel()

        val pad = dp(10f) // room for the card's shadow
        val gap = dp(8f)
        val edge = dp(6f)
        val cardW = min(dp(CARD_DP), screenW - size - gap - 2 * edge - 2 * pad).coerceAtLeast(dp(180f))
        val available = (bottomLimit - topLimit).coerceAtLeast(size)
        val c = buildCard(s, transfer, available)
        c.measure(
            View.MeasureSpec.makeMeasureSpec(cardW, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(available, View.MeasureSpec.AT_MOST),
        )
        val cardH = c.measuredHeight
        // The duck stays where it is; the card shifts up if it would run past the bottom.
        val duckTop = duckY()
        var top = duckTop
        if (top + cardH > bottomLimit) top = bottomLimit - cardH
        if (top < topLimit) top = topLimit
        val duckMargin = (duckTop - top).coerceAtLeast(0)

        r.removeAllViews()
        r.setPadding(pad, pad, pad, pad)
        val duckParams = LinearLayout.LayoutParams(size, size).apply { topMargin = duckMargin }
        val cardParams = LinearLayout.LayoutParams(cardW, ViewGroup.LayoutParams.WRAP_CONTENT)
        if (right) {
            cardParams.rightMargin = gap
            r.addView(c, cardParams)
            r.addView(d, duckParams)
        } else {
            duckParams.rightMargin = gap
            r.addView(d, duckParams)
            r.addView(c, cardParams)
        }
        c.pivotX = if (right) cardW.toFloat() else 0f
        c.pivotY = (duckMargin + size / 2).toFloat()
        card = c

        val width = 2 * pad + size + gap + cardW
        val height = 2 * pad + max(cardH, duckMargin + size)
        p.width = width
        p.height = height
        p.x = if (right) screenW - edge - width + pad else edge - pad
        p.y = top - pad
        p.flags = p.flags or WindowManager.LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH
        push()
    }

    private fun clearTransferViews() {
        transferTitle = null
        transferText = null
        transferBar = null
        pauseButton = null
    }

    private fun buildCard(s: DuckState, tr: TransferSummary?, maxHeight: Int): View {
        val l = look()
        val t = l.t
        val radius = dp(t.shapes.card.value).toFloat()
        val lipPx = dp(t.shapes.cardLip.value)

        val list = LinearLayout(ui).apply {
            orientation = LinearLayout.VERTICAL
            layoutDirection = View.LAYOUT_DIRECTION_LOCALE
            setPadding(dp(8f), dp(12f), dp(8f), dp(10f) + lipPx)
        }

        // Header: who, and what they can do. Red while in control.
        val header = LinearLayout(ui).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(dp(8f), 0, dp(8f), dp(10f))
        }
        val dot = View(ui).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(if (s.control) t.stop.toArgb() else t.swatch(s.peerColor).hue.toArgb())
            }
        }
        header.addView(dot, LinearLayout.LayoutParams(dp(10f), dp(10f)).apply { rightMargin = dp(10f) })
        val who = LinearLayout(ui).apply { orientation = LinearLayout.VERTICAL }
        who.addView(label(s.peerName, 15f, t.ink.toArgb(), l.strong))
        val mode = when {
            s.control -> "Is in control of this phone"
            s.screen -> "Can see your screen"
            else -> "Files only · screen not shared"
        }
        who.addView(
            label(mode, 13f, (if (s.control) t.stopText else t.ink2).toArgb(), if (s.control) l.strong else l.body),
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(2f) },
        )
        header.addView(who, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        list.addView(header)

        if (tr != null) list.addView(transferBlock(l, tr), blockParams())

        if (s.control) {
            list.addView(row(l, "Stop control", ICON_HAND, ICON_HAND_W) {
                closeMenu()
                MyDeskCore.switchToViewOnly()
            })
        }
        // Without files allowed, stopping the screen would end the session: Stop session says that already.
        if (s.screen && s.files) {
            list.addView(row(l, "Stop screen sharing", ICON_MONITOR, 2f) {
                closeMenu()
                MyDeskCore.stopScreenShare()
            })
        }
        if (s.files) {
            list.addView(row(l, "Send files", ICON_UPLOAD, 1.8f) {
                closeMenu()
                DuckBubble.pickFiles(host)
            })
        }
        list.addView(row(l, "Open MyDesk", ICON_OPEN, 2f) {
            closeMenu()
            DuckBubble.openApp(host)
        })

        val stop = button(l, "Stop session", Kind.Stop, 44f) {
            closeMenu()
            MyDeskCore.stopSession()
        }
        list.addView(
            stop,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
                topMargin = dp(8f)
                leftMargin = dp(4f)
                rightMargin = dp(4f)
            },
        )

        val face = rounded(t.raised.toArgb(), radius, t.rule.toArgb().takeIf { t.rule.alpha > 0f }, dp(1f))
        val bg: Drawable = if (lipPx > 0) {
            // Warm Tactile: the card sits on a lip, like its buttons.
            LayerDrawable(arrayOf<Drawable>(rounded(t.ruleStrong.toArgb(), radius), face)).apply {
                setLayerInset(0, 0, lipPx, 0, 0)
                setLayerInset(1, 0, 0, 0, lipPx)
            }
        } else {
            face
        }
        return CappedScroll(ui).apply {
            maxHeightPx = maxHeight
            isVerticalScrollBarEnabled = false
            overScrollMode = View.OVER_SCROLL_NEVER
            background = bg
            // The whole card, lip included (a LayerDrawable's own outline is its first layer: the lip).
            outlineProvider = object : ViewOutlineProvider() {
                override fun getOutline(view: View, outline: Outline) {
                    outline.setRoundRect(0, 0, view.width, view.height, radius)
                }
            }
            clipToOutline = true
            elevation = dp(6f).toFloat()
            addView(list, ViewGroup.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        }
    }

    private fun blockParams() = LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply {
        leftMargin = dp(4f)
        rightMargin = dp(4f)
        bottomMargin = dp(6f)
    }

    /** The active transfer: what, how far, and Pause/Resume + Cancel for the file it shows. */
    private fun transferBlock(l: Look, tr: TransferSummary): View {
        val t = l.t
        val box = LinearLayout(ui).apply {
            orientation = LinearLayout.VERTICAL
            background = rounded(t.sunk.toArgb(), dp(t.shapes.box.value).toFloat())
            setPadding(dp(12f), dp(10f), dp(12f), dp(12f))
        }
        val title = label(tr.title, 14f, t.ink.toArgb(), l.strong)
        // Always two lines tall, so the window keeps its size as the text changes.
        val text = label(tr.text, 12.5f, t.ink2.toArgb(), l.body, lines = 2).apply { minLines = 2 }
        val bar = BarView(ui, t.rule.toArgb(), t.accent.toArgb(), moving = !reduced).apply { fraction = progressOf(tr) }
        box.addView(title)
        box.addView(
            text,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(2f) },
        )
        box.addView(
            bar,
            LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(6f)).apply { topMargin = dp(8f) },
        )
        transferTitle = title
        transferText = text
        transferBar = bar
        if (tr.controlId != null) {
            val actions = LinearLayout(ui).apply { orientation = LinearLayout.HORIZONTAL }
            val pause = button(l, if (tr.paused) "Resume" else "Pause", Kind.Tonal, 36f) {
                // Act on the file shown now (the summary moves on as files finish).
                val now = transfer
                val id = now?.controlId
                if (now != null && id != null) MyDeskCore.fileControl(id, if (now.paused) FileAction.RESUME else FileAction.PAUSE)
            }
            val cancel = button(l, "Cancel", Kind.Secondary, 36f) {
                val id = transfer?.controlId
                if (id != null) MyDeskCore.fileControl(id, FileAction.CANCEL)
            }
            actions.addView(pause, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f).apply { rightMargin = dp(8f) })
            actions.addView(cancel, LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
            box.addView(
                actions,
                LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT).apply { topMargin = dp(10f) },
            )
            pauseButton = pause
        }
        return box
    }

    private fun label(s: String, sizeSp: Float, color: Int, face: Typeface, lines: Int = 1): TextView = TextView(ui).apply {
        text = s
        setTextSize(TypedValue.COMPLEX_UNIT_SP, sizeSp)
        setTextColor(color)
        typeface = face
        maxLines = lines
        ellipsize = TextUtils.TruncateAt.END
        includeFontPadding = false
    }

    private fun row(l: Look, text: String, icon: String, iconStroke: Float, onClick: () -> Unit): View {
        val t = l.t
        return LinearLayout(ui).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            minimumHeight = dp(48f)
            setPadding(dp(10f), 0, dp(10f), 0)
            background = ripple(t.ink.copy(alpha = 0.10f).toArgb(), null, rounded(0xFFFFFFFF.toInt(), dp(t.shapes.row.value).toFloat()))
            isClickable = true
            isFocusable = true
            contentDescription = text
            setOnClickListener { onClick() }
            addView(IconView(ui, icon, iconStroke, t.ink2.toArgb()), LinearLayout.LayoutParams(dp(20f), dp(20f)).apply { marginEnd = dp(12f) })
            addView(label(text, 15f, t.ink.toArgb(), l.body), LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1f))
        }
    }

    /** A button in the skin (MdButton's colours; Warm Tactile's lip). */
    private fun button(l: Look, text: String, kind: Kind, heightDp: Float, onClick: () -> Unit): TextView {
        val t = l.t
        val fill: Int
        val ink: Int
        val border: Int?
        val lipColor: androidx.compose.ui.graphics.Color
        when (kind) {
            Kind.Stop -> {
                fill = t.stop.toArgb(); ink = t.onStop.toArgb(); border = null; lipColor = t.stopLip
            }
            Kind.Tonal -> {
                fill = t.tonalFill.toArgb(); ink = t.tonalInk.toArgb(); border = null; lipColor = t.tonalLip
            }
            Kind.Secondary -> {
                fill = t.secondaryFill.toArgb(); ink = t.ink.toArgb(); border = t.secondaryBorder.toArgb(); lipColor = t.secondaryBorder
            }
        }
        val lipPx = if (lipColor.alpha > 0f) dp((t.shapes.buttonLip.value - 1f).coerceAtLeast(0f)) else 0
        val radius = dp(t.shapes.smallButton.value).toFloat()
        val face = rounded(fill, radius, border, dp(1f))
        val bg: Drawable = if (lipPx > 0) {
            LayerDrawable(arrayOf<Drawable>(rounded(lipColor.toArgb(), radius), face)).apply {
                setLayerInset(0, 0, lipPx, 0, 0)
                setLayerInset(1, 0, 0, 0, lipPx)
            }
        } else {
            face
        }
        return TextView(ui).apply {
            this.text = text
            setTextSize(TypedValue.COMPLEX_UNIT_SP, 15f)
            setTextColor(ink)
            typeface = l.strong
            gravity = Gravity.CENTER
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            includeFontPadding = false
            setHeight(dp(heightDp) + lipPx)
            setPadding(dp(12f), 0, dp(12f), lipPx)
            background = ripple((if (kind == Kind.Stop) 0x33FFFFFF else 0x1F000000), bg, null)
            isClickable = true
            isFocusable = true
            setOnClickListener { onClick() }
        }
    }

    private fun rounded(color: Int, radius: Float, strokeColor: Int? = null, strokePx: Int = 0) = GradientDrawable().apply {
        cornerRadius = radius
        setColor(color)
        if (strokeColor != null && strokePx > 0) setStroke(strokePx, strokeColor)
    }

    private fun ripple(color: Int, content: Drawable?, mask: Drawable?) = RippleDrawable(ColorStateList.valueOf(color), content, mask)

    companion object {
        private const val TAG = "DuckBubble"
        private const val DUCK_DP = 56f
        private const val CARD_DP = 288f

        /** How much of the docked duck is past the edge (its tail side). */
        private const val PEEK_HIDDEN = 0.36f
        private const val IDLE_MS = 3_000L
        private const val FADE_MS = 450L
        private const val SNAP_MS = 240L
        private const val POP_MS = 160L
        private const val HELLO_MS = 500L
        private const val BEAT_MS = 4_500L
        private const val BLINK_MS = 140L
        private const val WAVE_MS = 1_100L

        // Line icons from ui/Icons.kt (24-unit paths), drawn here with plain Views.
        private const val ICON_HAND =
            "M18 11V6a2 2 0 0 0-4 0M14 10V4a2 2 0 0 0-4 0v2M10 10.5V6a2 2 0 0 0-4 0v8M18 8a2 2 0 1 1 4 0v6a8 8 0 0 1-8 8h-2c-2.8 0-4.5-.9-6-2.3l-3.6-3.6a2 2 0 0 1 2.8-2.8L7 15"
        private const val ICON_HAND_W = 1.7f
        private const val ICON_MONITOR = "M5 4h14a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2Z M8 20h8M12 16v4"
        private const val ICON_UPLOAD = "M12 15V3M7 8l5-5 5 5M5 14v5a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2v-5"
        private const val ICON_OPEN = "M5 12h14M13 6l6 6-6 6"

        /** On Android 11+ an application overlay gets a window context (an Application context is not a UI context). */
        private fun uiContext(host: Context, accessibility: Boolean): Context {
            if (!accessibility && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                try {
                    val display = host.getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY)
                    if (display != null) {
                        return host.createDisplayContext(display)
                            .createWindowContext(WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY, null)
                    }
                } catch (e: RuntimeException) {
                    Log.w(TAG, "no window context", e)
                }
            }
            return host
        }
    }
}

/** The window's root: closes the menu on a touch outside it, and reports rotation and dark-mode changes. */
@SuppressLint("ViewConstructor")
private class DuckRoot(ctx: Context, private val onOutside: () -> Unit, private val onConfig: () -> Unit) : LinearLayout(ctx) {
    override fun dispatchTouchEvent(ev: MotionEvent): Boolean {
        if (ev.actionMasked == MotionEvent.ACTION_OUTSIDE) {
            // The touch itself still goes to the app below (FLAG_NOT_TOUCH_MODAL).
            onOutside()
            return true
        }
        return super.dispatchTouchEvent(ev)
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        onConfig()
    }
}

/** The menu's scroll container, never taller than the room between the bars. */
private class CappedScroll(ctx: Context) : ScrollView(ctx) {
    var maxHeightPx = Int.MAX_VALUE

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val mode = View.MeasureSpec.getMode(heightMeasureSpec)
        val given = View.MeasureSpec.getSize(heightMeasureSpec)
        val cap = if (mode == View.MeasureSpec.UNSPECIFIED) maxHeightPx else min(given, maxHeightPx)
        super.onMeasure(widthMeasureSpec, View.MeasureSpec.makeMeasureSpec(cap, View.MeasureSpec.AT_MOST))
    }
}

/** A stroked 24-unit line icon (the same path data as MdIcons). */
@SuppressLint("ViewConstructor")
private class IconView(ctx: Context, data: String, strokeUnits: Float, color: Int) : View(ctx) {
    private val path: Path? = try {
        PathParser.createPathFromPathData(data)
    } catch (e: RuntimeException) {
        null
    }
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        strokeWidth = strokeUnits
        this.color = color
    }

    init {
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val p = path ?: return
        canvas.save()
        canvas.scale(width / 24f, height / 24f)
        canvas.drawPath(p, paint)
        canvas.restore()
    }
}

/** A thin progress bar; [fraction] below 0 is "can't measure yet" (a sliding segment). */
@SuppressLint("ViewConstructor")
private class BarView(ctx: Context, private val track: Int, private val fillColor: Int, private val moving: Boolean) : View(ctx) {
    var fraction = -1f
        set(v) {
            if (field != v) {
                field = v
                invalidate()
            }
        }

    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    private val rect = RectF()
    private var phase = 0.35f

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val w = width.toFloat()
        val h = height.toFloat()
        if (w <= 0f || h <= 0f) return
        val r = h / 2f
        paint.color = track
        rect.set(0f, 0f, w, h)
        canvas.drawRoundRect(rect, r, r, paint)
        paint.color = fillColor
        if (fraction >= 0f) {
            if (fraction > 0f) {
                rect.set(0f, 0f, max(h, w * fraction.coerceIn(0f, 1f)), h)
                canvas.drawRoundRect(rect, r, r, paint)
            }
        } else {
            val seg = w * 0.3f
            val x = (w + seg) * phase - seg
            rect.set(max(0f, x), 0f, min(w, x + seg), h)
            if (rect.width() > 0f) canvas.drawRoundRect(rect, r, r, paint)
            if (moving) {
                phase = (phase + 0.012f) % 1f
                postInvalidateOnAnimation()
            }
        }
    }
}

/**
 * "Send files" from the duck: an invisible activity that opens the system
 * picker and hands the files to MyDeskCore.sendUris. The read grants live as
 * long as this activity, so it stays (moved to the back, out of the way)
 * until the core has opened every file, then finishes.
 */
class DuckSendActivity : ComponentActivity() {
    private val scope = MainScope()
    private val pick = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { uris -> onPicked(uris) }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        AppSettings.init(this)
        // No MyDesk screen may be open: core messages ("Could not read …") become toasts.
        scope.launch { MyDeskCore.messages.collect { Toast.makeText(applicationContext, it, Toast.LENGTH_LONG).show() } }
        if (savedInstanceState == null) {
            try {
                pick.launch(arrayOf("*/*"))
            } catch (e: RuntimeException) {
                Log.w(TAG, "no file picker", e)
                Toast.makeText(applicationContext, "No file picker on this phone", Toast.LENGTH_LONG).show()
                finish()
            }
        }
    }

    private fun onPicked(uris: List<Uri>) {
        if (uris.isEmpty() || !MyDeskCore.sendUris(uris)) {
            finish()
            return
        }
        moveTaskToBack(true)
        scope.launch {
            withTimeoutOrNull(OPEN_TIMEOUT_MS) {
                MyDeskCore.outgoing.first { b -> b == null || !b.preparing || b.error != null }
            }
            finish()
        }
    }

    override fun onDestroy() {
        scope.cancel()
        super.onDestroy()
    }

    private companion object {
        const val TAG = "DuckSendActivity"

        /** Cloud files may download before they open; past this the grants go. */
        const val OPEN_TIMEOUT_MS = 120_000L
    }
}
