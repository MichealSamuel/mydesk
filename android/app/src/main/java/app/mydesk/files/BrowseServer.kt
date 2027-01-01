package app.mydesk.files

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Log
import android.widget.Toast
import app.mydesk.AppSettings
import app.mydesk.Notifications
import app.mydesk.core.Connection
import app.mydesk.core.CoreEvent
import app.mydesk.core.FileAction
import app.mydesk.core.FileItem
import app.mydesk.core.FileStage
import app.mydesk.core.MyDeskCore
import app.mydesk.core.NativeBridge
import app.mydesk.core.TransferSummary
import app.mydesk.core.TransferText
import app.mydesk.core.prominent
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors

/** The consent prompt (dialog in the app, notification outside it) for one session. */
data class BrowseConsent(val sessionKey: Long, val peerId: String, val peerName: String, val peerColor: Int)

/** The session screen's line: who is browsing what, and how many fetched files are on their way. */
data class BrowseStatus(val peerName: String, val what: String, val sending: Int)

/**
 * Serves the PC's browse requests (docs/BROWSE.md): consent once per session
 * (or "Always allow" per device), the media permissions, then MediaLibrary
 * on background threads. Nothing is served outside a session that allows
 * files, and only after consent: all-files access widens what Files shows,
 * never who may ask. Fetched files go through the core's normal outgoing queue; their
 * events are claimed here so they don't land in a share-sheet batch.
 *
 * Main thread, except the executor tasks.
 */
object BrowseServer {
    private const val TAG = "BrowseServer"

    /** A prompt (or the permission dialog) not answered by then counts as "Don't allow". */
    private const val ANSWER_TIMEOUT_MS = 60_000L

    /** Requests right after a "Don't allow" (already in flight on the PC) don't prompt again. */
    private const val DENY_QUIET_MS = 3_000L

    /** The "is browsing" line stays this long after the last request. */
    private const val ACTIVE_MS = 45_000L

    /** Requests held while waiting for an answer; beyond this they fail (a thumbnail storm). */
    private const val MAX_HELD = 400

    private enum class Consent { Unknown, Asking, Allowed }

    private var app: Context? = null
    private val main = Handler(Looper.getMainLooper())

    /** Listings and fetch opening, in order. Thumbnails have their own two threads so a burst never delays a page. */
    private val listExec: ExecutorService = Executors.newSingleThreadExecutor { r -> Thread(r, "mydesk-browse").apply { isDaemon = true } }
    private val thumbExec: ExecutorService = Executors.newFixedThreadPool(2) { r -> Thread(r, "mydesk-thumbs").apply { isDaemon = true } }

    /** Bumped when the session changes or browsing is stopped: queued work of the old one is dropped. */
    @Volatile
    private var generation = 0

    private var sessionKey: Long? = null
    private var consent = Consent.Unknown
    private var deniedAt = -DENY_QUIET_MS

    /** "Stop" on the session line: this session asks again, even for an "Always allow" device. */
    private var stopped = false
    private val held = ArrayList<CoreEvent>()
    private var waitingPermission = false
    private var askedPermission = false
    private var toldPermission = false

    /** Files with nothing to show: "browse all files" was offered (dialog) / mentioned this session. */
    private var askedAllFiles = false
    private var toldAllFiles = false

    /** The permission notification up is about Files (not photos), so it clears when Files works. */
    private var noticeForFiles = false
    private val timeout = Runnable { onTimeout() }

    /** Names of fetched files handed to the core but not announced yet, in order. */
    private val claims = ArrayList<String>()

    /** Fetched files the core announced, until sent, failed or cancelled. */
    private val fetched = LinkedHashMap<Long, FileItem>()

    /** Fetched ids of an ended session: their late events are still not a batch's. */
    private val retired = HashSet<Long>()
    private var lastWhat = BrowseCategory.Photos.noun
    private val hideStatus = Runnable { publishStatus(active = false) }

    private val _prompt = MutableStateFlow<BrowseConsent?>(null)
    val prompt: StateFlow<BrowseConsent?> = _prompt

    /** MainActivity asks for the media permissions (when it is in front) while this is true. */
    private val _askPermission = MutableStateFlow(false)
    val askPermission: StateFlow<Boolean> = _askPermission

