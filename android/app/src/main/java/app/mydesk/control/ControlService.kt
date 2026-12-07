package app.mydesk.control

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.accessibilityservice.InputMethod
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
import android.os.SystemClock
import android.provider.Settings
import android.text.InputType
import android.util.Log
import android.util.TypedValue
import android.view.Gravity
import android.view.KeyCharacterMap
import android.view.KeyEvent
import android.view.View
import android.view.WindowManager
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import android.view.inputmethod.EditorInfo
import androidx.annotation.RequiresApi
import app.mydesk.AppSettings
import app.mydesk.DisplaySize
import app.mydesk.DisplayUtil
import app.mydesk.core.MyDeskCore
import app.mydesk.core.Peer
import app.mydesk.core.RemoteInput
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.roundToInt
import kotlin.math.sign

/**
 * "MyDesk control": turns controller input into gestures, keys and text, and
 * shows the red "<PC> is in control [Stop]" pill as an accessibility overlay
 * (TYPE_ACCESSIBILITY_OVERLAY needs no SYSTEM_ALERT_WINDOW).
 *
 * Pointer input is streamed, never waiting for gesture callbacks: a press
 * dispatches a held stroke at once (willContinue), moves are coalesced into
 * 16-50 ms continuation segments that the system queues behind each other,
 * and the release ends the chain. So taps land on release, a held press is a
 * real long press, and a drag released while moving flings like a finger.
 *
 * Text and editing keys go through this service's own input method on
 * Android 13+ (flagInputMethodEditor), with ACTION_SET_TEXT as the fallback.
 *
 * Input is only acted on while MyDeskCore reports a Sharing session with
 * control granted (checked in MyDeskCore.dispatch). All methods run on the
 * main thread.
 */
class ControlService : AccessibilityService() {

    private val main = Handler(Looper.getMainLooper())

    private var screen: DisplaySize? = null
    private var prevButtons = 0
    private var hover: PointF? = null

    // The held stroke chain of the left button / primary touch.
    private var down = false
    private var chain = 0
    private var started = false
    private var upPending = false
    private var broken = false
    private var moved = false
    private var downPt = PointF()
    private var stroke: GestureDescription.StrokeDescription? = null
    private var strokeEnd = PointF()
    private val pending = ArrayList<PointF>()
    private var lastFlushAt = 0L

    /** When the injected events queued so far end (uptime ms), as estimated here. */
    private var queuedUntil = 0L
    private var flushPosted = false
    private val flushTask = Runnable {
        flushPosted = false
        flush(final = false)
    }
    private val startTask = Runnable { startChain() }

    // Wheel notches waiting to become one scroll swipe.
    private var wheelX = 0f
    private var wheelY = 0f
    private var wheelPosted = false
    private val wheelTask = Runnable {
        wheelPosted = false
        fireWheel()
    }

    // Fallback typing (ACTION_SET_TEXT) is coalesced per main-loop turn.
    private val typed = StringBuilder()
    private var typingPosted = false
    private val typingTask = Runnable {
        typingPosted = false
        flushTypedFallback()
    }

    private var pill: View? = null
    private var pillKey: String? = null

