package app.mydesk.core

import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import app.mydesk.AppSettings
import app.mydesk.Notifications
import app.mydesk.capture.ScreenCaptureService
import app.mydesk.control.ControlService
import app.mydesk.files.FileSaver
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONException
import java.io.File

/** [color] is the peer's identity colour slot (0..5), from its Hello. */
data class Peer(val name: String, val id: String, val fingerprint: String, val color: Int, val newlyPaired: Boolean)

sealed interface Connection {
    data object Idle : Connection
    data class Connecting(val label: String) : Connection
    data class Connected(val peer: Peer) : Connection
    /**
     * Screen is being shared. [control]: the peer may send input; [files]:
     * file offers are allowed. [sinceMs] is `SystemClock.elapsedRealtime()`.
     */
    data class Sharing(val peer: Peer, val control: Boolean, val files: Boolean, val sinceMs: Long) : Connection
}

/** [pairedUnix]: when the requesting PC was paired (for "Paired today"). */
data class PendingRequest(val peer: Peer, val wantsControl: Boolean, val pairedUnix: Long?)

/** One line of the "This session" list. */
data class SessionItem(val name: String, val outgoing: Boolean, val size: Long)

/**
 * Files sent together from the share sheet or the picker. [done] counts
 * delivered files; [current] is the latest progress of the one in flight.
 */
data class OutgoingBatch(
    val targetId: String?,
    val targetName: String,
    val targetColor: Int,
    val total: Int,
    val done: Int = 0,
    val current: CoreEvent.FileProgress? = null,
    val error: String? = null,
) {
    val finished: Boolean get() = done >= total
    val progress: Float
        get() {
            val part = current?.let { if (it.total > 0) (it.bytes.toFloat() / it.total).coerceIn(0f, 1f) else 0f } ?: 0f
            return if (total == 0) 1f else ((done + if (finished) 0f else part) / total).coerceIn(0f, 1f)
        }
}

data class TrustedDevice(
    val id: String,
    val name: String,
    val fingerprint: String,
    val addedUnix: Long,
    val lastSeenUnix: Long?,
    val hasAddress: Boolean,
    /** The device's identity colour slot (0..5), as it last announced it. */
    val color: Int,
)

/**
 * App-wide owner of the native handle. A background thread polls core events
 * and dispatches them on the main thread into the state flows the UI observes.
 */
object MyDeskCore {
    private const val TAG = "MyDeskCore"

    @Volatile
    var handle: Long = 0L
        private set

    private lateinit var app: Context
    private val main = Handler(Looper.getMainLooper())
    private var pump: Thread? = null

    private val _initError = MutableStateFlow<String?>(null)
    val initError: StateFlow<String?> = _initError

    private val _fingerprint = MutableStateFlow("")
    val fingerprint: StateFlow<String> = _fingerprint

    private val _deviceName = MutableStateFlow(Build.MODEL ?: "Android")
    val deviceName: StateFlow<String> = _deviceName

    private val _connection = MutableStateFlow<Connection>(Connection.Idle)
    val connection: StateFlow<Connection> = _connection

    private val _request = MutableStateFlow<PendingRequest?>(null)
    val request: StateFlow<PendingRequest?> = _request

    private val _fileOffers = MutableStateFlow<List<CoreEvent.FileOffer>>(emptyList())
    val fileOffers: StateFlow<List<CoreEvent.FileOffer>> = _fileOffers

    private val _transfer = MutableStateFlow<CoreEvent.FileProgress?>(null)
    val transfer: StateFlow<CoreEvent.FileProgress?> = _transfer

    private val _sessionLog = MutableStateFlow<List<SessionItem>>(emptyList())
    val sessionLog: StateFlow<List<SessionItem>> = _sessionLog

    private val _trusted = MutableStateFlow<List<TrustedDevice>>(emptyList())
    val trusted: StateFlow<List<TrustedDevice>> = _trusted

    private val _outgoing = MutableStateFlow<OutgoingBatch?>(null)

    /** The last batch of files sent from this phone (share sheet, picker). */
    val outgoing: StateFlow<OutgoingBatch?> = _outgoing

    private val _messages = MutableSharedFlow<String>(extraBufferCapacity = 16)
    val messages: SharedFlow<String> = _messages

    /** Files waiting for a connection (from the share sheet). Main thread only. */
    private val pendingOutgoing = ArrayList<String>()
    private var pendingTarget: String? = null

