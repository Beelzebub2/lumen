package dev.lumen.screencast.rtc

import org.junit.Assert.assertEquals
import org.junit.Test

class CodecOrderTest {
    private data class Codec(val name: String, val params: Map<String, String> = emptyMap())

    private fun order(codecs: List<Codec>, preferred: String) =
        CodecOrder.prefer(codecs, preferred, { it.name }, { it.params })

    @Test
    fun preferredCodecMovesFirstAndOthersKeepOrder() {
        val codecs = listOf(Codec("VP8"), Codec("rtx"), Codec("VP9"), Codec("H264"), Codec("red"), Codec("ulpfec"))
        val result = order(codecs, "H264")
        assertEquals(listOf("H264", "VP8", "rtx", "VP9", "red", "ulpfec"), result.map { it.name })
    }

    @Test
    fun h264ProfilesAreRanked() {
        val baseline = Codec("H264", mapOf("profile-level-id" to "42e01f", "packetization-mode" to "1"))
        val high = Codec("H264", mapOf("profile-level-id" to "640c1f", "packetization-mode" to "1"))
        val modeZero = Codec("H264", mapOf("profile-level-id" to "640c1f", "packetization-mode" to "0"))
        val result = order(listOf(Codec("VP8"), modeZero, baseline, high), "H264")
        assertEquals(listOf(high, baseline, modeZero, Codec("VP8")), result)
    }

    @Test
    fun missingPreferredCodecKeepsList() {
        val codecs = listOf(Codec("VP8"), Codec("VP9"))
        assertEquals(codecs, order(codecs, "H264"))
    }
}
