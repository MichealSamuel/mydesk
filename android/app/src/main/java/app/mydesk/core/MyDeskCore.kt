package app.mydesk.core

import android.content.Context
import android.net.Uri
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
import app.mydesk.files.OpenedFile
import app.mydesk.files.TransferService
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
 * delivered files; [current] is the latest progress of the one in flight and
 * [rate] its speed. [preparing]: the files are still being opened (the batch
 * shows as "Sending" from the tap on).
 */
data class OutgoingBatch(
    val targetId: String?,
    val targetName: String,
    val targetColor: Int,
    val total: Int,
    val done: Int = 0,
    val current: CoreEvent.FileProgress? = null,
    val error: String? = null,
    val preparing: Boolean = false,
    val rate: Rate? = null,
) {
    val finished: Boolean get() = done >= total
    val progress: Float
        get() {
            val part = current?.let { if (it.total > 0) (it.bytes.toFloat() / it.total).coerceIn(0f, 1f) else 0f } ?: 0f
            return if (total == 0) 1f else ((done + if (finished) 0f else part) / total).coerceIn(0f, 1f)
        }
}

/** What the transfer notification shows. [percent] is -1 while it can't be measured. */
data class TransferSummary(val title: String, val text: String, val percent: Int)

/** An accepted incoming file: receiving, then (cache fallback only) being copied to Downloads. */
private class IncomingFile(val name: String, val size: Long) {
    var bytes = 0L
    var saving = false
}

/** A file waiting to be sent: a real file by path, or an opened descriptor. */
private sealed interface OutgoingItem {
    val name: String
    val size: Long

    class Path(val path: String) : OutgoingItem {
        override val name: String get() = File(path).name
        override val size: Long get() = File(path).length()
    }

    class Fd(val file: OpenedFile) : OutgoingItem {
        override val name: String get() = file.name
        override val size: Long get() = file.size
    }
}

/** "Connect" on a paired PC: dials again with backoff until [deadline] (elapsedRealtime). */
private class Reconnect(val device: TrustedDevice, val deadline: Long) {
    var attempt = 1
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
    private const val RECONNECT_WINDOW_MS = 10_000L
    private val RETRY_BACKOFF_MS = longArrayOf(300, 600, 1200, 2400, 4000)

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

    /** Progress of the incoming file in flight (outgoing progress is in [outgoing]). */
    private val _transfer = MutableStateFlow<CoreEvent.FileProgress?>(null)
    val transfer: StateFlow<CoreEvent.FileProgress?> = _transfer

    /** Speed and time left of [transfer]. */
    private val _incomingRate = MutableStateFlow<Rate?>(null)
    val incomingRate: StateFlow<Rate?> = _incomingRate
    private val incomingMeter = RateMeter()
    private val outgoingMeter = RateMeter()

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
    private val pendingOutgoing = ArrayList<OutgoingItem>()
    private var pendingTarget: String? = null

    /** Bumped for every new outgoing batch, so files opened for an old one are closed. */
    private var batchSeq = 0

    /** Sizes for the "This session" list (main thread only). */
    private val sentSizes = HashMap<String, Long>()

    /** Accepted incoming files by offer id, until saved or failed (main thread only). */
    private val incoming = LinkedHashMap<Long, IncomingFile>()

    private var reconnect: Reconnect? = null
    private val retryDial = Runnable { retryNow() }

    /** A SessionRequest that arrived before Connected was handled (main thread only). */
    private var earlyRequest: CoreEvent.SessionRequest? = null

