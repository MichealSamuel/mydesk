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
import app.mydesk.files.BrowseServer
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
     * A session is running (docs/SESSION_MODES.md). [screen]: the screen is
     * shared (false = files only: no video, no input); [control]: the peer
     * may send input (only with [screen]); [files]: file offers are
     * allowed. [sinceMs] is `SystemClock.elapsedRealtime()` at the Accept;
     * it stays the same when the screen stops or starts again.
     */
    data class Sharing(
        val peer: Peer,
        val control: Boolean,
        val files: Boolean,
        val sinceMs: Long,
        val screen: Boolean = true,
    ) : Connection
}

/**
 * [pairedUnix]: when the requesting PC was paired (for "Paired today").
 * [wantsScreen] is false when the PC asks for files only.
 */
data class PendingRequest(val peer: Peer, val wantsControl: Boolean, val pairedUnix: Long?, val wantsScreen: Boolean = true)

/** One line of the "This session" list. */
data class SessionItem(val name: String, val outgoing: Boolean, val size: Long)

/**
 * Where one file stands. The core sends data for one file at a time per
 * direction: the others wait for the receiver's Save ([Waiting]) or for
 * their turn ([Queued]). [Saving]: received, being moved to Downloads.
 * [Done], [Cancelled] and [Failed] are final.
 */
enum class FileStage { Waiting, Queued, Active, Paused, Saving, Done, Cancelled, Failed }

/**
 * One file of a transfer, either direction, keyed by the core's id.
 * [byPeer]: paused or cancelled on the other device. [msg]: why it failed.
 */
data class FileItem(
    val id: Long,
    val name: String,
    val outgoing: Boolean,
    val bytes: Long,
    val total: Long,
    val stage: FileStage,
    val byPeer: Boolean = false,
    val msg: String? = null,
) {
    /** Can still be paused, resumed or cancelled. */
    val controllable: Boolean
        get() = stage == FileStage.Waiting || stage == FileStage.Queued || stage == FileStage.Active || stage == FileStage.Paused
    val ended: Boolean get() = stage == FileStage.Done || stage == FileStage.Cancelled || stage == FileStage.Failed
    val fraction: Float get() = if (total > 0) (bytes.toFloat() / total).coerceIn(0f, 1f) else 0f
}

/**
 * The file a card or the notification puts first: the one sending, else
 * the next in line, else one waiting for accept, paused, or being saved.
 */
fun Iterable<FileItem>.prominent(): FileItem? =
    firstOrNull { it.stage == FileStage.Active }
        ?: firstOrNull { it.stage == FileStage.Queued }
        ?: firstOrNull { it.stage == FileStage.Waiting }
        ?: firstOrNull { it.stage == FileStage.Paused }
        ?: firstOrNull { it.stage == FileStage.Saving }

/**
 * Files sent together from the share sheet or the picker, in the order the
 * core announced them ([files], keyed by id from their first "waiting"
 * event). [unannounced]: files still being opened, waiting for a connection,
 * or handed to the core but not announced yet. [rate] is the active file's
 * speed (only it counts toward time left). [preparing]: the files are still
 * being opened (the batch shows as "Sending" from the tap on). [error]
 * ends the whole batch (connection lost, nothing readable); [cancelled]
 * marks that error as the user's own Cancel (shown grey, not red).
 */
data class OutgoingBatch(
    val targetId: String?,
    val targetName: String,
    val targetColor: Int,
    val unannounced: Int,
    val files: List<FileItem> = emptyList(),
    val error: String? = null,
    val cancelled: Boolean = false,
    val preparing: Boolean = false,
    val rate: Rate? = null,
) {
    val total: Int get() = files.size + unannounced
    val done: Int get() = files.count { it.stage == FileStage.Done }
    val ended: Int get() = files.count { it.ended }
    val finished: Boolean get() = !preparing && unannounced == 0 && files.all { it.ended }
    val progress: Float
        get() {
            val n = total
            if (n == 0) return 1f
            val part = files.firstOrNull { it.stage == FileStage.Active }?.fraction ?: 0f
            return ((ended + part) / n).coerceIn(0f, 1f)
        }
}

/**
 * What the transfer notification shows. [percent] is -1 while it can't be
 * measured. [controlId]: the file its Pause/Resume and Cancel act on
 * (null: no actions); [paused]: offer Resume instead of Pause.
 */
