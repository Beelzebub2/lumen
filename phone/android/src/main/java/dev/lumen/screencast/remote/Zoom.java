package dev.lumen.screencast.remote;

/**
 * Where a PC's picture lies on the phone: all of it to begin with, and closer or moved as the fingers want. It never leaves
 * the space it has, unless that is larger than the picture. Plain Java, in pixels.
 */
public final class Zoom {

    static final float MOST = 6;

    private float spaceWidth;
    private float spaceHeight;
    private float pictureWidth;
    private float pictureHeight;
    /** The picture's size here when all of it shows. */
    private float width;
    private float height;
    private float factor = 1;
    private float left;
    private float top;

    /** There is this much space, and the PC's screen has this shape. What was in the middle stays there. */
    public void fit(float spaceWidth, float spaceHeight, float pictureWidth, float pictureHeight) {
        if (spaceWidth <= 0 || spaceHeight <= 0 || pictureWidth <= 0 || pictureHeight <= 0) return;
        boolean other = pictureWidth != this.pictureWidth || pictureHeight != this.pictureHeight;
        float middleX = known() && !other ? x(this.spaceWidth / 2) : 0.5f;
        float middleY = known() && !other ? y(this.spaceHeight / 2) : 0.5f;
        if (other) factor = 1;
        this.spaceWidth = spaceWidth;
        this.spaceHeight = spaceHeight;
        this.pictureWidth = pictureWidth;
        this.pictureHeight = pictureHeight;
        float scale = Math.min(spaceWidth / pictureWidth, spaceHeight / pictureHeight);
        width = pictureWidth * scale;
        height = pictureHeight * scale;
        left = spaceWidth / 2 - middleX * width * factor;
        top = spaceHeight / 2 - middleY * height * factor;
        keep();
    }

    /** The picture grows by `by` around this place, and moves along. */
    public void change(float by, float x, float y, float dx, float dy) {
        if (!known()) return;
        float after = Math.max(1, Math.min(MOST, factor * by));
        float grown = after / factor;
        left = x - (x - dx - left) * grown;
        top = y - (y - dy - top) * grown;
        factor = after;
        keep();
    }

    /** Moves the picture so that this place on the PC's screen is above `height`, as when the keyboard covers the rest. */
    public void show(float y, float height) {
        if (!known()) return;
        float at = top + y * this.height * factor;
        if (at > height) top -= at - height / 2;
    }

    /** Puts the picture back where it belongs once nothing covers it. */
    public void settle() {
        keep();
    }

    /** Whether a normalized point on the PC's screen lies inside the currently visible area. */
    public boolean visible(float normX, float normY, float visibleHeight) {
        if (!known()) return false;
        float vh = visibleHeight > 0 ? Math.min(spaceHeight, visibleHeight) : spaceHeight;
        float sx = left + normX * width * factor;
        float sy = top + normY * height * factor;
        return sx >= 0 && sx <= spaceWidth && sy >= 0 && sy <= vh;
    }

    public float viewCenterX() {
        return known() ? clamp01(x(spaceWidth / 2)) : 0.5f;
    }

    public float viewCenterY(float visibleHeight) {
        if (!known()) return 0.5f;
        float vh = visibleHeight > 0 ? Math.min(spaceHeight, visibleHeight) : spaceHeight;
        return clamp01(y(vh / 2));
    }

    /**
     * Moves the viewport so the pointer glides toward the middle and stays framed when zoomed in, clamping at the
     * picture's edges so the pointer can still reach every corner.
     */
    public void follow(float oldX, float oldY, float newX, float newY, float visibleHeight) {
        if (!known()) return;
        float vh = visibleHeight > 0 ? Math.min(spaceHeight, visibleHeight) : spaceHeight;
        left = followAxis(left, spaceWidth, width * factor, oldX, newX, true);
        boolean uncovered = vh >= spaceHeight;
        if (height * factor <= vh && !uncovered) {
            float at = top + newY * height * factor;
            if (at > vh) top -= at - vh / 2;
        } else {
            top = followAxis(top, vh, height * factor, oldY, newY, uncovered);
        }
    }

    private static float followAxis(float at, float space, float size, float oldNorm, float newNorm, boolean centerWhenFits) {
        if (size <= space) return centerWhenFits ? (space - size) / 2 : at;
        float before = at + oldNorm * size;
        float after = at + newNorm * size;
        float mid = space / 2;
        if (newNorm > oldNorm && after > mid) {
            float anchor = Math.max(mid, Math.min(space, before));
            at += anchor - after;
        } else if (newNorm < oldNorm && after < mid) {
            float anchor = Math.min(mid, Math.max(0, before));
            at += anchor - after;
        }
        return Math.max(space - size, Math.min(0, at));
    }

    private static float clamp01(float value) {
        return Math.max(0f, Math.min(1f, value));
    }

    public boolean known() {
        return width > 0 && height > 0;
    }

    /** This place as a part of the PC's screen: 0 to 1 from its left, or less and more beside it. */
    public float x(float place) {
        return (place - left) / (width * factor);
    }

    public float y(float place) {
        return (place - top) / (height * factor);
    }

    public float left() {
        return left;
    }

    public float top() {
        return top;
    }

    public float width() {
        return width;
    }

    public float height() {
        return height;
    }

    public float factor() {
        return factor;
    }

    /** How many pixels here one of the PC's takes. */
    public float scale() {
        return known() ? width * factor / pictureWidth : 1;
    }

    private void keep() {
        left = within(left, spaceWidth, width * factor);
        top = within(top, spaceHeight, height * factor);
    }

    private static float within(float at, float space, float size) {
        if (size <= space) return (space - size) / 2;
        return Math.max(space - size, Math.min(0, at));
    }
}
