package dev.lumen.screencast.control;

import java.text.BreakIterator;

/** Geometry and text rules for control from a PC. Free of Android classes, so they run in unit tests. */
final class ControlMath {

    /** How far scroll drags keep from the display's edges, which belong to system gestures. */
    private static final float EDGE_SHARE = 0.08f;
    private static final float EDGE_MIN_PX = 24f;
    /** Android may round the size of what is shared a little differently than the display's. */
    private static final float SIZE_SLACK = 0.02f;

    private ControlMath() {
    }

    /** A point on the phone's display, in pixels. */
    static final class Spot {
        final float x;
        final float y;

        Spot(float x, float y) {
            this.x = x;
            this.y = y;
        }
    }

    /** A finger's way across the display. */
    static final class Drag {
        final Spot from;
        final Spot to;

        Drag(Spot from, Spot to) {
            this.from = from;
            this.to = to;
        }
    }

    /**
     * The text of a text box after an edit, with the cursor's new place. What lies between the anchor and the cursor is
     * selected; the cursor is the end that the arrow keys move, and can come before the anchor.
     */
    static final class TextChange {
        final String text;
        final int anchor;
        final int cursor;

        TextChange(String text, int cursor) {
            this(text, cursor, cursor);
        }

        TextChange(String text, int anchor, int cursor) {
            this.text = text;
            this.anchor = anchor;
            this.cursor = cursor;
        }

        int start() {
            return Math.min(anchor, cursor);
        }

        int end() {
            return Math.max(anchor, cursor);
        }
    }

    /**
     * Maps a place the viewer sends, 0 to 1 across and down the picture, onto a width x height display. Null for
     * values that are not numbers.
     */
    static Spot toDisplay(double x, double y, int width, int height) {
        if (!Double.isFinite(x) || !Double.isFinite(y) || width <= 0 || height <= 0) return null;
        return new Spot(
            clamp((float) (clamp(x, 0, 1) * width), 0, width - 1),
            clamp((float) (clamp(y, 0, 1) * height), 0, height - 1));
    }

    /**
     * Whether what is shared covers the display, whichever way each is turned: the whole screen, or one app that fills
     * it. An app in split screen or a window of its own doesn't.
     */
    static boolean fills(int width, int height, int displayWidth, int displayHeight) {
        return near(Math.min(width, height), Math.min(displayWidth, displayHeight))
            && near(Math.max(width, height), Math.max(displayWidth, displayHeight));
    }

    private static boolean near(int shared, int display) {
        return Math.abs(shared - display) <= display * SIZE_SLACK;
    }

    /**
     * A mouse-wheel scroll as a finger drag on a width x height display. dx and dy are how far the content should
     * move, in pixels, positive for scrolling right and down (the finger moves the other way). Apps start
     * scrolling only once a finger has moved `slop` pixels, and then scroll by the rest, so the drag is that much
     * longer. The drag starts near `at` and is moved and shortened as needed to stay clear of the edges. Null when
     * there is nothing to move.
     */
    static Drag scrollDrag(Spot at, float dx, float dy, int width, int height, float slop) {
        if (width <= 0 || height <= 0 || !Float.isFinite(dx) || !Float.isFinite(dy)) return null;
        float length = (float) Math.hypot(dx, dy);
        if (length < 1f) return null;
        float stretch = (length + Math.max(slop, 0f)) / length;
        float[] across = axis(at.x, -dx * stretch, width);
        float[] down = axis(at.y, -dy * stretch, height);
        if (Math.abs(across[1] - across[0]) < 1f && Math.abs(down[1] - down[0]) < 1f) return null;
        return new Drag(new Spot(across[0], down[0]), new Spot(across[1], down[1]));
    }

    private static float[] axis(float at, float travel, float size) {
        float margin = Math.min(Math.max(EDGE_MIN_PX, size * EDGE_SHARE), size / 2);
        float room = Math.max(size - 2 * margin, 0f);
        float move = clamp(travel, -room, room);
        float lowest = margin - Math.min(move, 0f);
        float highest = size - margin - Math.max(move, 0f);
        float start = lowest <= highest ? clamp(at, lowest, highest) : size / 2;
        return new float[] { start, start + move };
    }

    /**
     * Puts `typed` in place of the selection from start to end (the cursor when they are equal). A selection
     * Android does not report (negative values) means the end of the text.
     */
    static TextChange insert(String current, int start, int end, String typed) {
        int[] selected = selection(current, start, end);
        return new TextChange(current.substring(0, selected[0]) + typed + current.substring(selected[1]), selected[0] + typed.length());
    }

    /**
     * What Backspace does: removes the selection, or the character before the cursor, or the word with `word`. Null
     * when there is nothing before the cursor.
     */
    static TextChange deleteBack(String current, int start, int end, boolean word) {
        int[] selected = selection(current, start, end);
        int from = selected[0] == selected[1] ? before(current, selected[0], word) : selected[0];
        return without(current, from, selected[1]);
    }

