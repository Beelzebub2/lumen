package dev.lumen.screencast;

import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.Map;

/**
 * Suppresses unchanged re-posts of plain notifications (notably messaging apps that re-post every unread chat
 * whenever a new message arrives in another chat). Chat watermarks survive brief cancel/re-post cycles.
 */
final class NotificationDedup {

    private static final int MAX_RECENT_CHATS = 200;

    private static final class Seen {
        final boolean isChat;
        final long newestChatTime;
        final String title;
        final String text;

        Seen(boolean isChat, long newestChatTime, String title, String text) {
            this.isChat = isChat;
            this.newestChatTime = newestChatTime;
            this.title = title == null ? "" : title;
            this.text = text == null ? "" : text;
        }
    }

    private final Map<String, Seen> active = new HashMap<>();
    private final LinkedHashMap<String, Long> recentChats = new LinkedHashMap<String, Long>(64, 0.75f, true) {
        @Override
        protected boolean removeEldestEntry(Map.Entry<String, Long> eldest) {
            return size() > MAX_RECENT_CHATS;
        }
    };

    long chatWatermark(String key) {
        Seen seen = active.get(key);
        Long recent = recentChats.get(key);
        long a = seen != null && seen.isChat ? seen.newestChatTime : 0L;
        long b = recent != null ? recent : 0L;
        return Math.max(a, b);
    }

    boolean isKnown(String key) {
        if (active.containsKey(key)) return true;
        Long recent = recentChats.get(key);
        return recent != null && recent > 0L;
    }

    /** Records a notification already sitting in the shade when the listener connects. */
    void seed(String key, boolean isChat, long newestChatTime, String title, String text) {
        long watermark = isChat ? Math.max(newestChatTime, chatWatermark(key)) : 0L;
        active.put(key, new Seen(isChat, watermark, title, text));
        if (isChat && watermark > 0L) {
            recentChats.put(key, watermark);
        }
    }

    /** Returns true when this plain notification should be forwarded to linked PCs. */
    boolean shouldSendPlain(String key, boolean isChat, boolean chatHasNews, long newestChatTime, String title, String text) {
        String safeTitle = title == null ? "" : title;
        String safeText = text == null ? "" : text;
        if (isChat) {
            boolean known = isKnown(key);
            long watermark = Math.max(newestChatTime, chatWatermark(key));
            active.put(key, new Seen(true, watermark, safeTitle, safeText));
            if (watermark > 0L) {
                recentChats.put(key, watermark);
            }
            if (known && !chatHasNews) return false;
            return chatHasNews || !safeText.isEmpty();
        }
        Seen prev = active.get(key);
        active.put(key, new Seen(false, 0L, safeTitle, safeText));
        return prev == null || prev.isChat || !prev.title.equals(safeTitle) || !prev.text.equals(safeText);
    }

    void removed(String key) {
        active.remove(key);
    }

    void clear() {
        active.clear();
    }
}
