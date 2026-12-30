package dev.lumen.screencast;

/** Bounded confirmation and monitoring of Android's actual ringtone playback. */
final class RingPlayback {
    static final long VERIFY_MS = 100;
    static final long MONITOR_MS = 1000;
    private static final int VERIFY_ATTEMPTS = 5;

    enum Change { WAIT, STARTED, PLAYING, STOP }
    private int attempts;
    private boolean confirmed;

    boolean confirmed() { return confirmed; }

    Change observe(boolean playing) {
        if (playing) {
            if (confirmed) return Change.PLAYING;
            confirmed = true;
            return Change.STARTED;
        }
        if (confirmed || ++attempts >= VERIFY_ATTEMPTS) return Change.STOP;
        return Change.WAIT;
    }
}
