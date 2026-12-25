package app.mydesk.files

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import app.mydesk.core.FileAction
import app.mydesk.core.MyDeskCore

/**
 * Pause / Resume / Cancel on the ongoing transfer notification, for the file
 * it shows. Runs on the main thread, like MyDeskCore; errors show as the
 * usual message (and the notification updates with the new state).
 */
class TransferControlReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action == ACTION_STOP_SESSION) {
            // "Stop" on the files-only session notification: ends the whole session.
            MyDeskCore.start(context)
            MyDeskCore.stopSession()
            return
        }
        if (!intent.hasExtra(EXTRA_FILE_ID)) return
        val id = intent.getLongExtra(EXTRA_FILE_ID, 0L)
        val action = when (intent.action) {
            ACTION_PAUSE -> FileAction.PAUSE
            ACTION_RESUME -> FileAction.RESUME
            ACTION_CANCEL -> FileAction.CANCEL
            else -> return
        }
        // A no-op when the app is already running (it is: the notification came from it).
        MyDeskCore.start(context)
        MyDeskCore.fileControl(id, action)
    }

    companion object {
        const val ACTION_PAUSE = "app.mydesk.files.PAUSE_TRANSFER"
        const val ACTION_RESUME = "app.mydesk.files.RESUME_TRANSFER"
        const val ACTION_CANCEL = "app.mydesk.files.CANCEL_TRANSFER"
        const val ACTION_STOP_SESSION = "app.mydesk.files.STOP_SESSION"

        /** Any Long (ids are random 64-bit values, negative too), so presence is checked, not a sentinel. */
        const val EXTRA_FILE_ID = "file_id"
    }
}
