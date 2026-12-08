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
 * latency screen sharing: real-time priority, no B-frames, keyframes on
 * request (the controller asks after loss) plus a periodic one every few
 * seconds as a safety net, and frame repeat when the screen is static.
 *
 * Adaptive bitrate: every keyframe request (the controller saw loss, or the
 * core's send queue overflowed) steps the bitrate down 25%, at most once per
 * second, to a floor of 1.2 Mbps. After 3 s without one it steps back up 10%
 * every 3 s, up to the initial bitrate.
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
    private val rateLock = Any()
    private val initialBps = bitrateKbps * 1000
    private val floorBps = min(MIN_BITRATE_BPS, initialBps)
    private var currentBps = initialBps
    private var lastStepDown = 0L
    private var lastStepUp = SystemClock.elapsedRealtime()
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
            maybeStepUp()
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

    /**
     * Ask for an IDR frame now (rate-limited to one per 250 ms). A request
     * means loss or congestion, so it also steps the bitrate down.
     */
    fun requestKeyframe() {
        stepDown()
        val now = SystemClock.elapsedRealtime()
        if (now - lastSyncRequest < 250) return
        lastSyncRequest = now
        try {
            codec.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0) })
        } catch (e: IllegalStateException) {
            Log.w(TAG, "keyframe request failed", e)
        }
    }

    private fun stepDown() {
        synchronized(rateLock) {
            val now = SystemClock.elapsedRealtime()
            if (now - lastStepDown < STEP_DOWN_GAP_MS) return
            lastStepDown = now
            setBitrate(max(floorBps, currentBps * 3 / 4))
        }
    }

    /** Called on the drain thread after each output buffer. */
    private fun maybeStepUp() {
        synchronized(rateLock) {
            if (currentBps >= initialBps) return
            val now = SystemClock.elapsedRealtime()
            if (now - lastStepDown < STEP_UP_AFTER_MS || now - lastStepUp < STEP_UP_AFTER_MS) return
            lastStepUp = now
            setBitrate(min(initialBps, currentBps + currentBps / 10))
        }
    }

    /** Caller holds [rateLock]. */
    private fun setBitrate(bps: Int) {
        if (bps == currentBps) return
        try {
            codec.setParameters(Bundle().apply { putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bps) })
            Log.i(TAG, "bitrate ${currentBps / 1000} -> ${bps / 1000} kbps")
            currentBps = bps
        } catch (e: IllegalStateException) {
            Log.w(TAG, "bitrate change failed", e)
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
        /** Periodic IDR: a safety net if a keyframe request is lost or ignored. */
        private const val I_FRAME_INTERVAL_S = 3
        private const val MIN_BITRATE_BPS = 1_200_000
        private const val STEP_DOWN_GAP_MS = 1000L
        private const val STEP_UP_AFTER_MS = 3000L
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
                val video = caps.videoCapabilities ?: error("No video encoder capabilities")
                val (w, h) = pickSize(displayW, displayH, video)
                var kbps = (BITRATE_1080P_KBPS.toLong() * w * h / (1920L * 1080L)).toInt().coerceIn(1500, 12000)
                val maxBps = video.bitrateRange.upper
                if (maxBps > 0) kbps = min(kbps, maxBps / 1000)
                // Baseline first: it cannot contain B-frames, which some vendor
                // encoders (MediaTek) emit at their default High profile even
                // when asked for none. B-frames add latency and broke decoding
                // on the PC. Then without the profile, then with the basics only.
                val baseline = baselineProfile(caps)
                val attempts = listOfNotNull(
                    baseline?.let { format(w, h, kbps, full = true, profile = it) },
                    format(w, h, kbps, full = true, profile = null),
                    baseline?.let { format(w, h, kbps, full = false, profile = it) },
                    format(w, h, kbps, full = false, profile = null),
                )
                var configured = false
                for ((i, f) in attempts.withIndex()) {
                    try {
                        codec.configure(f, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                        configured = true
                        Log.i(TAG, "encoder ${codec.name} configured: $f")
                        break
                    } catch (e: Exception) {
                        // Some vendor encoders reject optional keys; try the next, simpler format.
                        Log.w(TAG, "format ${i + 1}/${attempts.size} rejected", e)
                        codec.reset()
                    }
                }
                if (!configured) error("No format accepted by ${codec.name}")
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

        /** Baseline (or Constrained Baseline) profile and its highest level, if the encoder lists one. */
        private fun baselineProfile(caps: MediaCodecInfo.CodecCapabilities): Pair<Int, Int>? {
            val levels = caps.profileLevels ?: return null
            val wanted = listOf(
                MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline,
                MediaCodecInfo.CodecProfileLevel.AVCProfileConstrainedBaseline,
            )
            for (p in wanted) {
                val best = levels.filter { it.profile == p }.maxByOrNull { it.level } ?: continue
                return p to best.level
            }
            return null
        }

        private fun format(w: Int, h: Int, kbps: Int, full: Boolean, profile: Pair<Int, Int>?): MediaFormat =
            MediaFormat.createVideoFormat(MIME, w, h).apply {
                if (profile != null) {
                    setInteger(MediaFormat.KEY_PROFILE, profile.first)
                    setInteger(MediaFormat.KEY_LEVEL, profile.second)
                }
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
                setInteger(MediaFormat.KEY_BIT_RATE, kbps * 1000)
                setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
                // Keyframes come on request (PARAMETER_KEY_REQUEST_SYNC_FRAME), plus
                // one every few seconds in case a request or a keyframe is lost.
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
