package dev.lumen.screencast;

import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.widget.Toast;
import dev.lumen.screencast.control.ControlAccess;
import dev.lumen.screencast.control.ControlService;
import dev.lumen.screencast.remote.RemoteActivity;
import dev.lumen.screencast.remote.ScreenActivity;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.window.OnBackInvokedDispatcher;

/**
 * Lumen's own window. NativeActivity hands its window and input to libLumen.so, which draws the whole UI.
 * This class adds what NativeActivity lacks: the window runs edge to edge, and the space the system bars take is
 * passed to Rust, which keeps its controls out of it.
 */
public class LumenActivity extends NativeActivity {

    private static final int SCREENSHOTS = 3;
    private static final int ACCESS = 4;

    private static volatile LumenActivity shown;

    static void remoteDialog(String pc) {
        LumenActivity activity = shown;
        if (activity == null) return;
        android.widget.LinearLayout fields = new android.widget.LinearLayout(activity);
        fields.setOrientation(android.widget.LinearLayout.VERTICAL);
        int padding = (int) (24 * activity.getResources().getDisplayMetrics().density);
        fields.setPadding(padding, padding / 2, padding, 0);
        android.widget.EditText server = new android.widget.EditText(activity);
        server.setHint("Server address (https://…)");
        server.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_URI);
        server.setSingleLine(true);
        android.widget.EditText token = new android.widget.EditText(activity);
        token.setHint("Code from its owner, if you got one");
        token.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_VARIATION_PASSWORD);
        token.setSingleLine(true);
        token.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO);
        fields.addView(server);
        fields.addView(token);
        new android.app.AlertDialog.Builder(activity)
            .setTitle("Another server")
            .setMessage("Without a code, you sign in with GitHub. Your PC follows by itself while it is linked on this network.")
            .setView(fields)
            .setNegativeButton(android.R.string.cancel, null)
            .setPositiveButton("Turn on", (dialog, which) -> Bridge.enroll(pc, server.getText().toString(), token.getText().toString()))
            .show();
    }

    static {
        // NativeActivity opens the library itself, but only System.loadLibrary lets Java find its native methods.
        System.loadLibrary("lumen");
    }

    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        Window window = getWindow();
        View decor = window.getDecorView();
        window.setStatusBarColor(0);
        window.setNavigationBarColor(0);
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false);
        } else {
            decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        decor.setOnApplyWindowInsetsListener((view, insets) -> {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                Insets bars = insets.getInsets(WindowInsets.Type.systemBars()
                    | WindowInsets.Type.displayCutout()
                    | WindowInsets.Type.ime());
                setInsets(bars.left, bars.top, bars.right, bars.bottom);
            } else {
                setInsets(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
            }
            return view.onApplyWindowInsets(insets);
        });
        // From Android 13 on, Back comes this way. Before that it is a key like any other, which Rust reads.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            getOnBackInvokedDispatcher().registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, LumenActivity::back);
        }
        if (savedInstanceState == null) follow(getIntent());
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        follow(intent);
    }

    private static void follow(Intent intent) {
        if (intent != null && ControlAccess.SHOW.equals(intent.getAction())) showAccess();
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = this;
        LinkService.syncIfNeeded(this);
        PhoneLink.reportStatus();
        // The person may come from Android's settings.
        Bridge.accessChanged();
        ControlAccess.look();
        confirmUpdate();
    }

    /** A foreground activity is required for the Play distribution's informed consent. */
    public static LumenActivity foreground() { return shown; }

    static boolean inFront() {
        return shown != null;
    }

    static void openRemote(String pc) {
        LumenActivity activity = shown;
        if (activity != null) activity.runOnUiThread(() -> activity.startActivity(RemoteActivity.open(activity, pc)));
    }

    static void openDesk(String pc) {
        LumenActivity activity = shown;
        if (activity != null) activity.runOnUiThread(() -> activity.startActivity(ScreenActivity.open(activity, pc)));
    }

    /** Asks Android for what a PC may see: "photos", "storage", "texts", "calls" or "wallpaper". */
    static void allow(String what) {
        LumenActivity activity = shown;
        if (activity == null) return;
        activity.runOnUiThread(() -> {
            // The broad special access screen is never opened for an incidental wallpaper feature on Play.
            if (BuildConfig.PLAY_DISTRIBUTION && what.equals("wallpaper")) return;
            if (what.equals("storage") && Build.VERSION.SDK_INT >= 30 || what.equals("wallpaper") && Build.VERSION.SDK_INT >= 33) {
                activity.openStorageAccess();
                return;
            }
            activity.requestPermissions(PhoneFiles.permissions(what), ACCESS);
        });
    }

    /** Android's page with the switch for all files. */
    private void openStorageAccess() {
        Uri lumen = Uri.fromParts("package", getPackageName(), null);
        try {
            startActivity(new Intent(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, lumen));
        } catch (RuntimeException e) {
            try {
                startActivity(new Intent(Settings.ACTION_MANAGE_ALL_FILES_ACCESS_PERMISSION));
            } catch (RuntimeException none) {
                Bridge.openAppInfo();
            }
        }
    }

    /** After two refusals Android no longer asks, and only its page about Lumen is left. */
    private void answered(String[] permissions, int[] results) {
        Bridge.accessChanged();
        boolean refused = false;
        for (int index = 0; index < results.length; index++) {
            if (results[index] == PackageManager.PERMISSION_GRANTED) return;
            refused |= !shouldShowRequestPermissionRationale(permissions[index]);
        }
        if (refused) Bridge.openAppInfo();
    }

    /** Opens Android's confirmation for an update Lumen downloaded, once Lumen is in front. */
    static void confirmUpdate() {
        LumenActivity activity = shown;
        if (activity == null) return;
        Intent confirm = Updates.takeConfirmation();
        if (confirm == null) return;
        try {
            activity.startActivity(confirm);
        } catch (RuntimeException e) {
            Bridge.updateFailed("Android couldn't install the update.");
        }
    }

    /** Opens the PC's screen; false when Lumen isn't in front. */
    static boolean openPresentation() {
        LumenActivity activity = shown;
        if (activity == null) return false;
        activity.startActivity(new Intent(activity, PresentActivity.class));
        return true;
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        // Android lets Lumen read what was copied only while it is on screen.
        if (hasFocus && PhoneLink.readClip(0) == PhoneLink.CLIP_SENT) ControlService.overlookedCopy(PhoneLink.lastCopy());
    }

    @Override
    protected void onPause() {
        if (shown == this) shown = null;
        super.onPause();
    }

    /** Back on the home screen: Lumen goes behind the other apps and keeps running, as Home would do. */
    static void leave() {
        LumenActivity activity = shown;
        if (activity != null) activity.runOnUiThread(() -> activity.moveTaskToBack(true));
    }

    /** Starts sharing, through TapActivity, which asks Android. False when Lumen isn't on screen. */
    static boolean requestCapture() {
        LumenActivity activity = shown;
        if (activity == null) return false;
        activity.runOnUiThread(() -> activity.startActivity(new Intent(activity, TapActivity.class).setAction(TapActivity.SHARE)));
        return true;
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        if (requestCode == ACCESS) answered(permissions, results);
    }

    static void chooseScreenshots() {
        LumenActivity activity = shown;
        if (activity == null) return;
        activity.runOnUiThread(() -> {
            try {
                activity.startActivityForResult(ScreenshotFolder.picker(), SCREENSHOTS);
            } catch (android.content.ActivityNotFoundException e) {
                Toast.makeText(activity, R.string.no_folder_picker, Toast.LENGTH_LONG).show();
            }
        });
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode == SCREENSHOTS && resultCode == RESULT_OK && data != null && !ScreenshotFolder.allow(this, data.getData())) {
            Toast.makeText(this, R.string.pick_screenshots, Toast.LENGTH_LONG).show();
        }
    }

    /** Back was pressed or swiped. */
    private static native void back();

    /** Opens the page about Lumen's accessibility service. */
    private static native void showAccess();

    /** The space the system bars, the display cutout and the keyboard take at each edge, in pixels. */
    private static native void setInsets(int left, int top, int right, int bottom);
}
