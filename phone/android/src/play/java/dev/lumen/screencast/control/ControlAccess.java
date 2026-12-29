package dev.lumen.screencast.control;

import android.app.AlertDialog;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Handler;
import android.os.Looper;
import android.provider.Settings;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.LumenActivity;
import dev.lumen.screencast.R;

/** The Play distribution requires an independent informed opt-in before Android can run remote control. */
public final class ControlAccess {
    public static final String SHOW = "dev.lumen.screencast.SHOW_ACCESS";
    public static final long SETTLE_MS = 0;
    private static final Handler main = new Handler(Looper.getMainLooper());
    private static Context context;
    private static AlertDialog disclosure;

    private ControlAccess() {}

    public static void init(Context appContext) {
        context = appContext.getApplicationContext();
        look();
    }

    private static SharedPreferences prefs() {
        return context.getSharedPreferences(PlayControlConsent.PREFERENCES, Context.MODE_PRIVATE);
    }

    private static PlayControlConsent consent() {
        SharedPreferences saved = prefs();
        return PlayControlConsent.from(saved.getBoolean(PlayControlConsent.CONSENT, false),
            saved.getBoolean(PlayControlConsent.STARTED_KEY, false));
    }

    private static SharedPreferences.Editor save(PlayControlConsent state) {
        SharedPreferences.Editor edit = prefs().edit();
        if (state.mayConnect()) {
            return edit.putBoolean(PlayControlConsent.CONSENT, true).putBoolean(PlayControlConsent.STARTED_KEY, state.started());
        }
        return edit.remove(PlayControlConsent.CONSENT).remove(PlayControlConsent.STARTED_KEY);
    }

    private static boolean switchIsOn() {
        String list = Settings.Secure.getString(context.getContentResolver(), Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
        return EnabledServices.has(list, context.getPackageName(), ControlService.class.getName());
    }

    /** Also used if the user goes straight to Android's settings rather than our setup page. */
    static boolean mayConnect() {
        return context != null && consent().mayConnect();
    }

    public static boolean turnsItselfOn() { return false; }

    public static void look() {
        if (context == null || ControlService.isRunning()) return;
        PlayControlConsent before = consent();
        // Preserve a newly accepted grant until Android has actually started the service.
        PlayControlConsent after = before.started() ? before.observeDisabledSwitch(switchIsOn()) : before;
        if (!before.equals(after)) save(after).apply();
        Bridge.controlAccess(0, false);
    }

    static void started() {
        save(consent().serviceStarted()).apply();
        Bridge.controlAccess(0, false);
    }

    static void stopped() {
        // Unbinding revokes our local grant too; enabling again must go through the disclosure.
        clearConsent();
        look();
    }

    private static void clearConsent() {
        save(consent().revoke()).apply();
    }

    /** Only the foreground app can offer consent. No automated settings changes or background launch. */
    public static void turnOn() {
        main.post(() -> {
            LumenActivity activity = LumenActivity.foreground();
            boolean foreground = activity != null && !activity.isFinishing() && !activity.isDestroyed();
            if (!PlayControlConsent.canOffer(foreground, ControlService.isRunning(), disclosure != null && disclosure.isShowing())) return;
            disclosure = new AlertDialog.Builder(activity)
                .setTitle(R.string.play_control_disclosure_title)
                .setMessage(R.string.play_control_disclosure)
                .setNegativeButton(R.string.play_control_decline, (dialog, which) -> clearConsent())
                .setPositiveButton(R.string.play_control_agree, (dialog, which) -> {
                    if (save(consent().agree()).commit()) {
                        Bridge.openAccessibility(0);
                    }
                })
                .setOnDismissListener(dialog -> disclosure = null)
                .show();
        });
    }
}
