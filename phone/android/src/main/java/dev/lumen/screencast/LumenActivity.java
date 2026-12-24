package dev.lumen.screencast;

import android.Manifest;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.Insets;
import android.media.projection.MediaProjectionConfig;
import android.media.projection.MediaProjectionManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.widget.Toast;
import dev.lumen.screencast.remote.RemoteActivity;
import java.util.ArrayList;
import java.util.List;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.window.OnBackInvokedDispatcher;

/**
 * Lumen's only activity. NativeActivity hands its window and input to libLumen.so, which draws the whole UI.
 * This class adds what NativeActivity lacks: the window runs edge to edge, and the space the system bars take is
 * passed to Rust, which keeps its controls out of it. It also asks Android for what only an activity can ask:
 * permissions and the screen capture consent.
 */
public class LumenActivity extends NativeActivity {

    private static final int CAPTURE = 1;
    private static final int PERMISSIONS = 2;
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
    }

    @Override
    protected void onResume() {
        super.onResume();
        shown = this;
        LinkService.syncIfNeeded(this);
        PhoneLink.reportStatus();
        // The person may come from Android's settings.
        Bridge.accessChanged();
        confirmUpdate();
    }

    static boolean inFront() {
        return shown != null;
    }

    static void openRemote(String pc) {
        LumenActivity activity = shown;
        if (activity != null) activity.runOnUiThread(() -> activity.startActivity(RemoteActivity.open(activity, pc)));
    }

    /** Asks Android for what a PC may see: "photos", "storage", "texts" or "calls". */
    static void allow(String what) {
        LumenActivity activity = shown;
        if (activity == null) return;
        activity.runOnUiThread(() -> {
            if (what.equals("storage") && Build.VERSION.SDK_INT >= 30) {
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
        if (hasFocus) PhoneLink.readClip();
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

    /**
     * Starts sharing: asks for the notification and audio permissions the first time, then for Android's screen
     * capture consent. False when Lumen isn't on screen to ask.
     */
    static boolean requestCapture(boolean sound) {
        LumenActivity activity = shown;
        if (activity == null) return false;
        activity.runOnUiThread(() -> activity.askPermissions(sound));
        return true;
    }

    private void askPermissions(boolean sound) {
        List<String> wanted = new ArrayList<>();
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            wanted.add(Manifest.permission.POST_NOTIFICATIONS);
        }
        if (sound && checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            wanted.add(Manifest.permission.RECORD_AUDIO);
        }
        if (wanted.isEmpty()) {
            askCapture();
        } else {
            requestPermissions(wanted.toArray(new String[0]), PERMISSIONS);
        }
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(requestCode, permissions, results);
        // Sharing works without either: no notification, or no sound.
        if (requestCode == PERMISSIONS) askCapture();
        if (requestCode == ACCESS) answered(permissions, results);
    }

    private void askCapture() {
        MediaProjectionManager manager = getSystemService(MediaProjectionManager.class);
        // Lumen shares the whole screen: skip the single-app choice Android's dialog would start with.
        Intent consent = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
            ? manager.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
            : manager.createScreenCaptureIntent();
        try {
            startActivityForResult(consent, CAPTURE);
        } catch (RuntimeException e) {
            Bridge.captureFailed("Screen capture is not available on this phone.");
        }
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
        if (requestCode == SCREENSHOTS) {
            if (resultCode == RESULT_OK && data != null && !ScreenshotFolder.allow(this, data.getData())) {
                Toast.makeText(this, R.string.pick_screenshots, Toast.LENGTH_LONG).show();
            }
            return;
        }
        if (requestCode != CAPTURE) return;
        if (resultCode == RESULT_OK && data != null) {
            ShareService.start(this, resultCode, data);
        } else {
            Bridge.captureFailed(null);
        }
    }

    /** Back was pressed or swiped. */
    private static native void back();

    /** The space the system bars, the display cutout and the keyboard take at each edge, in pixels. */
    private static native void setInsets(int left, int top, int right, int bottom);
}
