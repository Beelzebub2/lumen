package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipDescription;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.SharedPreferences;
import android.media.AudioAttributes;
import android.media.AudioManager;
import android.media.Ringtone;
import android.media.RingtoneManager;
import android.net.ConnectivityManager;
import android.net.LinkAddress;
import android.net.LinkProperties;
import android.net.Network;
import android.net.NetworkCapabilities;
import android.net.NetworkRequest;
import android.net.nsd.NsdManager;
import android.net.nsd.NsdServiceInfo;
import android.net.Uri;
import android.os.BatteryManager;
import android.os.Build;
import android.os.Environment;
import android.os.Handler;
import android.os.Looper;
import android.os.PersistableBundle;
import android.os.StatFs;
import android.os.SystemClock;
import android.util.Log;
import android.widget.Toast;
import java.net.InetAddress;
import java.util.HashMap;
import java.util.HashSet;
import java.util.Map;
import java.util.Objects;
import java.util.Set;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.ThreadLocalRandom;
import java.util.concurrent.atomic.AtomicLong;

/** What linking needs from Android besides notifications: battery and Do Not Disturb, the clipboard, ringing, and being found on the network. */
public final class PhoneLink {

    public static final int CLIP_UNCHANGED = 0;
    public static final int CLIP_SENT = 1;
    public static final int CLIP_RETRY = 2;

    private static final String TAG = "LumenLink";
    private static final String SERVICE_TYPE = "_lumen._tcp";
    private static final int MAX_NAME_LENGTH = 40;
    private static final long RING_FOR_MS = 30_000;
    private static final long OWN_CLIP_LISTENER_GUARD_MS = 200;
    private static final String CLIP_LABEL = "PhoneDeskSync";
    /** ClipDescription.EXTRA_IS_SENSITIVE. Android itself knows it since 13, but password managers set it before too. */
    private static final String SENSITIVE = "android.content.extra.IS_SENSITIVE";
    private static final LocalSignInClipboard localSignIn = new LocalSignInClipboard();
    // One-way hashes only, never raw codes, in nonbackup private clipboard state.
    private static final String PRIVATE_SIGN_IN_DIGEST = "privateSignInDigest";
    private static final String PRIVATE_SIGN_IN_HISTORY = "privateSignInHistory";

