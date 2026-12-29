package dev.lumen.screencast.control;

import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.KeyguardManager;
import android.app.Notification;
import android.content.Context;
import android.content.SharedPreferences;
import android.graphics.PixelFormat;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.os.PowerManager;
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
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Notices that something was copied in any app and sends it to the linked PCs.
 *
 * Android tells no app in the background that the clipboard changed, and lets it read the clipboard only while one
 * of its windows has the focus. So this looks for signs of copying, then takes the focus for a moment with a window
 * nobody sees. The keyboard and the selection stay as they are. Everything runs on the main thread.
 *
 * Every event a service listens to is made by the app it is about, sent through Android and wakes this process, all day
 * long. So this listens only while a PC could get a copy, and where Android's clipboard panel is known to come with every
 * copy (see PanelTrust) only to the panel's own app opening a window: no other app makes events then. Elsewhere it goes
 * by what buttons and messages say (see CopySigns).
 */
final class CopyWatch {

    /** What Rust knows of the PCs (control.rs): clipboard sync is off, no PC would get a copy now, or one would. */
    static final int OFF = 0;
    static final int NOBODY = 1;
    static final int LINKED = 2;

    private static final String TAG = "LumenCopies";
    /** Android shows a panel after each copy since 13. */
    private static final boolean HAS_PANEL = Build.VERSION.SDK_INT >= 33;
    private static final int EVERY_SIGN = AccessibilityEvent.TYPE_VIEW_CLICKED | AccessibilityEvent.TYPE_ANNOUNCEMENT
        | AccessibilityEvent.TYPE_NOTIFICATION_STATE_CHANGED | AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED
        | (HAS_PANEL ? AccessibilityEvent.TYPE_WINDOWS_CHANGED : 0);
    private static final String SYSTEM_UI = "com.android.systemui";
    /** That panel, whatever the phone's language. */
    private static final String PANEL = SYSTEM_UI + ":id/clipboard_ui";
    private static final String PANEL_CLASS = "android.widget.FrameLayout";
    private static final int NO_WINDOW = -1;
    /** A window without the panel's content after this long is something else. */
    private static final long FILLED_BY_MS = 2_000;
    /** The panel comes within this time of a copy, even on a busy phone. */
    private static final long PANEL_BY_MS = 5_000;
    /** One copy gives several signs, and the first can come before the clipboard changed. */
    private static final long SETTLE_MS = 120;
    private static final long RETRY_MS = 280;
    private static final long ECHO_GUARD_MS = 350;
    /** A busy phone takes its time to hand over the focus, and giving up loses the copy. Waiting disturbs nobody. */
    private static final long GIVE_UP_MS = 15_000;
    /** A copy waits this long for a PC (PENDING_CLIP_TTL in link.rs), so older ones are of no use to one that links. */
    private static final long COPY_WAITS_MS = 300_000;
    private static final String PREFERENCES = "copies";
    private static final String TRUST = "panel";

    private final ControlService service;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable read = this::read;
    private final Runnable close = this::close;
    private final Runnable rest = () -> listen(false);
    private final Runnable noPanel = this::noPanel;
    private PanelTrust trust;
    private boolean on;
    /** The events Android sends now. */
    private int events;
    /** Since when, on the clock that copies are stamped with. */
    private long listeningSince;
    private View window;
    /** Whether the sign can have come before the copy, and whether the clipboard was read again for that. */
    private boolean early;
    private boolean readAgain;
    /** Android's clipboard panel while it shows. */
    private int panel = NO_WINDOW;
    /** The last panel that told of itself. */
    private int told = NO_WINDOW;
    /** The last window of the system's that opened and was not the panel, which is mostly the notification shade. */
    private int notPanel = NO_WINDOW;
    /** The system window that just opened, until the clipboard tells whether it was the panel. */
    private int maybePanel = NO_WINDOW;
    private long panelSeenAt = -PANEL_BY_MS;
    /** Other windows of the system's that show, and when each was seen first. */
    private final Map<Integer, Long> others = new HashMap<>();
    /** While this lies ahead, something may have been copied before a PC was there to get it. */
    private long lookBackUntil;
    private String copy;
    private String cut;

    /** New ones for each window: Android writes into them which service it is from, and a restarted one is another. */
    private static LayoutParams createOverlayParams() {
        // Without FLAG_ALT_FOCUSABLE_IM the keyboard would go away. A window with no alpha never gets the focus, so
        // this one is empty instead.
        LayoutParams params = new LayoutParams(1, 1, LayoutParams.TYPE_ACCESSIBILITY_OVERLAY,
            LayoutParams.FLAG_NOT_TOUCHABLE | LayoutParams.FLAG_NOT_TOUCH_MODAL | LayoutParams.FLAG_LAYOUT_NO_LIMITS
                | LayoutParams.FLAG_ALT_FOCUSABLE_IM, PixelFormat.TRANSLUCENT);
        params.gravity = Gravity.TOP | Gravity.START;
        params.setTitle("PhoneDeskSync clipboard");
        return params;
    }

