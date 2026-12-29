package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import dev.lumen.screencast.control.ControlService;
import java.util.concurrent.atomic.AtomicInteger;

/** Opens a web page a PC sent. Rust has checked that it is one. */
final class PageOpener {

    private static final String CHANNEL = "pc_links";
    private static final String TAG = "page";
    private static final AtomicInteger next = new AtomicInteger();

    private PageOpener() {
    }

    /** At once when Android lets Lumen open something now; otherwise a notification offers it. Main thread. */
    static void open(Context context, String url, String pc) {
        Intent view = new Intent(Intent.ACTION_VIEW, Uri.parse(url)).addCategory(Intent.CATEGORY_BROWSABLE).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        // From the background, Android would drop it without a word.
        if (LumenActivity.inFront() || (!BuildConfig.PLAY_DISTRIBUTION && ControlService.isRunning())) {
            try {
                context.startActivity(view);
                return;
            } catch (ActivityNotFoundException | SecurityException e) {
                // The notification then.
            }
        }
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        NotificationChannel channel = new NotificationChannel(CHANNEL, context.getString(R.string.page_channel_name), NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription(context.getString(R.string.page_channel_description));
        manager.createNotificationChannel(channel);
        int number = next.incrementAndGet() % 8;
        PendingIntent open = PendingIntent.getActivity(context, 100 + number, view, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        manager.notify(TAG, number, new Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(context.getString(R.string.page_title, pc))
            .setContentText(url)
            .setAutoCancel(true)
            .setContentIntent(open)
            .build());
    }
}
