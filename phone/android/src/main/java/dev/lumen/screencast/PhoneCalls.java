package dev.lumen.screencast;

import android.annotation.SuppressLint;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioManager;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.telecom.TelecomManager;
import android.telephony.TelephonyManager;
import android.util.Log;

/** Calls, for linked PCs: who calls, and answering, declining, silencing and starting them. The talking stays here. */
final class PhoneCalls {

    private static final String TAG = "LumenCalls";
    private static final int IDLE = 0;
    private static final int RINGING = 1;
    private static final int ACTIVE = 2;

    private static final Handler main = new Handler(Looper.getMainLooper());
    /** The app that shows the phone's own calls, while PCs hear of them from here; null otherwise. */
    private static volatile String dialer;
    // Main thread only.
    private static BroadcastReceiver receiver;
    private static String number = "";
    private static boolean silenced;

    private PhoneCalls() {
    }

    static void watch(Context context, boolean on) {
        main.post(() -> {
            boolean wanted = on && PhoneFiles.allowed(context, "calls");
            if (wanted == (receiver != null)) return;
            if (!wanted) {
                context.unregisterReceiver(receiver);
                receiver = null;
                dialer = null;
                ended(context);
                return;
            }
            receiver = new BroadcastReceiver() {
                @Override
                public void onReceive(Context ignored, Intent intent) {
                    changed(context, intent);
                }
            };
            // Only the system can send this one.
            context.registerReceiver(receiver, new IntentFilter(TelephonyManager.ACTION_PHONE_STATE_CHANGED));
            String app = context.getSystemService(TelecomManager.class).getDefaultDialerPackage();
            dialer = app == null ? "" : app;
        });
    }

    /** Whether PCs hear of this app's calls from here, so its notifications about them would only say it again. */
    static boolean tells(String app) {
        String calls = dialer;
        // Samsung and others show a call with an app of its own, next to the one that dials.
        return calls != null && (app.equals(calls) || app.endsWith(".incallui"));
    }

    @SuppressWarnings("deprecation")
    private static void changed(Context context, Intent intent) {
        String state = intent.getStringExtra(TelephonyManager.EXTRA_STATE);
        // Android sends this twice: once without the number, and once with it for apps that may read the call log.
        String caller = intent.getStringExtra(TelephonyManager.EXTRA_INCOMING_NUMBER);
        if (caller != null && !caller.isEmpty()) number = caller;
        if (TelephonyManager.EXTRA_STATE_RINGING.equals(state)) {
            Bridge.callChanged(RINGING, number, PhoneTexts.name(context, number));
        } else if (TelephonyManager.EXTRA_STATE_OFFHOOK.equals(state)) {
            unsilence(context);
            Bridge.callChanged(ACTIVE, number, PhoneTexts.name(context, number));
        } else if (TelephonyManager.EXTRA_STATE_IDLE.equals(state)) {
            ended(context);
        }
    }

    private static void ended(Context context) {
        number = "";
        unsilence(context);
        Bridge.callChanged(IDLE, "", "");
    }

    @SuppressLint("MissingPermission")
    @SuppressWarnings("deprecation")
    static void act(Context context, String action) {
        main.post(() -> {
            TelecomManager telecom = context.getSystemService(TelecomManager.class);
            try {
                switch (action) {
                    case "answer":
                        telecom.acceptRingingCall();
                        break;
                    case "end":
                        telecom.endCall();
                        break;
                    case "silence":
                        silence(context);
                        break;
                    default:
                }
            } catch (RuntimeException e) {
                Log.w(TAG, "Android didn't let PhoneDeskSync " + action + " the call", e);
            }
        });
    }

    /** Mutes the ringing until this call is over. The next one rings again. */
    private static void silence(Context context) {
        if (silenced) return;
        AudioManager audio = context.getSystemService(AudioManager.class);
        audio.adjustStreamVolume(AudioManager.STREAM_RING, AudioManager.ADJUST_MUTE, 0);
        silenced = true;
    }

    private static void unsilence(Context context) {
        if (!silenced) return;
        silenced = false;
        try {
            context.getSystemService(AudioManager.class).adjustStreamVolume(AudioManager.STREAM_RING, AudioManager.ADJUST_UNMUTE, 0);
        } catch (RuntimeException e) {
            Log.w(TAG, "The ringing stays off", e);
        }
    }

    @SuppressLint("MissingPermission")
    static void dial(Context context, String to) {
        main.post(() -> {
            if (!PhoneFiles.has(context, android.Manifest.permission.CALL_PHONE)) return;
            try {
                context.getSystemService(TelecomManager.class).placeCall(Uri.fromParts("tel", to, null), null);
                number = to;
            } catch (RuntimeException e) {
                Log.w(TAG, "Not called", e);
            }
        });
    }
}
