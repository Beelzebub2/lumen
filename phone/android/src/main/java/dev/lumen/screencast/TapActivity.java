package dev.lumen.screencast;

import android.Manifest;
import android.app.Activity;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.media.projection.MediaProjectionConfig;
import android.media.projection.MediaProjectionManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.widget.Toast;
import java.util.ArrayList;
import java.util.List;

/**
 * Does what a tap outside Lumen's window asks for, over whatever app is open: on a widget or the Quick Settings tile.
 * It shows nothing itself. Android wants an activity for these: to ask whether the screen may be captured, to read the
 * clipboard, and to start playing a PC's sound. Lumen's own Go live button asks through it too.
 */
public class TapActivity extends Activity {

    /** Share the screen: asks for the notification and audio permissions the first time, then for the capture. */
    static final String SHARE = "dev.lumen.screencast.SHARE";
    /** Play a linked PC's sound here. */
    static final String PLAY = "dev.lumen.screencast.PLAY";
    /** Send what was copied last to the linked PCs. */
    static final String COPY = "dev.lumen.screencast.COPY";

    private static final int ANDROID_17 = 37;
    private static final int CAPTURE = 1;
    private static final int PERMISSIONS = 2;
    /** How long the PC has to answer. */
    private static final long WAIT_FOR_SOUND_MS = 5_000;

    /** Waiting for the PC's sound; used on the main thread only. */
    private static TapActivity waiting;

    private final Handler main = new Handler(Looper.getMainLooper());
    private boolean copied;

    static Intent intent(Context context, String what) {
        return new Intent(context, TapActivity.class).setAction(what).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
    }

    static PendingIntent pending(Context context, String what) {
        return PendingIntent.getActivity(context, 0, intent(context, what), PendingIntent.FLAG_IMMUTABLE);
    }

    /** Glance changed: perhaps the sound that was waited for plays now. */
    static void refresh() {
        if (waiting != null && Glance.now().sound == Glance.PLAYING) waiting.finish();
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String what = getIntent().getAction();
        if (PLAY.equals(what)) {
            play();
        } else if (SHARE.equals(what)) {
            // Android gives its answer to a new copy of this activity if it ended this one meanwhile.
            if (state == null) askPermissions();
        } else if (!COPY.equals(what)) {
            finish();
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        // Android lets an app read the clipboard only from the window that has the focus.
        if (!hasFocus || copied || !COPY.equals(getIntent().getAction())) return;
        copied = true;
        PhoneLink.shareClip();
        finish();
    }

    @Override
    protected void onDestroy() {
        if (waiting == this) waiting = null;
        main.removeCallbacksAndMessages(null);
        super.onDestroy();
    }

    private void play() {
        String problem = Bridge.playSound();
        if (problem != null) {
            say(problem);
            return;
        }
        // Android lets a background app start playing only with a window open: this one stays until the PC answers.
        waiting = this;
        main.postDelayed(() -> say(getString(R.string.widget_no_sound)), WAIT_FOR_SOUND_MS);
        refresh();
    }

    private void say(String message) {
        Toast.makeText(getApplicationContext(), message, Toast.LENGTH_LONG).show();
        finish();
    }

    private void askPermissions() {
        List<String> wanted = new ArrayList<>();
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            wanted.add(Manifest.permission.POST_NOTIFICATIONS);
        }
        if (Bridge.sharesSound() && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            wanted.add(Manifest.permission.RECORD_AUDIO);
        }
        if (wanted.isEmpty()) {
            askCapture();
        } else {
            requestPermissions(wanted.toArray(new String[0]), PERMISSIONS);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        // Sharing works without either: no notification, or no sound.
        if (requestCode == PERMISSIONS) askCapture();
    }

    /**
     * Android's own question. Since Android 14 it offers one app or the whole screen, and starts with one app; Android 17
     * lets Lumen start it with the whole screen.
     */
    private Intent consent() {
        MediaProjectionManager manager = getSystemService(MediaProjectionManager.class);
        if (Build.VERSION.SDK_INT < ANDROID_17) return manager.createScreenCaptureIntent();
        return manager.createScreenCaptureIntent(new MediaProjectionConfig.Builder()
            .setSourceEnabled(MediaProjectionConfig.PROJECTION_SOURCE_DISPLAY, true)
            .setSourceEnabled(MediaProjectionConfig.PROJECTION_SOURCE_APP, true)
            .setInitiallySelectedSource(MediaProjectionConfig.PROJECTION_SOURCE_DISPLAY)
            .build());
    }

    private void askCapture() {
        try {
            startActivityForResult(consent(), CAPTURE);
        } catch (RuntimeException e) {
            Bridge.captureFailed("Screen capture is not available on this phone.");
            finish();
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != CAPTURE) return;
        if (resultCode == RESULT_OK && data != null) {
            try {
                ShareService.start(this, resultCode, data);
            } catch (IllegalStateException e) {
                // The app that was picked is in front by now, and Android took Lumen for one in the background.
                Bridge.captureFailed("Android did not allow screen sharing to start. Please try again.");
            }
        } else {
            Bridge.captureFailed(null);
        }
        finish();
    }
}
