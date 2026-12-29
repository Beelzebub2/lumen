package dev.lumen.screencast.control;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.GestureDescription;
import android.content.Intent;
import android.content.res.Configuration;
import android.graphics.Path;
import android.graphics.Point;
import android.hardware.display.DisplayManager;
import android.media.AudioManager;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;
import android.view.Display;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.BuildConfig;
import dev.lumen.screencast.LinkService;
import dev.lumen.screencast.ShareService;
import dev.lumen.screencast.control.ControlMath.Drag;
import dev.lumen.screencast.control.ControlMath.Spot;
import dev.lumen.screencast.control.ControlMath.TextChange;
import java.util.ArrayDeque;

/**
 * Lumen's accessibility service: carries out what a PC watching the phone asks for. libLumen.so reads the PC's
 * messages and passes them on only while the person allows control (see control.rs). While clipboard sync is on and a PC
 * could get what is copied, it also looks out for copies (see CopyWatch); otherwise it listens to no accessibility
 * events. It keeps nothing.
 *
 * Commands run on one background thread, in the order they arrive. Its name, package included, is what
 * Android remembers the person's permission by: keep it.
 */
public class ControlService extends AccessibilityService {

    private static final String TAG = "LumenControl";

    // What a touch command does; control.rs knows the numbers.
    private static final int DOWN = 0;
    private static final int MOVE = 1;
    private static final int UP = 2;

    private static final long FIRST_MS = 1;
    private static final long SEGMENT_MIN_MS = 4;
    /** Caps each step, so a phone that falls behind catches up instead of lagging further. */
    private static final long SEGMENT_MAX_MS = 32;
    private static final long SCROLL_DRAG_MS = 140;
    /** Long enough that Android measures no speed at the lift, so the list does not fling on. */
    private static final long SCROLL_HOLD_MS = 100;
    private static final long PENDING_SCROLL_MS = 1_500;
    private static final long HOLD_LIMIT_MS = 10_000;
    private static final long TRUST_OWN_EDIT_MS = 1_500;
    private static final long FORGET_NODES_MS = 3_000;
    /** How many buttons and the like Tab passes at most on its way to the next text box. */
    private static final int MOST_TAB_STEPS = 30;

    /** No viewer holds the finger. Viewers count from 1. */
    private static final long NOBODY = 0;

    private static final Handler main = new Handler(Looper.getMainLooper());
    private static volatile ControlService running;

    private HandlerThread thread;
    private volatile Handler handler;
    private float touchSlop;
    private final TouchStream touch = new TouchStream();
    private final Typing typing = new Typing();
    private final CopyWatch copies = new CopyWatch(this);
    private final Runnable forgetNodes = this::forgetNodes;

    // Called by libLumen.so, from any thread.

    /** While it runs, Android lets Lumen open other apps from the background. */
    public static boolean isRunning() {
        return running != null;
    }

    /** `whom` is what Rust knows of the PCs, as CopyWatch numbers it. */
    public static void watchCopies(int whom) {
        main.post(() -> {
            ControlService service = running;
            if (service != null) service.copies.watch(whom);
        });
    }

    /** Lumen came to the front and only then found what was copied at `copiedAt`. Call it on the main thread. */
    public static void overlookedCopy(long copiedAt) {
        ControlService service = running;
        if (service != null) service.copies.overlooked(copiedAt);
    }

    public static void touch(long viewer, int action, double x, double y) {
        input(viewer, service -> service.onTouch(viewer, action, x, y));
    }

    public static void scroll(long viewer, double x, double y, double dx, double dy) {
        input(viewer, service -> service.onScroll(viewer, x, y, dx, dy));
    }

    public static void key(long viewer, String key, boolean shift, boolean ctrl) {
        input(viewer, service -> {
            service.forgetNodesSoon();
            service.onKey(viewer, key, shift, ctrl);
        });
    }

    public static void type(long viewer, String text) {
        input(viewer, service -> {
            if (!service.reaches(viewer)) return;
            service.forgetNodesSoon();
            service.typing.type(viewer, text);
        });
    }