    /** What Delete does: like Backspace, for what comes after the cursor. */
    static TextChange deleteForward(String current, int start, int end, boolean word) {
        int[] selected = selection(current, start, end);
        int to = selected[0] == selected[1] ? after(current, selected[1], word) : selected[1];
        return without(current, selected[0], to);
    }

    private static TextChange without(String current, int from, int to) {
        return from == to ? null : new TextChange(current.substring(0, from) + current.substring(to), from);
    }

    /**
     * Moves the cursor as the key does on a PC, or null for other keys. With `extend` (Shift) the anchor stays, which
     * selects what the cursor passes; with `far` (Ctrl) it goes by words, and to the ends of the text instead of the
     * line's. Lines are those of the text itself: how the box wraps them is not known here.
     */
    static TextChange move(String current, int anchor, int cursor, String key, boolean extend, boolean far) {
        if (anchor < 0 || cursor < 0) anchor = cursor = current.length();
        anchor = Math.min(anchor, current.length());
        cursor = Math.min(cursor, current.length());
        boolean leaves = anchor != cursor && !extend;
        int to;
        switch (key) {
            // Without Shift, an arrow leaves the selection at its end on that side.
            case "left": to = leaves && !far ? Math.min(anchor, cursor) : before(current, cursor, far); break;
            case "right": to = leaves && !far ? Math.max(anchor, cursor) : after(current, cursor, far); break;
            case "up": to = lineUp(current, cursor); break;
            case "down": to = lineDown(current, cursor); break;
            case "line_start": to = far ? 0 : lineStart(current, cursor); break;
            case "line_end": to = far ? current.length() : lineEnd(current, cursor); break;
            case "select_all": return new TextChange(current, 0, current.length());
            default: return null;
        }
        return new TextChange(current, extend ? anchor : to, to);
    }

    /**
     * Where the last change left the cursor, when the box still shows that change's text and selection: Android reports
     * a selection only from its start to its end, and the person may have been selecting backwards.
     */
    static TextChange resume(TextChange last, String shown, int start, int end) {
        if (last != null && last.text.equals(shown) && last.start() == start && last.end() == end) return last;
        return new TextChange(shown, start, end);
    }

    private static int before(String text, int at, boolean word) {
        if (at == 0) return 0;
        if (!word) {
            BreakIterator characters = BreakIterator.getCharacterInstance();
            characters.setText(text);
            int before = characters.preceding(at);
            return before == BreakIterator.DONE ? 0 : before;
        }
        while (at > 0 && !inWord(text.codePointBefore(at))) at -= Character.charCount(text.codePointBefore(at));
        while (at > 0 && inWord(text.codePointBefore(at))) at -= Character.charCount(text.codePointBefore(at));
        return at;
    }

    private static int after(String text, int at, boolean word) {
        int length = text.length();
        if (at >= length) return length;
        if (!word) {
            BreakIterator characters = BreakIterator.getCharacterInstance();
            characters.setText(text);
            int after = characters.following(at);
            return after == BreakIterator.DONE ? length : after;
        }
        while (at < length && inWord(text.codePointAt(at))) at += Character.charCount(text.codePointAt(at));
        while (at < length && !inWord(text.codePointAt(at))) at += Character.charCount(text.codePointAt(at));
        return at;
    }

    private static boolean inWord(int character) {
        int type = Character.getType(character);
        return Character.isLetterOrDigit(character) || character == '_'
            || type == Character.NON_SPACING_MARK || type == Character.COMBINING_SPACING_MARK;
    }

    private static int lineStart(String text, int at) {
        return text.lastIndexOf('\n', at - 1) + 1;
    }

    private static int lineEnd(String text, int at) {
        int end = text.indexOf('\n', at);
        return end < 0 ? text.length() : end;
    }

    /** The same place on the line above, or the start of the text on the first line. */
    private static int lineUp(String text, int at) {
        int start = lineStart(text, at);
        if (start == 0) return 0;
        return within(text, lineStart(text, start - 1), at - start);
    }

    /** The same place on the line below, or the end of the text on the last line. */
    private static int lineDown(String text, int at) {
        int end = lineEnd(text, at);
        if (end == text.length()) return end;
        return within(text, end + 1, at - lineStart(text, at));
    }

    /** `column` places into the line that starts at `start`, never in the middle of a character. */
    private static int within(String text, int start, int column) {
        int at = Math.min(start + column, lineEnd(text, start));
        BreakIterator characters = BreakIterator.getCharacterInstance();
        characters.setText(text);
        return at == text.length() || characters.isBoundary(at) ? at : characters.preceding(at);
    }

    private static int[] selection(String current, int start, int end) {
        if (start < 0 || end < 0) return new int[] { current.length(), current.length() };
        int a = Math.min(start, current.length());
        int b = Math.min(end, current.length());
        return new int[] { Math.min(a, b), Math.max(a, b) };
    }

    private static float clamp(float value, float low, float high) {
        return Math.max(low, Math.min(high, value));
    }

    private static double clamp(double value, double low, double high) {
        return Math.max(low, Math.min(high, value));
    }
}
