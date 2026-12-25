package dev.lumen.screencast;

/**
 * What sort of notification it is, from what Android says about it: that decides where a PC shows it, and for how long.
 * Kept free of Android framework imports so it can run directly under JUnit. The names are the ones Rust knows.
 */
final class NotificationKind {

    /** It comes once, to be read. */
    static final String PLAIN = "plain";
    /** A call or an alarm that rings now. */
    static final String RINGING = "ringing";
    /** It goes on for a while: a call, a download, a timer, directions. */
    static final String LIVE = "live";
    /** PCs hear of it another way: a player from PhoneMedia, and the phone's own calls from PhoneCalls. No PC gets it. */
    static final String ELSEWHERE = "elsewhere";

    /** Notification.CallStyle's kinds of call; 0 for a notification without that style. */
    static final int CALL_INCOMING = 1;
    static final int CALL_ONGOING = 2;
    static final int CALL_SCREENING = 3;

    private NotificationKind() {
    }

    /**
     * @param fullScreen it wants to cover the screen, as calls and alarms do while they ring
     * @param media it controls something that plays
     * @param told PhoneCalls tells of this app's calls
     * @param progress it has a bar that is not full yet
     * @param clock it counts the time
     */
    static String of(String category, String template, int call, boolean ongoing, boolean fullScreen, boolean media, boolean told, boolean progress,
        boolean clock) {
        String kind = category == null ? "" : category;
        if (media || (template != null && (template.endsWith("MediaStyle") || template.endsWith("MediaCustomViewStyle")))) return ELSEWHERE;
        boolean calls = call != 0 || kind.equals("call");
        if (calls && told) return ELSEWHERE;
        // Before CallStyle, only a call that rings asked for the screen.
        if (call == CALL_INCOMING || call == CALL_SCREENING || (calls && call == 0 && fullScreen)) return RINGING;
        if (kind.equals("alarm") && fullScreen) return RINGING;
        if (progress) return LIVE;
        if (!ongoing) return PLAIN;
        if (calls || clock) return LIVE;
        switch (kind) {
            case "navigation":
            case "stopwatch":
            case "workout":
            case "location_sharing":
                return LIVE;
            default:
                return PLAIN;
        }
    }

    /** How far along it is in percent, -1 when it does not say, -2 without a bar. */
    static int percent(int progress, int max, boolean indeterminate) {
        if (indeterminate) return -1;
        if (max <= 0) return -2;
        return (int) Math.round(100.0 * Math.max(0, Math.min(progress, max)) / max);
    }
}
