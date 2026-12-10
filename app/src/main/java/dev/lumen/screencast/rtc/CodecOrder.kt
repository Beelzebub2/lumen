package dev.lumen.screencast.rtc

/**
 * Orders sender codec capabilities so the preferred codec is offered first.
 * Everything else (other codecs, RTX, RED, FEC) keeps its original relative order so negotiation can still
 * fall back if the browser lacks the preferred codec.
 */
object CodecOrder {
    fun <T> prefer(
        codecs: List<T>,
        preferredName: String,
        nameOf: (T) -> String,
        paramsOf: (T) -> Map<String, String>,
    ): List<T> {
        val (preferred, rest) = codecs.partition { nameOf(it).equals(preferredName, ignoreCase = true) }
        val rankedPreferred = preferred.sortedBy { rank(paramsOf(it)) }
        return rankedPreferred + rest
    }

    // Lower is better. Only H.264 carries these parameters; other codecs all rank equally.
    private fun rank(params: Map<String, String>): Int {
        val packetizationMode = params["packetization-mode"]
        val profile = params["profile-level-id"]?.lowercase()
        var score = 0
        if (packetizationMode != null && packetizationMode != "1") score += 10
        if (profile != null) {
            score += when {
                profile.startsWith("64") -> 0 // High
                profile.startsWith("4d") -> 1 // Main
                profile.startsWith("42e0") -> 2 // Constrained Baseline
                else -> 3
            }
        }
        return score
    }
}
