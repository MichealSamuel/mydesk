package app.mydesk.core

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/** Events from [NativeBridge.pollEvent]. Mirrors `android/rust/src/events.rs`. */
sealed interface CoreEvent {
    data class Connected(
        val peerName: String,
        val peerId: String,
        val peerFingerprint: String,
        /** The peer's identity colour slot (0..5) from its Hello. */
        val peerColor: Int,
        val newlyPaired: Boolean,
    ) : CoreEvent

    data class SessionRequest(val role: String) : CoreEvent {
        val wantsControl: Boolean get() = role == "Control"

        /** False when the PC asks for files only (no screen). */
        val wantsScreen: Boolean get() = role != "FilesOnly"
    }

    data class Input(val input: RemoteInput) : CoreEvent

    data class FileOffer(val id: Long, val name: String, val size: Long, val mime: String) : CoreEvent

    /**
     * A file's progress or state change, either direction. [state] is one of
     * [STATE_WAITING] (offered, not accepted yet), [STATE_QUEUED],
     * [STATE_ACTIVE] or [STATE_PAUSED]; [pausedByPeer] is only meaningful
     * when paused. The first event of an outgoing file is "waiting" with its id.
     */
    data class FileProgress(
        val id: Long,
        val name: String,
        val bytes: Long,
        val total: Long,
        val outgoing: Boolean,
        val state: String,
        val pausedByPeer: Boolean,
    ) : CoreEvent

    data class FileSaved(val id: Long, val name: String, val path: String) : CoreEvent

    data class FileSent(val id: Long, val name: String) : CoreEvent

    /**
     * A transfer ended without the file. [cancelled]: cancelled (on this
     * device, or on the other one when [byPeer]); not an error.
     */
    data class FileFailed(
        val id: Long,
        val name: String,
        val outgoing: Boolean,
        val msg: String,
        val cancelled: Boolean,
        val byPeer: Boolean,
    ) : CoreEvent

    data object KeyframeRequested : CoreEvent

    data class Clipboard(val text: String) : CoreEvent

    data class Disconnected(val reason: String) : CoreEvent

    data class Failure(val msg: String) : CoreEvent

    /*
     * The PC browses this phone (docs/BROWSE.md). [category] is "photos",
     * "videos", "music" or "files"; ids are the stable strings MediaLibrary
     * hands out ("img:42", "doc:..."). Answered through BrowseServer.
     */

    /** A page of items, newest first; [folder]: an album/bucket id or a Files folder id, null for all. */
    data class BrowseList(val reqId: Long, val category: String, val folder: String?, val offset: Int, val limit: Int) : CoreEvent

    /** Albums / buckets of a category, or the shared roots for "files". */
    data class BrowseFolders(val reqId: Long, val category: String) : CoreEvent

    /** A JPEG thumbnail of item [id], at most [px] on its long side. */
    data class BrowseThumb(val reqId: Long, val id: String, val px: Int) : CoreEvent

    /** Send these items to the PC (auto-accepted there). */
    data class BrowseFetch(val fetchId: Long, val ids: List<String>) : CoreEvent

    companion object {
        const val STATE_WAITING = "waiting"
        const val STATE_QUEUED = "queued"
        const val STATE_ACTIVE = "active"
        const val STATE_PAUSED = "paused"

        fun parse(json: String): CoreEvent = try {
            val o = JSONObject(json)
            when (val type = o.getString("type")) {
                "Connected" -> Connected(
                    peerName = o.getString("peerName"),
                    peerId = o.getString("peerId"),
                    peerFingerprint = o.getString("peerFingerprint"),
                    peerColor = o.optInt("peerColor", 0),
                    newlyPaired = o.getBoolean("newlyPaired"),
                )
                "SessionRequest" -> SessionRequest(o.getString("role"))
                "Input" -> RemoteInput.parse(o.getJSONObject("input"))?.let { Input(it) }
                    ?: Failure("Unknown input: $json")
                "FileOffer" -> FileOffer(o.getLong("id"), o.getString("name"), o.getLong("size"), o.getString("mime"))
                "FileProgress" -> FileProgress(
                    id = o.getLong("id"),
                    name = o.getString("name"),
                    bytes = o.getLong("bytes"),
                    total = o.getLong("total"),
                    outgoing = o.getBoolean("outgoing"),
                    state = o.optString("state", STATE_ACTIVE),
                    pausedByPeer = o.optBoolean("pausedByPeer", false),
                )
                "FileSaved" -> FileSaved(o.getLong("id"), o.getString("name"), o.getString("path"))
                "FileSent" -> FileSent(o.getLong("id"), o.getString("name"))
                "FileFailed" -> FileFailed(
                    id = o.getLong("id"),
                    name = o.getString("name"),
                    outgoing = o.getBoolean("outgoing"),
                    msg = o.getString("msg"),
                    cancelled = o.optBoolean("cancelled", false),
                    byPeer = o.optBoolean("byPeer", false),
                )
                "KeyframeRequested" -> KeyframeRequested
                "Clipboard" -> Clipboard(o.getString("text"))
                "Disconnected" -> Disconnected(o.getString("reason"))
                "Error" -> Failure(o.getString("msg"))
                "BrowseList" -> BrowseList(
                    reqId = o.getLong("reqId"),
                    category = o.getString("category"),
                    // isNull is also true for a missing key; optString would turn null into "null".
                    folder = if (o.isNull("folder")) null else o.getString("folder"),
                    offset = o.optInt("offset", 0),
                    limit = o.optInt("limit", 100),
                )
                "BrowseFolders" -> BrowseFolders(o.getLong("reqId"), o.getString("category"))
                "BrowseThumb" -> BrowseThumb(o.getLong("reqId"), o.getString("id"), o.optInt("px", 256))
                "BrowseFetch" -> BrowseFetch(o.getLong("fetchId"), strings(o.optJSONArray("ids")))
                else -> Failure("Unknown event type: $type")
            }
        } catch (e: JSONException) {
            Failure("Malformed event from core: ${e.message}")
        }

        private fun strings(a: JSONArray?): List<String> =
            if (a == null) emptyList() else (0 until a.length()).map { a.getString(it) }
    }
}

/** Controller input. Coordinates are 0..65535 over the video frame. */
sealed interface RemoteInput {
    data class Pointer(val x: Int, val y: Int, val buttons: Int) : RemoteInput
    data class Wheel(val dx: Int, val dy: Int) : RemoteInput
    data class Touch(val id: Int, val action: String, val x: Int, val y: Int) : RemoteInput
    data class Key(val usage: Int, val down: Boolean, val mods: Int) : RemoteInput
    data class Text(val text: String) : RemoteInput
    data class GlobalAction(val action: String) : RemoteInput

    companion object {
        const val COORD_MAX = 65535
        const val BUTTON_LEFT = 1
        const val BUTTON_RIGHT = 2
        const val BUTTON_MIDDLE = 4

        fun parse(o: JSONObject): RemoteInput? = when (o.getString("kind")) {
            "Pointer" -> Pointer(o.getInt("x"), o.getInt("y"), o.getInt("buttons"))
            "Wheel" -> Wheel(o.getInt("dx"), o.getInt("dy"))
            "Touch" -> Touch(o.getInt("id"), o.getString("action"), o.getInt("x"), o.getInt("y"))
            "Key" -> Key(o.getInt("usage"), o.getBoolean("down"), o.getInt("mods"))
            "Text" -> Text(o.getString("text"))
            "System" -> GlobalAction(o.getString("action"))
            else -> null
        }
    }
}
