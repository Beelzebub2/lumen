package dev.lumen.screencast.share

import android.Manifest
import android.app.Activity
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.IBinder
import android.os.SystemClock
import android.provider.Settings
import android.util.Log
import android.view.Display
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import dev.lumen.screencast.R
import dev.lumen.screencast.net.LanAdvertiser
import dev.lumen.screencast.net.NetworkAddresses
import dev.lumen.screencast.rtc.Presentation
import dev.lumen.screencast.rtc.RtcEngine
import dev.lumen.screencast.server.Gatekeeper
import dev.lumen.screencast.server.PinGuard
import dev.lumen.screencast.server.ViewerHub
import dev.lumen.screencast.server.WebServer
import org.json.JSONObject
import java.io.IOException

/**
 * Foreground service that owns a sharing session: screen capture (WebRTC), the phone's sound, the local web
 * server, its mDNS announcement and the Wi-Fi low-latency lock. All session work runs on [control], a dedicated
 * thread.
 */
class ShareService : Service() {

    private class Session(
        val generation: Int,
        val engine: RtcEngine,
        val server: WebServer,
        val port: Int,
        val pin: String,
        val wifiLock: WifiManager.WifiLock?,
        val displayListener: DisplayManager.DisplayListener,
        val advertiser: LanAdvertiser,
    )

    private lateinit var controlThread: HandlerThread
    private lateinit var control: Handler
    private val displayManager by lazy { getSystemService(DisplayManager::class.java) }

    // Control-thread state.
    private var session: Session? = null
    private var generation = 0

    @Volatile private var latestStartId = 0

    override fun onCreate() {
        super.onCreate()
        controlThread = HandlerThread("lumen-share").apply { start() }
        control = Handler(controlThread.looper)
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        latestStartId = startId
        when (intent?.action) {
            ACTION_START -> handleStart(intent)
            ACTION_STOP -> control.post { stopSession(error = null) }
            else -> control.post { if (session == null) finish() }
        }
        return START_NOT_STICKY
    }

    private fun handleStart(intent: Intent) {
        val resultCode = intent.getIntExtra(EXTRA_RESULT_CODE, Activity.RESULT_CANCELED)
        val data = IntentCompat.getParcelableExtra(intent, EXTRA_RESULT_DATA, Intent::class.java)
        // Playback capture records audio, so the service also declares microphone use (Android 11+).
        val sound = ShareState.sound.value &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED
        var serviceTypes = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        if (sound && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            serviceTypes = serviceTypes or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        }
        // Android requires the media-projection foreground service to be running before capture starts.
        try {
            ServiceCompat.startForeground(
                this,
                ShareNotifications.NOTIFICATION_ID,
                ShareNotifications.build(this, getString(R.string.notification_starting), getString(R.string.notification_starting_text)),
                serviceTypes,
            )
        } catch (e: Exception) {
            Log.e(TAG, "Could not enter the foreground", e)
            ShareState.reportError(getString(R.string.error_foreground))
            control.post { stopSession(error = null) }
            return
        }
        if (resultCode != Activity.RESULT_OK || data == null) {
            control.post { stopSession(error = null) }
            return
        }
        if (ShareState.status.value == ShareStatus.Idle) ShareState.setStatus(ShareStatus.Starting)
        control.post { startSession(data, sound) }
    }

    private fun startSession(projectionData: Intent, sound: Boolean) {
        session?.let { running ->
            // Already sharing: restore the live notification replaced by handleStart().
            updateNotification(running, (ShareState.status.value as? ShareStatus.Live)?.viewers ?: 0)
            return
        }
        val gen = ++generation
        var engine: RtcEngine? = null
        var server: WebServer? = null
        try {
            val pin = ShareState.pin.value
            check(Pin.isValid(pin)) { "PIN missing" }
            val display = displayManager.getDisplay(Display.DEFAULT_DISPLAY) ?: error("No default display")
            val planner = StreamPlanner(ShareState.settings.value, EncoderCatalog.select(), ShareState.limits)
            engine = RtcEngine(this, projectionData, planner, realSize(display), sound, engineListener(gen))
            engine.startCapture()

            val name = deviceName()
            val id = ShareState.deviceId
            val gate = Gatekeeper(pin, PinGuard(), ShareState.savedPcStore)
            val hub = ViewerHub(engine, gate, name, id, planner.encoder.label, sound)
            val info = JSONObject()
                .put("app", "lumen")
                .put("version", 1)
                .put("name", name)
                .put("id", id)
                .toString()
            server = WebServer(this, hub, info)
            val port = server.start()
            val advertiser = LanAdvertiser(this).apply { start(name, port, id) }

            val listener = displayListener(engine, display)
            displayManager.registerDisplayListener(listener, control)
            val newSession = Session(gen, engine, server, port, pin, acquireWifiLock(), listener, advertiser)
            session = newSession

            ShareState.clearError()
            ShareState.setStatus(
                ShareStatus.Live(
                    port = port,
                    pin = pin,
                    viewers = 0,
                    size = engine.captureSize,
                    fps = planner.fps,
                    maxBitrateMbps = planner.maxBitrateBps / 1_000_000,
                    codecLabel = planner.encoder.label,
                    startedAt = SystemClock.elapsedRealtime(),
                    sound = sound,
                )
            )
            updateNotification(newSession, viewers = 0)
        } catch (t: Throwable) {
            Log.e(TAG, "Could not start sharing", t)
            runCatching { server?.stop() }
            runCatching { engine?.release() }
            stopSession(error = errorMessage(t))
        }
    }

