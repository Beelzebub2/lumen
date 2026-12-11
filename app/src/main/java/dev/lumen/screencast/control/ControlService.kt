package dev.lumen.screencast.control

import android.accessibilityservice.AccessibilityService
import android.accessibilityservice.GestureDescription
import android.content.Intent
import android.graphics.Path
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import android.util.Log
import android.view.Display
import android.view.ViewConfiguration
import android.view.accessibility.AccessibilityEvent
import android.view.accessibility.AccessibilityNodeInfo
import org.json.JSONObject
import kotlin.math.hypot

/**
 * Lumen's accessibility service: carries out what a PC watching the phone asks for (see [RemoteControl]).
 * It listens to no accessibility events and keeps nothing; it only acts on commands while the person allows it.
 *
 * Everything runs on one background thread, in the order the commands arrive.
 */
class ControlService : AccessibilityService() {

    private var thread: HandlerThread? = null
    private var touchSlop = 0f

    // Read from WebRTC's threads when commands arrive.
    @Volatile private var handler: Handler? = null
    private val touch = TouchStream()
    private val typing = Typing()

    override fun onServiceConnected() {
        touchSlop = ViewConfiguration.get(this).scaledTouchSlop.toFloat()
        val worker = HandlerThread("lumen-control").apply { start() }
        thread = worker
        handler = Handler(worker.looper)
        RemoteControl.attach(this)
    }

    override fun onAccessibilityEvent(event: AccessibilityEvent?) = Unit

    override fun onInterrupt() = Unit

    override fun onUnbind(intent: Intent?): Boolean {
        shutDown()
        return super.onUnbind(intent)
    }

    override fun onDestroy() {
        shutDown()
        super.onDestroy()
    }

    private fun shutDown() {
        RemoteControl.detach(this)
        handler = null
        thread?.quitSafely()
        thread = null
    }

    internal fun post(link: ControlLink, command: Command) {
        handler?.post { run(link, command) }
    }

    /** Lifts the finger [link] holds down, if any. */
    internal fun release(link: ControlLink) {
        handler?.post { touch.release(link) }
    }

    private fun run(link: ControlLink, command: Command) {
        try {
            when (command) {
                is Command.Touch -> onTouch(link, command)
                is Command.Scroll -> onScroll(command)
                is Command.Key -> onKey(link, command.key)
                is Command.Type -> typing.type(link, command.text)
            }
        } catch (e: RuntimeException) {
            // One bad command (a window that vanished, an app that refused) must not stop the ones after it.
            Log.w(TAG, "Command failed: ${command.javaClass.simpleName}", e)
        }
    }

    private fun onTouch(link: ControlLink, command: Command.Touch) {
        val size = displaySize()
        val spot = ControlMath.toDisplay(command.x, command.y, size.x, size.y)
        when (command.action) {
            Command.Touch.Action.DOWN -> spot?.let { touch.down(link, it) }
            Command.Touch.Action.MOVE -> spot?.let { touch.move(link, it) }
            Command.Touch.Action.UP -> touch.up(link, spot)
            Command.Touch.Action.CANCEL -> touch.up(link, null)
        }
    }

    private fun onScroll(command: Command.Scroll) {
        val size = displaySize()
        val at = ControlMath.toDisplay(command.x, command.y, size.x, size.y) ?: return
        if (!command.dx.isFinite() || !command.dy.isFinite()) return
        touch.scroll((command.dx * size.x).toFloat(), (command.dy * size.y).toFloat(), at, size)
    }

