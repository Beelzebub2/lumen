package dev.lumen.screencast.update

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import android.os.SystemClock
import android.util.Log
import dev.lumen.screencast.BuildConfig
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.getAndUpdate
import kotlinx.coroutines.launch
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.net.URL
import java.security.MessageDigest
import javax.net.ssl.HttpsURLConnection

/** Where an update stands. The home screen shows it as a card. */
sealed interface UpdateState {
    data object None : UpdateState
    data class Available(val release: Release) : UpdateState
    data class Downloading(val release: Release, val progress: Float) : UpdateState
    /** Handed to Android, which asks the user to confirm and then replaces the app. */
    data class Installing(val release: Release) : UpdateState
    data class Failed(val release: Release, val message: String) : UpdateState
}

/**
 * Finds newer Lumen releases on GitHub and installs them.
 *
 * The APK is downloaded over HTTPS from this repository's releases, checked against the SHA-256 GitHub recorded
 * for the upload, and checked to be this app signed with the same key, before Android's package installer gets
 * it. Android itself also refuses an update signed with a different key.
 */
object Updates {
    private const val TAG = "LumenUpdates"
    private const val CHECK_EVERY_MS = 6 * 60 * 60 * 1000L
    private const val MAX_APK_BYTES = 200L * 1024 * 1024
    const val ACTION_INSTALL_STATUS = "dev.lumen.screencast.action.UPDATE_STATUS"

    private val _state = MutableStateFlow<UpdateState>(UpdateState.None)
    val state: StateFlow<UpdateState> = _state.asStateFlow()

    /**
     * Android's install confirmation, waiting to be shown. Lumen's screen shows it: Android doesn't let an app open
     * a screen from the background, so it waits there until Lumen is in front.
     */
    private val _confirmation = MutableStateFlow<Intent?>(null)
    val confirmation: StateFlow<Intent?> = _confirmation.asStateFlow()

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private lateinit var app: Context
    private var lastCheck = 0L

    private val userAgent = "Lumen-Android/${BuildConfig.VERSION_NAME}"

    fun init(context: Context) {
        app = context.applicationContext
    }

    /** Asks GitHub for a newer Lumen, at most every six hours. Debug builds are a different app and never update. */
    fun checkSoon() {
        if (BuildConfig.DEBUG) return
        val now = SystemClock.elapsedRealtime()
        if (lastCheck != 0L && now - lastCheck < CHECK_EVERY_MS) return
        if (_state.value !is UpdateState.None) return
        lastCheck = now
        scope.launch {
            try {
                val release = latest() ?: return@launch
                if (Version.isNewer(release.version, BuildConfig.VERSION_NAME) && _state.value is UpdateState.None) {
                    Log.i(TAG, "Lumen ${release.version} is available")
                    _state.value = UpdateState.Available(release)
                }
            } catch (e: Exception) {
                // Offline, rate limited or GitHub down: try again next time.
                Log.i(TAG, "Update check failed: ${e.message}")
                lastCheck = 0L
            }
        }
    }

    /** Downloads [release] and hands it to Android to install. */
    fun install(release: Release) {
        val current = _state.value
        if (current is UpdateState.Downloading || current is UpdateState.Installing) return
        _state.value = UpdateState.Downloading(release, 0f)
        scope.launch {
            try {
                val apk = download(release)
                _state.value = UpdateState.Installing(release)
                commit(apk)
            } catch (e: Exception) {
                Log.w(TAG, "Update failed", e)
                _state.value = UpdateState.Failed(release, (e as? UpdateException)?.message ?: "The download didn't finish. Check the connection and try again.")
            }
        }
    }

    internal fun needsConfirmation(intent: Intent) {
        _confirmation.value = intent
    }

    /** Takes the waiting confirmation, so it is shown once. */
    fun takeConfirmation(): Intent? = _confirmation.getAndUpdate { null }

    /** Android didn't install it: the user said no, or the installer failed. */
    internal fun installFailed(status: Int, message: String?) {
        val release = when (val current = _state.value) {
            is UpdateState.Installing -> current.release
            else -> return
        }
        Log.w(TAG, "Install did not finish: $status $message")
        _state.value = UpdateState.Failed(
            release,
            if (status == PackageInstaller.STATUS_FAILURE_ABORTED) "The update was cancelled." else "Android couldn't install the update.",
        )
    }

    // ------------------------------------------------------------------ GitHub

