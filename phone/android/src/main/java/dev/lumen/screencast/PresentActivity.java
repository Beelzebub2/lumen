package dev.lumen.screencast;

import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Bundle;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.Surface;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.view.Window;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import android.view.animation.PathInterpolator;
import android.widget.FrameLayout;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.TextView;

/**
 * Shows the screen a PC sends to this phone, edge to edge: libLumen.so decodes it onto this activity's surface
 * (present.rs). Tapping shows the controls for a few seconds. It closes by itself when the PC stops.
 */
public class PresentActivity extends Activity implements SurfaceHolder.Callback {

    private static final String CHANNEL = "pc_screen";
    private static final int NOTIFICATION = 2;
    private static final long CONTROLS_FOR_MS = 3_000;

    /** Whose screen it is; null while no PC sends one. */
    private static String source;
    /** The size of the PC's picture, once known. */
    private static int pictureWidth;
    private static int pictureHeight;
    private static PresentActivity shown;

    private FrameLayout root;
    private SurfaceView picture;
    private View controls;
    private final Runnable hideControls = () -> showControls(false);

    // Called on the main thread, through Bridge.

    /** A PC shows its screen: straight to full screen when Lumen is in front, else a notification offers it. */
    static void started(Context context, String from) {
        source = from;
        pictureWidth = 0;
        pictureHeight = 0;
        if (!LumenActivity.openPresentation()) notify(context);
    }

    static void ended(Context context) {
        source = null;
        context.getSystemService(NotificationManager.class).cancel(NOTIFICATION);
        if (shown != null) shown.finish();
    }

    static void sized(int width, int height) {
        pictureWidth = width;
        pictureHeight = height;
        if (shown != null) shown.fit();
    }

    private static void notify(Context context) {
        NotificationManager notifications = context.getSystemService(NotificationManager.class);
        // Pops up, because the PC is waiting for this phone to look at its screen.
        NotificationChannel channel = new NotificationChannel(CHANNEL, context.getString(R.string.present_channel_name),
            NotificationManager.IMPORTANCE_HIGH);
        channel.setDescription(context.getString(R.string.present_channel_description));
        channel.setShowBadge(false);
        channel.enableVibration(false);
        channel.setSound(null, null);
        notifications.createNotificationChannel(channel);
        PendingIntent open = PendingIntent.getActivity(context, 2,
            new Intent(context, PresentActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        notifications.notify(NOTIFICATION, new Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_lumen)
            .setContentTitle(context.getString(R.string.present_title, source))
            .setContentText(context.getString(R.string.present_text))
            .setCategory(Notification.CATEGORY_STATUS)
            // Android 15 and later blank other notifications while the screen is shared, which it is by now.
            .setVisibility(Notification.VISIBILITY_PUBLIC)
            .setAutoCancel(true)
            .setContentIntent(open)
            .build());
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        if (source == null) {
            finish();
            return;
        }
        shown = this;
        getSystemService(NotificationManager.class).cancel(NOTIFICATION);
        Window window = getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        picture = new SurfaceView(this);
        picture.getHolder().addCallback(this);
        root.addView(picture, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.MATCH_PARENT, Gravity.CENTER));
        controls = controls();
        root.addView(controls, new FrameLayout.LayoutParams(
            FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP));
        root.setOnClickListener(view -> showControls(controls.getVisibility() != View.VISIBLE || controls.getAlpha() < 1f));
        root.addOnLayoutChangeListener((view, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom) -> {
            if (right - left != oldRight - oldLeft || bottom - top != oldBottom - oldTop) root.post(this::fit);
        });
        setContentView(root);
        hideBars();
        root.postDelayed(hideControls, CONTROLS_FOR_MS);
    }