    private fun onKey(link: ControlLink, key: ControlKey) {
        when (key) {
            ControlKey.BACK -> performGlobalAction(GLOBAL_ACTION_BACK)
            ControlKey.HOME -> performGlobalAction(GLOBAL_ACTION_HOME)
            ControlKey.RECENTS -> performGlobalAction(GLOBAL_ACTION_RECENTS)
            ControlKey.NOTIFICATIONS -> performGlobalAction(GLOBAL_ACTION_NOTIFICATIONS)
            ControlKey.QUICK_SETTINGS -> performGlobalAction(GLOBAL_ACTION_QUICK_SETTINGS)
            ControlKey.LOCK -> performGlobalAction(GLOBAL_ACTION_LOCK_SCREEN)
            ControlKey.VOLUME_UP -> adjustVolume(AudioManager.ADJUST_RAISE)
            ControlKey.VOLUME_DOWN -> adjustVolume(AudioManager.ADJUST_LOWER)
            ControlKey.VOLUME_MUTE -> adjustVolume(AudioManager.ADJUST_TOGGLE_MUTE)
            ControlKey.BACKSPACE -> typing.backspace(link)
            ControlKey.ENTER -> typing.enter(link)
        }
    }

    /** Like the phone's own volume buttons: the sound that is playing, else the ringer, with Android's slider. */
    private fun adjustVolume(direction: Int) {
        val audio = getSystemService(AudioManager::class.java) ?: return
        try {
            audio.adjustSuggestedStreamVolume(direction, AudioManager.USE_DEFAULT_STREAM_TYPE, AudioManager.FLAG_SHOW_UI)
        } catch (e: SecurityException) {
            // Turning the ringer down into Do Not Disturb needs a permission Lumen does not ask for.
            Log.i(TAG, "Volume change refused", e)
        }
    }

