package dev.lumen.screencast.rtc

import android.util.Log
import dev.lumen.screencast.control.ControlLink
import dev.lumen.screencast.control.RemoteControl
import dev.lumen.screencast.share.SendSample
import dev.lumen.screencast.share.StreamPlanner
import org.json.JSONObject
import org.webrtc.AudioTrack
import org.webrtc.CandidatePairChangeEvent
import org.webrtc.DataChannel
import org.webrtc.IceCandidate
import org.webrtc.MediaConstraints
import org.webrtc.MediaStream
import org.webrtc.MediaStreamTrack
import org.webrtc.PeerConnection
import org.webrtc.PeerConnectionFactory
import org.webrtc.RTCStatsReport
import org.webrtc.RtpParameters
import org.webrtc.RtpTransceiver
import org.webrtc.SdpObserver
import org.webrtc.SessionDescription
import org.webrtc.VideoTrack
import java.nio.ByteBuffer

/**
 * One browser viewer. The PeerConnection sends the screen (and the phone's sound, when on) and has one receive-only
 * video slot for the PC's screen, which the viewer fills only while it presents (see [RtcEngine.onPresent]). A
 * data channel carries control of the phone from the viewer (see [RemoteControl]).
 */
class ViewerPeer internal constructor(
    private val engine: RtcEngine,
    private val factory: PeerConnectionFactory,
    track: VideoTrack,
    audioTrack: AudioTrack?,
    private val planner: StreamPlanner,
    private val signals: Signals,
) : PeerConnection.Observer {

    interface Signals {
        fun send(message: JSONObject)
        fun onFailed(reason: String)
    }

    private val tag = "LumenPeer"
    private val pc: PeerConnection
    private val presentTransceiver: RtpTransceiver

    /** The PC screen this viewer sends while it presents. Owned by the PeerConnection. */
    internal val presentTrack: VideoTrack?

    /** Taps, keys and typing from the viewer, and whether it may send them. Null if WebRTC refused it. */
    private val controlChannel: DataChannel?
    private val controlLink = object : ControlLink {
        override fun send(message: JSONObject) {
            val bytes = message.toString().toByteArray(Charsets.UTF_8)
            engine.post {
                val channel = controlChannel ?: return@post
                if (disposed || channel.state() != DataChannel.State.OPEN) return@post
                channel.send(DataChannel.Buffer(ByteBuffer.wrap(bytes), false))
            }
        }
    }
    private val pendingRemoteCandidates = mutableListOf<IceCandidate>()

    // Touched only on the engine's WebRTC executor.
    private var disposed = false
    private var remoteDescriptionSet = false

    @Volatile private var finished = false

    // Byte count and time of the previous stats sample. Samples are a second apart and never overlap.
    @Volatile private var lastBytesSent = -1L
    @Volatile private var lastSampleAtUs = 0.0

    init {
        val config = PeerConnection.RTCConfiguration(emptyList()).apply {
            sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
            bundlePolicy = PeerConnection.BundlePolicy.MAXBUNDLE
            rtcpMuxPolicy = PeerConnection.RtcpMuxPolicy.REQUIRE
            tcpCandidatePolicy = PeerConnection.TcpCandidatePolicy.ENABLED
            continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_CONTINUALLY
            keyType = PeerConnection.KeyType.ECDSA
            // Some PCs (firewalls, filtering software) cut inbound UDP mid-stream. Notice that within
            // a few seconds and move to the TCP pair the browser dials, instead of the 5 s+ defaults.
            stableWritableConnectionPingIntervalMs = 1_000
            iceUnwritableTimeMs = 2_500
            iceUnwritableMinChecks = 3
            iceBackupCandidatePairPingInterval = 2_000
        }
        pc = factory.createPeerConnection(config, this) ?: error("Could not create a peer connection")

        val encoding = RtpParameters.Encoding(null, true, null).apply {
            maxBitrateBps = planner.maxBitrateBps
            minBitrateBps = planner.minBitrateBps
            maxFramerate = planner.fps
        }
        val transceiver = pc.addTransceiver(
            track,
            RtpTransceiver.RtpTransceiverInit(
                RtpTransceiver.RtpTransceiverDirection.SEND_ONLY,
                listOf(RtcEngine.STREAM_ID),
                listOf(encoding),
            ),
        )

        val capabilities = factory.getRtpSenderCapabilities(MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO)
        val ordered = CodecOrder.prefer(
            codecs = capabilities.codecs,
            preferredName = planner.encoder.codecName,
            nameOf = { it.name },
            paramsOf = { it.parameters ?: emptyMap() },
        )
        val preferenceResult = transceiver.setCodecPreferences(ordered)
        if (preferenceResult.isError) Log.w(tag, "Codec preferences rejected: ${preferenceResult.error()?.message}")

        val sender = transceiver.sender
        val parameters = sender.parameters
        // A shared screen must stay sharp: drop frames rather than resolution when the network struggles.
        parameters.degradationPreference = RtpParameters.DegradationPreference.MAINTAIN_RESOLUTION
        parameters.encodings.forEach {
            it.maxBitrateBps = planner.maxBitrateBps
            it.minBitrateBps = planner.minBitrateBps
            it.maxFramerate = planner.fps
        }
        if (!sender.setParameters(parameters)) Log.w(tag, "Sender parameters rejected")
        pc.setBitrate(planner.minBitrateBps, planner.startBitrateBps, planner.maxBitrateBps)

        if (audioTrack != null) {
            // A stream of its own: in the picture's stream, the browser would hold the picture back to match the
            // sound (300 ms measured on a Galaxy A7), and a mirror needs the picture as early as possible.
            pc.addTransceiver(
                audioTrack,
                RtpTransceiver.RtpTransceiverInit(
                    RtpTransceiver.RtpTransceiverDirection.SEND_ONLY,
                    listOf(RtcEngine.SOUND_STREAM_ID),
                ),
            )
        }

        presentTransceiver = pc.addTransceiver(
            MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO,
            RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.RECV_ONLY),
        )
        // The phone decodes H.264 in hardware; offer it first so the PC does not pick a software codec.
        val receiveCodecs = CodecOrder.prefer(
            codecs = factory.getRtpReceiverCapabilities(MediaStreamTrack.MediaType.MEDIA_TYPE_VIDEO).codecs,
            preferredName = "H264",
            nameOf = { it.name },
            paramsOf = { it.parameters ?: emptyMap() },
        )
        val receiveResult = presentTransceiver.setCodecPreferences(receiveCodecs)
        if (receiveResult.isError) Log.w(tag, "Receive codec preferences rejected: ${receiveResult.error()?.message}")
        presentTrack = presentTransceiver.receiver.track() as? VideoTrack

        // Ordered and reliable: a lost "up" would leave a finger down on the phone.
        controlChannel = pc.createDataChannel(CONTROL_CHANNEL, DataChannel.Init().also { it.ordered = true })
        if (controlChannel != null) controlChannel.registerObserver(ControlObserver())
        else Log.w(tag, "Control channel unavailable")
    }

    // Runs on WebRTC's signaling thread.
    private inner class ControlObserver : DataChannel.Observer {
        override fun onBufferedAmountChange(previousAmount: Long) = Unit

        override fun onStateChange() {
            when (controlChannel?.state()) {
                DataChannel.State.OPEN -> {
                    RemoteControl.watch(controlLink)
                    // The viewer may have left while the channel opened.
                    if (finished) RemoteControl.forget(controlLink)
                }
                DataChannel.State.CLOSING, DataChannel.State.CLOSED -> RemoteControl.forget(controlLink)
                else -> Unit
            }
        }

        override fun onMessage(buffer: DataChannel.Buffer) {
            val data = buffer.data
            if (buffer.binary || finished || data.remaining() > MAX_CONTROL_BYTES) return
            val bytes = ByteArray(data.remaining())
            data.get(bytes)
            RemoteControl.handle(controlLink, String(bytes, Charsets.UTF_8))
        }
    }

    /** Creates the offer and sends it to the browser. */
    fun start() = engine.post {
        if (disposed) return@post
        pc.createOffer(object : SdpCallbacks("createOffer") {
            override fun onCreateSuccess(description: SessionDescription) {
                engine.post { setLocalOffer(description) }
            }
        }, MediaConstraints())
    }

    private fun setLocalOffer(description: SessionDescription) {
        if (disposed) return
        pc.setLocalDescription(object : SdpCallbacks("setLocalDescription") {
            override fun onSetSuccess() {
                engine.post {
                    if (disposed) return@post
                    val offer = JSONObject().put("type", "offer").put("sdp", description.description)
                    // Tells the viewer which video slot carries its screen when it presents.
                    presentTransceiver.mid?.let { offer.put("presentMid", it) }
                    signals.send(offer)
                }
            }
        }, description)
    }

    /** Tells the viewer that this phone stopped showing its screen. */
    internal fun sendPresentStopped() {
        if (!finished) signals.send(JSONObject().put("type", "present").put("on", false))
    }

    fun onAnswer(sdp: String) = engine.post {
        if (disposed || remoteDescriptionSet) return@post
        pc.setRemoteDescription(object : SdpCallbacks("setRemoteDescription") {
            override fun onSetSuccess() {
                engine.post {
                    if (disposed) return@post
                    remoteDescriptionSet = true
                    pendingRemoteCandidates.forEach { pc.addIceCandidate(it) }
                    pendingRemoteCandidates.clear()
                }
            }
        }, SessionDescription(SessionDescription.Type.ANSWER, sdp))
    }

    fun onRemoteCandidate(sdpMid: String?, sdpMLineIndex: Int, candidate: String) = engine.post {
        if (disposed || candidate.isBlank()) return@post
        val ice = IceCandidate(sdpMid ?: "0", sdpMLineIndex, candidate)
        if (remoteDescriptionSet) pc.addIceCandidate(ice) else pendingRemoteCandidates += ice
    }

    /**
     * Reads what was sent to this viewer since the previous call. Call on the engine's WebRTC executor;
     * [onResult] runs on WebRTC's signaling thread, with null if the peer is gone or sent no video yet.
     */
    internal fun sample(onResult: (SendSample?) -> Unit) {
        if (disposed) {
            onResult(null)
            return
        }
        pc.getStats { report -> onResult(parseOutbound(report)) }
    }

    private fun parseOutbound(report: RTCStatsReport): SendSample? {
        val outbound = report.statsMap.values.firstOrNull {
            it.type == "outbound-rtp" && it.members["kind"] == "video"
        } ?: return null
        val members = outbound.members
        val bytes = (members["bytesSent"] as? Number)?.toLong() ?: return null
        val now = outbound.timestampUs
        val bitrate = if (lastBytesSent >= 0 && now > lastSampleAtUs) {
            ((bytes - lastBytesSent) * 8 * 1_000_000.0 / (now - lastSampleAtUs)).toLong()
        } else {
            null
        }
        lastBytesSent = bytes
        lastSampleAtUs = now
        return SendSample(
            fps = (members["framesPerSecond"] as? Number)?.toDouble() ?: 0.0,
            bitrateBps = bitrate,
            width = (members["frameWidth"] as? Number)?.toInt() ?: 0,
            height = (members["frameHeight"] as? Number)?.toInt() ?: 0,
            limitation = members["qualityLimitationReason"] as? String,
        )
    }

    /** Ends this viewer. Safe to call from any thread except WebRTC's own callback threads. */
    fun close() {
        finished = true
        engine.closePeer(this)
    }

    internal fun disposeNow() {
        if (disposed) return
        disposed = true
        finished = true
        pendingRemoteCandidates.clear()
        RemoteControl.forget(controlLink)
        controlChannel?.let {
            it.unregisterObserver()
            it.dispose()
        }
        pc.dispose()
    }

    private fun fail(reason: String) {
        if (finished) return
        finished = true
        signals.onFailed(reason)
    }

    // region PeerConnection.Observer (WebRTC signaling thread)

    override fun onIceCandidate(candidate: IceCandidate) {
        if (finished) return
        signals.send(
            JSONObject()
                .put("type", "ice")
                .put("candidate", candidate.sdp)
                .put("sdpMid", candidate.sdpMid)
                .put("sdpMLineIndex", candidate.sdpMLineIndex)
        )
    }

    override fun onConnectionChange(newState: PeerConnection.PeerConnectionState) {
        Log.i(tag, "Connection state: $newState")
        when (newState) {
            PeerConnection.PeerConnectionState.CONNECTED -> engine.onPeerConnected(this, true)
            PeerConnection.PeerConnectionState.DISCONNECTED -> engine.onPeerConnected(this, false)
            PeerConnection.PeerConnectionState.FAILED -> {
                engine.onPeerConnected(this, false)
                fail("connection_failed")
            }
            else -> Unit
        }
    }

    override fun onSelectedCandidatePairChanged(event: CandidatePairChangeEvent) {
        Log.i(tag, "Selected pair: local=${event.local.sdp} remote=${event.remote.sdp}")
    }

    override fun onSignalingChange(newState: PeerConnection.SignalingState) = Unit
    override fun onIceConnectionChange(newState: PeerConnection.IceConnectionState) = Unit
    override fun onIceConnectionReceivingChange(receiving: Boolean) = Unit
    override fun onIceGatheringChange(newState: PeerConnection.IceGatheringState) = Unit
    override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) = Unit
    override fun onAddStream(stream: MediaStream) = Unit
    override fun onRemoveStream(stream: MediaStream) = Unit
    override fun onDataChannel(dataChannel: DataChannel) = Unit
    override fun onRenegotiationNeeded() = Unit

    // endregion

    private companion object {
        const val CONTROL_CHANNEL = "control"
        const val MAX_CONTROL_BYTES = 32 * 1024
    }

    private abstract inner class SdpCallbacks(private val operation: String) : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription) = Unit
        override fun onSetSuccess() = Unit
        override fun onCreateFailure(error: String?) {
            Log.e(tag, "$operation failed: $error")
            fail("negotiation_failed")
        }

        override fun onSetFailure(error: String?) {
            Log.e(tag, "$operation failed: $error")
            fail("negotiation_failed")
        }
    }
}
