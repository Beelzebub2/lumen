package dev.lumen.screencast;

import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ServiceInfo;
import android.graphics.Point;
import android.hardware.display.DisplayManager;
import android.hardware.display.VirtualDisplay;
import android.media.projection.MediaProjection;
import android.media.projection.MediaProjectionManager;
import android.net.wifi.WifiManager;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;
import android.view.Surface;

/**
 * Keeps screen sharing running while Lumen is in the background: Android allows screen capture only from a
 * foreground service. It holds the MediaProjection and the VirtualDisplay that mirrors the screen, or the one app the
 * person picked, into the encoder's surface, which libLumen.so makes. Everything else (what to show, when to stop) is
 * decided in Rust.
 */
public class ShareService extends Service {

    private static final String TAG = "LumenShare";
    private static final String CHANNEL = "sharing";
    private static final int NOTIFICATION = 1;
    static final String EXTRA_RESULT = "result";
    static final String EXTRA_DATA = "data";
    private static final String ACTION_STOP = "dev.lumen.screencast.STOP";
    /** An app that opens, or that the person only passes by in Recents, is out of sight for less. */
    private static final long HIDDEN_AFTER_MS = 1_000;

    private static volatile ShareService running;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable resized = Bridge::captureResized;
    private final Runnable tellHidden = () -> {
        if (hidden()) Bridge.captureHidden(true);
    };
    private MediaProjection projection;
    private VirtualDisplay display;
    private DisplayManager.DisplayListener rotation;
    private WifiManager.WifiLock wifi;
    private String title = "Sharing your screen";
    private String text = "";
    private boolean stopped;
    /** The size of what is shared, one app or the screen. Null until Android tells, which it does since Android 14. */
    private volatile Point content;
    /** Whether Android says that what is shared can be seen. */
    private volatile boolean visible = true;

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
        if (!enterForeground()) {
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

            @Override
            public void onCapturedContentResize(int width, int height) {
                Point size = new Point(width, height);
                if (width <= 0 || height <= 0 || size.equals(content)) return;
                content = size;
                // Sizes that came in while an encoder was made for an earlier one count as one change.
                main.removeCallbacks(resized);
                main.post(resized);
            }

            @Override
            public void onCapturedContentVisibilityChanged(boolean isVisible) {
                // Android tells it again each time the display gets a surface, which redraw() does over and over.
                if (isVisible == visible) return;
                visible = isVisible;
                main.removeCallbacks(tellHidden);
                if (isVisible) Bridge.captureHidden(false); else main.postDelayed(tellHidden, HIDDEN_AFTER_MS);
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

    /** False when Android does not let Lumen run in the foreground. */
    private boolean enterForeground() {
        int type = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION;
        // The Play build captures only app playback through MediaProjection. RECORD_AUDIO is still
        // needed for that API, but the Play manifest does not declare physical microphone service access.
        // Keep the existing foreground-service fallback unchanged in the direct distribution.
        if (!BuildConfig.PLAY_DISTRIBUTION && checkSelfPermission(android.Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) {
            try {
                startForeground(NOTIFICATION, notification(), type | ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE);
                return true;
            } catch (RuntimeException e) {
                // Android refuses this type to an app that isn't in front, and the one app that was picked is by now.
                Log.i(TAG, "Sharing without the microphone type: " + e.getMessage());
            }
        }
        try {
            startForeground(NOTIFICATION, notification(), type);
            return true;
        } catch (RuntimeException e) {
            Log.w(TAG, "Not allowed to start in the foreground", e);
            return false;
        }
    }

    /** The size of what is shared, one app or the screen; null when Android didn't tell or nothing is shared. */
    public static Point content() {
        ShareService service = running;
        return service == null ? null : service.content;
    }

    /**
     * Whether one app is shared and something else is on the screen. Android also calls a whole screen out of sight while
     * it is off or locked; that is no reason to keep the PC from it.
     */
    public static boolean hidden() {
        ShareService service = running;
        return service != null && !service.visible
            && service.getSystemService(PowerManager.class).isInteractive()
            && !service.getSystemService(KeyguardManager.class).isKeyguardLocked();
    }

    /** Shows what is shared on `surface` at the given size: creates the virtual display, or moves it there. */
    static boolean show(Surface surface, int width, int height, int dpi) {
        ShareService service = running;
        if (service == null) return false;
        Runnable work = () -> {
            if (service.projection == null) return;
            if (service.display == null) {
                service.display = service.projection.createVirtualDisplay("PhoneDeskSync", width, height, dpi,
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
        main.removeCallbacks(resized);
        main.removeCallbacks(tellHidden);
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
