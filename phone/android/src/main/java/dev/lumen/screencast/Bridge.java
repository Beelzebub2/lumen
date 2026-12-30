package dev.lumen.screencast;

import android.annotation.SuppressLint;
import android.app.NotificationManager;
import android.app.WallpaperColors;
import android.app.WallpaperManager;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ApplicationInfo;
import android.content.pm.PackageManager;
import android.content.pm.ResolveInfo;
import android.content.res.Resources;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Point;
import android.graphics.Rect;
import android.graphics.drawable.Drawable;
import android.hardware.display.DisplayManager;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioManager;
import android.media.AudioTrack;
import android.media.MediaCodecInfo;
import android.media.MediaCodecList;
import android.media.Spatializer;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
import android.os.Process;
import android.provider.Settings;
import android.util.DisplayMetrics;
import android.view.Display;
import android.view.DisplayCutout;
import android.view.RoundedCorner;
import android.view.WindowManager;
import android.widget.Toast;
import dev.lumen.screencast.control.ControlAccess;
import dev.lumen.screencast.control.ControlService;
import dev.lumen.screencast.remote.ScreenActivity;
import java.nio.ByteBuffer;
import java.util.HashSet;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Where Java and libLumen.so meet. Java calls the native methods; Rust calls the static methods, which it finds by
 * name (ProGuard keeps them, see proguard-rules.pro).
 */
public final class Bridge {

    static {
        System.loadLibrary("lumen");
    }

    private static Context context;
    private static final Handler main = new Handler(Looper.getMainLooper());

    private Bridge() {
    }

    /** Starts Lumen's core: settings, the web server, the link. Once per process, from the Application. */
    static void init(Context appContext) {
        context = appContext.getApplicationContext();
        PhoneLink.init(context);
        start(context);
        ControlAccess.init(context);
        PhoneWallpaper.watch(context);
        PhoneLink.reportStatus();
    }

    private static native void start(Context context);

    /** The network the phone reaches the internet over changed; `networkChanged` tells about the local network. */
    static native void defaultNetworkChanged();

    static native void enroll(String pc, String url, String token);

    static void remoteDialog(String pc) {
        main.post(() -> LumenActivity.remoteDialog(pc));
    }

