package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class ScreenshotNotificationTest {

    private static final String BIG_PICTURE = "android.app.Notification$BigPictureStyle";

    @Test
    public void matchesKnownScreenshotNotifications() {
        assertTrue(ScreenshotNotification.matches("com.samsung.android.app.smartcapture", "samsung_capture", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.android.systemui", "SCN", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.android.systemui", "SCN_HEADSUP", null, false, true));
        assertTrue(ScreenshotNotification.matches("com.android.systemui", "screenshot_channel", "", false, true));
        assertTrue(ScreenshotNotification.matches("com.miui.screenshot", "capture", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.oplus.screenshot", "default", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.oneplus.screenshot", "screenshot", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.coloros.screenshot", "capture", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.vivo.screenshot", "capture", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.huawei.screenshot", "capture", BIG_PICTURE, false, true));
        assertTrue(ScreenshotNotification.matches("com.motorola.screenshoteditor", "capture", BIG_PICTURE, false, true));
    }

    @Test
    public void rejectsNonScreenshotAndInvalidNotifications() {
        assertFalse(ScreenshotNotification.matches("com.samsung.android.app.smartcapture", "samsung_capture", BIG_PICTURE, true, true));
        assertFalse(ScreenshotNotification.matches("com.samsung.android.app.smartcapture", "samsung_capture", BIG_PICTURE, false, false));
        assertFalse(ScreenshotNotification.matches("com.samsung.android.app.smartcapture", "samsung_capture", "android.app.Notification$BigTextStyle", false, true));
        assertFalse(ScreenshotNotification.matches("com.samsung.android.app.smartcapture", "screen_recorder", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.miui.screenshot", "recording", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.android.systemui", "BAT", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.android.systemui", "INSIGNIFICANT", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.whatsapp", "group_chat", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.instagram.android", "direct", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches("com.google.android.apps.photos", "memories", BIG_PICTURE, false, true));
        assertFalse(ScreenshotNotification.matches(null, "samsung_capture", BIG_PICTURE, false, true));
    }

    @Test
    public void checksFreshnessWithinWindow() {
        long now = 1_000_000L;
        assertTrue(ScreenshotNotification.isFresh(now - 5_000L, now - 10_000L, now));
        assertTrue(ScreenshotNotification.isFresh(now - ScreenshotNotification.MAX_AGE_MS, now, now));
        assertFalse(ScreenshotNotification.isFresh(now - ScreenshotNotification.MAX_AGE_MS - 1L, now, now));
        assertTrue(ScreenshotNotification.isFresh(0L, now - 1_000L, now));
        assertFalse(ScreenshotNotification.isFresh(0L, now - ScreenshotNotification.MAX_AGE_MS - 1L, now));
        assertTrue(ScreenshotNotification.isFresh(0L, 0L, now));
    }

    @Test
    public void dedupTokenPrefersUriAndFallsBackToTime() {
        String uri = "content://com.android.bitmapoffload/bitmaps/31";
        assertEquals("uri:" + uri, ScreenshotNotification.dedupToken("0|pkg|5755", uri, 100L, 200L));
        assertEquals("time:0|pkg|5755:100:200", ScreenshotNotification.dedupToken("0|pkg|5755", null, 100L, 200L));
        assertEquals("time:0|pkg|5755:100:200", ScreenshotNotification.dedupToken("0|pkg|5755", "", 100L, 200L));
        assertEquals("time::100:200", ScreenshotNotification.dedupToken(null, null, 100L, 200L));
    }
}
