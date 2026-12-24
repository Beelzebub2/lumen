package dev.lumen.screencast.remote;

import android.annotation.SuppressLint;
import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.RippleDrawable;
import android.content.res.ColorStateList;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.SystemClock;
import android.text.InputType;
import android.text.TextUtils;
import android.view.Choreographer;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.WindowInsets;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import dev.lumen.screencast.Bridge;
import dev.lumen.screencast.R;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.Map;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * This phone as a linked PC's mouse, keyboard, slide clicker and media remote. An Android window of its own rather
 * than one of libLumen.so's screens, because the phone's keyboard writes only into Android's own views.
 */
public final class RemoteActivity extends Activity {

    private static final String PC = "pc";

    private static final int BACKGROUND = 0xFF0E0D0B;
    private static final int SURFACE = 0xFF171613;
    private static final int RAISED = 0xFF201E1A;
    private static final int HAIRLINE = 0xFF2E2B26;
    private static final int TEXT = 0xFFF4F1EA;
    private static final int MUTED = 0xFFABA69C;
    private static final int AMBER = 0xFFEDB86F;
    private static final int ON_AMBER = 0xFF2B1C08;

    private static final long LOOK_EVERY_MS = 700;

    /** The keys a phone's keyboard lacks. */
    private static final String[][] KEYS = {
        { "Esc", "escape" }, { "Tab", "tab" }, { "Ctrl", null }, { "Alt", null }, { "Shift", null }, { "Super", null },
        { "←", "left" }, { "↑", "up" }, { "↓", "down" }, { "→", "right" }, { "Del", "delete" }, { "Home", "home" }, { "End", "end" },
    };

    private static final Map<Integer, String> HARDWARE = new HashMap<>();

    static {
        HARDWARE.put(KeyEvent.KEYCODE_ENTER, "enter");
        HARDWARE.put(KeyEvent.KEYCODE_NUMPAD_ENTER, "enter");
        HARDWARE.put(KeyEvent.KEYCODE_DEL, "backspace");
        HARDWARE.put(KeyEvent.KEYCODE_FORWARD_DEL, "delete");
        HARDWARE.put(KeyEvent.KEYCODE_TAB, "tab");
        HARDWARE.put(KeyEvent.KEYCODE_ESCAPE, "escape");
        HARDWARE.put(KeyEvent.KEYCODE_DPAD_UP, "up");
        HARDWARE.put(KeyEvent.KEYCODE_DPAD_DOWN, "down");
        HARDWARE.put(KeyEvent.KEYCODE_DPAD_LEFT, "left");
        HARDWARE.put(KeyEvent.KEYCODE_DPAD_RIGHT, "right");
        HARDWARE.put(KeyEvent.KEYCODE_MOVE_HOME, "home");
        HARDWARE.put(KeyEvent.KEYCODE_MOVE_END, "end");
        HARDWARE.put(KeyEvent.KEYCODE_PAGE_UP, "page-up");
        HARDWARE.put(KeyEvent.KEYCODE_PAGE_DOWN, "page-down");
        for (int key = 0; key < 12; key++) HARDWARE.put(KeyEvent.KEYCODE_F1 + key, "f" + (key + 1));
    }

    private final Handler main = new Handler(Looper.getMainLooper());
    private final Runnable look = this::look;
    private final Set<String> held = new LinkedHashSet<>();
    private final Map<String, TextView> holders = new HashMap<>();
    private final Map<String, TextView> tabs = new HashMap<>();
    private final Map<String, View> pages = new HashMap<>();
    private String pc;
    private String shown = "pad";
    private TextView title;
    private TextView status;
    private Pad pad;
    private View keyRow;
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
        getWindow().setStatusBarColor(BACKGROUND);
        getWindow().setNavigationBarColor(BACKGROUND);
        getWindow().addFlags(android.view.WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        LinearLayout root = column();
        root.setBackgroundColor(BACKGROUND);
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
        LinearLayout bar = row();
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
        look();
    }

    @Override
    protected void onPause() {
        main.removeCallbacks(look);
        if (pad != null) pad.release();
        super.onPause();
    }

    /** Reads now and then what the PC is up to, and whether it still listens. */
    private void look() {
        main.removeCallbacks(look);
        main.postDelayed(look, LOOK_EVERY_MS);
        String now = Bridge.remoteState(pc);
        if (now == null) now = "";
        if (now.equals(state) && !state.isEmpty()) return;
        state = now;
        if (now.isEmpty()) {
            status.setText(R.string.remote_away);
            status.setTextColor(AMBER);
            return;
        }
        try {
            JSONObject about = new JSONObject(now);
            title.setText(about.getString("name"));
            status.setText(R.string.remote_ready);
            status.setTextColor(MUTED);
            player = about.optJSONObject("player");
            showSong();
            showCommands(about.optJSONArray("commands"));
        } catch (JSONException e) {
            status.setText(R.string.remote_away);
        }
    }

