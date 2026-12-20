package dev.lumen.screencast.control;

import java.text.BreakIterator;

/** Geometry and text rules for control from a PC. Free of Android classes, so they run in unit tests. */
final class ControlMath {

    /** How far scroll drags keep from the display's edges, which belong to system gestures. */
    private static final float EDGE_SHARE = 0.08f;
    private static final float EDGE_MIN_PX = 24f;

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

    /** The text of a text box after an edit, with the cursor's new place. */
    static final class TextChange {
        final String text;
        final int cursor;

        TextChange(String text, int cursor) {
            this.text = text;
            this.cursor = cursor;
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
     * What Backspace does: removes the selection, or the character before the cursor. Null when there is nothing
     * before the cursor.
     */
    static TextChange deleteBack(String current, int start, int end) {
        int[] selected = selection(current, start, end);
        int from = selected[0];
        int to = selected[1];
        if (from == to) {
            if (from == 0) return null;
            BreakIterator characters = BreakIterator.getCharacterInstance();
            characters.setText(current);
            int before = characters.preceding(from);
            from = before == BreakIterator.DONE ? 0 : before;
        }
        return new TextChange(current.substring(0, from) + current.substring(to), from);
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
