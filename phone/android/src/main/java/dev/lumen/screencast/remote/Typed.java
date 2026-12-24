package dev.lumen.screencast.remote;

/**
 * What a phone's keyboard writes, turned into keys for a PC. Keyboards rewrite the word being typed as they guess it;
 * the PC gets that as backspaces and new letters. Plain Java, so that it is tested without a phone.
 */
public final class Typed {

    /** What the PC gets. */
    public interface Keys {
        void type(String text);

        void key(String name);
    }

    private final Keys keys;
    /** The word the keyboard may still rewrite, as the PC has it. */
    private String word = "";

    public Typed(Keys keys) {
        this.keys = keys;
    }

    /** The word being typed is this now. */
    public void compose(CharSequence text) {
        replace(text.toString());
    }

    /** This is typed for good, in place of the word being typed. */
    public void commit(CharSequence text) {
        replace(text.toString());
        word = "";
    }

    /** The word stays as it is. */
    public void finish() {
        word = "";
    }

    /** The keyboard deletes letters before the cursor. */
    public void delete(int count) {
        word = word.substring(0, Math.max(0, word.length() - count));
        for (int left = count; left > 0; left--) keys.key("backspace");
    }

    private void replace(String text) {
        int same = 0;
        while (same < word.length() && same < text.length() && word.charAt(same) == text.charAt(same)) same++;
        // Never half of an emoji.
        if (same > 0 && Character.isHighSurrogate(text.charAt(same - 1))) same--;
        for (int left = word.codePointCount(same, word.length()); left > 0; left--) keys.key("backspace");
        String rest = text.substring(same);
        int start = 0;
        for (int at = rest.indexOf('\n'); at >= 0; at = rest.indexOf('\n', start)) {
            if (at > start) keys.type(rest.substring(start, at));
            keys.key("enter");
            start = at + 1;
        }
        if (start < rest.length()) keys.type(rest.substring(start));
        word = text;
    }
}
