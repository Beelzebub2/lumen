package dev.lumen.screencast;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.os.Handler;
import android.os.Looper;
import dev.lumen.screencast.control.ControlAccess;

/** Restarts the background Link service after reboot or app update. */
public final class BootReceiver extends BroadcastReceiver {
    @Override
    public void onReceive(Context context, Intent intent) {
        String action = intent == null ? null : intent.getAction();
        if (Intent.ACTION_BOOT_COMPLETED.equals(action) || Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
            LinkService.syncIfNeeded(context.getApplicationContext());
        }
        if (Intent.ACTION_MY_PACKAGE_REPLACED.equals(action)) {
            // Android may freeze Lumen as soon as this ends. ControlAccess first needs to see whether control came back.
            PendingResult result = goAsync();
            new Handler(Looper.getMainLooper()).postDelayed(result::finish, ControlAccess.SETTLE_MS + 1_000);
        }
    }
}
