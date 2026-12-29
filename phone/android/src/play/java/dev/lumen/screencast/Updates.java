package dev.lumen.screencast;

import android.content.Context;
import android.content.Intent;

/** ABI-compatible with the shared Java bridge: this distribution has no network updater or package installer. */
final class Updates {
    private Updates() {}
    static String fetch(String url) { return null; }
    static void install(Context context, String version, String url, long size, String sha256) {
        throw new UnsupportedOperationException("Updates are managed by Google Play");
    }
    static Intent takeConfirmation() { return null; }
}
