package dev.lumen.screencast.share

import android.Manifest
import android.app.Notification
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationChannelCompat
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.lumen.screencast.MainActivity
import dev.lumen.screencast.PresentActivity
import dev.lumen.screencast.R

object ShareNotifications {
    const val CHANNEL_ID = "sharing"
    const val NOTIFICATION_ID = 1
    private const val PRESENT_CHANNEL_ID = "pc_screen"
    private const val PRESENT_NOTIFICATION_ID = 2

    fun ensureChannel(context: Context) {
        val channel = NotificationChannelCompat.Builder(CHANNEL_ID, NotificationManagerCompat.IMPORTANCE_LOW)
            .setName(context.getString(R.string.notification_channel_name))
            .setDescription(context.getString(R.string.notification_channel_description))
            .setShowBadge(false)
            .build()
        // Pops up, because the PC is waiting for this phone to look at its screen.
        val present = NotificationChannelCompat.Builder(PRESENT_CHANNEL_ID, NotificationManagerCompat.IMPORTANCE_HIGH)
            .setName(context.getString(R.string.present_channel_name))
            .setDescription(context.getString(R.string.present_channel_description))
            .setShowBadge(false)
            .setVibrationEnabled(false)
            .setSound(null, null)
            .build()
        NotificationManagerCompat.from(context).createNotificationChannelsCompat(listOf(channel, present))
    }

    /** "Your PC is showing its screen": opens the full-screen view. */
    fun showPresentation(context: Context, source: String) {
        if (!canNotify(context)) return
        val open = PendingIntent.getActivity(
            context,
            2,
            Intent(context, PresentActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val notification = NotificationCompat.Builder(context, PRESENT_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setColor(ContextCompat.getColor(context, R.color.lumen_accent))
            .setContentTitle(context.getString(R.string.present_title, source))
            .setContentText(context.getString(R.string.present_text))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_STATUS)
            .setAutoCancel(true)
            .setContentIntent(open)
            .build()
        try {
            NotificationManagerCompat.from(context).notify(PRESENT_NOTIFICATION_ID, notification)
        } catch (e: SecurityException) {
            // Notifications were turned off in the meantime; the in-app card still offers the view.
        }
    }

    fun hidePresentation(context: Context) {
        NotificationManagerCompat.from(context).cancel(PRESENT_NOTIFICATION_ID)
    }

    private fun canNotify(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    fun build(context: Context, title: String, text: String): Notification {
        val openApp = PendingIntent.getActivity(
            context,
            0,
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        val stop = PendingIntent.getService(
            context,
            1,
            ShareService.stopIntent(context),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT,
        )
        return NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setColor(ContextCompat.getColor(context, R.color.lumen_accent))
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setSilent(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(openApp)
            .addAction(0, context.getString(R.string.action_stop_sharing), stop)
            .build()
    }
}
