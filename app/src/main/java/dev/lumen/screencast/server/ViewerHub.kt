package dev.lumen.screencast.server

import android.util.Log
import dev.lumen.screencast.rtc.RtcEngine
import dev.lumen.screencast.rtc.ViewerPeer
import io.ktor.server.websocket.DefaultWebSocketServerSession
import io.ktor.websocket.CloseReason
import io.ktor.websocket.Frame
import io.ktor.websocket.close
import io.ktor.websocket.readText
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONException
import org.json.JSONObject
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger

/**
 * WebRTC signaling over a WebSocket. Protocol (JSON text frames):
 *
 * browser -> phone: `hello {pin, remember?, name?, pc?}` or `hello {key}`, `answer {sdp}`,
 *                   `ice {candidate, sdpMid, sdpMLineIndex}`, `present {on, source?}`, `bye`
 * phone -> browser: `welcome {device, id, codec, sound, saved, key?}`, `offer {sdp, presentMid?}`, `ice {...}`,
 *                   `present {on: false}`, `error {code, retryAfter?}`, `bye {reason}`
 *
 * `remember` asks the phone to save the PC once the PIN is right: the welcome then carries a `key` that the PC
 * sends instead of the PIN from then on. `name` is how the phone lists the PC, and `pc` the PC's own lasting ID,
 * so saving the same PC again replaces its entry. `saved` says the PC is saved. A key the phone no longer knows gets
 * `error {code: "unknown_key"}` (see [Gatekeeper]).
 *
 * `present` is the PC screen going to the phone: the browser fills the offer's receive-only video slot
 * (`presentMid`) and says so; the phone answers `present {on: false}` when the user closes it there.
 */
class ViewerHub(
    private val engine: RtcEngine,
    private val gate: Gatekeeper,
    private val deviceName: String,
    private val deviceId: String,
    private val codecLabel: String,
    private val sound: Boolean,
    private val maxViewers: Int = MAX_VIEWERS,
) {
    private val viewerSlots = AtomicInteger(0)
    private val outboxes = ConcurrentHashMap.newKeySet<Channel<String>>()

    @Volatile private var shuttingDown = false

    suspend fun handle(session: DefaultWebSocketServerSession, client: String) {
        val hello = withTimeoutOrNull(HELLO_TIMEOUT_MS) {
            (session.incoming.receiveCatching().getOrNull() as? Frame.Text)?.readText()
        }?.let(::parse)

        if (hello == null || hello.optString("type") != "hello") {
            session.reject("protocol")
            return
        }
        if (shuttingDown) {
            session.reject("unavailable")
            return
        }
        val outcome = gate.admit(
            client = client,
            pin = hello.optString("pin"),
            key = hello.optString("key"),
            remember = hello.optBoolean("remember", false),
        )
        if (outcome is Gatekeeper.Outcome.Refused) {
            Log.w(TAG, "Refused $client: ${outcome.code}")
            session.reject(outcome.code, retryAfterMs = outcome.retryAfterMs)
            return
        }
        outcome as Gatekeeper.Outcome.Admitted
        if (viewerSlots.incrementAndGet() > maxViewers) {
            viewerSlots.decrementAndGet()
            session.reject("busy")
            return
        }
        try {
            // Saved only once a slot is free, so a PC turned away never gets a key it can't use.
            val saved = if (outcome.save) gate.save(hello.optString("name"), hello.optString("pc")) else null
            val pc = outcome.savedPc ?: saved?.first
            runViewer(session, client, pc, newKey = saved?.second)
        } finally {
            viewerSlots.decrementAndGet()
        }
    }

    /** Tells every viewer that sharing stopped and closes their connections. */
    fun shutdown() {
        shuttingDown = true
        val bye = JSONObject().put("type", "bye").put("reason", "stopped").toString()
        outboxes.forEach { outbox ->
            outbox.trySend(bye)
            outbox.close()
        }
    }

    private suspend fun runViewer(
        session: DefaultWebSocketServerSession,
        client: String,
        pc: SavedPcs.Pc?,
        newKey: String?,
    ) {
        // Closing the outbox means: flush what is queued, then close the WebSocket.
        val outbox = Channel<String>(Channel.UNLIMITED)
        outboxes += outbox
        session.launch {
            try {
                for (text in outbox) session.send(Frame.Text(text))
                session.close(CloseReason(CloseReason.Codes.NORMAL, "bye"))
            } catch (e: Exception) {
                // The browser went away first; nothing left to deliver.
            }
        }

        val signals = object : ViewerPeer.Signals {
            override fun send(message: JSONObject) {
                outbox.trySend(message.toString())
            }

            override fun onFailed(reason: String) {
                outbox.trySend(JSONObject().put("type", "bye").put("reason", reason).toString())
                outbox.close()
            }
        }

        val peer = withContext(Dispatchers.IO) { engine.createPeer(signals) }
        if (peer == null) {
            outbox.trySend(errorJson("unavailable"))
            outbox.close()
            outboxes -= outbox
            return
        }
        Log.i(TAG, if (pc != null) "Saved PC connected from $client" else "Viewer connected from $client")
        try {
            val welcome = JSONObject()
                .put("type", "welcome")
                .put("device", deviceName)
                .put("id", deviceId)
                .put("codec", codecLabel)
                .put("sound", sound)
                .put("saved", pc != null)
            if (newKey != null) welcome.put("key", newKey)
            outbox.trySend(welcome.toString())
            if (shuttingDown) return
            peer.start()
            for (frame in session.incoming) {
                if (frame !is Frame.Text) continue
                val message = parse(frame.readText()) ?: continue
                when (message.optString("type")) {
                    "answer" -> message.optString("sdp").takeIf { it.isNotBlank() }?.let(peer::onAnswer)
                    "ice" -> peer.onRemoteCandidate(
                        sdpMid = message.optString("sdpMid").takeIf { it.isNotEmpty() },
                        sdpMLineIndex = message.optInt("sdpMLineIndex", 0),
                        candidate = message.optString("candidate"),
                    )
                    "present" -> engine.onPresent(
                        peer = peer,
                        on = message.optBoolean("on", false),
                        source = message.optString("source").take(MAX_SOURCE_LENGTH).ifBlank { "your PC" },
                    )
                    "bye" -> break
                }
            }
        } finally {
            Log.i(TAG, "Viewer from $client left")
            peer.close()
            outbox.close()
            outboxes -= outbox
        }
    }

    private suspend fun DefaultWebSocketServerSession.reject(code: String, retryAfterMs: Long = 0) {
        try {
            send(Frame.Text(errorJson(code, retryAfterMs)))
            close(CloseReason(CloseReason.Codes.VIOLATED_POLICY, code))
        } catch (e: Exception) {
            // Connection already gone.
        }
    }

    private fun errorJson(code: String, retryAfterMs: Long = 0): String {
        val json = JSONObject().put("type", "error").put("code", code)
        if (retryAfterMs > 0) json.put("retryAfter", (retryAfterMs + 999) / 1000)
        return json.toString()
    }

    private fun parse(text: String): JSONObject? = try {
        JSONObject(text)
    } catch (e: JSONException) {
        null
    }

    private companion object {
        const val TAG = "LumenHub"
        const val HELLO_TIMEOUT_MS = 15_000L
        const val MAX_VIEWERS = 4
        const val MAX_SOURCE_LENGTH = 40
    }
}
