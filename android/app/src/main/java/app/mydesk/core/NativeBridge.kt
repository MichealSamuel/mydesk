package app.mydesk.core

import java.nio.ByteBuffer

/**
 * JNI surface of `libmydesk_android.so` (crate `android/rust`, built by cargo-ndk
 * into `app/src/main/jniLibs`). Every function takes the handle returned by [init].
 *
 * Errors never throw (except [init]): they arrive as `Error` events from
 * [pollEvent]. Asynchronous work (dialling, file transfer) reports through
 * events too. Keep this file in sync with `android/rust/src/lib.rs`.
 */
object NativeBridge {
    /** Set if the native library could not be loaded (e.g. built without cargo-ndk). */
    @Volatile
    var loadError: Throwable? = null
        private set

    init {
        try {
            System.loadLibrary("mydesk_android")
        } catch (t: UnsatisfiedLinkError) {
            loadError = t
        }
    }

    val isLoaded: Boolean get() = loadError == null

    /**
     * Loads or creates the device identity and trust store in [filesDir].
     * [color] is this device's identity colour slot (0..5), announced in
     * `Hello.color`. Throws on failure.
     */
    @JvmStatic external fun init(filesDir: String, deviceName: String, color: Int): Long

    /** New colour slot (0..5) for this device; peers see it from the next connection. */
    @JvmStatic external fun setColor(handle: Long, color: Int)

    /** New name announced to peers from the next connection. */
    @JvmStatic external fun setDeviceName(handle: Long, name: String)

    /** Round-trip time of the current session in ms, or -1 when not connected. */
    @JvmStatic external fun rttMs(handle: Long): Int

    /** Video frames queued for sending since the session started (dropped frames are not counted). */
    @JvmStatic external fun framesSent(handle: Long): Long

    @JvmStatic external fun destroy(handle: Long)

    /** Short fingerprint of this device, e.g. `4F2A-91C3-0B7E-55D1`. */
    @JvmStatic external fun fingerprint(handle: Long): String?

    /** Next JSON event, or null after [timeoutMs]. See [CoreEvent.parse]. */
    @JvmStatic external fun pollEvent(handle: Long, timeoutMs: Int): String?

    /** Pair with the PC from a scanned `mydesk://` URI. Result: Connected or Error. */
    @JvmStatic external fun dialUri(handle: Long, uri: String)

    /**
     * Reconnect to a trusted device (no QR): at the address discovery finds
     * it at (a fresh [discover] answer, else a quick probe), then its stored
     * addresses. Result: Connected or Error.
     */
    @JvmStatic external fun dialKnown(handle: Long, idBase32: String)

    /**
     * Answers the last SessionRequest. With [allowControl] false a Control
     * request is granted as view only; sending (true, false) mid-session
     * downgrades the session to view only.
     */
    @JvmStatic external fun sendDecision(handle: Long, accepted: Boolean, allowControl: Boolean)

    /**
     * Accepts the last SessionRequest, or changes what this phone shares
     * during the session (docs/SESSION_MODES.md). [screen] false = files
     * only: no video and no input ([control] is ignored). Otherwise view
     * only, or control when [control] is set and the PC asked for it. Sent
     * mid-session it tells the PC at once; the stream config a restarted
     * screen sends after it reaches the PC after it, in order.
     */
    @JvmStatic external fun sendGrant(handle: Long, screen: Boolean, control: Boolean)

    @JvmStatic external fun sendStreamConfig(handle: Long, width: Int, height: Int, fps: Int, bitrateKbps: Int)

    /**
     * Sends one encoded access unit (Annex B H.264). [buf] must be a direct
     * buffer; the bytes are `[offset, offset + len)` from the buffer's start
     * (MediaCodec's `BufferInfo.offset/size`). [flags]: 1 = keyframe, 2 = codec config.
     */
    @JvmStatic external fun sendFrame(
        handle: Long,
        buf: ByteBuffer,
        offset: Int,
        len: Int,
        ptsUs: Long,
        flags: Int,
        width: Int,
        height: Int,
    )

