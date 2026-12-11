package dev.lumen.screencast.control

import android.content.Context
import android.util.Log
import dev.lumen.screencast.share.SettingsStore
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONException
import org.json.JSONObject
import java.lang.ref.WeakReference
import java.util.concurrent.CopyOnWriteArraySet

/** Whether PCs watching this phone may control it. */
enum class ControlState(val wire: String) {
    /** Lumen's accessibility service is not turned on in Android's settings. */
    SETUP("setup"),

    /** The service is on, but the person turned control off in Lumen. */
    OFF("off"),

    /** Viewers can tap, type and press buttons. */
    ON("on"),
}

/** A viewer's control channel, as seen by [RemoteControl]. */
interface ControlLink {
    /** Sends a message to the viewer. Safe from any thread; dropped when the channel is not open. */
    fun send(message: JSONObject)
}

/** Something a viewer asked the phone to do. Positions are 0 to 1 across and down the picture. */
internal sealed interface Command {
    data class Touch(val action: Action, val x: Double, val y: Double) : Command {
        enum class Action { DOWN, MOVE, UP, CANCEL }
    }

    /** [dx] and [dy] are how far the content should move, as parts of the picture's width and height. */
    data class Scroll(val x: Double, val y: Double, val dx: Double, val dy: Double) : Command
    data class Key(val key: ControlKey) : Command
    data class Type(val text: String) : Command
}

internal enum class ControlKey(val wire: String) {
    BACK("back"),
    HOME("home"),
    RECENTS("recents"),
    NOTIFICATIONS("notifications"),
    QUICK_SETTINGS("quick_settings"),
    LOCK("lock"),
    VOLUME_UP("volume_up"),
    VOLUME_DOWN("volume_down"),
    VOLUME_MUTE("volume_mute"),
    BACKSPACE("backspace"),
    ENTER("enter"),
}

/**
 * Control of this phone from the PCs watching it. Viewers send commands over an encrypted WebRTC data channel
 * that only PCs past the PIN (or saved ones) have (see [dev.lumen.screencast.rtc.ViewerPeer]); [ControlService],
 * Lumen's accessibility service, carries them out. Nothing happens unless the person turned that service on in
 * Android's settings and left control allowed in Lumen.
 *
 * Wire format (JSON text messages):
 *
 * viewer -> phone: `touch {action: down|move|up|cancel, x, y}`, `scroll {x, y, dx, dy}`, `key {key}`, `text {text}`
 * phone -> viewer: `control {state: on|off|setup}` when the channel opens and on every change,
 *                  `notice {code: no_field|password}` when typing has nowhere to go
 */
object RemoteControl {
    private const val TAG = "LumenControl"
    private const val MAX_MESSAGE_CHARS = 16_384
    internal const val MAX_TEXT_CHARS = 2_000

    private lateinit var store: SettingsStore

    private val _allowed = MutableStateFlow(true)

    /** The person's choice in Lumen; matters only once the service is on. */
    val allowed: StateFlow<Boolean> = _allowed.asStateFlow()

    private val _state = MutableStateFlow(ControlState.SETUP)
    val state: StateFlow<ControlState> = _state.asStateFlow()

    // Weak: Android owns the service and may drop it without unbinding when the process dies.
    @Volatile private var service: WeakReference<ControlService>? = null
    private val links = CopyOnWriteArraySet<ControlLink>()

    fun init(context: Context) {
        store = SettingsStore(context)
        _allowed.value = store.controlAllowed()
        refresh()
    }

    fun setAllowed(allowed: Boolean) {
        store.saveControlAllowed(allowed)
        _allowed.value = allowed
        refresh()
    }

    internal fun attach(service: ControlService) {
        this.service = WeakReference(service)
        Log.i(TAG, "Control service connected")
        refresh()
    }

    internal fun detach(service: ControlService) {
        if (this.service?.get() !== service) return
        this.service = null
        Log.i(TAG, "Control service disconnected")
        refresh()
    }

    /** Starts telling this viewer whether it may control the phone. */
    fun watch(link: ControlLink) {
        links += link
        link.send(stateMessage(_state.value))
    }

    /** The viewer left: lifts any finger it still holds down and stops telling it about changes. */
    fun forget(link: ControlLink) {
        links -= link
        service?.get()?.release(link)
    }

    /** Handles a message from a viewer's control channel. Any thread. */
    fun handle(link: ControlLink, text: String) {
        if (text.length > MAX_MESSAGE_CHARS || link !in links) return
        val target = service?.get() ?: return
        if (_state.value != ControlState.ON) return
        val command = parse(text) ?: return
        target.post(link, command)
    }

    private fun refresh() {
        val connected = service?.get() != null
        val next = when {
            !connected -> ControlState.SETUP
            _allowed.value -> ControlState.ON
            else -> ControlState.OFF
        }
        if (_state.value == next) return
        _state.value = next
        if (next != ControlState.ON) {
            // A finger held down from before must not stay down once control is off.
            val current = service?.get()
            links.forEach { current?.release(it) }
        }
        val message = stateMessage(next)
        links.forEach { it.send(message) }
    }

    private fun stateMessage(state: ControlState) = JSONObject().put("type", "control").put("state", state.wire)

    internal fun parse(text: String): Command? {
        val json = try {
            JSONObject(text)
        } catch (e: JSONException) {
            return null
        }
        return when (json.optString("type")) {
            "touch" -> {
                val action = when (json.optString("action")) {
                    "down" -> Command.Touch.Action.DOWN
                    "move" -> Command.Touch.Action.MOVE
                    "up" -> Command.Touch.Action.UP
                    "cancel" -> Command.Touch.Action.CANCEL
                    else -> return null
                }
                Command.Touch(action, json.optDouble("x", Double.NaN), json.optDouble("y", Double.NaN))
            }
            "scroll" -> Command.Scroll(
                x = json.optDouble("x", Double.NaN),
                y = json.optDouble("y", Double.NaN),
                dx = json.optDouble("dx", 0.0),
                dy = json.optDouble("dy", 0.0),
            )
            "key" -> {
                val name = json.optString("key")
                ControlKey.entries.firstOrNull { it.wire == name }?.let(Command::Key)
            }
            "text" -> ControlMath.typeable(json.optString("text"), MAX_TEXT_CHARS)
                .takeIf { it.isNotEmpty() }
                ?.let(Command::Type)
            else -> null
        }
    }
}
