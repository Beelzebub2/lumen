package dev.lumen.screencast.control;

import android.Manifest;
import android.annotation.SuppressLint;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.PackageManager;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.LumenActivity;
import dev.lumen.screencast.R;

/**
 * Android's switch for Lumen's accessibility service. Android starts the service again after an update, but some phones
 * turn the switch off, and some leave it on without starting the service. This tells either from the person's own no,
 * and gets the service back: by itself when the person gave Lumen WRITE_SECURE_SETTINGS (only a PC with adb can),
 * otherwise by saying so and leading to the switch.
 *
 * Everything runs on the main thread.
 */
public final class ControlAccess {

    /** Opens the page about the switch, in LumenActivity. */
    public static final String SHOW = "dev.lumen.screencast.SHOW_ACCESS";

    /** How long Android gets to start the service before Lumen takes it for lost: a slow phone takes a while after an update. */
    public static final long SETTLE_MS = 8_000;

    private static final String TAG = "LumenControl";
    private static final String CHANNEL = "access";
    private static final String NOTIFICATION = "access";

    // Why the service doesn't run; control.rs knows the numbers.
    private static final int OFF = 0;
    /** It ran until something other than the person turned it off. */
    private static final int LOST = 1;
    /** Its switch is on, but Android doesn't run it. */
    private static final int STUCK = 2;

    // What is remembered: that it ran and the person hasn't turned it off since, and in which install of Lumen.
    private static final String RAN = "ran";
    private static final String INSTALL = "install";

    /** Android has to see the switch off before it is on again. */
    private static final long OFF_AND_ON_MS = 700;
    /** Coming back from Android's settings later than this, the person has moved on. */
    private static final long GUIDE_MS = 10 * 60_000;

    private static final Handler main = new Handler(Looper.getMainLooper());
    private static final Runnable settle = ControlAccess::settle;
    /** The application's, which lives as long as the process. */
    @SuppressLint("StaticFieldLeak")
    private static Context context;
    private static int state = OFF;
    /** When Lumen last sent the person to the switch; 0 when they are back. */
    private static long guidedAt;
    /** The person came back from the switch and it is still off. */
    private static boolean tried;
    /** Lumen turned the switch on itself, and waits for the service. */
    private static boolean switching;
    /** That didn't help, so the person has to. */
    private static boolean refused;

    private ControlAccess() {
    }

    /** Lumen's process started: perhaps for an update. */
    public static void init(Context appContext) {
        context = appContext;
        look();
    }

    /** Lumen came to the front, perhaps from Android's settings. */
    public static void look() {
        if (ControlService.isRunning()) return;
        if (guidedAt != 0) tried = true;
        guidedAt = 0;
        boolean on = isOn();
        if (!on) tell(ran() ? LOST : OFF);
        else tell(state == STUCK ? STUCK : OFF);
        main.removeCallbacks(settle);
        main.postDelayed(settle, SETTLE_MS);
    }

    /** Android has had time to start the service. */
    private static void settle() {
        if (ControlService.isRunning()) return;
        if (switching) {
            switching = false;
            refused = true;
        }
        tell(isOn() ? STUCK : ran() ? LOST : OFF);
        if (state == OFF || prefs().getLong(INSTALL, 0) == install()) return;
        // It ran before the update that brought this install, and not since.
        Log.i(TAG, "The update " + (state == STUCK ? "left control on but not running" : "turned control off"));
        if (turnsItselfOn()) {
            switchOn();
            return;
        }
        prefs().edit().putLong(INSTALL, install()).apply();
        if (Bridge.usesControl()) say();
    }

    static void started() {
        main.removeCallbacks(settle);
        prefs().edit().putBoolean(RAN, true).putLong(INSTALL, install()).apply();
        context.getSystemService(NotificationManager.class).cancel(NOTIFICATION, 0);
        boolean guided = guidedAt != 0 && SystemClock.elapsedRealtime() - guidedAt < GUIDE_MS;
        guidedAt = 0;
        tried = switching = refused = false;
        state = OFF;
        if (!guided) return;
        try {
            // Android lets an app with an accessibility service open its window from the background.
            context.startActivity(showing());
        } catch (RuntimeException e) {
            Log.i(TAG, "PhoneDeskSync stays in the background", e);
        }
    }

