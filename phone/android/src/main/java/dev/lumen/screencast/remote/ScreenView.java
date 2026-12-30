package dev.lumen.screencast.remote;

import android.annotation.SuppressLint;
import android.content.Context;
import android.os.SystemClock;
import android.view.Choreographer;
import android.view.HapticFeedbackConstants;
import android.view.MotionEvent;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.widget.FrameLayout;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.R;

/** A PC's picture, which libLumen.so draws, under the fingers that touch it. */
@SuppressLint("ViewConstructor")
final class ScreenView extends FrameLayout implements SurfaceHolder.Callback {

    /** One notch of the wheel moves a page on the PC by about this many of its pixels. */
    private static final float PIXELS_A_NOTCH = 72;

    private final Zoom zoom = new Zoom();
    private final SurfaceView picture;
    private final Fingers fingers;
    private String screenId = "";
    private int deskWidth;
    private int deskHeight;
    private int pictureWidth;
    private int pictureHeight;
    /** How much the keyboard covers from below. */
    private int covered;
    private int layWidth = -1;
    private int layHeight = -1;
    private float layLeft = Float.NaN;
    private float layTop = Float.NaN;
    private float layFactor = Float.NaN;

    ScreenView(Context context, PcKeys keys) {
        super(context);
        picture = new SurfaceView(context);
        picture.getHolder().addCallback(this);
        picture.setPivotX(0);
        picture.setPivotY(0);
        addView(picture, new LayoutParams(1, 1));
        fingers = new Fingers(context, keys);
        addView(fingers, new LayoutParams(-1, -1));
    }

    /** The PC's picture has this size. */
    void sized(int width, int height) {
        pictureWidth = width;
        pictureHeight = height;
        fit();
    }

    /** The active PC screen and its native size; syncs pointer to reported PC cursor or centre on screen switch. */
    void screen(String id, int width, int height, float cursorX, float cursorY) {
        if (width > 0 && height > 0) {
            deskWidth = width;
            deskHeight = height;
        }
        boolean hasCursor = !Float.isNaN(cursorX) && !Float.isNaN(cursorY)
            && cursorX >= 0f && cursorX <= 1f && cursorY >= 0f && cursorY <= 1f;
        if (id != null && !id.isEmpty() && !id.equals(screenId)) {
            screenId = id;
            if (hasCursor) {
                fingers.syncPointer(cursorX, cursorY);
            } else {
                fingers.resetPointer();
            }
        } else if (hasCursor) {
            fingers.syncPointer(cursorX, cursorY);
        }
    }

    void clearPendingMotion() {
        fingers.clearPending();
    }

    private float visibleHeight() {
        return covered > 0 ? Math.max(1f, getHeight() - covered) : getHeight();
    }

    /** Draws from now on: a session begins only after the surface is there, or the other way round. */
    void draw() {
        if (picture.getHolder().getSurface().isValid()) Bridge.deskSurface(picture.getHolder().getSurface());
    }

    void keyboard() {
        fingers.keyboard();
    }

    void hideKeyboard() {
        fingers.hideKeyboard();
    }

    void release() {
        fingers.release();
    }

    void setTrackpad(boolean on) {
        fingers.setTrackpad(on);
    }

    /** The keyboard covers this much from below: what was touched last stays in sight. */
    void cover(int height) {
        if (covered == height) return;
        covered = height;
        if (height > 0) {
            zoom.show(fingers.lastY, getHeight() - height);
        } else {
            zoom.settle();
        }
        lay();
    }

    @Override
    protected void onSizeChanged(int width, int height, int oldWidth, int oldHeight) {
        super.onSizeChanged(width, height, oldWidth, oldHeight);
        // Not while the views are being laid out.
        post(this::fit);
    }

    private void fit() {
        zoom.fit(getWidth(), getHeight(), pictureWidth, pictureHeight);
        lay();
    }

    private void lay() {
        if (!zoom.known()) return;
        int width = Math.max(1, Math.round(zoom.width()));
        int height = Math.max(1, Math.round(zoom.height()));
        float left = zoom.left();
        float top = zoom.top();
        float factor = zoom.factor();
        if (width == layWidth && height == layHeight && left == layLeft && top == layTop && factor == layFactor) {
            return;
        }
        if (width != layWidth || height != layHeight) {
            LayoutParams place = (LayoutParams) picture.getLayoutParams();
            place.width = width;
            place.height = height;
            picture.setLayoutParams(place);
            layWidth = width;
            layHeight = height;
        }
        if (left != layLeft) {
            picture.setTranslationX(left);
            layLeft = left;
        }
        if (top != layTop) {
            picture.setTranslationY(top);
            layTop = top;
        }
        if (factor != layFactor) {
            picture.setScaleX(factor);
            picture.setScaleY(factor);
            layFactor = factor;
        }
        fingers.touch.setNotch(PIXELS_A_NOTCH * zoom.scale() / getResources().getDisplayMetrics().density);
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        Bridge.deskSurface(holder.getSurface());
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        // Returns once nothing draws on the surface any more, as Android asks.
        Bridge.deskSurface(null);
    }

