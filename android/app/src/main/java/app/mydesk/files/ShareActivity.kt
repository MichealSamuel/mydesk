package app.mydesk.files

import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.core.content.IntentCompat
import app.mydesk.AppSettings
import app.mydesk.core.MyDeskCore
import app.mydesk.ui.MyDeskTheme

/**
 * Share sheet target "Send to PC with MyDesk". Shows the Send sheet over the
 * app that shared: pick a device, Send, watch the file travel. The files are
 * opened on Send, while this activity still holds the URI grants, and their
 * descriptors go to the core, which streams them (no copy) even if the
 * sheet is closed.
 */
class ShareActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        AppSettings.init(this)
        val items = sharedItems(intent)
        if (items.isEmpty()) {
            Toast.makeText(this, "Nothing to send", Toast.LENGTH_SHORT).show()
            finish()
            return
        }
        val reduced = AppSettings.isReducedMotion(this)
        setContent {
            val choice by AppSettings.theme.collectAsState()
            LaunchedEffect(Unit) {
                // No snackbar host here: core messages (errors, "pair first") become toasts.
                MyDeskCore.messages.collect { Toast.makeText(applicationContext, it, Toast.LENGTH_LONG).show() }
            }
            MyDeskTheme(choice, isSystemInDarkTheme(), reduced) {
                SendSheet(items, onClose = { finish() })
            }
        }
    }

    private fun sharedItems(i: Intent?): List<SharedItem> {
        if (i == null) return emptyList()
        val uris: List<Uri> = when (i.action) {
            Intent.ACTION_SEND -> listOfNotNull(IntentCompat.getParcelableExtra(i, Intent.EXTRA_STREAM, Uri::class.java))
            Intent.ACTION_SEND_MULTIPLE -> IntentCompat.getParcelableArrayListExtra(i, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else -> emptyList()
        }
        if (uris.isNotEmpty()) {
            return uris.map { uri ->
                val name = FileSaver.displayName(this, uri) ?: "shared-file"
                val mime = contentResolver.getType(uri) ?: i.type
                SharedItem(uri, name, mime)
            }
        }
        val text = i.getStringExtra(Intent.EXTRA_TEXT)
        return if (text.isNullOrEmpty()) emptyList() else listOf(SharedItem(null, "shared-text.txt", "text/plain", text))
    }
}
