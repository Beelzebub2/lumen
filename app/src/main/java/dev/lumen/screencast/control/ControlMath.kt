package dev.lumen.screencast.control

import java.text.BreakIterator
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/** A point on the phone's display, in pixels. */
data class Spot(val x: Float, val y: Float)

/** The text of a text box after an edit, with the cursor's new place. */
data class TextChange(val text: String, val cursor: Int)

/**
 * Geometry and text rules for control from a PC. Kept free of Android classes so they run in unit tests.
 */
object ControlMath {

    /** How far scroll drags keep from the display's edges, which belong to system gestures. */
    private const val EDGE_SHARE = 0.08f
    private const val EDGE_MIN_PX = 24f

    /**
     * Maps a place the viewer sends, 0 to 1 across and down the picture, onto a [width] x [height] display.
     * Returns null for values that are not numbers.
     */
    fun toDisplay(x: Double, y: Double, width: Int, height: Int): Spot? {
        if (!x.isFinite() || !y.isFinite() || width <= 0 || height <= 0) return null
        return Spot(
            (x.coerceIn(0.0, 1.0) * width).toFloat().coerceIn(0f, width - 1f),
            (y.coerceIn(0.0, 1.0) * height).toFloat().coerceIn(0f, height - 1f),
        )
    }

    /**
     * A mouse-wheel scroll as a finger drag on a [width] x [height] display. [dx] and [dy] are how far the
     * content should move, in pixels, positive for scrolling right and down (the finger moves the other way).
     * Apps start scrolling only once a finger has moved [slop] pixels, and then scroll by the rest, so the drag
     * is that much longer. The drag starts near [at] and is moved and shortened as needed to stay clear of the
     * edges. Returns the start and end of the drag, or null when there is nothing to move.
     */
    fun scrollDrag(at: Spot, dx: Float, dy: Float, width: Int, height: Int, slop: Float = 0f): Pair<Spot, Spot>? {
        if (width <= 0 || height <= 0 || !dx.isFinite() || !dy.isFinite()) return null
        val length = hypot(dx, dy)
        if (length < 1f) return null
        val stretch = (length + slop.coerceAtLeast(0f)) / length
        val (startX, endX) = axis(at.x, -dx * stretch, width.toFloat())
        val (startY, endY) = axis(at.y, -dy * stretch, height.toFloat())
        if (abs(endX - startX) < 1f && abs(endY - startY) < 1f) return null
        return Spot(startX, startY) to Spot(endX, endY)
    }

    private fun axis(at: Float, travel: Float, size: Float): Pair<Float, Float> {
        val margin = max(EDGE_MIN_PX, size * EDGE_SHARE).coerceAtMost(size / 2)
        val room = (size - 2 * margin).coerceAtLeast(0f)
        val move = travel.coerceIn(-room, room)
        val lowest = margin - min(move, 0f)
        val highest = size - margin - max(move, 0f)
        val start = if (lowest <= highest) at.coerceIn(lowest, highest) else size / 2
        return start to start + move
    }

    /**
     * Puts [typed] in place of the selection from [start] to [end] (the cursor when they are equal). A
     * selection Android does not report (negative values) means the end of the text.
     */
    fun insert(current: String, start: Int, end: Int, typed: String): TextChange {
        val (from, to) = selection(current, start, end)
        return TextChange(current.substring(0, from) + typed + current.substring(to), from + typed.length)
    }

    /**
     * What Backspace does: removes the selection, or the character before the cursor. Null when there is
     * nothing before the cursor.
     */
    fun deleteBack(current: String, start: Int, end: Int): TextChange? {
        val (from, to) = selection(current, start, end)
        if (from != to) return TextChange(current.removeRange(from, to), from)
        if (from == 0) return null
        val characters = BreakIterator.getCharacterInstance()
        characters.setText(current)
        val before = characters.preceding(from).takeIf { it != BreakIterator.DONE } ?: 0
        return TextChange(current.removeRange(before, from), before)
    }

    /**
     * Keeps the characters a person can type, at most [limit] of them: no control characters except new lines
     * and tabs. Pasted Windows line ends (`\r\n`) become plain new lines.
     */
    fun typeable(text: String, limit: Int): String = buildString {
        var index = 0
        while (index < text.length) {
            val point = text.codePointAt(index)
            index += Character.charCount(point)
            if (point != '\n'.code && point != '\t'.code && Character.isISOControl(point)) continue
            // Whole characters only: a pair of UTF-16 halves is never split at the limit.
            if (length + Character.charCount(point) > limit) break
            appendCodePoint(point)
        }
    }

    private fun selection(current: String, start: Int, end: Int): Pair<Int, Int> {
        if (start < 0 || end < 0) return current.length to current.length
        val a = start.coerceIn(0, current.length)
        val b = end.coerceIn(0, current.length)
        return min(a, b) to max(a, b)
    }
}
