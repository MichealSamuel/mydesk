package app.mydesk

import android.app.Application
import app.mydesk.control.DuckBubble
import app.mydesk.core.MyDeskCore
import app.mydesk.files.BrowseServer
import app.mydesk.files.TransferService

class MyDeskApp : Application() {
    override fun onCreate() {
        super.onCreate()
        AppSettings.init(this)
        Notifications.createChannels(this)
        // Before the core: browse requests can arrive as soon as it runs.
        BrowseServer.install(this)
        MyDeskCore.start(this)
        // The floating duck follows the session and whether a MyDesk screen is in front.
        DuckBubble.install(this)
        // Keeps a files-only session alive in the background (no capture service then).
        TransferService.install(this)
    }
}
