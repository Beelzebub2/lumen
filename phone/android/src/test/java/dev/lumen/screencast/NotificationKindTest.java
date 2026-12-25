package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

public class NotificationKindTest {

    private static String kind(String category, int call, boolean ongoing, boolean fullScreen, boolean progress, boolean clock) {
        return NotificationKind.of(category, null, call, ongoing, fullScreen, false, false, progress, clock);
    }

    @Test
    public void callsRingUntilTheyAreTaken() {
        assertEquals(NotificationKind.RINGING, kind("call", NotificationKind.CALL_INCOMING, true, true, false, false));
        assertEquals(NotificationKind.RINGING, kind("call", NotificationKind.CALL_SCREENING, true, false, false, true));
        assertEquals(NotificationKind.LIVE, kind("call", NotificationKind.CALL_ONGOING, true, true, false, true));
        // Apps from before CallStyle.
        assertEquals(NotificationKind.RINGING, kind("call", 0, true, true, false, false));
        assertEquals(NotificationKind.LIVE, kind("call", 0, true, false, false, false));
        assertEquals(NotificationKind.PLAIN, kind("missed_call", 0, false, false, false, false));
    }

    @Test
    public void onlyAnAlarmThatCoversTheScreenRings() {
        assertEquals(NotificationKind.RINGING, kind("alarm", 0, true, true, false, false));
        assertEquals(NotificationKind.PLAIN, kind("alarm", 0, false, false, false, false));
        assertEquals(NotificationKind.PLAIN, kind("msg", 0, false, true, false, false));
    }

    @Test
    public void playersAreToldOfElsewhere() {
        assertEquals(NotificationKind.ELSEWHERE, NotificationKind.of("transport", null, 0, false, false, true, false, false, false));
        assertEquals(NotificationKind.ELSEWHERE, NotificationKind.of(null, "android.app.Notification$MediaStyle", 0, true, false, false, false, false, false));
        assertEquals(NotificationKind.PLAIN, NotificationKind.of(null, "android.app.Notification$BigTextStyle", 0, false, false, false, false, false, false));
    }

    @Test
    public void thePhonesOwnCallsComeOnce() {
        assertEquals(NotificationKind.ELSEWHERE, NotificationKind.of("call", null, NotificationKind.CALL_INCOMING, true, true, false, true, false, true));
        assertEquals(NotificationKind.ELSEWHERE, NotificationKind.of("call", null, 0, true, false, false, true, false, false));
        // A call that was missed is news.
        assertEquals(NotificationKind.PLAIN, NotificationKind.of("missed_call", null, 0, false, false, false, true, false, false));
    }

    @Test
    public void whatRunsIsLiveOnlyWhenThereIsSomethingToSee() {
        assertEquals(NotificationKind.LIVE, kind("progress", 0, false, false, true, false));
        assertEquals(NotificationKind.LIVE, kind("navigation", 0, true, false, false, false));
        assertEquals(NotificationKind.LIVE, kind(null, 0, true, false, false, true));
        assertEquals(NotificationKind.PLAIN, kind("service", 0, true, false, false, false));
        assertEquals(NotificationKind.PLAIN, kind(null, 0, false, false, false, true));
    }

    @Test
    public void barsAreInPercent() {
        assertEquals(33, NotificationKind.percent(1, 3, false));
        assertEquals(100, NotificationKind.percent(7, 5, false));
        assertEquals(-1, NotificationKind.percent(0, 0, true));
        assertEquals(-2, NotificationKind.percent(0, 0, false));
    }
}
