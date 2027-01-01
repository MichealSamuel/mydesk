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
import app.mydesk.core.CoreEvent
import app.mydesk.core.TransferSummary
import app.mydesk.core.TransferText
import app.mydesk.files.BrowseConsentReceiver
import app.mydesk.files.FileOfferReceiver
import app.mydesk.files.TransferControlReceiver
import app.mydesk.ui.MainActivity

object Notifications {
    const val CHANNEL_SESSION = "session"
    const val CHANNEL_SHARING = "sharing"
    const val CHANNEL_FILES = "files"
    const val CHANNEL_TRANSFERS = "transfers"

    /** Heads-up offers with Save / Decline (a new channel: an existing one's importance can't be raised). */
    const val CHANNEL_FILE_OFFERS = "file_offers"

    const val ID_SHARING = 1
    private const val ID_REQUEST = 2
    private const val ID_FILES = 3
    const val ID_TRANSFER = 4
    private const val ID_BROWSE_CONSENT = 5
    private const val ID_BROWSE_PERMISSION = 6

    /** Offer notifications are 1000 + (offer id mod 100000), one per offer. */
    private const val ID_OFFER_BASE = 1000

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
        nm.createNotificationChannel(
            NotificationChannel(CHANNEL_FILE_OFFERS, "Incoming files", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "A paired device wants to send you a file: Save or Decline"
            },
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

    /** TransferService while a files-only session is live and nothing moves: who, and Stop. */
    fun filesSession(ctx: Context, peerName: String): Notification {
        val stop = PendingIntent.getBroadcast(
            ctx,
            23,
            Intent(ctx, TransferControlReceiver::class.java).setAction(TransferControlReceiver.ACTION_STOP_SESSION),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(ctx, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("Connected to $peerName")
            .setContentText("Files only: your screen is not shared")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(openAppIntent(ctx))
            .addAction(0, "Stop", stop)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .build()
    }

    /**
     * Notification of TransferService: what moves, with a progress bar, the
     * speed and the time left. [ongoing] is false for the plain fallback
     * posted when the service could not start in the foreground.
     */
    fun transfer(ctx: Context, summary: TransferSummary?, ongoing: Boolean = true): Notification {
        val text = summary?.text ?: "Finishing…"
        val b = NotificationCompat.Builder(ctx, CHANNEL_TRANSFERS)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle(summary?.title ?: "MyDesk file transfer")
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOngoing(ongoing)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_PROGRESS)
            .setContentIntent(openAppIntent(ctx))
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
        val pct = summary?.percent ?: -1
        b.setProgress(100, pct.coerceAtLeast(0), pct < 0)
        val id = summary?.controlId
        if (summary != null && id != null) {
            // One request code per action; FLAG_UPDATE_CURRENT moves them to the file shown now.
            fun control(action: String, code: Int): PendingIntent = PendingIntent.getBroadcast(
                ctx,
                code,
                Intent(ctx, TransferControlReceiver::class.java)
                    .setAction(action)
                    .putExtra(TransferControlReceiver.EXTRA_FILE_ID, id),
                PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
            )
            if (summary.paused) {
                b.addAction(0, "Resume", control(TransferControlReceiver.ACTION_RESUME, 21))
            } else {
                b.addAction(0, "Pause", control(TransferControlReceiver.ACTION_PAUSE, 20))
            }
            b.addAction(0, "Cancel", control(TransferControlReceiver.ACTION_CANCEL, 22))
        }
        return b.build()
    }

    /** The transfer progress as a plain notification (TransferService could not start). */
    fun postTransfer(ctx: Context, summary: TransferSummary) {
        post(ctx, ID_TRANSFER, transfer(ctx, summary, ongoing = false))
    }

    fun cancelTransfer(ctx: Context) {
        NotificationManagerCompat.from(ctx).cancel(ID_TRANSFER)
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

    private fun offerId(id: Long): Int = ID_OFFER_BASE + id.mod(100_000L).toInt()

    /**
     * Heads-up "<PC> wants to send you a file" with Save and Decline, shown
     * whether or not the app is visible (the in-app card shows too).
     */
    fun showFileOffer(ctx: Context, peerName: String, offer: CoreEvent.FileOffer) {
        val nid = offerId(offer.id)
        fun button(action: String, code: Int): PendingIntent = PendingIntent.getBroadcast(
            ctx,
            nid * 2 + code,
            Intent(ctx, FileOfferReceiver::class.java)
                .setAction(action)
                .putExtra(FileOfferReceiver.EXTRA_OFFER_ID, offer.id),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(ctx, CHANNEL_FILE_OFFERS)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("$peerName wants to send you a file")
            .setContentText("${offer.name} · ${TransferText.size(offer.size)}")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setDefaults(NotificationCompat.DEFAULT_ALL)
            .setAutoCancel(true)
            .setContentIntent(openAppIntent(ctx))
            .addAction(0, "Save", button(FileOfferReceiver.ACTION_SAVE, 0))
            .addAction(0, "Decline", button(FileOfferReceiver.ACTION_DECLINE, 1))
            .build()
        post(ctx, nid, n)
    }

    fun cancelFileOffer(ctx: Context, id: Long) {
        NotificationManagerCompat.from(ctx).cancel(offerId(id))
    }

    /** A file could not be received while the app was in the background. */
    fun showFileProblem(ctx: Context, title: String, text: String) {
        val n = NotificationCompat.Builder(ctx, CHANNEL_FILES)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle(title)
            .setContentText(text)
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

    /**
     * "<PC> wants to browse this phone" with Allow, Always allow and Don't
     * allow (docs/BROWSE.md). [sessionKey] ties the answer to this session's
     * prompt. Gone by itself after the minute the prompt waits.
     */
    fun showBrowseConsent(ctx: Context, peerName: String, sessionKey: Long) {
        fun button(action: String, code: Int): PendingIntent = PendingIntent.getBroadcast(
            ctx,
            code,
            Intent(ctx, BrowseConsentReceiver::class.java)
                .setAction(action)
                .putExtra(BrowseConsentReceiver.EXTRA_SESSION, sessionKey),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val n = NotificationCompat.Builder(ctx, CHANNEL_SESSION)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("$peerName wants to browse this phone")
            .setContentText("Your photos, videos, music and shared folders")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .setTimeoutAfter(60_000L)
            .setContentIntent(openAppIntent(ctx))
            .addAction(0, "Allow", button(BrowseConsentReceiver.ACTION_ALLOW, 30))
            .addAction(0, "Always allow", button(BrowseConsentReceiver.ACTION_ALWAYS, 31))
            .addAction(0, "Don't allow", button(BrowseConsentReceiver.ACTION_DENY, 32))
            .build()
        post(ctx, ID_BROWSE_CONSENT, n)
    }

    fun cancelBrowseConsent(ctx: Context) {
        NotificationManagerCompat.from(ctx).cancel(ID_BROWSE_CONSENT)
    }

    /** Browsing was allowed but Android's media permission is missing: opening MyDesk asks for it. */
    fun showBrowsePermission(ctx: Context, peerName: String, noun: String) {
        val n = NotificationCompat.Builder(ctx, CHANNEL_SESSION)
            .setSmallIcon(R.drawable.ic_stat_mydesk)
            .setContentTitle("Allow MyDesk to see your $noun")
            .setContentText("$peerName wants to browse them. Tap to allow.")
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setAutoCancel(true)
            .setContentIntent(openAppIntent(ctx))
            .build()
        post(ctx, ID_BROWSE_PERMISSION, n)
    }

    fun cancelBrowsePermission(ctx: Context) {
        NotificationManagerCompat.from(ctx).cancel(ID_BROWSE_PERMISSION)
    }

    /** The session ended: neither browse prompt applies any more. */
    fun cancelBrowse(ctx: Context) {
        cancelBrowseConsent(ctx)
        cancelBrowsePermission(ctx)
    }
}
