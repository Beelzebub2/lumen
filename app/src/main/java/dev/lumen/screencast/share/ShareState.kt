package dev.lumen.screencast.share

import android.content.Context
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

sealed interface ShareStatus {
    data object Idle : ShareStatus
    data object Starting : ShareStatus
    data class Live(
        val port: Int,
        val pin: String,
        val viewers: Int,
        val size: VideoSize,
        val fps: Int,
        val maxBitrateMbps: Int,
        val codecLabel: String,
        /** SystemClock.elapsedRealtime() when sharing started. */
        val startedAt: Long,
    ) : ShareStatus
}

/** Process-wide state shared by the sharing service and the UI. */
object ShareState {
    private val _status = MutableStateFlow<ShareStatus>(ShareStatus.Idle)
    val status: StateFlow<ShareStatus> = _status.asStateFlow()

    private val _error = MutableStateFlow<String?>(null)
    val error: StateFlow<String?> = _error.asStateFlow()

    private val _settings = MutableStateFlow(StreamSettings())
    val settings: StateFlow<StreamSettings> = _settings.asStateFlow()

    private val _pin = MutableStateFlow("")
    val pin: StateFlow<String> = _pin.asStateFlow()

    private val _meter = MutableStateFlow(StreamMeter())
    val meter: StateFlow<StreamMeter> = _meter.asStateFlow()

    /** What this phone can stream at; known once [init] ran. */
    var limits: DeviceLimits = DeviceLimits.Standard
        private set

    private lateinit var store: SettingsStore

    fun init(context: Context) {
        store = SettingsStore(context)
        limits = DeviceLimits.detect(context, EncoderCatalog.select())
        _settings.value = store.loadSettings(defaults = QualityPreset.MAXIMUM.settings(limits)).fitTo(limits)
        _pin.value = store.pin()
    }

    fun updateSettings(settings: StreamSettings) {
        val fitted = settings.fitTo(limits)
        store.saveSettings(fitted)
        _settings.value = fitted
    }

    fun regeneratePin() {
        _pin.value = store.regeneratePin()
    }

    internal fun setStatus(status: ShareStatus) {
        if (status !is ShareStatus.Live) _meter.value = StreamMeter()
        _status.value = status
    }

    internal fun recordSample(sample: SendSample?) {
        if (_status.value !is ShareStatus.Live) return
        _meter.value = _meter.value.record(sample)
    }

    internal fun updateLive(transform: (ShareStatus.Live) -> ShareStatus.Live) {
        while (true) {
            val current = _status.value as? ShareStatus.Live ?: return
            if (_status.compareAndSet(current, transform(current))) return
        }
    }

    fun reportError(message: String) {
        _error.value = message
    }

    fun clearError() {
        _error.value = null
    }
}
