package dev.phonedesksync.playfixture.tone;

import android.app.Activity;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioTrack;
import android.os.Bundle;
import android.view.Gravity;
import android.widget.Button;
import android.widget.LinearLayout;
import android.widget.TextView;

/** Local, operator-controlled fixture. No microphone, network or permissions. */
public final class ToneActivity extends Activity {
    private AudioTrack track;
    private TextView status;
    private Button start;
    private Button stop;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        LinearLayout view = new LinearLayout(this);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setGravity(Gravity.CENTER);
        int pad = Math.round(28 * getResources().getDisplayMetrics().density);
        view.setPadding(pad, pad, pad, pad);
        TextView heading = new TextView(this);
        heading.setText("Synthetic playback test · 997 Hz");
        heading.setTextSize(25);
        status = new TextView(this);
        status.setTextSize(18);
        status.setText("Tone stopped");
        start = new Button(this);
        start.setText("Start 997 Hz tone");
        start.setOnClickListener(v -> startTone());
        stop = new Button(this);
        stop.setText("Stop tone");
        stop.setEnabled(false);
        stop.setOnClickListener(v -> stopTone());
        for (android.view.View item : new android.view.View[]{heading, status, start, stop}) {
            view.addView(item, new LinearLayout.LayoutParams(-1, -2));
        }
        setContentView(view);
    }

    private void startTone() {
        if (track != null) return;
        try {
            short[] wave = ToneSignal.samples();
            AudioAttributes attrs = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .setAllowedCapturePolicy(AudioAttributes.ALLOW_CAPTURE_BY_ALL)
                .build();
            AudioFormat format = new AudioFormat.Builder()
                .setSampleRate(ToneSignal.RATE)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build();
            track = new AudioTrack.Builder().setAudioAttributes(attrs).setAudioFormat(format)
                .setTransferMode(AudioTrack.MODE_STATIC).setBufferSizeInBytes(wave.length * 2).build();
            if (track.write(wave, 0, wave.length) != wave.length ||
                    track.getState() != AudioTrack.STATE_INITIALIZED ||
                    track.setLoopPoints(0, wave.length, -1) != AudioTrack.SUCCESS) {
                throw new IllegalStateException("Playback setup failed");
            }
            track.play();
            status.setText("Tone playing");
            start.setEnabled(false);
            stop.setEnabled(true);
        } catch (RuntimeException error) {
            releaseTrack();
            status.setText("Tone failed");
            start.setEnabled(true);
            stop.setEnabled(false);
        }
    }

    private void releaseTrack() {
        if (track == null) return;
        try { track.stop(); } catch (IllegalStateException ignored) { }
        track.release();
        track = null;
    }

    private void stopTone() {
        releaseTrack();
        status.setText("Tone stopped");
        start.setEnabled(true);
        stop.setEnabled(false);
    }

    // Deliberately keep playback alive when this visible Activity goes behind
    // PhoneDeskSync's system capture picker. Stop button or destruction ends it.
    @Override protected void onDestroy() {
        releaseTrack();
        super.onDestroy();
    }
}
