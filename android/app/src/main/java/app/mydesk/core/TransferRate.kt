package app.mydesk.core

import java.util.Locale
import kotlin.math.ceil

/** Speed of a transfer and, when the size is known, the time left. */
data class Rate(val bytesPerSec: Double, val secondsLeft: Long?)

/**
 * Measures a transfer's speed over the last few seconds of progress events
 * (a sliding window, so the figure is steady but follows real changes).
 * Main thread only.
 */
class RateMeter {
    private val times = ArrayDeque<Long>()
    private val amounts = ArrayDeque<Long>()
    private var key: Any? = null

    /** Records [bytes] of [total] at [nowMs] (elapsedRealtime) for the file [fileKey]. */
    fun update(fileKey: Any?, bytes: Long, total: Long, nowMs: Long): Rate? {
        if (fileKey != key || (amounts.isNotEmpty() && bytes < amounts.last())) reset()
        key = fileKey
        times.addLast(nowMs)
        amounts.addLast(bytes)
        while (times.size > 2 && nowMs - times.first() > WINDOW_MS) {
            times.removeFirst()
            amounts.removeFirst()
        }
        val span = nowMs - times.first()
        if (span < MIN_SPAN_MS) return null
        val perSec = (bytes - amounts.first()) * 1000.0 / span
        if (perSec <= 0.0) return Rate(0.0, null)
        val left = if (total > 0 && bytes < total) ceil((total - bytes) / perSec).toLong() else null
        return Rate(perSec, left)
    }

    /** True while measuring [fileKey] (since its last [update], until a [reset]). */
    fun isFor(fileKey: Any?): Boolean = key != null && key == fileKey

    fun reset() {
        times.clear()
        amounts.clear()
        key = null
    }

    private companion object {
        const val WINDOW_MS = 4000L
        const val MIN_SPAN_MS = 700L
    }
}

object TransferText {
    fun size(bytes: Long): String = when {
        bytes >= 1L shl 30 -> String.format(Locale.US, "%.2f GB", bytes / (1024.0 * 1024 * 1024))
        bytes >= 1L shl 20 -> String.format(Locale.US, "%.1f MB", bytes / (1024.0 * 1024))
        bytes >= 1L shl 10 -> "${bytes shr 10} KB"
        else -> "$bytes B"
    }

    fun speed(bytesPerSec: Double): String = when {
        bytesPerSec >= 1024.0 * 1024 -> String.format(Locale.US, "%.1f MB/s", bytesPerSec / (1024.0 * 1024))
        bytesPerSec >= 1024.0 -> String.format(Locale.US, "%.0f KB/s", bytesPerSec / 1024.0)
        else -> String.format(Locale.US, "%.0f B/s", bytesPerSec)
    }

    fun timeLeft(seconds: Long): String = when {
        seconds < 60 -> "${seconds.coerceAtLeast(1)} s left"
        seconds < 3600 -> "${(seconds + 59) / 60} min left"
        else -> "${seconds / 3600} h ${(seconds % 3600) / 60} min left"
    }

    /** "12.3 MB of 1.20 GB · 8.4 MB/s · 2 min left" (parts that are unknown are left out). */
    fun progress(bytes: Long, total: Long, rate: Rate?): String {
        val parts = ArrayList<String>(3)
        parts += if (total > 0) "${size(bytes)} of ${size(total)}" else size(bytes)
        if (rate != null) {
            if (rate.bytesPerSec > 0.0) {
                parts += speed(rate.bytesPerSec)
                rate.secondsLeft?.let { parts += timeLeft(it) }
            } else {
                parts += "stalled"
            }
        }
        return parts.joinToString(" · ")
    }

    /**
     * One file's state for cards and the notification: "Waiting for Office PC
     * to accept", "Queued", "12 MB of 1.20 GB · 8.4 MB/s · 2 min left",
     * "Paused on Office PC · 12 MB of 1.20 GB", "Cancelled", ... [peer] is
     * the other device; [rate] is used only for the active file.
     */
    fun status(item: FileItem, peer: String, rate: Rate?): String {
        val amount = if (item.total > 0) "${size(item.bytes)} of ${size(item.total)}" else size(item.bytes)
        return when (item.stage) {
            FileStage.Waiting -> "Waiting for $peer to accept"
            FileStage.Queued -> "Queued"
            FileStage.Active -> progress(item.bytes, item.total, rate)
            FileStage.Paused -> {
                val who = if (item.byPeer) "Paused on $peer" else "Paused"
                if (item.bytes > 0) "$who · $amount" else who
            }
            FileStage.Saving -> "Moving it to Downloads/MyDesk"
            FileStage.Done -> if (item.outgoing) "Sent" else "Saved"
            FileStage.Cancelled -> if (item.byPeer) "Cancelled on $peer" else "Cancelled"
            FileStage.Failed -> item.msg?.let { "Failed: $it" } ?: "Failed"
        }
    }
}