    /** MainActivity shows "Let <PC> browse your files?" (this peer name) while set. */
    private val _askAllFiles = MutableStateFlow<String?>(null)
    val askAllFiles: StateFlow<String?> = _askAllFiles

    private val _status = MutableStateFlow<BrowseStatus?>(null)
    val status: StateFlow<BrowseStatus?> = _status

    /** From MyDeskApp, before the core starts: follows the session to reset per-session state. */
    fun install(ctx: Context) {
        if (app != null) return
        app = ctx.applicationContext
        MainScope().launch {
            MyDeskCore.connection.collect { c ->
                val key = (c as? Connection.Sharing)?.takeIf { it.files }?.sinceMs
                if (key != sessionKey) reset(key)
            }
        }
    }

    private fun reset(key: Long?) {
        generation++
        sessionKey = key
        consent = Consent.Unknown
        deniedAt = -DENY_QUIET_MS
        stopped = false
        held.clear()
        waitingPermission = false
        askedPermission = false
        toldPermission = false
        askedAllFiles = false
        toldAllFiles = false
        noticeForFiles = false
        main.removeCallbacks(timeout)
        main.removeCallbacks(hideStatus)
        _prompt.value = null
        _askPermission.value = false
        _askAllFiles.value = null
        _status.value = null
        retired += fetched.keys
        fetched.clear()
        // Files handed over just before the end may still be announced (and fail) after it.
        val seq = generation
        main.postDelayed({ if (generation == seq) claims.clear() }, 5_000L)
        app?.let { Notifications.cancelBrowse(it) }
    }

    // ---- requests (from MyDeskCore.dispatch) ------------------------------------

    fun onRequest(e: CoreEvent) {
        val ctx = app ?: return refuse(e, MediaLibrary.ERR_FAILED, "Not ready")
        val s = MyDeskCore.connection.value as? Connection.Sharing
        if (s == null || !s.files) {
            refuse(e, MediaLibrary.ERR_DENIED, if (s == null) "No session is running" else "Files are off for this session")
            return
        }
        if (s.sinceMs != sessionKey) reset(s.sinceMs)
        when (consent) {
            Consent.Allowed -> afterConsent(ctx, e)
            Consent.Asking -> hold(e)
            Consent.Unknown -> when {
                !stopped && s.peer.id in AppSettings.browseAlways.value -> {
                    consent = Consent.Allowed
                    afterConsent(ctx, e)
                }
                SystemClock.elapsedRealtime() - deniedAt < DENY_QUIET_MS -> refuse(e, MediaLibrary.ERR_DENIED, "Browsing was not allowed")
                else -> {
                    hold(e)
                    ask(ctx, s)
                }
            }
        }
    }

    private fun hold(e: CoreEvent) {
        if (held.size >= MAX_HELD) return refuse(e, MediaLibrary.ERR_FAILED, "Too many requests at once")
        held += e
    }

    /** Runs the held requests again now that an answer changed the state. */
    private fun drain() {
        val again = held.toList()
        held.clear()
        again.forEach { onRequest(it) }
    }

    private fun ask(ctx: Context, s: Connection.Sharing) {
        consent = Consent.Asking
        val key = s.sinceMs
        _prompt.value = BrowseConsent(key, s.peer.id, s.peer.name, s.peer.color)
        // Outside the app the notification asks; in it, the dialog does.
        if (!MyDeskCore.uiVisible) Notifications.showBrowseConsent(ctx, s.peer.name, key)
        main.removeCallbacks(timeout)
        main.postDelayed(timeout, ANSWER_TIMEOUT_MS)
    }

    /** MainActivity went to the background: a prompt only its dialog showed moves to a notification. */
    fun onUiHidden() {
        val ctx = app ?: return
        val p = _prompt.value ?: return
        if (consent == Consent.Asking && p.sessionKey == sessionKey) Notifications.showBrowseConsent(ctx, p.peerName, p.sessionKey)
    }