    /** Ends the session with Bye. [reason]: see [StopReason]. */
    @JvmStatic external fun stop(handle: Long, reason: Int)

    @JvmStatic external fun isConnected(handle: Long): Boolean

    /**
     * Sends a real file by path. Result: FileProgress (outgoing; the first
     * one has state "waiting" and the file's id), then FileSent or FileFailed.
     */
    @JvmStatic external fun sendFile(handle: Long, path: String)

    /**
     * Sends a file from an open, readable descriptor (a content URI opened
     * with `openFileDescriptor(uri, "r")` and `detachFd()`), without a copy.
     * The core takes ownership of [fd] and closes it, also on error. [name]
     * is what the PC saves it as; [size] in bytes, or -1 if unknown. Results
     * as for [sendFile].
     */
    @JvmStatic external fun sendFileFd(handle: Long, fd: Int, name: String, size: Long)

    @JvmStatic external fun acceptFile(handle: Long, id: Long, dir: String)

    @JvmStatic external fun rejectFile(handle: Long, id: Long)

    /**
     * Pause, resume or cancel a file in either direction, at any stage
     * (waiting for accept, queued, sending). [id] is the id from its events.
     * action: 0 = pause, 1 = resume, 2 = cancel ([FileAction]). Returns null
     * or an error message. The new state arrives as FileProgress / FileFailed.
     */
    @JvmStatic external fun fileControl(handle: Long, id: Long, action: Int): String?

    /**
     * Looks for paired PCs on the local network (UDP broadcast probe, core
     * `discovery`), blocking for up to [timeoutMs]: call it off the main
     * thread. JSON array of `{id, name, addrs: ["ip:port", ...]}` for the
     * PCs that answered; `[]` when none did. [dialKnown] dials the address
     * found here first.
     */
    @JvmStatic external fun discover(handle: Long, timeoutMs: Int): String?

    /**
     * JSON array of `{id, name, fingerprint, addedUnix, lastSeenUnix,
     * hasAddress, nearby, color}`; `nearby`: answered discovery in the last 10 s.
     */
    @JvmStatic external fun trustedDevicesJson(handle: Long): String?

    @JvmStatic external fun forget(handle: Long, idBase32: String)

    // ---- browsing this phone (docs/BROWSE.md) -------------------------------

    /**
     * Answers a BrowseList / BrowseFolders event. [json]:
     * `{"items":[MediaItem...],"next":Int?,"total":Int?}` | `{"folders":[MediaFolder...]}` |
     * `{"error":"denied|permission|nofolders|notfound|failed","message":"..."}`.
     * Returns null on success or an error message. Any thread.
     */
    @JvmStatic external fun browseReply(handle: Long, reqId: Long, json: String): String?

    /** Answers a BrowseThumb event: JPEG bytes, or null when no thumbnail could be made. */
    @JvmStatic external fun thumbReply(handle: Long, reqId: Long, jpeg: ByteArray?): String?

    /**
     * Like [sendFileFd], for item [itemId] of BrowseFetch [fetchId]: announced
     * to the PC with FetchStarted and auto-accepted there. The core takes
     * ownership of [fd] and closes it, also on error. [size] -1 if unknown.
     * Results arrive as outgoing FileProgress / FileSent / FileFailed.
     */
    @JvmStatic external fun sendFetched(handle: Long, fetchId: Long, itemId: String, fd: Int, name: String, size: Long, mime: String): String?
}

/** Values for [NativeBridge.stop], mapped to `ByeReason` in the core. */
object StopReason {
    const val USER_STOP = 0
    const val PERMISSION_REVOKED = 1
    const val SCREEN_LOCKED = 2
}

/** Values for [NativeBridge.fileControl] `action`. */
object FileAction {
    const val PAUSE = 0
    const val RESUME = 1
    const val CANCEL = 2
}

/** Values for [NativeBridge.sendFrame] `flags` (same bits as the core's `frame_flags`). */
object FrameFlags {
    const val KEYFRAME = 1
    const val CONFIG = 2
}