    /** The service ended while Lumen runs on: Android ends the whole process for an update or a force stop. */
    static void stopped() {
        if (!switching && !isOn()) prefs().edit().putBoolean(RAN, false).apply();
        look();
    }

    /** The GitHub distribution retains its existing Android-permission flow. */
    static boolean mayConnect() { return true; }

    /** Whether Lumen can turn the service on without the person going to Android's settings. */
    public static boolean turnsItselfOn() {
        return !refused && context.checkSelfPermission(Manifest.permission.WRITE_SECURE_SETTINGS) == PackageManager.PERMISSION_GRANTED;
    }

    /** The person asked for it: turns the service on, or leads them to its switch. */
    public static void turnOn() {
        main.post(() -> {
            if (ControlService.isRunning()) return;
            if (turnsItselfOn()) {
                switchOn();
                return;
            }
            guidedAt = SystemClock.elapsedRealtime();
            Bridge.openAccessibility(state == STUCK ? R.string.access_hint_again : Bridge.isSamsung() ? R.string.access_hint_samsung : R.string.access_hint);
        });
    }

    /** Does what the switch in Android's settings does. */
    private static void switchOn() {
        if (switching) return;
        switching = true;
        if (isOn()) {
            write(EnabledServices.without(list(), app(), service()));
            main.postDelayed(ControlAccess::writeOn, OFF_AND_ON_MS);
        } else {
            writeOn();
        }
        main.removeCallbacks(settle);
        main.postDelayed(settle, SETTLE_MS);
    }

    private static void writeOn() {
        write(EnabledServices.with(list(), app(), service()));
        Log.i(TAG, "Turned control back on");
    }

    private static void write(String list) {
        ContentResolver resolver = context.getContentResolver();
        try {
            Settings.Secure.putString(resolver, Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES, list);
            if (!list.isEmpty()) Settings.Secure.putInt(resolver, Settings.Secure.ACCESSIBILITY_ENABLED, 1);
        } catch (SecurityException e) {
            // Some phones want more than the permission. The person turns it on, then.
            Log.w(TAG, "Android refused to change its accessibility switch", e);
        }
    }

    private static void tell(int now) {
        state = now;
        Bridge.controlAccess(now, tried);
    }

    private static void say() {
        NotificationManager manager = context.getSystemService(NotificationManager.class);
        NotificationChannel channel = new NotificationChannel(CHANNEL, context.getString(R.string.access_channel_name), NotificationManager.IMPORTANCE_DEFAULT);
        channel.setDescription(context.getString(R.string.access_channel_description));
        manager.createNotificationChannel(channel);
        PendingIntent open = PendingIntent.getActivity(context, 0, showing(), PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        manager.notify(NOTIFICATION, 0, new Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(context.getString(R.string.access_title))
            .setContentText(context.getString(R.string.access_text))
            .setContentIntent(open)
            .setAutoCancel(true)
            .build());
    }

    private static Intent showing() {
        return new Intent(context, LumenActivity.class).setAction(SHOW)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
    }

    private static boolean isOn() {
        return EnabledServices.has(list(), app(), service());
    }

    private static String list() {
        return Settings.Secure.getString(context.getContentResolver(), Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
    }

    private static String app() {
        return context.getPackageName();
    }

    private static String service() {
        return ControlService.class.getName();
    }

    private static boolean ran() {
        return prefs().getBoolean(RAN, false);
    }

    /** When this copy of Lumen was installed: another time after each update. */
    private static long install() {
        try {
            return context.getPackageManager().getPackageInfo(app(), 0).lastUpdateTime;
        } catch (PackageManager.NameNotFoundException e) {
            return 0;
        }
    }

    private static SharedPreferences prefs() {
        return context.getSharedPreferences("access", Context.MODE_PRIVATE);
    }
}