data class TransferSummary(
    val title: String,
    val text: String,
    val percent: Int,
    val controlId: Long? = null,
    val paused: Boolean = false,
)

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
    private const val FAILURE_QUIET_MS = 3_000L
    private val RETRY_BACKOFF_MS = longArrayOf(300, 600, 1200, 2400, 4000)
    /** One discovery round listens this long. */
    private const val DISCOVERY_MS = 1_500
    /** A PC stays "Nearby" this long after its last answer (one missed round is fine). */
    private const val NEARBY_KEEP_MS = 12_000L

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

    /**
     * Accepted incoming files, in the order they were saved, until saved,
     * failed or cancelled (outgoing files are in [outgoing]).
     */
    private val _incoming = MutableStateFlow<List<FileItem>>(emptyList())
    val incoming: StateFlow<List<FileItem>> = _incoming

    /** Speed and time left of the active incoming file. */
    private val _incomingRate = MutableStateFlow<Rate?>(null)
    val incomingRate: StateFlow<Rate?> = _incomingRate
    private val incomingMeter = RateMeter()
    private val outgoingMeter = RateMeter()

    private val _sessionLog = MutableStateFlow<List<SessionItem>>(emptyList())
    val sessionLog: StateFlow<List<SessionItem>> = _sessionLog

    private val _trusted = MutableStateFlow<List<TrustedDevice>>(emptyList())
    val trusted: StateFlow<List<TrustedDevice>> = _trusted

    /** Paired PCs that answered discovery: id -> `elapsedRealtime` of the last answer. */
    private val _nearby = MutableStateFlow<Map<String, Long>>(emptyMap())
    val nearby: StateFlow<Map<String, Long>> = _nearby

    /** A discovery round finished since Home appeared ([startSearch]). */
    private val _searched = MutableStateFlow(false)
    val searched: StateFlow<Boolean> = _searched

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

    /**
     * Outgoing files of a batch that a new one replaced while they were
     * still in flight: their late events must not land in the new batch.
     */
    private val retiredOutgoing = HashSet<Long>()

    /** Accepted incoming files by offer id, until saved, failed or cancelled (main thread only); published as [incoming]. */
    private val incomingFiles = LinkedHashMap<Long, FileItem>()

    /** Incoming ids the core has reported on since they were accepted (main thread only). */
    private val incomingHeard = HashSet<Long>()

    /** When [sayFailure] last showed a message (elapsedRealtime). */
    private var lastFailureSaidAt = -FAILURE_QUIET_MS

    private var reconnect: Reconnect? = null
    private val retryDial = Runnable { retryNow() }

    /** A SessionRequest that arrived before Connected was handled (main thread only). */
    private var earlyRequest: CoreEvent.SessionRequest? = null

    /** The session ([Connection.Sharing.sinceMs]) already told that control isn't running. */
    private var controlWarnedFor: Long? = null

    /**
     * Control was allowed at the Accept and not switched off since: a screen
     * shared again after "Stop screen sharing" gets control back.
     */
    private var controlAllowed = false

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
                if (e.outgoing) onOutgoingProgress(e) else onIncomingProgress(e)
                TransferService.refresh()
            }
            is CoreEvent.FileSaved -> onFileSaved(e)
            is CoreEvent.FileSent -> onFileSent(e)
            is CoreEvent.FileFailed -> {
                if (e.outgoing) onOutgoingFailed(e) else onIncomingFailed(e)
                TransferService.refresh()
            }
            // The PC browses this phone (docs/BROWSE.md): consent, permissions and answers live there.
            is CoreEvent.BrowseList, is CoreEvent.BrowseFolders, is CoreEvent.BrowseThumb, is CoreEvent.BrowseFetch -> BrowseServer.onRequest(e)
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
                if (e.msg.startsWith("Send file")) onSendFileError(e.msg)
                if (e.msg.startsWith("Accept file")) {
                    // Accepting failed before any byte arrived (session gone, offer unknown).
                    // An unknown offer's id is in the message (unsigned); otherwise drop the
                    // files the core never reported on (queued ones it did report stay).
                    val named = incomingFiles.keys.firstOrNull { e.msg.contains(it.toULong().toString()) }
                    if (named != null) {
                        incomingFiles.remove(named)
                    } else {
                        incomingFiles.entries.removeAll { it.value.stage != FileStage.Saving && it.key !in incomingHeard }
                    }
                    publishIncoming()
                    TransferService.refresh()
                }
                say(e.msg)
            }
        }
    }

    private fun showRequest(peer: Peer, e: CoreEvent.SessionRequest) {
        val paired = _trusted.value.firstOrNull { it.id == peer.id }?.addedUnix
        _request.value = PendingRequest(peer, e.wantsControl, paired, e.wantsScreen)
        if (!uiVisible) Notifications.showSessionRequest(app, peer.name, e.wantsControl)
    }

    private fun onDisconnected(reason: String) {
        val wasSharing = _connection.value is Connection.Sharing
        val wasWaiting = _connection.value is Connection.Connected && _request.value == null
        _request.value = null
        earlyRequest = null
        controlAllowed = false
        _fileOffers.value.forEach { Notifications.cancelFileOffer(app, it.id) }
        _fileOffers.value = emptyList()
        incomingMeter.reset()
        _incomingRate.value = null
        // Transfers die with the connection; the core reports each as FileFailed too
        // (not repeated as messages: the reason below says it once).
        incomingFiles.entries.removeAll { it.value.stage != FileStage.Saving }
        incomingHeard.clear()
        publishIncoming()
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
        failBatch("Cancelled", cancelled = true)
        if (handle != 0L) NativeBridge.stop(handle, StopReason.USER_STOP)
        if (_connection.value is Connection.Connecting) _connection.value = Connection.Idle
    }

    /** Ends the whole batch (connection lost, nothing readable, Cancel while connecting). */
    private fun failBatch(reason: String, cancelled: Boolean = false) {
        val b = _outgoing.value ?: return
        if (!b.finished && b.error == null) _outgoing.value = b.copy(error = reason, cancelled = cancelled, preparing = false, rate = null)
        outgoingMeter.reset()
        TransferService.refresh()
    }

    /**
     * A file could not be handed to the core ("Send file: ..."), so it will
     * never be announced: the rest of the batch goes on without it.
     */
    private fun onSendFileError(msg: String) {
        val b = _outgoing.value ?: return
        if (b.finished || b.error != null) return
        if (b.unannounced <= 0) return failBatch(msg)
        val next = b.copy(unannounced = b.unannounced - 1)
        if (next.files.isEmpty() && next.unannounced == 0 && !next.preparing) {
            failBatch(msg)
        } else {
            _outgoing.value = next
            TransferService.refresh()
        }
    }

    /**
     * A file failure message, at most one per few seconds: when a connection
     * drops, every queued file fails at once and the messages would pile up
     * (the cards still show each file).
     */
    private fun sayFailure(msg: String) {
        val now = SystemClock.elapsedRealtime()
        if (now - lastFailureSaidAt < FAILURE_QUIET_MS) return
        lastFailureSaidAt = now
        say(msg)
    }

    private fun publishIncoming() {
        _incoming.value = incomingFiles.values.toList()
    }

    private fun stageOf(state: String): FileStage = when (state) {
        CoreEvent.STATE_WAITING -> FileStage.Waiting
        CoreEvent.STATE_QUEUED -> FileStage.Queued
        CoreEvent.STATE_PAUSED -> FileStage.Paused
        else -> FileStage.Active
    }

    /**
     * Applies [change] to outgoing file [id] of the current batch (it gets
     * null for an id not seen yet: one of the batch's unannounced files, as
     * the core announces every file before anything else happens to it).
     * [change] returning null leaves the batch as it is. False if untracked.
     */
    private fun updateOutgoing(id: Long, change: (FileItem?) -> FileItem?): Boolean {
        if (id in retiredOutgoing) return false
        val batch = _outgoing.value ?: return false
        val idx = batch.files.indexOfFirst { it.id == id }
        val old = if (idx >= 0) batch.files[idx] else null
        val next = change(old) ?: return false
        val files = if (idx >= 0) batch.files.toMutableList().apply { set(idx, next) } else batch.files + next
        val unannounced = if (idx >= 0) batch.unannounced else (batch.unannounced - 1).coerceAtLeast(0)
        _outgoing.value = batch.copy(files = files, unannounced = unannounced)
        return true
    }

    private fun onOutgoingProgress(e: CoreEvent.FileProgress) {
        // A file the PC fetched while browsing: not part of any batch sent from here.
        if (BrowseServer.claim(e.id, e.name)) return BrowseServer.onFetchedProgress(e)
        val stage = stageOf(e.state)
        val tracked = updateOutgoing(e.id) { old ->
            when {
                // A late progress after Sent, Failed or a Cancel already shown.
                old != null && old.ended -> null
                else -> FileItem(
                    e.id,
                    e.name,
                    outgoing = true,
                    bytes = e.bytes,
                    total = e.total,
                    stage = stage,
                    byPeer = stage == FileStage.Paused && e.pausedByPeer,
                )
            }
        }
        if (!tracked) return
        val batch = _outgoing.value ?: return
        val rate = when {
            stage == FileStage.Active -> outgoingMeter.update(e.id, e.bytes, e.total, SystemClock.elapsedRealtime())
            outgoingMeter.isFor(e.id) -> {
                // Paused or back in the queue: a resumed file measures afresh (no pause in its speed).
                outgoingMeter.reset()
                null
            }
            else -> batch.rate
        }
        if (rate != batch.rate) _outgoing.value = batch.copy(rate = rate)
    }

    private fun onIncomingProgress(e: CoreEvent.FileProgress) {
        // Only accepted files: an offer still waiting for Save/Decline is not listed here.
        val cur = incomingFiles[e.id] ?: return
        if (cur.stage == FileStage.Saving) return
        incomingHeard += e.id
        val stage = stageOf(e.state).let { if (it == FileStage.Waiting) FileStage.Queued else it }
        incomingFiles[e.id] = cur.copy(
            bytes = e.bytes,
            total = if (e.total > 0) e.total else cur.total,
            stage = stage,
            byPeer = stage == FileStage.Paused && e.pausedByPeer,
        )
        if (stage == FileStage.Active) {
            _incomingRate.value = incomingMeter.update(e.id, e.bytes, e.total, SystemClock.elapsedRealtime())
        } else if (incomingMeter.isFor(e.id)) {
            incomingMeter.reset()
            _incomingRate.value = null
        }
        publishIncoming()
    }

    private fun onFileSent(e: CoreEvent.FileSent) {
        if (BrowseServer.claim(e.id, e.name)) {
            val size = BrowseServer.onFetchedEnded(e.id)
            _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = true, size = size)
            TransferService.refresh()
            return
        }
        val retired = retiredOutgoing.remove(e.id)
        val known = _outgoing.value?.files?.firstOrNull { it.id == e.id }
        _sessionLog.value = _sessionLog.value + SessionItem(e.name, outgoing = true, size = known?.total ?: 0L)
        val tracked = !retired && updateOutgoing(e.id) { old ->
            old?.copy(stage = FileStage.Done, bytes = old.total, byPeer = false)
                ?: FileItem(e.id, e.name, outgoing = true, bytes = 0L, total = 0L, stage = FileStage.Done)
        }
        if (outgoingMeter.isFor(e.id)) {
            outgoingMeter.reset()
            _outgoing.value = _outgoing.value?.copy(rate = null)
        }
        if (!tracked) say("Sent ${e.name}")
        TransferService.refresh()
    }

    private fun onOutgoingFailed(e: CoreEvent.FileFailed) {
        if (BrowseServer.claim(e.id, e.name)) {
            // The PC asked for it and shows the failure; here it only leaves the list.
            BrowseServer.onFetchedEnded(e.id)
            if (!e.cancelled) Log.w(TAG, "fetched ${e.name} failed: ${e.msg}")
            return
        }
        val retired = retiredOutgoing.remove(e.id)
        val batchError = _outgoing.value?.error
        val tracked = !retired && updateOutgoing(e.id) { old ->
            val base = old ?: FileItem(e.id, e.name, outgoing = true, bytes = 0L, total = 0L, stage = FileStage.Failed)
            when {
                old != null && old.stage == FileStage.Done -> null
                e.cancelled -> base.copy(stage = FileStage.Cancelled, byPeer = e.byPeer, msg = null)
                else -> base.copy(stage = FileStage.Failed, byPeer = false, msg = e.msg)
            }
        }
        if (outgoingMeter.isFor(e.id)) {
            outgoingMeter.reset()
            _outgoing.value = _outgoing.value?.copy(rate = null)
        }
        if (retired) return
        val to = _outgoing.value?.targetName ?: currentPeer()?.name ?: "your PC"
        if (e.cancelled) {
            // A cancel is not an error; one made here needs no message.
            if (e.byPeer) say("$to cancelled ${e.name}")
        } else {
            Log.w(TAG, "sending ${e.name} failed: ${e.msg}")
            // After a lost connection every queued file fails too: the batch's reason was said once.
            if (batchError == null || !tracked) sayFailure("Could not send ${e.name}: ${e.msg}")
        }
    }

    private fun onIncomingFailed(e: CoreEvent.FileFailed) {
        // The PC can cancel an offer still waiting for Save/Decline.
        val wasOffer = _fileOffers.value.any { it.id == e.id }
        if (wasOffer) _fileOffers.value = _fileOffers.value.filter { it.id != e.id }
        Notifications.cancelFileOffer(app, e.id)
        val known = incomingFiles.remove(e.id) != null
        incomingHeard.remove(e.id)
        if (incomingMeter.isFor(e.id)) {
            incomingMeter.reset()
            _incomingRate.value = null
        }
        publishIncoming()
        // Unknown: already dropped (cancelled here, or the connection was lost and said so).
        if (!known && !wasOffer) return
        val from = currentPeer()?.name ?: "your PC"
        if (e.cancelled) {
            // The core deletes the partial file; only the lists change here.
            if (e.byPeer) say("$from cancelled ${e.name}")
        } else {
            Log.w(TAG, "receiving ${e.name} failed: ${e.msg}")
            if (!uiVisible) Notifications.showFileProblem(app, "Could not receive ${e.name}", e.msg)
            sayFailure("Could not receive ${e.name}: ${e.msg}")
        }
    }

    /** Forgets the files waiting for a connection, closing their descriptors. */
    private fun dropPending() {
        pendingOutgoing.forEach { if (it is OutgoingItem.Fd) FileSaver.closeFd(it.file.fd) }
        pendingOutgoing.clear()
        pendingTarget = null
    }

    private fun onFileSaved(e: CoreEvent.FileSaved) {
        if (incomingMeter.isFor(e.id)) {
            incomingMeter.reset()
            _incomingRate.value = null
        }
        incomingFiles[e.id]?.let {
            incomingFiles[e.id] = it.copy(stage = FileStage.Saving, bytes = it.total, byPeer = false)
        }
        publishIncoming()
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
            val size = incomingFiles.remove(e.id)?.total ?: file.length()
            incomingHeard.remove(e.id)
            publishIncoming()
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
        return incomingFiles.isNotEmpty() || (out != null && !out.finished && out.error == null) || BrowseServer.hasActiveFetches()
    }

    /** For the transfer notification (main thread): the prominent file, with Pause/Resume and Cancel for it. */
    fun transferSummary(): TransferSummary? {
        val inc = incomingFiles.values.prominent()
        if (inc != null) {
            val others = incomingFiles.size - 1
            val more = if (others > 0) " (+$others more)" else ""
            if (inc.stage == FileStage.Saving) return TransferSummary("Saving ${inc.name}$more", "Moving it to Downloads/MyDesk", -1)
            val from = currentPeer()?.name ?: "your PC"
            val pct = if (inc.total > 0) ((inc.bytes * 100) / inc.total).toInt().coerceIn(0, 100) else -1
            val rate = _incomingRate.value.takeIf { inc.stage == FileStage.Active }
            val title = if (inc.stage == FileStage.Paused) "Paused: ${inc.name}$more" else "Receiving ${inc.name}$more from $from"
            return TransferSummary(title, TransferText.status(inc, from, rate), pct, inc.id, inc.stage == FileStage.Paused)
        }
        val out = _outgoing.value?.takeIf { !it.finished && it.error == null }
            ?: return BrowseServer.transferSummary(currentPeer()?.name ?: "your PC")
        val cur = out.files.prominent()
        val position = (out.ended + 1).coerceAtMost(out.total)
        val title = if (out.total > 1) "Sending $position of ${out.total} to ${out.targetName}" else "Sending to ${out.targetName}"
        val text = when {
            out.preparing && cur == null -> "Opening the files…"
            _connection.value is Connection.Connecting -> "Connecting…"
            cur != null -> "${cur.name} · ${TransferText.status(cur, out.targetName, out.rate.takeIf { cur.stage == FileStage.Active })}"
            else -> "Waiting for ${out.targetName} to accept"
        }
        val measurable = cur != null && cur.stage != FileStage.Waiting
        val pct = if (out.preparing || (!measurable && out.ended == 0)) -1 else (out.progress * 100).toInt().coerceIn(0, 100)
        return TransferSummary(title, text, pct, cur?.id, cur?.stage == FileStage.Paused)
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

    // ---- discovery ---------------------------------------------------------

    /** Home appeared: until a round finishes, rows show their last-seen line. */
    fun startSearch() {
        val now = SystemClock.elapsedRealtime()
        _nearby.value = _nearby.value.filterValues { now - it < NEARBY_KEEP_MS }
        _searched.value = false
    }

    /**
     * One discovery round (about 1.5 s, blocking: call it off the main
     * thread). Updates [nearby] and, when a PC with no stored address turned
     * up, the trusted list (its Connect button).
     */
    fun discoverNow() {
        val h = handle.takeIf { it != 0L } ?: return
        if (_trusted.value.isEmpty()) return
        val json = try {
            NativeBridge.discover(h, DISCOVERY_MS)
        } catch (t: Throwable) {
            Log.w(TAG, "discover failed", t)
            null
        } ?: return
        val found = try {
            val arr = JSONArray(json)
            (0 until arr.length()).map { arr.getJSONObject(it).getString("id") }
        } catch (e: JSONException) {
            Log.e(TAG, "bad discovery result", e)
            return
        }
        val now = SystemClock.elapsedRealtime()
        _nearby.value = _nearby.value.filterValues { now - it < NEARBY_KEEP_MS } + found.associateWith { now }
        _searched.value = true
        if (found.any { id -> _trusted.value.any { it.id == id && !it.hasAddress } }) main.post { refreshTrusted() }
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
     * Allow on the Accept screen: tell the PC yes, with what was ticked.
     * With [screen] this comes after Android's capture consent and the
     * capture service then sends the stream; without it (files only) there
     * is no consent and no capture at all. Control needs the screen.
     */
    fun acceptRequest(screen: Boolean, allowControl: Boolean, allowFiles: Boolean): Connection.Sharing? {
        val req = _request.value ?: return null
        _request.value = null
        Notifications.cancelSessionRequest(app)
        val control = screen && req.wantsControl && allowControl
        controlAllowed = control
        if (handle != 0L) NativeBridge.sendGrant(handle, screen, control)
        val sharing = Connection.Sharing(req.peer, control, allowFiles, SystemClock.elapsedRealtime(), screen)
        _connection.value = sharing
        _sessionLog.value = emptyList()
        if (control) ControlService.instance?.setControlled(req.peer)
        return sharing
    }

    /** Capture consent granted on the Accept path: [acceptRequest] with the screen. */
    fun onCaptureGranted(allowControl: Boolean, allowFiles: Boolean): Connection.Sharing? =
        acceptRequest(screen = true, allowControl = allowControl, allowFiles = allowFiles)

    /**
     * "Stop screen sharing": the screen and control stop, the session stays
     * for files (files only) and the PC is told. Without files allowed
     * nothing would be left, so the whole session ends instead.
     */
    fun stopScreenShare() {
        val c = _connection.value as? Connection.Sharing ?: return
        if (!c.screen) return
        if (!c.files) return stopSession()
        toFilesOnly(c)
        ScreenCaptureService.instance?.stopScreenOnly()
        say("Stopped sharing your screen. Files still work with ${c.peer.name}.")
    }

    /**
     * "Share screen" in a files-only session, after Android's capture
     * consent (only the app UI can ask for it): the screen comes back, with
     * control if it was allowed at the Accept and not switched off since.
     * Returns the session for the capture service, or null if there is no
     * files-only session (any more).
     */
    fun resumeScreenShare(): Connection.Sharing? {
        val c = _connection.value as? Connection.Sharing ?: return null
        if (c.screen) return null
        val control = controlAllowed
        if (handle != 0L) NativeBridge.sendGrant(handle, true, control)
        val next = c.copy(screen = true, control = control)
        _connection.value = next
        if (control) ControlService.instance?.setControlled(c.peer)
        return next
    }

    /**
     * Called by the capture service when the capture ended by itself (the
     * status bar chip, the screen locking on Android 15+, another app's
     * projection, an encoder failure). With files allowed the session goes
     * on as files only (the PC is told); otherwise it ends with [reason].
     */
    fun onScreenCaptureLost(reason: Int) {
        val c = _connection.value as? Connection.Sharing ?: return
        if (!c.screen) return
        if (!c.files) return stopSession(reason)
        toFilesOnly(c)
        say(
            if (reason == StopReason.SCREEN_LOCKED) {
                "Screen sharing stopped when the screen locked. Files still work with ${c.peer.name}."
            } else {
                "Screen sharing stopped. Files still work with ${c.peer.name}."
            },
        )
    }

    /** Files only from here on: no input, and the PC stops showing the screen. */
    private fun toFilesOnly(c: Connection.Sharing) {
        _connection.value = c.copy(screen = false, control = false)
        ControlService.instance?.setControlled(null)
        if (handle != 0L) NativeBridge.sendGrant(handle, false, false)
    }

    /** "Switch to view only": stop injecting input and tell the PC. */
    fun switchToViewOnly() {
        val c = _connection.value as? Connection.Sharing ?: return
        if (!c.control) return
        controlAllowed = false
        _connection.value = c.copy(control = false)
        ControlService.instance?.setControlled(null)
        if (handle != 0L) NativeBridge.sendGrant(handle, true, false)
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

    /** "Stop" in the UI or notification: ends the whole session. */
    fun stopSession(reason: Int = StopReason.USER_STOP) {
        reconnect = null
        main.removeCallbacks(retryDial)
        ScreenCaptureService.instance?.stopFromCore()
        // Nothing is shared from here on, even before Disconnected arrives.
        val c = _connection.value
        if (c is Connection.Sharing) _connection.value = Connection.Connected(c.peer)
        ControlService.instance?.setControlled(null)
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
        // Files saved earlier arrive one by one: what they still need is spoken for.
        val reserved = incomingFiles.values
            .filter { it.stage != FileStage.Saving }
            .sumOf { (it.total - it.bytes).coerceAtLeast(0L) }
        val need = (offer.size + reserved) * (if (target.direct) 1 else 2) + FileSaver.SPACE_MARGIN
        val free = FileSaver.freeBytes(target.dir)
        if (free < need) {
            NativeBridge.rejectFile(handle, offer.id)
            val who = if (reserved > 0) "It and the files before it need" else "It needs"
            val msg = "$who ${sizeText(need)}, ${sizeText(free)} is free"
            say("Not enough space for ${offer.name}. $msg")
            if (!uiVisible) Notifications.showFileProblem(app, "Not enough space for ${offer.name}", msg)
            return
        }
        // Queued until the core reports otherwise (the sender sends one file at a time).
        incomingFiles[offer.id] = FileItem(offer.id, offer.name, outgoing = false, bytes = 0L, total = offer.size, stage = FileStage.Queued)
        publishIncoming()
        NativeBridge.acceptFile(handle, offer.id, target.dir.absolutePath)
        TransferService.start(app)
        TransferService.refresh()
    }

    /**
     * Pause, resume or cancel file [id], incoming or outgoing ([FileAction]).
     * The core tells the other device and reports the new state; a pause or
     * cancel shows at once. A cancelled incoming file is dropped from the
     * lists (the core deletes the partial file). Says why if it can't.
     */
    fun fileControl(id: Long, action: Int) {
        val h = handle.takeIf { it != 0L } ?: return say("MyDesk core is not running")
        val name = incomingFiles[id]?.name
            ?: _outgoing.value?.files?.firstOrNull { it.id == id }?.name
            ?: _fileOffers.value.firstOrNull { it.id == id }?.name
            ?: "the file"
        // The native call can block for up to 3 s if the other device stops
        // answering, so it runs off the main thread; the result comes back here.
        Thread({
            val error = try {
                NativeBridge.fileControl(h, id, action)
            } catch (e: UnsatisfiedLinkError) {
                Log.e(TAG, "fileControl missing from the native library", e)
                "this MyDesk build's native library is too old"
            }
            main.post { onFileControlDone(id, action, name, error) }
        }, "mydesk-file-control").start()
    }

    private fun onFileControlDone(id: Long, action: Int, name: String, error: String?) {
        if (error != null) {
            val verb = when (action) {
                FileAction.PAUSE -> "pause"
                FileAction.RESUME -> "resume"
                else -> "cancel"
            }
            say("Could not $verb $name: $error")
            return
        }
        when (action) {
            FileAction.PAUSE -> markPaused(id)
            FileAction.CANCEL -> markCancelled(id)
            // Resume: the core decides between queued and active and reports it.
        }
        TransferService.refresh()
    }

    private fun markPaused(id: Long) {
        updateOutgoing(id) { old -> old?.takeIf { it.controllable }?.copy(stage = FileStage.Paused, byPeer = false) }
        if (outgoingMeter.isFor(id)) {
            outgoingMeter.reset()
            _outgoing.value = _outgoing.value?.copy(rate = null)
        }
        val inc = incomingFiles[id]
        if (inc != null && inc.controllable) {
            incomingFiles[id] = inc.copy(stage = FileStage.Paused, byPeer = false)
            if (incomingMeter.isFor(id)) {
                incomingMeter.reset()
                _incomingRate.value = null
            }
            publishIncoming()
        }
    }

    private fun markCancelled(id: Long) {
        updateOutgoing(id) { old -> old?.takeIf { !it.ended }?.copy(stage = FileStage.Cancelled, byPeer = false, msg = null) }
        if (outgoingMeter.isFor(id)) {
            outgoingMeter.reset()
            _outgoing.value = _outgoing.value?.copy(rate = null)
        }
        if (incomingFiles.remove(id) != null) {
            incomingHeard.remove(id)
            if (incomingMeter.isFor(id)) {
                incomingMeter.reset()
                _incomingRate.value = null
            }
            publishIncoming()
        }
        if (_fileOffers.value.any { it.id == id }) _fileOffers.value = _fileOffers.value.filter { it.id != id }
        Notifications.cancelFileOffer(app, id)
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
        // A forgotten device must ask again if it is ever paired again.
        AppSettings.setBrowseAlways(device.id, false)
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
            main.post { onFilesOpened(seq, batch.targetId, count, opened, failed) }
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
     * (or adds them to the batch still going to the same device: the core
     * queues them behind it) and reconnects if needed. Null (after saying
     * why) if it can't send.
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
            batch = OutgoingBatch(peer.id, peer.name, peer.color, unannounced = count, preparing = true)
        } else if (peer != null && _connection.value is Connection.Sharing) {
            say("Stop sharing with ${peer.name} first, then send")
            return null
        } else {
            val to = target ?: _trusted.value.filter { it.hasAddress }.maxByOrNull { it.lastSeenUnix ?: it.addedUnix }
            if (to == null || !to.hasAddress) {
                say("Pair with a PC first: open MyDesk and scan the code on your PC")
                return null
            }
            batch = OutgoingBatch(to.id, to.name, to.color, unannounced = count, preparing = true)
            dial = to
        }
        val old = _outgoing.value
        if (old != null && !old.finished && old.error == null && old.targetId == batch.targetId) {
            // Same device, still going: one batch, so its list and "n of m" stay whole.
            val merged = old.copy(unannounced = old.unannounced + count, preparing = true)
            _outgoing.value = merged
            TransferService.start(app)
            if (dial != null && _connection.value !is Connection.Connecting && currentPeer()?.id != dial.id) dialKnown(dial)
            return merged
        }
        // A new batch replaces the files still waiting from an older one; late
        // events of the old one's files in flight are ignored.
        old?.files?.forEach { if (!it.ended) retiredOutgoing += it.id }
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
    private fun onFilesOpened(seq: Int, targetId: String?, requested: Int, opened: List<OpenedFile>, failed: List<String>) {
        val batch = _outgoing.value
        if (seq != batchSeq || batch == null || batch.targetId != targetId || batch.error != null) {
            // Cancelled, failed or replaced meanwhile.
            opened.forEach { FileSaver.closeFd(it.fd) }
            return
        }
        failed.forEach { say("Could not read $it") }
        // Files that could not be opened will never be announced.
        val next = batch.copy(unannounced = (batch.unannounced - (requested - opened.size)).coerceAtLeast(0), preparing = false)
        if (opened.isEmpty() && next.files.isEmpty() && next.unannounced == 0) {
            failBatch(if (failed.size == 1) "Could not read ${failed[0]}" else "Could not read the files")
            return
        }
        _outgoing.value = next
        if (opened.isEmpty()) {
            TransferService.refresh()
            return
        }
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

    /** Each file's id, size and state arrive in its first FileProgress ("waiting"). */
    private fun startSending(h: Long, items: List<OutgoingItem>) {
        items.forEach { item ->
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
