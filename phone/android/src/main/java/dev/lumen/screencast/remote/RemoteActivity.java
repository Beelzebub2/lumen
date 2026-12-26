package dev.lumen.screencast.remote;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.drawable.GradientDrawable;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.TextUtils;
import android.view.Choreographer;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.R;
import java.util.HashMap;
import java.util.Map;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * This phone as a linked PC's mouse, keyboard, slide clicker and media remote. An Android window of its own rather
 * than one of libLumen.so's screens, because the phone's keyboard writes only into Android's own views.
 */
public final class RemoteActivity extends Activity {

    private static final String PC = "pc";

    private static final long LOOK_EVERY_MS = 700;

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable watch = this::watch;
    private final Look look = new Look(this);
    private final PcKeys keys = new PcKeys(look, this::say);
    private final Map<String, TextView> tabs = new HashMap<>();
    private final Map<String, View> pages = new HashMap<>();
    private String pc;
    private String shown = "pad";
    private TextView title;
    private TextView status;
    private Pad pad;
    private TextView song;
    private TextView play;
    private LinearLayout commands;
    private String state = "";
    private JSONObject player;

    /** Opens the remote for a saved PC, by its ID. */
    public static Intent open(Context context, String pc) {
        return new Intent(context, RemoteActivity.class).putExtra(PC, pc);
    }

    @Override
    protected void onCreate(Bundle saved) {
        super.onCreate(saved);
        pc = getIntent().getStringExtra(PC);
        if (pc == null) {
            finish();
            return;
        }
        getWindow().setStatusBarColor(Look.background());
        getWindow().setNavigationBarColor(Look.background());
        getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        LinearLayout root = look.column();
        root.setBackgroundColor(Look.background());
        root.setPadding(dp(16), dp(8), dp(16), dp(12));
        root.setOnApplyWindowInsetsListener((view, insets) -> {
            if (android.os.Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets bars = insets.getInsets(WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout() | WindowInsets.Type.ime());
                view.setPadding(dp(16) + bars.left, dp(8) + bars.top, dp(16) + bars.right, dp(12) + bars.bottom);
            } else {
                view.setPadding(dp(16) + insets.getSystemWindowInsetLeft(), dp(8) + insets.getSystemWindowInsetTop(),
                    dp(16) + insets.getSystemWindowInsetRight(), dp(12) + insets.getSystemWindowInsetBottom());
            }
            return insets;
        });
        root.addView(header(), new LinearLayout.LayoutParams(-1, dp(56)));
        android.widget.FrameLayout body = new android.widget.FrameLayout(this);
        page(body, "pad", padPage());
        page(body, "slides", slidesPage());
        page(body, "media", mediaPage());
        page(body, "commands", commandsPage());
        root.addView(body, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout bar = look.row();
        tab(bar, "pad", R.string.remote_pad);
        tab(bar, "slides", R.string.remote_slides);
        tab(bar, "media", R.string.remote_media);
        tab(bar, "commands", R.string.remote_commands);
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(52));
        under.topMargin = dp(12);
        root.addView(bar, under);
        setContentView(root);
        if (android.os.Build.VERSION.SDK_INT >= 30) getWindow().setDecorFitsSystemWindows(false);
        show("pad");
    }

    @Override
    protected void onResume() {
        super.onResume();
        watch();
    }

    @Override
    protected void onPause() {
        main.removeCallbacks(watch);
        if (pad != null) pad.release();
        super.onPause();
    }

    /** Reads now and then what the PC is up to, and whether it still listens. */
    private void watch() {
        main.removeCallbacks(watch);
        main.postDelayed(watch, LOOK_EVERY_MS);
        String now = Bridge.remoteState(pc);
        if (now == null) now = "";
        if (now.equals(state) && !state.isEmpty()) return;
        state = now;
        if (now.isEmpty()) {
            status.setText(R.string.remote_away);
            status.setTextColor(Look.AMBER);
            return;
        }
        try {
            JSONObject about = new JSONObject(now);
            title.setText(about.getString("name"));
            status.setText(R.string.remote_ready);
            status.setTextColor(Look.MUTED);
            player = about.optJSONObject("player");
            showSong();
            showCommands(about.optJSONArray("commands"));
        } catch (JSONException e) {
            status.setText(R.string.remote_away);
        }
    }

