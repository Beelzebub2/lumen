package dev.lumen.screencast.update

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.util.Log
import androidx.core.content.IntentCompat

/** Hears back from Android's package installer about an update Lumen handed it. */
class UpdateReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Updates.ACTION_INSTALL_STATUS) return
        when (val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)) {
            PackageInstaller.STATUS_PENDING_USER_ACTION -> {
                // Android's own confirmation screen; it comes from the installer, not from outside the app.
                val confirm = IntentCompat.getParcelableExtra(intent, Intent.EXTRA_INTENT, Intent::class.java)
                if (confirm == null) {
                    Updates.installFailed(PackageInstaller.STATUS_FAILURE, "no confirmation screen")
                    return
                }
                confirm.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                try {
                    context.startActivity(confirm)
                } catch (e: Exception) {
                    Log.w("LumenUpdates", "Could not show the install confirmation", e)
                    Updates.installFailed(PackageInstaller.STATUS_FAILURE, e.message)
                }
            }
            // The new version replaces this process; nothing more to do here.
            PackageInstaller.STATUS_SUCCESS -> Unit
            else -> Updates.installFailed(status, intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE))
        }
    }
}