    /**
     * The prompt's answer (dialog or notification). [key] is the session the
     * prompt was for; false if that prompt is gone (answered, timed out, the
     * session ended).
     */
    fun answer(allow: Boolean, always: Boolean, key: Long): Boolean {
        val p = _prompt.value
        if (consent != Consent.Asking || p == null || key != sessionKey || p.sessionKey != key) return false
        main.removeCallbacks(timeout)
        _prompt.value = null
        app?.let { Notifications.cancelBrowseConsent(it) }
        if (allow) {
            consent = Consent.Allowed
            if (always) {
                AppSettings.setBrowseAlways(p.peerId, true)
                stopped = false
            }
        } else {
            consent = Consent.Unknown
            deniedAt = SystemClock.elapsedRealtime()
        }
        drain()
        return true
    }

    private fun onTimeout() {
        val key = sessionKey ?: return
        if (consent == Consent.Asking) {
            answer(allow = false, always = false, key = key)
        } else if (waitingPermission) {
            waitingPermission = false
            _askAllFiles.value = null
            drain()
        }
    }

    /** "Stop" on the session line: nothing more is served until the PC asks again and the user allows it. */
    fun stopForSession() {
        if (sessionKey == null) return
        generation++
        // Files it already asked for stop too (the core cancels them on both sides).
        fetched.filterValues { !it.ended }.keys.forEach { MyDeskCore.fileControl(it, FileAction.CANCEL) }
        consent = Consent.Unknown
        stopped = true
        deniedAt = SystemClock.elapsedRealtime()
        held.forEach { refuse(it, MediaLibrary.ERR_DENIED, "Browsing was stopped on the phone") }
        held.clear()
        waitingPermission = false
        main.removeCallbacks(timeout)
        main.removeCallbacks(hideStatus)
        _prompt.value = null
        _askAllFiles.value = null
        _status.value = null
    }

    // ---- permissions ---------------------------------------------------------------

    /** The categories [e] reads; empty when none needs a permission (Files, or nothing valid). */
    private fun categories(e: CoreEvent): Set<BrowseCategory> = when (e) {
        is CoreEvent.BrowseList -> setOfNotNull(BrowseCategory.of(e.category))
        is CoreEvent.BrowseFolders -> setOfNotNull(BrowseCategory.of(e.category))
        is CoreEvent.BrowseThumb -> setOfNotNull(MediaLibrary.categoryOf(e.id))
        is CoreEvent.BrowseFetch -> e.ids.mapNotNull { MediaLibrary.categoryOf(it) }.toSet()
        else -> emptySet()
    }

    private fun afterConsent(ctx: Context, e: CoreEvent) {
        val cats = categories(e)
        // Files with neither all-files access nor a shared folder. Only reached
        // after consent, and the answer stays nofolders unless the user grants
        // access meanwhile (the request waits for that, like the media dialog).
        if (BrowseCategory.Files in cats && !MediaLibrary.hasFiles(ctx)) {
            if (waitingPermission) return hold(e)
            val peer = (MyDeskCore.connection.value as? Connection.Sharing)?.peer?.name ?: "Your PC"
            if (MyDeskCore.uiVisible && !askedAllFiles) {
                askedAllFiles = true
                waitingPermission = true
                hold(e)
                _askAllFiles.value = peer
                main.removeCallbacks(timeout)
                main.postDelayed(timeout, ANSWER_TIMEOUT_MS)
                return
            }
            tellAllFiles(ctx, peer)
        }
        val access = cats.map { MediaLibrary.access(ctx, it) }
        if (MediaAccess.None !in access) return execute(ctx, e, limited = MediaAccess.Limited in access)
        if (waitingPermission) return hold(e)
        val peer = (MyDeskCore.connection.value as? Connection.Sharing)?.peer?.name ?: "Your PC"
        if (MyDeskCore.uiVisible && !askedPermission) {
            // Android's own dialog, right after the consent; the requests wait for it.
            askedPermission = true
            waitingPermission = true
            hold(e)
            _askPermission.value = true
            main.removeCallbacks(timeout)
            main.postDelayed(timeout, ANSWER_TIMEOUT_MS)
            return
        }
        val noun = cats.firstOrNull { MediaLibrary.access(ctx, it) == MediaAccess.None }?.noun ?: "photos"
        refuse(e, MediaLibrary.ERR_PERMISSION, "MyDesk is not allowed to see $noun on this phone")
        if (toldPermission) return
        toldPermission = true
        noticeForFiles = false
        // askedPermission: Android hands back the dialog's result while MainActivity
        // is still paused (uiVisible false), yet the user is looking at the app.
        if (MyDeskCore.uiVisible || askedPermission) {
            // Already asked in this session and refused: no second system dialog, only a word.
            MyDeskCore.say("Allow MyDesk to see your $noun so $peer can browse them")
        } else {
            // Opening MyDesk (from the notification or not) asks for the permission.
            _askPermission.value = true
            Notifications.showBrowsePermission(ctx, peer, noun)
        }
    }