    /** The session ([Connection.Sharing.sinceMs]) already told that control isn't running. */
    private var controlWarnedFor: Long? = null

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
        // Nothing is in flight at process start: drop copies left by a killed process.
        Thread({ FileSaver.clearCacheLeftovers(app) }, "mydesk-clean").start()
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
                main.removeCallbacks(retryDial)
                val peer = Peer(e.peerName, e.peerId, e.peerFingerprint, e.peerColor, e.newlyPaired)
                _connection.value = Connection.Connected(peer)
                say(if (e.newlyPaired) "Paired with ${e.peerName}" else "Connected to ${e.peerName}")
                refreshTrusted()
                flushOutgoing()
                earlyRequest?.let {
                    earlyRequest = null
                    showRequest(peer, it)
                }
            }
            is CoreEvent.SessionRequest -> {
                // The PC answered: the reconnect is done.
                reconnect = null
                val peer = currentPeer()
                if (peer == null) {
                    earlyRequest = e
                    return
                }
                showRequest(peer, e)
            }
            is CoreEvent.Input -> {
                val c = _connection.value
                if (c is Connection.Sharing && c.control) {
                    val service = ControlService.instance
                    if (service != null) {
                        service.onRemoteInput(e.input)
                    } else if (c.sinceMs != controlWarnedFor) {
                        // Once per session: say why the PC's taps do nothing.
                        controlWarnedFor = c.sinceMs
                        say("Your PC can't control this phone: turn \"MyDesk control\" off and on in Accessibility settings")
                    }
                }
            }
            is CoreEvent.FileOffer -> onFileOffer(e)
            is CoreEvent.FileProgress -> {
                val now = SystemClock.elapsedRealtime()
                if (e.outgoing) {
                    val rate = outgoingMeter.update(e.name, e.bytes, e.total, now)
                    _outgoing.value = _outgoing.value?.copy(current = e, rate = rate)
                } else {
                    val finished = e.total > 0 && e.bytes >= e.total
                    val rate = incomingMeter.update(e.id, e.bytes, e.total, now)
                    _transfer.value = if (finished) null else e
                    _incomingRate.value = if (finished) null else rate
                    e.id?.let { incoming[it]?.bytes = e.bytes }
                }
                TransferService.refresh()
            }
            is CoreEvent.FileSaved -> onFileSaved(e)
            is CoreEvent.FileSent -> {
                _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = true, size = sentSizes.remove(e.name) ?: 0L)
                val batch = _outgoing.value
                outgoingMeter.reset()
                if (batch != null && !batch.finished) {
                    _outgoing.value = batch.copy(done = batch.done + 1, current = null, rate = null)
                } else {
                    say("Sent ${e.name}")
                }
                TransferService.refresh()
            }
            is CoreEvent.FileFailed -> {
                if (e.outgoing) {
                    failBatch("Could not send ${e.name}: ${e.msg}")
                } else {
                    e.id?.let { incoming.remove(it) }
                    if (_transfer.value?.id == e.id) {
                        _transfer.value = null
                        _incomingRate.value = null
                    }
                    if (!uiVisible) Notifications.showFileProblem(app, "Could not receive ${e.name}", e.msg)
                    TransferService.refresh()
                }
                Log.w(TAG, "transfer of ${e.name} failed: ${e.msg}")
                say("Could not ${if (e.outgoing) "send" else "receive"} ${e.name}: ${e.msg}")
            }
            CoreEvent.KeyframeRequested -> ScreenCaptureService.instance?.requestKeyframe()
            is CoreEvent.Clipboard -> Unit // Phase 1
            is CoreEvent.Disconnected -> onDisconnected(e.reason)
            is CoreEvent.Failure -> {
                Log.w(TAG, "core: ${e.msg}")
                val dialError = e.msg.startsWith("Dial:") || e.msg.startsWith("Reconnect:") || e.msg.startsWith("Pairing:")
                if (dialError && _connection.value is Connection.Connecting) {
                    // Only a failed network dial is worth retrying (not a bad code or a forgotten PC).
                    if (e.msg.startsWith("Dial:") && scheduleRetry()) return
                    val who = reconnect?.device?.name
                    reconnect = null
                    _connection.value = Connection.Idle
                    dropPending()
                    failBatch(e.msg)
                    say(if (who != null) "Could not reach $who. Check that MyDesk is open on it and that both are on the same Wi-Fi." else e.msg)
                    return
                }
                if (e.msg.startsWith("Send file")) failBatch(e.msg)
                if (e.msg.startsWith("Accept file")) {
                    // Accepting failed before any byte arrived (session gone, offer unknown).
                    incoming.entries.removeAll { !it.value.saving && it.value.bytes == 0L }
                    TransferService.refresh()
                }
                say(e.msg)
            }
        }
    }

    private fun showRequest(peer: Peer, e: CoreEvent.SessionRequest) {
        val paired = _trusted.value.firstOrNull { it.id == peer.id }?.addedUnix
        _request.value = PendingRequest(peer, e.wantsControl, paired)
        if (!uiVisible) Notifications.showSessionRequest(app, peer.name, e.wantsControl)
    }

    private fun onDisconnected(reason: String) {
        val wasSharing = _connection.value is Connection.Sharing
        val wasWaiting = _connection.value is Connection.Connected && _request.value == null
        _request.value = null
        earlyRequest = null
        _fileOffers.value.forEach { Notifications.cancelFileOffer(app, it.id) }
        _fileOffers.value = emptyList()
        _transfer.value = null
        _incomingRate.value = null
        // Transfers die with the connection; the core reports each as FileFailed too.
        incoming.entries.removeAll { !it.value.saving }
        Notifications.cancelSessionRequest(app)
        if (wasSharing) ScreenCaptureService.instance?.stopFromCore()
        ControlService.instance?.setControlled(null)
        refreshTrusted()
        TransferService.refresh()
        // A reconnect that the PC dropped before asking for a session (it was
        // still closing the old one, or busy) is retried within its window.
        if (wasWaiting && reconnect != null && scheduleRetry()) return
        reconnect = null
        main.removeCallbacks(retryDial)
        _connection.value = Connection.Idle
        _sessionLog.value = emptyList()
        dropPending()
        failBatch(reason)
        say(reason)
    }

    /**
     * Next attempt of the current reconnect after a short backoff, if its
     * window (about 10 s) allows. False: give up.
     */
    private fun scheduleRetry(): Boolean {
        val r = reconnect ?: return false
        val delay = RETRY_BACKOFF_MS[(r.attempt - 1).coerceIn(0, RETRY_BACKOFF_MS.size - 1)]
        if (SystemClock.elapsedRealtime() + delay >= r.deadline) return false
        r.attempt++
        _connection.value = Connection.Connecting("${r.device.name} is not answering yet. Trying again (${r.attempt})…")
        main.removeCallbacks(retryDial)
        main.postDelayed(retryDial, delay)
        return true
    }

    private fun retryNow() {
        val r = reconnect ?: return
        val h = handle.takeIf { it != 0L } ?: return
        if (_connection.value !is Connection.Connecting) return
        NativeBridge.dialKnown(h, r.device.id)
    }

    /** Cancel on the Connecting card: stop retrying and abort the dial. */
    fun cancelConnect() {
        reconnect = null
        main.removeCallbacks(retryDial)
        dropPending()
        failBatch("Cancelled")
        if (handle != 0L) NativeBridge.stop(handle, StopReason.USER_STOP)
        if (_connection.value is Connection.Connecting) _connection.value = Connection.Idle
    }

    private fun failBatch(reason: String) {
        val b = _outgoing.value ?: return
        if (!b.finished && b.error == null) _outgoing.value = b.copy(error = reason, preparing = false, rate = null)
        outgoingMeter.reset()
        TransferService.refresh()
    }

    /** Forgets the files waiting for a connection, closing their descriptors. */
    private fun dropPending() {
        pendingOutgoing.forEach { if (it is OutgoingItem.Fd) FileSaver.closeFd(it.file.fd) }
        pendingOutgoing.clear()
        pendingTarget = null
    }

    private fun onFileSaved(e: CoreEvent.FileSaved) {
        if (_transfer.value?.id == e.id) {
            _transfer.value = null
            _incomingRate.value = null
        }
        incoming[e.id]?.let {
            it.saving = true
            it.bytes = it.size
        }
        TransferService.refresh()
        val file = File(e.path)
        Thread({ saveIncoming(e, file) }, "mydesk-save").start()
    }

    /** Background thread: publish (direct) or copy (cache fallback) the received file. */
    private fun saveIncoming(e: CoreEvent.FileSaved, file: File) {
        val where = try {
            FileSaver.finishIncoming(app, file, e.name)
        } catch (t: Exception) {
            Log.e(TAG, "save failed", t)
            null
        }
        main.post {
            val size = incoming.remove(e.id)?.size ?: file.length()
            if (where != null) {
                _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = false, size = size)
                say("Saved ${e.name} to $where")
                Notifications.showFileSaved(app, e.name, where)
            } else {
                say("Could not save ${e.name}")
            }
            TransferService.refresh()
        }
    }

    /** True while a file is being received, saved or sent (keeps TransferService running). */
    fun hasActiveTransfers(): Boolean {
        val out = _outgoing.value
        return incoming.isNotEmpty() || (out != null && !out.finished && out.error == null)
    }

    /** For the transfer notification (main thread). */
    fun transferSummary(): TransferSummary? {
        val inc = incoming.values.firstOrNull()
        if (inc != null) {
            val more = if (incoming.size > 1) " (+${incoming.size - 1} more)" else ""
            if (inc.saving) return TransferSummary("Saving ${inc.name}$more", "Moving it to Downloads/MyDesk", -1)
            val pct = if (inc.size > 0) ((inc.bytes * 100) / inc.size).toInt().coerceIn(0, 100) else -1
            val from = currentPeer()?.name ?: "your PC"
            val rate = _incomingRate.value.takeIf { _transfer.value?.id == incoming.keys.firstOrNull() }
            return TransferSummary("Receiving ${inc.name}$more from $from", TransferText.progress(inc.bytes, inc.size, rate), pct)
        }
        val out = _outgoing.value?.takeIf { !it.finished && it.error == null } ?: return null
        val cur = out.current
        val title = if (out.total > 1) "Sending ${out.done + 1} of ${out.total} to ${out.targetName}" else "Sending to ${out.targetName}"
        val text = when {
            out.preparing -> "Opening the files…"
            _connection.value is Connection.Connecting -> "Connecting…"
            cur != null -> "${cur.name} · ${TransferText.progress(cur.bytes, cur.total, out.rate)}"
            else -> "Waiting for ${out.targetName} to accept"
        }
        val pct = if (out.preparing || (cur == null && out.done == 0)) -1 else (out.progress * 100).toInt().coerceIn(0, 100)
        return TransferSummary(title, text, pct)
    }

    private fun sizeText(bytes: Long): String = TransferText.size(bytes)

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
        reconnect = null
        main.removeCallbacks(retryDial)
        _connection.value = Connection.Connecting("Connecting to your PC…")
        NativeBridge.dialUri(h, uri)
    }

    /** Reconnect to a paired PC, retrying with backoff for about 10 s. */
    fun dialKnown(device: TrustedDevice) {
        val h = handle.takeIf { it != 0L } ?: return say("MyDesk core is not running")
        main.removeCallbacks(retryDial)
        reconnect = Reconnect(device, SystemClock.elapsedRealtime() + RECONNECT_WINDOW_MS)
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
        reconnect = null
        main.removeCallbacks(retryDial)
        ScreenCaptureService.instance?.stopFromCore()
        if (handle != 0L) NativeBridge.stop(handle, reason)
    }

    /**
     * An offer from the PC. With "Automatically accept files from your
     * devices" on (off by default) a paired device's file is saved at once,
     * after the free space check. Otherwise it waits for Save or Decline on
     * a card in the app and in a heads-up notification (always both, so an
     * offer is never missed).
     */
    private fun onFileOffer(e: CoreEvent.FileOffer) {
        val c = _connection.value
        if (c is Connection.Sharing && !c.files) {
            if (handle != 0L) NativeBridge.rejectFile(handle, e.id)
            return
        }
        val peer = currentPeer()
        if (AppSettings.autoAcceptFiles.value && peer != null && isPaired(peer)) {
            acceptFile(e)
            return
        }
        _fileOffers.value = _fileOffers.value + e
        Notifications.showFileOffer(app, peer?.name ?: "Your PC", e)
    }

    /** True if [peer] is in the trust store (every Phase 0 connection is, after pairing). */
    private fun isPaired(peer: Peer): Boolean {
        if (_trusted.value.any { it.id == peer.id }) return true
        refreshTrusted()
        return _trusted.value.any { it.id == peer.id }
    }

    /**
     * Save to Downloads. The file streams straight into Downloads/MyDesk when
     * the phone allows it (Android 11+, or 8-9 with the storage permission),
     * otherwise into the cache and is then copied. Checks the free space
     * first, and keeps TransferService (foreground, wake lock) running.
     */
    fun acceptFile(offer: CoreEvent.FileOffer) {
        _fileOffers.value = _fileOffers.value.filter { it.id != offer.id }
        Notifications.cancelFileOffer(app, offer.id)
        if (handle == 0L) return
        val target = FileSaver.receiveDir(app)
        val need = offer.size * (if (target.direct) 1 else 2) + FileSaver.SPACE_MARGIN
        val free = FileSaver.freeBytes(target.dir)
        if (free < need) {
            NativeBridge.rejectFile(handle, offer.id)
            val msg = "It needs ${sizeText(need)}, ${sizeText(free)} is free"
            say("Not enough space for ${offer.name}. $msg")
            if (!uiVisible) Notifications.showFileProblem(app, "Not enough space for ${offer.name}", msg)
            return
        }
        incoming[offer.id] = IncomingFile(offer.name, offer.size)
        NativeBridge.acceptFile(handle, offer.id, target.dir.absolutePath)
        TransferService.start(app)
        TransferService.refresh()
    }

    fun rejectFile(offer: CoreEvent.FileOffer) {
        _fileOffers.value = _fileOffers.value.filter { it.id != offer.id }
        Notifications.cancelFileOffer(app, offer.id)
        if (handle != 0L) NativeBridge.rejectFile(handle, offer.id)
    }

    /** Save from the offer notification. False if the offer is gone (answered, or the PC left). */
    fun acceptFileById(id: Long): Boolean {
        val offer = _fileOffers.value.firstOrNull { it.id == id } ?: return false
        acceptFile(offer)
        return true
    }

    /** Decline from the offer notification. False if the offer is gone. */
    fun rejectFileById(id: Long): Boolean {
        val offer = _fileOffers.value.firstOrNull { it.id == id } ?: return false
        rejectFile(offer)
        return true
    }

    fun forget(device: TrustedDevice) {
        if (handle == 0L) return
        NativeBridge.forget(handle, device.id)
        refreshTrusted()
        say("Forgot ${device.name}")
    }

    /**
     * Send content URIs (document picker, share sheet) and shared [texts] to
     * [target], or to the connected PC, or to the most recent reachable one.
     * Nothing is copied: each URI is opened as a file descriptor on a
     * background thread and handed to the core ([NativeBridge.sendFileFd]).
     * The batch shows as "Sending" at once; a reconnect, if needed, runs while
     * the files open. Progress is reported in [outgoing].
     *
     * Call it while the caller still holds the URI grants (the share sheet's
     * activity is open). True if a batch started; otherwise it [say]s why.
     */
    fun sendUris(uris: List<Uri>, texts: List<String> = emptyList(), target: TrustedDevice? = null): Boolean {
        val count = uris.size + texts.size
        if (count == 0) return false
        val batch = startBatch(count, target) ?: return false
        val seq = batchSeq
        val ctx = app
        Thread({
            val opened = ArrayList<OpenedFile>(count)
            val failed = ArrayList<String>()
            uris.forEach { uri ->
                val f = FileSaver.openForSending(ctx, uri)
                if (f != null) opened += f else failed += (FileSaver.displayName(ctx, uri) ?: "a file")
            }
            texts.forEach { text ->
                val f = FileSaver.openText(ctx, text)
                if (f != null) opened += f else failed += "the shared text"
            }
            main.post { onFilesOpened(seq, batch.targetId, opened, failed) }
        }, "mydesk-open").start()
        return true
    }

    /**
     * Send real files by path (the core reads them itself), like [sendUris].
     * True if a batch started.
     */
    fun sendFiles(paths: List<String>, target: TrustedDevice? = null): Boolean {
        if (paths.isEmpty()) return false
        val batch = startBatch(paths.size, target) ?: return false
        _outgoing.value = batch.copy(preparing = false)
        queueOrSend(paths.map { OutgoingItem.Path(it) })
        return true
    }

    /**
     * Picks the destination, publishes a new "Sending" batch of [count] files
     * and reconnects if needed. Null (after saying why) if it can't send.
     */
    private fun startBatch(count: Int, target: TrustedDevice?): OutgoingBatch? {
        if (handle == 0L) {
            say("MyDesk core is not running")
            return null
        }
        val peer = currentPeer()
        val batch: OutgoingBatch
        var dial: TrustedDevice? = null
        if (peer != null && (target == null || target.id == peer.id)) {
            batch = OutgoingBatch(peer.id, peer.name, peer.color, count, preparing = true)
        } else if (peer != null && _connection.value is Connection.Sharing) {
            say("Stop sharing with ${peer.name} first, then send")
            return null
        } else {
            val to = target ?: _trusted.value.filter { it.hasAddress }.maxByOrNull { it.lastSeenUnix ?: it.addedUnix }
            if (to == null || !to.hasAddress) {
                say("Pair with a PC first: open MyDesk and scan the code on your PC")
                return null
            }
            batch = OutgoingBatch(to.id, to.name, to.color, count, preparing = true)
            dial = to
        }
        // A new batch replaces the files still waiting from an older one.
        dropPending()
        batchSeq++
        outgoingMeter.reset()
        _outgoing.value = batch
        pendingTarget = batch.targetId
        TransferService.start(app)
        // Dialling replaces any idle connection to another device (the bridge
        // closes it without a Disconnected event).
        if (dial != null && _connection.value !is Connection.Connecting) dialKnown(dial)
        return batch
    }

    /** Main thread: the files of batch [seq] are open (or could not be). */
    private fun onFilesOpened(seq: Int, targetId: String?, opened: List<OpenedFile>, failed: List<String>) {
        val batch = _outgoing.value
        if (seq != batchSeq || batch == null || batch.targetId != targetId || batch.error != null) {
            // Cancelled, failed or replaced meanwhile.
            opened.forEach { FileSaver.closeFd(it.fd) }
            return
        }
        failed.forEach { say("Could not read $it") }
        if (opened.isEmpty()) {
            failBatch(if (failed.size == 1) "Could not read ${failed[0]}" else "Could not read the files")
            return
        }
        _outgoing.value = batch.copy(total = opened.size, preparing = false)
        queueOrSend(opened.map { OutgoingItem.Fd(it) })
    }

    /** Sends now if connected to the batch's device, else waits for Connected ([flushOutgoing]). */
    private fun queueOrSend(items: List<OutgoingItem>) {
        val h = handle
        val peer = currentPeer()
        if (h != 0L && peer != null && (pendingTarget == null || pendingTarget == peer.id)) {
            startSending(h, items)
        } else {
            pendingOutgoing.addAll(items)
        }
        TransferService.refresh()
    }

    private fun startSending(h: Long, items: List<OutgoingItem>) {
        items.forEach { item ->
            sentSizes[item.name] = item.size.coerceAtLeast(0L)
            when (item) {
                is OutgoingItem.Path -> NativeBridge.sendFile(h, item.path)
                is OutgoingItem.Fd -> sendFd(h, item.file)
            }
        }
    }

    /** Hands [f]'s descriptor to the core, which owns (and closes) it from here on. */
    private fun sendFd(h: Long, f: OpenedFile) {
        try {
            NativeBridge.sendFileFd(h, f.fd, f.name, f.size)
        } catch (e: UnsatisfiedLinkError) {
            // An older native library without sendFileFd: the fd is still ours.
            Log.e(TAG, "sendFileFd missing from the native library", e)
            FileSaver.closeFd(f.fd)
            failBatch("This MyDesk build cannot send files yet: its native library is too old")
        }
    }

    private fun flushOutgoing() {
        if (pendingOutgoing.isEmpty() || handle == 0L) return
        val peer = currentPeer() ?: return
        if (pendingTarget != null && pendingTarget != peer.id) return
        val files = pendingOutgoing.toList()
        pendingOutgoing.clear()
        startSending(handle, files)
        TransferService.refresh()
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
