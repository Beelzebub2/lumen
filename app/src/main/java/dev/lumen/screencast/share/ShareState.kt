package dev.lumen.screencast.share

import android.content.Context
import dev.lumen.screencast.rtc.Presentation
import dev.lumen.screencast.server.SavedPcs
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
        /** True when the phone's own sound goes out with the picture. */
        val sound: Boolean,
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

    private val _sound = MutableStateFlow(true)
    val sound: StateFlow<Boolean> = _sound.asStateFlow()

    /** PCs that connect without the PIN, most recently seen first. */
    private val _savedPcs = MutableStateFlow<List<SavedPcs.Pc>>(emptyList())
    val savedPcs: StateFlow<List<SavedPcs.Pc>> = _savedPcs.asStateFlow()

    /** The store behind [savedPcs]; the sharing service checks keys against it. */
    lateinit var savedPcStore: SavedPcs
        private set

    /** The PC screen a viewer is sending to this phone, or null. */
    private val _presentation = MutableStateFlow<Presentation?>(null)
    val presentation: StateFlow<Presentation?> = _presentation.asStateFlow()

    /** Stable ID the desktop app uses to recognise this phone; known once [init] ran. */
    var deviceId: String = ""
        private set

    /** What this phone can stream at; known once [init] ran. */
    var limits: DeviceLimits = DeviceLimits.Standard
        private set

    private lateinit var store: SettingsStore

    fun init(context: Context) {
        store = SettingsStore(context)
        limits = DeviceLimits.detect(context, EncoderCatalog.select())
        _settings.value = store.loadSettings(defaults = QualityPreset.MAXIMUM.settings(limits)).fitTo(limits)
        _pin.value = store.pin()
        _sound.value = store.sound()
        deviceId = store.deviceId()
        savedPcStore = SavedPcs(read = store::savedPcs, write = store::saveSavedPcs)
        savedPcStore.observe { _savedPcs.value = it }
    }

    /** Makes a saved PC ask for the PIN again. */
    fun forgetPc(id: String) {
        savedPcStore.forget(id)
    }

    fun setSound(enabled: Boolean) {
        store.saveSound(enabled)
        _sound.value = enabled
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
        if (status !is ShareStatus.Live) {
            _meter.value = StreamMeter()
            _presentation.value = null
        }
        _status.value = status
    }

    internal fun setPresentation(presentation: Presentation?) {
        _presentation.value = presentation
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
