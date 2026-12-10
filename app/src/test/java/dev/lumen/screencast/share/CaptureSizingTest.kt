package dev.lumen.screencast.share

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class CaptureSizingTest {

    @Test
    fun nativeResolutionIsKept() {
        assertEquals(VideoSize(1440, 3120), CaptureSizing.target(1440, 3120, shortSideCap = null))
    }

    @Test
    fun shortSideCapPreservesAspectRatio() {
        assertEquals(VideoSize(1080, 2340), CaptureSizing.target(1440, 3120, shortSideCap = 1080))
        assertEquals(VideoSize(2340, 1080), CaptureSizing.target(3120, 1440, shortSideCap = 1080))
    }

    @Test
    fun capLargerThanContentDoesNotUpscale() {
        assertEquals(VideoSize(1080, 2400), CaptureSizing.target(1080, 2400, shortSideCap = 1440))
    }

    @Test
    fun resultIsAlwaysEven() {
        val size = CaptureSizing.target(1081, 2221, shortSideCap = null)
        assertEquals(0, size.width % 2)
        assertEquals(0, size.height % 2)
        assertEquals(VideoSize(1080, 2220), size)
    }

    @Test
    fun encoderAlignmentIsRespected() {
        val size = CaptureSizing.target(1080, 2400, shortSideCap = null, widthAlignment = 16, heightAlignment = 16)
        assertEquals(0, size.width % 16)
        assertEquals(0, size.height % 16)
    }

    @Test
    fun shrinksUntilEncoderSupportsSize() {
        // Encoder limited to 2304 pixels in either dimension.
        val size = CaptureSizing.target(1440, 3120, shortSideCap = null) { w, h -> w <= 2304 && h <= 2304 }
        assertTrue(size.height <= 2304)
        assertTrue(size.width <= 2304)
        val aspect = size.height.toDouble() / size.width
        assertEquals(3120.0 / 1440.0, aspect, 0.01)
    }

    @Test
    fun fallsBackToCappedSizeWhenNothingIsSupported() {
        assertEquals(VideoSize(720, 1560), CaptureSizing.target(1440, 3120, shortSideCap = 720) { _, _ -> false })
    }
}
