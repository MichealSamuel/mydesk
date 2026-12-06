package app.mydesk.control

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.ComponentName
import android.content.Context
import android.graphics.Path
import android.graphics.PixelFormat
import android.graphics.PointF
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.View
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import app.mydesk.AppSettings
import app.mydesk.DisplayUtil
import app.mydesk.core.MyDeskCore
import app.mydesk.core.Peer
import app.mydesk.core.RemoteInput
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.sign

/**
 * "MyDesk control": turns controller input into gestures and global actions,
 * and shows the red "<PC> is in control [Stop]" pill as an accessibility
 * overlay (TYPE_ACCESSIBILITY_OVERLAY needs no SYSTEM_ALERT_WINDOW).
 *
 * Input is only acted on while MyDeskCore reports a Sharing session with
 * control granted (checked in MyDeskCore.dispatch). All methods run on the
 * main thread.
 */
class ControlService : AccessibilityService() {

    private val main = Handler(Looper.getMainLooper())

    // Left-button / primary-touch state.
    private var down = false
    private var downPt = PointF()
    private var lastPt: PointF? = null
    private var stroke: GestureDescription.StrokeDescription? = null
    private var strokeEnd = PointF()
    private var inFlight = false
    private var inFlightContinues = false
    private val pending = ArrayList<PointF>()
    private var pendingUp = false
    private var prevButtons = 0

    private var pill: View? = null
    private var pillKey: String? = null

    private var gestureSeq = 0

    private val longPress = Runnable {
        if (down && stroke == null) startStroke(null)
    }

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        setControlled(MyDeskCore.controllingPeer())
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    override fun onUnbind(intent: android.content.Intent?): Boolean {
        teardown()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        teardown()
        super.onDestroy()
    }

    private fun teardown() {
        if (instance === this) instance = null
        main.removeCallbacks(longPress)
        hidePill()
    }

    // ---- input ---------------------------------------------------------------

    fun onRemoteInput(input: RemoteInput) {
        when (input) {
            is RemoteInput.Pointer -> onPointer(input.x, input.y, input.buttons)
            is RemoteInput.Touch -> if (input.id == 0) {
                val buttons = when (input.action) {
                    "Down", "Move" -> RemoteInput.BUTTON_LEFT
                    else -> 0
                }
                onPointer(input.x, input.y, buttons)
            }
            is RemoteInput.Wheel -> onWheel(input.dx, input.dy)
            is RemoteInput.Text -> appendText(input.text)
            is RemoteInput.Key -> if (input.down) onKey(input.usage)
            is RemoteInput.GlobalAction -> onGlobal(input.action)
        }
    }

    private fun toScreen(x: Int, y: Int): PointF {
        val size = DisplayUtil.realSize(this)
        val fx = x.coerceIn(0, RemoteInput.COORD_MAX).toFloat() / RemoteInput.COORD_MAX
        val fy = y.coerceIn(0, RemoteInput.COORD_MAX).toFloat() / RemoteInput.COORD_MAX
        return PointF(fx * (size.width - 1), fy * (size.height - 1))
    }

    private fun onPointer(x: Int, y: Int, buttons: Int) {
        val p = toScreen(x, y)
        val pressed = buttons and prevButtons.inv()
        prevButtons = buttons
        // Right click = Back, middle click = Home (like most phone mirroring tools).
        if (pressed and RemoteInput.BUTTON_RIGHT != 0) performGlobalAction(GLOBAL_ACTION_BACK)
        if (pressed and RemoteInput.BUTTON_MIDDLE != 0) performGlobalAction(GLOBAL_ACTION_HOME)

        val left = buttons and RemoteInput.BUTTON_LEFT != 0
        when {
            left && !down -> {
                down = true
                downPt = p
                main.postDelayed(longPress, LONG_PRESS_MS)
            }
            left && down -> {
                if (stroke != null) {
                    pending.add(p)
                    flush()
                } else if (!inFlight && hypot(p.x - downPt.x, p.y - downPt.y) > TOUCH_SLOP_PX) {
                    main.removeCallbacks(longPress)
                    startStroke(p)
                }
            }
            !left && down -> {
                down = false
                main.removeCallbacks(longPress)
                if (stroke != null) {
                    pending.add(p)
                    pendingUp = true
                    flush()
                } else {
                    tap(downPt)
                }
            }
        }
        lastPt = p
    }