    CopyWatch(ControlService service) {
        this.service = service;
    }

    /**
     * Listens while a PC would get a copy. After the last one left it goes on for as long as a copy would wait for it.
     * What is copied later waits on the clipboard, and is looked at once a PC is back.
     */
    void watch(int whom) {
        main.removeCallbacks(rest);
        if (whom == NOBODY && on) {
            main.postDelayed(rest, COPY_WAITS_MS);
            return;
        }
        if (whom == LINKED && !on) {
            lookBackUntil = SystemClock.uptimeMillis() + COPY_WAITS_MS;
        }
        listen(whom == LINKED);
        if (on) lookBack();
    }

    private void listen(boolean now) {
        on = now;
        if (!on) stop();
        choose();
    }

    /** Asks Android for the events that are needed now. With none, apps don't even make them. */
    private void choose() {
        // Unlocking the phone opens no window of the system's, and looking back waits for that.
        boolean panelOnly = HAS_PANEL && trust().isEnough() && panel == NO_WINDOW && lookBackUntil == 0;
        int wanted = !on ? 0 : panelOnly ? AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED : EVERY_SIGN;
        if (wanted == events) return;
        AccessibilityServiceInfo info = service.getServiceInfo();
        if (info == null) return;
        if (events == 0) listeningSince = System.currentTimeMillis();
        events = wanted;
        info.eventTypes = wanted;
        info.packageNames = panelOnly ? new String[] {SYSTEM_UI} : null;
        service.setServiceInfo(info);
    }

    /** What earlier copies on this phone told about the panel. */
    private PanelTrust trust() {
        if (trust == null) trust = new PanelTrust(Build.FINGERPRINT, preferences().getString(TRUST, null));
        return trust;
    }

    private SharedPreferences preferences() {
        return service.getSharedPreferences(PREFERENCES, Context.MODE_PRIVATE);
    }

    private void saveTrust() {
        preferences().edit().putString(TRUST, trust().toString()).apply();
        choose();
    }

    void stop() {
        panel = NO_WINDOW;
        others.clear();
        lookBackUntil = 0;
        main.removeCallbacks(rest);
        main.removeCallbacks(noPanel);
        main.removeCallbacks(read);
        close();
    }

    /** The phone may speak another language now. */
    void forgetWords() {
        copy = null;
    }

    void onEvent(AccessibilityEvent event) {
        if (!on) return;
        if (event.getEventType() == AccessibilityEvent.TYPE_WINDOWS_CHANGED) {
            // The panel comes after the copy, so there is nothing to wait for.
            if (panelChanged(event)) copied(false);
            else lookBack();
        } else if (opensPanel(event)) {
            copied(false);
        } else if (events == EVERY_SIGN && saysCopied(event)) {
            copied(true);
        } else {
            lookBack();
        }
    }

    /** Reads the clipboard, a moment later when the sign can have come `early`. */
    private void copied(boolean early) {
        if (Bridge.clipWanted() == 0) return;
        // A PC's copy that Lumen just put there gives the same signs.
        if (SystemClock.uptimeMillis() - PhoneLink.clipSetAt() < ECHO_GUARD_MS) return;
        this.early = early;
        readAgain = false;
        main.removeCallbacks(read);
        main.postDelayed(read, early ? SETTLE_MS : 0);
    }

    /** Looks at what was copied while nobody listened, as soon as the phone is unlocked: Android gives nothing before. */
    private void lookBack() {
        if (lookBackUntil == 0 || window != null) return;
        if (SystemClock.uptimeMillis() > lookBackUntil) {
            lookBackUntil = 0;
            choose();
            return;
        }
        if (!service.getSystemService(PowerManager.class).isInteractive() || isLocked()) return;
        copied(false);
    }

    private boolean isLocked() {
        return service.getSystemService(KeyguardManager.class).isKeyguardLocked();
    }

