package dev.lumen.screencast.rtc

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.SystemClock
import android.util.Log
import androidx.core.content.ContextCompat
import org.webrtc.audio.JavaAudioDeviceModule
import java.nio.ByteBuffer
import kotlin.math.max

/**
 * Sends what the phone plays (music, video, games) instead of the microphone.
 *
 * WebRTC's audio module runs with its own recorder turned off (see [RtcEngine]), so it never opens the
 * microphone. Its audio thread calls [onBuffer] for every 10 ms block and sends whatever the block holds. This
 * fills the block from an Android playback-capture recorder, whose blocking reads also set the pace. Until that
 * recorder runs (or if Android refuses it), blocks stay silent and the pace comes from the clock instead.
 *
 * Apps can opt out of playback capture; their sound is then simply missing. Calls and alarms are never captured.
 */
internal class PlaybackAudio(context: Context) : JavaAudioDeviceModule.AudioBufferCallback {

    private val appContext = context.applicationContext

    @Volatile private var projection: MediaProjection? = null
    @Volatile private var released = false

    // Used by the audio thread; read by release() to wake a blocked read.
    @Volatile private var recorder: AudioRecord? = null

    // Audio thread only.
    private var recorderKey = 0L
    private var failedFor: MediaProjection? = null
    private var nextSilentBlockAt = 0L

    /** Starts capturing once screen capture runs; [projection] must stay valid until [release]. */
    fun attach(projection: MediaProjection) {
        this.projection = projection
    }

    /** Stops capturing. Safe from any thread; a blocked read returns at once. */
    fun release() {
        released = true
        projection = null
        // Stopping (not releasing) from another thread wakes a blocked read; the audio thread then releases.
        runCatching { recorder?.stop() }
    }

    /** Frees the recorder. Call only after WebRTC's audio thread has ended (the factory is disposed). */
    fun dispose() {
        released = true
        closeRecorder()
    }

    override fun onBuffer(
        buffer: ByteBuffer,
        audioFormat: Int,
        channelCount: Int,
        sampleRate: Int,
        bytesRead: Int,
        captureTimeNs: Long,
    ): Long {
        // With WebRTC's own recorder off, bytesRead is 0: the block is always the whole buffer, and WebRTC sends
        // it as soon as this returns. Every call must therefore take one block's worth of real time, or WebRTC
        // loops without pause and queues audio until memory runs out.
        val blockBytes = buffer.capacity()
        val active = if (released) null else recorderFor(audioFormat, channelCount, sampleRate, blockBytes)
        if (active == null) {
            closeRecorder()
            waitForNextBlock(blockBytes, audioFormat, channelCount, sampleRate)
            return captureTimeNs
        }
        // Read into a view that starts at 0, whatever the buffer's position.
        val block = buffer.duplicate()
        block.clear()
        val read = active.read(block, blockBytes, AudioRecord.READ_BLOCKING)
        if (read < blockBytes) silence(buffer, max(0, read), blockBytes)
        if (read <= 0) {
            if (read < 0) {
                Log.w(TAG, "Playback capture read failed: $read")
                failedFor = projection
                closeRecorder()
            }
            // Nothing blocked, so keep the pace by the clock.
            waitForNextBlock(blockBytes, audioFormat, channelCount, sampleRate)
        } else {
            nextSilentBlockAt = 0L
        }
        return captureTimeNs
    }

    private fun recorderFor(audioFormat: Int, channelCount: Int, sampleRate: Int, blockBytes: Int): AudioRecord? {
        val source = projection ?: return null
        if (source === failedFor) return null
        val key = (audioFormat.toLong() shl 48) or (channelCount.toLong() shl 32) or sampleRate.toLong()
        recorder?.let { if (key == recorderKey) return it }
        closeRecorder()
        if (ContextCompat.checkSelfPermission(appContext, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            failedFor = source
            return null
        }
        val channelMask = if (channelCount == 2) AudioFormat.CHANNEL_IN_STEREO else AudioFormat.CHANNEL_IN_MONO
        return try {
            val capture = AudioPlaybackCaptureConfiguration.Builder(source)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .build()
            val format = AudioFormat.Builder()
                .setEncoding(audioFormat)
                .setSampleRate(sampleRate)
                .setChannelMask(channelMask)
                .build()
            val minimum = AudioRecord.getMinBufferSize(sampleRate, channelMask, audioFormat)
            val created = AudioRecord.Builder()
                .setAudioFormat(format)
                .setAudioPlaybackCaptureConfig(capture)
                // Room for 80 ms, so a late WebRTC thread does not lose audio.
                .setBufferSizeInBytes(max(minimum, blockBytes * 8))
                .build()
            if (created.state != AudioRecord.STATE_INITIALIZED) {
                created.release()
                failedFor = source
                return null
            }
            created.startRecording()
            if (created.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                created.release()
                failedFor = source
                return null
            }
            Log.i(TAG, "Capturing playback: $sampleRate Hz, $channelCount ch")
            recorder = created
            recorderKey = key
            created
        } catch (e: SecurityException) {
            Log.w(TAG, "Playback capture not allowed", e)
            failedFor = source
            null
        } catch (e: RuntimeException) {
            Log.w(TAG, "Playback capture unavailable", e)
            failedFor = source
            null
        }
    }

    private fun closeRecorder() {
        val current = recorder ?: return
        recorder = null
        runCatching { current.stop() }
        current.release()
    }

    // Without a recorder nothing blocks, so wait out the block's own duration to keep real-time pace.
    private fun waitForNextBlock(blockBytes: Int, audioFormat: Int, channelCount: Int, sampleRate: Int) {
        val bytesPerSample = if (audioFormat == AudioFormat.ENCODING_PCM_FLOAT) 4 else 2
        val frames = blockBytes / max(1, bytesPerSample * channelCount)
        val blockNanos = frames * 1_000_000_000L / max(1, sampleRate)
        val now = SystemClock.elapsedRealtimeNanos()
        if (nextSilentBlockAt == 0L || now - nextSilentBlockAt > 200_000_000L) nextSilentBlockAt = now
        nextSilentBlockAt += blockNanos
        val waitMs = (nextSilentBlockAt - now) / 1_000_000L
        if (waitMs > 0) SystemClock.sleep(waitMs)
    }

    private fun silence(buffer: ByteBuffer, from: Int, to: Int) {
        for (index in from until to) buffer.put(index, 0)
    }

    private companion object {
        const val TAG = "LumenAudio"
    }
}
