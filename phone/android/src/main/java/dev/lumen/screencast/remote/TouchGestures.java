package dev.lumen.screencast.remote;

/**
 * Reads fingers on a PC's screen as on the phone's own: a tap clicks where it lands, a finger that moves scrolls, one that
 * rests is a right click, and drags when it moves after that. Two fingers zoom and move the picture; the PC hears nothing
 * of those. Plain Java: the view tells it of the fingers and of the time, all in points.
 */
public final class TouchGestures {

    /** What it comes to. Places are those of the fingers. */
    public interface Screen {
        /** The PC's pointer goes here. */
        void point(float x, float y);

        void button(String button, boolean down);

        /** Turns the wheel by so many notches; down and right are positive. */
        void scroll(float dx, float dy);

        /** The picture grows by this factor around a place, and moves along by so many points. */
        void zoom(float factor, float x, float y, float dx, float dy);

        /** The finger holds something now: the phone gives a short buzz. */
        void held();
    }

    /** A finger that rests this long holds. */
    public static final long HOLD_MS = 450;
    /** A tap this soon after another, and this close to it, makes a double click. */
    static final long AGAIN_MS = 320;
    static final float NEAR = 28;
    /** Fingers closer together than this say nothing about the zoom. */
    private static final float APART = 20;

    private enum Doing { NOTHING, WAITS, SCROLLS, HOLDS, DRAGS, ZOOMS }

    private final Screen screen;
    /** How far a finger may slip and still tap. */
    private final float slop;
    /** How far a finger goes for one notch of the wheel. */
    private float notch = 26;

    private Doing doing = Doing.NOTHING;
    private float startX;
    private float startY;
    private float x;
    private float y;
    private float apart;
    private long since;
    private long tappedAt = Long.MIN_VALUE / 2;
    private float tappedX;
    private float tappedY;

    public TouchGestures(Screen screen, float slop) {
        this.screen = screen;
        this.slop = slop;
    }

    /** So that what scrolls stays under the finger, whatever the zoom. */
    public void setNotch(float points) {
        notch = Math.max(12, points);
    }

    /** The first finger is down. */
    public void down(float x, float y, long now) {
        doing = Doing.WAITS;
        since = now;
        startX = x;
        startY = y;
        at(x, y);
    }

    /** There are two fingers or more now, with this place in the middle of them and this far apart. */
    public void two(float x, float y, float apart) {
        // One that was dragging lets go: two fingers never hold anything.
        if (doing == Doing.DRAGS) screen.button(PadGestures.LEFT, false);
        doing = Doing.ZOOMS;
        this.apart = apart;
        at(x, y);
    }

    /** Two fingers moved. */
    public void moveTwo(float x, float y, float apart) {
        if (doing != Doing.ZOOMS) return;
        float factor = this.apart > APART && apart > APART ? apart / this.apart : 1;
        screen.zoom(factor, x, y, x - this.x, y - this.y);
        this.apart = apart;
        at(x, y);
    }

    /** One finger moved. What is left of two does nothing until it is up. */
    public void move(float x, float y) {
        if (doing == Doing.WAITS || doing == Doing.HOLDS) {
            if (Math.hypot(x - startX, y - startY) < slop) return;
            // Where the finger began is what it meant.
            screen.point(startX, startY);
            if (doing == Doing.HOLDS) {
                screen.button(PadGestures.LEFT, true);
                doing = Doing.DRAGS;
            } else {
                // What was travelled until now was only to find out what the finger wants.
                doing = Doing.SCROLLS;
                at(x, y);
                return;
            }
        }
        if (doing == Doing.DRAGS) {
            screen.point(x, y);
        } else if (doing == Doing.SCROLLS) {
            screen.scroll((this.x - x) / notch, (this.y - y) / notch);
        }
        at(x, y);
    }

    /** The finger rested for `HOLD_MS`; call it then, whatever happened since. */
    public void rested(long now) {
        if (doing == Doing.WAITS && now - since >= HOLD_MS) {
            doing = Doing.HOLDS;
            screen.held();
        }
    }

    /** The last finger is up. */
    public void up(long now) {
        if (doing == Doing.DRAGS) {
            screen.button(PadGestures.LEFT, false);
        } else if (doing == Doing.HOLDS) {
            screen.point(startX, startY);
            click(PadGestures.RIGHT);
        } else if (doing == Doing.WAITS) {
            tap(now);
        }
        doing = Doing.NOTHING;
    }

    /** Android took the fingers away: nothing stays pressed. */
    public void cancel() {
        if (doing == Doing.DRAGS) screen.button(PadGestures.LEFT, false);
        doing = Doing.NOTHING;
    }

    private void tap(long now) {
        boolean again = now - tappedAt < AGAIN_MS && Math.hypot(startX - tappedX, startY - tappedY) < NEAR;
        if (again) {
            // A PC takes two clicks for a double one only when both are in the same place.
            screen.point(tappedX, tappedY);
            tappedAt = Long.MIN_VALUE / 2;
        } else {
            screen.point(startX, startY);
            tappedAt = now;
            tappedX = startX;
            tappedY = startY;
        }
        click(PadGestures.LEFT);
    }

    private void click(String button) {
        screen.button(button, true);
        screen.button(button, false);
    }

    private void at(float x, float y) {
        this.x = x;
        this.y = y;
    }
}