    /** Close leaves the PC sending, to come back to; Stop tells it to end. */
    private View controls() {
        LinearLayout bar = new LinearLayout(this);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackground(new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, new int[] { 0xC0000000, 0x00000000 }));
        bar.setPadding(dp(8), dp(8), dp(16), dp(28));
        bar.setOnApplyWindowInsetsListener((view, insets) -> {
            int left = insets.getStableInsetLeft();
            int top = insets.getStableInsetTop();
            int right = insets.getStableInsetRight();
            if (insets.getDisplayCutout() != null) {
                left = Math.max(left, insets.getDisplayCutout().getSafeInsetLeft());
                top = Math.max(top, insets.getDisplayCutout().getSafeInsetTop());
                right = Math.max(right, insets.getDisplayCutout().getSafeInsetRight());
            }
            view.setPadding(dp(8) + left, dp(8) + top, dp(16) + right, dp(28));
            return insets;
        });
        ImageButton close = new ImageButton(this);
        close.setImageResource(R.drawable.ic_close);
        close.setContentDescription(getString(R.string.present_close));
        close.setBackgroundResource(android.R.drawable.list_selector_background);
        close.setOnClickListener(view -> finish());
        bar.addView(close, new LinearLayout.LayoutParams(dp(48), dp(48)));
        TextView name = new TextView(this);
        name.setText(source);
        name.setTextColor(0xFFF4F1EA);
        name.setTextSize(16);
        name.setSingleLine();
        name.setEllipsize(TextUtils.TruncateAt.END);
        name.setPadding(dp(8), 0, dp(12), 0);
        bar.addView(name, new LinearLayout.LayoutParams(0, LinearLayout.LayoutParams.WRAP_CONTENT, 1f));
        TextView stop = new TextView(this);
        stop.setText(R.string.present_stop);
        stop.setTextColor(0xFF2B1C08);
        stop.setTextSize(14);
        stop.setTypeface(stop.getTypeface(), android.graphics.Typeface.BOLD);
        stop.setGravity(Gravity.CENTER);
        stop.setMinWidth(dp(76));
        GradientDrawable pill = new GradientDrawable();
        pill.setColor(getColor(R.color.lumen_accent));
        pill.setCornerRadius(dp(12));
        stop.setBackground(pill);
        stop.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName(android.widget.Button.class.getName());
            }
        });
        stop.setOnClickListener(view -> {
            Bridge.presentStop();
            finish();
        });
        bar.addView(stop, new LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, dp(44)));
        return bar;
    }

    private void showControls(boolean on) {
        root.removeCallbacks(hideControls);
        controls.animate().cancel();
        if (on) {
            controls.setVisibility(View.VISIBLE);
            controls.animate().alpha(1f).translationY(0).setDuration(240)
                .setInterpolator(new PathInterpolator(0.05f, 0.7f, 0.1f, 1f)).withEndAction(null);
            root.postDelayed(hideControls, CONTROLS_FOR_MS);
        } else {
            controls.animate().alpha(0f).translationY(-controls.getHeight() / 3f).setDuration(180)
                .withEndAction(() -> controls.setVisibility(View.INVISIBLE));
        }
    }

    /** Sizes the picture to fit inside the screen with the PC's shape. */
    private void fit() {
        int width = root.getWidth();
        int height = root.getHeight();
        if (pictureWidth <= 0 || pictureHeight <= 0 || width <= 0 || height <= 0) return;
        double scale = Math.min((double) width / pictureWidth, (double) height / pictureHeight);
        FrameLayout.LayoutParams params = (FrameLayout.LayoutParams) picture.getLayoutParams();
        params.width = (int) Math.round(pictureWidth * scale);
        params.height = (int) Math.round(pictureHeight * scale);
        picture.setLayoutParams(params);
    }

    @SuppressWarnings("deprecation")
    private void hideBars() {
        Window window = getWindow();
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.setDecorFitsSystemWindows(false);
            WindowInsetsController bars = window.getInsetsController();
            if (bars != null) {
                bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                bars.hide(WindowInsets.Type.systemBars());
            }
        } else {
            window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY
                | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
    }

    @Override
    public void onWindowFocusChanged(boolean hasFocus) {
        super.onWindowFocusChanged(hasFocus);
        if (hasFocus && root != null) hideBars();
    }

    @Override
    protected void onDestroy() {
        if (shown == this) shown = null;
        super.onDestroy();
    }

    @Override
    public void surfaceCreated(SurfaceHolder holder) {
        Bridge.presentSurface(holder.getSurface());
    }

    @Override
    public void surfaceChanged(SurfaceHolder holder, int format, int width, int height) {
    }

    @Override
    public void surfaceDestroyed(SurfaceHolder holder) {
        // Returns once nothing draws on the surface any more, as Android asks.
        Bridge.presentSurface((Surface) null);
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