    private View header() {
        LinearLayout bar = look.row();
        bar.setGravity(Gravity.CENTER_VERTICAL);
        TextView back = look.button("‹", getString(R.string.remote_back), view -> finish());
        back.setTextSize(26);
        bar.addView(back, new LinearLayout.LayoutParams(dp(44), dp(44)));
        LinearLayout texts = look.column();
        title = look.text("", 18, Look.TEXT);
        title.setTypeface(null, android.graphics.Typeface.BOLD);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        status = look.text("", 13, Look.MUTED);
        texts.addView(title);
        texts.addView(status);
        LinearLayout.LayoutParams rest = new LinearLayout.LayoutParams(0, -2, 1);
        rest.leftMargin = dp(12);
        bar.addView(texts, rest);
        TextView keyboard = look.button(getString(R.string.remote_keyboard), null, view -> pad.keyboard());
        bar.addView(keyboard, new LinearLayout.LayoutParams(-2, dp(44)));
        return bar;
    }

    private View padPage() {
        LinearLayout page = look.column();
        pad = new Pad(this);
        page.addView(pad, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout buttons = look.row();
        buttons.addView(mouse(R.string.remote_left, PadGestures.LEFT), Look.wide());
        buttons.addView(look.gap());
        buttons.addView(mouse(R.string.remote_right, PadGestures.RIGHT), Look.wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(56));
        under.topMargin = dp(10);
        page.addView(buttons, under);
        LinearLayout.LayoutParams last = new LinearLayout.LayoutParams(-1, dp(44));
        last.topMargin = dp(10);
        page.addView(keys.row(this), last);
        return page;
    }

    /** A mouse button: held for as long as the finger is on it, so the other hand can drag. */
    @SuppressLint("ClickableViewAccessibility")
    private View mouse(int label, String button) {
        TextView view = look.button(getString(label), null, null);
        view.setOnTouchListener((touched, event) -> {
            int action = event.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN) {
                touched.setPressed(true);
                press(button, true);
            } else if (action == MotionEvent.ACTION_UP || action == MotionEvent.ACTION_CANCEL) {
                touched.setPressed(false);
                press(button, false);
            }
            return true;
        });
        view.setOnClickListener(clicked -> {
            // TalkBack clicks without touching.
            press(button, true);
            press(button, false);
        });
        return view;
    }

