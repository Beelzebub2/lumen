package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class NotificationDedupTest {

    @Test
    public void chatRepostWithoutNewsIsSuppressed() {
        NotificationDedup dedup = new NotificationDedup();
        assertTrue(dedup.shouldSendPlain("chatA", true, true, 1000L, "Ana", "Hi"));
        assertEquals(1000L, dedup.chatWatermark("chatA"));
        assertTrue(dedup.isKnown("chatA"));

        // Re-posted because another chat received a message: no newer incoming message in chatA.
        assertFalse(dedup.shouldSendPlain("chatA", true, false, 1000L, "Ana", "Hi"));

        // A genuinely newer message in chatA goes through and advances the watermark.
        assertTrue(dedup.shouldSendPlain("chatA", true, true, 2000L, "Ana", "You there?"));
        assertEquals(2000L, dedup.chatWatermark("chatA"));
    }

    @Test
    public void chatWatermarkSurvivesRemoveAndRepost() {
        NotificationDedup dedup = new NotificationDedup();
        assertTrue(dedup.shouldSendPlain("chatB", true, true, 5000L, "Group", "Hello"));
        dedup.removed("chatB");

        // Same unread chat canceled and re-posted by WhatsApp without newer messages.
        assertEquals(5000L, dedup.chatWatermark("chatB"));
        assertTrue(dedup.isKnown("chatB"));
        assertFalse(dedup.shouldSendPlain("chatB", true, false, 5000L, "Group", "Hello"));

        // Newer message arrives later.
        assertTrue(dedup.shouldSendPlain("chatB", true, true, 6000L, "Group", "New msg"));
    }

    @Test
    public void seededUnreadChatsDoNotFloodOnReconnect() {
        NotificationDedup dedup = new NotificationDedup();
        dedup.seed("oldChat", true, 3000L, "Bob", "Earlier");
        assertFalse(dedup.shouldSendPlain("oldChat", true, false, 3000L, "Bob", "Earlier"));
        assertTrue(dedup.shouldSendPlain("oldChat", true, true, 4000L, "Bob", "Latest"));
    }

    @Test
    public void nonChatSuppressesOnlyIdenticalActiveReposts() {
        NotificationDedup dedup = new NotificationDedup();
        assertTrue(dedup.shouldSendPlain("app1", false, false, 0L, "Mail", "New mail"));
        assertFalse(dedup.shouldSendPlain("app1", false, false, 0L, "Mail", "New mail"));
        assertTrue(dedup.shouldSendPlain("app1", false, false, 0L, "Mail", "2 new mails"));

        // Dismissed and posted again with the same text counts as a new notification.
        dedup.removed("app1");
        assertTrue(dedup.shouldSendPlain("app1", false, false, 0L, "Mail", "2 new mails"));
    }
}