    /** Sizes for the "This session" list (main thread only). */
    private val sentSizes = HashMap<String, Long>()
    private val savedSizes = HashMap<Long, Long>()

    /** True while MainActivity is resumed (decides dialog vs notification). */
    @Volatile
    var uiVisible = false

    fun start(context: Context) {
        if (handle != 0L || pump != null) return
        app = context.applicationContext
        AppSettings.init(app)
        _deviceName.value = AppSettings.deviceNameOverride.value ?: readDeviceName(app)
        if (!NativeBridge.isLoaded) {
            _initError.value = "Native library missing: ${NativeBridge.loadError?.message}"
            return
        }
        val h = try {
            NativeBridge.init(app.filesDir.absolutePath, _deviceName.value, AppSettings.deviceColor.value)
        } catch (t: Throwable) {
            Log.e(TAG, "core init failed", t)
            _initError.value = t.message ?: t.toString()
            return
        }
        if (h == 0L) {
            _initError.value = "Core init failed"
            return
        }
        handle = h
        _fingerprint.value = NativeBridge.fingerprint(h).orEmpty()
        refreshTrusted()
        pump = Thread({ pumpLoop(h) }, "mydesk-events").apply {
            isDaemon = true
            start()
        }
    }

    private fun pumpLoop(h: Long) {
        while (handle == h) {
            val json = try {
                NativeBridge.pollEvent(h, 500)
            } catch (t: Throwable) {
                Log.e(TAG, "pollEvent failed", t)
                null
            } ?: continue
            val event = CoreEvent.parse(json)
            main.post { dispatch(event) }
        }
    }

