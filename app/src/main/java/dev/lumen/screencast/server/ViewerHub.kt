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
 * browser -> phone: `hello {pin}`, `answer {sdp}`, `ice {candidate, sdpMid, sdpMLineIndex}`, `bye`
 * phone -> browser: `welcome {device, codec}`, `offer {sdp}`, `ice {...}`, `error {code, retryAfter?}`, `bye {reason}`
 */
class ViewerHub(
    private val engine: RtcEngine,
    private val pin: String,
    private val guard: PinGuard,
    private val deviceName: String,
    private val codecLabel: String,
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
        val waitMs = guard.lockoutRemaining(client)
        if (waitMs > 0) {
            session.reject("locked", retryAfterMs = waitMs)
            return
        }
        if (!guard.verify(client, hello.optString("pin"), pin)) {
            val lockedFor = guard.lockoutRemaining(client)
            Log.w(TAG, "Wrong PIN from $client")
            if (lockedFor > 0) session.reject("locked", retryAfterMs = lockedFor) else session.reject("bad_pin")
            return
        }
        if (viewerSlots.incrementAndGet() > maxViewers) {
            viewerSlots.decrementAndGet()
            session.reject("busy")
            return
        }
        try {
            runViewer(session, client)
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

    private suspend fun runViewer(session: DefaultWebSocketServerSession, client: String) {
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
        Log.i(TAG, "Viewer connected from $client")
        try {
            outbox.trySend(
                JSONObject()
                    .put("type", "welcome")
                    .put("device", deviceName)
                    .put("codec", codecLabel)
                    .toString()
            )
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
    }
}
