package dev.lumen.screencast.share

import android.content.Context
import androidx.core.content.edit
import java.security.SecureRandom
import java.util.UUID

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

/** Persists quality choices, the sound and control switches, the viewer PIN, the saved PCs and this phone's discovery ID. */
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

    /** Whether the phone's own sound is sent along with the picture. On unless turned off. */
    fun sound(): Boolean = prefs.getBoolean(KEY_SOUND, true)

    fun saveSound(enabled: Boolean) {
        prefs.edit { putBoolean(KEY_SOUND, enabled) }
    }

    /**
     * A random ID that lets the desktop app recognise this phone when its address changes. It identifies the
     * install, not the person: it is created on first use and never leaves the local network.
     */
    fun deviceId(): String {
        prefs.getString(KEY_DEVICE_ID, null)?.let { return it }
        val id = UUID.randomUUID().toString()
        prefs.edit { putString(KEY_DEVICE_ID, id) }
        return id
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

    /** Whether PCs may control the phone once Lumen's accessibility service is on. On unless turned off. */
    fun controlAllowed(): Boolean = prefs.getBoolean(KEY_CONTROL, true)

    fun saveControlAllowed(allowed: Boolean) {
        prefs.edit { putBoolean(KEY_CONTROL, allowed) }
    }

    /** The PCs that connect without the PIN, as text kept by [dev.lumen.screencast.server.SavedPcs]. */
    fun savedPcs(): String? = prefs.getString(KEY_SAVED_PCS, null)

    fun saveSavedPcs(text: String) {
        prefs.edit { putString(KEY_SAVED_PCS, text) }
    }

    private inline fun <reified T : Enum<T>> enumOrDefault(name: String?, default: T): T =
        enumValues<T>().firstOrNull { it.name == name } ?: default

    private companion object {
        const val KEY_RESOLUTION = "resolution"
        const val KEY_FPS = "fps"
        const val KEY_BITRATE = "bitrate"
        const val KEY_PIN = "pin"
        const val KEY_SOUND = "sound"
        const val KEY_DEVICE_ID = "device_id"
        const val KEY_SAVED_PCS = "saved_pcs"
        const val KEY_CONTROL = "control"
    }
}

object Pin {
    const val LENGTH = 6
    private val random = SecureRandom()

    fun generate(): String = buildString(LENGTH) { repeat(LENGTH) { append(random.nextInt(10)) } }

    fun isValid(value: String): Boolean = value.length == LENGTH && value.all { it in '0'..'9' }
}
