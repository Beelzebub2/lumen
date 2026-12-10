package dev.lumen.screencast.share

import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

data class VideoSize(val width: Int, val height: Int) {
    override fun toString(): String = "$width × $height"
}

/**
 * Chooses the capture size for a given content size.
 *
 * The aspect ratio is preserved, the shorter side is capped by the user's resolution choice, and the
 * result is shrunk in small steps until the hardware encoder reports it can handle it.
 */
object CaptureSizing {
    private const val MIN_SIDE = 160
    private const val SHRINK_STEP = 0.92

    fun target(
        contentWidth: Int,
        contentHeight: Int,
        shortSideCap: Int?,
        widthAlignment: Int = 2,
        heightAlignment: Int = 2,
        isSupported: (width: Int, height: Int) -> Boolean = { _, _ -> true },
    ): VideoSize {
        require(contentWidth > 0 && contentHeight > 0) { "Invalid content size $contentWidth x $contentHeight" }
        val wAlign = max(2, widthAlignment)
        val hAlign = max(2, heightAlignment)
        val shortSide = min(contentWidth, contentHeight)
        var scale = if (shortSideCap != null && shortSide > shortSideCap) shortSideCap.toDouble() / shortSide else 1.0

        val capped = scaled(contentWidth, contentHeight, scale, wAlign, hAlign)
        var candidate = capped
        while (candidate.width >= MIN_SIDE && candidate.height >= MIN_SIDE) {
            if (isSupported(candidate.width, candidate.height)) return candidate
            scale *= SHRINK_STEP
            candidate = scaled(contentWidth, contentHeight, scale, wAlign, hAlign)
        }
        // Nothing was reported as supported: keep the capped size and let the encoder pipeline decide.
        return capped
    }

    private fun scaled(width: Int, height: Int, scale: Double, wAlign: Int, hAlign: Int): VideoSize =
        VideoSize(alignDown((width * scale).roundToInt(), wAlign), alignDown((height * scale).roundToInt(), hAlign))

    private fun alignDown(value: Int, alignment: Int): Int = max(alignment, value - value % alignment)
}