    /** Lifts the finger the viewer holds down, if any. */
    public static void release(long viewer) {
        run(service -> service.touch.release(viewer));
    }

    private interface Command {
        void on(ControlService service);
    }

    private static void input(long viewer, Command command) {
        run(service -> {
            if (service.inputAllowed(viewer)) command.on(service);
        });
    }

    private boolean inputAllowed(long viewer) {
        return running == this && ControlAccess.mayConnect() && Bridge.controlAllowed(viewer);
    }

    private static void run(Command command) {
        ControlService service = running;
        Handler worker = service == null ? null : service.handler;
        if (worker == null) return;
        worker.post(() -> {
            try {
                command.on(service);
            } catch (RuntimeException e) {
                // One bad command (a window that vanished, an app that refused) must not stop the ones after it.
                Log.w(TAG, "Command failed", e);
            }
        });
    }

    @Override
    protected void onServiceConnected() {
        if (!ControlAccess.mayConnect()) {
            disableSelf();
            return;
        }
        if (BuildConfig.PLAY_DISTRIBUTION && Build.VERSION.SDK_INT >= 33) setCacheEnabled(false);
        touchSlop = ViewConfiguration.get(this).getScaledTouchSlop();
        thread = new HandlerThread("lumen-control");
        thread.start();
        handler = new Handler(thread.getLooper());
        running = this;
        Bridge.controlReady(true);
        ControlAccess.started();
        LinkService.syncIfNeeded(this);
    }

    @Override
    public void onAccessibilityEvent(AccessibilityEvent event) {
        copies.onEvent(event);
    }

    @Override
    public void onInterrupt() {
    }

    @Override
    public void onConfigurationChanged(Configuration now) {
        super.onConfigurationChanged(now);
        copies.forgetWords();
    }

    /**
     * Once a service has looked into a window, Android keeps a copy of all windows for it, and to keep that current makes
     * every app tell of each change on the screen, whatever the service listens to. Without this it goes on for as long as
     * the service runs.
     */
    void forgetNodes() {
        if (BuildConfig.PLAY_DISTRIBUTION) typing.forgetEdit();
        if (Build.VERSION.SDK_INT >= 33) setCacheEnabled(false);
    }

    /** Forgets them once the person has stopped typing. */
    private void forgetNodesSoon() {
        Handler worker = handler;
        if (worker == null) return;
        worker.removeCallbacks(forgetNodes);
        worker.postDelayed(forgetNodes, FORGET_NODES_MS);
    }

    @Override
    public boolean onUnbind(Intent intent) {
        shutDown();
        ControlAccess.stopped();
        return super.onUnbind(intent);
    }

    @Override
    public void onDestroy() {
        shutDown();
        super.onDestroy();
    }

    private void shutDown() {
        if (running == this) {
            running = null;
            Bridge.controlReady(false);
        }
        copies.stop();
        handler = null;
        if (thread != null) thread.quitSafely();
        thread = null;
    }

    /**
     * Why what a PC does would land where it can't see, as the notice that tells it; null when it lands in the picture.
     * That can only be while one app is shared: another one may be in front, or both side by side. Android tells neither
     * which app is shared nor where on the display it is, so only one that fills the display can be controlled.
     */
    private String outOfReach(Point display) {
        if (ShareService.hidden()) return "hidden";
        Point shared = ShareService.content();
        return shared == null || ControlMath.fills(shared.x, shared.y, display.x, display.y) ? null : "partly";
    }

    /** Whether the viewer sees what it is about to control. Tells it when it doesn't. */
    private boolean reaches(long viewer) {
        String why = outOfReach(displaySize());
        if (why != null) Bridge.controlNotice(viewer, why);
        return why == null;
    }

