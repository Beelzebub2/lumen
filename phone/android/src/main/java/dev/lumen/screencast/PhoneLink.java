package dev.lumen.screencast;

import android.app.NotificationManager;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.Ringtone;
import android.media.RingtoneManager;
import android.net.ConnectivityManager;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.os.SystemClock;
import android.util.Log;
import android.widget.Toast;

/** What linking needs from Android besides notifications: battery and Do Not Disturb, the clipboard, ringing, and being found on the network. */
public final class PhoneLink {

    private static final String TAG = "LumenLink";
    private static final String SERVICE_TYPE = "_lumen._tcp";
    private static final int MAX_NAME_LENGTH = 40;
    private static final long RING_FOR_MS = 30_000;
    private static final String CLIP_LABEL = "Lumen";
    /** ClipDescription.EXTRA_IS_SENSITIVE. Android itself knows it since 13, but password managers set it before too. */
    private static final String SENSITIVE = "android.content.extra.IS_SENSITIVE";

    private static Context context;
    private static final Handler main = new Handler(Looper.getMainLooper());
    /** Apart from `main`, which stopping the ringing empties. */
    private static final Handler clips = new Handler(Looper.getMainLooper());
    private static final Runnable stopRingTask = PhoneLink::stopRinging;
    private static final Runnable reannounceTask = PhoneLink::registerAnnouncement;
    private static final Runnable retryAnnounceTask = PhoneLink::registerAnnouncement;
    /** When what was copied last was copied: Android stamps every copy, even of the same text. */
    private static volatile long lastCopy;
    private static volatile long clipSetAt;
    private static Ringtone ringtone;
    private static int volumeBefore = -1;
    private static NsdManager.RegistrationListener registration;
    private static boolean unregistering;
    private static boolean announceActive;
    private static int announcePort;
    private static String announceName;
    private static String announceId;
    private static boolean announceRetried;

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
        watchNetworks();
    }

    private static void watchNetworks() {
        ConnectivityManager connectivity = context.getSystemService(ConnectivityManager.class);
        if (connectivity == null) return;
        ConnectivityManager.NetworkCallback callback = new ConnectivityManager.NetworkCallback() {
            @Override public void onAvailable(Network network) {
                onNetworkChanged();
            }
            @Override public void onLinkPropertiesChanged(Network network, LinkProperties properties) {
                onNetworkChanged();
            }
            @Override public void onLost(Network network) {
                onNetworkChanged();
            }
        };
        try {
            NetworkRequest request = new NetworkRequest.Builder()
                .addTransportType(NetworkCapabilities.TRANSPORT_WIFI)
                .addTransportType(NetworkCapabilities.TRANSPORT_ETHERNET)
                .build();
            connectivity.registerNetworkCallback(request, callback);
        } catch (RuntimeException e) {
            try {
                connectivity.registerDefaultNetworkCallback(callback);
            } catch (RuntimeException ignored) {
                Log.w(TAG, "Could not watch network changes", ignored);
            }
        }
    }

    private static void onNetworkChanged() {
        Bridge.networkChanged();
        main.post(() -> {
            if (!announceActive) return;
            main.removeCallbacks(reannounceTask);
            main.postDelayed(reannounceTask, 300);
        });
    }

    static void reportStatus() {
        BatteryManager battery = context.getSystemService(BatteryManager.class);
        int level = battery.getIntProperty(BatteryManager.BATTERY_PROPERTY_CAPACITY);
        boolean charging = battery.isCharging();
        int filter = context.getSystemService(NotificationManager.class).getCurrentInterruptionFilter();
        boolean dnd = filter != NotificationManager.INTERRUPTION_FILTER_ALL && filter != NotificationManager.INTERRUPTION_FILTER_UNKNOWN;
        Bridge.status(level, charging, dnd);
    }

    /** Puts text on the clipboard, from the PC called `pc` unless that is null. */
    static void setClip(String text, boolean sensitive, String pc) {
        clips.post(() -> putClip(ClipData.newPlainText(CLIP_LABEL, text), sensitive, pc));
    }

    /** Puts a PC's copied picture on the clipboard: the bytes of a PNG or JPEG file. */
    static void setPicture(byte[] file, boolean sensitive, String pc) {
        Uri address = ClipPictures.keep(context, file);
        if (address == null) return;
        clips.post(() -> putClip(ClipData.newUri(context.getContentResolver(), CLIP_LABEL, address), sensitive, pc));
    }

    private static void putClip(ClipData clip, boolean sensitive, String pc) {
        PersistableBundle extras = new PersistableBundle();
        // Android keeps sensitive copies out of previews.
        if (sensitive) extras.putBoolean(SENSITIVE, true);
        if (pc != null && Build.VERSION.SDK_INT >= 34) extras.putBoolean(ClipDescription.EXTRA_IS_REMOTE_DEVICE, true);
        if (!extras.isEmpty()) clip.getDescription().setExtras(extras);
        clipSetAt = SystemClock.uptimeMillis();
        context.getSystemService(ClipboardManager.class).setPrimaryClip(clip);
        if (pc != null && !showsCopies()) say(context.getString(R.string.clip_from_pc, pc));
    }

    /** When Lumen last put something on the clipboard itself, on the clock of SystemClock.uptimeMillis(). */
    public static long clipSetAt() {
        return clipSetAt;
    }

    /** Whether Android shows a preview of every copy by itself. Samsung's phones leave it out. */
    private static boolean showsCopies() {
        return Build.VERSION.SDK_INT >= 33 && !"samsung".equalsIgnoreCase(Build.MANUFACTURER);
    }

    /**
     * Sends what was copied last to linked PCs, unless they have it. Android lets an app read the clipboard only
     * while one of its windows has the focus: Lumen's own, or the one CopyWatch opens for a moment. Android 12 and
     * later then says "Lumen pasted from your clipboard"; before that, Lumen says where the copy went. Call it on the
     * main thread.
     */
    public static void readClip() {
        int wanted = Bridge.clipWanted();
        if (wanted == 0) return;
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        ClipDescription about = clipboard.getPrimaryClipDescription();
        if (about == null || about.getTimestamp() == lastCopy) return;
        long copy = about.getTimestamp();
        lastCopy = copy;
        boolean sensitive = about.getExtras() != null && about.getExtras().getBoolean(SENSITIVE, false);
        // Passwords that stay here are not even read.
        if (sensitive && wanted == 1) return;
        ClipData clip = clipboard.getPrimaryClip();
        if (clip == null || clip.getItemCount() == 0) return;
        ClipData.Item item = clip.getItemAt(0);
        Uri address = item.getUri();
        boolean file = address != null && ContentResolver.SCHEME_CONTENT.equals(address.getScheme());
        if (file && about.hasMimeType("image/*")) {
            // A PC's own picture does not go back.
            if (ClipPictures.authority(context).equals(address.getAuthority())) return;
            new Thread(() -> {
                byte[] picture = ClipPictures.read(context, address);
                // Something else may have been copied in the meantime.
                if (picture != null && lastCopy == copy) sentTo(Bridge.clipCopied(null, picture, sensitive));
            }, "lumen-picture").start();
            return;
        }
        CharSequence text = file ? item.getText() : item.coerceToText(context);
        if (text != null && text.length() > 0) sentTo(Bridge.clipCopied(text.toString(), null, sensitive));
    }

    private static void sentTo(String pcs) {
        if (pcs != null && Build.VERSION.SDK_INT < 31) clips.post(() -> say(context.getString(R.string.clip_to_pc, pcs)));
    }

    /** A short message at the bottom of the screen. */
    private static void say(String message) {
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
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
            main.postDelayed(stopRingTask, RING_FOR_MS);
        });
    }

    static void stopRinging() {
        main.removeCallbacks(stopRingTask);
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
            announceActive = true;
            announcePort = port;
            announceName = name;
            announceId = id;
            announceRetried = false;
            main.removeCallbacks(reannounceTask);
            main.removeCallbacks(retryAnnounceTask);
            registerAnnouncement();
        });
    }

    static void unannounce() {
        main.post(() -> {
            announceActive = false;
            main.removeCallbacks(reannounceTask);
            main.removeCallbacks(retryAnnounceTask);
            unregisterCurrent();
        });
    }

    private static void unregisterCurrent() {
        NsdManager.RegistrationListener current = registration;
        if (current == null || unregistering) return;
        NsdManager manager = context.getSystemService(NsdManager.class);
        if (manager == null) {
            registration = null;
            return;
        }
        unregistering = true;
        try {
            manager.unregisterService(current);
        } catch (IllegalArgumentException ignored) {
            registration = null;
            unregistering = false;
        }
    }

    private static void registerAnnouncement() {
        if (!announceActive || announceName == null || announceId == null) return;
        if (registration != null) {
            unregisterCurrent();
            if (unregistering) {
                // Wait briefly in case onServiceUnregistered is delayed by Android's NSD daemon.
                main.removeCallbacks(reannounceTask);
                main.postDelayed(reannounceTask, 250);
                return;
            }
        }
        NsdManager manager = context.getSystemService(NsdManager.class);
        if (manager == null) return;
        int port = announcePort;
        String name = announceName;
        String id = announceId;
        NsdServiceInfo info = new NsdServiceInfo();
        info.setServiceName(name.length() > MAX_NAME_LENGTH ? name.substring(0, MAX_NAME_LENGTH) : name);
        info.setServiceType(SERVICE_TYPE);
        info.setPort(port);
        info.setAttribute("v", "1");
        info.setAttribute("id", id);
        NsdManager.RegistrationListener listener = new NsdManager.RegistrationListener() {
            @Override public void onServiceRegistered(NsdServiceInfo registered) {
                main.post(() -> main.removeCallbacks(reannounceTask));
                announceRetried = false;
                Log.i(TAG, "Announced as \"" + registered.getServiceName() + "\" on port " + port);
            }
            @Override public void onRegistrationFailed(NsdServiceInfo failed, int error) {
                Log.w(TAG, "Not announced: " + error);
                main.post(() -> {
                    if (registration == this) registration = null;
                    if (announceActive && !announceRetried) {
                        announceRetried = true;
                        main.removeCallbacks(retryAnnounceTask);
                        main.postDelayed(retryAnnounceTask, 2_000);
                    }
                });
            }
            @Override public void onServiceUnregistered(NsdServiceInfo gone) {
                main.post(() -> {
                    if (registration == this) {
                        registration = null;
                        unregistering = false;
                    }
                    main.removeCallbacks(reannounceTask);
                    if (announceActive) {
                        main.post(reannounceTask);
                    }
                });
            }
            @Override public void onUnregistrationFailed(NsdServiceInfo gone, int error) {
                main.post(() -> {
                    if (registration == this) {
                        registration = null;
                        unregistering = false;
                    }
                });
            }
        };
        registration = listener;
        try {
            manager.registerService(info, NsdManager.PROTOCOL_DNS_SD, listener);
        } catch (RuntimeException e) {
            registration = null;
            Log.w(TAG, "Could not register NSD service", e);
        }
    }
}
