package app.mydesk

import android.Manifest
import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import app.mydesk.capture.ScreenCaptureService
import app.mydesk.core.TransferSummary
import app.mydesk.ui.MainActivity

object Notifications {
    const val CHANNEL_SESSION = "session"
    const val CHANNEL_SHARING = "sharing"
    const val CHANNEL_FILES = "files"
    const val CHANNEL_TRANSFERS = "transfers"

    const val ID_SHARING = 1
    private const val ID_REQUEST = 2
    private const val ID_FILES = 3
    const val ID_TRANSFER = 4

    /** Notification channels exist on every supported version (minSdk 26). */
    fun createChannels(ctx: Context) {
        val nm = ctx.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_SESSION, ctx.getString(R.string.channel_session), NotificationManager.IMPORTANCE_HIGH),
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_SHARING, ctx.getString(R.string.channel_sharing), NotificationManager.IMPORTANCE_LOW),
        )
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_FILES, ctx.getString(R.string.channel_files), NotificationManager.IMPORTANCE_DEFAULT),
        )
        // Silent: progress updates every second must not buzz.
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_TRANSFERS, "File transfers in progress", NotificationManager.IMPORTANCE_LOW),
        )
    }

    private fun openAppIntent(ctx: Context): PendingIntent {
        val i = Intent(ctx, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP)
        return PendingIntent.getActivity(ctx, 0, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    fun canPost(ctx: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(ctx, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    @SuppressLint("MissingPermission") // checked by canPost()
    private fun post(ctx: Context, id: Int, n: Notification) {
        if (!canPost(ctx)) return
        try {
            NotificationManagerCompat.from(ctx).notify(id, n)
        } catch (e: SecurityException) {
            // Permission revoked between the check and the call.
        }
    }

    /** Ongoing notification of the capture service, with a Stop action. */
    fun sharing(ctx: Context, peerName: String, control: Boolean): Notification {
        val stop = PendingIntent.getService(
            ctx,
            1,
            Intent(ctx, ScreenCaptureService::class.java).setAction(ScreenCaptureService.ACTION_STOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val text = if (control) "$peerName can see and control this phone" else "$peerName can see this phone"
        return NotificationCompat.Builder(ctx, CHANNEL_SHARING)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle(if (control) "Being controlled" else "Sharing your screen")
            .setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setColor(0xFFD93025.toInt())
            .setContentIntent(openAppIntent(ctx))
            .addAction(0, "Stop", stop)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    /** Ongoing notification of TransferService: what moves, with a progress bar. */
    fun transfer(ctx: Context, summary: TransferSummary?): Notification {
        val b = NotificationCompat.Builder(ctx, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle(summary?.title ?: "MyDesk file transfer")
            .setContentText(summary?.text ?: "Finishing…")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setContentIntent(openAppIntent(ctx))
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        val pct = summary?.percent ?: -1
        b.setProgress(100, pct.coerceAtLeast(0), pct < 0)
        return b.build()
    }

    fun showSessionRequest(ctx: Context, peerName: String, control: Boolean) {
        val n = NotificationCompat.Builder(ctx, CHANNEL_SESSION)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle(if (control) "$peerName wants to view and control this phone" else "$peerName wants to view this phone")
            .setContentText("Open MyDesk to allow or deny")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setAutoCancel(true)
            .setContentIntent(openAppIntent(ctx))
            .build()
        post(ctx, ID_REQUEST, n)
    }

    fun cancelSessionRequest(ctx: Context) {
        NotificationManagerCompat.from(ctx).cancel(ID_REQUEST)
    }

    fun showFileOffer(ctx: Context, peerName: String, fileName: String) {
        val n = NotificationCompat.Builder(ctx, CHANNEL_FILES)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("$peerName wants to send you a file")
            .setContentText("$fileName — open MyDesk to accept")
            .setAutoCancel(true)
            .setContentIntent(openAppIntent(ctx))
            .build()
        post(ctx, ID_FILES, n)
    }

    fun showFileSaved(ctx: Context, fileName: String, where: String) {
        val n = NotificationCompat.Builder(ctx, CHANNEL_FILES)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("Received $fileName")
            .setContentText("Saved to $where")
            .setAutoCancel(true)
            .build()
        post(ctx, ID_FILES, n)
    }
}
