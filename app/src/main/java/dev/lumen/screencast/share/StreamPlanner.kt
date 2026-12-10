package dev.lumen.screencast.share

import kotlin.math.max
import kotlin.math.min

/** Turns the user's quality settings, the screen's refresh rate and the encoder's limits into stream parameters. */
class StreamPlanner(
    settings: StreamSettings,
    val encoder: EncoderProfile,
    limits: DeviceLimits = DeviceLimits.Standard,
) {
    private val shortSideCap: Int? = when {
        encoder.hardware -> settings.resolution.shortSideCap
        // A software encoder cannot keep up with native phone resolutions.
        else -> min(settings.resolution.shortSideCap ?: SOFTWARE_SHORT_SIDE, SOFTWARE_SHORT_SIDE)
    }

    /** Never above what the screen produces; a software encoder stays at 60 fps or less. */
    val fps: Int = run {
        val capped = min(settings.frameRate.fps, limits.maxFps)
        if (encoder.hardware) capped else min(capped, 60)
    }

    val maxBitrateBps: Int = run {
        val requested = settings.bitrate.mbps * 1_000_000
        val encoderLimit = encoder.maxBitrateBps?.takeIf { it >= MIN_FLOOR_BPS }
        if (encoderLimit != null) min(requested, encoderLimit) else requested
    }

    /** Floor for the bandwidth estimate so the picture never collapses to a blurry trickle. */
    val minBitrateBps: Int = min(maxBitrateBps, max(MIN_FLOOR_BPS, maxBitrateBps / 10))

    /** Start high so the first seconds are already sharp; WebRTC probes and adapts from here. */
    val startBitrateBps: Int = max(minBitrateBps, maxBitrateBps / 2)

    fun sizeFor(contentWidth: Int, contentHeight: Int): VideoSize = CaptureSizing.target(
        contentWidth = contentWidth,
        contentHeight = contentHeight,
        shortSideCap = shortSideCap,
        widthAlignment = encoder.widthAlignment,
        heightAlignment = encoder.heightAlignment,
        // Above 60 fps the size shrinks until the encoder can keep up; up to 60 fps only the size is checked,
        // as before 90/120 fps existed.
        isSupported = { width, height ->
            encoder.isSizeSupported(width, height) && (fps <= 60 || encoder.isRateSupported(width, height, fps))
        },
    )

    private companion object {
        const val SOFTWARE_SHORT_SIDE = 720
        const val MIN_FLOOR_BPS = 1_500_000
    }
}
