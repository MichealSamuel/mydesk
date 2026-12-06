package app.mydesk.capture

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import app.mydesk.core.FrameFlags
import java.nio.ByteBuffer
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** Receives encoded access units on the encoder's drain thread. */
fun interface FrameSink {
    /** Bytes are `[offset, offset + size)` of the direct buffer [buf]; valid only during the call. */
    fun onFrame(buf: ByteBuffer, offset: Int, size: Int, ptsUs: Long, flags: Int, width: Int, height: Int)
}

/**
 * H.264 encoder with Surface input (fed by a VirtualDisplay), tuned for low
 * latency screen sharing: real-time priority, no B-frames, rare periodic
 * keyframes (the controller asks for one after loss), and frame repeat when
 * the screen is static.
 */
class H264Encoder private constructor(
    private val codec: MediaCodec,
    val width: Int,
    val height: Int,
    val bitrateKbps: Int,
    val fps: Int,
    private val sink: FrameSink,
) {
    val inputSurface: Surface = codec.createInputSurface()

    @Volatile
    private var running = true
    private var csd: ByteArray? = null
    private var lastSyncRequest = 0L
    private val thread = Thread({ drain() }, "mydesk-encoder")

    init {
        codec.start()
        thread.start()
    }

    private fun drain() {
        val info = MediaCodec.BufferInfo()
        while (running) {
            val index = try {
                codec.dequeueOutputBuffer(info, 10_000)
            } catch (e: IllegalStateException) {
                Log.w(TAG, "dequeue failed", e)
                break
            }
            if (index < 0) continue // TRY_AGAIN_LATER / FORMAT_CHANGED
            try {
                val buf = codec.getOutputBuffer(index)
                if (buf != null && info.size > 0) deliver(buf, info)
            } catch (e: Exception) {
                Log.w(TAG, "frame delivery failed", e)
            }
            val released = try {
                codec.releaseOutputBuffer(index, false)
                true
            } catch (e: IllegalStateException) {
                false
            }
            if (!released || info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) break
        }
    }

    private fun deliver(buf: ByteBuffer, info: MediaCodec.BufferInfo) {
        val isConfig = info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0
        val isKey = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
        if (isConfig) {
            val bytes = ByteArray(info.size)
            val dup = buf.duplicate()
            dup.position(info.offset)
            dup.get(bytes)
            csd = bytes
            sink.onFrame(buf, info.offset, info.size, info.presentationTimeUs, FrameFlags.CONFIG, width, height)
            return
        }
        val flags = if (isKey) FrameFlags.KEYFRAME else 0
        val config = csd
        if (isKey && config != null && !startsWithSps(buf, info.offset, info.size)) {
            // Make every keyframe decodable on its own (KEY_PREPEND_HEADER_TO_SYNC_FRAMES
            // is API 29+ and not honoured by every encoder).
            val joined = ByteBuffer.allocateDirect(config.size + info.size)
            joined.put(config)
            val dup = buf.duplicate()
            dup.limit(info.offset + info.size)
            dup.position(info.offset)
            joined.put(dup)
            sink.onFrame(joined, 0, joined.capacity(), info.presentationTimeUs, flags, width, height)
        } else {
            sink.onFrame(buf, info.offset, info.size, info.presentationTimeUs, flags, width, height)
        }
    }

    /** Ask for an IDR frame now (rate-limited to one per 250 ms). */
    fun requestKeyframe() {
        val now = SystemClock.elapsedRealtime()
        if (now - lastSyncRequest < 250) return
        lastSyncRequest = now
        try {
            codec.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
        } catch (e: IllegalStateException) {
            Log.w(TAG, "keyframe request failed", e)
        }
    }

    private var stopped = false

    /** Idempotent; call from the thread that created the encoder. */
    fun stop() {
        if (stopped) return
        stopped = true
        running = false
        try {
            thread.join(500)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
        }
        try {
            codec.stop()
        } catch (e: IllegalStateException) {
            Log.w(TAG, "codec stop", e)
        }
        codec.release()
        inputSurface.release()
    }

    companion object {
        private const val TAG = "H264Encoder"
        private const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
        const val MAX_LONG_SIDE = 1920
        const val FPS = 30
        private const val BITRATE_1080P_KBPS = 8000
        private const val I_FRAME_INTERVAL_S = 60
        private const val REPEAT_AFTER_US = 100_000L

        /**
         * Creates and starts an encoder for a display of [displayW]x[displayH],
         * scaled so the long side is at most [MAX_LONG_SIDE] with dimensions the
         * codec accepts (even, aligned). Throws if no AVC encoder works.
         */
        fun create(displayW: Int, displayH: Int, sink: FrameSink): H264Encoder {
            val codec = MediaCodec.createEncoderByType(MIME)
            try {
                val caps = codec.codecInfo.getCapabilitiesForType(MIME)
                val video = caps.videoCapabilities ?: error("This phone's video encoder reports no capabilities")s
                val (w, h) = pickSize(displayW, displayH, video)
                var kbps = (BITRATE_1080P_KBPS.toLong() * w * h / (1920L * 1080L)).toInt().coerceIn(1500, 12000)
                val maxBps = video.bitrateRange.upper
                if (maxBps > 0) kbps = min(kbps, maxBps / 1000)
                try {
                    codec.configure(format(w, h, kbps, full = true), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                } catch (e: Exception) {
                    // Some vendor encoders reject optional keys; retry with the basics.
                    Log.w(TAG, "full format rejected, retrying minimal", e)
                    codec.reset()
                    codec.configure(format(w, h, kbps, full = false), null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                }
                return H264Encoder(codec, w, h, kbps, FPS, sink)
            } catch (e: Exception) {
                codec.release()
                throw e
            }
        }

        private fun pickSize(dw: Int, dh: Int, video: MediaCodecInfo.VideoCapabilities): Pair<Int, Int> {
            var limit = MAX_LONG_SIDE
            while (true) {
                val scale = min(1.0, limit.toDouble() / max(dw, dh))
                val wa = max(2, video.widthAlignment)
                val ha = max(2, video.heightAlignment)
                val w = max(wa, ((dw * scale).roundToInt() / wa) * wa)
                val h = max(ha, ((dh * scale).roundToInt() / ha) * ha)
                if (video.isSizeSupported(w, h) || limit <= 640) return w to h
                limit -= 160
            }
        }

        private fun format(w: Int, h: Int, kbps: Int, full: Boolean): MediaFormat =
            MediaFormat.createVideoFormat(MIME, w, h).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
                setInteger(MediaFormat.KEY_BIT_RATE, kbps * 1000)
                setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
                // Keyframes come on request (PARAMETER_KEY_REQUEST_SYNC_FRAME).
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, I_FRAME_INTERVAL_S)
                // Re-send the last frame after 100 ms without changes (static screen).
                setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, REPEAT_AFTER_US)
                if (full) {
                    setInteger(MediaFormat.KEY_PRIORITY, 0) // 0 = real time (API 23)
                    setInteger(MediaFormat.KEY_LATENCY, 1) // frames of encoder latency (API 26, encoder only)
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                        setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
                        setInteger(MediaFormat.KEY_PREPEND_HEADER_TO_SYNC_FRAMES, 1)
                    }
                    // KEY_LOW_LATENCY (API 30) is decoder-only, so it is not set here.
                }
            }

        /** True if the Annex B data starts with an SPS NAL unit (type 7). */
        private fun startsWithSps(buf: ByteBuffer, offset: Int, size: Int): Boolean {
            var i = offset
            val end = offset + min(size, 8)
            while (i < end && buf.get(i).toInt() == 0) i++
            if (i >= end || buf.get(i).toInt() != 1 || i + 1 >= offset + size) return false
            return (buf.get(i + 1).toInt() and 0x1f) == 7
        }
    }
}