    private fun engineListener(gen: Int) = object : RtcEngine.Listener {
        override fun onProjectionStopped() {
            control.post { if (session?.generation == gen) stopSession(error = null) }
        }

        override fun onCaptureSizeChanged(size: VideoSize) {
            control.post {
                if (session?.generation == gen) ShareState.updateLive { it.copy(size = size) }
            }
        }

        override fun onViewerCountChanged(count: Int) {
            control.post {
                val current = session ?: return@post
                if (current.generation != gen) return@post
                ShareState.updateLive { it.copy(viewers = count) }
                updateNotification(current, count)
            }
        }

        override fun onSendSample(sample: SendSample?) {
            control.post { if (session?.generation == gen) ShareState.recordSample(sample) }
        }

        override fun onPresentationChanged(presentation: Presentation?) {
            control.post {
                if (session?.generation != gen) return@post
                ShareState.setPresentation(presentation)
                if (presentation != null) ShareNotifications.showPresentation(this@ShareService, presentation.source)
                else ShareNotifications.hidePresentation(this@ShareService)
            }
        }
    }

    private fun displayListener(engine: RtcEngine, display: Display) = object : DisplayManager.DisplayListener {
        override fun onDisplayChanged(displayId: Int) {
            // Android 14+ reports the captured content size directly (also for single-app sharing).
            if (displayId != Display.DEFAULT_DISPLAY || engine.receivesContentSizeUpdates) return
            val size = realSize(display)
            engine.onContentSizeChanged(size.width, size.height)
        }

        override fun onDisplayAdded(displayId: Int) = Unit
        override fun onDisplayRemoved(displayId: Int) = Unit
    }

    /** Releases the current session (if any), publishes the idle state and stops the service. */
    private fun stopSession(error: String?) {
        releaseSession()
        if (error != null) ShareState.reportError(error)
        ShareState.setStatus(ShareStatus.Idle)
        finish()
    }

    private fun releaseSession() {
        val current = session ?: return
        session = null
        current.advertiser.stop()
        ShareNotifications.hidePresentation(this)
        runCatching { displayManager.unregisterDisplayListener(current.displayListener) }
        try {
            current.server.stop()
        } catch (e: Exception) {
            Log.w(TAG, "Server stop failed", e)
        }
        current.engine.release()
        current.wifiLock?.let { if (it.isHeld) it.release() }
    }

    private fun finish() {
        ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
        // A newer start request keeps the service alive.
        stopSelfResult(latestStartId)
    }

    override fun onDestroy() {
        control.post {
            if (session != null) {
                releaseSession()
                ShareState.setStatus(ShareStatus.Idle)
            }
        }
        controlThread.quitSafely()
        super.onDestroy()
    }

    private fun updateNotification(session: Session, viewers: Int) {
        val canNotify = Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED
        if (!canNotify) return
        val address = NetworkAddresses.lanAddresses().firstOrNull()
        val text = buildString {
            if (address != null) append(getString(R.string.notification_open, "http://$address:${session.port}"))
            else append(getString(R.string.notification_no_network))
            append(" · ").append(getString(R.string.notification_pin, session.pin))
            if (viewers > 0) {
                append(" · ").append(resources.getQuantityString(R.plurals.viewers, viewers, viewers))
            }
        }
        NotificationManagerCompat.from(this).notify(
            ShareNotifications.NOTIFICATION_ID,
            ShareNotifications.build(this, getString(R.string.notification_live), text),
        )
    }

    private fun acquireWifiLock(): WifiManager.WifiLock? = try {
        applicationContext.getSystemService(WifiManager::class.java)
            ?.createWifiLock(WifiManager.WIFI_MODE_FULL_LOW_LATENCY, "lumen:stream")
            ?.apply {
                setReferenceCounted(false)
                acquire()
            }
    } catch (e: RuntimeException) {
        Log.w(TAG, "Wi-Fi lock unavailable", e)
        null
    }

    private fun deviceName(): String =
        Settings.Global.getString(contentResolver, Settings.Global.DEVICE_NAME)?.takeIf { it.isNotBlank() }
            ?: Build.MODEL

    private fun errorMessage(t: Throwable): String = when (t) {
        is SecurityException -> getString(R.string.error_permission)
        is IOException -> getString(R.string.error_server)
        is UnsatisfiedLinkError -> getString(R.string.error_unsupported_device)
        else -> getString(R.string.error_generic, t.message ?: t.javaClass.simpleName)
    }

    companion object {
        private const val TAG = "LumenService"
        private const val ACTION_START = "dev.lumen.screencast.action.START"
        private const val ACTION_STOP = "dev.lumen.screencast.action.STOP"
        private const val EXTRA_RESULT_CODE = "result_code"
        private const val EXTRA_RESULT_DATA = "result_data"

        fun start(context: Context, resultCode: Int, data: Intent) {
            val intent = Intent(context, ShareService::class.java)
                .setAction(ACTION_START)
                .putExtra(EXTRA_RESULT_CODE, resultCode)
                .putExtra(EXTRA_RESULT_DATA, data)
            ContextCompat.startForegroundService(context, intent)
        }

        fun stopIntent(context: Context): Intent =
            Intent(context, ShareService::class.java).setAction(ACTION_STOP)

        fun stop(context: Context) {
            context.startService(stopIntent(context))
        }

        @Suppress("DEPRECATION")
        private fun realSize(display: Display): VideoSize {
            val point = Point()
            display.getRealSize(point)
            return VideoSize(point.x, point.y)
        }
    }
}
