package dev.lumen.screencast;

import android.app.NotificationManager;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.Ringtone;
import android.media.RingtoneManager;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.util.Log;

/** What linking needs from Android besides notifications: battery and Do Not Disturb, the clipboard, ringing, and being found on the network. */
final class PhoneLink {

    private static final String TAG = "LumenLink";
    private static final String SERVICE_TYPE = "_lumen._tcp";
    private static final int MAX_NAME_LENGTH = 40;
    private static final long RING_FOR_MS = 30_000;

    private static Context context;
    private static final Handler main = new Handler(Looper.getMainLooper());
    private static Ringtone ringtone;
    private static int volumeBefore = -1;
    private static NsdManager.RegistrationListener registration;

    private PhoneLink() {
    }

    static void init(Context appContext) {
        context = appContext;
        BroadcastReceiver receiver = new BroadcastReceiver() {
            @Override
            public void onReceive(Context ignored, Intent intent) {
                reportStatus();
            }
        };
        IntentFilter filter = new IntentFilter(Intent.ACTION_BATTERY_CHANGED);
        filter.addAction(NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED);
        filter.addAction(Intent.ACTION_POWER_CONNECTED);
        filter.addAction(Intent.ACTION_POWER_DISCONNECTED);
        context.registerReceiver(receiver, filter);
    }

    private static void reportStatus() {
        BatteryManager battery = context.getSystemService(BatteryManager.class);
        int level = battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
        boolean charging = battery.isCharging();
        int filter = context.getSystemService(NotificationManager.class).getCurrentInterruptionFilter();
        boolean dnd = filter != NotificationManager.INTERRUPTION_FILTER_ALL && filter != NotificationManager.INTERRUPTION_FILTER_UNKNOWN;
        Bridge.status(level, charging, dnd);
    }

    /** Puts a PC's copied text on the clipboard; marked sensitive, Android keeps it out of previews. */
    static void setClip(String text, boolean sensitive) {
        main.post(() -> {
            ClipData clip = ClipData.newPlainText("Lumen", text);
            if (sensitive && Build.VERSION.SDK_INT >= 33) {
                PersistableBundle extras = new PersistableBundle();
                extras.putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true);
                clip.getDescription().setExtras(extras);
            }
            context.getSystemService(ClipboardManager.class).setPrimaryClip(clip);
        });
    }

    /** Sends the clipboard's text to linked PCs. Android lets an app read it only while it is on screen. */
    static void readClip() {
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        if (!clipboard.hasPrimaryClip()) return;
        ClipData clip = clipboard.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return;
        CharSequence text = clip.getItemAt(0).coerceToText(context);
        if (text == null || text.length() == 0) return;
        boolean sensitive = false;
        if (Build.VERSION.SDK_INT >= 33 && clip.getDescription().getExtras() != null) {
            sensitive = clip.getDescription().getExtras().getBoolean(ClipDescription.EXTRA_IS_SENSITIVE, false);
        }
        Bridge.clipCopied(text.toString(), sensitive);
    }

    /** Rings at full alarm volume, to find the phone, for 30 seconds or until stopped. */
    static void ring(boolean on) {
        main.post(() -> {
            stopRinging();
            if (!on) return;
            AudioManager audio = context.getSystemService(AudioManager.class);
            volumeBefore = audio.getStreamVolume(AudioManager.STREAM_ALARM);
            audio.setStreamVolume(AudioManager.STREAM_ALARM, audio.getStreamMaxVolume(AudioManager.STREAM_ALARM), 0);
            ringtone = RingtoneManager.getRingtone(context, RingtoneManager.getActualDefaultRingtoneUri(context, RingtoneManager.TYPE_RINGTONE));
            if (ringtone == null) ringtone = RingtoneManager.getRingtone(context, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM));
            if (ringtone == null) return;
            ringtone.setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build());
            if (Build.VERSION.SDK_INT >= 28) ringtone.setLooping(true);
            ringtone.play();
            main.postDelayed(PhoneLink::stopRinging, RING_FOR_MS);
        });
    }

    static void stopRinging() {
        main.removeCallbacksAndMessages(null);
        if (ringtone != null) {
            ringtone.stop();
            ringtone = null;
        }
        if (volumeBefore >= 0) {
            context.getSystemService(AudioManager.class).setStreamVolume(AudioManager.STREAM_ALARM, volumeBefore, 0);
            volumeBefore = -1;
        }
    }

    /** Announces Lumen on the local network, as "_lumen._tcp" with the phone's id. */
    static void announce(int port, String name, String id) {
        main.post(() -> {
            NsdManager manager = context.getSystemService(NsdManager.class);
            if (registration != null) {
                try {
                    manager.unregisterService(registration);
                } catch (IllegalArgumentException ignored) {
                    // Never registered.
                }
            }
            NsdServiceInfo info = new NsdServiceInfo();
            info.setServiceName(name.length() > MAX_NAME_LENGTH ? name.substring(0, MAX_NAME_LENGTH) : name);
            info.setServiceType(SERVICE_TYPE);
            info.setPort(port);
            info.setAttribute("v", "1");
            info.setAttribute("id", id);
            registration = new NsdManager.RegistrationListener() {
                @Override public void onServiceRegistered(NsdServiceInfo registered) {
                    Log.i(TAG, "Announced as \"" + registered.getServiceName() + "\" on port " + port);
                }
                @Override public void onRegistrationFailed(NsdServiceInfo failed, int error) {
                    Log.w(TAG, "Not announced: " + error);
                }
                @Override public void onServiceUnregistered(NsdServiceInfo gone) { }
                @Override public void onUnregistrationFailed(NsdServiceInfo gone, int error) { }
            };
            manager.registerService(info, NsdManager.PROTOCOL_DNS_SD, registration);
        });
    }
}
