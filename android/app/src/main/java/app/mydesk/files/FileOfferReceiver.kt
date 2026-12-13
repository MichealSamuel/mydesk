package app.mydesk.files

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import app.mydesk.Notifications
import app.mydesk.core.MyDeskCore

/**
 * Save / Decline on the "wants to send you a file" notification. A tap on a
 * notification action lets the app start TransferService from the background.
 * Runs on the main thread, like MyDeskCore.
 */
class FileOfferReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        // Ids are random 64-bit values, so about half are negative: check presence, not sign.
        if (!intent.hasExtra(EXTRA_OFFER_ID)) return
        val id = intent.getLongExtra(EXTRA_OFFER_ID, 0L)
        // A no-op when the app is already running (it normally is: the offer came through it).
        MyDeskCore.start(context)
        val handled = when (intent.action) {
            ACTION_SAVE -> MyDeskCore.acceptFileById(id)
            ACTION_DECLINE -> MyDeskCore.rejectFileById(id)
            else -> return
        }
        Notifications.cancelFileOffer(context, id)
        if (!handled) {
            Toast.makeText(context.applicationContext, "That file is no longer on offer", Toast.LENGTH_SHORT).show()
        }
    }

    companion object {
        const val ACTION_SAVE = "app.mydesk.files.SAVE_OFFER"
        const val ACTION_DECLINE = "app.mydesk.files.DECLINE_OFFER"
        const val EXTRA_OFFER_ID = "offer_id"
    }
}