    private fun tap(p: PointF) {
        val path = Path().apply { moveTo(p.x, p.y) }
        dispatch(GestureDescription.StrokeDescription(path, 0, TAP_MS), continues = false)
    }

    /** First stroke of a drag or long press; the pointer stays down (API 26 willContinue). */
    private fun startStroke(to: PointF?) {
        val path = Path().apply {
            moveTo(downPt.x, downPt.y)
            if (to != null) lineTo(to.x, to.y)
        }
        val s = GestureDescription.StrokeDescription(path, 0, SEGMENT_MS, true)
        stroke = s
        strokeEnd = to ?: downPt
        dispatch(s, continues = true)
    }

    /** Continue the held stroke with the queued points once the previous segment finished. */
    private fun flush() {
        val prev = stroke ?: return
        if (inFlight || (pending.isEmpty() && !pendingUp)) return
        val path = Path().apply {
            moveTo(strokeEnd.x, strokeEnd.y)
            pending.forEach { lineTo(it.x, it.y) }
        }
        val end = pending.lastOrNull() ?: strokeEnd
        pending.clear()
        val continues = !pendingUp
        pendingUp = false
        val next = prev.continueStroke(path, 0, SEGMENT_MS, continues)
        stroke = if (continues) next else null
        strokeEnd = end
        dispatch(next, continues)
    }

    private fun dispatch(s: GestureDescription.StrokeDescription, continues: Boolean) {
        val g = GestureDescription.Builder().addStroke(s).build()
        // A new dispatch cancels the previous gesture; its late callbacks must
        // not touch the state of this one.
        val seq = ++gestureSeq
        inFlight = true
        inFlightContinues = continues
        val ok = dispatchGesture(g, object : GestureResultCallback() {
            override fun onCompleted(gestureDescription: GestureDescription?) {
                if (seq != gestureSeq) return
                inFlight = false
                flush()
            }

            override fun onCancelled(gestureDescription: GestureDescription?) {
                if (seq != gestureSeq) return
                inFlight = false
                if (inFlightContinues) resetStroke()
            }
        }, main)
        if (!ok) {
            inFlight = false
            resetStroke()
        }
    }

    private fun resetStroke() {
        stroke = null
        pending.clear()
        pendingUp = false
    }

    private fun onWheel(dx: Int, dy: Int) {
        if (down || stroke != null || inFlight) return
        val size = DisplayUtil.realSize(this)
        val from = lastPt ?: PointF(size.width / 2f, size.height / 2f)
        // Wheel deltas: 120 per notch (smaller values count as one notch).
        fun notches(v: Int): Float = if (abs(v) >= WHEEL_NOTCH) v.toFloat() / WHEEL_NOTCH else sign(v.toFloat())
        val stepY = size.height * 0.12f
        val stepX = size.width * 0.12f
        // Wheel up (dy > 0) shows earlier content: the finger moves down.
        val toY = (from.y + notches(dy) * stepY).coerceIn(1f, size.height - 2f)
        val toX = (from.x - notches(dx) * stepX).coerceIn(1f, size.width - 2f)
        if (abs(toY - from.y) < 1f && abs(toX - from.x) < 1f) return
        val path = Path().apply {
            moveTo(from.x, from.y)
            lineTo(toX, toY)
        }
        dispatch(GestureDescription.StrokeDescription(path, 0, SCROLL_MS), continues = false)
    }

