package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import java.util.concurrent.atomic.AtomicInteger;
import org.junit.Test;

public class SoundCaptureTest {
    @Test
    public void startSecurityExceptionDoesNotEscapeAndReleasesRecorder() {
        AtomicInteger releases = new AtomicInteger();
        assertFalse(SoundCapture.startRecorder(() -> true,
            () -> { throw new SecurityException("Playback rejected"); },
            () -> { throw new AssertionError("Recording state must not be queried"); },
            releases::incrementAndGet));
        assertEquals(1, releases.get());
    }

    @Test
    public void unavailableAndUnconfirmedRecordersReleaseOnce() {
        AtomicInteger releases = new AtomicInteger();
        assertFalse(SoundCapture.startRecorder(() -> false,
            () -> { throw new AssertionError("Must not start an uninitialized recorder"); },
            () -> false, releases::incrementAndGet));
        assertFalse(SoundCapture.startRecorder(() -> true, () -> {}, () -> false,
            releases::incrementAndGet));
        assertEquals(2, releases.get());
    }

    @Test
    public void brokenStateAndReleaseStillFailClosed() {
        AtomicInteger releases = new AtomicInteger();
        assertFalse(SoundCapture.startRecorder(() -> true, () -> {},
            () -> { throw new IllegalStateException("Recording state unavailable"); },
            () -> { releases.incrementAndGet(); throw new IllegalStateException("Release failed"); }));
        assertEquals(1, releases.get());
    }

    @Test
    public void successfulPlaybackRetainsOwnershipForReadLoop() {
        AtomicInteger starts = new AtomicInteger(), releases = new AtomicInteger();
        assertTrue(SoundCapture.startRecorder(() -> true, starts::incrementAndGet,
            () -> true, releases::incrementAndGet));
        assertEquals(1, starts.get());
        assertEquals(0, releases.get());
    }
}