    /** Lies over the picture, reads the fingers on it, and is what the phone's keyboard writes into. */
    private final class Fingers extends TypingView implements TouchGestures.Screen, TrackpadGestures.Pad {

        private final float density = getResources().getDisplayMetrics().density;
        private final TouchGestures touch = new TouchGestures(this, 8);
        private final TrackpadGestures pad = new TrackpadGestures(this, 4);
        private final PcKeys keys;
        private boolean trackpad;
        private final Runnable rest = () -> {
            long now = SystemClock.uptimeMillis();
            if (trackpad) {
                pad.rested(now);
            } else {
                touch.rested(now);
            }
        };
        /** Where on the PC's screen the finger was last. */
        private float lastX = 0.5f;
        private float lastY = 0.5f;
        private boolean moved;
        private float moveX;
        private float moveY;
        private float scrollX;
        private float scrollY;
        private boolean waiting;
        private float flingVx;
        private float flingVy;
        private long lastScrollMs;
        private long lastFlingNs;
        private boolean flinging;
        private final Choreographer.FrameCallback flingStep = this::stepFling;

        Fingers(Context context, PcKeys keys) {
            super(context, keys);
            this.keys = keys;
            setContentDescription(context.getString(R.string.desk_picture));
        }

        void resetPointer() {
            lastX = 0.5f;
            lastY = 0.5f;
            clearPending();
        }

        void syncPointer(float x, float y) {
            lastX = x;
            lastY = y;
            clearPending();
        }

        void clearPending() {
            stopFling();
            moved = false;
            moveX = moveY = 0;
            scrollX = scrollY = 0;
        }

        void setTrackpad(boolean on) {
            if (trackpad == on) return;
            stopFling();
            release();
            trackpad = on;
        }

        private void stopFling() {
            if (flinging) {
                Choreographer.getInstance().removeFrameCallback(flingStep);
                flinging = false;
            }
            flingVx = flingVy = 0;
        }

        private void maybeStartFling() {
            long age = SystemClock.uptimeMillis() - lastScrollMs;
            if (age <= 80 && Math.hypot(flingVx, flingVy) > 1.5) {
                flinging = true;
                lastFlingNs = System.nanoTime();
                Choreographer.getInstance().postFrameCallback(flingStep);
            } else {
                flingVx = flingVy = 0;
            }
        }

        private void stepFling(long frameNs) {
            if (!flinging) return;
            float dt = Math.max(0.001f, Math.min(0.050f, (frameNs - lastFlingNs) / 1_000_000_000f));
            lastFlingNs = frameNs;
            double speed = Math.hypot(flingVx, flingVy);
            if (speed < 0.4) {
                stopFling();
                return;
            }
            scrollX += flingVx * dt;
            scrollY += flingVy * dt;
            soon();
            float decay = (float) Math.exp(-dt / 0.14);
            flingVx *= decay;
            flingVy *= decay;
            Choreographer.getInstance().postFrameCallback(flingStep);
        }

        @SuppressLint("ClickableViewAccessibility")
        @Override
        public boolean onTouchEvent(MotionEvent event) {
            long now = event.getEventTime();
            if (trackpad) {
                return onTrackpadTouch(event, now);
            }
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    // Beside the picture there is nothing to touch.
                    if (!on(event.getX(), event.getY())) return false;
                    stopFling();
                    requestUnbufferedDispatch(event);
                    touch.down(event.getX() / density, event.getY() / density, now);
                    removeCallbacks(rest);
                    postDelayed(rest, TouchGestures.HOLD_MS + 5);
                    break;
                case MotionEvent.ACTION_POINTER_DOWN:
                    stopFling();
                    removeCallbacks(rest);
                    two(event, true);
                    break;
                case MotionEvent.ACTION_MOVE:
                    if (event.getPointerCount() > 1) {
                        two(event, false);
                    } else {
                        touch.move(event.getX() / density, event.getY() / density);
                    }
                    break;
                case MotionEvent.ACTION_POINTER_UP:
                    // The two that stay may be others than before.
                    if (event.getPointerCount() > 2) two(event, true);
                    break;
                case MotionEvent.ACTION_UP:
                    removeCallbacks(rest);
                    touch.up(now);
                    maybeStartFling();
                    break;
                case MotionEvent.ACTION_CANCEL:
                    release();
                    break;
                default:
            }
            return true;
        }

