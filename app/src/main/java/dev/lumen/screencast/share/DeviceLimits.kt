package dev.lumen.screencast.share

import android.content.Context
import android.hardware.display.DisplayManager
import android.view.Display
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * How fast this phone can stream: the top refresh rate of its screen (Android only produces new frames that
 * fast) and the top frame rate its encoder handles at 720p.
 */
data class DeviceLimits(val displayMaxHz: Int, val encoderMaxFps: Int) {

    val maxFps: Int get() = max(MIN_FPS, min(displayMaxHz, encoderMaxFps))

    /**
     * Frame rates worth offering. 90 fps is offered only on 90 Hz screens: on a 120 Hz screen it would drop
     * every fourth frame and judder, so those screens get 120 instead.
     */
    val frameRates: List<FrameRateOption>
        get() = FrameRateOption.entries.filter { option ->
            when (option) {
                FrameRateOption.FPS90 -> maxFps in 90 until 120
                else -> option.fps <= maxFps
            }
        }

    val topFrameRate: FrameRateOption get() = frameRates.last()

    companion object {
        private const val MIN_FPS = 30

        /** A plain 60 Hz phone. */
        val Standard = DeviceLimits(displayMaxHz = 60, encoderMaxFps = 60)

        fun detect(context: Context, encoder: EncoderProfile): DeviceLimits {
            val display = context.getSystemService(DisplayManager::class.java)?.getDisplay(Display.DEFAULT_DISPLAY)
            val displayHz = display?.supportedModes
                ?.maxOfOrNull { it.refreshRate }
                ?.roundToInt()
                ?: 60
            // Checked at 720p: a rate the encoder only reaches at thumbnail sizes is not worth offering.
            val encoderFps = listOf(120, 90).firstOrNull { encoder.isRateSupported(1280, 720, it) } ?: 60
            return DeviceLimits(displayMaxHz = max(MIN_FPS, displayHz), encoderMaxFps = encoderFps)
        }
    }
}
