package dev.lumen.screencast.remote;

import android.content.Context;
import android.view.KeyCharacterMap;
import android.view.KeyEvent;
import android.view.View;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** A PC's keyboard on this phone: the keys a phone lacks, Ctrl and the like held for the next one, and plugged-in keyboards. */
final class PcKeys implements Typed.Keys {

    /** Where keys go, as the link writes them. */
    interface Line {
        void say(String json);
    }

    /** The keys a phone's keyboard lacks. Those without a name are held for the next one. */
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

    private final Look look;
    private final Line line;
    private final Set<String> held = new LinkedHashSet<>();
    private final Map<String, TextView> holders = new HashMap<>();

    PcKeys(Look look, Line line) {
        this.look = look;
        this.line = line;
    }

    /** The keys in a row that scrolls sideways. */
    View row(Context context) {
        HorizontalScrollView keys = new HorizontalScrollView(context);
        keys.setHorizontalScrollBarEnabled(false);
        LinearLayout row = look.row();
        for (String[] key : KEYS) {
            String holds = key[1] == null ? key[0].toLowerCase(Locale.ROOT) : null;
            TextView button = look.button(key[0], null, view -> {
                if (holds != null) {
                    hold(holds);
                } else {
                    key(key[1]);
                }
            });
            if (holds != null) holders.put(holds, button);
            LinearLayout.LayoutParams place = new LinearLayout.LayoutParams(-2, look.dp(44));
            place.rightMargin = look.dp(8);
            row.addView(button, place);
        }
        keys.addView(row);
        return keys;
    }

    static String json(Object... pairs) {
        JSONObject json = new JSONObject();
        try {
            for (int index = 0; index < pairs.length; index += 2) json.put((String) pairs[index], pairs[index + 1]);
        } catch (JSONException impossible) {
            return "{}";
        }
        return json.toString();
    }

    void button(String button, boolean down) {
        line.say(json("type", "remote", "do", "button", "button", button, "down", down));
    }

    @Override
    public void key(String name) {
        line.say(json("type", "remote", "do", "key", "key", name, "with", new JSONArray(held)));
        for (String key : new String[] { "ctrl", "alt", "shift", "super" }) if (held.contains(key)) hold(key);
    }

    @Override
    public void type(String text) {
        // With Ctrl held, letters are shortcuts.
        boolean shortcut = held.contains("ctrl") || held.contains("alt") || held.contains("super");
        if (shortcut && text.length() == 1) {
            key(text.toLowerCase(Locale.ROOT));
        } else {
            line.say(json("type", "remote", "do", "type", "text", text));
        }
    }

    /** Ctrl and the like stay held for the next key. */
    private void hold(String key) {
        if (!held.remove(key)) held.add(key);
        TextView holder = holders.get(key);
        if (holder == null) return;
        look.light(holder, held.contains(key));
        holder.setSelected(held.contains(key));
    }

    /** A key of a keyboard plugged into the phone. False when it is none for the PC. */
    boolean pressed(KeyEvent event) {
        if (event.getAction() != KeyEvent.ACTION_DOWN || event.isSystem()) return false;
        String name = HARDWARE.get(event.getKeyCode());
        if (name != null) {
            with(event, name);
            return true;
        }
        int letter = event.getUnicodeChar(event.getMetaState() & ~(KeyEvent.META_CTRL_MASK | KeyEvent.META_ALT_LEFT_ON | KeyEvent.META_META_MASK));
        if (letter < 32 || (letter & KeyCharacterMap.COMBINING_ACCENT) != 0) return false;
        String text = new String(Character.toChars(letter));
        if (event.isCtrlPressed() || event.isMetaPressed()) {
            with(event, text.toLowerCase(Locale.ROOT));
        } else {
            type(text);
        }
        return true;
    }

    private void with(KeyEvent event, String name) {
        JSONArray with = new JSONArray(held);
        if (event.isCtrlPressed()) with.put("ctrl");
        if (event.isAltPressed()) with.put("alt");
        if (event.isShiftPressed()) with.put("shift");
        if (event.isMetaPressed()) with.put("super");
        line.say(json("type", "remote", "do", "key", "key", name, "with", with));
    }
}
