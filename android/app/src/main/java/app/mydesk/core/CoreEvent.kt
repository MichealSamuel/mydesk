package app.mydesk.core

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
    }

    data class Input(val input: RemoteInput) : CoreEvent

    data class FileOffer(val id: Long, val name: String, val size: Long, val mime: String) : CoreEvent

    data class FileProgress(
        val id: Long?,
        val name: String,
        val bytes: Long,
        val total: Long,
        val outgoing: Boolean,
    ) : CoreEvent

    data class FileSaved(val id: Long, val name: String, val path: String) : CoreEvent

    data class FileSent(val name: String) : CoreEvent

    /** A transfer failed; [id] is the offer id (incoming) or null (outgoing). */
    data class FileFailed(val id: Long?, val name: String, val outgoing: Boolean, val msg: String) : CoreEvent

    data object KeyframeRequested : CoreEvent

    data class Clipboard(val text: String) : CoreEvent

    data class Disconnected(val reason: String) : CoreEvent

    data class Failure(val msg: String) : CoreEvent

    companion object {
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
                    id = if (o.isNull("id")) null else o.getLong("id"),
                    name = o.getString("name"),
                    bytes = o.getLong("bytes"),
                    total = o.getLong("total"),
                    outgoing = o.getBoolean("outgoing"),
                )
                "FileSaved" -> FileSaved(o.getLong("id"), o.getString("name"), o.getString("path"))
                "FileSent" -> FileSent(o.getString("name"))
                "FileFailed" -> FileFailed(
                    id = if (o.isNull("id")) null else o.getLong("id"),
                    name = o.getString("name"),
                    outgoing = o.getBoolean("outgoing"),
                    msg = o.getString("msg"),
                )
                "KeyframeRequested" -> KeyframeRequested
                "Clipboard" -> Clipboard(o.getString("text"))
                "Disconnected" -> Disconnected(o.getString("reason"))
                "Error" -> Failure(o.getString("msg"))
                else -> Failure("Unknown event type: $type")
            }
        } catch (e: JSONException) {
            Failure("Malformed event from core: ${e.message}")
        }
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