    /** Once a session: where to allow all files, after the PC found nothing to browse. */
    private fun tellAllFiles(ctx: Context, peer: String) {
        if (toldAllFiles) return
        toldAllFiles = true
        if (MyDeskCore.uiVisible || askedAllFiles) {
            MyDeskCore.say("To let $peer browse your files, allow all files in Settings > Browsing")
        } else {
            // Opening MyDesk (from the notification or not) offers it.
            _askAllFiles.value = peer
            noticeForFiles = true
            Notifications.showBrowsePermission(ctx, peer, BrowseCategory.Files.noun)
        }
    }

    /** "Let <PC> browse your files?": Continue (Android's page or dialog opens next) or Not now. */
    fun allFilesAnswered(opening: Boolean) {
        _askAllFiles.value = null
        askedAllFiles = true
        // Not now: the waiting requests get their nofolders now. Continue: when Android's screen closes.
        if (!opening) onPermissionResult()
    }

    /** MainActivity is showing Android's permission dialog. */
    fun permissionAskStarted() {
        _askPermission.value = false
        // A dialog opened from the notification counts as asked too.
        askedPermission = true
    }

    /** Android's permission dialog closed (granted or not): the waiting requests go on. */
    fun onPermissionResult() {
        val ctx = app ?: return
        val granted = if (noticeForFiles) MediaLibrary.hasFiles(ctx) else MediaLibrary.access(ctx, BrowseCategory.Photos) != MediaAccess.None
        if (granted) Notifications.cancelBrowsePermission(ctx)
        if (!waitingPermission) return
        waitingPermission = false
        if (consent != Consent.Asking) main.removeCallbacks(timeout)
        drain()
    }

    // ---- serving ---------------------------------------------------------------

    private fun execute(ctx: Context, e: CoreEvent, limited: Boolean) {
        val h = MyDeskCore.handle
        if (h == 0L) return
        val gen = generation
        when (e) {
            is CoreEvent.BrowseList -> {
                val cat = BrowseCategory.of(e.category) ?: return refuse(e, MediaLibrary.ERR_FAILED, "Unknown category ${e.category}")
                noteActivity(cat)
                listExec.execute {
                    if (gen != generation) return@execute
                    val json = answerOf { MediaLibrary.list(ctx, cat, e.folder, e.offset, e.limit, limited).toString() }
                    if (gen == generation) reply(h, e.reqId, json)
                }
            }
            is CoreEvent.BrowseFolders -> {
                val cat = BrowseCategory.of(e.category) ?: return refuse(e, MediaLibrary.ERR_FAILED, "Unknown category ${e.category}")
                noteActivity(cat)
                listExec.execute {
                    if (gen != generation) return@execute
                    val json = answerOf { MediaLibrary.folders(ctx, cat).toString() }
                    if (gen == generation) reply(h, e.reqId, json)
                }
            }
            is CoreEvent.BrowseThumb -> thumbExec.execute {
                if (gen != generation) return@execute
                val jpeg = MediaLibrary.thumbnail(ctx, e.id, e.px)
                if (gen == generation) thumb(h, e.reqId, jpeg)
            }
            is CoreEvent.BrowseFetch -> {
                noteActivity(null)
                listExec.execute {
                    val opened = ArrayList<FetchedFile>(e.ids.size)
                    for (id in e.ids) {
                        if (gen != generation) break
                        MediaLibrary.openForFetch(ctx, id)?.let { opened += it }
                    }
                    main.post { sendFetched(ctx, gen, e.fetchId, opened) }
                }
            }
            else -> Unit
        }
    }