    private boolean saysCopied(AccessibilityEvent event) {
        if (service.getPackageName().contentEquals(event.getPackageName() == null ? "" : event.getPackageName())) return false;
        switch (event.getEventType()) {
            case AccessibilityEvent.TYPE_VIEW_CLICKED:
                if (copy == null) {
                    copy = service.getString(android.R.string.copy);
                    cut = service.getString(android.R.string.cut);
                }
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
                // The notification shade: long, opened often, and about other things.
                if (isSystemUi(event.getPackageName()) && (event.getContentChangeTypes() != 0 || event.getWindowId() == notPanel)) return false;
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
     * Whether this is Android's clipboard panel telling that it opened. This rules out what it can by the event alone: a
     * part of a window that opened, as in the notification shade, and dialogs, which go by their own class.
     *
     * Looking into a window costs far more than the event itself, makes Android tell every app that runs, and takes seconds
     * on a busy phone or fails. So it looks only until the panel is trusted. From then on the clipboard says whether
     * something was copied, and a window that opened without that is not asked about again.
     */
    private boolean opensPanel(AccessibilityEvent event) {
        if (!HAS_PANEL || event.getEventType() != AccessibilityEvent.TYPE_WINDOW_STATE_CHANGED || !isSystemUi(event.getPackageName())) return false;
        int id = event.getWindowId();
        if (event.getContentChangeTypes() != 0 || !PANEL_CLASS.contentEquals(event.getClassName() == null ? "" : event.getClassName()) || id == notPanel) return false;
        boolean news = false;
        if (trust().isEnough()) {
            // On a locked phone it is the lock screen, and Android would not give the clipboard anyway.
            if (isLocked()) return false;
            maybePanel = id;
        } else {
            AccessibilityNodeInfo root = event.getSource();
            boolean opens = isPanel(root);
            service.forgetNodes();
            if (!opens) {
                if (root != null) notPanel = id;
                return false;
            }
            news = id != told && trust().saw();
        }
        told = id;
        showsPanel(id);
        if (news) saveTrust();
        return true;
    }

    /**
     * Whether Android's clipboard panel came or went. It says "Text copied" as well, but Android 14 can say it before
     * anyone can hear, and later updates of 16 in a way that would take listening to every change on the screen.
     * A copy made while the panel still shows opens no new one. So every sign counts while it shows, and the clipboard is
     * looked at once more as it goes.
     */
    private boolean panelChanged(AccessibilityEvent event) {
        int whole = AccessibilityEvent.WINDOWS_CHANGE_ADDED | AccessibilityEvent.WINDOWS_CHANGE_REMOVED | AccessibilityEvent.WINDOWS_CHANGE_BOUNDS;
        if ((event.getWindowChanges() & whole) == 0) return false;
        long now = SystemClock.uptimeMillis();
        Set<Integer> showing = new HashSet<>();
        List<AccessibilityWindowInfo> unknown = new ArrayList<>();
        for (AccessibilityWindowInfo shown : service.getWindows()) {
            if (shown.getType() != AccessibilityWindowInfo.TYPE_SYSTEM) continue;
            showing.add(shown.getId());
            Long since = others.putIfAbsent(shown.getId(), now);
            // The panel can come up empty, and gets its size with what is in it.
            if (since == null || now - since <= FILLED_BY_MS) unknown.add(shown);
        }
        others.keySet().retainAll(showing);
        if (showing.contains(panel)) return false;
        int found = NO_WINDOW;
        // Once it is trusted, the panel tells of itself.
        if (!trust().isEnough() && !unknown.isEmpty()) {
            for (AccessibilityWindowInfo shown : unknown) {
                if (isPanel(shown.getRoot())) {
                    found = shown.getId();
                    break;
                }
            }
            service.forgetNodes();
        }
        if (found == panel) return false;
        // One that came and went without a word of its own: listening to that alone would miss copies.
        if (panel != NO_WINDOW && panel != told) noPanel();
        showsPanel(found);
        return true;
    }

    private void showsPanel(int id) {
        panel = id;
        if (id != NO_WINDOW) {
            panelSeenAt = SystemClock.uptimeMillis();
            main.removeCallbacks(noPanel);
        }
        choose();
    }

    private static boolean isPanel(AccessibilityNodeInfo root) {
        return root != null && isSystemUi(root.getPackageName()) && !root.findAccessibilityNodeInfosByViewId(PANEL).isEmpty();
    }

    private static boolean isSystemUi(CharSequence name) {
        return name != null && SYSTEM_UI.contentEquals(name);
    }

    /** A copy was sent, and the panel did not come with it. */
    private void noPanel() {
        if (trust().missed()) saveTrust();
    }

    /** Lumen came to the front and found a copy from `copiedAt` that this did not notice. */
    void overlooked(long copiedAt) {
        if (on && copiedAt > listeningSince) noPanel();
    }

    private void read() {
        if (window != null) return;
        View view = new View(service) {
            @Override
            public void onWindowFocusChanged(boolean focused) {
                super.onWindowFocusChanged(focused);
                if (!focused || window != this) return;
                boolean back = lookBackUntil != 0;
                lookBackUntil = 0;
                if (back) choose();
                // Nothing older, so that a wrong guess sends nothing, also when Lumen just started and knows no copy yet.
                int result = PhoneLink.readClip(System.currentTimeMillis() - COPY_WAITS_MS);
                if (result == PhoneLink.CLIP_UNCHANGED && maybePanel != NO_WINDOW) notPanel = maybePanel;
                maybePanel = NO_WINDOW;
                main.removeCallbacks(close);
                main.post(close);
                if (result == PhoneLink.CLIP_SENT && HAS_PANEL && !back && panel == NO_WINDOW
                        && SystemClock.uptimeMillis() - panelSeenAt > PANEL_BY_MS) {
                    main.removeCallbacks(noPanel);
                    main.postDelayed(noPanel, PANEL_BY_MS);
                }
                if (!readAgain && (result == PhoneLink.CLIP_RETRY || result == PhoneLink.CLIP_UNCHANGED && early)) {
                    readAgain = true;
                    main.removeCallbacks(read);
                    main.postDelayed(read, RETRY_MS);
                }
            }
        };
        try {
            service.getSystemService(WindowManager.class).addView(view, createOverlayParams());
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