    private fun onGlobal(action: String) {
        when (action) {
            "Back" -> performGlobalAction(GLOBAL_ACTION_BACK)
            "Home" -> performGlobalAction(GLOBAL_ACTION_HOME)
            "Recents" -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            "Notifications" -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
            "Lock" -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN)
            }
            "VolumeUp" -> adjustVolume(AudioManager.ADJUST_RAISE)
            "VolumeDown" -> adjustVolume(AudioManager.ADJUST_LOWER)
        }
    }

    private fun adjustVolume(direction: Int) {
        getSystemService(AudioManager::class.java)
            ?.adjustStreamVolume(AudioManager.STREAM_MUSIC, direction, AudioManager.FLAG_SHOW_UI)
    }

    private fun focusedEditable(): AccessibilityNodeInfo? {
        val node = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            ?: findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
        return node?.takeIf { it.isEditable }
    }

    private fun currentText(node: AccessibilityNodeInfo): String =
        if (node.isShowingHintText) "" else node.text?.toString().orEmpty()

    private fun setText(node: AccessibilityNodeInfo, text: String) {
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        }
        if (node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
            val sel = Bundle().apply {
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, text.length)
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, text.length)
            }
            node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
        }
    }

    /** Text input: append to the focused field (ACTION_SET_TEXT replaces, so read first). */
    private fun appendText(text: String) {
        val node = focusedEditable() ?: return
        setText(node, currentText(node) + text)
    }

    /** A few editing keys (HID usages); the rest of the keyboard is Phase 1. */
    private fun onKey(usage: Int) {
        when (usage) {
            HID_BACKSPACE -> focusedEditable()?.let { n ->
                val t = currentText(n)
                if (t.isNotEmpty()) setText(n, t.dropLast(1))
            }
            HID_ENTER -> if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                focusedEditable()?.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
            }
            HID_ESCAPE -> performGlobalAction(GLOBAL_ACTION_BACK)
        }
    }

    // ---- "being controlled" pill --------------------------------------------

    /** Show the pill for [peer], or hide it when null. */
    fun setControlled(peer: Peer?) {
        if (peer == null) hidePill() else showPill(peer)
    }

    private fun dp(v: Float): Int =
        TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, v, resources.displayMetrics).toInt()

    private fun showPill(peer: Peer) {
        val theme = AppSettings.currentThemeId(this)
        val key = "${peer.id}/${peer.name}/${peer.color}/$theme"
        if (pill != null && pillKey == key) return
        hidePill()
        val wm = getSystemService(WindowManager::class.java) ?: return
        val style = PillStyle.of(theme)
        val row = ControlPill.build(this, style, peer.name, peer.color) { MyDeskCore.stopSession() }
        val width = (resources.displayMetrics.widthPixels - dp(32f)).coerceAtMost(dp(480f))
        val lp = WindowManager.LayoutParams(
            width,
            WindowManager.LayoutParams.WRAP_CONTENT,
            WindowManager.LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN,
            PixelFormat.TRANSLUCENT,
        ).apply {
            gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
            // Below the status bar / camera cutout.
            y = dp(36f)
        }
        try {
            wm.addView(row, lp)
            pill = row
            pillKey = key
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not show overlay", e)
        }
    }

    private fun hidePill() {
        val v = pill ?: return
        try {
            getSystemService(WindowManager::class.java)?.removeView(v)
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not remove overlay", e)
        }
        pill = null
        pillKey = null
    }

    companion object {
        private const val TAG = "ControlService"
        private const val LONG_PRESS_MS = 350L
        private const val TAP_MS = 40L
        private const val SEGMENT_MS = 16L
        private const val SCROLL_MS = 160L
        private const val TOUCH_SLOP_PX = 12f
        private const val WHEEL_NOTCH = 120
        private const val HID_ENTER = 0x28
        private const val HID_ESCAPE = 0x29
        private const val HID_BACKSPACE = 0x2A

        @Volatile
        var instance: ControlService? = null
            private set

        /** True if the user switched "MyDesk control" on in Accessibility settings. */
        fun isEnabled(ctx: Context): Boolean {
            val me = ComponentName(ctx, ControlService::class.java)
            val enabled = Settings.Secure.getString(ctx.contentResolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES)
                ?: return false
            return enabled.split(':').any { ComponentName.unflattenFromString(it) == me }
        }

    }
}
