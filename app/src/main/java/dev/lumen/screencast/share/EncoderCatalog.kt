package dev.lumen.screencast.share

import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.util.Log

/** The video encoder WebRTC will use, as far as it can be predicted from the platform codec list. */
data class EncoderProfile(
    /** Codec name as used in WebRTC capabilities ("H264", "VP8", "VP9"). */
    val codecName: String,
    val mimeType: String,
    val hardware: Boolean,
    val encoderName: String?,
    val widthAlignment: Int,
    val heightAlignment: Int,
    val maxBitrateBps: Int?,
    private val capabilities: MediaCodecInfo.VideoCapabilities?,
    /** Replaces the platform frame-rate check; for tests. */
    private val rateCheck: ((width: Int, height: Int, fps: Int) -> Boolean)? = null,
) {
    fun isSizeSupported(width: Int, height: Int): Boolean =
        capabilities?.isSizeSupported(width, height) ?: true

    /**
     * Whether the encoder can sustain [fps] at this size. Uses the measured performance points the vendor
     * publishes when there are any; otherwise the limits of the codec level. Without capabilities (software
     * encoding) only up to 60 fps is assumed.
     */
    fun isRateSupported(width: Int, height: Int, fps: Int): Boolean {
        rateCheck?.let { return it(width, height, fps) }
        val caps = capabilities ?: return fps <= 60
        val points = caps.supportedPerformancePoints
        if (!points.isNullOrEmpty()) {
            val wanted = MediaCodecInfo.VideoCapabilities.PerformancePoint(width, height, fps)
            return points.any { it.covers(wanted) }
        }
        return caps.areSizeAndRateSupported(width, height, fps.toDouble())
    }

    val label: String
        get() = buildString {
            append(
                when (codecName) {
                    "H264" -> "H.264"
                    else -> codecName
                }
            )
            append(if (hardware) " · hardware" else " · software")
        }
}

object EncoderCatalog {
    private const val TAG = "LumenEncoder"

    // Order of preference. H.264 is hardware-decoded by every desktop browser.
    private val preferred = listOf(
        "H264" to "video/avc",
        "VP8" to "video/x-vnd.on2.vp8",
        "VP9" to "video/x-vnd.on2.vp9",
    )

    // Same YUV formats WebRTC's HardwareVideoEncoderFactory requires (MediaCodecUtils.ENCODER_COLOR_FORMATS).
    private val webrtcColorFormats = setOf(
        19, // COLOR_FormatYUV420Planar (deprecated constant, still what WebRTC checks)
        21, // COLOR_FormatYUV420SemiPlanar
        0x7FA30C00, // QCOM_FormatYUV420SemiPlanar
        0x7FA30C04, // COLOR_QCOM_FORMATYUV420PackedSemiPlanar32m
    )

    fun select(): EncoderProfile {
        val infos = try {
            MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos.toList()
        } catch (e: RuntimeException) {
            Log.w(TAG, "Codec list unavailable", e)
            emptyList()
        }
        for ((name, mime) in preferred) {
            // WebRTC picks the first matching encoder in list order, so mirror that.
            val info = infos.firstOrNull { isUsableHardwareEncoder(it, mime) } ?: continue
            val caps = info.getCapabilitiesForType(mime)
            val video = caps.videoCapabilities
            val profile = EncoderProfile(
                codecName = name,
                mimeType = mime,
                hardware = true,
                encoderName = info.name,
                widthAlignment = video?.widthAlignment ?: 2,
                heightAlignment = video?.heightAlignment ?: 2,
                maxBitrateBps = video?.bitrateRange?.upper,
                capabilities = video,
            )
            Log.i(TAG, "Using ${info.name} for $name (max ${profile.maxBitrateBps} bps)")
            return profile
        }
        Log.w(TAG, "No hardware video encoder found; falling back to software VP8")
        return EncoderProfile(
            codecName = "VP8",
            mimeType = "video/x-vnd.on2.vp8",
            hardware = false,
            encoderName = null,
            widthAlignment = 2,
            heightAlignment = 2,
            maxBitrateBps = null,
            capabilities = null,
        )
    }

    private fun isUsableHardwareEncoder(info: MediaCodecInfo, mime: String): Boolean {
        if (!info.isEncoder || !info.isHardwareAccelerated) return false
        if (info.supportedTypes.none { it.equals(mime, ignoreCase = true) }) return false
        return try {
            info.getCapabilitiesForType(mime).colorFormats.any { it in webrtcColorFormats }
        } catch (e: IllegalArgumentException) {
            false
        }
    }
}