    private View slidesPage() {
        LinearLayout page = look.column();
        LinearLayout turn = look.row();
        turn.addView(large(R.string.remote_previous_slide, false, "page-up"), new LinearLayout.LayoutParams(0, -1, 1));
        turn.addView(look.gap());
        turn.addView(large(R.string.remote_next_slide, true, "page-down"), new LinearLayout.LayoutParams(0, -1, 2));
        page.addView(turn, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout ends = look.row();
        ends.addView(large(R.string.remote_start_slides, false, "f5"), Look.wide());
        ends.addView(look.gap());
        ends.addView(large(R.string.remote_end_slides, false, "escape"), Look.wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(56));
        under.topMargin = dp(10);
        page.addView(ends, under);
        TextView note = look.text(getString(R.string.remote_slides_note), 13, Look.MUTED);
        note.setPadding(dp(4), dp(10), dp(4), 0);
        page.addView(note);
        return page;
    }

    private View mediaPage() {
        LinearLayout page = look.column();
        page.setGravity(Gravity.CENTER_VERTICAL);
        song = look.text("", 18, Look.TEXT);
        song.setGravity(Gravity.CENTER);
        song.setPadding(dp(12), 0, dp(12), dp(24));
        page.addView(song, new LinearLayout.LayoutParams(-1, -2));
        LinearLayout skip = look.row();
        skip.addView(look.button(getString(R.string.remote_previous), null, view -> media("previous")), Look.wide());
        skip.addView(look.gap());
        play = look.button(getString(R.string.remote_play), null, view -> media(null));
        skip.addView(play, Look.wide());
        skip.addView(look.gap());
        skip.addView(look.button(getString(R.string.remote_next), null, view -> media("next")), Look.wide());
        page.addView(skip, new LinearLayout.LayoutParams(-1, dp(72)));
        LinearLayout volume = look.row();
        volume.addView(large(R.string.remote_quieter, false, "volume-down"), Look.wide());
        volume.addView(look.gap());
        volume.addView(large(R.string.remote_mute, false, "mute"), Look.wide());
        volume.addView(look.gap());
        volume.addView(large(R.string.remote_louder, false, "volume-up"), Look.wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(72));
        under.topMargin = dp(10);
        page.addView(volume, under);
        showSong();
        return page;
    }

    private View commandsPage() {
        ScrollView scroll = new ScrollView(this);
        commands = look.column();
        scroll.addView(commands);
        showCommands(null);
        return scroll;
    }

    private void showSong() {
        String name = player == null ? "" : player.optString("title");
        String artist = player == null ? "" : player.optString("artist");
        song.setText(name.isEmpty() ? getString(R.string.remote_nothing_plays) : artist.isEmpty() ? name : name + "\n" + artist);
        play.setText(player != null && player.optBoolean("playing") ? R.string.remote_pause : R.string.remote_play);
    }

    private void showCommands(JSONArray list) {
        commands.removeAllViews();
        for (int index = 0; list != null && index < list.length(); index++) {
            JSONObject command = list.optJSONObject(index);
            if (command == null) continue;
            String id = command.optString("id");
            LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(-1, dp(56));
            place.bottomMargin = dp(8);
            commands.addView(look.button(command.optString("name"), null, view -> say(PcKeys.json("type", "run", "id", id))), place);
        }
        if (commands.getChildCount() == 0) {
            TextView none = look.text(getString(R.string.remote_no_commands), 15, Look.MUTED);
            none.setPadding(dp(4), dp(12), dp(4), 0);
            commands.addView(none);
        }
    }

    private void page(ViewGroup body, String name, View page) {
        pages.put(name, page);
        body.addView(page, new android.widget.FrameLayout.LayoutParams(-1, -1));
    }

    private void tab(LinearLayout bar, String name, int label) {
        TextView tab = look.button(getString(label), null, view -> show(name));
        tab.setTextSize(14);
        tab.setPadding(dp(4), 0, dp(4), 0);
        if (bar.getChildCount() > 0) bar.addView(look.gap());
        bar.addView(tab, Look.wide());
        tabs.put(name, tab);
    }

    private void show(String name) {
        shown = name;
        for (Map.Entry<String, View> page : pages.entrySet()) page.getValue().setVisibility(page.getKey().equals(name) ? View.VISIBLE : View.GONE);
        for (Map.Entry<String, TextView> tab : tabs.entrySet()) {
            look.light(tab.getValue(), tab.getKey().equals(name));
            tab.getValue().setSelected(tab.getKey().equals(name));
        }
        if (!name.equals("pad")) pad.hideKeyboard();
    }

    // What goes to the PC.

    private void say(String json) {
        Bridge.remote(pc, json);
    }

    private void press(String button, boolean down) {
        pad.flush();
        keys.button(button, down);
    }

    private void key(String name) {
        keys.key(name);
    }

    /** Tells the player shown, or presses the PC's media keys when none is. Null plays or pauses. */
    private void media(String action) {
        String what = action != null ? action : player != null && player.optBoolean("playing") ? "pause" : "play";
        if (player == null) {
            key(action == null ? "play-pause" : action);
        } else {
            say(PcKeys.json("type", "media-do", "player", player.optString("id"), "action", what));
        }
    }

    // The phone's own keys, and those of a keyboard plugged into it.

    @Override
    public boolean dispatchKeyEvent(KeyEvent event) {
        int code = event.getKeyCode();
        boolean down = event.getAction() == KeyEvent.ACTION_DOWN;
        if (code == KeyEvent.KEYCODE_VOLUME_UP || code == KeyEvent.KEYCODE_VOLUME_DOWN) {
            boolean up = code == KeyEvent.KEYCODE_VOLUME_UP;
            if (down && shown.equals("slides")) {
                if (event.getRepeatCount() == 0) key(up ? "page-up" : "page-down");
            } else if (down) {
                key(up ? "volume-up" : "volume-down");
            }
            return true;
        }
        if (!shown.equals("commands") && keys.pressed(event)) return true;
        return super.dispatchKeyEvent(event);
    }

    // Views.

    private int dp(float points) {
        return look.dp(points);
    }

    private View large(int label, boolean lit, String key) {
        TextView button = look.button(getString(label), null, view -> {
            view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
            key(key);
        });
        button.setTextSize(17);
        look.light(button, lit);
        return button;
    }

    /** The touchpad, which the phone's keyboard also writes into. */
    @SuppressLint("ViewConstructor")
    private final class Pad extends TypingView implements PadGestures.Pad {

        private final PadGestures gestures = new PadGestures(this, 8);
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float density = getResources().getDisplayMetrics().density;
        private final Runnable rest = () -> gestures.rested(SystemClock.uptimeMillis());
        private float moveX;
        private float moveY;
        private float scrollX;
        private float scrollY;
        private boolean waiting;

        Pad(Context context) {
            super(context, keys);
            GradientDrawable shape = new GradientDrawable();
            shape.setCornerRadius(24 * density);
            shape.setColor(Look.SURFACE);
            shape.setStroke(Math.round(density), Look.HAIRLINE);
            setBackground(shape);
            setContentDescription(getString(R.string.remote_pad));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            paint.setColor(Look.MUTED);
            paint.setTextSize(14 * getResources().getDisplayMetrics().scaledDensity);
            paint.setTextAlign(Paint.Align.CENTER);
            float line = paint.getFontSpacing() * 1.25f;
            String[] lines = getString(R.string.remote_hint).split("\n");
            float top = getHeight() / 2f - line * (lines.length - 1) / 2f;
            for (String text : lines) {
                canvas.drawText(text, getWidth() / 2f, top, paint);
                top += line;
            }
        }

        @SuppressLint("ClickableViewAccessibility")
        @Override
        public boolean onTouchEvent(MotionEvent event) {
            long now = event.getEventTime();
            switch (event.getActionMasked()) {
                case MotionEvent.ACTION_DOWN:
                    requestUnbufferedDispatch(event);
                    gestures.down(event.getX() / density, event.getY() / density, now);
                    removeCallbacks(rest);
                    postDelayed(rest, PadGestures.HOLD_MS + 5);
                    break;
                case MotionEvent.ACTION_POINTER_DOWN:
                    middle(event, -1, true, now);
                    break;
                case MotionEvent.ACTION_POINTER_UP:
                    middle(event, event.getActionIndex(), true, now);
                    break;
                case MotionEvent.ACTION_MOVE:
                    middle(event, -1, false, now);
                    break;
                case MotionEvent.ACTION_UP:
                    removeCallbacks(rest);
                    gestures.up(now);
                    break;
                case MotionEvent.ACTION_CANCEL:
                    release();
                    break;
                default:
            }
            return true;
        }

        private void middle(MotionEvent event, int without, boolean changed, long now) {
            float x = 0;
            float y = 0;
            int count = 0;
            for (int finger = 0; finger < event.getPointerCount(); finger++) {
                if (finger == without) continue;
                x += event.getX(finger);
                y += event.getY(finger);
                count++;
            }
            x /= count * density;
            y /= count * density;
            if (changed) {
                gestures.fingers(count, x, y);
            } else {
                gestures.move(x, y, now);
            }
        }

        void release() {
            removeCallbacks(rest);
            gestures.cancel();
        }

        /** Moves are sent once a picture: a finger reports many more. */
        private void soon() {
            if (waiting) return;
            waiting = true;
            Choreographer.getInstance().postFrameCallback(time -> flush());
        }

        void flush() {
            waiting = false;
            if (moveX != 0 || moveY != 0) Bridge.remoteMove(pc, moveX, moveY, false);
            if (scrollX != 0 || scrollY != 0) Bridge.remoteMove(pc, scrollX, scrollY, true);
            moveX = moveY = scrollX = scrollY = 0;
        }

        @Override
        public void move(float dx, float dy) {
            moveX += dx;
            moveY += dy;
            soon();
        }

        @Override
        public void scroll(float dx, float dy) {
            scrollX += dx;
            scrollY += dy;
            soon();
        }

        @Override
        public void button(String button, boolean down) {
            press(button, down);
        }

        @Override
        public void held() {
            performHapticFeedback(HapticFeedbackConstants.LONG_PRESS);
        }

        @Override
        void keyboard() {
            show("pad");
            super.keyboard();
        }
    }
}
