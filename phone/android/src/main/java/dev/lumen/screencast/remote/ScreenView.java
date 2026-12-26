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
    private static final float PIXELS_A_NOTCH = 100;

    private final Zoom zoom = new Zoom();
    private final SurfaceView picture;
    private final Fingers fingers;
    private int pictureWidth;
    private int pictureHeight;
    /** How much the keyboard covers from below. */
    private int covered;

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
        LayoutParams place = (LayoutParams) picture.getLayoutParams();
        if (place.width != width || place.height != height) {
            place.width = width;
            place.height = height;
            picture.setLayoutParams(place);
        }
        picture.setTranslationX(zoom.left());
        picture.setTranslationY(zoom.top());
        picture.setScaleX(zoom.factor());
        picture.setScaleY(zoom.factor());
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
    private final class Fingers extends TypingView implements TouchGestures.Screen {

        private final float density = getResources().getDisplayMetrics().density;
        private final TouchGestures touch = new TouchGestures(this, 8);
        private final PcKeys keys;
        private final Runnable rest = () -> touch.rested(SystemClock.uptimeMillis());
        /** Where on the PC's screen the finger was last. */
        private float lastX = 0.5f;
        private float lastY = 0.5f;
        private boolean moved;
        private float scrollX;
        private float scrollY;
        private boolean waiting;

        Fingers(Context context, PcKeys keys) {
            super(context, keys);
            this.keys = keys;
            setContentDescription(context.getString(R.string.desk_picture));
        }

        @SuppressLint("ClickableViewAccessibility")
        @Override
        public boolean onTouchEvent(MotionEvent event) {
            long now = event.getEventTime();
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    // Beside the picture there is nothing to touch.
                    if (!on(event.getX(), event.getY())) return false;
                    requestUnbufferedDispatch(event);
                    touch.down(event.getX() / density, event.getY() / density, now);
                    removeCallbacks(rest);
                    postDelayed(rest, TouchGestures.HOLD_MS + 5);
                    break;
                case MotionEvent.ACTION_POINTER_DOWN:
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
                    break;
                case MotionEvent.ACTION_CANCEL:
                    release();
                    break;
                default:
            }
            return true;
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
            removeCallbacks(rest);
            touch.cancel();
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
            if (scrollX != 0 || scrollY != 0) Bridge.deskScroll(scrollX, scrollY);
            moved = false;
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
        public void button(String button, boolean down) {
            flush();
            keys.button(button, down);
        }

        @Override
        public void scroll(float dx, float dy) {
            // The pointer is where it scrolls before the wheel turns.
            if (moved) flush();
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