    private View header() {
        LinearLayout bar = row();
        bar.setGravity(Gravity.CENTER_VERTICAL);
        TextView back = button("‹", getString(R.string.remote_back), view -> finish());
        back.setTextSize(26);
        bar.addView(back, new LinearLayout.LayoutParams(dp(44), dp(44)));
        LinearLayout texts = column();
        title = text("", 18, TEXT);
        title.setTypeface(null, android.graphics.Typeface.BOLD);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.END);
        status = text("", 13, MUTED);
        texts.addView(title);
        texts.addView(status);
        LinearLayout.LayoutParams rest = new LinearLayout.LayoutParams(0, -2, 1);
        rest.leftMargin = dp(12);
        bar.addView(texts, rest);
        TextView keyboard = button(getString(R.string.remote_keyboard), null, view -> pad.keyboard());
        bar.addView(keyboard, new LinearLayout.LayoutParams(-2, dp(44)));
        return bar;
    }

    private View padPage() {
        LinearLayout page = column();
        pad = new Pad(this);
        page.addView(pad, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout buttons = row();
        buttons.addView(mouse(R.string.remote_left, PadGestures.LEFT), wide());
        buttons.addView(gap());
        buttons.addView(mouse(R.string.remote_right, PadGestures.RIGHT), wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(56));
        under.topMargin = dp(10);
        page.addView(buttons, under);
        HorizontalScrollView keys = new HorizontalScrollView(this);
        keys.setHorizontalScrollBarEnabled(false);
        LinearLayout row = row();
        for (String[] key : KEYS) {
            TextView button = button(key[0], null, view -> {
                if (key[1] == null) {
                    hold(key[0].toLowerCase(java.util.Locale.ROOT));
                } else {
                    key(key[1]);
                }
            });
            if (key[1] == null) holders.put(key[0].toLowerCase(java.util.Locale.ROOT), button);
            LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(-2, dp(44));
            place.rightMargin = dp(8);
            row.addView(button, place);
        }
        keys.addView(row);
        LinearLayout.LayoutParams last = new LinearLayout.LayoutParams(-1, dp(44));
        last.topMargin = dp(10);
        page.addView(keys, last);
        keyRow = keys;
        return page;
    }

    /** A mouse button: held for as long as the finger is on it, so the other hand can drag. */
    @SuppressLint("ClickableViewAccessibility")
    private View mouse(int label, String button) {
        TextView view = button(getString(label), null, null);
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
        LinearLayout page = column();
        LinearLayout turn = row();
        turn.addView(large(R.string.remote_previous_slide, false, "page-up"), new LinearLayout.LayoutParams(0, -1, 1));
        turn.addView(gap());
        turn.addView(large(R.string.remote_next_slide, true, "page-down"), new LinearLayout.LayoutParams(0, -1, 2));
        page.addView(turn, new LinearLayout.LayoutParams(-1, 0, 1));
        LinearLayout ends = row();
        ends.addView(large(R.string.remote_start_slides, false, "f5"), wide());
        ends.addView(gap());
        ends.addView(large(R.string.remote_end_slides, false, "escape"), wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(56));
        under.topMargin = dp(10);
        page.addView(ends, under);
        TextView note = text(getString(R.string.remote_slides_note), 13, MUTED);
        note.setPadding(dp(4), dp(10), dp(4), 0);
        page.addView(note);
        return page;
    }

    private View mediaPage() {
        LinearLayout page = column();
        page.setGravity(Gravity.CENTER_VERTICAL);
        song = text("", 18, TEXT);
        song.setGravity(Gravity.CENTER);
        song.setPadding(dp(12), 0, dp(12), dp(24));
        page.addView(song, new LinearLayout.LayoutParams(-1, -2));
        LinearLayout skip = row();
        skip.addView(button(getString(R.string.remote_previous), null, view -> media("previous")), wide());
        skip.addView(gap());
        play = button(getString(R.string.remote_play), null, view -> media(null));
        skip.addView(play, wide());
        skip.addView(gap());
        skip.addView(button(getString(R.string.remote_next), null, view -> media("next")), wide());
        page.addView(skip, new LinearLayout.LayoutParams(-1, dp(72)));
        LinearLayout volume = row();
        volume.addView(large(R.string.remote_quieter, false, "volume-down"), wide());
        volume.addView(gap());
        volume.addView(large(R.string.remote_mute, false, "mute"), wide());
        volume.addView(gap());
        volume.addView(large(R.string.remote_louder, false, "volume-up"), wide());
        LinearLayout.LayoutParams under = new LinearLayout.LayoutParams(-1, dp(72));
        under.topMargin = dp(10);
        page.addView(volume, under);
        showSong();
        return page;
    }

    private View commandsPage() {
        ScrollView scroll = new ScrollView(this);
        commands = column();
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
            commands.addView(button(command.optString("name"), null, view -> say(json("type", "run", "id", id))), place);
        }
        if (commands.getChildCount() == 0) {
            TextView none = text(getString(R.string.remote_no_commands), 15, MUTED);
            none.setPadding(dp(4), dp(12), dp(4), 0);
            commands.addView(none);
        }
    }

    private void page(ViewGroup body, String name, View page) {
        pages.put(name, page);
        body.addView(page, new android.widget.FrameLayout.LayoutParams(-1, -1));
    }

    private void tab(LinearLayout bar, String name, int label) {
        TextView tab = button(getString(label), null, view -> show(name));
        tab.setTextSize(14);
        tab.setPadding(dp(4), 0, dp(4), 0);
        if (bar.getChildCount() > 0) bar.addView(gap());
        bar.addView(tab, wide());
        tabs.put(name, tab);
    }

    private void show(String name) {
        shown = name;
        for (Map.Entry<String, View> page : pages.entrySet()) page.getValue().setVisibility(page.getKey().equals(name) ? View.VISIBLE : View.GONE);
        for (Map.Entry<String, TextView> tab : tabs.entrySet()) {
            light(tab.getValue(), tab.getKey().equals(name));
            tab.getValue().setSelected(tab.getKey().equals(name));
        }
        if (!name.equals("pad")) getSystemService(InputMethodManager.class).hideSoftInputFromWindow(title.getWindowToken(), 0);
    }

    // What goes to the PC.

    private static String json(Object... pairs) {
        JSONObject json = new JSONObject();
        try {
            for (int index = 0; index < pairs.length; index += 2) json.put((String) pairs[index], pairs[index + 1]);
        } catch (JSONException impossible) {
            return "{}";
        }
        return json.toString();
    }

    private void say(String json) {
        Bridge.remote(pc, json);
    }

    private void press(String button, boolean down) {
        pad.flush();
        say(json("type", "remote", "do", "button", "button", button, "down", down));
    }

    private void key(String name) {
        say(json("type", "remote", "do", "key", "key", name, "with", new JSONArray(held)));
        for (String key : new String[] { "ctrl", "alt", "shift", "super" }) if (held.contains(key)) hold(key);
    }

    private void type(String text) {
        // With Ctrl held, letters are shortcuts.
        boolean shortcut = held.contains("ctrl") || held.contains("alt") || held.contains("super");
        if (shortcut && text.length() == 1) {
            key(text.toLowerCase(java.util.Locale.ROOT));
        } else {
            say(json("type", "remote", "do", "type", "text", text));
        }
    }

    /** Ctrl and the like stay held for the next key. */
    private void hold(String key) {
        if (!held.remove(key)) held.add(key);
        light(holders.get(key), held.contains(key));
    }

    /** Tells the player shown, or presses the PC's media keys when none is. Null plays or pauses. */
    private void media(String action) {
        String what = action != null ? action : player != null && player.optBoolean("playing") ? "pause" : "play";
        if (player == null) {
            key(action == null ? "play-pause" : action);
        } else {
            say(json("type", "media-do", "player", player.optString("id"), "action", what));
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
        if (down && !event.isSystem() && !shown.equals("commands")) {
            String name = HARDWARE.get(code);
            if (name != null) {
                with(event, name);
                return true;
            }
            int letter = event.getUnicodeChar(event.getMetaState() & ~(KeyEvent.META_CTRL_MASK | KeyEvent.META_ALT_LEFT_ON | KeyEvent.META_META_MASK));
            if (letter > 32 && (letter & android.view.KeyCharacterMap.COMBINING_ACCENT) == 0 || letter == ' ') {
                String text = new String(Character.toChars(letter));
                if (event.isCtrlPressed() || event.isMetaPressed()) {
                    with(event, text.toLowerCase(java.util.Locale.ROOT));
                } else {
                    type(text);
                }
                return true;
            }
        }
        return super.dispatchKeyEvent(event);
    }

    private void with(KeyEvent event, String name) {
        JSONArray with = new JSONArray(held);
        if (event.isCtrlPressed()) with.put("ctrl");
        if (event.isAltPressed()) with.put("alt");
        if (event.isShiftPressed()) with.put("shift");
        if (event.isMetaPressed()) with.put("super");
        say(json("type", "remote", "do", "key", "key", name, "with", with));
    }

    // Views.

    private int dp(float points) {
        return Math.round(points * getResources().getDisplayMetrics().density);
    }

    private LinearLayout row() {
        return new LinearLayout(this);
    }

    private LinearLayout column() {
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        return column;
    }

    private static LinearLayout.LayoutParams wide() {
        return new LinearLayout.LayoutParams(0, -1, 1);
    }

    private View gap() {
        View gap = new View(this);
        gap.setLayoutParams(new LinearLayout.LayoutParams(dp(8), 1));
        return gap;
    }

    private TextView text(String text, float size, int color) {
        TextView view = new TextView(this);
        view.setText(text);
        view.setTextSize(size);
        view.setTextColor(color);
        return view;
    }

    private TextView button(String label, String description, View.OnClickListener pressed) {
        TextView button = text(label, 15, TEXT);
        button.setGravity(Gravity.CENTER);
        button.setPadding(dp(16), 0, dp(16), 0);
        button.setSingleLine();
        button.setEllipsize(TextUtils.TruncateAt.END);
        button.setFocusable(true);
        button.setClickable(true);
        if (description != null) button.setContentDescription(description);
        button.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo info) {
                super.onInitializeAccessibilityNodeInfo(host, info);
                info.setClassName("android.widget.Button");
            }
        });
        if (pressed != null) button.setOnClickListener(pressed);
        light(button, false);
        return button;
    }

    private View large(int label, boolean lit, String key) {
        TextView button = button(getString(label), null, view -> {
            view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY);
            key(key);
        });
        button.setTextSize(17);
        light(button, lit);
        return button;
    }

    private void light(TextView button, boolean on) {
        GradientDrawable shape = new GradientDrawable();
        shape.setCornerRadius(dp(15));
        shape.setColor(on ? AMBER : RAISED);
        if (!on) shape.setStroke(dp(1), HAIRLINE);
        button.setTextColor(on ? ON_AMBER : TEXT);
        button.setBackground(new RippleDrawable(ColorStateList.valueOf(0x30FFFFFF), shape, null));
    }

    /** The touchpad, which the phone's keyboard also writes into. */
    @SuppressLint("ViewConstructor")
    private final class Pad extends View implements PadGestures.Pad, Typed.Keys {

        private final PadGestures gestures = new PadGestures(this, 8);
        private final Typed typed = new Typed(this);
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final float density = getResources().getDisplayMetrics().density;
        private final Runnable rest = () -> gestures.rested(SystemClock.uptimeMillis());
        private float moveX;
        private float moveY;
        private float scrollX;
        private float scrollY;
        private boolean waiting;

        Pad(Context context) {
            super(context);
            GradientDrawable shape = new GradientDrawable();
            shape.setCornerRadius(24 * density);
            shape.setColor(SURFACE);
            shape.setStroke(Math.round(density), HAIRLINE);
            setBackground(shape);
            setFocusable(true);
            setFocusableInTouchMode(true);
            setContentDescription(getString(R.string.remote_pad));
        }

        @Override
        protected void onDraw(Canvas canvas) {
            paint.setColor(MUTED);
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
        public void type(String text) {
            RemoteActivity.this.type(text);
        }

        @Override
        public void key(String name) {
            RemoteActivity.this.key(name);
        }

        void keyboard() {
            show("pad");
            requestFocus();
            InputMethodManager keyboard = getSystemService(InputMethodManager.class);
            if (!keyboard.showSoftInput(this, 0)) keyboard.toggleSoftInput(InputMethodManager.SHOW_FORCED, 0);
        }

        @Override
        public boolean onCheckIsTextEditor() {
            return true;
        }

        @Override
        public InputConnection onCreateInputConnection(EditorInfo about) {
            about.inputType = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
            // The keyboard learns nothing from what is typed on a PC, which may be a password.
            about.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
                | EditorInfo.IME_ACTION_NONE;
            typed.finish();
            return new BaseInputConnection(this, false) {
                @Override
                public boolean setComposingText(CharSequence text, int cursor) {
                    typed.compose(text);
                    return true;
                }

                @Override
                public boolean commitText(CharSequence text, int cursor) {
                    typed.commit(text);
                    return true;
                }

                @Override
                public boolean finishComposingText() {
                    typed.finish();
                    return true;
                }

                @Override
                public boolean deleteSurroundingText(int before, int after) {
                    typed.delete(before);
                    for (int left = after; left > 0; left--) RemoteActivity.this.key("delete");
                    return true;
                }

                @Override
                public boolean deleteSurroundingTextInCodePoints(int before, int after) {
                    return deleteSurroundingText(before, after);
                }

                @Override
                public boolean performEditorAction(int action) {
                    RemoteActivity.this.key("enter");
                    return true;
                }
            };
        }
    }
}