    override fun onServiceConnected() {
        super.onServiceConnected()
        instance = this
        setControlled(MyDeskCore.controllingPeer())
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    override fun onConfigurationChanged(newConfig: android.content.res.Configuration) {
        super.onConfigurationChanged(newConfig)
        screen = null
    }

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
        main.removeCallbacks(flushTask)
        main.removeCallbacks(startTask)
        main.removeCallbacks(wheelTask)
        main.removeCallbacks(typingTask)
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
            is RemoteInput.Text -> typeText(input.text)
            is RemoteInput.Key -> if (input.down) onKey(input.usage, input.mods)
            is RemoteInput.GlobalAction -> onGlobal(input.action)
        }
    }

    private fun size(): DisplaySize = screen ?: DisplayUtil.realSize(this).also { screen = it }

    /** Whole pixels, so a continued stroke starts exactly where the last one ended. */
    private fun toScreen(x: Int, y: Int): PointF {
        val s = size()
        val fx = x.coerceIn(0, RemoteInput.COORD_MAX).toFloat() / RemoteInput.COORD_MAX
        val fy = y.coerceIn(0, RemoteInput.COORD_MAX).toFloat() / RemoteInput.COORD_MAX
        return PointF((fx * (s.width - 1)).roundToInt().toFloat(), (fy * (s.height - 1)).roundToInt().toFloat())
    }

    private fun onPointer(x: Int, y: Int, buttons: Int) {
        val left = buttons and RemoteInput.BUTTON_LEFT != 0
        if (left && !down) screen = null // re-read the size (rotation) at the start of each press
        val p = toScreen(x, y)
        val pressed = buttons and prevButtons.inv()
        prevButtons = buttons
        // Right click = Back, middle click = Home (like most phone mirroring tools).
        if (pressed and RemoteInput.BUTTON_RIGHT != 0) performGlobalAction(GLOBAL_ACTION_BACK)
        if (pressed and RemoteInput.BUTTON_MIDDLE != 0) performGlobalAction(GLOBAL_ACTION_HOME)

        when {
            left && !down -> pointerDown(p)
            left && down -> pointerMove(p)
            !left && down -> pointerUp(p)
            else -> hover = p
        }
    }

    private fun pointerDown(p: PointF) {
        // A chain still waiting to start (very fast clicks) goes first.
        if (!started && (down || upPending)) {
            main.removeCallbacks(startTask)
            startChain()
        }
        wheelX = 0f
        wheelY = 0f
        main.removeCallbacks(wheelTask)
        wheelPosted = false
        main.removeCallbacks(flushTask)
        flushPosted = false

        down = true
        chain++
        started = false
        upPending = false
        broken = false
        moved = false
        downPt = p
        hover = p
        stroke = null
        strokeEnd = p
        pending.clear()
        // A new gesture cancels one still playing, so let the queued one end first.
        val wait = queuedUntil - SystemClock.uptimeMillis()
        if (wait > 0) main.postDelayed(startTask, wait + 2) else startChain()
    }

    /** Puts the finger down at [downPt] and keeps it there (willContinue). */
    private fun startChain() {
        if (started) return
        started = true
        val s = try {
            GestureDescription.StrokeDescription(pathAt(downPt), 0, DOWN_MS, true)
        } catch (e: RuntimeException) {
            Log.w(TAG, "bad stroke", e)
            broken = true
            null
        }
        val now = SystemClock.uptimeMillis()
        if (s != null) {
            stroke = s
            strokeEnd = downPt
            lastFlushAt = now
            queuedUntil = now + DOWN_MS
            dispatchSegment(s, chain)
        }
        if (upPending) {
            finishChain()
        } else if (pending.isNotEmpty()) {
            scheduleFlush()
        }
    }

    private fun pointerMove(p: PointF) {
        hover = p
        if (!moved && hypot(p.x - downPt.x, p.y - downPt.y) > TAP_SLOP_PX) moved = true
        val last = pending.lastOrNull() ?: strokeEnd
        if (p.x == last.x && p.y == last.y) return
        pending.add(p)
        if (started && !broken) scheduleFlush()
    }

    private fun pointerUp(p: PointF) {
        down = false
        hover = p
        val last = pending.lastOrNull() ?: strokeEnd
        if (p.x != last.x || p.y != last.y) pending.add(p)
        if (!started) {
            upPending = true // startChain() finishes it
            return
        }
        finishChain()
    }

    private fun finishChain() {
        upPending = false
        main.removeCallbacks(flushTask)
        flushPosted = false
        if (!broken) flush(final = true)
        // The held stroke was cancelled (say, a finger touched the phone): a click still clicks.
        if (broken && !moved) tap(downPt)
        stroke = null
        pending.clear()
    }

    /** Coalesce moves: at most one continuation segment every [SEGMENT_MIN_MS]. */
    private fun scheduleFlush() {
        if (flushPosted) return
        flushPosted = true
        val wait = (lastFlushAt + SEGMENT_MIN_MS - SystemClock.uptimeMillis()).coerceAtLeast(0L)
        main.postDelayed(flushTask, wait)
    }

    /**
     * Sends the queued points as the next segment of the held stroke, without
     * waiting for the previous one: the system plays continuations back to
     * back. [final] lifts the finger at the end.
     */
    private fun flush(final: Boolean) {
        val prev = stroke ?: return
        if (broken) return
        if (!final && pending.isEmpty()) return
        val now = SystemClock.uptimeMillis()
        val path = Path().apply {
            moveTo(strokeEnd.x, strokeEnd.y)
            pending.forEach { lineTo(it.x, it.y) }
        }
        val end = pending.lastOrNull() ?: strokeEnd
        val stationary = pending.isEmpty()
        pending.clear()
        val lag = queuedUntil - now
        val duration = when {
            // Lift right away: the time since the last move decides whether it flings.
            stationary -> UP_MS
            // Fell behind (a burst of moves): catch up.
            lag > MAX_LAG_MS -> SEGMENT_CATCHUP_MS
            // Same pace as the mouse, so the velocity at release is right.
            else -> (now - lastFlushAt).coerceIn(SEGMENT_MIN_MS, SEGMENT_MAX_MS)
        }
        val next = try {
            prev.continueStroke(path, 0, duration, !final)
        } catch (e: RuntimeException) {
            Log.w(TAG, "continueStroke failed", e)
            broken = true
            return
        }
        lastFlushAt = now
        queuedUntil = max(queuedUntil, now) + duration
        strokeEnd = end
        stroke = if (final) null else next
        dispatchSegment(next, chain)
    }

    private fun dispatchSegment(s: GestureDescription.StrokeDescription, id: Int) {
        val g = GestureDescription.Builder().addStroke(s).build()
        val ok = dispatchGesture(g, object : GestureResultCallback() {
            override fun onCancelled(gestureDescription: GestureDescription?) {
                if (id == chain) broken = true
            }
        }, main)
        if (!ok && id == chain) broken = true
    }

    private fun tap(p: PointF) {
        val s = GestureDescription.StrokeDescription(pathAt(p), 0, TAP_MS)
        val g = GestureDescription.Builder().addStroke(s).build()
        queuedUntil = SystemClock.uptimeMillis() + TAP_MS
        dispatchGesture(g, null, null)
    }

    private fun pathAt(p: PointF) = Path().apply { moveTo(p.x, p.y) }

    /**
     * Wheel: a short swipe per batch of notches, ending with a still hold so
     * the list does not fling (each notch scrolls about a tenth of the screen).
     * Positive dy scrolls up (content moves down), positive dx moves content right.
     */
    private fun onWheel(dx: Int, dy: Int) {
        if (down) return
        // Whole notches; also accept Windows-style multiples of 120.
        fun notches(v: Int): Float = if (abs(v) >= WHEEL_DELTA) v.toFloat() / WHEEL_DELTA else v.toFloat()
        wheelX = (wheelX + notches(dx)).coerceIn(-MAX_NOTCHES, MAX_NOTCHES)
        wheelY = (wheelY + notches(dy)).coerceIn(-MAX_NOTCHES, MAX_NOTCHES)
        if (wheelPosted) return
        wheelPosted = true
        // Never cut a swipe that is still playing: queue behind it.
        main.postDelayed(wheelTask, (queuedUntil - SystemClock.uptimeMillis()).coerceAtLeast(0L))
    }

    private fun fireWheel() {
        val nx = wheelX
        val ny = wheelY
        wheelX = 0f
        wheelY = 0f
        if (down || (nx == 0f && ny == 0f)) return
        screen = null
        val s = size()
        val w = s.width.toFloat()
        val h = s.height.toFloat()
        // Apps eat their touch slop (8 dp by default) before scrolling starts.
        val slop = TOUCH_SLOP_DP * resources.displayMetrics.density
        fun finger(n: Float, step: Float): Float = if (n == 0f) 0f else n * step + sign(n) * slop
        val from = hover ?: PointF(w / 2f, h / 2f)
        // Stay clear of the status bar and the gesture navigation area.
        val (x0, x1) = fit(from.x, finger(nx, w * WHEEL_STEP_X), w * 0.06f, w * 0.94f)
        val (y0, y1) = fit(from.y, finger(ny, h * WHEEL_STEP_Y), h * 0.10f, h * 0.90f)
        val a = PointF(x0.roundToInt().toFloat(), y0.roundToInt().toFloat())
        val b = PointF(x1.roundToInt().toFloat(), y1.roundToInt().toFloat())
        if (a.x == b.x && a.y == b.y) return
        val id = ++chain
        try {
            val move = GestureDescription.StrokeDescription(Path().apply { moveTo(a.x, a.y); lineTo(b.x, b.y) }, 0, WHEEL_MOVE_MS, true)
            val hold = move.continueStroke(pathAt(b), 0, WHEEL_HOLD_MS, false)
            val now = SystemClock.uptimeMillis()
            queuedUntil = now + WHEEL_MOVE_MS + WHEEL_HOLD_MS
            dispatchSegment(move, id)
            dispatchSegment(hold, id)
        } catch (e: RuntimeException) {
            Log.w(TAG, "scroll gesture failed", e)
        }
    }

    /** Start and end of a swipe of [delta] from [start] that stays inside [lo]..[hi]. */
    private fun fit(start: Float, delta: Float, lo: Float, hi: Float): Pair<Float, Float> {
        val d = delta.coerceIn(lo - hi, hi - lo)
        var s0 = start.coerceIn(lo, hi)
        if (s0 + d > hi) s0 = hi - d
        if (s0 + d < lo) s0 = lo - d
        return s0 to s0 + d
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

    // ---- keyboard ------------------------------------------------------------

    /** The input connection of this service's own input method (API 33+), if an editor is focused. */
    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun imeConnection(): InputMethod.AccessibilityInputConnection? =
        inputMethod?.currentInputConnection

    private fun typeText(text: String) {
        if (text.isEmpty()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val ic = imeConnection()
            if (ic != null) {
                ic.commitText(text, 1, null)
                return
            }
        }
        // Fallback: coalesce a burst of characters into one ACTION_SET_TEXT.
        typed.append(text)
        if (!typingPosted) {
            typingPosted = true
            main.post(typingTask)
        }
    }

    /** A key press from the PC (HID usage, page 7; [mods] = Ctrl 1, Shift 2, Alt 4, Meta 8). */
    private fun onKey(usage: Int, mods: Int) {
        if (usage == HID_ESCAPE) {
            performGlobalAction(GLOBAL_ACTION_BACK)
            return
        }
        val code = keyCodeFor(usage) ?: return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            val ic = imeConnection()
            if (ic != null) {
                imeKey(ic, code, mods)
                return
            }
        }
        // Text typed just before must land before this key.
        if (typed.isNotEmpty()) {
            main.removeCallbacks(typingTask)
            typingPosted = false
            flushTypedFallback()
        }
        fallbackKey(code, mods)
    }

    @RequiresApi(Build.VERSION_CODES.TIRAMISU)
    private fun imeKey(ic: InputMethod.AccessibilityInputConnection, code: Int, mods: Int) {
        if (code == KeyEvent.KEYCODE_ENTER && mods and MOD_SHIFT == 0) {
            val info = inputMethod?.currentInputEditorInfo
            val action = (info?.imeOptions ?: 0) and EditorInfo.IME_MASK_ACTION
            val multiLine = info != null && (info.inputType and InputType.TYPE_TEXT_FLAG_MULTI_LINE) != 0
            val noAction = info != null && (info.imeOptions and EditorInfo.IME_FLAG_NO_ENTER_ACTION) != 0
            if (!multiLine && !noAction && action != EditorInfo.IME_ACTION_NONE && action != EditorInfo.IME_ACTION_UNSPECIFIED) {
                ic.performEditorAction(action)
                return
            }
        }
        val meta = metaState(mods)
        val t = SystemClock.uptimeMillis()
        ic.sendKeyEvent(softKey(t, KeyEvent.ACTION_DOWN, code, meta))
        ic.sendKeyEvent(softKey(t, KeyEvent.ACTION_UP, code, meta))
    }

    private fun softKey(downTime: Long, action: Int, code: Int, meta: Int) = KeyEvent(
        downTime,
        SystemClock.uptimeMillis(),
        action,
        code,
        0,
        meta,
        KeyCharacterMap.VIRTUAL_KEYBOARD,
        0,
        KeyEvent.FLAG_SOFT_KEYBOARD or KeyEvent.FLAG_KEEP_TOUCH_MODE,
    )

    private fun metaState(mods: Int): Int {
        var m = 0
        if (mods and MOD_CTRL != 0) m = m or KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON
        if (mods and MOD_SHIFT != 0) m = m or KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        if (mods and MOD_ALT != 0) m = m or KeyEvent.META_ALT_ON or KeyEvent.META_ALT_LEFT_ON
        if (mods and MOD_META != 0) m = m or KeyEvent.META_META_ON or KeyEvent.META_META_LEFT_ON
        return m
    }

    private fun keyCodeFor(usage: Int): Int? = when (usage) {
        in 0x04..0x1D -> KeyEvent.KEYCODE_A + (usage - 0x04) // letters, for Ctrl shortcuts
        in 0x1E..0x26 -> KeyEvent.KEYCODE_1 + (usage - 0x1E)
        0x27 -> KeyEvent.KEYCODE_0
        HID_ENTER, HID_KEYPAD_ENTER -> KeyEvent.KEYCODE_ENTER
        HID_BACKSPACE -> KeyEvent.KEYCODE_DEL
        HID_TAB -> KeyEvent.KEYCODE_TAB
        0x2C -> KeyEvent.KEYCODE_SPACE
        0x4A -> KeyEvent.KEYCODE_MOVE_HOME
        0x4B -> KeyEvent.KEYCODE_PAGE_UP
        0x4C -> KeyEvent.KEYCODE_FORWARD_DEL
        0x4D -> KeyEvent.KEYCODE_MOVE_END
        0x4E -> KeyEvent.KEYCODE_PAGE_DOWN
        0x4F -> KeyEvent.KEYCODE_DPAD_RIGHT
        0x50 -> KeyEvent.KEYCODE_DPAD_LEFT
        0x51 -> KeyEvent.KEYCODE_DPAD_DOWN
        0x52 -> KeyEvent.KEYCODE_DPAD_UP
        else -> null
    }

    // ---- fallback editing (below Android 13, or no input connection) -----------

    private fun focusedEditable(): AccessibilityNodeInfo? {
        val node = rootInActiveWindow?.findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            ?: findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            ?: return null
        // The service does not listen to text events, so cached nodes can be
        // stale: read the field as it is now, or fast typing loses characters.
        node.refresh()
        return node.takeIf { it.isEditable }
    }

    private fun currentText(node: AccessibilityNodeInfo): String =
        if (node.isShowingHintText) "" else node.text?.toString().orEmpty()

    /** Selection of [node] clamped to [len], or (len, len) when unknown. */
    private fun selection(node: AccessibilityNodeInfo, len: Int): Pair<Int, Int> {
        val a = node.textSelectionStart
        val b = node.textSelectionEnd
        if (a < 0 || b < 0) return len to len
        return minOf(a, b).coerceIn(0, len) to max(a, b).coerceIn(0, len)
    }

    private fun setText(node: AccessibilityNodeInfo, text: String, cursor: Int) {
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, text)
        }
        if (node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args)) {
            setSelection(node, cursor, cursor)
        }
    }

    private fun setSelection(node: AccessibilityNodeInfo, start: Int, end: Int) {
        val sel = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, start)
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, end)
        }
        node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, sel)
    }

    /** Inserts the coalesced characters at the cursor of the focused field. */
    private fun flushTypedFallback() {
        if (typed.isEmpty()) return
        val text = typed.toString()
        typed.setLength(0)
        val node = focusedEditable() ?: return
        val old = currentText(node)
        val (a, b) = selection(node, old.length)
        setText(node, old.substring(0, a) + text + old.substring(b), a + text.length)
    }

    private fun fallbackKey(code: Int, mods: Int) {
        val node = focusedEditable()
        val shift = mods and MOD_SHIFT != 0
        when (code) {
            KeyEvent.KEYCODE_DEL, KeyEvent.KEYCODE_FORWARD_DEL -> node?.let { n ->
                val old = currentText(n)
                val (a, b) = selection(n, old.length)
                when {
                    a != b -> setText(n, old.substring(0, a) + old.substring(b), a)
                    code == KeyEvent.KEYCODE_DEL && a > 0 -> setText(n, old.substring(0, a - 1) + old.substring(a), a - 1)
                    code == KeyEvent.KEYCODE_FORWARD_DEL && a < old.length -> setText(n, old.substring(0, a) + old.substring(a + 1), a)
                    else -> Unit
                }
            }
            KeyEvent.KEYCODE_ENTER -> if (node != null) {
                var done = false
                if (!(node.isMultiLine && !shift) && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    done = node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.id)
                }
                if (!done && node.isMultiLine) {
                    typed.append('\n')
                    flushTypedFallback()
                }
            }
            KeyEvent.KEYCODE_TAB -> node?.focusSearch(View.FOCUS_FORWARD)?.performAction(AccessibilityNodeInfo.ACTION_FOCUS)
            KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> node?.let {
                moveCursor(it, code == KeyEvent.KEYCODE_DPAD_RIGHT, AccessibilityNodeInfo.MOVEMENT_GRANULARITY_CHARACTER, shift)
            }
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_DPAD_DOWN -> node?.let {
                moveCursor(it, code == KeyEvent.KEYCODE_DPAD_DOWN, AccessibilityNodeInfo.MOVEMENT_GRANULARITY_LINE, shift)
            }
            KeyEvent.KEYCODE_MOVE_HOME, KeyEvent.KEYCODE_MOVE_END -> node?.let { n ->
                val len = currentText(n).length
                val to = if (code == KeyEvent.KEYCODE_MOVE_HOME) 0 else len
                val (a, _) = selection(n, len)
                if (shift) setSelection(n, a, to) else setSelection(n, to, to)
            }
            else -> if (mods and MOD_CTRL != 0) node?.let { ctrlShortcut(it, code) }
        }
    }

    private fun moveCursor(node: AccessibilityNodeInfo, forward: Boolean, granularity: Int, extend: Boolean) {
        val args = Bundle().apply {
            putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_MOVEMENT_GRANULARITY_INT, granularity)
            putBoolean(AccessibilityNodeInfo.ACTION_ARGUMENT_EXTEND_SELECTION_BOOLEAN, extend)
        }
        val action = if (forward) {
            AccessibilityNodeInfo.ACTION_NEXT_AT_MOVEMENT_GRANULARITY
        } else {
            AccessibilityNodeInfo.ACTION_PREVIOUS_AT_MOVEMENT_GRANULARITY
        }
        node.performAction(action, args)
    }

    private fun ctrlShortcut(node: AccessibilityNodeInfo, code: Int) {
        when (code) {
            KeyEvent.KEYCODE_A -> setSelection(node, 0, currentText(node).length)
            KeyEvent.KEYCODE_C -> node.performAction(AccessibilityNodeInfo.ACTION_COPY)
            KeyEvent.KEYCODE_X -> node.performAction(AccessibilityNodeInfo.ACTION_CUT)
            KeyEvent.KEYCODE_V -> node.performAction(AccessibilityNodeInfo.ACTION_PASTE)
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
        /** The first stroke of a press: finger down, then held. */
        private const val DOWN_MS = 4L
        /** The last segment of a release with no new movement. */
        private const val UP_MS = 1L
        private const val SEGMENT_MIN_MS = 16L
        private const val SEGMENT_MAX_MS = 50L
        private const val SEGMENT_CATCHUP_MS = 8L
        /** Queued gesture time beyond which segments shrink to catch up. */
        private const val MAX_LAG_MS = 60L
        private const val TAP_MS = 30L
        private const val TAP_SLOP_PX = 12f
        private const val TOUCH_SLOP_DP = 8f
        private const val WHEEL_DELTA = 120
        private const val MAX_NOTCHES = 6f
        /** One wheel notch moves the content by this fraction of the screen. */
        private const val WHEEL_STEP_Y = 0.10f
        private const val WHEEL_STEP_X = 0.15f
        private const val WHEEL_MOVE_MS = 90L
        /** Longer than the 40 ms after which Android assumes the finger stopped: no fling. */
        private const val WHEEL_HOLD_MS = 60L
        private const val MOD_CTRL = 0x01
        private const val MOD_SHIFT = 0x02
        private const val MOD_ALT = 0x04
        private const val MOD_META = 0x08
        private const val HID_ENTER = 0x28
        private const val HID_ESCAPE = 0x29
        private const val HID_BACKSPACE = 0x2A
        private const val HID_TAB = 0x2B
        private const val HID_KEYPAD_ENTER = 0x58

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
