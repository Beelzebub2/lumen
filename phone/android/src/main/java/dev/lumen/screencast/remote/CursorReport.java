package dev.lumen.screencast.remote;

/** Consumes each native screen/cursor report once, even when the complete state is read repeatedly. */
final class CursorReport {
    private long seen;

    boolean take(long report) {
        if (report <= seen) return false;
        seen = report;
        return true;
    }
}
