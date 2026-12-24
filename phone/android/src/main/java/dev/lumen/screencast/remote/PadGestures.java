package dev.lumen.screencast.remote;

/**
 * Reads fingers on the touchpad as a laptop's touchpad does: one finger moves the pointer, a tap clicks, two fingers
 * scroll, a tap with two is a right click and with three a middle one. A finger that rests first, or comes back right
 * after a tap, drags. Plain Java: the view tells it of the fingers and of the time.
 */
public final class PadGestures {

    public static final String LEFT = "left";
    public static final String RIGHT = "right";
    public static final String MIDDLE = "middle";

    /** What the PC gets. */
    public interface Pad {
        void move(float dx, float dy);

        void scroll(float dx, float dy);

        void button(String button, boolean down);

        /** The finger holds something now: the phone gives a short buzz. */
        void held();
    }

    /** A tap is shorter than this, in milliseconds. */
    static final long TAP_MS = 220;
    /** A finger that rests this long starts to drag. */
    public static final long HOLD_MS = 450;
    /** A finger that comes back this soon after a tap drags. */
    static final long AGAIN_MS = 220;
    /** Points of finger travel to one notch of the wheel. */
    static final float NOTCH = 26;

    private final Pad pad;
    /** How far a finger may slip and still tap, in points. */
    private final float slop;

    private int fingers;
    private int most;
    private float x;
    private float y;
    private float travelled;
    private long since;
    private long tappedAt = Long.MIN_VALUE / 2;
    private boolean moved;
    private boolean dragging;

    public PadGestures(Pad pad, float slop) {
        this.pad = pad;
        this.slop = slop;
    }

    /** The first finger is down, at this place in points. */
    public void down(float x, float y, long now) {
        fingers = 1;
        most = 1;
        moved = false;
        travelled = 0;
        since = now;
        at(x, y);
        if (now - tappedAt < AGAIN_MS) drag();
    }

    /** There are this many fingers now; `x` and `y` are the middle of them. */
    public void fingers(int count, float x, float y) {
        fingers = count;
        most = Math.max(most, count);
        at(x, y);
    }

    /** The middle of the fingers moved. */
    public void move(float x, float y, long now) {
        float dx = x - this.x;
        float dy = y - this.y;
        if (!moved) {
            travelled = Math.max(travelled, (float) Math.hypot(dx, dy));
            // Until it is clear that this is no tap, the finger keeps its starting point.
            if (travelled < slop) return;
            moved = true;
            at(x, y);
            return;
        }
        at(x, y);
        if (fingers >= 2) {
            // The page follows the fingers, as on the phone.
            pad.scroll(-dx / NOTCH, -dy / NOTCH);
        } else if (most == 1 || dragging) {
            float speed = speed(dx, dy);
            pad.move(dx * speed, dy * speed);
        }
    }

    /** The finger rested for `HOLD_MS`; call it then, whatever happened since. */
    public void rested(long now) {
        if (fingers == 1 && most == 1 && !moved && !dragging && now - since >= HOLD_MS) {
            drag();
            pad.held();
        }
    }

    /** The last finger is up. */
    public void up(long now) {
        boolean tap = !moved && now - since < TAP_MS;
        if (dragging) {
            dragging = false;
            pad.button(LEFT, false);
            // Tapped twice: that drag was the second press of a double click.
            if (tap) tappedAt = now;
        } else if (tap) {
            String button = most == 1 ? LEFT : most == 2 ? RIGHT : MIDDLE;
            pad.button(button, true);
            pad.button(button, false);
            tappedAt = most == 1 ? now : Long.MIN_VALUE / 2;
        }
        fingers = 0;
    }

    /** Android took the fingers away: nothing stays pressed. */
    public void cancel() {
        if (dragging) pad.button(LEFT, false);
        dragging = false;
        fingers = 0;
        moved = true;
    }

    private void drag() {
        dragging = true;
        pad.button(LEFT, true);
    }

    private void at(float x, float y) {
        this.x = x;
        this.y = y;
    }

    /** Slow fingers aim, fast ones cross the screen. */
    private static float speed(float dx, float dy) {
        double step = Math.hypot(dx, dy);
        return (float) Math.min(4.2, 1.2 + step * 0.16);
    }
}
