package dev.lumen.screencast;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

/**
 * Keeps Lumen running while this phone is a PC's speaker. Android lets an app play in the background only from a
 * foreground service, and only while it holds the audio focus; libLumen.so receives the sound and plays it.
 */
public class SpeakerService extends Service {

    private static final String TAG = "LumenSpeaker";
    private static final String CHANNEL = "speaker";
    private static final String ASK_CHANNEL = "speaker_ask";
    private static final int NOTIFICATION = 3;
    private static final int ASK_NOTIFICATION = 4;
    private static final String ACTION_STOP = "dev.lumen.screencast.SPEAKER_STOP";
    private static final String ACTION_TOGGLE_MIX = "dev.lumen.screencast.SPEAKER_MIX";

    /** What start() answers; speaker.rs knows the numbers. */
    private static final int FAILED = 0;
    private static final int STARTED = 1;
    private static final int ASKED = 2;

    private static volatile SpeakerService running;
    private static volatile String pc = "Your PC";
    private static volatile String text = "";
    private static volatile boolean mix;

    private final Handler main = new Handler(Looper.getMainLooper());
    private AudioFocusRequest focus;
    private PowerManager.WakeLock wake;
    private WifiManager.WifiLock wifi;

    /**
     * Starts playing. From the background, newer Android versions may refuse to start a service; a notification
     * then asks the person, whose tap allows it.
     */
    static int start(Context context, String name, boolean mixAudio) {
        pc = name;
        text = "";
        mix = mixAudio;
        ensureChannels(context);
        try {
            context.startForegroundService(new Intent(context, SpeakerService.class));
            return STARTED;
        } catch (RuntimeException e) {
            Log.i(TAG, "Not allowed to start from the background: " + e.getMessage());
        }
        NotificationManager notifications = context.getSystemService(NotificationManager.class);
        if (!notifications.areNotificationsEnabled()) return FAILED;
        PendingIntent play = PendingIntent.getForegroundService(context, 4, new Intent(context, SpeakerService.class),
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        notifications.notify(ASK_NOTIFICATION, new Notification.Builder(context, ASK_CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(context.getString(R.string.speaker_ask_title, pc))
            .setContentText(context.getString(R.string.speaker_ask_text))
            // Or Android 15 and later blank it while the screen is shared.
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setContentIntent(play)
            .setAutoCancel(true)
            .build());
        return ASKED;
    }

    static void stop(Context context) {
        context.getSystemService(NotificationManager.class).cancel(ASK_NOTIFICATION);
        SpeakerService service = running;
        if (service != null) service.main.post(service::finish);
    }

    static void describe(String what) {
        text = what;
        SpeakerService service = running;
        if (service == null) return;
        service.main.post(() -> {
            if (running == service) service.getSystemService(NotificationManager.class).notify(NOTIFICATION, service.notification());
        });
    }

    static void setMix(boolean on) {
        if (mix == on) return;
        mix = on;
        SpeakerService service = running;
        if (service == null) return;
        service.main.post(() -> {
            if (running == service) service.applyMix(on);
        });
    }

    /** While the PC is silent the phone may sleep; sound arriving wakes it. */
    static void awake(boolean on) {
        SpeakerService service = running;
        if (service != null) service.main.post(() -> service.hold(on && running == service));
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null && ACTION_STOP.equals(intent.getAction())) {
            Bridge.speakerStopped();
            finish();
            return START_NOT_STICKY;
        }
        if (intent != null && ACTION_TOGGLE_MIX.equals(intent.getAction())) {
            if (running == this) {
                boolean next = !mix;
                mix = next;
                applyMix(next);
                Bridge.speakerMixChanged(next);
            } else {
                stopSelf();
            }
            return START_NOT_STICKY;
        }
        ensureChannels(this);
        getSystemService(NotificationManager.class).cancel(ASK_NOTIFICATION);
        try {
            startForeground(NOTIFICATION, notification(), ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
        } catch (RuntimeException e) {
            Log.w(TAG, "Not allowed to run in the foreground", e);
            Bridge.speakerStopped();
            stopSelf();
            return START_NOT_STICKY;
        }
        if (running != this) {
            running = this;
            hold(true);
            if (!mix) takeFocus();
        }
        Bridge.speakerReady();
        return START_NOT_STICKY;
    }

    private void applyMix(boolean on) {
        if (on) {
            dropFocus();
            Bridge.speakerHeld(false);
        } else {
            takeFocus();
        }
        getSystemService(NotificationManager.class).notify(NOTIFICATION, notification());
    }

    private void dropFocus() {
        if (focus != null) {
            getSystemService(AudioManager.class).abandonAudioFocusRequest(focus);
            focus = null;
        }
    }

    private void takeFocus() {
        dropFocus();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
            .setAudioAttributes(new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build())
            .setAcceptsDelayedFocusGain(true)
            .setOnAudioFocusChangeListener(change -> {
                if (change == AudioManager.AUDIOFOCUS_GAIN) {
                    Bridge.speakerHeld(false);
                } else if (change == AudioManager.AUDIOFOCUS_LOSS_TRANSIENT) {
                    Bridge.speakerHeld(true);
                } else if (change == AudioManager.AUDIOFOCUS_LOSS) {
                    // Another app started playing: it takes over, as between any two music apps.
                    Bridge.speakerStopped();
                }
            }, main)
            .build();
        int answer = getSystemService(AudioManager.class).requestAudioFocus(focus);
        // During a call: silent until it ends.
        if (answer != AudioManager.AUDIOFOCUS_REQUEST_GRANTED) main.post(() -> Bridge.speakerHeld(true));
    }

    @SuppressWarnings("deprecation")
    private void hold(boolean on) {
        if (wake == null) {
            wake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "lumen:speaker");
            wake.setReferenceCounted(false);
            // Low latency works only while Lumen is on screen; before Android 14 there is a mode that always does.
            int mode = Build.VERSION.SDK_INT >= 34 ? WifiManager.WIFI_MODE_FULL_LOW_LATENCY : WifiManager.WIFI_MODE_FULL_HIGH_PERF;
            wifi = getSystemService(WifiManager.class).createWifiLock(mode, "lumen:speaker");
            wifi.setReferenceCounted(false);
        }
        if (on) {
            wake.acquire();
            wifi.acquire();
        } else {
            wake.release();
            wifi.release();
        }
    }

    private void finish() {
        if (running == this) running = null;
        dropFocus();
        if (wake != null) hold(false);
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        if (running == this) finish();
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
        PendingIntent stop = PendingIntent.getService(this, 3,
            new Intent(this, SpeakerService.class).setAction(ACTION_STOP), PendingIntent.FLAG_IMMUTABLE);
        PendingIntent toggleMix = PendingIntent.getService(this, 5,
            new Intent(this, SpeakerService.class).setAction(ACTION_TOGGLE_MIX),
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(getString(R.string.speaker_title, pc))
            .setContentText(text)
            .setContentIntent(open)
            .setOngoing(true)
            .setCategory(Notification.CATEGORY_SERVICE)
            .addAction(new Notification.Action.Builder(null, getString(mix ? R.string.speaker_mix_on : R.string.speaker_mix_off), toggleMix).build())
            .addAction(new Notification.Action.Builder(null, getString(R.string.speaker_stop), stop).build())
            .build();
    }

    private static void ensureChannels(Context context) {
        NotificationManager notifications = context.getSystemService(NotificationManager.class);
        NotificationChannel playing = new NotificationChannel(CHANNEL, context.getString(R.string.speaker_channel_name),
            NotificationManager.IMPORTANCE_LOW);
        playing.setDescription(context.getString(R.string.speaker_channel_description));
        playing.setShowBadge(false);
        notifications.createNotificationChannel(playing);
        NotificationChannel asking = new NotificationChannel(ASK_CHANNEL, context.getString(R.string.speaker_ask_channel_name),
            NotificationManager.IMPORTANCE_HIGH);
        asking.setDescription(context.getString(R.string.speaker_ask_channel_description));
        notifications.createNotificationChannel(asking);
    }
}
