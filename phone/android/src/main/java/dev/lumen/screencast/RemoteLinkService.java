package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.IBinder;

public final class RemoteLinkService extends Service {
    private static final String CHANNEL = "remote_link";
    private static final int NOTICE = 6;
    private static boolean running;
    private static String text = "Waiting for your PC";
    private final ConnectivityManager.NetworkCallback networks = new ConnectivityManager.NetworkCallback() {
        @Override public void onAvailable(Network network) { Bridge.networkChanged(); }
        @Override public void onLost(Network network) { Bridge.networkChanged(); }
    };

    static void update(Context context, boolean enabled) {
        Intent service = new Intent(context, RemoteLinkService.class);
        if (!enabled) {
            context.stopService(service);
        } else if (!running) {
            try {
                context.startForegroundService(service);
            } catch (IllegalStateException denied) {
                // Android may require a visible activity. onResume retries the start.
                android.util.Log.i("Lumen", "Remote Link will resume in the foreground");
            }
        }
    }

    /** Says in the notification where the link stands. */
    static void say(Context context, String now) {
        text = now;
        if (running) context.getSystemService(NotificationManager.class).notify(NOTICE, notice(context));
    }

    private static Notification notice(Context context) {
        PendingIntent open = PendingIntent.getActivity(context, 0, new Intent(context, LumenActivity.class), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(context, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Remote Link")
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .build();
    }

    @Override public void onCreate() {
        super.onCreate();
        NotificationChannel channel = new NotificationChannel(CHANNEL, "Remote Link", NotificationManager.IMPORTANCE_LOW);
        channel.setSound(null, null);
        channel.setShowBadge(false);
        getSystemService(NotificationManager.class).createNotificationChannel(channel);
        startForeground(NOTICE, notice(this), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE);
        getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(networks);
        running = true;
    }

    @Override public int onStartCommand(Intent intent, int flags, int startId) {
        if (!Bridge.remoteEnabled()) {
            stopSelf();
            return START_NOT_STICKY;
        }
        return START_STICKY;
    }

    @Override public void onDestroy() {
        running = false;
        getSystemService(ConnectivityManager.class).unregisterNetworkCallback(networks);
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent intent) { return null; }
}