    /** The reply JSON of [block], or the error it ran into. */
    private inline fun answerOf(block: () -> String): String = try {
        block()
    } catch (e: BrowseException) {
        MediaLibrary.errorJson(e.code, e.message ?: "")
    } catch (e: SecurityException) {
        // The permission was revoked between the check and the query.
        MediaLibrary.errorJson(MediaLibrary.ERR_PERMISSION, "MyDesk is not allowed to read that")
    } catch (e: Exception) {
        Log.w(TAG, "browse request failed", e)
        MediaLibrary.errorJson(MediaLibrary.ERR_FAILED, e.message ?: e.toString())
    }

    /** Main thread: hands the opened files to the core (it owns each descriptor from then on). */
    private fun sendFetched(ctx: Context, gen: Int, fetchId: Long, opened: List<FetchedFile>) {
        val h = MyDeskCore.handle
        if (gen != generation || h == 0L || sessionKey == null) {
            opened.forEach { FileSaver.closeFd(it.fd) }
            return
        }
        if (opened.isEmpty()) {
            // No per-item error on the wire: the fetch as a whole fails.
            listExec.execute { reply(h, fetchId, MediaLibrary.errorJson(MediaLibrary.ERR_NOT_FOUND, "Those items are no longer on the phone")) }
            return
        }
        var sent = 0
        for ((i, f) in opened.withIndex()) {
            // Claimed before the call: the core may announce it at once.
            claims += f.name
            val error = try {
                NativeBridge.sendFetched(h, fetchId, f.id, f.fd, f.name, f.size, f.mime)
            } catch (e: UnsatisfiedLinkError) {
                // An older native library: the descriptors are still ours.
                Log.e(TAG, "sendFetched missing from the native library", e)
                claims.remove(f.name)
                opened.drop(i).forEach { FileSaver.closeFd(it.fd) }
                break
            }
            if (error != null) {
                // The core closed the descriptor; this file will never be announced.
                claims.remove(f.name)
                Log.w(TAG, "could not send ${f.name}: $error")
            } else {
                sent++
            }
        }
        if (sent > 0) {
            TransferService.start(ctx)
            publishStatus(active = true)
        } else {
            // Every send was refused: answer now instead of letting the PC wait out its timeout.
            listExec.execute { reply(h, fetchId, MediaLibrary.errorJson(MediaLibrary.ERR_FAILED, "Could not send those items")) }
        }
    }

    private fun reply(h: Long, reqId: Long, json: String) {
        try {
            NativeBridge.browseReply(h, reqId, json)?.let { Log.w(TAG, "browseReply: $it") }
        } catch (e: UnsatisfiedLinkError) {
            Log.e(TAG, "browseReply missing from the native library", e)
        }
    }

    private fun thumb(h: Long, reqId: Long, jpeg: ByteArray?) {
        try {
            NativeBridge.thumbReply(h, reqId, jpeg)?.let { Log.w(TAG, "thumbReply: $it") }
        } catch (e: UnsatisfiedLinkError) {
            Log.e(TAG, "thumbReply missing from the native library", e)
        }
    }

    /** Answers [e] with an error at once (a fetch is answered under its fetch id). Off the main thread. */
    private fun refuse(e: CoreEvent, code: String, message: String) {
        val h = MyDeskCore.handle
        if (h == 0L) return
        when (e) {
            is CoreEvent.BrowseList -> listExec.execute { reply(h, e.reqId, MediaLibrary.errorJson(code, message)) }
            is CoreEvent.BrowseFolders -> listExec.execute { reply(h, e.reqId, MediaLibrary.errorJson(code, message)) }
            is CoreEvent.BrowseThumb -> thumbExec.execute { thumb(h, e.reqId, null) }
            is CoreEvent.BrowseFetch -> listExec.execute { reply(h, e.fetchId, MediaLibrary.errorJson(code, message)) }
            else -> Unit
        }
    }

    // ---- the session line --------------------------------------------------------

    private fun noteActivity(cat: BrowseCategory?) {
        if (cat != null) lastWhat = cat.noun
        publishStatus(active = true)
    }

