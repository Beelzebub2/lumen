package dev.lumen.screencast;

import static org.junit.Assert.*;
import org.junit.Test;

public class RingPlaybackTest {
    @Test
    public void noFalsePositiveWhenAndroidNeverStartsPlayback() {
        RingPlayback ring = new RingPlayback();
        for (int i = 0; i < 4; i++) assertEquals(RingPlayback.Change.WAIT, ring.observe(false));
        assertEquals(RingPlayback.Change.STOP, ring.observe(false));
        assertFalse(ring.confirmed());
    }

    @Test
    public void confirmsDelayedPlaybackAndDetectsAnEarlyStop() {
        RingPlayback ring = new RingPlayback();
        assertEquals(RingPlayback.Change.WAIT, ring.observe(false));
        assertEquals(RingPlayback.Change.STARTED, ring.observe(true));
        assertTrue(ring.confirmed());
        assertEquals(RingPlayback.Change.PLAYING, ring.observe(true));
        assertEquals(RingPlayback.Change.STOP, ring.observe(false));
    }
}
