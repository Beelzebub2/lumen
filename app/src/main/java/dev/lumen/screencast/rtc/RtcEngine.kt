package dev.lumen.screencast.rtc

import android.content.Context
import android.content.Intent
import android.media.projection.MediaProjection
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import dev.lumen.screencast.share.SendSample
import dev.lumen.screencast.share.StreamPlanner
import dev.lumen.screencast.share.VideoSize
import org.webrtc.CapturerObserver
import org.webrtc.DefaultVideoDecoderFactory
import org.webrtc.DefaultVideoEncoderFactory
import dev.lumen.screencast.BuildConfig
import org.webrtc.EglBase
import org.webrtc.Logging
import org.webrtc.PeerConnectionFactory
import org.webrtc.ScreenCapturerAndroid
import org.webrtc.SurfaceTextureHelper
import org.webrtc.VideoFrame
import org.webrtc.VideoSource
import org.webrtc.VideoTrack
import org.webrtc.audio.JavaAudioDeviceModule
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.ExecutorService
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Owns the WebRTC objects for one sharing session: screen capturer, video source/track and the peer
 * connections of all viewers. Every PeerConnection call runs on [rtcExecutor] so that callbacks from WebRTC
 * threads never call back into WebRTC synchronously.
 */
class RtcEngine(
    context: Context,
    projectionResultData: Intent,
    private val planner: StreamPlanner,
    initialContentSize: VideoSize,
    private val listener: Listener,
) {
    interface Listener {
        /** The system (or the user, from the status bar) ended screen capture. */
        fun onProjectionStopped()
        fun onCaptureSizeChanged(size: VideoSize)
        fun onViewerCountChanged(count: Int)

        /** Once a second: what was sent to the connected viewers, or null while nobody watches. */
        fun onSendSample(sample: SendSample?)
    }

    private val appContext = context.applicationContext
    private val lock = Any()
    private val rtcExecutor: ExecutorService = Executors.newSingleThreadExecutor { r -> Thread(r, "lumen-rtc") }
    private val captureThread = HandlerThread("lumen-capture-control").apply { start() }
    private val captureHandler = Handler(captureThread.looper)

    private val egl: EglBase = EglBase.create()
    private val factory: PeerConnectionFactory
    private val textureHelper: SurfaceTextureHelper
    private val videoSource: VideoSource
    private val capturer: ScreenCapturerAndroid
    val videoTrack: VideoTrack

    private val peers = LinkedHashSet<ViewerPeer>()
    private val connectedPeers = HashSet<ViewerPeer>()
    private var released = false
    private val projectionStopReported = AtomicBoolean(false)

    @Volatile private var lastFrameAtNanos = 0L

    @Volatile var captureSize: VideoSize = planner.sizeFor(initialContentSize.width, initialContentSize.height)
        private set

    /** True once Android reported the captured content size itself (Android 14+). */
    @Volatile var receivesContentSizeUpdates: Boolean = false
        private set

    val plan: StreamPlanner get() = planner

    private val projectionCallback = object : MediaProjection.Callback() {
        override fun onStop() {
            if (projectionStopReported.compareAndSet(false, true)) listener.onProjectionStopped()
        }

        override fun onCapturedContentResize(width: Int, height: Int) {
            receivesContentSizeUpdates = true
            onContentSizeChanged(width, height)
        }

        override fun onCapturedContentVisibilityChanged(isVisible: Boolean) = Unit
    }

    init {
        ensureWebRtcInitialized(appContext)
        val audioDeviceModule = JavaAudioDeviceModule.builder(appContext)
            .setUseHardwareAcousticEchoCanceler(false)
            .setUseHardwareNoiseSuppressor(false)
            .createAudioDeviceModule()
        factory = PeerConnectionFactory.builder()
            .setOptions(
                PeerConnectionFactory.Options().apply {
                    // Loopback candidates can never reach the PC.
                    networkIgnoreMask = PeerConnectionFactory.Options.ADAPTER_TYPE_LOOPBACK
                    // Android's network binder binds TCP listen sockets to the any-address and WebRTC
                    // then drops those candidates. Without it the phone offers a real TCP candidate,
                    // which the browser can dial when inbound UDP to the PC is blocked.
                    disableNetworkMonitor = true
                }
            )
            // Keep gathering after the first pair connects, so the TCP candidate (gathered last) still
            // reaches the browser as a fallback if UDP is cut off later.
            .setFieldTrials("WebRTC-IceFieldTrials/stop_gather_on_strongly_connected:false/")
            .setAudioDeviceModule(audioDeviceModule)
            .setVideoEncoderFactory(
                DefaultVideoEncoderFactory(egl.eglBaseContext, /* enableIntelVp8Encoder = */ true, /* enableH264HighProfile = */ true)
            )
            .setVideoDecoderFactory(DefaultVideoDecoderFactory(egl.eglBaseContext))
            .createPeerConnectionFactory()
        // The factory keeps its own reference; no audio track is ever created.
        audioDeviceModule.release()

        textureHelper = SurfaceTextureHelper.create("lumen-capture", egl.eglBaseContext)
            ?: error("Could not create the capture surface")
        videoSource = factory.createVideoSource(/* isScreencast = */ true)
        capturer = ScreenCapturerAndroid(projectionResultData, projectionCallback)
        val sourceObserver = videoSource.capturerObserver
        capturer.initialize(textureHelper, appContext, object : CapturerObserver {
            override fun onCapturerStarted(success: Boolean) = sourceObserver.onCapturerStarted(success)
            override fun onCapturerStopped() = sourceObserver.onCapturerStopped()
            override fun onFrameCaptured(frame: VideoFrame) {
                lastFrameAtNanos = System.nanoTime()
                sourceObserver.onFrameCaptured(frame)
            }
        })
        videoTrack = factory.createVideoTrack(TRACK_ID, videoSource)
    }

    /**
     * Android only produces frames when the screen content changes. While the screen is static, repeat the last
     * frame a couple of times per second so new viewers get a picture and lost packets can be repaired.
     */
    private val staticFrameRepeater = object : Runnable {
        override fun run() {
            if (synchronized(lock) { released }) return
            if (System.nanoTime() - lastFrameAtNanos > STATIC_REPEAT_AFTER_NANOS) textureHelper.forceFrame()
            captureHandler.postDelayed(this, STATIC_CHECK_INTERVAL_MS)
        }
    }

    /** Reads the outbound statistics of every connected viewer once a second. */
    private val meterSampler = object : Runnable {
        override fun run() {
            if (synchronized(lock) { released }) return
            post { sampleViewers() }
            captureHandler.postDelayed(this, METER_INTERVAL_MS)
        }
    }

    // Runs on rtcExecutor. Each peer answers on WebRTC's signaling thread; the last answer publishes.
    private fun sampleViewers() {
        val targets = synchronized(lock) { connectedPeers.toList() }
        if (targets.isEmpty()) {
            listener.onSendSample(null)
            return
        }
        val pending = AtomicInteger(targets.size)
        val samples = ConcurrentLinkedQueue<SendSample>()
        targets.forEach { peer ->
            peer.sample { sample ->
                if (sample != null) samples += sample
                if (pending.decrementAndGet() == 0 && !synchronized(lock) { released }) {
                    listener.onSendSample(SendSample.combine(samples))
                }
            }
        }
    }

    /** Starts screen capture. Must be called after the service is in the foreground. */
    fun startCapture() {
        val size = captureSize
        capturer.startCapture(size.width, size.height, planner.fps)
        videoSource.adaptOutputFormat(size.width, size.height, planner.fps)
        lastFrameAtNanos = System.nanoTime()
        captureHandler.postDelayed(staticFrameRepeater, STATIC_CHECK_INTERVAL_MS)
        captureHandler.postDelayed(meterSampler, METER_INTERVAL_MS)
        Log.i(TAG, "Capturing $size at ${planner.fps} fps, ${planner.minBitrateBps}..${planner.maxBitrateBps} bps")
    }

    /** Content (display or shared app window) changed size, e.g. after a rotation. */
    fun onContentSizeChanged(contentWidth: Int, contentHeight: Int) {
        if (contentWidth <= 0 || contentHeight <= 0) return
        captureHandler.post {
            synchronized(lock) { if (released) return@post }
            val next = planner.sizeFor(contentWidth, contentHeight)
            if (next == captureSize) return@post
            captureSize = next
            try {
                capturer.changeCaptureFormat(next.width, next.height, planner.fps)
                videoSource.adaptOutputFormat(next.width, next.height, planner.fps)
                Log.i(TAG, "Capture resized to $next")
                listener.onCaptureSizeChanged(next)
            } catch (e: RuntimeException) {
                Log.w(TAG, "Resize failed", e)
            }
        }
    }

    /**
     * Creates a peer connection for a new viewer, or returns null when the engine is shutting down.
     * Blocks until the peer exists; call it off the main thread.
     *
     * Construction runs on [rtcExecutor] (never while holding [lock]): WebRTC marshals the call to its
     * signaling thread, which may itself be waiting for [lock] inside a callback.
     */
    fun createPeer(signals: ViewerPeer.Signals): ViewerPeer? {
        val creation = synchronized(lock) {
            if (released) return null
            rtcExecutor.submit<ViewerPeer?> {
                if (synchronized(lock) { released }) return@submit null
                // Teardown is queued behind this task, so the factory is still alive here.
                val peer = ViewerPeer(this, factory, videoTrack, planner, signals)
                val accepted = synchronized(lock) {
                    if (released) false else peers.add(peer)
                }
                if (!accepted) {
                    peer.disposeNow()
                    null
                } else {
                    peer
                }
            }
        }
        return try {
            creation.get(10, TimeUnit.SECONDS)
        } catch (e: Exception) {
            Log.e(TAG, "Could not create a peer connection", e)
            null
        }
    }

    internal fun post(task: () -> Unit) {
        synchronized(lock) {
            if (released) return
            rtcExecutor.execute {
                try {
                    task()
                } catch (e: RuntimeException) {
                    Log.e(TAG, "WebRTC task failed", e)
                }
            }
        }
    }

    internal fun onPeerConnected(peer: ViewerPeer, connected: Boolean) {
        val count = synchronized(lock) {
            if (released || peer !in peers) return
            val changed = if (connected) connectedPeers.add(peer) else connectedPeers.remove(peer)
            if (!changed) return
            connectedPeers.size
        }
        listener.onViewerCountChanged(count)
    }

    internal fun closePeer(peer: ViewerPeer) {
        val count: Int
        synchronized(lock) {
            if (!peers.remove(peer)) return
            val wasConnected = connectedPeers.remove(peer)
            rtcExecutor.execute { peer.disposeNow() }
            if (!wasConnected || released) return
            count = connectedPeers.size
        }
        listener.onViewerCountChanged(count)
    }

    /** Disposes everything. Blocks until WebRTC has released the capture. Do not call from a WebRTC thread. */
    fun release() {
        val toDispose: List<ViewerPeer>
        synchronized(lock) {
            if (released) return
            released = true
            toDispose = peers.toList()
            peers.clear()
            connectedPeers.clear()
        }
        captureHandler.removeCallbacks(staticFrameRepeater)
        captureHandler.removeCallbacks(meterSampler)
        val teardown = rtcExecutor.submit {
            toDispose.forEach { it.disposeNow() }
            try {
                capturer.stopCapture()
            } catch (e: InterruptedException) {
                Thread.currentThread().interrupt()
            } catch (e: RuntimeException) {
                Log.w(TAG, "stopCapture failed", e)
            }
            capturer.dispose()
            videoTrack.dispose()
            videoSource.dispose()
            textureHelper.dispose()
            factory.dispose()
            egl.release()
        }
        try {
            teardown.get(10, TimeUnit.SECONDS)
        } catch (e: Exception) {
            Log.e(TAG, "WebRTC teardown did not finish cleanly", e)
        } finally {
            rtcExecutor.shutdown()
            captureThread.quitSafely()
        }
    }

    companion object {
        private const val TAG = "LumenRtc"
        private const val STATIC_CHECK_INTERVAL_MS = 250L
        private const val STATIC_REPEAT_AFTER_NANOS = 500_000_000L
        private const val METER_INTERVAL_MS = 1_000L
        const val TRACK_ID = "lumen-screen"
        const val STREAM_ID = "lumen"

        @Volatile private var webRtcInitialized = false

        private fun ensureWebRtcInitialized(context: Context) {
            if (webRtcInitialized) return
            synchronized(this) {
                if (webRtcInitialized) return
                PeerConnectionFactory.initialize(
                    PeerConnectionFactory.InitializationOptions.builder(context)
                        .setEnableInternalTracer(false)
                        .createInitializationOptions()
                )
                // Native WebRTC warnings and errors in logcat for debug builds only.
                if (BuildConfig.DEBUG) Logging.enableLogToDebugOutput(Logging.Severity.LS_WARNING)
                webRtcInitialized = true
            }
        }
    }
}
