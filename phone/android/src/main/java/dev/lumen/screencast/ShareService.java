package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.net.wifi.WifiManager;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.util.Log;
import android.view.Surface;

/**
 * Keeps screen sharing running while Lumen is in the background: Android allows screen capture only from a
 * foreground service. It holds the MediaProjection and the VirtualDisplay that mirrors the screen into the
 * encoder's surface, which libLumen.so makes. Everything else (what to show, when to stop) is decided in Rust.
 */
public class ShareService extends Service {

    private static final String TAG = "LumenShare";
    private static final String CHANNEL = "sharing";
    private static final int NOTIFICATION = 1;
    static final String EXTRA_RESULT = "result";
    static final String EXTRA_DATA = "data";
    private static final String ACTION_STOP = "dev.lumen.screencast.STOP";

    private static volatile ShareService running;

    private final Handler main = new Handler(Looper.getMainLooper());
    private MediaProjection projection;
    private VirtualDisplay display;
    private DisplayManager.DisplayListener rotation;
    private WifiManager.WifiLock wifi;
    private String title = "Sharing your screen";
    private String text = "";
    private boolean stopped;

    static void start(Context context, int resultCode, Intent data) {
        Intent intent = new Intent(context, ShareService.class)
            .putExtra(EXTRA_RESULT, resultCode)
            .putExtra(EXTRA_DATA, data);
        context.startForegroundService(intent);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            stopSharing();
            return START_NOT_STICKY;
        }
        ensureChannel(this);
        try {
            int type = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION;
            if (checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
                type |= ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE;
            }
            startForeground(NOTIFICATION, notification(), type);
        } catch (RuntimeException e) {
            Log.w(TAG, "Not allowed to start in the foreground", e);
            Bridge.captureFailed("Android did not allow screen sharing to start. Please try again.");
            stopSelf();
            return START_NOT_STICKY;
        }
        if (intent == null || projection != null) {
            return START_NOT_STICKY;
        }
        int result = intent.getIntExtra(EXTRA_RESULT, 0);
        Intent data = intent.getParcelableExtra(EXTRA_DATA);
        MediaProjectionManager manager = getSystemService(MediaProjectionManager.class);
        try {
            projection = manager.getMediaProjection(result, data);
        } catch (RuntimeException e) {
            Log.w(TAG, "No projection", e);
        }
        if (projection == null) {
            Bridge.captureFailed("The screen capture permission expired. Please start again.");
            stopSelf();
            return START_NOT_STICKY;
        }
        projection.registerCallback(new MediaProjection.Callback() {
            @Override
            public void onStop() {
                Log.i(TAG, "Android ended the screen capture");
                stopSharing();
            }
        }, main);
        running = this;
        rotation = new DisplayManager.DisplayListener() {
            @Override public void onDisplayAdded(int id) { }
            @Override public void onDisplayRemoved(int id) { }
            @Override public void onDisplayChanged(int id) {
                if (id == android.view.Display.DEFAULT_DISPLAY) Bridge.captureResized();
            }
        };
        getSystemService(DisplayManager.class).registerDisplayListener(rotation, main);
        wifi = getSystemService(WifiManager.class).createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "lumen:stream");
        wifi.acquire();
        Bridge.captureStarted();
        return START_NOT_STICKY;
    }

    /** Shows the screen on `surface` at the given size: creates the virtual display, or moves it there. */
    static boolean show(Surface surface, int width, int height, int dpi) {
        ShareService service = running;
        if (service == null) return false;
        Runnable work = () -> {
            if (service.projection == null) return;
            if (service.display == null) {
                service.display = service.projection.createVirtualDisplay("Lumen", width, height, dpi,
                    DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, surface, null, service.main);
            } else {
                service.display.resize(width, height, dpi);
                service.display.setSurface(surface);
            }
        };
        if (Looper.myLooper() == Looper.getMainLooper()) work.run(); else service.main.post(work);
        return true;
    }

    /** Makes Android draw the screen again: it draws everything on a surface that the display just got. */
    static void redraw() {
        ShareService service = running;
        if (service == null) return;
        service.main.post(() -> {
            if (service.display == null) return;
            Surface surface = service.display.getSurface();
            service.display.setSurface(null);
            service.display.setSurface(surface);
        });
    }

    /** The token audio playback capture needs; null when not sharing. */
    static MediaProjection projection() {
        ShareService service = running;
        return service == null ? null : service.projection;
    }

    /** Updates the ongoing notification. */
    static void describe(String title, String text) {
        ShareService service = running;
        if (service == null) return;
        service.main.post(() -> {
            service.title = title;
            service.text = text;
            service.getSystemService(NotificationManager.class).notify(NOTIFICATION, service.notification());
        });
    }

    /** Ends sharing, from Lumen's Stop button or the notification's. */
    static void stop() {
        ShareService service = running;
        if (service != null) service.main.post(service::stopSharing);
    }

    private void stopSharing() {
        if (stopped) return;
        stopped = true;
        Log.i(TAG, "Stopping");
        SoundCapture.stop();
        if (running == this) running = null;
        if (rotation != null) {
            getSystemService(DisplayManager.class).unregisterDisplayListener(rotation);
            rotation = null;
        }
        if (wifi != null) {
            wifi.release();
            wifi = null;
        }
        if (display != null) {
            display.release();
            display = null;
        }
        if (projection != null) {
            MediaProjection ending = projection;
            projection = null;
            ending.stop();
        }
        Bridge.captureStopped();
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        if (projection != null) stopSharing();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    private Notification notification() {
        PendingIntent open = PendingIntent.getActivity(this, 0,
            new Intent(this, LumenActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        PendingIntent stop = PendingIntent.getService(this, 1,
            new Intent(this, ShareService.class).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE);
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(title)
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setCategory(Notification.CATEGORY_SERVICE)
            .addAction(new Notification.Action.Builder(null, getString(R.string.action_stop_sharing), stop).build())
            .build();
    }

    static void ensureChannel(Context context) {
        NotificationChannel channel = new NotificationChannel(CHANNEL,
            context.getString(R.string.notification_channel_name), NotificationManager.IMPORTANCE_LOW);
        channel.setDescription(context.getString(R.string.notification_channel_description));
        channel.setShowBadge(false);
        context.getSystemService(NotificationManager.class).createNotificationChannel(channel);
    }
}
