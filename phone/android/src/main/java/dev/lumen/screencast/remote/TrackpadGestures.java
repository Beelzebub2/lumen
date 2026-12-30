package dev.lumen.screencast.remote;

/**
 * Reads fingers on a PC's screen as a trackpad: one finger moves the pointer relative to where it is, a tap clicks,
 * resting or double-tap-and-drag drags, two fingers tap for a right click, scroll in parallel, or pinch to zoom, and
 * three fingers tap for a middle click or pan the zoomed screen. Plain Java: all coordinates are in points.
 */
public final class TrackpadGestures {

    /** What the PC or viewport gets. */
    public interface Pad {
        void move(float dx, float dy);

        void scroll(float dx, float dy);

        void button(String button, boolean down);

        void zoom(float factor, float x, float y, float dx, float dy);

        /** The finger holds something now: the phone gives a short buzz. */
        void held();
    }

    static final long TAP_MS = 250;
    public static final long HOLD_MS = 450;
    static final long AGAIN_MS = 250;
    static final float NOTCH = 20;
    private static final float APART = 20;
    private static final float ZOOM_SLOP = 16;

    private enum TwoMode { UNDECIDED, SCROLL, ZOOM }

    private final Pad pad;
    /** How far a finger may slip and still tap, in points. */
    private final float slop;

    private int fingers;
    private int most;
    private float x;
    private float y;
    private float apart;
    private float twoStartX;
    private float twoStartY;
    private float twoStartApart;
    private TwoMode twoMode = TwoMode.UNDECIDED;
    private float travelled;
    private double velEma;
    private long since;
    private long lastMoveAt;
    private long tappedAt = Long.MIN_VALUE / 2;
    private boolean moved;
    private boolean dragging;

    public TrackpadGestures(Pad pad, float slop) {
        this.pad = pad;
        this.slop = slop;
    }

    /** The first finger is down, at this place in points. */
    public void down(float x, float y, long now) {
        fingers = 1;
        most = 1;
        moved = false;
        travelled = 0;
        velEma = 0;
        twoMode = TwoMode.UNDECIDED;
        since = now;
        lastMoveAt = now;
        at(x, y);
        if (now - tappedAt < AGAIN_MS) drag();
    }

    /** There are this many fingers now; `x` and `y` are the middle of them, and `apart` is the span of the first two. */
    public void fingers(int count, float x, float y, float apart) {
        if (count >= 2 && dragging) {
            dragging = false;
            pad.button(PadGestures.LEFT, false);
        }
        fingers = count;
        most = Math.max(most, count);
        twoMode = TwoMode.UNDECIDED;
        twoStartX = x;
        twoStartY = y;
        twoStartApart = apart;
        this.apart = apart;
        at(x, y);
    }

    /** The fingers moved. */
    public void move(float x, float y, float apart, long now) {
        if (fingers == 1) {
            float dx = x - this.x;
            float dy = y - this.y;
            if (!moved) {
                float dist = (float) Math.hypot(dx, dy);
                travelled = Math.max(travelled, dist);
                if (travelled < slop) return;
                moved = true;
                long elapsedMs = now - lastMoveAt;
                lastMoveAt = now;
                at(x, y);
                if (most == 1 || dragging) {
                    // Emit only the residual motion past slop so the pointer starts moving without a dead frame.
                    float residual = dist - slop;
                    if (residual > 0.01f) {
                        float frac = residual / dist;
                        float rx = dx * frac;
                        float ry = dy * frac;
                        float speed = speed(rx, ry, elapsedMs);
                        pad.move(rx * speed, ry * speed);
                    }
                }
                return;
            }
            long elapsedMs = now - lastMoveAt;
            lastMoveAt = now;
            at(x, y);
            if (most == 1 || dragging) {
                float speed = speed(dx, dy, elapsedMs);
                pad.move(dx * speed, dy * speed);
            }
            return;
        }
        if (fingers == 2) {
            if (twoMode == TwoMode.UNDECIDED) {
                float apartDelta = Math.abs(apart - twoStartApart);
                float panDist = (float) Math.hypot(x - twoStartX, y - twoStartY);
                if (apartDelta >= ZOOM_SLOP && twoStartApart > APART && apart > APART) {
                    twoMode = TwoMode.ZOOM;
                    moved = true;
                } else if (panDist >= slop) {
                    twoMode = TwoMode.SCROLL;
                    moved = true;
                } else {
                    return;
                }
                this.apart = apart;
                at(x, y);
                return;
            }
            if (twoMode == TwoMode.ZOOM) {
                float factor = this.apart > APART && apart > APART ? apart / this.apart : 1f;
                pad.zoom(factor, x, y, x - this.x, y - this.y);
            } else {
                pad.scroll(-(x - this.x) / NOTCH, -(y - this.y) / NOTCH);
            }
            this.apart = apart;
            at(x, y);
            return;
        }
        if (fingers >= 3) {
            if (!moved) {
                if (Math.hypot(x - twoStartX, y - twoStartY) < slop) return;
                moved = true;
                at(x, y);
                return;
            }
            pad.zoom(1f, x, y, x - this.x, y - this.y);
            at(x, y);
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
            pad.button(PadGestures.LEFT, false);
            if (tap) tappedAt = now;
        } else if (tap) {
            String button = most == 1 ? PadGestures.LEFT : most == 2 ? PadGestures.RIGHT : PadGestures.MIDDLE;
            pad.button(button, true);
            pad.button(button, false);
            tappedAt = most == 1 ? now : Long.MIN_VALUE / 2;
        }
        fingers = 0;
        twoMode = TwoMode.UNDECIDED;
    }

    /** Android took the fingers away: nothing stays pressed. */
    public void cancel() {
        if (dragging) pad.button(PadGestures.LEFT, false);
        dragging = false;
        fingers = 0;
        moved = true;
        twoMode = TwoMode.UNDECIDED;
    }

    private void drag() {
        dragging = true;
        pad.button(PadGestures.LEFT, true);
    }

    private void at(float x, float y) {
        this.x = x;
        this.y = y;
    }

    /** EMA-smoothed precision-to-flick curve so 60Hz, 120Hz, and 240Hz touch jitter never spikes cursor speed. */
    private float speed(float dx, float dy, long elapsedMs) {
        double dtSec = Math.max(0.004, Math.min(0.080, elapsedMs / 1000.0));
        double raw = Math.hypot(dx, dy) / dtSec; // dp/s
        if (elapsedMs > 80 || velEma == 0) {
            velEma = raw;
        } else {
            velEma = velEma * 0.6 + raw * 0.4;
        }
        if (velEma < 40.0) {
            return 0.85f;
        }
        return (float) Math.min(3.5, 0.85 + (velEma - 40.0) / 360.0);
    }
}
