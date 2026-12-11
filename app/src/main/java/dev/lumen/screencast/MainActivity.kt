package dev.lumen.screencast

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.graphics.Color
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.net.Uri
import android.os.Bundle
import android.provider.Settings
import android.util.Log
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import dev.lumen.screencast.control.ControlService
import dev.lumen.screencast.control.RemoteControl
import dev.lumen.screencast.net.NetworkAddresses
import dev.lumen.screencast.share.ShareService
import dev.lumen.screencast.share.ShareState
import dev.lumen.screencast.share.ShareStatus
import dev.lumen.screencast.ui.HomeScreen
import dev.lumen.screencast.ui.theme.LumenTheme
import dev.lumen.screencast.update.Updates
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {

    private val projectionManager by lazy { getSystemService(MediaProjectionManager::class.java) }
    private val uiPrefs by lazy { getSharedPreferences("lumen_ui", MODE_PRIVATE) }

    private val notificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { requestSoundThenCapture() }

    private val audioPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
            if (!granted) {
                // Sharing still starts, without sound; the switch shows why.
                ShareState.setSound(false)
                Toast.makeText(this, "Sound is off: Lumen needs the audio recording permission to send it.", Toast.LENGTH_LONG).show()
            }
            requestCapture()
        }

    private val captureConsent =
        registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val data = result.data
            if (result.resultCode == RESULT_OK && data != null) {
                ShareService.start(this, result.resultCode, data)
            }
        }

    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )
        super.onCreate(savedInstanceState)
        setContent {
            LumenTheme {
                val status by ShareState.status.collectAsStateWithLifecycle()
                val settings by ShareState.settings.collectAsStateWithLifecycle()
                val pin by ShareState.pin.collectAsStateWithLifecycle()
                val error by ShareState.error.collectAsStateWithLifecycle()
                val meter by ShareState.meter.collectAsStateWithLifecycle()
                val sound by ShareState.sound.collectAsStateWithLifecycle()
                val presentation by ShareState.presentation.collectAsStateWithLifecycle()
                val savedPcs by ShareState.savedPcs.collectAsStateWithLifecycle()
                val update by Updates.state.collectAsStateWithLifecycle()
                val control by RemoteControl.state.collectAsStateWithLifecycle()
                val controlAllowed by RemoteControl.allowed.collectAsStateWithLifecycle()
                val addresses by rememberLanAddresses()
                HomeScreen(
                    status = status,
                    settings = settings,
                    limits = ShareState.limits,
                    meter = meter,
                    pin = pin,
                    error = error,
                    addresses = addresses,
                    onStart = ::onStartClicked,
                    onStop = { ShareService.stop(this) },
                    onSettingsChange = ShareState::updateSettings,
                    onRegeneratePin = ShareState::regeneratePin,
                    onCopy = ::copyLink,
                    onShare = ::shareLink,
                    onDismissError = ShareState::clearError,
                    sound = sound,
                    onSoundChange = ShareState::setSound,
                    presentation = presentation,
                    onViewPresentation = ::openPresentation,
                    savedPcs = savedPcs,
                    onForgetPc = ShareState::forgetPc,
                    update = update,
                    onUpdate = Updates::install,
                    control = control,
                    controlAllowed = controlAllowed,
                    onControlAllowedChange = RemoteControl::setAllowed,
                    onSetUpControl = ::openAccessibilitySettings,
                    onOpenAppInfo = ::openAppInfo,
                )
            }
        }
        // A PC that starts showing its screen while Lumen is open goes straight to full screen.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                ShareState.presentation.collect { presentation ->
                    if (presentation != null && !presentation.opened) openPresentation()
                }
            }
        }
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.RESUMED) {
                Updates.confirmation.collect { if (it != null) showUpdateConfirmation() }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        Updates.checkSoon()
    }

    /** Opens Android's confirmation for an update Lumen downloaded, once Lumen is in front. */
    private fun showUpdateConfirmation() {
        val confirm = Updates.takeConfirmation() ?: return
        try {
            startActivity(confirm)
        } catch (e: RuntimeException) {
            // No installer screen, or one Lumen may not open.
            Log.w("LumenUpdates", "Could not show the install confirmation", e)
            Updates.installFailed(PackageInstaller.STATUS_FAILURE, e.message)
        }
    }

    private fun openPresentation() {
        ShareState.presentation.value?.opened = true
        startActivity(Intent(this, PresentActivity::class.java))
    }

    private fun onStartClicked() {
        if (ShareState.status.value != ShareStatus.Idle) return
        ShareState.clearError()
        val needsNotificationPermission = Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        if (needsNotificationPermission && !uiPrefs.getBoolean(KEY_ASKED_NOTIFICATIONS, false)) {
            // Asked once: the notification holds the Stop button, but sharing works without it.
            uiPrefs.edit { putBoolean(KEY_ASKED_NOTIFICATIONS, true) }
            notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        } else {
            requestSoundThenCapture()
        }
    }

    private fun requestSoundThenCapture() {
        val needsAudioPermission = ShareState.sound.value &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED
        if (needsAudioPermission) audioPermission.launch(Manifest.permission.RECORD_AUDIO) else requestCapture()
    }

    private fun requestCapture() {
        try {
            val intent = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
                // Mirroring means the whole screen; skip the single-app option the dialog would otherwise default to.
                projectionManager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
            } else {
                projectionManager.createScreenCaptureIntent()
            }
            captureConsent.launch(intent)
        } catch (e: ActivityNotFoundException) {
            ShareState.reportError("Screen capture is not available on this device.")
        }
    }

    /** Android's Accessibility settings, with Lumen's row picked out where the Settings app supports that. */
    private fun openAccessibilitySettings() {
        val component = ComponentName(this, ControlService::class.java).flattenToString()
        val page = Intent(Settings.ACTION_ACCESSIBILITY_SETTINGS)
            .putExtra(EXTRA_SETTINGS_HIGHLIGHT, component)
            .putExtra(EXTRA_SETTINGS_ARGS, Bundle().apply { putString(EXTRA_SETTINGS_HIGHLIGHT, component) })
        try {
            startActivity(page)
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(this, "Open Settings, then Accessibility, and turn on Lumen.", Toast.LENGTH_LONG).show()
        }
    }

    private fun openAppInfo() {
        try {
            startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
        } catch (e: ActivityNotFoundException) {
            Toast.makeText(this, "Open Settings, then Apps, then Lumen.", Toast.LENGTH_LONG).show()
        }
    }

    private fun copyLink(url: String) {
        getSystemService(ClipboardManager::class.java)?.setPrimaryClip(ClipData.newPlainText("Lumen link", url))
        // Android 13+ shows its own clipboard confirmation.
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU) {
            Toast.makeText(this, "Link copied", Toast.LENGTH_SHORT).show()
        }
    }

    private fun shareLink(url: String, pin: String) {
        val send = Intent(Intent.ACTION_SEND)
            .setType("text/plain")
            .putExtra(Intent.EXTRA_SUBJECT, "Watch my phone screen")
            .putExtra(Intent.EXTRA_TEXT, "Open $url in your browser and enter PIN $pin")
        startActivity(Intent.createChooser(send, "Send link to your PC"))
    }

    @Composable
    private fun rememberLanAddresses(): State<List<String>?> {
        val lifecycleOwner = LocalLifecycleOwner.current
        return produceState<List<String>?>(initialValue = null, lifecycleOwner) {
            lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    value = withContext(Dispatchers.IO) { NetworkAddresses.lanAddresses() }
                    delay(3_000)
                }
            }
        }
    }

    private companion object {
        const val KEY_ASKED_NOTIFICATIONS = "asked_notifications"

        // Extras the Settings app reads to scroll to and flash one row; other Settings apps ignore them.
        const val EXTRA_SETTINGS_HIGHLIGHT = ":settings:fragment_args_key"
        const val EXTRA_SETTINGS_ARGS = ":settings:show_fragment_args"
    }
}
