package dev.lumen.screencast;

import android.Manifest;
import android.content.Context;
import android.content.pm.PackageManager;
import android.media.AudioAttributes;
import android.media.AudioFormat;
import android.media.AudioPlaybackCaptureConfiguration;
import android.media.AudioRecord;
import android.media.projection.MediaProjection;
import android.util.Log;
import java.nio.ByteBuffer;
import java.util.function.BooleanSupplier;

/**
 * The phone's own sound while the screen is shared: what apps play for media and games, never the microphone.
 * Reads 20 ms blocks of 48 kHz stereo and hands each to libLumen.so, which encodes it for the viewers.
 */
final class SoundCapture {

    private static final String TAG = "LumenSound";
    static final int RATE = 48_000;
    /** 20 ms of 16-bit stereo. */
    static final int BLOCK_BYTES = RATE / 50 * 2 * 2;

    private static Thread thread;
    private static volatile AudioRecord recorder;

    private SoundCapture() {
    }

    /** Starts capturing; false when Android doesn't allow it (no permission, or an app opted out of capture). */
    static synchronized boolean start(Context context) {
        if (thread != null) return true;
        MediaProjection projection = ShareService.projection();
        if (projection == null) return false;
        if (context.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            return false;
        }
        AudioRecord created;
        try {
            AudioPlaybackCaptureConfiguration capture = new AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .build();
            AudioFormat format = new AudioFormat.Builder()
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setSampleRate(RATE)
                .setChannelMask(AudioFormat.CHANNEL_IN_STEREO)
                .build();
            int minimum = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_STEREO, AudioFormat.ENCODING_PCM_16BIT);
            created = new AudioRecord.Builder()
                .setAudioFormat(format)
                .setAudioPlaybackCaptureConfig(capture)
                // Room for 160 ms, so a busy moment loses no sound.
                .setBufferSizeInBytes(Math.max(minimum, BLOCK_BYTES * 8))
                .build();
        } catch (RuntimeException e) {
            Log.w(TAG, "Playback capture unavailable", e);
            return false;
        }
        if (!startRecorder(() -> created.getState() == AudioRecord.STATE_INITIALIZED,
                created::startRecording,
                () -> created.getRecordingState() == AudioRecord.RECORDSTATE_RECORDING,
                created::release)) {
            Log.w(TAG, "Playback capture did not start");
            return false;
        }
        recorder = created;
        thread = new Thread(() -> read(created), "lumen-sound");
        thread.setPriority(Thread.MAX_PRIORITY);
        thread.start();
        Log.i(TAG, "Capturing the phone's sound");
        return true;
    }

    /** Owns a constructed recorder until recording is confirmed; never retries with a microphone. */
    static boolean startRecorder(BooleanSupplier initialized, Runnable start,
                                 BooleanSupplier recording, Runnable release) {
        boolean started = false;
        try {
            if (!initialized.getAsBoolean()) return false;
            start.run();
            started = recording.getAsBoolean();
            return started;
        } catch (RuntimeException unavailable) {
            // Playback capture can be rejected here even after a valid projection/build.
            return false;
        } finally {
            if (!started) {
                try {
                    release.run();
                } catch (RuntimeException ignored) {
                    // A broken recorder must not terminate video sharing either.
                }
            }
        }
    }

    static void stop() {
        Thread running;
        synchronized (SoundCapture.class) {
            running = thread;
            thread = null;
            AudioRecord current = recorder;
            recorder = null;
            if (current != null) {
                try {
                    current.stop();
                } catch (IllegalStateException ignored) {
                    // Already stopped.
                }
            }
        }
        if (running != null) {
            try {
                running.join(500);
            } catch (InterruptedException e) {
                Thread.currentThread().interrupt();
            }
        }
    }

    private static void read(AudioRecord source) {
        ByteBuffer block = ByteBuffer.allocateDirect(BLOCK_BYTES);
        while (recorder == source) {
            int filled = 0;
            while (filled < BLOCK_BYTES && recorder == source) {
                block.position(filled);
                int read = source.read(block, BLOCK_BYTES - filled, AudioRecord.READ_BLOCKING);
                if (read <= 0) break;
                filled += read;
            }
            if (filled < BLOCK_BYTES) break;
            Bridge.soundBlock(block);
        }
        source.release();
    }
}