    private fun latest(): Release? {
        val connection = open(Releases.LATEST_URL).apply {
            setRequestProperty("Accept", "application/vnd.github+json")
            setRequestProperty("X-GitHub-Api-Version", "2022-11-28")
        }
        try {
            if (connection.responseCode != 200) throw IOException("GitHub answered ${connection.responseCode}")
            val root = JSONObject(connection.inputStream.bufferedReader().use { it.readText() })
            val list = root.optJSONArray("assets")
            val assets = (0 until (list?.length() ?: 0)).map { index ->
                val asset = list!!.getJSONObject(index)
                ReleaseAsset(
                    name = asset.optString("name"),
                    url = asset.optString("browser_download_url"),
                    size = asset.optLong("size"),
                    digest = asset.optString("digest"),
                )
            }
            return Releases.pick(root.optString("tag_name"), root.optBoolean("draft"), root.optBoolean("prerelease"), assets)
        } finally {
            connection.disconnect()
        }
    }

    private fun download(release: Release): File {
        val dir = File(app.cacheDir, "updates").apply { mkdirs() }
        dir.listFiles()?.forEach { it.delete() }
        val file = File(dir, "lumen-${release.version}.apk")
        val digest = MessageDigest.getInstance("SHA-256")
        val connection = open(release.apkUrl)
        try {
            if (connection.responseCode != 200) throw IOException("Download answered ${connection.responseCode}")
            // Redirects may only lead to another HTTPS address (GitHub's file storage).
            if (connection.url.protocol != "https") throw UpdateException("The download was redirected to an unsafe address.")
            val expected = release.apkSize
            connection.inputStream.use { input ->
                file.outputStream().use { output ->
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    var shown = -1
                    while (true) {
                        val read = input.read(buffer)
                        if (read < 0) break
                        total += read
                        if (total > MAX_APK_BYTES || total > expected) throw UpdateException("The download is bigger than GitHub said.")
                        digest.update(buffer, 0, read)
                        output.write(buffer, 0, read)
                        val percent = (total * 100 / expected).toInt()
                        if (percent != shown) {
                            shown = percent
                            _state.value = UpdateState.Downloading(release, total.toFloat() / expected)
                        }
                    }
                    if (total != expected) throw IOException("The download stopped early.")
                }
            }
        } finally {
            connection.disconnect()
        }
        val actual = digest.digest().joinToString("") { "%02x".format(it) }
        if (actual != release.sha256) {
            file.delete()
            throw UpdateException("The download doesn't match the release. Nothing was installed.")
        }
        checkPackage(file)
        return file
    }

    /** The download must be Lumen, signed with the key this copy was signed with. */
    private fun checkPackage(file: File) {
        val pm = app.packageManager
        val flags = PackageManager.GET_SIGNING_CERTIFICATES
        val downloaded = pm.getPackageArchiveInfo(file.path, flags)
        val installed = pm.getPackageInfo(app.packageName, flags)
        if (downloaded == null || downloaded.packageName != app.packageName || signers(downloaded) != signers(installed)) {
            file.delete()
            throw UpdateException("The download isn't signed like this copy of Lumen. Nothing was installed.")
        }
    }

    private fun signers(info: PackageInfo): Set<String> {
        val signing = info.signingInfo ?: return emptySet()
        val certificates = if (signing.hasMultipleSigners()) signing.apkContentsSigners else signing.signingCertificateHistory
        return certificates.orEmpty().map { signature ->
            MessageDigest.getInstance("SHA-256").digest(signature.toByteArray()).joinToString("") { "%02x".format(it) }
        }.toSet()
    }

    private fun open(url: String): HttpsURLConnection {
        val connection = URL(url).openConnection() as? HttpsURLConnection ?: throw UpdateException("Updates need HTTPS.")
        return connection.apply {
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", userAgent)
        }
    }

    // ------------------------------------------------------------------ install

    private fun commit(apk: File) {
        val installer = app.packageManager.packageInstaller
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(app.packageName)
            setSize(apk.length())
            // Once Lumen has installed itself, Android 12 and later can update it without asking again.
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED)
            }
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { session ->
            session.openWrite("lumen.apk", 0, apk.length()).use { output ->
                apk.inputStream().use { it.copyTo(output) }
                session.fsync(output)
            }
            val status = Intent(app, UpdateReceiver::class.java).setAction(ACTION_INSTALL_STATUS)
            // Mutable: the installer adds the result to it.
            val pending = PendingIntent.getBroadcast(app, id, status, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE)
            session.commit(pending.intentSender)
        }
        apk.delete()
    }

    private class UpdateException(message: String) : Exception(message)
}
