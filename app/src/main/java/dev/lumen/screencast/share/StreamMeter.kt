package dev.lumen.screencast.share

/** What the phone actually sent to one viewer during the last second, from WebRTC's outbound statistics. */
data class SendSample(
    val fps: Double,
    /** Null for a viewer's first sample, which has nothing to compare its byte count with. */
    val bitrateBps: Long?,
    val width: Int,
    val height: Int,
    /** WebRTC's qualityLimitationReason: "none", "bandwidth", "cpu" or "other". */
    val limitation: String?,
) {
    companion object {
        /**
         * Folds the samples of several viewers into one reading: the lowest frame rate (the viewer that has
         * it worst), the total bitrate, and the first limitation that is not "none".
         */
        fun combine(samples: Collection<SendSample>): SendSample? {
            if (samples.isEmpty()) return null
            val bitrates = samples.mapNotNull { it.bitrateBps }
            val first = samples.first()
            return SendSample(
                fps = samples.minOf { it.fps },
                bitrateBps = if (bitrates.isEmpty()) null else bitrates.sum(),
                width = first.width,
                height = first.height,
                limitation = samples.mapNotNull { it.limitation }.firstOrNull { it != "none" } ?: first.limitation,
            )
        }
    }
}

/** The latest reading plus a short frame-rate history for the live graph. */
data class StreamMeter(
    val current: SendSample? = null,
    /** Frames per second, oldest first, one entry per second; at most [HISTORY] entries. */
    val fpsHistory: List<Float> = emptyList(),
    /** Number of readings so far; changes with every reading, even when the values repeat. */
    val readings: Long = 0,
) {
    fun record(sample: SendSample?): StreamMeter {
        if (sample == null) return copy(current = null, readings = readings + 1)
        return StreamMeter(
            current = sample,
            fpsHistory = (fpsHistory + sample.fps.toFloat()).takeLast(HISTORY),
            readings = readings + 1,
        )
    }

    companion object {
        const val HISTORY = 60
    }
}