    private static Context context;
    private static final Handler main = new Handler(Looper.getMainLooper());
    /** Apart from `main`, which stopping the ringing empties. */
    private static final Handler clips = new Handler(Looper.getMainLooper());
    private static final ExecutorService pictureWorker = Executors.newSingleThreadExecutor(task -> {
        Thread thread = new Thread(task, "lumen-picture");
        thread.setDaemon(true);
        return thread;
    });
    private static final Runnable stopRingTask = PhoneLink::stopRingingCurrent;
    private static final Runnable checkRingTask = PhoneLink::checkRinging;
    private static final Runnable reannounceTask = PhoneLink::registerAnnouncement;
    private static final Runnable retryAnnounceTask = PhoneLink::registerAnnouncement;
    /** When what was copied last was copied: Android stamps every copy, even of the same text. */
    private static volatile long lastCopy;
    private static volatile long clipSetAt;
    private static final AtomicLong clipGeneration = new AtomicLong();
    private static volatile long latestCaptureMs;
    private static volatile String sentScreenshot;
    private static final ClipboardManager.OnPrimaryClipChangedListener clipListener = () -> {
        if (SystemClock.uptimeMillis() - clipSetAt >= OWN_CLIP_LISTENER_GUARD_MS) {
            clips.post(() -> readClip(0));
        }
    };
    private static final String RING_CHANNEL = "ring";
    private static final int RING_NOTIFICATION = 9;
    private static Ringtone ringtone;
    private static RingPlayback ringPlayback;
    private static long ringTicket;
    private static boolean stopPending;
    private static int volumeBefore = -1;
    private static int volumeRaisedTo = -1;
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
        lastCopy = clipMemory().getLong("last", 0);
        BroadcastReceiver receiver = new BroadcastReceiver() {
            private int battery;

            @Override
            public void onReceive(Context ignored, Intent intent) {
                if (Intent.ACTION_BATTERY_CHANGED.equals(intent.getAction())) {
                    // Android sends this for every change of the battery's temperature and voltage too.
                    int now = Objects.hash(intent.getIntExtra(BatteryManager.EXTRA_LEVEL, -1), intent.getIntExtra(BatteryManager.EXTRA_STATUS, -1),
                        intent.getIntExtra(BatteryManager.EXTRA_PLUGGED, -1));
                    if (now == battery) return;
                    battery = now;
                }
                reportStatus();
            }
        };
        IntentFilter filter = new IntentFilter(Intent.ACTION_BATTERY_CHANGED);
        filter.addAction(NotificationManager.ACTION_INTERRUPTION_FILTER_CHANGED);
        filter.addAction(Intent.ACTION_POWER_CONNECTED);
        filter.addAction(Intent.ACTION_POWER_DISCONNECTED);
        context.registerReceiver(receiver, filter);
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        if (clipboard != null) {
            try {
                clipboard.addPrimaryClipChangedListener(clipListener);
            } catch (RuntimeException e) {
                Log.w(TAG, "Could not listen for clipboard changes", e);
            }
        }
        watchNetworks();
    }

    private static void watchNetworks() {
        ConnectivityManager connectivity = context.getSystemService(ConnectivityManager.class);
        if (connectivity == null) return;
        try {
            connectivity.registerDefaultNetworkCallback(new ConnectivityManager.NetworkCallback() {
                @Override public void onAvailable(Network network) {
                    Bridge.defaultNetworkChanged();
                }
                @Override public void onLost(Network network) {
                    Bridge.defaultNetworkChanged();
                }
            });
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not watch the way to the internet", e);
        }
        ConnectivityManager.NetworkCallback callback = new ConnectivityManager.NetworkCallback() {
            private final Map<Network, Set<InetAddress>> addresses = new HashMap<>();

            // Android calls this for a new network as well, and also when only a route or a name server changed.
            @Override public void onLinkPropertiesChanged(Network network, LinkProperties properties) {
                Set<InetAddress> now = new HashSet<>();
                for (LinkAddress address : properties.getLinkAddresses()) now.add(address.getAddress());
                if (!now.equals(addresses.put(network, now))) onNetworkChanged();
            }
            @Override public void onLost(Network network) {
                addresses.remove(network);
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
        long used = -1L;
        long total = -1L;
        try {
            StatFs stat = new StatFs(Environment.getExternalStorageDirectory().getPath());
            total = stat.getTotalBytes();
            long avail = stat.getAvailableBytes();
            used = Math.max(0L, total - avail);
        } catch (RuntimeException ignored) {
        }
        Bridge.status(level, charging, dnd, used, total);
    }

    /** Puts text on the clipboard, from the PC called `pc` unless that is null. */
    static void setClip(String text, boolean sensitive, String pc) {
        long gen = clipGeneration.incrementAndGet();
        clips.post(() -> {
            if (clipGeneration.get() != gen) return;
            putClip(ClipData.newPlainText(CLIP_LABEL, text), sensitive, pc);
        });
    }

    /** An app-displayed code stays private even when the platform requires manual typing. */
    static boolean rememberGoogleSignIn(String code) {
        try {
            return context != null && localSignIn.prepare(code, SystemClock.elapsedRealtime(),
                digest -> persistPrivateSignInDigest(digest, false));
        } catch (RuntimeException ignored) {
            return false;
        }
    }

    /** Main-thread only, before opening the fixed official sign-in page. Never falls back to setClip. */
    static boolean copyGoogleSignIn(String code) {
        try {
            if (!LocalSignInClipboard.canCopy(Build.VERSION.SDK_INT, context.getPackageName(), name -> {
                try {
                    context.getPackageManager().getPackageInfo(name, 0);
                    return true;
                } catch (android.content.pm.PackageManager.NameNotFoundException missing) {
                    return false;
                }
            })) return false;
            ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
            if (clipboard == null) return false;
            ClipData clip = ClipData.newPlainText(CLIP_LABEL, code);
            PersistableBundle extras = new PersistableBundle();
            extras.putBoolean(SENSITIVE, true);
            extras.putBoolean(LocalSignInClipboard.MARKER, true);
            clip.getDescription().setExtras(extras);
            if (!localSignIn.prepare(code, SystemClock.elapsedRealtime(), digest -> persistPrivateSignInDigest(digest, true))) return false;
            clipGeneration.incrementAndGet();
            // The marker/hash are installed before Android may notify listeners. Do not ignore
            // unrelated clipboard callbacks for a fixed time window after this private copy.
            clipboard.setPrimaryClip(clip);
            ClipDescription written = clipboard.getPrimaryClipDescription();
            if (!isLocalSignIn(written) || !isSensitive(written)) return false;
            keepLastCopy(written.getTimestamp());
            return true;
        } catch (RuntimeException ignored) {
            // No code, platform exception or clipboard data enters diagnostics.
            return false;
        }
    }

    private static boolean isLocalSignIn(ClipDescription description) {
        try {
            PersistableBundle extras = description == null ? null : description.getExtras();
            return extras != null && extras.getBoolean(LocalSignInClipboard.MARKER, false);
        } catch (RuntimeException ignored) {
            return true;
        }
    }

    private static int bootCount(Context source) {
        try {
            return android.provider.Settings.Global.getInt(source.getContentResolver(),
                android.provider.Settings.Global.BOOT_COUNT, -1);
        } catch (RuntimeException ignored) {
            return -1;
        }
    }

    /** Commit bounded issued-code history before display, and the current digest before clipboard publication. */
    private static boolean persistPrivateSignInDigest(String digest, boolean current) {
        SharedPreferences memory = clipMemory();
        Set<String> previous = memory.getStringSet(PRIVATE_SIGN_IN_HISTORY, java.util.Collections.emptySet());
        Set<String> next = LocalSignInClipboard.addHistory(previous, digest, bootCount(context), SystemClock.elapsedRealtime());
        if (next == null) return false;
        SharedPreferences.Editor change = memory.edit().putStringSet(PRIVATE_SIGN_IN_HISTORY, next);
        if (current) change.putString(PRIVATE_SIGN_IN_DIGEST, digest);
        return change.commit();
    }

    /** If the OS drops our extra, exact digests still block the current and unexpired codes across restart. */
    static boolean privateSignInText(Context source, String text, boolean observedClipboard) {
        synchronized (localSignIn) {
            try {
                if (source == null) return LocalSignInClipboard.valid(text);
                SharedPreferences memory = source.getApplicationContext().getSharedPreferences("clipboard", Context.MODE_PRIVATE);
                String remembered = memory.getString(PRIVATE_SIGN_IN_DIGEST, null);
                Set<String> history = memory.getStringSet(PRIVATE_SIGN_IN_HISTORY, java.util.Collections.emptySet());
                long now = SystemClock.elapsedRealtime();
                int boot = bootCount(source);
                if (localSignIn.blocks(false, text, now, remembered)
                    || LocalSignInClipboard.blocksHistory(history, text, boot, now)) return true;
                Set<String> pruned = LocalSignInClipboard.pruneHistory(history, boot, now);
                if (pruned == null && LocalSignInClipboard.valid(text)) return true;
                // Unrelated external ACTION_SEND never changes suppression state. Only observation of
                // actual different clipboard text retires the current digest, not unexpired history.
                if (observedClipboard && (remembered != null || (pruned != null && !pruned.equals(history)))) {
                    SharedPreferences.Editor change = memory.edit();
                    if (remembered != null) change.remove(PRIVATE_SIGN_IN_DIGEST);
                    if (pruned != null && !pruned.equals(history)) change.putStringSet(PRIVATE_SIGN_IN_HISTORY, pruned);
                    change.apply();
                }
                return false;
            } catch (RuntimeException ignored) {
                // Unreadable private-copy state cannot safely authorize forwarding a possible code.
                return LocalSignInClipboard.valid(text);
            }
        }
    }

    /** Puts a PC's copied picture on the clipboard: the bytes of a PNG or JPEG file. */
    static void setPicture(byte[] file, boolean sensitive, String pc) {
        long gen = clipGeneration.incrementAndGet();
        pictureWorker.execute(() -> {
            if (clipGeneration.get() != gen) return;
            Uri address = ClipPictures.keep(context, file);
            if (address == null || clipGeneration.get() != gen) return;
            clips.post(() -> {
                if (clipGeneration.get() != gen) return;
                putClip(ClipData.newUri(context.getContentResolver(), CLIP_LABEL, address), sensitive, pc);
            });
        });
    }

    private static void putClip(ClipData clip, boolean sensitive, String pc) {
        PersistableBundle extras = new PersistableBundle();
        // Android keeps sensitive copies out of previews.
        if (sensitive) extras.putBoolean(SENSITIVE, true);
        if (pc != null && Build.VERSION.SDK_INT >= 34) extras.putBoolean(ClipDescription.EXTRA_IS_REMOTE_DEVICE, true);
        if (!extras.isEmpty()) clip.getDescription().setExtras(extras);
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        if (clipboard == null) return;
        clipSetAt = SystemClock.uptimeMillis();
        try {
            clipboard.setPrimaryClip(clip);
            ClipDescription written = clipboard.getPrimaryClipDescription();
            if (written != null) keepLastCopy(written.getTimestamp());
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not update clipboard", e);
            return;
        }
        if (pc != null && !showsCopies()) {
            try {
                say(context.getString(R.string.clip_from_pc, pc));
            } catch (RuntimeException e) {
                Log.w(TAG, "Could not show clipboard toast", e);
            }
        }
    }

    /** When Lumen last put something on the clipboard itself, on the clock of SystemClock.uptimeMillis(). */
    public static long clipSetAt() {
        return clipSetAt;
    }

    /** When what was sent last was copied, on the clock of System.currentTimeMillis(). */
    public static long lastCopy() {
        return lastCopy;
    }

    /** The PCs have what was copied at `copy`. Android can end Lumen at any time, and it must not send this again then. */
    private static void keepLastCopy(long copy) {
        lastCopy = copy;
        clipMemory().edit().putLong("last", copy).apply();
    }

    private static SharedPreferences clipMemory() {
        return context.getSharedPreferences("clipboard", Context.MODE_PRIVATE);
    }

    /** Whether Android shows a preview of every copy by itself. Samsung's phones leave it out. */
    private static boolean showsCopies() {
        return Build.VERSION.SDK_INT >= 33 && !"samsung".equalsIgnoreCase(Build.MANUFACTURER);
    }

    private static boolean isImageUri(ClipDescription about, Uri address) {
        if (about.hasMimeType("image/*")) return true;
        try {
            String type = context.getContentResolver().getType(address);
            return type != null && type.startsWith("image/");
        } catch (RuntimeException e) {
            return false;
        }
    }

    /**
     * Sends what was copied last to linked PCs, unless they have it or it was copied before `since`, on the clock of
     * System.currentTimeMillis(). Android lets an app read the clipboard only while one of its windows has the focus:
     * Lumen's own, or the one CopyWatch opens for a moment. Android 12 and later then says "Lumen pasted from your
     * clipboard"; before that, Lumen says where the copy went. Call it on the main thread.
     */
    public static int readClip(long since) {
        if (BuildConfig.PLAY_DISTRIBUTION) {
            LumenActivity activity = LumenActivity.foreground();
            if (activity == null || !activity.hasWindowFocus()) return CLIP_UNCHANGED;
        }
        int wanted = Bridge.clipWanted();
        if (wanted == 0) return CLIP_UNCHANGED;
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        if (clipboard == null) return CLIP_UNCHANGED;
        ClipDescription about;
        try {
            about = clipboard.getPrimaryClipDescription();
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not inspect clipboard description", e);
            return CLIP_RETRY;
        }
        if (about == null || about.getTimestamp() == lastCopy || about.getTimestamp() < since) return CLIP_UNCHANGED;
        long copy = about.getTimestamp();
        if (isLocalSignIn(about)) {
            keepLastCopy(copy);
            return CLIP_SENT;
        }
        boolean sensitive = isSensitive(about);
        // Passwords that stay here are not even read.
        if (sensitive && wanted == 1) {
            lastCopy = copy;
            return CLIP_SENT;
        }
        ClipData clip;
        try {
            clip = clipboard.getPrimaryClip();
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not read clipboard", e);
            return CLIP_RETRY;
        }
        if (clip == null || clip.getItemCount() == 0) return CLIP_RETRY;
        ClipDescription current = clip.getDescription();
        if (current == null || copy != current.getTimestamp()) return CLIP_RETRY;
        if (isLocalSignIn(current)) {
            keepLastCopy(copy);
            return CLIP_SENT;
        }
        ClipData.Item item = clip.getItemAt(0);
        Uri address = item.getUri();
        boolean file = address != null && ContentResolver.SCHEME_CONTENT.equals(address.getScheme());
        if (file && isImageUri(about, address)) {
            // A PC's own picture does not go back.
            if (ClipPictures.authority(context).equals(address.getAuthority())) {
                lastCopy = copy;
                return CLIP_SENT;
            }
            long gen = clipGeneration.incrementAndGet();
            pictureWorker.execute(() -> {
                if (clipGeneration.get() != gen) return;
                byte[] picture = ClipPictures.read(context, address);
                if (picture != null && clipGeneration.get() == gen) {
                    lastCopy = copy;
                    String pcs = Bridge.clipCopied(null, picture, sensitive);
                    if (pcs != null) keepLastCopy(copy);
                    sentTo(pcs);
                }
            });
            return CLIP_SENT;
        }
        CharSequence text = file ? item.getText() : item.coerceToText(context);
        if (text != null && text.length() > 0) {
            if (privateSignInText(context, text.toString(), true)) {
                keepLastCopy(copy);
                return CLIP_SENT;
            }
            clipGeneration.incrementAndGet();
            lastCopy = copy;
            String pcs = Bridge.clipCopied(text.toString(), null, sensitive);
            if (pcs != null) keepLastCopy(copy);
            sentTo(pcs);
            return CLIP_SENT;
        }
        return CLIP_RETRY;
    }

    /**
     * Sends what was copied last because the person asked for it, so also with clipboard sync off, and says how it
     * went. Like readClip it needs the focus and the main thread.
     */
    static void shareClip() {
        ClipboardManager clipboard = context.getSystemService(ClipboardManager.class);
        ClipData clip = null;
        try {
            if (clipboard != null) clip = clipboard.getPrimaryClip();
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not read clipboard", e);
        }
        if (clip == null || clip.getItemCount() == 0) {
            say(context.getString(R.string.copy_nothing));
            return;
        }
        if (isLocalSignIn(clip.getDescription())) {
            say(context.getString(R.string.copy_private_sign_in));
            return;
        }
        boolean sensitive = isSensitive(clip.getDescription());
        ClipData.Item item = clip.getItemAt(0);
        Uri address = item.getUri();
        boolean file = address != null && ContentResolver.SCHEME_CONTENT.equals(address.getScheme());
        if (file && isImageUri(clip.getDescription(), address)) {
            pictureWorker.execute(() -> {
                byte[] picture = ClipPictures.read(context, address);
                String message = picture == null ? context.getString(R.string.copy_unreadable)
                    : describeShared(Bridge.pictureShared(picture, sensitive), R.string.copy_no_pc);
                clips.post(() -> say(message));
            });
            return;
        }
        CharSequence text = file ? item.getText() : item.coerceToText(context);
        if (text == null || text.toString().trim().isEmpty()) {
            say(context.getString(R.string.copy_nothing));
            return;
        }
        if (privateSignInText(context, text.toString(), true)) {
            say(context.getString(R.string.copy_private_sign_in));
            return;
        }
        say(describeShared(Bridge.textShared(context, text.toString(), sensitive), R.string.share_waiting));
    }

    /** Where something sent on purpose went, from what Bridge.textShared or pictureShared answered. */
    static String describeShared(int sent, int nowhere) {
        return describeShared(context, sent, nowhere);
    }

    static String describeShared(Context source, int sent, int nowhere) {
        if (sent == Bridge.PRIVATE_SIGN_IN_NOT_SHARED) return source.getString(R.string.copy_private_sign_in);
        if (sent < 0) return source.getString(R.string.share_link_off);
        if (sent == 0) return source.getString(nowhere);
        return source.getResources().getQuantityString(R.plurals.share_sent, sent, sent);
    }

    /** Whether the app that copied it marked it as a password or the like. */
    private static boolean isSensitive(ClipDescription about) {
        return about.getExtras() != null && about.getExtras().getBoolean(SENSITIVE, false);
    }

    /** A notification signals a save. Only the matching file can supply the pixels. */
    static void sendScreenshot(Context ctx, String token, long captureMs) {
        if (token.equals(sentScreenshot) || captureMs <= latestCaptureMs) return;
        Uri tree = ScreenshotFolder.selected(ctx);
        if (tree == null || Bridge.clipWanted() == 0) return;
        long previousMs = latestCaptureMs;
        latestCaptureMs = captureMs;
        long gen = clipGeneration.get();
        // Let the save finish without blocking ordinary copies. A later copy always wins.
        long delay = Math.min(ScreenshotNotification.SAVE_GRACE_MS,
            Math.max(0, captureMs + ScreenshotNotification.SAVE_GRACE_MS - System.currentTimeMillis()));
        clips.postDelayed(() -> pictureWorker.execute(() -> {
            if (latestCaptureMs != captureMs || clipGeneration.get() != gen || token.equals(sentScreenshot)) return;
            if (Bridge.clipWanted() == 0 || !tree.equals(ScreenshotFolder.selected(ctx))) return;
            byte[] picture = ScreenshotFolder.read(ctx, tree, captureMs, previousMs);
            if (picture != null && latestCaptureMs == captureMs && tree.equals(ScreenshotFolder.selected(ctx))
                    && Bridge.clipWanted() != 0 && clipGeneration.compareAndSet(gen, gen + 1)) {
                sentScreenshot = token;
                sentTo(Bridge.clipCopied(null, picture, false));
            }
        }), delay);
    }

    private static void sentTo(String pcs) {
        if (pcs != null && Build.VERSION.SDK_INT < 31) clips.post(() -> say(context.getString(R.string.clip_to_pc, pcs)));
    }

    /** A short message at the bottom of the screen. */
    private static void say(String message) {
        Toast.makeText(context, message, Toast.LENGTH_SHORT).show();
    }

    /** Applies a current native command on Android's main thread. The ticket is local, never sent to PCs. */
    static void ring(boolean on, long ticket) {
        main.post(() -> {
            int permission = Bridge.ringPermission(ticket, on);
            if (permission == 0) return; // a newer start/stop superseded it
            if (permission != 1 || !on) {
                stopRinging(ticket, true);
                return;
            }
            startRinging(ticket);
        });
    }

    private static void startRinging(long ticket) {
        try {
            // Repeated explicit on means keep ringing, not toggle. Refresh the existing bounded interval.
            if (!stopPending && ringPlayback != null && ringPlayback.confirmed() && ringtone != null && ringtone.isPlaying()) {
                ringTicket = ticket;
                main.removeCallbacks(stopRingTask);
                main.removeCallbacks(checkRingTask);
                main.postDelayed(stopRingTask, RING_FOR_MS);
                Bridge.ringState(ticket, true);
                showRingingNotification();
                main.postDelayed(checkRingTask, RingPlayback.MONITOR_MS);
                return;
            }
            if (!stopRinging(ticket, false)) return;
            ringTicket = ticket;
            ringPlayback = new RingPlayback();
            // The stop timer is installed before volume/playback/notification operations can fail.
            main.postDelayed(stopRingTask, RING_FOR_MS);
            AudioManager audio = context.getSystemService(AudioManager.class);
            if (audio == null) {
                stopRinging(ticket, true);
                return;
            }
            volumeBefore = audio.getStreamVolume(AudioManager.STREAM_ALARM);
            volumeRaisedTo = audio.getStreamMaxVolume(AudioManager.STREAM_ALARM);
            audio.setStreamVolume(AudioManager.STREAM_ALARM, volumeRaisedTo, 0);
            ringtone = RingtoneManager.getRingtone(context, RingtoneManager.getActualDefaultRingtoneUri(context, RingtoneManager.TYPE_RINGTONE));
            if (ringtone == null) ringtone = RingtoneManager.getRingtone(context, RingtoneManager.getDefaultUri(RingtoneManager.TYPE_ALARM));
            if (ringtone == null) {
                stopRinging(ticket, true);
                return;
            }
            ringtone.setAudioAttributes(new AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_ALARM).build());
            if (Build.VERSION.SDK_INT >= 28) ringtone.setLooping(true);
            ringtone.play();
            checkRinging();
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not ring the phone", e);
            stopRinging(ticket, true);
        }
    }

    /** Ringtone.play() returns void. Confirm actual playback, allowing a short asynchronous start, then monitor it. */
    private static void checkRinging() {
        if (ringPlayback == null || ringtone == null) return;
        try {
            switch (ringPlayback.observe(ringtone.isPlaying())) {
                case WAIT:
                    main.postDelayed(checkRingTask, RingPlayback.VERIFY_MS);
                    return;
                case STARTED:
                    Bridge.ringState(ringTicket, true);
                    showRingingNotification();
                    break;
                case PLAYING:
                    break;
                case STOP:
                    stopRinging(ringTicket, true);
                    return;
            }
            main.postDelayed(checkRingTask, RingPlayback.MONITOR_MS);
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not check ringing playback", e);
            stopRinging(ringTicket, true);
        }
    }

    private static void stopRingingCurrent() {
        stopRinging(ringTicket, true);
    }

    /** Do not acknowledge off while Android still reports playing. Mute/non-loop and retry an exceptional stop refusal. */
    private static boolean stopPlayback(Ringtone playing) {
        boolean stopped = false;
        try {
            playing.stop();
            stopped = true;
        } catch (RuntimeException ignored) {
        }
        try {
            if (!playing.isPlaying()) return true;
        } catch (RuntimeException ignored) {
            if (stopped) return true;
        }
        try { playing.setLooping(false); } catch (RuntimeException ignored) {}
        try { playing.setVolume(0f); } catch (RuntimeException ignored) {}
        try {
            playing.stop();
            stopped = true;
        } catch (RuntimeException ignored) {
            stopped = false;
        }
        try { return !playing.isPlaying(); } catch (RuntimeException ignored) { return stopped; }
    }

    private static boolean stopRinging(long ticket, boolean report) {
        main.removeCallbacks(stopRingTask);
        main.removeCallbacks(checkRingTask);
        ringTicket = ticket;
        if (ringtone != null && !stopPlayback(ringtone)) {
            stopPending = true;
            // Keep the existing notification and actual state while Android refuses to stop.
            main.postDelayed(stopRingTask, RingPlayback.MONITOR_MS);
            return false;
        }
        stopPending = false;
        ringtone = null;
        ringPlayback = null;
        try {
            NotificationManager notifications = context.getSystemService(NotificationManager.class);
            if (notifications != null) notifications.cancel(RING_CHANNEL, RING_NOTIFICATION);
        } catch (RuntimeException ignored) {
        }
        try {
            AudioManager audio = context.getSystemService(AudioManager.class);
            if (audio != null && volumeBefore >= 0 && volumeRaisedTo >= 0
                && audio.getStreamVolume(AudioManager.STREAM_ALARM) == volumeRaisedTo) {
                // Do not undo a person's own change to the alarm volume while the ring was playing.
                audio.setStreamVolume(AudioManager.STREAM_ALARM, volumeBefore, 0);
            }
        } catch (RuntimeException ignored) {
        } finally {
            volumeBefore = volumeRaisedTo = -1;
        }
        if (report) Bridge.ringState(ticket, false);
        return true;
    }

    private static void showRingingNotification() {
        try {
            NotificationManager notifications = context.getSystemService(NotificationManager.class);
            if (notifications == null || !notifications.areNotificationsEnabled()) return;
            NotificationChannel channel = new NotificationChannel(RING_CHANNEL, context.getString(R.string.ring_channel_name),
                NotificationManager.IMPORTANCE_HIGH);
            channel.setDescription(context.getString(R.string.ring_channel_description));
            channel.setSound(null, null);
            notifications.createNotificationChannel(channel);
            PendingIntent stop = PendingIntent.getBroadcast(context, 1,
                new Intent(context, Widgets.Stop.class).setAction(Widgets.STOP_RING),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
            notifications.notify(RING_CHANNEL, RING_NOTIFICATION, new Notification.Builder(context, RING_CHANNEL)
                .setSmallIcon(R.drawable.ic_stat_lumen)
                .setContentTitle(context.getString(R.string.ring_title))
                .setContentText(context.getString(R.string.ring_text))
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setCategory(Notification.CATEGORY_ALARM)
                .setContentIntent(stop)
                .setDeleteIntent(stop)
                .setTimeoutAfter(RING_FOR_MS)
                .addAction(new Notification.Action.Builder(null, context.getString(R.string.ring_stop), stop).build())
                .build());
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not show ringing notification", e);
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
        // Another one each time: a PC whose link this phone lost without a word knows by it that the phone is back.
        info.setAttribute("n", Integer.toHexString(ThreadLocalRandom.current().nextInt()));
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