    /** Opens the official relay deletion request only in the separately qualified Play distribution. */
    static void openDeleteRemoteAccount() {
        String page = DistributionLinks.accountDeletion(BuildConfig.PLAY_DISTRIBUTION);
        if (page == null) return;
        main.post(() -> {
            try {
                context.startActivity(new Intent(Intent.ACTION_VIEW,
                    Uri.parse(page))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            } catch (RuntimeException e) {
                Toast.makeText(context, "Open phonedesksync.rrmtools.uk/delete-account/ in your browser.", Toast.LENGTH_LONG).show();
            }
        });
    }

    /** Copies the sign-in code and opens the page to type it on. Rust passes GitHub's fixed address. */
    static void openSignIn(String code, String page) {
        PhoneLink.setClip(code, false, null);
        Intent open = new Intent(Intent.ACTION_VIEW, android.net.Uri.parse(page)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        try {
            context.startActivity(open);
        } catch (android.content.ActivityNotFoundException none) {
            main.post(() -> Toast.makeText(context, page, Toast.LENGTH_LONG).show());
        }
    }

    /** Register a displayed Google code before the UI can offer it; no copy or persistent raw code. */
    static String rememberGoogleSignIn(String code) {
        return PhoneLink.rememberGoogleSignIn(code) ? "ok" : null;
    }

    /** No untrusted page or code in a URL; only the official relay's browser entry point. */
    static void openGoogleSignIn(String code) {
        if (!LocalSignInClipboard.valid(code)) return;
        main.post(() -> {
            boolean copied = PhoneLink.copyGoogleSignIn(code);
            if (!copied) Toast.makeText(context, R.string.copy_private_sign_in_manual, Toast.LENGTH_LONG).show();
            try {
                context.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(LocalSignInClipboard.PAGE))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            } catch (RuntimeException ignored) {
                Toast.makeText(context, LocalSignInClipboard.PAGE, Toast.LENGTH_LONG).show();
            }
        });
    }

    static byte[] protect(byte[] input, boolean encrypt) throws java.security.GeneralSecurityException, java.io.IOException {
        return SecretStore.transform(input, encrypt);
    }

    /** Opens the fixed policy for this distribution without a background network lookup. */
    static void openPrivacyPolicy() {
        main.post(() -> {
            String page = DistributionLinks.privacyPolicy(BuildConfig.PLAY_DISTRIBUTION);
            try {
                context.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(page)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            } catch (android.content.ActivityNotFoundException none) {
                Toast.makeText(context, page, Toast.LENGTH_LONG).show();
            }
        });
    }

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

    /** What Lumen 1.3 and older kept, as a JSON object; null when there is nothing. Rust takes it over once. */
    static String oldSettings() {
        SharedPreferences old = context.getSharedPreferences("lumen", Context.MODE_PRIVATE);
        return old.getAll().isEmpty() ? null : new JSONObject(old.getAll()).toString();
    }

    // Screen capture, reported by LumenActivity and ShareService.

    /** Consent given and the projection running: Rust makes the encoder and calls ShareService.show. */
    static native void captureStarted();

    /** The screen, or the one app that is shared, turned or changed size. */
    static native void captureResized();

    /** The one app that is shared left the screen, or is back on it. */
    static native void captureHidden(boolean hidden);

    /** Sharing ended, by Lumen, the notification or Android. */
    static native void captureStopped();

    /** Sharing could not start; null when the person declined. */
    static native void captureFailed(String reason);

    /** The size in pixels of what is shared, as now turned, and the screen's density: width, height, dpi. */
    static int[] captured() {
        int[] screen = screen();
        Point content = ShareService.content();
        return content == null ? screen : new int[] { content.x, content.y, screen[2] };
    }

    /** The same for the whole screen. */
    private static int[] screen() {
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
    static boolean requestCapture() {
        return LumenActivity.requestCapture();
    }

    /** Whether the phone's sound goes along with the picture. */
    static native boolean sharesSound();

    static boolean showCapture(android.view.Surface surface, int width, int height, int dpi) {
        return ShareService.show(surface, width, height, dpi);
    }

    /** Draws the screen again although nothing on it moved. */
    static void redrawCapture() {
        ShareService.redraw();
    }

    /** Who watches changed: Rust checks whether the encoder still fits. */
    static void refreshCapture() {
        main.post(Bridge::captureResized);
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
    static native void soundBlock(ByteBuffer block);

    // The screens.

    /** False when Android's "Remove animations" (animator duration scale 0) is on. */
    static boolean animationsOn() {
        return Settings.Global.getFloat(context.getContentResolver(), Settings.Global.ANIMATOR_DURATION_SCALE, 1f) != 0f;
    }

    static void leave() {
        LumenActivity.leave();
    }

    static boolean screenshotAccess() {
        return ScreenshotFolder.selected(context) != null;
    }

    static void chooseScreenshots() {
        LumenActivity.chooseScreenshots();
    }

    static void forgetScreenshots() {
        ScreenshotFolder.forget(context);
    }

    /** Puts a text on the clipboard, such as the address for the PC's browser. */
    static void copyText(String text) {
        PhoneLink.setClip(text, false, null);
        // Android 13 and later show their own confirmation.
        if (Build.VERSION.SDK_INT < 33) main.post(() -> Toast.makeText(context, R.string.copied, Toast.LENGTH_SHORT).show());
    }

    /** Offers a text to the apps that send one; Lumen's own puts it on a linked PC's clipboard. */
    static void sendText(String text) {
        Intent send = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text);
        context.startActivity(Intent.createChooser(send, null).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
    }

    /** Offers the address and PIN to the apps that send text. */
    static void sendLink(String url, String pin) {
        Intent send = new Intent(Intent.ACTION_SEND)
            .setType("text/plain")
            .putExtra(Intent.EXTRA_SUBJECT, context.getString(R.string.link_subject))
            .putExtra(Intent.EXTRA_TEXT, context.getString(R.string.link_text, url, pin));
        context.startActivity(Intent.createChooser(send, context.getString(R.string.link_send)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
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

    /** The apps the launcher shows, as a JSON array of [package name, label]. */
    static String apps() {
        PackageManager packages = context.getPackageManager();
        Intent launcher = new Intent(Intent.ACTION_MAIN).addCategory(Intent.CATEGORY_LAUNCHER);
        JSONArray apps = new JSONArray();
        Set<String> listed = new HashSet<>();
        for (ResolveInfo found : packages.queryIntentActivities(launcher, 0)) {
            ApplicationInfo app = found.activityInfo.applicationInfo;
            if (!listed.add(app.packageName)) continue;
            apps.put(new JSONArray().put(app.packageName).put(app.loadLabel(packages).toString()));
        }
        return apps.toString();
    }

    /** An app's icon, size pixels wide and high: red, green, blue and alpha bytes, premultiplied. Null without one. */
    static byte[] appIcon(String app, int size) {
        Bitmap icon = drawIcon(app, size);
        if (icon == null) return null;
        ByteBuffer pixels = ByteBuffer.allocate(icon.getByteCount());
        icon.copyPixelsToBuffer(pixels);
        icon.recycle();
        return pixels.array();
    }

    /** The phone's own wallpaper for Lumen's home screen: big-endian width and height, then premultiplied RGBA bytes. */
    static byte[] wallpaperPixels(String number, int side) {
        return PhoneWallpaper.pixels(context, number, side);
    }

    /** Decodes a received PC wallpaper (JPEG/PNG) into big-endian width, height, and premultiplied RGBA bytes. */
    static byte[] decodePicture(byte[] file, int side) {
        return PhoneWallpaper.decodePicture(file, side);
    }

    static Bitmap drawIcon(String app, int size) {
        try {
            Drawable drawable = context.getPackageManager().getApplicationIcon(app);
            Bitmap bitmap = Bitmap.createBitmap(size, size, Bitmap.Config.ARGB_8888);
            drawable.setBounds(0, 0, size, size);
            drawable.draw(new Canvas(bitmap));
            return bitmap;
        } catch (PackageManager.NameNotFoundException | RuntimeException e) {
            return null;
        }
    }

    // Control from a PC. ControlService does it; Rust reads the PC's messages and decides who may.

    public static native boolean controlAllowed(long viewer);

    static void controlTouch(long viewer, int action, double x, double y) {
        ControlService.touch(viewer, action, x, y);
    }

    static void controlScroll(long viewer, double x, double y, double dx, double dy) {
        ControlService.scroll(viewer, x, y, dx, dy);
    }

    static void controlKey(long viewer, String key, boolean shift, boolean ctrl) {
        ControlService.key(viewer, key, shift, ctrl);
    }

    static void controlType(long viewer, String text) {
        ControlService.type(viewer, text);
    }

    static void controlRelease(long viewer) {
        ControlService.release(viewer);
    }

    /** The accessibility service started, or stopped. */
    public static native void controlReady(boolean on);

    /** Something to tell the viewer, such as "no_field" when there is no text box to type into. */
    public static native void controlNotice(long viewer, String code);

    /** Why the accessibility service doesn't run, and whether the person came back from its switch without turning it on. */
    public static native void controlAccess(int state, boolean tried);

    /** Whether Lumen's screens are black, for AMOLED screens. */
    public static native boolean amoled();

    /** Whether anything Lumen is set to do needs the accessibility service. */
    public static native boolean usesControl();

    /** Turns the accessibility service on if Lumen may, or leads the person to its switch. */
    static void turnOnControl() {
        ControlAccess.turnOn();
    }

    static boolean turnsItselfOn() {
        return ControlAccess.turnsItselfOn();
    }

    /** Samsung's settings are laid out and worded their own way. */
    public static boolean isSamsung() {
        return "samsung".equalsIgnoreCase(Build.MANUFACTURER);
    }

    static void openAccessibility() {
        openAccessibility(0);
    }

    /**
     * Android's Accessibility settings, with Lumen's row picked out where the Settings app supports that, and `hint` over
     * them for a few seconds unless it is 0.
     */
    public static void openAccessibility(int hint) {
        String component = new ComponentName(context, ControlService.class).flattenToString();
        Bundle row = new Bundle();
        row.putString(":settings:fragment_args_key", component);
        Intent page = new Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
            .putExtra(":settings:fragment_args_key", component)
            .putExtra(":settings:show_fragment_args", row);
        main.post(() -> {
            // Samsung keeps apps' services a page further in, which opens by itself on phones that have this.
            boolean opened = isSamsung() && opens(new Intent("com.samsung.accessibility.installed_service")) || opens(page);
            int say = opened ? hint : R.string.open_accessibility;
            if (say != 0) Toast.makeText(context, say, Toast.LENGTH_LONG).show();
        });
    }

    /**
     * Android's page about Lumen, where restricted settings are allowed. The page looks up whether to offer that by the
     * app's uid, which it doesn't work out from the package: without `uId`, spelled so, the choice is missing.
     */
    static void openAppInfo() {
        Uri lumen = Uri.fromParts("package", context.getPackageName(), null);
        openSettings(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, lumen).putExtra("uId", Process.myUid()), R.string.open_app_info);
    }

    private static void openSettings(Intent page, int otherwise) {
        main.post(() -> {
            if (!opens(page)) Toast.makeText(context, otherwise, Toast.LENGTH_LONG).show();
        });
    }

    private static boolean opens(Intent page) {
        try {
            context.startActivity(page.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return true;
        } catch (RuntimeException e) {
            return false;
        }
    }

    /** Android 13 and later keep accessibility off for apps installed from a file until the person allows it. */
    static boolean restrictsSettings() {
        return Build.VERSION.SDK_INT >= 33;
    }

    // A PC's screen, shown here.

    static void presentStarted(String source) {
        main.post(() -> PresentActivity.started(context, source));
    }

    static void presentEnded() {
        main.post(() -> PresentActivity.ended(context));
    }

    static void presentSized(int width, int height) {
        main.post(() -> PresentActivity.sized(width, height));
    }

    static void openPresentation() {
        main.post(LumenActivity::openPresentation);
    }

    /** Where the PC's picture goes; null once the surface is gone. */
    static native void presentSurface(android.view.Surface surface);

    /** Stop pressed on this phone. */
    static native void presentStop();

    // Updates.

    /** A debug build is a different app and never updates. */
    static boolean updates() {
        return !BuildConfig.DEBUG && !BuildConfig.PLAY_DISTRIBUTION;
    }

    static String fetch(String url) {
        return Updates.fetch(url);
    }

    static void installUpdate(String version, String url, long size, String sha256) {
        Updates.install(context, version, url, size, sha256);
    }

    static native void updateProgress(int percent);

    /** Handed to Android, which may ask the person before it replaces the app. */
    static native void updateInstalling();

    static native void updateFailed(String message);

    // Linked PCs.

    static String model() {
        String maker = Build.MANUFACTURER == null ? "" : Build.MANUFACTURER;
        String model = Build.MODEL == null ? "" : Build.MODEL;
        if (!maker.isEmpty() && !model.toLowerCase().startsWith(maker.toLowerCase())) {
            model = Character.toUpperCase(maker.charAt(0)) + maker.substring(1) + " " + model;
        }
        return model;
    }

    /**
     * The screen's size, corners and camera cutouts as the screen is turned now, with that turn, and the wallpaper's
     * main colours, and its number when Lumen may read it. As JSON; null when Android does not say.
     */
    static String look() {
        Display display = context.getSystemService(DisplayManager.class).getDisplay(Display.DEFAULT_DISPLAY);
        if (display == null) {
            return null;
        }
        DisplayMetrics size = new DisplayMetrics();
        display.getRealMetrics(size);
        JSONArray cutouts = new JSONArray();
        DisplayCutout cutout = display.getCutout();
        if (cutout != null) {
            for (Rect hole : cutout.getBoundingRects()) {
                cutouts.put(new JSONArray().put(hole.left).put(hole.top).put(hole.right).put(hole.bottom));
            }
        }
        JSONArray colors = new JSONArray();
        // The colours need no permission; the picture does.
        WallpaperManager manager = WallpaperManager.getInstance(context);
        WallpaperColors wallpaper = manager.getWallpaperColors(WallpaperManager.FLAG_SYSTEM);
        if (wallpaper == null) {
            wallpaper = manager.getWallpaperColors(WallpaperManager.FLAG_LOCK);
        }
        if (wallpaper != null) {
            for (Color color : new Color[] {wallpaper.getPrimaryColor(), wallpaper.getSecondaryColor(), wallpaper.getTertiaryColor()}) {
                if (color != null) {
                    colors.put(color.toArgb() & 0xffffff);
                }
            }
        }
        try {
            return new JSONObject()
                    .put("width", size.widthPixels)
                    .put("height", size.heightPixels)
                    .put("turn", display.getRotation())
                    .putOpt("corner", cornerRadius(display))
                    .put("cutouts", cutouts)
                    .put("colors", colors)
                    .putOpt("wallpaper", PhoneWallpaper.number(context))
                    .toString();
        } catch (JSONException impossible) {
            return null;
        }
    }

    /** The radius of the screen's corners in pixels, or null when the phone does not say. */
    private static Integer cornerRadius(Display display) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            RoundedCorner corner = display.getRoundedCorner(RoundedCorner.POSITION_TOP_LEFT);
            return corner == null ? 0 : corner.getRadius();
        }
        Resources system = Resources.getSystem();
        int id = system.getIdentifier("rounded_corner_radius", "dimen", "android");
        int radius = id == 0 ? 0 : system.getDimensionPixelSize(id);
        return radius > 0 ? radius : null;
    }

    static String system() {
        return "Android " + Build.VERSION.RELEASE;
    }

    static void announce(int port, String name, String id) {
        PhoneLink.announce(port, name, id);
    }

    static void unannounce() {
        PhoneLink.unannounce();
    }

    static void updateLinkService(boolean shouldRun, String title, String text) {
        LinkService.update(context, shouldRun, title, text);
    }

    static boolean batteryUnrestricted() {
        PowerManager power = context.getSystemService(PowerManager.class);
        return power == null || power.isIgnoringBatteryOptimizations(context.getPackageName());
    }

    @SuppressLint("BatteryLife")
    static void requestBatteryUnrestricted() {
        main.post(() -> {
            Intent direct = BuildConfig.PLAY_DISTRIBUTION
                ? new Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                : new Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                Uri.parse("package:" + context.getPackageName())).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            try {
                context.startActivity(direct);
            } catch (RuntimeException e) {
                try {
                    context.startActivity(new Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
                } catch (RuntimeException ignored) {
                    Toast.makeText(context, R.string.open_app_info, Toast.LENGTH_LONG).show();
                }
            }
        });
    }

    static native void networkChanged();

    static native boolean linkShouldRun();

    static void setClip(String text, boolean sensitive, String pc) {
        PhoneLink.setClip(text, sensitive, pc);
    }

    static void setPicture(byte[] file, boolean sensitive, String pc) {
        PhoneLink.setPicture(file, sensitive, pc);
    }

    /** For whom the accessibility service looks out for copies: see CopyWatch. */
    static void watchCopies(int whom) {
        ControlService.watchCopies(whom);
    }

    static void ring(boolean on, long ticket) {
        PhoneLink.ring(on, ticket);
    }

    static native int ringPermission(long ticket, boolean on);
    static native void ringState(long ticket, boolean on);
    static native void stopRing();

    // A PC's sound, played here.

    /** 0 when Android refuses, 1 when started, 2 when a notification asks the person first. */
    static int startSpeaker(String pc, boolean mix) {
        return SpeakerService.start(context, pc, mix);
    }

    static void speakerMix(boolean on) {
        SpeakerService.setMix(on);
    }

    static void stopSpeaker() {
        SpeakerService.stop(context);
    }

    static void describeSpeaker(String text) {
        SpeakerService.describe(text);
    }

    static void speakerAwake(boolean on) {
        SpeakerService.awake(on);
    }

    /**
     * How Android takes 5.1 (6 channels) or 7.1 (8) on what the phone plays on now: ENCODING_PCM_FLOAT,
     * ENCODING_PCM_16BIT, or ENCODING_INVALID when it can't place them around the listener.
     */
    static int surroundEncoding(int channels) {
        // Before Android 12L libLumen.so can't tell Android which channel is which.
        if (Build.VERSION.SDK_INT < 32) return AudioFormat.ENCODING_INVALID;
        AudioAttributes attributes = new AudioAttributes.Builder()
            .setUsage(AudioAttributes.USAGE_MEDIA)
            .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
            .build();
        AudioFormat.Builder format = new AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_FLOAT)
            .setSampleRate(48000)
            .setChannelMask(channels == 8 ? AudioFormat.CHANNEL_OUT_7POINT1_SURROUND : AudioFormat.CHANNEL_OUT_5POINT1);
        Spatializer spatializer = context.getSystemService(AudioManager.class).getSpatializer();
        if (spatializer.isAvailable() && spatializer.isEnabled() && spatializer.canBeSpatialized(attributes, format.build())) {
            return AudioFormat.ENCODING_PCM_FLOAT;
        }
        // An HDMI or USB output that takes these channels as they are. Android says no to floats where there are only
        // 16 bits, though it takes the same channels then.
        for (int encoding : new int[] { AudioFormat.ENCODING_PCM_FLOAT, AudioFormat.ENCODING_PCM_16BIT }) {
            if (AudioTrack.isDirectPlaybackSupported(format.setEncoding(encoding).build(), attributes)) return encoding;
        }
        return AudioFormat.ENCODING_INVALID;
    }

    /** Asks a linked PC for its sound, for a tap on a widget. Null when it is on its way, else why it can't play. */
    static native String playSound();

    /** The service runs: Rust opens the audio output. */
    static native void speakerReady();

    /** Stopped on this phone: from the notification, or by another app that plays. */
    static native void speakerStopped();

    /** Muted while something else plays for a moment, such as a call. */
    static native void speakerHeld(boolean held);

    /** Audio mixing toggled from the speaker notification. */
    static native void speakerMixChanged(boolean on);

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
        boolean isPrivate, boolean silent, boolean ongoing, String[] actionTitles, boolean[] actionReplies, byte[] icon,
        String kind, String about, int progress, String[] actionRoles, byte[] avatar, byte[] picture);

    /** What of an app's notifications linked PCs want now: WANTS_ bits added up, 0 for an app that is left out. */
    static native int notificationWanted(String app, String appName);

    static final int WANTS_PICTURES = 1;
    static final int WANTS_CALLS = 2;
    static final int WANTS_LIVE = 4;

    /** A PC asks what goes on now: calls, timers, downloads. */
    static void whatGoesOn() {
        main.post(LumenNotifications::tellWhatGoesOn);
    }

    static native void notificationRemoved(String key);

    static native void status(int battery, boolean charging, boolean dnd, long storageUsed, long storageTotal);

    /** Whether a copy made now would go to a PC: 0 when not, 1 unless it is sensitive, 2 in any case. */
    public static native int clipWanted();

    /** Sends copied text, or a picture's file. Returns the names of the PCs it went to, null when it went nowhere. */
    static native String clipCopied(String text, byte[] picture, boolean sensitive);

    // Files, photos, folders, texts, calls and players, for linked PCs. Rust has checked Lumen's settings.

    /** What of this Lumen looks out for: players, texts and calls. */
    static void watch(boolean media, boolean texts, boolean calls) {
        PhoneMedia.watch(context, media);
        PhoneTexts.watch(context, texts);
        PhoneCalls.watch(context, calls);
    }

    /** Whether Android allows "photos", "storage", "texts", "calls" or "wallpaper". */
    static boolean allowed(String what) {
        return PhoneFiles.allowed(context, what);
    }

    static void allow(String what) {
        LumenActivity.allow(what);
    }

    /** Android may have allowed more, or less: what Lumen looks out for starts or stops. */
    static native void accessChanged();

    static String newDownload(String about) {
        return PhoneFiles.create(context, about);
    }

    static String keepDownload(String uri) {
        return PhoneFiles.keep(context, uri);
    }

    static void dropDownload(String uri) {
        PhoneFiles.drop(context, uri);
    }

    static String roomIn(String path) {
        return Long.toString(PhoneFiles.room(path));
    }

    static void transfer(long number, String pc, String name, boolean incoming, int percent, int state) {
        PhoneFiles.transfer(context, number, pc, name, incoming, percent, state);
    }

    static String storagePlaces() {
        return PhoneFiles.places(context);
    }

    static String photos(String before, String count) {
        return PhoneFiles.photos(context, before, count);
    }

    static String openPhoto(String id) {
        return PhoneFiles.open(context, id);
    }

    static byte[] thumbnail(String id, int side) {
        return PhoneFiles.thumbnail(context, id, side);
    }

    static byte[] wallpaper(String number, int side) {
        return PhoneWallpaper.picture(context, number, side);
    }

    /** The home screen has another wallpaper, or its colours changed. */
    static native void wallpaperChanged();

    static String conversations(String count) {
        return PhoneTexts.conversations(context, count);
    }

    static String texts(String conversation, String before, String count) {
        return PhoneTexts.texts(context, conversation, before, count);
    }

    static String sendText(String to, String text) {
        return PhoneTexts.send(context, to, text);
    }

    static String people(String search) {
        return PhoneTexts.people(context, search);
    }

    static void mediaDo(String player, String action, String at) {
        PhoneMedia.act(player, action, Long.parseLong(at));
    }

    static void callDo(String action) {
        PhoneCalls.act(context, action);
    }

    static void dial(String number) {
        PhoneCalls.dial(context, number);
    }

    /** Opens a page a PC sent. */
    static void openPage(String url, String pc) {
        main.post(() -> PageOpener.open(context, url, pc));
    }

    static void openRemote(String pc) {
        LumenActivity.openRemote(pc);
    }

    static void openDesk(String pc) {
        LumenActivity.openDesk(pc);
    }

    /** Something about the PC's screen changed: `deskState` says what. */
    static void deskChanged() {
        main.post(ScreenActivity::changed);
    }

    static void deskSized(int width, int height) {
        main.post(() -> ScreenActivity.sized(width, height));
    }

    static void deskKeyboard(boolean show) {
        main.post(() -> ScreenActivity.keyboard(show));
    }

    static native void mediaChanged(String json);

    /** 1 while it rings, 2 in a call, 0 for neither. */
    static native void callChanged(int state, String number, String name);

    static native void textsChanged();

    /** The linked PCs that open pages, or else take files, each as its ID and name on two lines. */
    static native String[] pcsFor(boolean pages);

    static native int linkedPcs();

    /** Hands over open files for a PC: 1 when it was told, 0 when none is linked yet, -1 when Link is off. */
    static native int filesShared(String pc, String[] names, long[] sizes, int[] files);

    static native boolean isPage(String text);

    static native void pageShared(String pc, String url);

    /** Moves a PC's pointer, or turns its wheel. */
    public static native void remoteMove(String pc, float dx, float dy, boolean scroll);

    /** A key, a button, text, a command or a player's button for a PC, as the link writes it. */
    public static native void remote(String pc, String json);

    /** The PC's name, commands and player as JSON; null once it is away or takes no input from here. */
    public static native String remoteState(String pc);

    // A PC's screen, opened from here. One at a time.

    /** Opens the screen of a linked PC with this name there, or its main one when that is empty. */
    public static native void deskOpen(String pc, String screen);

    /** Returns once nothing draws any more. */
    public static native void deskClose();

    /** Where to draw it. Null takes that away, and returns once nothing uses it. */
    public static native void deskSurface(android.view.Surface surface);

    /** Puts the PC's pointer on this part of its screen: 0 to 1 from its left and from its top. */
    public static native void deskPoint(float x, float y);

    /** Moves the PC's pointer by this many pixels relative to where it is now. */
    public static native void deskMove(float dx, float dy);

    public static native void deskScroll(float dx, float dy);

    /** A key, a button or text for the PC, as the link writes it. */
    public static native void deskDo(String json);

    /** Shows another of the PC's screens. */
    public static native void deskShow(String screen);

    /** How it goes, as JSON: see `State` in `desk/android.rs`. Null when none is open. */
    public static native String deskState();

    /** An app-owned private code cannot be sent even through an external ACTION_SEND intent. */
    static final int PRIVATE_SIGN_IN_NOT_SHARED = -2;

    /** Text the person sends on purpose; centralized guard before any native forwarding. */
    static int textShared(Context source, String text, boolean sensitive) {
        if (PhoneLink.privateSignInText(source, text, false)) return PRIVATE_SIGN_IN_NOT_SHARED;
        return textSharedRaw(text, sensitive);
    }

    private static native int textSharedRaw(String text, boolean sensitive);

    /** The same for a picture's file. It doesn't wait for a PC: at 0 it went nowhere. */
    static native int pictureShared(byte[] picture, boolean sensitive);

    // The widgets and the Quick Settings tile.

    /** What they show, in glance.rs's words, whenever it changed. Called on any thread. */
    static void glance(boolean live, int viewers, boolean active, String title, String detail, String sharing, int sound, String soundDetail) {
        Glance.set(new Glance(live, viewers, active, title, detail, sharing, sound, soundDetail));
        main.post(() -> {
            Widgets.refresh(context);
            ShareTile.refresh();
            TapActivity.refresh();
        });
    }

    /** Asks Android to add the tile or a widget, by its number in Shortcut (ui/mod.rs). */
    static void addShortcut(int shortcut) {
        main.post(() -> {
            if (shortcut == 0) {
                ShareTile.add(context);
            } else if (!Widgets.add(context, shortcut)) {
                Toast.makeText(context, R.string.widget_add_yourself, Toast.LENGTH_LONG).show();
            }
        });
    }
}