    private fun dispatch(e: CoreEvent) {
        when (e) {
            is CoreEvent.Connected -> {
                val peer = Peer(e.peerName, e.peerId, e.peerFingerprint, e.peerColor, e.newlyPaired)
                _connection.value = Connection.Connected(peer)
                say(if (e.newlyPaired) "Paired with ${e.peerName}" else "Connected to ${e.peerName}")
                refreshTrusted()
                flushOutgoing()
            }
            is CoreEvent.SessionRequest -> {
                val peer = currentPeer() ?: return
                val paired = _trusted.value.firstOrNull { it.id == peer.id }?.addedUnix
                _request.value = PendingRequest(peer, e.wantsControl, paired)
                if (!uiVisible) Notifications.showSessionRequest(app, peer.name, e.wantsControl)
            }
            is CoreEvent.Input -> {
                val c = _connection.value
                if (c is Connection.Sharing && c.control) ControlService.instance?.onRemoteInput(e.input)
            }
            is CoreEvent.FileOffer -> {
                val c = _connection.value
                if (c is Connection.Sharing && !c.files) {
                    if (handle != 0L) NativeBridge.rejectFile(handle, e.id)
                    return
                }
                _fileOffers.value = _fileOffers.value + e
                if (!uiVisible) Notifications.showFileOffer(app, currentPeer()?.name ?: "Your PC", e.name)
            }
            is CoreEvent.FileProgress -> {
                _transfer.value = if (e.total > 0 && e.bytes >= e.total) null else e
                if (e.outgoing) _outgoing.value = _outgoing.value?.copy(current = e)
            }
            is CoreEvent.FileSaved -> {
                _transfer.value = null
                Thread({
                    val where = try {
                        FileSaver.saveToDownloads(app, File(e.path), e.name)
                    } catch (t: Exception) {
                        Log.e(TAG, "save failed", t)
                        null
                    }
                    main.post {
                        if (where != null) {
                            _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = false, size = savedSizes.remove(e.id) ?: 0L)
                            say("Saved ${e.name} to $where")
                            Notifications.showFileSaved(app, e.name, where)
                        } else {
                            say("Could not save ${e.name}")
                        }
                    }
                }, "mydesk-save").start()
            }
            is CoreEvent.FileSent -> {
                _transfer.value = null
                _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = true, size = sentSizes.remove(e.name) ?: 0L)
                val batch = _outgoing.value
                if (batch != null && !batch.finished) {
                    _outgoing.value = batch.copy(done = batch.done + 1, current = null)
                } else {
                    say("Sent ${e.name}")
                }
            }
            CoreEvent.KeyframeRequested -> ScreenCaptureService.instance?.requestKeyframe()
            is CoreEvent.Clipboard -> Unit // Phase 1
            is CoreEvent.Disconnected -> onDisconnected(e.reason)
            is CoreEvent.Failure -> {
                Log.w(TAG, "core: ${e.msg}")
                if (_connection.value is Connection.Connecting) {
                    _connection.value = Connection.Idle
                    pendingOutgoing.clear()
                    failBatch(e.msg)
                }
                if (e.msg.startsWith("Send file")) failBatch(e.msg)
                say(e.msg)
            }
        }
    }

    private fun onDisconnected(reason: String) {
        val wasSharing = _connection.value is Connection.Sharing
        _connection.value = Connection.Idle
        _request.value = null
        _fileOffers.value = emptyList()
        _transfer.value = null
        _sessionLog.value = emptyList()
        pendingOutgoing.clear()
        failBatch(reason)
        Notifications.cancelSessionRequest(app)
        if (wasSharing) ScreenCaptureService.instance?.stopFromCore()
        ControlService.instance?.setControlled(null)
        refreshTrusted()
        say(reason)
    }

    private fun failBatch(reason: String) {
        val b = _outgoing.value ?: return
        if (!b.finished && b.error == null) _outgoing.value = b.copy(error = reason)
    }

    /** The peer of the current connection, if any. */
    fun currentPeer(): Peer? = when (val c = _connection.value) {
        is Connection.Connected -> c.peer
        is Connection.Sharing -> c.peer
        else -> null
    }

    fun say(msg: String) {
        _messages.tryEmit(msg)
    }

    // ---- actions (main thread) ---------------------------------------------

    fun dialUri(uri: String) {
        val h = handle.takeIf { it != 0L } ?: return say("MyDesk core is not running")
        _connection.value = Connection.Connecting("Connecting to your PC…")
        NativeBridge.dialUri(h, uri)
    }

    fun dialKnown(device: TrustedDevice) {
        val h = handle.takeIf { it != 0L } ?: return say("MyDesk core is not running")
        _connection.value = Connection.Connecting("Connecting to ${device.name}…")
        NativeBridge.dialKnown(h, device.id)
    }

    /** User denied the request (or the capture consent). */
    fun decline() {
        _request.value = null
        Notifications.cancelSessionRequest(app)
        if (handle != 0L) NativeBridge.sendDecision(handle, false, false)
    }

    /**
     * Capture consent granted: tell the PC yes (with the permissions ticked on
     * the Accept screen); the capture service then sends the stream.
     */
    fun onCaptureGranted(allowControl: Boolean, allowFiles: Boolean): Connection.Sharing? {
        val req = _request.value ?: return null
        _request.value = null
        Notifications.cancelSessionRequest(app)
        val control = req.wantsControl && allowControl
        if (handle != 0L) NativeBridge.sendDecision(handle, true, control)
        val sharing = Connection.Sharing(req.peer, control, allowFiles, SystemClock.elapsedRealtime())
        _connection.value = sharing
        _sessionLog.value = emptyList()
        if (control) ControlService.instance?.setControlled(req.peer)
        return sharing
    }

    /** "Switch to view only": stop injecting input and tell the PC. */
    fun switchToViewOnly() {
        val c = _connection.value as? Connection.Sharing ?: return
        if (!c.control) return
        _connection.value = c.copy(control = false)
        ControlService.instance?.setControlled(null)
        if (handle != 0L) NativeBridge.sendDecision(handle, true, false)
        ScreenCaptureService.instance?.updateNotification(c.peer.name, false)
        say("${c.peer.name} can now only view")
    }

    /** The peer if it currently has control (for the overlay pill). */
    fun controllingPeer(): Peer? = (_connection.value as? Connection.Sharing)?.takeIf { it.control }?.peer

    /** Round-trip time and frames sent of the current session (polled by the session screen). */
    fun rttMs(): Int? = handle.takeIf { it != 0L }?.let { NativeBridge.rttMs(it) }?.takeIf { it >= 0 }

    fun framesSent(): Long = handle.takeIf { it != 0L }?.let { NativeBridge.framesSent(it) } ?: 0L

    /** Settings > This device's colour. Peers see it from the next connection. */
    fun setDeviceColor(slot: Int) {
        AppSettings.setDeviceColor(slot)
        if (handle != 0L) NativeBridge.setColor(handle, AppSettings.deviceColor.value)
    }

    /** Settings > Device name; blank restores the system name. Applies from the next connection. */
    fun setDeviceName(name: String) {
        AppSettings.setDeviceName(name)
        val effective = AppSettings.deviceNameOverride.value ?: readDeviceName(app)
        _deviceName.value = effective
        if (handle != 0L) NativeBridge.setDeviceName(handle, effective)
    }

    /** Called by the capture service when capture ends for any reason. */
    fun onCaptureStopped() {
        val c = _connection.value
        if (c is Connection.Sharing) _connection.value = Connection.Connected(c.peer)
        ControlService.instance?.setControlled(null)
    }

    /** "Stop" in the UI or notification: ends the whole session. */
    fun stopSession(reason: Int = StopReason.USER_STOP) {
        ScreenCaptureService.instance?.stopFromCore()
        if (handle != 0L) NativeBridge.stop(handle, reason)
    }

    fun acceptFile(offer: CoreEvent.FileOffer) {
        _fileOffers.value = _fileOffers.value.filter { it.id != offer.id }
        if (handle == 0L) return
        savedSizes[offer.id] = offer.size
        val dir = File(app.cacheDir, "incoming").apply { mkdirs() }
        NativeBridge.acceptFile(handle, offer.id, dir.absolutePath)
    }

    fun rejectFile(offer: CoreEvent.FileOffer) {
        _fileOffers.value = _fileOffers.value.filter { it.id != offer.id }
        if (handle != 0L) NativeBridge.rejectFile(handle, offer.id)
    }

    fun forget(device: TrustedDevice) {
        if (handle == 0L) return
        NativeBridge.forget(handle, device.id)
        refreshTrusted()
        say("Forgot ${device.name}")
    }

    /**
     * Send files (absolute paths in the cache) to [target], or to the
     * connected PC, or to the most recent reachable one. Reconnects first if
     * needed. Progress is reported in [outgoing].
     */
    fun sendFiles(paths: List<String>, target: TrustedDevice? = null) {
        if (paths.isEmpty()) return
        val h = handle.takeIf { it != 0L } ?: return say("MyDesk core is not running")
        val peer = currentPeer()
        if (peer != null && (target == null || target.id == peer.id)) {
            _outgoing.value = OutgoingBatch(peer.id, peer.name, peer.color, paths.size)
            startSending(h, paths)
            return
        }
        if (peer != null && _connection.value is Connection.Sharing) {
            say("Stop sharing with ${peer.name} first, then send")
            return
        }
        val to = target ?: _trusted.value.filter { it.hasAddress }.maxByOrNull { it.lastSeenUnix ?: it.addedUnix }
        if (to == null || !to.hasAddress) {
            say("Pair with a PC first: open MyDesk and scan the code on your PC")
            return
        }
        _outgoing.value = OutgoingBatch(to.id, to.name, to.color, paths.size)
        pendingOutgoing.clear()
        pendingOutgoing.addAll(paths)
        pendingTarget = to.id
        // Dialling replaces any idle connection to another device (the bridge
        // closes it without a Disconnected event).
        if (_connection.value !is Connection.Connecting) dialKnown(to)
    }

    private fun startSending(h: Long, paths: List<String>) {
        paths.forEach { path ->
            sentSizes[File(path).name] = File(path).length()
            NativeBridge.sendFile(h, path)
        }
    }

    private fun flushOutgoing() {
        if (pendingOutgoing.isEmpty() || handle == 0L) return
        val peer = currentPeer() ?: return
        if (pendingTarget != null && pendingTarget != peer.id) return
        val files = pendingOutgoing.toList()
        pendingOutgoing.clear()
        pendingTarget = null
        startSending(handle, files)
    }

    fun refreshTrusted() {
        if (handle == 0L) return
        val json = NativeBridge.trustedDevicesJson(handle) ?: return
        _trusted.value = try {
            val arr = JSONArray(json)
            (0 until arr.length()).map { i ->
                val o = arr.getJSONObject(i)
                TrustedDevice(
                    id = o.getString("id"),
                    name = o.getString("name"),
                    fingerprint = o.getString("fingerprint"),
                    addedUnix = o.getLong("addedUnix"),
                    lastSeenUnix = if (o.isNull("lastSeenUnix")) null else o.getLong("lastSeenUnix"),
                    hasAddress = o.optBoolean("hasAddress", false),
                    color = o.optInt("color", 0),
                )
            }.sortedByDescending { it.lastSeenUnix ?: it.addedUnix }
        } catch (e: JSONException) {
            Log.e(TAG, "bad trusted list", e)
            emptyList()
        }
    }

    private fun readDeviceName(ctx: Context): String {
        val name = Settings.Global.getString(ctx.contentResolver, Settings.Global.DEVICE_NAME)
        return if (name.isNullOrBlank()) "${Build.MANUFACTURER} ${Build.MODEL}".trim() else name
    }
}
