package dev.lumen.screencast.share

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class StreamPlannerTest {

    private val standard = DeviceLimits.Standard
    private val fast = DeviceLimits(displayMaxHz = 120, encoderMaxFps = 120)

    private fun encoder(
        hardware: Boolean = true,
        maxBitrate: Int? = null,
        rateCheck: ((Int, Int, Int) -> Boolean)? = null,
    ) = EncoderProfile(
        codecName = "H264",
        mimeType = "video/avc",
        hardware = hardware,
        encoderName = "test",
        widthAlignment = 2,
        heightAlignment = 2,
        maxBitrateBps = maxBitrate,
        capabilities = null,
        rateCheck = rateCheck,
    )

    @Test
    fun maximumPresetUsesRequestedBitrate() {
        val planner = StreamPlanner(QualityPreset.MAXIMUM.settings(standard), encoder())
        assertEquals(50_000_000, planner.maxBitrateBps)
        assertEquals(5_000_000, planner.minBitrateBps)
        assertEquals(25_000_000, planner.startBitrateBps)
        assertEquals(60, planner.fps)
        assertEquals(VideoSize(1440, 3120), planner.sizeFor(1440, 3120))
    }

    @Test
    fun bitrateIsClampedToEncoderLimit() {
        val planner = StreamPlanner(QualityPreset.MAXIMUM.settings(standard), encoder(maxBitrate = 20_000_000))
        assertEquals(20_000_000, planner.maxBitrateBps)
        assertTrue(planner.minBitrateBps <= planner.startBitrateBps)
        assertTrue(planner.startBitrateBps <= planner.maxBitrateBps)
    }

    @Test
    fun softwareEncoderIsCappedTo720p() {
        val planner = StreamPlanner(QualityPreset.MAXIMUM.settings(standard), encoder(hardware = false))
        assertEquals(VideoSize(720, 1560), planner.sizeFor(1440, 3120))
    }

    @Test
    fun lowBitrateKeepsFloorBelowMaximum() {
        val settings = StreamSettings(ResolutionOption.P720, FrameRateOption.FPS30, BitrateOption.MBPS8)
        val planner = StreamPlanner(settings, encoder())
        assertEquals(8_000_000, planner.maxBitrateBps)
        assertEquals(1_500_000, planner.minBitrateBps)
        assertEquals(4_000_000, planner.startBitrateBps)
    }

    @Test
    fun presetsAreRecognised() {
        listOf(standard, fast).forEach { limits ->
            QualityPreset.entries.forEach { assertEquals(it, QualityPreset.matching(it.settings(limits), limits)) }
        }
        val custom = StreamSettings(ResolutionOption.P1440, FrameRateOption.FPS30, BitrateOption.MBPS80)
        assertEquals(null, QualityPreset.matching(custom, standard))
    }

    @Test
    fun maximumUsesTheFastestRateThePhoneOffers() {
        assertEquals(FrameRateOption.FPS60, QualityPreset.MAXIMUM.settings(standard).frameRate)
        assertEquals(FrameRateOption.FPS120, QualityPreset.MAXIMUM.settings(fast).frameRate)
        assertEquals(FrameRateOption.FPS90, QualityPreset.MAXIMUM.settings(DeviceLimits(90, 120)).frameRate)
    }

    @Test
    fun frameRateOptionsFollowTheScreen() {
        assertEquals(listOf(FrameRateOption.FPS30, FrameRateOption.FPS60), standard.frameRates)
        // 90 fps would judder on a 120 Hz screen, so it is only offered on 90 Hz screens.
        assertEquals(listOf(FrameRateOption.FPS30, FrameRateOption.FPS60, FrameRateOption.FPS120), fast.frameRates)
        assertEquals(
            listOf(FrameRateOption.FPS30, FrameRateOption.FPS60, FrameRateOption.FPS90),
            DeviceLimits(displayMaxHz = 90, encoderMaxFps = 120).frameRates,
        )
        // A 120 Hz screen with an encoder that stops at 60 fps.
        assertEquals(standard.frameRates, DeviceLimits(displayMaxHz = 120, encoderMaxFps = 60).frameRates)
        assertEquals(FrameRateOption.FPS120, DeviceLimits(displayMaxHz = 144, encoderMaxFps = 120).topFrameRate)
    }

    @Test
    fun savedRatesAreFittedToThePhone() {
        val saved = StreamSettings(ResolutionOption.NATIVE, FrameRateOption.FPS120, BitrateOption.MBPS50)
        assertEquals(FrameRateOption.FPS60, saved.fitTo(standard).frameRate)
        assertEquals(FrameRateOption.FPS120, saved.fitTo(fast).frameRate)
        assertEquals(FrameRateOption.FPS60, saved.copy(frameRate = FrameRateOption.FPS90).fitTo(fast).frameRate)
    }

    @Test
    fun frameRateNeverExceedsTheScreen() {
        val settings = StreamSettings(ResolutionOption.NATIVE, FrameRateOption.FPS120, BitrateOption.MBPS50)
        assertEquals(60, StreamPlanner(settings, encoder(), standard).fps)
        assertEquals(120, StreamPlanner(settings, encoder(), fast).fps)
        assertEquals(60, StreamPlanner(settings, encoder(hardware = false), fast).fps)
    }

    @Test
    fun sizeShrinksUntilTheEncoderSustains120Fps() {
        // An encoder rated for 1920 x 1080 at 120 fps, as an area in either orientation.
        val fullHd120 = encoder(rateCheck = { w, h, fps -> fps <= 60 || w.toLong() * h <= 1920L * 1080 })
        val settings = StreamSettings(ResolutionOption.NATIVE, FrameRateOption.FPS120, BitrateOption.MBPS50)
        val size = StreamPlanner(settings, fullHd120, fast).sizeFor(1080, 2340)
        assertTrue(size.width.toLong() * size.height <= 1920L * 1080)
        assertTrue(size.width >= 900)
        // Aspect ratio stays within rounding of the screen's.
        assertEquals(1080.0 / 2340.0, size.width.toDouble() / size.height, 0.01)
        // At 60 fps the same encoder keeps the native size.
        val at60 = StreamPlanner(settings.copy(frameRate = FrameRateOption.FPS60), fullHd120, fast)
        assertEquals(VideoSize(1080, 2340), at60.sizeFor(1080, 2340))
    }

    @Test
    fun meterCombinesViewers() {
        val a = SendSample(fps = 118.0, bitrateBps = 20_000_000, width = 1080, height = 2340, limitation = "none")
        val b = SendSample(fps = 96.0, bitrateBps = null, width = 1080, height = 2340, limitation = "bandwidth")
        val combined = SendSample.combine(listOf(a, b))!!
        assertEquals(96.0, combined.fps, 0.0)
        assertEquals(20_000_000L, combined.bitrateBps)
        assertEquals("bandwidth", combined.limitation)
        assertEquals(null, SendSample.combine(emptyList()))

        var meter = StreamMeter()
        repeat(StreamMeter.HISTORY + 5) { meter = meter.record(a.copy(fps = it.toDouble())) }
        assertEquals(StreamMeter.HISTORY, meter.fpsHistory.size)
        assertEquals((StreamMeter.HISTORY + 4).toFloat(), meter.fpsHistory.last(), 0f)
        assertEquals(null, meter.record(null).current)
    }

    @Test
    fun generatedPinsAreSixDigits() {
        repeat(200) { assertTrue(Pin.isValid(Pin.generate())) }
    }
}
