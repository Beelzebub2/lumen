package dev.lumen.screencast.share

import android.content.Context
import androidx.core.content.edit
import java.security.SecureRandom

/** Upper bound for the shorter side of the captured picture. `null` keeps the phone's native resolution. */
enum class ResolutionOption(val label: String, val shortSideCap: Int?) {
    NATIVE("Native", null),
    P1440("1440p", 1440),
    P1080("1080p", 1080),
    P720("720p", 720),
}

enum class FrameRateOption(val label: String, val fps: Int) {
    FPS30("30 fps", 30),
    FPS60("60 fps", 60),
    FPS90("90 fps", 90),
    FPS120("120 fps", 120),
}

enum class BitrateOption(val label: String, val mbps: Int) {
    MBPS8("8", 8),
    MBPS16("16", 16),
    MBPS30("30", 30),
    MBPS50("50", 50),
    MBPS80("80", 80),
}

data class StreamSettings(
    val resolution: ResolutionOption = ResolutionOption.NATIVE,
    val frameRate: FrameRateOption = FrameRateOption.FPS60,
    val bitrate: BitrateOption = BitrateOption.MBPS50,
) {
    /** The same settings with a frame rate this phone offers: the closest one not above the chosen one. */
    fun fitTo(limits: DeviceLimits): StreamSettings {
        val offered = limits.frameRates
        if (frameRate in offered) return this
        val fitted = offered.lastOrNull { it.fps <= frameRate.fps } ?: offered.first()
        return copy(frameRate = fitted)
    }
}

/** Ready-made settings. Maximum uses the highest frame rate this phone can stream. */
enum class QualityPreset(val label: String) {
    MAXIMUM("Maximum"),
    HIGH("High"),
    BALANCED("Balanced");

    fun settings(limits: DeviceLimits): StreamSettings = when (this) {
        MAXIMUM -> StreamSettings(ResolutionOption.NATIVE, limits.topFrameRate, BitrateOption.MBPS50)
        HIGH -> StreamSettings(ResolutionOption.P1080, FrameRateOption.FPS60, BitrateOption.MBPS16)
        BALANCED -> StreamSettings(ResolutionOption.P720, FrameRateOption.FPS30, BitrateOption.MBPS8)
    }

    companion object {
        fun matching(settings: StreamSettings, limits: DeviceLimits): QualityPreset? =
            entries.firstOrNull { it.settings(limits) == settings }
    }
}

/** Persists quality choices and the viewer PIN. */
class SettingsStore(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("lumen", Context.MODE_PRIVATE)

    fun loadSettings(defaults: StreamSettings): StreamSettings {
        return StreamSettings(
            resolution = enumOrDefault(prefs.getString(KEY_RESOLUTION, null), defaults.resolution),
            frameRate = enumOrDefault(prefs.getString(KEY_FPS, null), defaults.frameRate),
            bitrate = enumOrDefault(prefs.getString(KEY_BITRATE, null), defaults.bitrate),
        )
    }

    fun saveSettings(settings: StreamSettings) {
        prefs.edit {
            putString(KEY_RESOLUTION, settings.resolution.name)
            putString(KEY_FPS, settings.frameRate.name)
            putString(KEY_BITRATE, settings.bitrate.name)
        }
    }

    /** Returns the persisted PIN, creating one on first use. */
    fun pin(): String {
        val existing = prefs.getString(KEY_PIN, null)
        if (existing != null && Pin.isValid(existing)) return existing
        return regeneratePin()
    }

    fun regeneratePin(): String {
        val pin = Pin.generate()
        prefs.edit { putString(KEY_PIN, pin) }
        return pin
    }

    private inline fun <reified T : Enum<T>> enumOrDefault(name: String?, default: T): T =
        enumValues<T>().firstOrNull { it.name == name } ?: default

    private companion object {
        const val KEY_RESOLUTION = "resolution"
        const val KEY_FPS = "fps"
        const val KEY_BITRATE = "bitrate"
        const val KEY_PIN = "pin"
    }
}

object Pin {
    const val LENGTH = 6
    private val random = SecureRandom()

    fun generate(): String = buildString(LENGTH) { repeat(LENGTH) { append(random.nextInt(10)) } }

    fun isValid(value: String): Boolean = value.length == LENGTH && value.all { it in '0'..'9' }
}
