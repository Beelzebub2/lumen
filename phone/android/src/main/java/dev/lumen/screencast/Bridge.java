package dev.lumen.screencast;

import android.app.NotificationManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.Rect;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.os.Build;
import android.provider.Settings;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.WindowManager;

/**
 * Where Java and libLumen.so meet. Java calls the native methods; Rust calls the static methods, which it finds by
 * name (ProGuard keeps them, see proguard-rules.pro).
 */
public final class Bridge {

    static {
        System.loadLibrary("lumen");
    }

    private static Context context;

    private Bridge() {
    }

    /** Starts Lumen's core: settings, the web server, the link. Once per process, from the Application. */
    static void init(Context appContext) {
        context = appContext.getApplicationContext();
        PhoneLink.init(context);
        start(context);
    }

    private static native void start(Context context);

    static String filesDir() {
        return context.getFilesDir().getAbsolutePath();
    }

    /** The name the person gave the phone in Android's settings, else its model. */
    static String deviceName() {
        String name = Settings.Global.getString(context.getContentResolver(), Settings.Global.DEVICE_NAME);
        if (name == null || name.trim().isEmpty()) {
            name = Build.MODEL;
        }
        return name.trim();
    }

    // Screen capture, reported by LumenActivity and ShareService.

    /** Consent given and the projection running: Rust makes the encoder and calls ShareService.show. */
    static native void captureStarted();

    /** The screen turned or changed size while shared. */
    static native void captureResized();

    /** Sharing ended, by Lumen, the notification or Android. */
    static native void captureStopped();

    /** Sharing could not start; null when the person declined. */
    static native void captureFailed(String reason);

