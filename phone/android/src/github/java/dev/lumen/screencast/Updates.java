package dev.lumen.screencast;

import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.os.Build;
import android.util.Log;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.URL;
import java.net.URLConnection;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.HashSet;
import java.util.Set;
import javax.net.ssl.HttpsURLConnection;

/**
 * Android's part of updating PhoneDeskSync: HTTPS, and handing the APK to the package installer. libLumen.so decides which
 * release to take (update.rs). The APK must match the SHA-256 GitHub recorded for it and be signed with the same key
 * as this copy; Android itself also refuses an update signed with a different key.
 */
final class Updates {

    private static final String TAG = "LumenUpdates";
    private static final int MAX_ANSWER_BYTES = 4 * 1024 * 1024;
    private static final String USER_AGENT = "PhoneDeskSync-Android/" + BuildConfig.VERSION_NAME;

    /**
     * Android's install confirmation, waiting to be shown. Android doesn't let an app open a screen from the
     * background, so it waits until PhoneDeskSync is in front.
     */
    private static Intent confirmation;

    private Updates() {
    }

    /** What an https address answers, as text; null when it can't be reached. */
    static String fetch(String url) {
        HttpsURLConnection connection = null;
        try {
            connection = open(url);
            connection.setRequestProperty("Accept", "application/vnd.github+json");
            connection.setRequestProperty("X-GitHub-Api-Version", "2022-11-28");
            if (connection.getResponseCode() != 200) throw new IOException("answered " + connection.getResponseCode());
            ByteArrayOutputStream body = new ByteArrayOutputStream();
            try (InputStream input = connection.getInputStream()) {
                byte[] buffer = new byte[16 * 1024];
                for (int read = input.read(buffer); read >= 0; read = input.read(buffer)) {
                    body.write(buffer, 0, read);
                    if (body.size() > MAX_ANSWER_BYTES) throw new IOException("answered too much");
                }
            }
            return body.toString("UTF-8");
        } catch (IOException | RuntimeException e) {
            Log.i(TAG, "Update check failed: " + e.getMessage());
            return null;
        } finally {
            if (connection != null) connection.disconnect();
        }
    }

    /** Downloads, checks and installs a release, on a thread of its own; Rust hears how it goes through Bridge. */
    static void install(Context context, String version, String url, long size, String sha256) {
        new Thread(() -> {
            try {
                File apk = download(context, version, url, size, sha256);
                Bridge.updateInstalling();
                commit(context, apk);
            } catch (UpdateException e) {
                Log.w(TAG, "Update refused", e);
                Bridge.updateFailed(e.getMessage());
            } catch (Exception e) {
                Log.w(TAG, "Update failed", e);
                Bridge.updateFailed("The download didn't finish. Check the connection and try again.");
            }
        }, "lumen-update").start();
    }

    private static File download(Context context, String version, String url, long expected, String sha256)
        throws IOException, UpdateException, NoSuchAlgorithmException, PackageManager.NameNotFoundException {
        File dir = new File(context.getCacheDir(), "updates");
        dir.mkdirs();
        File[] old = dir.listFiles();
        if (old != null) for (File file : old) file.delete();
        File file = new File(dir, "lumen-" + version + ".apk");
        MessageDigest digest = MessageDigest.getInstance("SHA-256");
        HttpsURLConnection connection = open(url);
        try {
            if (connection.getResponseCode() != 200) throw new IOException("answered " + connection.getResponseCode());
            // Redirects may only lead to another HTTPS address (GitHub's file storage).
            if (!"https".equals(connection.getURL().getProtocol())) {
                throw new UpdateException("The download was redirected to an unsafe address.");
            }
            try (InputStream input = connection.getInputStream(); OutputStream output = new FileOutputStream(file)) {
                byte[] buffer = new byte[64 * 1024];
                long total = 0;
                int shown = -1;
                for (int read = input.read(buffer); read >= 0; read = input.read(buffer)) {
                    total += read;
                    if (total > expected) throw new UpdateException("The download is bigger than GitHub said.");
                    digest.update(buffer, 0, read);
                    output.write(buffer, 0, read);
                    int percent = (int) (total * 100 / expected);
                    if (percent != shown) {
                        shown = percent;
                        Bridge.updateProgress(percent);
                    }
                }
                if (total != expected) throw new IOException("stopped early");
            }
        } finally {
            connection.disconnect();
        }
        if (!hex(digest.digest()).equals(sha256)) {
            file.delete();
            throw new UpdateException("The download doesn't match the release. Nothing was installed.");
        }
        checkPackage(context, file);
        return file;
    }