    private void onTouch(long viewer, int action, double x, double y) {
        Point size = displaySize();
        if (action == DOWN && !reaches(viewer)) return;
        if (action == MOVE && outOfReach(size) != null) {
            // The app went out of sight under the finger: lift it where it is.
            touch.release(viewer);
            return;
        }
        Spot spot = ControlMath.toDisplay(x, y, size.x, size.y);
        if (action == DOWN) {
            // The press may put the cursor somewhere else.
            typing.forgetEdit();
            if (spot != null) touch.down(viewer, spot);
        } else if (action == MOVE) {
            if (spot != null) touch.move(viewer, spot);
        } else {
            touch.up(viewer, action == UP ? spot : null);
        }
    }

    private void onScroll(long viewer, double x, double y, double dx, double dy) {
        Point size = displaySize();
        Spot at = ControlMath.toDisplay(x, y, size.x, size.y);
        if (at == null || !Double.isFinite(dx) || !Double.isFinite(dy) || outOfReach(size) != null) return;
        touch.scroll(viewer, (float) (dx * size.x), (float) (dy * size.y), at, size);
    }

    private void onKey(long viewer, String key, boolean shift, boolean ctrl) {
        // The volume and the lock are the phone's, whatever is in front.
        if (!key.startsWith("volume_") && !key.equals("lock") && !reaches(viewer)) return;
        switch (key) {
            case "back": performGlobalAction(GLOBAL_ACTION_BACK); break;
            case "home": performGlobalAction(GLOBAL_ACTION_HOME); break;
            case "recents": performGlobalAction(GLOBAL_ACTION_RECENTS); break;
            case "notifications": performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS); break;
            case "quick_settings": performGlobalAction(GLOBAL_ACTION_QUICK_SETTINGS); break;
            case "lock": performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN); break;
            case "volume_up": adjustVolume(AudioManager.ADJUST_RAISE); break;
            case "volume_down": adjustVolume(AudioManager.ADJUST_LOWER); break;
            case "volume_mute": adjustVolume(AudioManager.ADJUST_TOGGLE_MUTE); break;
            case "backspace": typing.backspace(viewer, ctrl); break;
            case "delete": typing.delete(viewer, ctrl); break;
            case "copy": typing.copy(viewer, false); break;
            case "cut": typing.copy(viewer, true); break;
            case "tab": typing.next(viewer, shift); break;
            case "enter":
                if (typing.hasField() || !press(key)) typing.enter(viewer);
                break;
            default:
                if (typing.hasField() || !press(key)) typing.move(viewer, key, shift, ctrl);
                break;
        }
    }

    /**
     * Presses an arrow or Enter where there is no text box, as a remote or a game pad's arrows would: menus and lists
     * move by it. False when Android can't (it can since 13) or the key is another one.
     */
    private boolean press(String key) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) return false;
        switch (key) {
            case "up": return performGlobalAction(GLOBAL_ACTION_DPAD_UP);
            case "down": return performGlobalAction(GLOBAL_ACTION_DPAD_DOWN);
            case "left": return performGlobalAction(GLOBAL_ACTION_DPAD_LEFT);
            case "right": return performGlobalAction(GLOBAL_ACTION_DPAD_RIGHT);
            case "enter": return performGlobalAction(GLOBAL_ACTION_DPAD_CENTER);
            default: return false;
        }
    }

    /** Like the phone's own volume buttons: the sound that is playing, else the ringer, with Android's slider. */
    private void adjustVolume(int direction) {
        try {
            getSystemService(AudioManager.class)
                .adjustSuggestedStreamVolume(direction, AudioManager.USE_DEFAULT_STREAM_TYPE, AudioManager.FLAG_SHOW_UI);
        } catch (SecurityException e) {
            // Turning the ringer down into Do Not Disturb needs a permission Lumen does not ask for.
            Log.i(TAG, "Volume change refused", e);
        }
    }

    /** The display's size in pixels, turned the way the phone is held, as the picture shows it. */
    @SuppressWarnings("deprecation")
    private Point displaySize() {
        Point point = new Point();
        Display display = getSystemService(DisplayManager.class).getDisplay(Display.DEFAULT_DISPLAY);
        if (display != null) display.getRealSize(point);
        return point;
    }

    /**
     * One finger, driven live from the PC: each move becomes a short continued stroke, so the phone follows the
     * mouse while the button is held (drags, long presses, flings), the way a finger would.
     */
    private final class TouchStream {

        private final class Segment {
            Spot to;
            long durationMs;
            final boolean last;

            Segment(Spot to, long durationMs, boolean last) {
                this.to = to;
                this.durationMs = durationMs;
                this.last = last;
            }
        }

        private long owner = NOBODY;
        private GestureDescription.StrokeDescription stroke;
        private Spot at = new Spot(0, 0);
        private final ArrayDeque<Segment> queue = new ArrayDeque<>();
        private boolean inFlight;
        private long lastInputAt;
        private int generation;

        // Scroll steps that arrived while another one ran, or that are too small to drag yet.
        private long pendingOwner = NOBODY;
        private long pendingSince;
        private float pendingDx;
        private float pendingDy;
        private Spot pendingAt;
        private Point pendingSize;
        private boolean scrolling;

        /** A PC that went quiet mid-press: lift the finger rather than hold it down for ever. */
        private final Runnable giveUp = () -> up(owner, null);

        void down(long viewer, Spot spot) {
            // A new press replaces anything still under way; Android cancels the old gesture by itself.
            reset();
            clearPendingScroll();
            owner = viewer;
            at = spot;
            lastInputAt = SystemClock.uptimeMillis();
            dispatch(new GestureDescription.StrokeDescription(point(spot), 0, FIRST_MS, true));
        }

        void move(long viewer, Spot spot) {
            if (owner != viewer) return;
            long gap = sinceLastInput();
            Segment tail = queue.peekLast();
            if (tail != null && !tail.last) {
                // Still waiting: follow the mouse to its newest place in one go.
                tail.to = spot;
                tail.durationMs = Math.min(tail.durationMs + gap, SEGMENT_MAX_MS);
            } else {
                queue.addLast(new Segment(spot, segment(gap), false));
            }
            pump();
        }

        void up(long viewer, Spot spot) {
            Segment tail = queue.peekLast();
            if (owner == NOBODY || owner != viewer || (tail != null && tail.last)) return;
            long gap = sinceLastInput();
            Spot to = spot != null ? spot : tail != null ? tail.to : at;
            queue.addLast(new Segment(to, segment(gap), true));
            pump();
        }

        void release(long viewer) {
            if (pendingOwner == viewer) clearPendingScroll();
            if (owner == viewer) {
                queue.clear();
                up(viewer, null);
            }
        }

        /**
         * A wheel step: a drag that pauses before lifting, so the list stops where the wheel put it instead of
         * flinging on.
         */
        void scroll(long viewer, float dx, float dy, Spot place, Point size) {
            if (owner != NOBODY && !scrolling) return;
            long now = SystemClock.uptimeMillis();
            // A nudge too small to drag on its own waits for the next one, but not for ever.
            if (pendingOwner != viewer || now - pendingSince > PENDING_SCROLL_MS) clearPendingScroll();
            pendingOwner = viewer;
            if (pendingAt == null) pendingSince = now;
            pendingDx += dx;
            pendingDy += dy;
            pendingAt = place;
            pendingSize = size;
            if (!scrolling) nextScroll();
        }

        private void nextScroll() {
            scrolling = false;
            if (pendingAt == null) return;
            long viewer = pendingOwner;
            if (!inputAllowed(viewer)) { clearPendingScroll(); return; }
            // Shorter than the touch slop, a drag would land as a tap on whatever is under the pointer.
            if (Math.hypot(pendingDx, pendingDy) < touchSlop) return;
            Drag drag = ControlMath.scrollDrag(pendingAt, pendingDx, pendingDy, pendingSize.x, pendingSize.y, touchSlop);
            clearPendingScroll();
            if (drag == null) return;
            reset();
            scrolling = true;
            owner = viewer;
            at = drag.from;
            queue.addLast(new Segment(drag.to, SCROLL_DRAG_MS, false));
            queue.addLast(new Segment(drag.to, SCROLL_HOLD_MS, true));
            dispatch(new GestureDescription.StrokeDescription(point(at), 0, FIRST_MS, true));
        }

        private void clearPendingScroll() {
            pendingOwner = NOBODY;
            pendingDx = 0;
            pendingDy = 0;
            pendingAt = null;
            pendingSize = null;
        }

        private long segment(long gap) {
            return Math.max(SEGMENT_MIN_MS, Math.min(gap, SEGMENT_MAX_MS));
        }

        private long sinceLastInput() {
            long now = SystemClock.uptimeMillis();
            long gap = now - lastInputAt;
            lastInputAt = now;
            return gap;
        }

        private Path point(Spot spot) {
            Path path = new Path();
            path.moveTo(spot.x, spot.y);
            return path;
        }

        private void pump() {
            if (inFlight || owner == NOBODY) return;
            if (!inputAllowed(owner)) {
                // A gesture already in Android can only be lifted. Never replay queued movement.
                queue.clear();
                queue.addLast(new Segment(at, SEGMENT_MIN_MS, true));
            }
            Segment segment = queue.pollFirst();
            if (segment == null) return;
            if (stroke == null) {
                reset();
                return;
            }
            Path path = point(at);
            path.lineTo(segment.to.x, segment.to.y);
            at = segment.to;
            GestureDescription.StrokeDescription next;
            try {
                next = stroke.continueStroke(path, 0, segment.durationMs, !segment.last);
            } catch (RuntimeException e) {
                Log.w(TAG, "Stroke could not continue", e);
                finished();
                return;
            }
            dispatch(next);
        }

        private void dispatch(GestureDescription.StrokeDescription next) {
            Handler worker = handler;
            if (worker == null) {
                reset();
                return;
            }
            stroke = next;
            inFlight = true;
            int ticket = ++generation;
            worker.removeCallbacks(giveUp);
            if (next.willContinue()) worker.postDelayed(giveUp, HOLD_LIMIT_MS);
            boolean accepted;
            try {
                accepted = send(next, ticket, worker);
            } catch (RuntimeException e) {
                // A stroke Android refused to build or run; this callback chain is outside run()'s guard.
                Log.w(TAG, "Gesture refused", e);
                accepted = false;
            }
            if (!accepted) finished();
        }

        private boolean send(GestureDescription.StrokeDescription next, int ticket, Handler worker) {
            GestureDescription gesture = new GestureDescription.Builder().addStroke(next).build();
            return dispatchGesture(gesture, new GestureResultCallback() {
                @Override
                public void onCompleted(GestureDescription done) {
                    if (ticket != generation) return;
                    inFlight = false;
                    if (next.willContinue()) pump(); else finished();
                }

                @Override
                public void onCancelled(GestureDescription cancelled) {
                    // The person touched the phone, or the system stopped it. Wait for the next press.
                    if (ticket == generation) finished();
                }
            }, worker);
        }

        private void finished() {
            boolean wasScrolling = scrolling;
            reset();
            if (wasScrolling) nextScroll();
        }

        private void reset() {
            generation++;
            Handler worker = handler;
            if (worker != null) worker.removeCallbacks(giveUp);
            owner = NOBODY;
            stroke = null;
            queue.clear();
            inFlight = false;
            scrolling = false;
        }
    }

    /**
     * Typing from the PC's keyboard into the text box that has focus, through the box's own accessibility actions.
     * Password boxes show only dots to accessibility services, so they are left to the phone's keyboard.
     */
    private final class Typing {

        // What Lumen last put in a box. Apps can report a box's text a moment late; fast typing must not build on
        // that older text.
        private AccessibilityNodeInfo lastNode;
        private TextChange lastChange;
        private long lastAt;

        void type(long viewer, String typed) {
            edit(viewer, (current, start, end) -> ControlMath.insert(current, start, end, typed));
        }

        void backspace(long viewer, boolean word) {
            edit(viewer, (current, start, end) -> ControlMath.deleteBack(current, start, end, word));
        }

        void delete(long viewer, boolean word) {
            edit(viewer, (current, start, end) -> ControlMath.deleteForward(current, start, end, word));
        }

        void move(long viewer, String key, boolean extend, boolean far) {
            edit(viewer, (current, anchor, cursor) -> ControlMath.move(current, anchor, cursor, key, extend, far));
        }

        /** Copies what is selected on the phone; with clipboard sync on it then reaches the PC. */
        void copy(long viewer, boolean cut) {
            AccessibilityNodeInfo node = focusedField(viewer);
            if (node == null || !node.performAction(AccessibilityNodeInfo.ACTION_COPY) || !cut) return;
            edit(viewer, (current, start, end) -> start == end ? null : ControlMath.insert(current, start, end, ""));
        }

        /** Goes to the next text box, or the one before. */
        void next(long viewer, boolean back) {
            AccessibilityNodeInfo from = focusedField(viewer);
            AccessibilityNodeInfo node = from;
            for (int step = 0; node != null && step < MOST_TAB_STEPS; step++) {
                node = node.focusSearch(back ? View.FOCUS_BACKWARD : View.FOCUS_FORWARD);
                if (node == null || node.equals(from)) return;
                if (node.isEditable()) {
                    node.performAction(AccessibilityNodeInfo.ACTION_FOCUS);
                    return;
                }
            }
        }

        boolean hasField() {
            AccessibilityNodeInfo node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
            return node != null && node.isEditable();
        }

        void enter(long viewer) {
            AccessibilityNodeInfo node = focusedField(viewer);
            if (node == null) return;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R
                && node.getActionList().contains(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER)) {
                node.performAction(AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER.getId());
            } else if (node.isMultiLine()) {
                // Before Android 11 a single-line box has no way to be "entered" from outside its keyboard.
                edit(viewer, (current, start, end) -> ControlMath.insert(current, start, end, "\n"));
            }
        }

        private interface Change {
            /** Between the anchor and the cursor is what is selected; either can come first. */
            TextChange apply(String current, int anchor, int cursor);
        }

        private void edit(long viewer, Change change) {
            AccessibilityNodeInfo node = focusedField(viewer);
            if (node == null) return;
            boolean recent = node.equals(lastNode) && SystemClock.uptimeMillis() - lastAt < TRUST_OWN_EDIT_MS;
            TextChange before = lastChange;
            if (!recent || before == null) {
                String shown = node.isShowingHintText() || node.getText() == null ? "" : node.getText().toString();
                before = ControlMath.resume(node.equals(lastNode) ? lastChange : null, shown, node.getTextSelectionStart(), node.getTextSelectionEnd());
            }
            TextChange result = change.apply(before.text, before.anchor, before.cursor);
            if (result == null) return;
            if (!result.text.equals(before.text)) {
                Bundle text = new Bundle();
                text.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, result.text);
                if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, text)) {
                    forgetEdit();
                    return;
                }
            }
            // Android takes a selection only from its start to its end.
            Bundle cursor = new Bundle();
            cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, result.start());
            cursor.putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, result.end());
            node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, cursor);
            lastNode = node;
            lastChange = result;
            lastAt = SystemClock.uptimeMillis();
        }

        /** The editable box with input focus, or null after telling the viewer why there is none. */
        private AccessibilityNodeInfo focusedField(long viewer) {
            AccessibilityNodeInfo node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT);
            if (node == null || !node.isEditable()) {
                Bridge.controlNotice(viewer, "no_field");
            } else if (node.isPassword()) {
                Bridge.controlNotice(viewer, "password");
            } else {
                return node;
            }
            forgetEdit();
            return null;
        }

        private void forgetEdit() {
            lastNode = null;
            lastChange = null;
        }
    }
}
