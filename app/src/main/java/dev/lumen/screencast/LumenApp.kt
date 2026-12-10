package dev.lumen.screencast

import android.app.Application
import dev.lumen.screencast.share.ShareNotifications
import dev.lumen.screencast.share.ShareState

class LumenApp : Application() {
    override fun onCreate() {
        super.onCreate()
        ShareState.init(this)
        ShareNotifications.ensureChannel(this)
    }
}