    /** [active]: a request just came; otherwise the line hides unless fetched files are still going. */
    private fun publishStatus(active: Boolean) {
        val peer = (MyDeskCore.connection.value as? Connection.Sharing)?.peer?.name
        val sending = fetched.values.count { !it.ended } + claims.size
        main.removeCallbacks(hideStatus)
        if (peer == null || consent != Consent.Allowed || (!active && sending == 0)) {
            _status.value = null
            return
        }
        _status.value = BrowseStatus(peer, lastWhat, sending)
        main.postDelayed(hideStatus, ACTIVE_MS)
    }

    // ---- fetched files' events (from MyDeskCore, main thread) ------------------------

    /**
     * True if outgoing file [id] is one the PC fetched; its events then go
     * to [onFetchedProgress] / [onFetchedEnded], not to a send batch. The
     * core announces a file under the name it was given, so the first event
     * of an unknown id is matched by name.
     */
    fun claim(id: Long, name: String): Boolean {
        if (id in fetched || id in retired) return true
        val i = claims.indexOf(name)
        if (i < 0) return false
        claims.removeAt(i)
        fetched[id] = FileItem(id, name, outgoing = true, bytes = 0L, total = 0L, stage = FileStage.Waiting)
        return true
    }

    fun onFetchedProgress(e: CoreEvent.FileProgress) {
        val cur = fetched[e.id] ?: return
        val stage = when (e.state) {
            CoreEvent.STATE_WAITING -> FileStage.Waiting
            CoreEvent.STATE_QUEUED -> FileStage.Queued
            CoreEvent.STATE_PAUSED -> FileStage.Paused
            else -> FileStage.Active
        }
        fetched[e.id] = cur.copy(bytes = e.bytes, total = e.total, stage = stage, byPeer = stage == FileStage.Paused && e.pausedByPeer)
    }

    /** Sent, failed or cancelled. Returns its size (for the session log), 0 if unknown. */
    fun onFetchedEnded(id: Long): Long {
        retired.remove(id)
        val size = fetched.remove(id)?.total ?: 0L
        publishStatus(active = _status.value != null)
        return size
    }

    fun hasActiveFetches(): Boolean = fetched.isNotEmpty() || claims.isNotEmpty()

    /** The transfer notification while only fetched files move. */
    fun transferSummary(peerName: String): TransferSummary? {
        if (!hasActiveFetches()) return null
        val cur = fetched.values.prominent()
        val left = fetched.size + claims.size
        val title = if (left > 1) "Sending $left files to $peerName" else "Sending to $peerName"
        if (cur == null) return TransferSummary(title, "Getting ready…", -1)
        val pct = if (cur.total > 0 && cur.stage == FileStage.Active) ((cur.bytes * 100) / cur.total).toInt().coerceIn(0, 100) else -1
        val text = "${cur.name} · ${if (cur.total > 0) "${TransferText.size(cur.bytes)} of ${TransferText.size(cur.total)}" else "asked for by $peerName"}"
        return TransferSummary(title, text, pct, cur.id, cur.stage == FileStage.Paused)
    }
}

/**
 * Allow / Always allow / Don't allow on the "wants to browse" notification.
 * Not exported: only MyDesk's own PendingIntents reach it. Main thread.
 */
class BrowseConsentReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (!intent.hasExtra(EXTRA_SESSION)) return
        val key = intent.getLongExtra(EXTRA_SESSION, 0L)
        val (allow, always) = when (intent.action) {
            ACTION_ALLOW -> true to false
            ACTION_ALWAYS -> true to true
            ACTION_DENY -> false to false
            else -> return
        }
        // A no-op when the app is already running (it is: the prompt came through it).
        MyDeskCore.start(context)
        Notifications.cancelBrowseConsent(context)
        if (!BrowseServer.answer(allow, always, key)) {
            Toast.makeText(context.applicationContext, "That request has ended", Toast.LENGTH_SHORT).show()
        }
    }

    companion object {
        const val ACTION_ALLOW = "app.mydesk.files.BROWSE_ALLOW"
        const val ACTION_ALWAYS = "app.mydesk.files.BROWSE_ALWAYS"
        const val ACTION_DENY = "app.mydesk.files.BROWSE_DENY"

        /** The session ([Connection.Sharing.sinceMs]) the prompt was for. */
        const val EXTRA_SESSION = "session"
    }
}
