package app.mydesk

import android.app.Application
import app.mydesk.core.MyDeskCore

class MyDeskApp : Application() {
    override fun onCreate() {
        super.onCreate()
        AppSettings.init(this)
        Notifications.createChannels(this)
        MyDeskCore.start(this)
    }
}
