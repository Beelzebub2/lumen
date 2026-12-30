package dev.lumen.screencast;

import static org.junit.Assert.*;
import org.junit.Test;

public class LocalSignInClipboardTest {
    private static final String CODE = "0123456789abcdef".repeat(4);
    @Test
    public void privateCopyRequiresSupportedOsAndNoSibling() {
        assertFalse(LocalSignInClipboard.canCopy(32, "dev.lumen.screencast", p -> false));
        assertTrue(LocalSignInClipboard.canCopy(33, "dev.lumen.screencast", p -> false));
        assertTrue(LocalSignInClipboard.canCopy(36, "uk.rrmtools.phonedesksync", p -> false));
        assertFalse(LocalSignInClipboard.canCopy(36, "uk.rrmtools.phonedesksync", p -> p.equals("dev.lumen.screencast")));
        assertFalse(LocalSignInClipboard.canCopy(36, "dev.lumen.screencast", p -> p.equals("uk.rrmtools.phonedesksync")));
        assertFalse(LocalSignInClipboard.canCopy(36, "unknown.app", p -> false));
    }
    @Test
    public void excludesMarkerAndDelayedOwnCopyRegardlessOfSetting() {
        LocalSignInClipboard guard = new LocalSignInClipboard();
        java.util.concurrent.atomic.AtomicReference<String> saved = new java.util.concurrent.atomic.AtomicReference<>();
        assertTrue(guard.prepare(CODE, 1, digest -> { saved.set(digest); return true; }));
        assertNotEquals(CODE, saved.get());
        assertTrue(guard.blocks(false, CODE, 2, saved.get()));
        assertFalse(guard.blocks(false, "new copy", 3, saved.get()));
        assertTrue(guard.blocks(false, CODE, 4, null));
        assertFalse(guard.blocks(false, CODE, 300_001, null));
        // Across process restart, marker or exact private digest still blocks the current code.
        assertTrue(new LocalSignInClipboard().blocks(true, null, 300_002, null));
        assertTrue(new LocalSignInClipboard().blocks(false, CODE, 300_002, saved.get()));
        assertFalse(new LocalSignInClipboard().blocks(false, "different text", 300_002, saved.get()));
        assertFalse(guard.prepare("untrusted", 5, digest -> true));
        assertFalse(guard.prepare(CODE.toUpperCase(java.util.Locale.ROOT), 5, digest -> true));
        LocalSignInClipboard failed = new LocalSignInClipboard();
        assertFalse(failed.prepare(CODE, 5, digest -> false));
        assertFalse(failed.blocks(false, CODE, 6, null));
        assertFalse(guard.blocks(false, "different text", 6, null));
    }
    @Test
    public void externalShareDoesNotRetirePrivateCodeAndManualDisplayIsTracked() {
        LocalSignInClipboard active = new LocalSignInClipboard();
        assertTrue(active.track(CODE, 1));
        assertTrue(active.blocks(false, CODE, 2, null));
        assertFalse(active.blocks(false, "ordinary external share", 3, null));
        assertTrue(active.blocks(false, CODE, 4, null));
        String persisted = LocalSignInClipboard.digest(CODE);
        LocalSignInClipboard restarted = new LocalSignInClipboard();
        assertFalse(restarted.blocks(false, "ordinary external share", 5, persisted));
        assertTrue(restarted.blocks(false, CODE, 6, persisted));
    }

    @Test
    public void activeHistorySurvivesUnrelatedCopyAndRestartAndFailsClosedOnUncertainClock() {
        String digest = LocalSignInClipboard.digest(CODE);
        java.util.Set<String> history = LocalSignInClipboard.addHistory(java.util.Collections.emptySet(), digest, 7, 1000);
        assertNotNull(history);
        // Observing another current text cannot erase A's unexpired history.
        assertFalse(LocalSignInClipboard.blocksHistory(history, "ordinary B", 7, 1001));
        assertEquals(history, LocalSignInClipboard.pruneHistory(history, 7, 1001));
        assertTrue(LocalSignInClipboard.blocksHistory(history, CODE, 7, 1002));
        assertTrue(LocalSignInClipboard.blocksHistory(history, CODE, -1, 1002));
        assertTrue(LocalSignInClipboard.blocksHistory(history, CODE, 7, 1));
        assertNull(LocalSignInClipboard.addHistory(history, digest, 7, 1));
        assertNull(LocalSignInClipboard.addHistory(history, digest, -1, 1002));
        assertFalse(LocalSignInClipboard.blocksHistory(history, CODE, 7, 301000));
        assertTrue(LocalSignInClipboard.pruneHistory(history, 7, 301000).isEmpty());
        assertFalse(LocalSignInClipboard.blocksHistory(history, CODE, 8, 1)); // old socket cannot survive reboot
        assertTrue(LocalSignInClipboard.blocksHistory(java.util.Set.of("corrupt"), CODE, 7, 1002));
        assertFalse(LocalSignInClipboard.blocksHistory(java.util.Set.of("corrupt"), "ordinary B", 7, 1002));
        assertNull(LocalSignInClipboard.addHistory(java.util.Set.of("corrupt"), digest, 7, 1002));
        assertTrue(new LocalSignInClipboard().blocks(false, CODE, 301000, digest)); // still-current copy
        java.util.Set<String> full = new java.util.HashSet<>();
        for (int i = 0; i < 64; i++) {
            full.add("7:1000:" + String.format(java.util.Locale.ROOT, "%064x", i));
        }
        assertNull(LocalSignInClipboard.addHistory(full, digest, 7, 1002));
        assertEquals(64, LocalSignInClipboard.addHistory(full, String.format(java.util.Locale.ROOT, "%064x", 1), 7, 1002).size());
        assertEquals(1, LocalSignInClipboard.addHistory(full, digest, 8, 1).size());
    }

    @Test
    public void browserEntryPointNeverContainsTheCode() {
        assertEquals("https://relay.lumen.rrmtools.uk/v1/google/start", LocalSignInClipboard.PAGE);
        assertFalse(LocalSignInClipboard.PAGE.contains(CODE));
    }
}
