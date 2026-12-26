package dev.lumen.screencast.remote;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.graphics.Color;
import android.graphics.drawable.GradientDrawable;
import android.os.Build;
import android.os.Bundle;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.KeyEvent;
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
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.R;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * A linked PC's screen, edge to edge, to see and touch. It is open only while this activity shows: the PC sends nothing to
 * a phone that looks at something else.
 */
public final class ScreenActivity extends Activity {

    private static final String PC = "pc";
    private static final long BAR_FOR_MS = 5_000;
    private static final PathInterpolator EASE = new PathInterpolator(0.05f, 0.7f, 0.1f, 1f);

    @SuppressLint("StaticFieldLeak")
    private static ScreenActivity shown;

    private final Look look = new Look(this);
    private final PcKeys keys = new PcKeys(look, Bridge::deskDo);
    private final Runnable hideBar = () -> showBar(false);
    private String pc;
    private FrameLayout root;
    private ScreenView screen;
    private View bar;
    private View handle;
    private View keyRow;
    private TextView title;
    private TextView status;
    private View screens;
    private View message;
    private TextView words;
    private View again;
    private JSONArray list = new JSONArray();
    private String current = "";
    private String state = "";
    /** The person turned the picture, which the PC's shape no longer decides then. */
    private boolean turned;

    /** Opens the screen of a saved PC, by its ID. */
    public static Intent open(Context context, String pc) {
        return new Intent(context, ScreenActivity.class).putExtra(PC, pc);
    }

    // Called on the main thread, through Bridge.

    public static void changed() {
        if (shown != null) shown.tell();
    }

