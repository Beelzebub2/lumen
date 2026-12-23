package dev.lumen.screencast;

import java.util.Locale;

/**
 * Pure matching, freshness, and deduplication logic for system screenshot notifications.
 * Kept free of Android framework imports so it can run directly under JUnit.
 */
final class ScreenshotNotification {

    static final long MAX_AGE_MS = 60_000;
    static final long SAVE_GRACE_MS = 1_000;

    private ScreenshotNotification() {
    }

    /** Match the save time, never just the newest image in the directory. */
    static final class Files {
        private final long captureMs;
        private final long previousMs;
        private long closest = Long.MAX_VALUE;
        private String match;

        Files(long captureMs, long previousMs) {
            this.captureMs = captureMs;
            this.previousMs = previousMs;
        }

        void consider(String id, String name, String mime, long modifiedMs) {
            if (captureMs <= 0 || modifiedMs <= previousMs || name == null || !name.regionMatches(true, 0, "Screenshot", 0, 10)) return;
            if (!"image/jpeg".equals(mime) && !"image/png".equals(mime) && !"image/webp".equals(mime)) return;
            // Some providers round to seconds. The save can finish just after the notification.
            long delta = modifiedMs - captureMs;
            if (delta < -2_000 || delta > SAVE_GRACE_MS) return;
            long distance = Math.abs(delta);
            if (distance < closest) {
                closest = distance;
                match = id;
            } else if (distance == closest) {
                match = null;
            }
        }

        String match() {
            return match;
        }
    }

    static boolean matches(String pkg, String channelId, String template, boolean ongoing, boolean hasPicture) {
        if (ongoing || !hasPicture || pkg == null) return false;
        if (template != null && !template.isEmpty() && !template.contains("BigPictureStyle")) return false;
        String lowerPkg = pkg.toLowerCase(Locale.ROOT);
        String lowerChannel = channelId == null ? "" : channelId.toLowerCase(Locale.ROOT);
        if (lowerPkg.equals("com.samsung.android.app.smartcapture")) {
            return !lowerChannel.contains("record");
        }
        if (lowerPkg.equals("com.android.systemui")) {
            return lowerChannel.equals("scn") || lowerChannel.equals("scn_headsup") || lowerChannel.contains("screenshot");
        }
        switch (lowerPkg) {
            case "com.miui.screenshot":
            case "com.oplus.screenshot":
            case "com.oneplus.screenshot":
            case "com.coloros.screenshot":
            case "com.vivo.screenshot":
            case "com.huawei.screenshot":
            case "com.motorola.screenshoteditor":
                return !lowerChannel.contains("record");
            default:
                return false;
        }
    }

    static long captureTime(long whenMs, long postTimeMs) {
        return whenMs > 0 ? whenMs : postTimeMs;
    }

    static boolean isFresh(long whenMs, long postTimeMs, long nowMs) {
        long at = captureTime(whenMs, postTimeMs);
        return at > 0 && Math.abs(nowMs - at) <= MAX_AGE_MS;
    }

    static String dedupToken(String key, String pictureUri, long whenMs, long postTimeMs) {
        if (pictureUri != null && !pictureUri.isEmpty()) {
            return "uri:" + pictureUri;
        }
        return "time:" + (key == null ? "" : key) + ":" + whenMs + ":" + postTimeMs;
    }
}
