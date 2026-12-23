package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.IBinder;
import android.util.Log;

/**
 * Keeps Lumen alive in the background while saved PCs stay linked over the local network, without needing screen
 * sharing or notification access to keep the process running.
 */
public class LinkService extends Service {

    private static final String TAG = "LumenLink";
    private static final String CHANNEL = "link";
    // 1 = ShareService, 2 = PresentActivity, 3/4 = SpeakerService, 6 = RemoteLinkService.
    private static final int NOTIFICATION = 5;

    private static volatile LinkService running;
    private static volatile String lastTitle;
    private static volatile String lastText;

    static void update(Context context, boolean shouldRun, String title, String text) {
        if (title != null && !title.isEmpty()) lastTitle = title;
        if (text != null && !text.isEmpty()) lastText = text;
        Intent service = new Intent(context, LinkService.class);
        if (!shouldRun) {
            if (running != null) context.stopService(service);
            return;
        }
        LinkService active = running;
        if (active != null) {
            ensureChannel(active);
            NotificationManager manager = active.getSystemService(NotificationManager.class);
            if (manager != null) {
                manager.notify(NOTIFICATION, active.buildNotification());
            }
            return;
        }
        try {
            context.startForegroundService(service);
        } catch (RuntimeException e) {
            // Android 12+ may disallow starting a foreground service from the background; retries on resume or bind.
            Log.i(TAG, "Link service will start when allowed: " + e.getMessage());
        }
    }

    public static void syncIfNeeded(Context context) {
        if (running != null) return;
        if (!Bridge.linkShouldRun()) return;
        update(
            context,
            true,
            lastTitle != null ? lastTitle : context.getString(R.string.link_ready_title),
            lastText != null ? lastText : context.getString(R.string.link_ready_text)
        );
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        ensureChannel(this);
        // Android expects this from every service started for the foreground, even one that stops right away.
        try {
            startForeground(NOTIFICATION, buildNotification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        } catch (RuntimeException e) {
            Log.w(TAG, "Not allowed to run link service in foreground", e);
            stopSelf();
            return START_NOT_STICKY;
        }
        if (!Bridge.linkShouldRun()) {
            stopForeground(STOP_FOREGROUND_REMOVE);
            stopSelf();
            return START_NOT_STICKY;
        }
        running = this;
        return START_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        super.onTaskRemoved(rootIntent);
        syncIfNeeded(getApplicationContext());
    }

    @Override
    public void onDestroy() {
        if (running == this) running = null;
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private Notification buildNotification() {
        PendingIntent open = PendingIntent.getActivity(
            this,
            NOTIFICATION,
            new Intent(this, LumenActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT
        );
        String title = lastTitle != null ? lastTitle : getString(R.string.link_ready_title);
        String text = lastText != null ? lastText : getString(R.string.link_ready_text);
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(Notification.CATEGORY_SERVICE)
            .build();
    }

    private static void ensureChannel(Context context) {
        NotificationManager notifications = context.getSystemService(NotificationManager.class);
        if (notifications == null) return;
        NotificationChannel channel = new NotificationChannel(
            CHANNEL,
            context.getString(R.string.link_channel_name),
            NotificationManager.IMPORTANCE_MIN
        );
        channel.setDescription(context.getString(R.string.link_channel_description));
        channel.setShowBadge(false);
        channel.setSound(null, null);
        channel.enableVibration(false);
        notifications.createNotificationChannel(channel);
    }
}