    /** The display's current size in pixels, turned the way the phone is held, as the picture shows it. */
    private fun displaySize(): Point {
        val display = getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY)
        val point = Point()
        if (display != null) realSize(display, point)
        return point
    }

    @Suppress("DEPRECATION")
    private fun realSize(display: Display, point: Point) {
        // The same measure the capture uses (see ShareService), so positions match the picture.
        display.getRealSize(point)
    }

    /**
     * One finger, driven live from the PC: each move becomes a short continued stroke, so the phone follows
     * the mouse while the button is held (drags, long presses, flings), the way a finger would.
     */
    private inner class TouchStream {
        private inner class Segment(var to: Spot, var durationMs: Long, val last: Boolean)

        private var owner: ControlLink? = null
        private var stroke: GestureDescription.StrokeDescription? = null
        private var at = Spot(0f, 0f)
        private val queue = ArrayDeque<Segment>()
        private var inFlight = false
        private var lastInputAt = 0L
        private var generation = 0

        // Scroll steps that arrived while another one ran, or that are too small to drag yet.
        private var pendingSince = 0L
        private var pendingDx = 0f
        private var pendingDy = 0f
        private var pendingAt: Spot? = null
        private var pendingSize: Point? = null
        private var scrolling = false

        private val giveUp = Runnable {
            // A PC that went quiet mid-press: lift the finger rather than hold it down for ever.
            owner?.let { up(it, null) }
        }

        fun down(link: ControlLink, spot: Spot) {
            // A new press replaces anything still under way; Android cancels the old gesture by itself.
            reset()
            clearPendingScroll()
            owner = link
            at = spot
            lastInputAt = SystemClock.uptimeMillis()
            val path = Path().apply { moveTo(spot.x, spot.y) }
            dispatch(GestureDescription.StrokeDescription(path, 0, FIRST_MS, true))
        }

        fun move(link: ControlLink, spot: Spot) {
            if (owner !== link) return
            val gap = sinceLastInput()
            val tail = queue.lastOrNull()
            if (tail != null && !tail.last) {
                // Still waiting: follow the mouse to its newest place in one go.
                tail.to = spot
                tail.durationMs = (tail.durationMs + gap).coerceAtMost(SEGMENT_MAX_MS)
            } else {
                queue.addLast(Segment(spot, gap.coerceIn(SEGMENT_MIN_MS, SEGMENT_MAX_MS), last = false))
            }
            pump()
        }

        fun up(link: ControlLink, spot: Spot?) {
            if (owner !== link || queue.lastOrNull()?.last == true) return
            val gap = sinceLastInput()
            queue.addLast(Segment(spot ?: queue.lastOrNull()?.to ?: at, gap.coerceIn(SEGMENT_MIN_MS, SEGMENT_MAX_MS), last = true))
            pump()
        }

        fun release(link: ControlLink) {
            if (owner === link) up(link, null)
        }

        /**
         * A wheel step: a drag that pauses before lifting, so the list stops where the wheel put it instead
         * of flinging on.
         */
        fun scroll(dx: Float, dy: Float, at: Spot, size: Point) {
            if (owner != null && !scrolling) return
            val now = SystemClock.uptimeMillis()
            // A nudge too small to drag on its own waits for the next one, but not for ever.
            if (now - pendingSince > PENDING_SCROLL_MS) clearPendingScroll()
            if (pendingAt == null) pendingSince = now
            pendingDx += dx
            pendingDy += dy
            pendingAt = at
            pendingSize = size
            if (!scrolling) nextScroll()
        }

        private fun nextScroll() {
            scrolling = false
            val start = pendingAt ?: return
            val size = pendingSize ?: return
            // Shorter than the touch slop, a drag would land as a tap on whatever is under the pointer.
            if (hypot(pendingDx, pendingDy) < touchSlop) return
            val drag = ControlMath.scrollDrag(start, pendingDx, pendingDy, size.x, size.y, touchSlop)
            clearPendingScroll()
            if (drag == null) return
            reset()
            scrolling = true
            owner = SCROLL_OWNER
            at = drag.first
            queue.addLast(Segment(drag.second, SCROLL_DRAG_MS, last = false))
            queue.addLast(Segment(drag.second, SCROLL_HOLD_MS, last = true))
            dispatch(GestureDescription.StrokeDescription(Path().apply { moveTo(at.x, at.y) }, 0, FIRST_MS, true))
        }

        private fun clearPendingScroll() {
            pendingDx = 0f
            pendingDy = 0f
            pendingAt = null
            pendingSize = null
        }

        private fun sinceLastInput(): Long {
            val now = SystemClock.uptimeMillis()
            val gap = now - lastInputAt
            lastInputAt = now
            return gap
        }

        private fun pump() {
            if (inFlight || owner == null) return
            val segment = queue.removeFirstOrNull() ?: return
            val previous = stroke ?: return reset()
            val path = Path().apply {
                moveTo(at.x, at.y)
                lineTo(segment.to.x, segment.to.y)
            }
            at = segment.to
            val next = try {
                previous.continueStroke(path, 0, segment.durationMs, !segment.last)
            } catch (e: RuntimeException) {
                Log.w(TAG, "Stroke could not continue", e)
                return finished()
            }
            dispatch(next)
        }

        private fun dispatch(next: GestureDescription.StrokeDescription) {
            val worker = handler ?: return reset()
            stroke = next
            inFlight = true
            val ticket = ++generation
            worker.removeCallbacks(giveUp)
            if (next.willContinue()) worker.postDelayed(giveUp, HOLD_LIMIT_MS)
            val accepted = try {
                send(next, ticket, worker)
            } catch (e: RuntimeException) {
                // A stroke Android refused to build or run; this callback chain is outside run()'s guard.
                Log.w(TAG, "Gesture refused", e)
                false
            }
            if (!accepted) finished()
        }

        private fun send(next: GestureDescription.StrokeDescription, ticket: Int, worker: Handler): Boolean {
            val gesture = GestureDescription.Builder().addStroke(next).build()
            return dispatchGesture(gesture, object : GestureResultCallback() {
                override fun onCompleted(gestureDescription: GestureDescription?) {
                    if (ticket != generation) return
                    inFlight = false
                    if (next.willContinue()) pump() else finished()
                }

                override fun onCancelled(gestureDescription: GestureDescription?) {
                    // The person touched the phone, or the system stopped it. Wait for the next press.
                    if (ticket == generation) finished()
                }
            }, worker)
        }

        private fun finished() {
            val wasScrolling = scrolling
            reset()
            if (wasScrolling) nextScroll()
        }

        private fun reset() {
            generation++
            handler?.removeCallbacks(giveUp)
            owner = null
            stroke = null
            queue.clear()
            inFlight = false
            scrolling = false
        }
    }

    /**
     * Typing from the PC keyboard into the text box that has focus, through the box's own accessibility actions.
     * Password boxes show only dots to accessibility services, so they are left to the phone's keyboard.
     */
    private inner class Typing {
        // What Lumen last put in a box. Apps can report a box's text a moment late; fast typing must not
        // build on that older text.
        private var lastNode: AccessibilityNodeInfo? = null
        private var lastChange: TextChange? = null
        private var lastAt = 0L

        fun type(link: ControlLink, typed: String) = edit(link) { current, start, end ->
            ControlMath.insert(current, start, end, typed)
        }

        fun backspace(link: ControlLink) = edit(link) { current, start, end ->
            ControlMath.deleteBack(current, start, end)
        }

        fun enter(link: ControlLink) {
            val node = focusedField(link) ?: return
            val ime = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                AccessibilityNodeInfo.AccessibilityAction.ACTION_IME_ENTER
            } else {
                null
            }
            when {
                ime != null && node.actionList.contains(ime) -> node.performAction(ime.id)
                node.isMultiLine -> edit(link) { current, start, end -> ControlMath.insert(current, start, end, "\n") }
                // Before Android 11 a single-line box has no way to be "entered" from outside its keyboard.
                else -> Unit
            }
        }

        private fun edit(link: ControlLink, change: (String, Int, Int) -> TextChange?) {
            val node = focusedField(link) ?: return
            val recent = lastNode == node && SystemClock.uptimeMillis() - lastAt < TRUST_OWN_EDIT_MS
            val own = lastChange
            val (current, start, end) = if (recent && own != null) {
                Triple(own.text, own.cursor, own.cursor)
            } else {
                val shown = if (node.isShowingHintText) "" else node.text?.toString().orEmpty()
                Triple(shown, node.textSelectionStart, node.textSelectionEnd)
            }
            val result = change(current, start, end) ?: return
            val text = Bundle().apply {
                putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, result.text)
            }
            if (!node.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, text)) {
                forgetEdit()
                return
            }
            val cursor = Bundle().apply {
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_START_INT, result.cursor)
                putInt(AccessibilityNodeInfo.ACTION_ARGUMENT_SELECTION_END_INT, result.cursor)
            }
            node.performAction(AccessibilityNodeInfo.ACTION_SET_SELECTION, cursor)
            lastNode = node
            lastChange = result
            lastAt = SystemClock.uptimeMillis()
        }

        /** The editable box with input focus, or null after telling the viewer why there is none. */
        private fun focusedField(link: ControlLink): AccessibilityNodeInfo? {
            val node = findFocus(AccessibilityNodeInfo.FOCUS_INPUT)
            when {
                node == null || !node.isEditable -> notice(link, "no_field")
                node.isPassword -> notice(link, "password")
                else -> return node
            }
            forgetEdit()
            return null
        }

        private fun forgetEdit() {
            lastNode = null
            lastChange = null
        }

        private fun notice(link: ControlLink, code: String) {
            link.send(JSONObject().put("type", "notice").put("code", code))
        }
    }

    private companion object {
        const val TAG = "LumenControl"
        const val FIRST_MS = 1L
        const val SEGMENT_MIN_MS = 4L
        // Caps each step, so a phone that falls behind catches up instead of lagging further.
        const val SEGMENT_MAX_MS = 32L
        const val SCROLL_DRAG_MS = 140L
        // Long enough that Android measures no speed at the lift, so the list does not fling on.
        const val SCROLL_HOLD_MS = 100L
        const val PENDING_SCROLL_MS = 1_500L
        const val HOLD_LIMIT_MS = 10_000L
        const val TRUST_OWN_EDIT_MS = 1_500L

        /** Stands in for the viewer while a wheel step runs, so a press from any viewer takes over. */
        val SCROLL_OWNER = object : ControlLink {
            override fun send(message: JSONObject) = Unit
        }
    }
}
