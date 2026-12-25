package dev.lumen.screencast.control;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Notification;
import android.graphics.PixelFormat;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.util.Log;
import android.view.Gravity;
import android.view.View;
import android.view.WindowManager;
import android.view.WindowManager.LayoutParams;
import android.view.accessibility.AccessibilityEvent;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.PhoneLink;

/**
 * Notices that something was copied in any app and sends it to the linked PCs.
 *
 * Android tells no app in the background that the clipboard changed, and lets it read the clipboard only while one
 * of its windows has the focus. So this looks for signs of copying (see CopySigns), then takes the focus for a moment
 * with a window nobody sees. The keyboard and the selection stay as they are. Everything runs on the main thread.
 */
final class CopyWatch {

    private static final String TAG = "LumenCopies";
    private static final int EVENTS = AccessibilityEvent.TYPE_VIEW_CLICKED | AccessibilityEvent.TYPE_ANNOUNCEMENT
        | AccessibilityEvent.TYPE_NOTIFICATION_STATE_CHANGED | AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED
        // Android shows a panel after each copy since 13.
        | (Build.VERSION.SDK_INT >= 33 ? AccessibilityEvent.TYPE_WINDOWS_CHANGED : 0);
    /** That panel, whatever the phone's language. */
    private static final String PANEL = "com.android.systemui:id/clipboard_ui";
    private static final int NO_WINDOW = -1;
    /** One copy gives several signs, and the first can come before the clipboard changed. */
    private static final long SETTLE_MS = 120;
    private static final long RETRY_MS = 280;
    private static final long ECHO_GUARD_MS = 350;
    /** A busy phone takes its time to hand over the focus, and giving up loses the copy. */
    private static final long GIVE_UP_MS = 3_000;
    private static final LayoutParams OVERLAY_PARAMS = createOverlayParams();

    private final AccessibilityService service;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable read = this::read;
    private final Runnable close = this::close;
    private View window;
    private int retriesLeft;
    /** Android's clipboard panel while it shows. */
    private int panel = NO_WINDOW;

    private static LayoutParams createOverlayParams() {
        // Without FLAG_ALT_FOCUSABLE_IM the keyboard would go away. A window with no alpha never gets the focus, so
        // this one is empty instead.
        LayoutParams params = new LayoutParams(1, 1, LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_TOUCHABLE | LayoutParams.FLAG_NOT_TOUCH_MODAL | LayoutParams.FLAG_LAYOUT_NO_LIMITS
                | LayoutParams.FLAG_ALT_FOCUSABLE_IM, PixelFormat.TRANSLUCENT);
        params.gravity = Gravity.TOP | Gravity.START;
        params.setTitle("Lumen clipboard");
        return params;
    }

    CopyWatch(AccessibilityService service) {
        this.service = service;
    }

    /** Starts or stops listening. Off, the service gets no accessibility events at all. */
    void watch(boolean on) {
        AccessibilityServiceInfo info = service.getServiceInfo();
        int events = on ? EVENTS : 0;
        if (info == null || info.eventTypes == events) return;
        info.eventTypes = events;
        service.setServiceInfo(info);
        if (!on) stop();
    }

    void stop() {
        retriesLeft = 0;
        panel = NO_WINDOW;
        main.removeCallbacks(read);
        close();
    }

    void onEvent(AccessibilityEvent event) {
        if (!saysCopied(event) || Bridge.clipWanted() == 0) return;
        // A PC's copy that Lumen just put there gives the same signs.
        if (SystemClock.uptimeMillis() - PhoneLink.clipSetAt() < ECHO_GUARD_MS) return;
        retriesLeft = 1;
        main.removeCallbacks(read);
        main.postDelayed(read, SETTLE_MS);
    }

    private boolean saysCopied(AccessibilityEvent event) {
        if (event.getEventType() == AccessibilityEvent.TYPE_WINDOWS_CHANGED) return panelChanged(event);
        if (service.getPackageName().contentEquals(event.getPackageName() == null ? "" : event.getPackageName())) return false;
        switch (event.getEventType()) {
            case AccessibilityEvent.TYPE_VIEW_CLICKED:
                String copy = service.getString(android.R.string.copy);
                String cut = service.getString(android.R.string.cut);
                for (CharSequence text : event.getText()) {
                    if (CopySigns.button(text, copy, cut)) return true;
                }
                return CopySigns.button(event.getContentDescription(), copy, cut);
            case AccessibilityEvent.TYPE_NOTIFICATION_STATE_CHANGED:
                // Never inspect status-bar notifications; match toasts, snackbars, and system copy banners only.
                if (event.getParcelableData() instanceof Notification) return false;
                break;
            case AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED:
                if (CopySigns.windowClass(event.getClassName())) return true;
                break;
            case AccessibilityEvent.TYPE_ANNOUNCEMENT:
                break;
            default:
                return false;
        }
        for (CharSequence text : event.getText()) {
            if (CopySigns.message(text)) return true;
        }
        return false;
    }

    /**
     * Whether Android's clipboard panel came or went. It says "Text copied" as well, but Android 14 can say it before
     * anyone can hear, and later updates of 16 in a way that would take listening to every change on the screen.
     * A copy made while the panel still shows opens no new one, so the clipboard is looked at once more as it goes.
     */
    private boolean panelChanged(AccessibilityEvent event) {
        int changes = event.getWindowChanges(), id = event.getWindowId();
        if ((changes & AccessibilityEvent.WINDOWS_CHANGE_REMOVED) != 0 && id == panel) {
            panel = NO_WINDOW;
            return true;
        }
        // The panel can come up empty. It gets its size with what is in it.
        if ((changes & (AccessibilityEvent.WINDOWS_CHANGE_ADDED | AccessibilityEvent.WINDOWS_CHANGE_BOUNDS)) == 0 || id == panel) return false;
        for (AccessibilityWindowInfo shown : service.getWindows()) {
            if (shown.getId() != id || shown.getType() != AccessibilityWindowInfo.TYPE_SYSTEM) continue;
            AccessibilityNodeInfo root = shown.getRoot();
            if (root == null || root.findAccessibilityNodeInfosByViewId(PANEL).isEmpty()) return false;
            panel = id;
            return true;
        }
        return false;
    }

    private void read() {
        if (window != null) return;
        View view = new View(service) {
            @Override
            public void onWindowFocusChanged(boolean focused) {
                super.onWindowFocusChanged(focused);
                if (!focused || window != this) return;
                int result = PhoneLink.readClip();
                main.removeCallbacks(close);
                main.post(close);
                if (result != PhoneLink.CLIP_SENT && retriesLeft > 0) {
                    retriesLeft--;
                    main.removeCallbacks(read);
                    main.postDelayed(read, RETRY_MS);
                } else {
                    retriesLeft = 0;
                }
            }
        };
        try {
            service.getSystemService(WindowManager.class).addView(view, OVERLAY_PARAMS);
        } catch (RuntimeException e) {
            Log.w(TAG, "Could not read the clipboard", e);
            return;
        }
        window = view;
        main.postDelayed(close, GIVE_UP_MS);
    }

    private void close() {
        main.removeCallbacks(close);
        if (window == null) return;
        View view = window;
        window = null;
        try {
            service.getSystemService(WindowManager.class).removeViewImmediate(view);
        } catch (RuntimeException e) {
            // Android took it away with the service.
            Log.w(TAG, "The window was gone already", e);
        }
    }
}
