package dev.lumen.screencast.control;

import android.view.accessibility.AccessibilityEvent;

/** Google Play never observes accessibility events or opens any clipboard-reading window. */
final class CopyWatch {
    CopyWatch(ControlService service) {}
    void watch(int whom) {}
    void overlooked(long copiedAt) {}
    void onEvent(AccessibilityEvent event) {}
    void forgetWords() {}
    void stop() {}
}