    public static void sized(int width, int height) {
        if (shown == null) return;
        shown.screen.sized(width, height);
        if (!shown.turned) shown.turn(width >= height);
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        pc = getIntent().getStringExtra(PC);
        if (pc == null) {
            finish();
            return;
        }
        Window window = getWindow();
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        window.setStatusBarColor(Color.TRANSPARENT);
        window.setNavigationBarColor(Color.TRANSPARENT);
        // The list of recent apps shows nothing of the PC.
        if (Build.VERSION.SDK_INT >= 33) setRecentsScreenshotEnabled(false);
        root = new FrameLayout(this);
        root.setBackgroundColor(Color.BLACK);
        screen = new ScreenView(this, keys);
        root.addView(screen, new FrameLayout.LayoutParams(-1, -1));
        message = message();
        root.addView(message, new FrameLayout.LayoutParams(-1, -2, Gravity.CENTER));
        keyRow = keys.row(this);
        keyRow.setPadding(look.dp(8), look.dp(6), look.dp(8), look.dp(6));
        keyRow.setBackgroundColor(Look.background() & 0xE6FFFFFF);
        keyRow.setVisibility(View.GONE);
        root.addView(keyRow, new FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM));
        handle = handle();
        root.addView(handle, new FrameLayout.LayoutParams(look.dp(64), look.dp(36), Gravity.TOP | Gravity.CENTER_HORIZONTAL));
        bar = bar();
        root.addView(bar, new FrameLayout.LayoutParams(-1, -2, Gravity.TOP));
        root.setOnApplyWindowInsetsListener(this::inset);
        setContentView(root);
        fullScreen();
        showBar(true);
    }

    @Override
    protected void onStart() {
        super.onStart();
        if (pc == null) return;
        shown = this;
        begin();
    }

    @Override
    protected void onStop() {
        super.onStop();
        if (shown == this) {
            shown = null;
            Bridge.deskClose();
        }
    }

    @Override
    protected void onPause() {
        if (screen != null) screen.release();
        super.onPause();
    }

    private void begin() {
        String about = Bridge.remoteState(pc);
        try {
            if (about != null) title.setText(new JSONObject(about).getString("name"));
        } catch (JSONException unnamed) {
            title.setText(R.string.desk_label);
        }
        Bridge.deskOpen(pc, current);
        // One that is there already belonged to the session before.
        screen.draw();
        tell();
    }

    /** Shows how it goes. */
    private void tell() {
        String now = Bridge.deskState();
        if (now == null) return;
        try {
            JSONObject about = new JSONObject(now);
            boolean before = state.equals("live");
            state = about.getString("state");
            list = about.getJSONArray("screens");
            if (!about.getString("screen").isEmpty()) current = about.getString("screen");
            boolean live = state.equals("live");
            boolean over = state.equals("over");
            message.setVisibility(live ? View.GONE : View.VISIBLE);
            again.setVisibility(over ? View.VISIBLE : View.GONE);
            words.setText(over ? why(about.getString("why")) : state.equals("waiting") ? R.string.desk_waiting : R.string.desk_connecting);
            screens.setVisibility(list.length() > 1 ? View.VISIBLE : View.GONE);
            status.setText(!live ? "" : list.length() > 1 ? getString(R.string.desk_which, which() + 1, list.length()) : getString(R.string.desk_live));
            if (over) screen.hideKeyboard();
            // It goes a while after the picture came, and comes back with bad news.
            if (over || live && !before) showBar(true);
        } catch (JSONException impossible) {
            words.setText(R.string.desk_lost);
        }
    }

    private static int why(String word) {
        switch (word) {
            case "off":
                return R.string.desk_off;
            case "busy":
                return R.string.desk_busy;
            case "refused":
                return R.string.desk_refused;
            case "unsupported":
                return R.string.desk_unsupported;
            case "stopped":
                return R.string.desk_stopped;
            case "decoder":
                return R.string.desk_decoder;
            case "gone":
                return R.string.desk_gone;
            default:
                return R.string.desk_lost;
        }
    }

    private int which() {
        for (int index = 0; index < list.length(); index++) if (list.optJSONObject(index).optString("id").equals(current)) return index;
        return 0;
    }

    private void nextScreen() {
        if (list.length() < 2) return;
        Bridge.deskShow(list.optJSONObject((which() + 1) % list.length()).optString("id"));
        showBar(true);
    }

    private void turn(boolean wide) {
        setRequestedOrientation(wide ? ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE : ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT);
    }

    // Views.

    /** Said in the middle while there is no picture. */
    private View message() {
        LinearLayout column = look.column();
        column.setGravity(Gravity.CENTER_HORIZONTAL);
        column.setPadding(look.dp(40), 0, look.dp(40), 0);
        words = look.text(getString(R.string.desk_connecting), 17, Look.TEXT);
        words.setGravity(Gravity.CENTER);
        words.setMaxWidth(look.dp(420));
        words.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
        column.addView(words, new LinearLayout.LayoutParams(-2, -2));
        TextView button = look.button(getString(R.string.desk_again), null, view -> begin());
        look.light(button, true);
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-2, look.dp(48));
        under.topMargin = look.dp(20);
        column.addView(button, under);
        again = button;
        again.setVisibility(View.GONE);
        return column;
    }

    private View bar() {
        LinearLayout bar = look.row();
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setBackground(new GradientDrawable(GradientDrawable.Orientation.TOP_BOTTOM, new int[] { 0xE6000000, 0xB3000000, 0x00000000 }));
        bar.setPadding(look.dp(8), look.dp(8), look.dp(8), look.dp(24));
        bar.addView(icon(R.drawable.ic_close, R.string.desk_close, view -> finish()));
        LinearLayout texts = look.column();
        title = look.text(getString(R.string.desk_label), 16, Look.TEXT);
        title.setTypeface(null, android.graphics.Typeface.BOLD);
        status = look.text("", 13, Look.MUTED);
        for (TextView text : new TextView[] { title, status }) {
            text.setSingleLine();
            text.setEllipsize(TextUtils.TruncateAt.END);
            texts.addView(text);
        }
        LinearLayout.LayoutParams rest = new LinearLayout.LayoutParams(0, -2, 1);
        rest.leftMargin = look.dp(8);
        bar.addView(texts, rest);
        screens = icon(R.drawable.ic_screens, R.string.desk_screens, view -> nextScreen());
        screens.setVisibility(View.GONE);
        bar.addView(screens);
        bar.addView(icon(R.drawable.ic_turn, R.string.desk_turn, view -> {
            turned = true;
            turn(getResources().getConfiguration().orientation != Configuration.ORIENTATION_LANDSCAPE);
            showBar(true);
        }));
        bar.addView(icon(R.drawable.ic_keyboard, R.string.desk_keyboard, view -> {
            screen.keyboard();
            showBar(false);
        }));
        return bar;
    }

    private View icon(int drawable, int label, View.OnClickListener pressed) {
        ImageButton button = new ImageButton(this);
        button.setImageResource(drawable);
        button.setContentDescription(getString(label));
        button.setTooltipText(getString(label));
        button.setBackgroundResource(android.R.drawable.list_selector_background);
        button.setOnClickListener(pressed);
        button.setLayoutParams(new LinearLayout.LayoutParams(look.dp(48), look.dp(48)));
        return button;
    }

    /** What is left of the bar while it is away. It slides along the edge, off whatever it covers on the PC. */
    @SuppressLint("ClickableViewAccessibility")
    private View handle() {
        ImageButton handle = new ImageButton(this);
        handle.setImageResource(R.drawable.ic_more);
        handle.setContentDescription(getString(R.string.desk_controls));
        GradientDrawable shape = new GradientDrawable();
        float round = look.dp(14);
        shape.setCornerRadii(new float[] { 0, 0, 0, 0, round, round, round, round });
        shape.setColor(0x99201E1A);
        handle.setBackground(shape);
        handle.setOnClickListener(view -> showBar(true));
        float[] from = new float[2];
        handle.setOnTouchListener((view, event) -> {
            if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN) {
                from[0] = event.getRawX();
                from[1] = view.getTranslationX();
            } else if (event.getActionMasked() == android.view.MotionEvent.ACTION_MOVE && Math.abs(event.getRawX() - from[0]) > look.dp(10)) {
                float most = Math.max(0, (root.getWidth() - view.getWidth()) / 2f);
                view.setTranslationX(Math.max(-most, Math.min(most, from[1] + event.getRawX() - from[0])));
                view.setPressed(false);
                return true;
            }
            // Lifted after sliding: no press.
            return event.getActionMasked() == android.view.MotionEvent.ACTION_UP && Math.abs(event.getRawX() - from[0]) > look.dp(10);
        });
        return handle;
    }

    /** The bar goes by itself while a picture shows. */
    private void showBar(boolean on) {
        root.removeCallbacks(hideBar);
        if (!on && !state.equals("live")) return;
        bar.animate().cancel();
        if (on) {
            bar.setVisibility(View.VISIBLE);
            handle.setVisibility(View.INVISIBLE);
            bar.animate().alpha(1f).translationY(0).setDuration(240).setInterpolator(EASE).withEndAction(null);
            root.postDelayed(hideBar, BAR_FOR_MS);
        } else {
            bar.animate().alpha(0f).translationY(-bar.getHeight() / 3f).setDuration(180).withEndAction(() -> {
                bar.setVisibility(View.INVISIBLE);
                handle.setVisibility(View.VISIBLE);
            });
        }
    }

    @SuppressWarnings("deprecation")
    private WindowInsets inset(View view, WindowInsets insets) {
        int left = insets.getStableInsetLeft();
        int top = 0;
        int right = insets.getStableInsetRight();
        if (insets.getDisplayCutout() != null) {
            left = Math.max(left, insets.getDisplayCutout().getSafeInsetLeft());
            top = insets.getDisplayCutout().getSafeInsetTop();
            right = Math.max(right, insets.getDisplayCutout().getSafeInsetRight());
        }
        bar.setPadding(look.dp(8) + left, look.dp(8) + top, look.dp(8) + right, look.dp(24));
        ((FrameLayout.LayoutParams) handle.getLayoutParams()).topMargin = top;
        handle.requestLayout();
        // The keyboard is far taller than any bar.
        int below = Build.VERSION.SDK_INT >= 30 ? insets.getInsets(WindowInsets.Type.ime()).bottom : insets.getSystemWindowInsetBottom();
        boolean typing = below > look.dp(100);
        keyRow.setVisibility(typing ? View.VISIBLE : View.GONE);
        ((FrameLayout.LayoutParams) keyRow.getLayoutParams()).bottomMargin = typing ? below : 0;
        keyRow.requestLayout();
        screen.cover(typing ? below + look.dp(56) : 0);
        return insets;
    }

    @SuppressWarnings("deprecation")
    private void fullScreen() {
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
        if (hasFocus && root != null) fullScreen();
    }

    /** The volume buttons turn the PC's volume, and a keyboard plugged into the phone types there. */
    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int code = event.getKeyCode();
        if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN) {
            if (event.getAction() == KeyEvent.ACTION_DOWN) keys.key(code == KeyEvent.KEYCODE_VOLUME_UP ? "volume-up" : "volume-down");
            return true;
        }
        // Without a picture the keys choose among the buttons here.
        return state.equals("live") && keys.pressed(event) || super.dispatchKeyEvent(event);
    }
}
