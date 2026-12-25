package app.mydesk.capture

import android.app.Activity
import android.app.KeyguardManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import android.view.Display
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import app.mydesk.DisplayUtil
import app.mydesk.Notifications
import app.mydesk.core.MyDeskCore
import app.mydesk.core.NativeBridge
import app.mydesk.core.StopReason

/**
 * Foreground service (type mediaProjection) that mirrors the default display
 * into an H.264 encoder and hands each access unit to the core.
 *
 * Order required on Android 14+: consent intent -> startForeground(type
 * mediaProjection) -> getMediaProjection -> registerCallback ->
 * createVirtualDisplay (once per projection). Rotation is handled by
 * re-creating the encoder and pointing the same VirtualDisplay at its surface.
 *
 * Runs only while the screen is shared: a files-only session never starts
 * it (no consent prompt, no capture), and "Stop screen sharing" stops it
 * while the session goes on ([stopScreenOnly]). When the capture ends by
 * itself, [MyDeskCore.onScreenCaptureLost] decides between files only and
 * ending the session.
 */
class ScreenCaptureService : Service() {

    private val main = Handler(Looper.getMainLooper())
    private var projection: MediaProjection? = null
    private var virtualDisplay: VirtualDisplay? = null
    private var encoder: H264Encoder? = null
    private var displayListener: DisplayManager.DisplayListener? = null
    private var stopping = false
    private var lastW = 0
    private var lastH = 0

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            // User tapped the status bar chip, the screen locked (Android 15
            // QPR1+), another projection started, or the system revoked it.
            main.post {
                if (stopping) return@post
                val locked = getSystemService(KeyguardManager::class.java)?.isKeyguardLocked == true
                captureLost(if (locked) StopReason.SCREEN_LOCKED else StopReason.USER_STOP)
            }
        }

        override fun onCapturedContentResize(width: Int, height: Int) {
            // API 34+. Display rotation also reaches us via the DisplayListener.
            main.post { scheduleReconfigure() }
        }
    }

    private val reconfigure = Runnable { reconfigureIfNeeded() }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP -> {
                // The notification's Stop ends the whole session, as before.
                stopCapture()
                MyDeskCore.stopSession(StopReason.USER_STOP)
                return START_NOT_STICKY
            }
            ACTION_START -> {
                val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED)
                val data = IntentCompat.getParcelableExtra(intent, EXTRA_DATA, Intent::class.java)
                val peer = intent.getStringExtra(EXTRA_PEER) ?: "Your PC"
                val control = intent.getBooleanExtra(EXTRA_CONTROL, false)
                if (data == null || resultCode != Activity.RESULT_OK) {
                    stopSelf()
                    return START_NOT_STICKY
                }
                startCapture(resultCode, data, peer, control)
            }
            else -> stopSelf()
        }
        return START_NOT_STICKY
    }

    private fun startCapture(resultCode: Int, data: Intent, peer: String, control: Boolean) {
        instance = this
        // Shared again after "Stop screen sharing" (this instance may be reused).
        stopping = false
        // Must be foreground with type mediaProjection before getMediaProjection (Android 14+).
        ServiceCompat.startForeground(
            this,
            Notifications.ID_SHARING,
            Notifications.sharing(this, peer, control),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION,
        )
        try {
            val mpm = getSystemService(MediaProjectionManager::class.java)
                ?: error("MediaProjectionManager unavailable")
            val mp = mpm.getMediaProjection(resultCode, data) ?: error("Screen capture permission expired")
            projection = mp
            mp.registerCallback(projectionCallback, main)

            val size = DisplayUtil.realSize(this)
            val enc = newEncoder(size.width, size.height)
            virtualDisplay = mp.createVirtualDisplay(
                "MyDesk",
                enc.width,
                enc.height,
                size.densityDpi,
                DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR,
                enc.inputSurface,
                null,
                main,
            )
            watchRotation()
        } catch (e: Exception) {
            Log.e(TAG, "capture start failed", e)
            MyDeskCore.say("Could not start screen sharing: ${e.message}")
            captureLost(StopReason.PERMISSION_REVOKED)
        }
    }

    /** Creates and starts an encoder, then announces the stream config. */
    private fun newEncoder(displayW: Int, displayH: Int): H264Encoder {
        val handle = MyDeskCore.handle
        val enc = H264Encoder.create(displayW, displayH) { buf, offset, size, ptsUs, flags, w, h ->
            if (handle != 0L) NativeBridge.sendFrame(handle, buf, offset, size, ptsUs, flags, w, h)
        }
        encoder = enc
        lastW = displayW
        lastH = displayH
        if (handle != 0L) NativeBridge.sendStreamConfig(handle, enc.width, enc.height, enc.fps, enc.bitrateKbps)
        return enc
    }

    private fun watchRotation() {
        val dm = getSystemService(DisplayManager::class.java) ?: return
        val l = object : DisplayManager.DisplayListener {
            override fun onDisplayAdded(displayId: Int) = Unit
            override fun onDisplayRemoved(displayId: Int) = Unit
            override fun onDisplayChanged(displayId: Int) {
                if (displayId == Display.DEFAULT_DISPLAY) scheduleReconfigure()
            }
        }
        dm.registerDisplayListener(l, main)
        displayListener = l
    }

    private fun scheduleReconfigure() {
        main.removeCallbacks(reconfigure)
        main.postDelayed(reconfigure, 150)
    }

    /** On rotation or resize: new encoder at the new size, same VirtualDisplay. */
    private fun reconfigureIfNeeded() {
        if (stopping) return
        val vd = virtualDisplay ?: return
        val size = DisplayUtil.realSize(this)
        if (size.width == lastW && size.height == lastH) return
        val old = encoder
        try {
            val enc = newEncoder(size.width, size.height)
            vd.resize(enc.width, enc.height, size.densityDpi)
            vd.surface = enc.inputSurface
        } catch (e: Exception) {
            Log.e(TAG, "encoder restart failed", e)
            captureLost(StopReason.USER_STOP)
            return
        } finally {
            old?.stop()
        }
    }

    fun requestKeyframe() {
        encoder?.requestKeyframe()
    }

    fun updateNotification(peer: String, control: Boolean) {
        if (stopping || projection == null) return
        // Re-posting through startForeground needs no POST_NOTIFICATIONS grant.
        ServiceCompat.startForeground(
            this,
            Notifications.ID_SHARING,
            Notifications.sharing(this, peer, control),
            ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION,
        )
    }

    /** The session ended from the core side (Bye, disconnect, Stop in the UI). */
    fun stopFromCore() {
        stopCapture()
    }

    /**
     * "Stop screen sharing": end the capture only; the session goes on as
     * files only (MyDeskCore has already told the PC).
     */
    fun stopScreenOnly() {
        stopCapture()
    }

    /** The capture ended by itself: release it, then let MyDeskCore decide what the session does. */
    private fun captureLost(reason: Int) {
        if (stopping) return
        stopCapture()
        MyDeskCore.onScreenCaptureLost(reason)
    }

    /** Releases the projection, display and encoder, and stops the service. Tells nobody. */
    private fun stopCapture() {
        if (stopping) return
        stopping = true
        main.removeCallbacks(reconfigure)
        displayListener?.let { getSystemService(DisplayManager::class.java)?.unregisterDisplayListener(it) }
        displayListener = null
        virtualDisplay?.release()
        virtualDisplay = null
        encoder?.stop()
        encoder = null
        projection?.let {
            it.unregisterCallback(projectionCallback)
            it.stop()
        }
        projection = null
        if (instance === this) instance = null
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        if (!stopping) captureLost(StopReason.USER_STOP)
        super.onDestroy()
    }

    companion object {
        private const val TAG = "ScreenCapture"
        const val ACTION_START = "app.mydesk.capture.START"
        const val ACTION_STOP = "app.mydesk.capture.STOP"
        private const val EXTRA_RESULT_CODE = "resultCode"
        private const val EXTRA_DATA = "data"
        private const val EXTRA_PEER = "peer"
        private const val EXTRA_CONTROL = "control"

        /** The running service, if any (main thread). */
        @Volatile
        var instance: ScreenCaptureService? = null
            private set

        /** Start after the MediaProjection consent returned RESULT_OK. */
        fun start(ctx: Context, resultCode: Int, data: Intent, peer: String, control: Boolean) {
            val i = Intent(ctx, ScreenCaptureService::class.java)
                .setAction(ACTION_START)
                .putExtra(EXTRA_RESULT_CODE, resultCode)
                .putExtra(EXTRA_DATA, data)
                .putExtra(EXTRA_PEER, peer)
                .putExtra(EXTRA_CONTROL, control)
            ContextCompat.startForegroundService(ctx, i)
        }
    }
}