    /** The download must be PhoneDeskSync, signed with the key this copy was signed with. */
    private static void checkPackage(Context context, File file)
        throws UpdateException, NoSuchAlgorithmException, PackageManager.NameNotFoundException {
        PackageManager packages = context.getPackageManager();
        int flags = PackageManager.GET_SIGNING_CERTIFICATES;
        PackageInfo downloaded = packages.getPackageArchiveInfo(file.getPath(), flags);
        PackageInfo installed = packages.getPackageInfo(context.getPackageName(), flags);
        Set<String> expected = signers(installed);
        if (downloaded == null || !context.getPackageName().equals(downloaded.packageName)
            || expected.isEmpty() || !expected.equals(signers(downloaded))) {
            file.delete();
            throw new UpdateException("The download isn't signed like this copy of PhoneDeskSync. Nothing was installed.");
        }
    }

    private static Set<String> signers(PackageInfo info) throws NoSuchAlgorithmException {
        Set<String> signers = new HashSet<>();
        SigningInfo signing = info.signingInfo;
        if (signing == null) return signers;
        Signature[] certificates = signing.hasMultipleSigners() ? signing.getApkContentsSigners() : signing.getSigningCertificateHistory();
        if (certificates == null) return signers;
        for (Signature certificate : certificates) {
            signers.add(hex(MessageDigest.getInstance("SHA-256").digest(certificate.toByteArray())));
        }
        return signers;
    }

    private static void commit(Context context, File apk) throws IOException {
        PackageInstaller installer = context.getPackageManager().getPackageInstaller();
        PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL);
        params.setAppPackageName(context.getPackageName());
        params.setSize(apk.length());
        // Once PhoneDeskSync has installed itself, Android 12 and later can update it without asking again.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
            params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED);
        }
        int id = installer.createSession(params);
        try (PackageInstaller.Session session = installer.openSession(id)) {
            try (OutputStream output = session.openWrite("lumen.apk", 0, apk.length()); InputStream input = new FileInputStream(apk)) {
                byte[] buffer = new byte[64 * 1024];
                for (int read = input.read(buffer); read >= 0; read = input.read(buffer)) output.write(buffer, 0, read);
                session.fsync(output);
            }
            Intent status = new Intent(context, Receiver.class);
            // Mutable: the installer adds the result to it.
            int flags = PendingIntent.FLAG_UPDATE_CURRENT | (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S ? PendingIntent.FLAG_MUTABLE : 0);
            session.commit(PendingIntent.getBroadcast(context, id, status, flags).getIntentSender());
        }
        apk.delete();
    }

    /** Hears back from Android's package installer. */
    public static final class Receiver extends BroadcastReceiver {
        @Override
        public void onReceive(Context context, Intent intent) {
            int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
            if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
                // Android's own confirmation screen; it comes from the installer, not from outside the app.
                Intent confirm = intent.getParcelableExtra(Intent.EXTRA_INTENT);
                if (confirm == null) {
                    Bridge.updateFailed("Android couldn't install the update.");
                } else {
                    confirmation = confirm;
                    LumenActivity.confirmUpdate();
                }
            } else if (status == PackageInstaller.STATUS_FAILURE_ABORTED) {
                Bridge.updateFailed("The update was cancelled.");
            } else if (status != PackageInstaller.STATUS_SUCCESS) {
                // On success the new version replaces this process, and nothing is left to do here.
                Log.w(TAG, "Install failed: " + status + " " + intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE));
                Bridge.updateFailed("Android couldn't install the update.");
            }
        }
    }

    /** Takes the waiting confirmation, so it is shown once. On the main thread. */
    static Intent takeConfirmation() {
        Intent taken = confirmation;
        confirmation = null;
        return taken;
    }

    private static HttpsURLConnection open(String url) throws IOException {
        URLConnection connection = new URL(url).openConnection();
        if (!(connection instanceof HttpsURLConnection)) throw new IOException("updates need HTTPS");
        connection.setConnectTimeout(15_000);
        connection.setReadTimeout(30_000);
        connection.setRequestProperty("User-Agent", USER_AGENT);
        return (HttpsURLConnection) connection;
    }

    private static String hex(byte[] bytes) {
        StringBuilder text = new StringBuilder(bytes.length * 2);
        for (byte value : bytes) text.append(Character.forDigit((value >> 4) & 15, 16)).append(Character.forDigit(value & 15, 16));
        return text.toString();
    }

    /** Why an update was refused, in words for the person. */
    private static final class UpdateException extends Exception {
        UpdateException(String message) {
            super(message);
        }
    }
}
