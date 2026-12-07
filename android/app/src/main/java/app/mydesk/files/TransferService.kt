package app.mydesk.files

import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.wifi.WifiManager
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.os.SystemClock
import android.util.Log
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import app.mydesk.Notifications
import app.mydesk.core.MyDeskCore
import app.mydesk.core.TransferSummary

/**
 * Keeps file transfers alive: a foreground service (type dataSync) with a
 * progress notification, plus a partial wake lock and a Wi-Fi lock while a
 * file is received, saved or sent. Without it a long transfer outside a
 * screen-sharing session dies when the app goes to the background (cached
 * app freezer, Doze) or the screen turns off.
 *
 * Started when a transfer starts (Save, Send, or an automatically accepted
 * file); MyDeskCore calls [refresh] on every change and the service stops
 * itself when nothing is left. Android 12+ refuses a foreground start from
 * the background unless an exemption applies (a notification action, the
 * bound accessibility service, no battery optimisation); then the same
 * progress is posted as a plain notification instead, so it still shows.
 * Main thread.
 */
class TransferService : Service() {

    private val main = Handler(Looper.getMainLooper())
    private var wakeLock: PowerManager.WakeLock? = null
    private var wifiLock: WifiManager.WifiLock? = null
    private var foreground = false
    private var lastPostAt = 0L
    private var lastShown: Any? = null
    private val update = Runnable { postProgress(force = true) }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        starting = false
        fallback = false
        fallbackHandler.removeCallbacks(fallbackTask)
        // startForegroundService() obliges us to call startForeground(), even if
        // the transfer has already ended.
        val summary = MyDeskCore.transferSummary()
        try {
            ServiceCompat.startForeground(
                this,
                Notifications.ID_TRANSFER,
                Notifications.transfer(this, summary),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
            foreground = true
        } catch (e: RuntimeException) {
            // Not allowed right now (background start, missing permission): the
            // transfer still runs, only less protected.
            Log.w(TAG, "could not start the transfer service in the foreground", e)
            stopSelf()
            useFallback(this)
            return START_NOT_STICKY
        }
        instance = this
        acquireLocks()
        if (!MyDeskCore.hasActiveTransfers()) stopNow()
        return START_NOT_STICKY
    }

    /** Android 15+: the daily dataSync budget (6 h) ran out. Stop as required. */
    override fun onTimeout(startId: Int, fgsType: Int) {
        Log.w(TAG, "dataSync time limit reached")
        stopNow()
    }

    override fun onDestroy() {
        starting = false
        main.removeCallbacks(update)
        releaseLocks()
        if (instance === this) instance = null
        super.onDestroy()
    }

    @Suppress("DEPRECATION") // WIFI_MODE_FULL_HIGH_PERF: still effective before Android 14
    private fun acquireLocks() {
        if (wakeLock == null) {
            wakeLock = getSystemService(PowerManager::class.java)
                ?.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "MyDesk:transfer")
                ?.apply {
                    setReferenceCounted(false)
                    acquire(MAX_LOCK_MS)
                }
        }
        if (wifiLock == null) {
            val wm = applicationContext.getSystemService(WifiManager::class.java)
            wifiLock = wm?.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "MyDesk:transfer")?.apply {
                setReferenceCounted(false)
                acquire()
            }
        }
    }

    private fun releaseLocks() {
        try {
            wakeLock?.takeIf { it.isHeld }?.release()
            wifiLock?.takeIf { it.isHeld }?.release()
        } catch (e: RuntimeException) {
            Log.w(TAG, "releasing locks failed", e)
        }
        wakeLock = null
        wifiLock = null
    }

    private fun stopNow() {
        main.removeCallbacks(update)
        releaseLocks()
        if (instance === this) instance = null
        if (foreground) ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        foreground = false
        stopSelf()
    }

    /** At most one notification update per second (Android rate-limits them anyway). */
    private fun postProgress(force: Boolean) {
        if (!foreground) return
        val summary = MyDeskCore.transferSummary() ?: return
        val now = SystemClock.elapsedRealtime()
        if (!force && now - lastPostAt < UPDATE_MS) {
            main.removeCallbacks(update)
            main.postDelayed(update, UPDATE_MS - (now - lastPostAt))
            return
        }
        if (summary == lastShown) return
        lastShown = summary
        lastPostAt = now
        // Re-posting through startForeground needs no POST_NOTIFICATIONS grant.
        try {
            ServiceCompat.startForeground(
                this,
                Notifications.ID_TRANSFER,
                Notifications.transfer(this, summary),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
            )
        } catch (e: RuntimeException) {
            Log.w(TAG, "could not update the transfer notification", e)
        }
    }

    companion object {
        private const val TAG = "TransferService"
        private const val UPDATE_MS = 1000L
        /** Wake lock safety net; refreshed by nothing, so very long transfers rely on the service. */
        private const val MAX_LOCK_MS = 6 * 60 * 60 * 1000L

        private var instance: TransferService? = null
        private var starting = false
        private var startingAt = 0L

        /** The service could not run: progress goes to a plain notification. */
        private var fallback = false
        private var fallbackCtx: Context? = null
        private var fallbackAt = 0L
        private var fallbackShown: TransferSummary? = null
        private val fallbackHandler = Handler(Looper.getMainLooper())
        private val fallbackTask = Runnable { postFallback(force = true) }

        /** A transfer started: make sure the service runs (or the fallback notification shows). */
        fun start(ctx: Context) {
            if (instance != null) {
                refresh()
                return
            }
            // A start in flight (onStartCommand pending); retry if it never came.
            if (starting && SystemClock.elapsedRealtime() - startingAt < 10_000L) return
            try {
                ContextCompat.startForegroundService(ctx, Intent(ctx, TransferService::class.java))
                starting = true
                startingAt = SystemClock.elapsedRealtime()
            } catch (e: RuntimeException) {
                // ForegroundServiceStartNotAllowedException (an IllegalStateException) on 12+.
                Log.w(TAG, "could not start the transfer service", e)
                useFallback(ctx)
            }
        }

        /** Transfers changed: update the notification, or stop when none is left. */
        fun refresh() {
            val s = instance
            if (s != null) {
                if (!MyDeskCore.hasActiveTransfers()) s.stopNow() else s.postProgress(force = false)
            } else if (fallback) {
                postFallback(force = false)
            }
        }

        private fun useFallback(ctx: Context) {
            fallback = true
            fallbackCtx = ctx.applicationContext
            postFallback(force = true)
        }

        /** The plain progress notification: at most one update a second, removed when done. */
        private fun postFallback(force: Boolean) {
            val ctx = fallbackCtx ?: return
            val summary = if (MyDeskCore.hasActiveTransfers()) MyDeskCore.transferSummary() else null
            if (summary == null) {
                fallback = false
                fallbackShown = null
                fallbackHandler.removeCallbacks(fallbackTask)
                Notifications.cancelTransfer(ctx)
                return
            }
            val now = SystemClock.elapsedRealtime()
            if (!force && now - fallbackAt < UPDATE_MS) {
                fallbackHandler.removeCallbacks(fallbackTask)
                fallbackHandler.postDelayed(fallbackTask, UPDATE_MS - (now - fallbackAt))
                return
            }
            if (summary == fallbackShown) return
            fallbackShown = summary
            fallbackAt = now
            Notifications.postTransfer(ctx, summary)
        }
    }
}