        private boolean onTrackpadTouch(MotionEvent event, long now) {
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    stopFling();
                    requestUnbufferedDispatch(event);
                    pad.down(event.getX() / density, event.getY() / density, now);
                    removeCallbacks(rest);
                    postDelayed(rest, TrackpadGestures.HOLD_MS + 5);
                    break;
                case MotionEvent.ACTION_POINTER_DOWN:
                    stopFling();
                    removeCallbacks(rest);
                    multi(event, -1, true, now);
                    break;
                case MotionEvent.ACTION_POINTER_UP:
                    multi(event, event.getActionIndex(), true, now);
                    break;
                case MotionEvent.ACTION_MOVE:
                    if (event.getPointerCount() > 1) removeCallbacks(rest);
                    multi(event, -1, false, now);
                    break;
                case MotionEvent.ACTION_UP:
                    removeCallbacks(rest);
                    pad.up(now);
                    maybeStartFling();
                    break;
                case MotionEvent.ACTION_CANCEL:
                    release();
                    break;
                default:
            }
            return true;
        }

        private void multi(MotionEvent event, int without, boolean changed, long now) {
            float x = 0;
            float y = 0;
            float firstX = 0;
            float firstY = 0;
            float secondX = 0;
            float secondY = 0;
            int count = 0;
            for (int finger = 0; finger < event.getPointerCount(); finger++) {
                if (finger == without) continue;
                float fx = event.getX(finger) / density;
                float fy = event.getY(finger) / density;
                if (count == 0) {
                    firstX = fx;
                    firstY = fy;
                } else if (count == 1) {
                    secondX = fx;
                    secondY = fy;
                }
                x += fx;
                y += fy;
                count++;
            }
            if (count == 0) return;
            x /= count;
            y /= count;
            float apart = count >= 2 ? (float) Math.hypot(secondX - firstX, secondY - firstY) : 0;
            if (changed) {
                pad.fingers(count, x, y, apart);
            } else {
                pad.move(x, y, apart, now);
            }
        }

        /** The first two fingers there are, without one that goes up. */
        private void two(MotionEvent event, boolean begins) {
            int without = event.getActionMasked() == MotionEvent.ACTION_POINTER_UP ? event.getActionIndex() : -1;
            int one = without == 0 ? 1 : 0;
            int other = without == one + 1 ? one + 2 : one + 1;
            float x = (event.getX(one) + event.getX(other)) / 2 / density;
            float y = (event.getY(one) + event.getY(other)) / 2 / density;
            float apart = (float) Math.hypot(event.getX(one) - event.getX(other), event.getY(one) - event.getY(other)) / density;
            if (begins) {
                touch.two(x, y, apart);
            } else {
                touch.moveTwo(x, y, apart);
            }
        }

        private boolean on(float x, float y) {
            float across = zoom.x(x);
            float down = zoom.y(y);
            return zoom.known() && across >= 0 && across <= 1 && down >= 0 && down <= 1;
        }

        void release() {
            stopFling();
            removeCallbacks(rest);
            touch.cancel();
            pad.cancel();
            flush();
        }

        /** Movements go out once a picture: a finger reports many more. */
        private void soon() {
            if (waiting) return;
            waiting = true;
            Choreographer.getInstance().postFrameCallback(time -> flush());
        }

        private void flush() {
            waiting = false;
            if (moved) Bridge.deskPoint(lastX, lastY);
            if (moveX != 0 || moveY != 0) Bridge.deskMove(moveX, moveY);
            if (scrollX != 0 || scrollY != 0) Bridge.deskScroll(scrollX, scrollY);
            moved = false;
            moveX = moveY = 0;
            scrollX = scrollY = 0;
        }

        @Override
        public void point(float x, float y) {
            lastX = Math.max(0, Math.min(1, zoom.x(x * density)));
            lastY = Math.max(0, Math.min(1, zoom.y(y * density)));
            moved = true;
            soon();
        }

        @Override
        public void move(float dx, float dy) {
            int w = deskWidth > 0 ? deskWidth : pictureWidth;
            int h = deskHeight > 0 ? deskHeight : pictureHeight;
            if (!zoom.known() || w <= 0 || h <= 0) {
                moveX += dx;
                moveY += dy;
                soon();
                return;
            }
            float vh = visibleHeight();
            if (!zoom.visible(lastX, lastY, vh)) {
                lastX = zoom.viewCenterX();
                lastY = zoom.viewCenterY(vh);
            }
            float oldX = lastX;
            float oldY = lastY;
            lastX = Math.max(0f, Math.min(1f, lastX + dx / w));
            lastY = Math.max(0f, Math.min(1f, lastY + dy / h));
            zoom.follow(oldX, oldY, lastX, lastY, vh);
            lay();
            moved = true;
            soon();
        }

        @Override
        public void button(String button, boolean down) {
            flush();
            keys.button(button, down);
        }

        @Override
        public void scroll(float dx, float dy) {
            // The pointer is where it scrolls before the wheel turns.
            if (moved) flush();
            long now = SystemClock.uptimeMillis();
            long gap = now - lastScrollMs;
            float dt = Math.max(0.008f, Math.min(0.080f, gap / 1000f));
            lastScrollMs = now;
            if (gap > 120) {
                flingVx = 0;
                flingVy = 0;
            }
            flingVx = flingVx * 0.45f + (dx / dt) * 0.55f;
            flingVy = flingVy * 0.45f + (dy / dt) * 0.55f;
            scrollX += dx;
            scrollY += dy;
            soon();
        }

        @Override
        public void zoom(float factor, float x, float y, float dx, float dy) {
            zoom.change(factor, x * density, y * density, dx * density, dy * density);
            lay();
        }

        @Override
        public void held() {
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
        }
    }
}