    /** The screen's full size in pixels, as now turned, and its density: width, height, dpi. */
    static int[] screen() {
        WindowManager windows = context.getSystemService(WindowManager.class);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            Rect bounds = windows.getMaximumWindowMetrics().getBounds();
            return new int[] { bounds.width(), bounds.height(), context.getResources().getConfiguration().densityDpi };
        }
        DisplayMetrics metrics = new DisplayMetrics();
        windows.getDefaultDisplay().getRealMetrics(metrics);
        return new int[] { metrics.widthPixels, metrics.heightPixels, metrics.densityDpi };
    }

    /** The highest refresh rate the screen offers. */
    static int maxFps() {
        WindowManager windows = context.getSystemService(WindowManager.class);
        float best = 60;
        for (Display.Mode mode : windows.getDefaultDisplay().getSupportedModes()) {
            best = Math.max(best, mode.getRefreshRate());
        }
        return Math.round(best);
    }

    /**
     * The H.264 encoder Android picks, described for Rust: "name|hardware|widthAlign|heightAlign|maxBitrate".
     */
    static String encoder() {
        MediaCodecInfo info = avcEncoder();
        if (info == null) return null;
        MediaCodecInfo.VideoCapabilities video = info.getCapabilitiesForType("video/avc").getVideoCapabilities();
        boolean hardware = Build.VERSION.SDK_INT >= 29 ? info.isHardwareAccelerated() : !info.getName().startsWith("OMX.google.");
        return info.getName() + "|" + hardware + "|" + video.getWidthAlignment() + "|" + video.getHeightAlignment()
            + "|" + video.getBitrateRange().getUpper();
    }

    /** Whether the encoder takes this size, and this frame rate at it when fps is above 0. */
    static boolean encoderTakes(int width, int height, int fps) {
        MediaCodecInfo info = avcEncoder();
        if (info == null) return true;
        MediaCodecInfo.VideoCapabilities video = info.getCapabilitiesForType("video/avc").getVideoCapabilities();
        if (!video.isSizeSupported(width, height)) return false;
        return fps <= 0 || video.areSizeAndRateSupported(width, height, fps);
    }

    private static MediaCodecInfo avcEncoder() {
        // The first encoder listed for a type is the one MediaCodec.createEncoderByType returns.
        for (MediaCodecInfo info : new MediaCodecList(MediaCodecList.REGULAR_CODECS).getCodecInfos()) {
            if (!info.isEncoder()) continue;
            for (String type : info.getSupportedTypes()) {
                if (type.equalsIgnoreCase("video/avc")) return info;
            }
        }
        return null;
    }

    /** Asks for the screen capture consent; false when Lumen isn't on screen. */
    static boolean requestCapture(boolean sound) {
        return LumenActivity.requestCapture(sound);
    }

    static boolean showCapture(android.view.Surface surface, int width, int height, int dpi) {
        return ShareService.show(surface, width, height, dpi);
    }

    static void describeCapture(String title, String text) {
        ShareService.describe(title, text);
    }

    static void stopCapture() {
        ShareService.stop();
    }

    // The phone's sound while sharing.

    static boolean startSound() {
        return SoundCapture.start(context);
    }

    static void stopSound() {
        SoundCapture.stop();
    }

    /** 20 ms of 48 kHz 16-bit stereo, for Rust to encode. */
    static native void soundBlock(java.nio.ByteBuffer block);

    // The screens.

    /** False when Android's "Remove animations" (animator duration scale 0) is on. */
    static boolean animationsOn() {
        return Settings.Global.getFloat(context.getContentResolver(), Settings.Global.ANIMATOR_DURATION_SCALE, 1f) != 0f;
    }

    static void leave() {
        LumenActivity.leave();
    }

    /** Whether the person let Lumen read notifications, in Android's settings. */
    static boolean notificationAccess() {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        return manager.isNotificationListenerAccessGranted(new ComponentName(context, LumenNotifications.class));
    }

    /** Opens Android's page where the person lets Lumen read notifications: Lumen's own switch where Android has one. */
    static void openNotificationAccess() {
        Intent intent;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            intent = new Intent(Settings.ACTION_NOTIFICATION_LISTENER_DETAIL_SETTINGS);
            intent.putExtra(Settings.EXTRA_NOTIFICATION_LISTENER_COMPONENT_NAME,
                new ComponentName(context, LumenNotifications.class).flattenToString());
        } else {
            intent = new Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS);
        }
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            context.startActivity(intent);
        } catch (RuntimeException e) {
            Intent list = new Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            context.startActivity(list);
        }
    }

    // Linked PCs.

    static String model() {
        String maker = Build.MANUFACTURER == null ? "" : Build.MANUFACTURER;
        String model = Build.MODEL == null ? "" : Build.MODEL;
        if (!maker.isEmpty() && !model.toLowerCase().startsWith(maker.toLowerCase())) {
            model = Character.toUpperCase(maker.charAt(0)) + maker.substring(1) + " " + model;
        }
        return model;
    }

    static String system() {
        return "Android " + Build.VERSION.RELEASE;
    }

    static void announce(int port, String name, String id) {
        PhoneLink.announce(port, name, id);
    }

    static void setClip(String text, boolean sensitive) {
        PhoneLink.setClip(text, sensitive);
    }

    static void ring(boolean on) {
        PhoneLink.ring(on);
    }

    static void dismiss(String key) {
        LumenNotifications.dismiss(key);
    }

    static void act(String key, String reply, int index, boolean hasReply) {
        LumenNotifications.act(key, index, reply, hasReply);
    }

    static void open(String key) {
        LumenNotifications.open(key);
    }

    static native void notificationPosted(String key, String app, String appName, String title, String text, long time,
        boolean isPrivate, boolean silent, boolean ongoing, String[] actionTitles, boolean[] actionReplies, byte[] icon);

    static native void notificationRemoved(String key);

    static native void status(int battery, boolean charging, boolean dnd);

    static native void clipCopied(String text, boolean sensitive);

    /** Text from "Send to PC": how many PCs it went to, 0 when none is linked yet, -1 when Link is off. */
    static native int textShared(String text);
}
