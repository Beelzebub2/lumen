package dev.lumen.screencast.rtc

import org.webrtc.EglBase
import org.webrtc.VideoFrame
import org.webrtc.VideoSink

/**
 * A PC screen that a viewer is sending to this phone.
 *
 * The screen shows it by setting [sink]'s target. The engine owns the WebRTC track and detaches [sink] before the
 * track goes away, so the screen never touches a disposed track.
 */
class Presentation internal constructor(
    val sink: PresentationSink,
    val eglContext: EglBase.Context,
    /** The name the viewer gave for itself, such as "Windows PC". */
    val source: String,
    private val onStop: () -> Unit,
) {
    /** True once this presentation was put on screen, so the app opens it by itself only once. */
    @Volatile var opened: Boolean = false

    /** Asks the PC to stop sending its screen. */
    fun stop() = onStop()
}

/** Forwards the PC's frames to whichever renderer shows them right now, or drops them. */
class PresentationSink : VideoSink {
    @Volatile var target: VideoSink? = null

    override fun onFrame(frame: VideoFrame) {
        target?.onFrame(frame)
    }
}
