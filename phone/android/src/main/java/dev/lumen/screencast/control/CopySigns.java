package dev.lumen.screencast.control;

import java.lang.Character.UnicodeScript;
import java.util.Locale;

/**
 * Tells from what the screen says that something was copied: a button called Copy, or a message like "Copied to
 * clipboard". A wrong guess is harmless, since a clipboard that did not change is not sent again.
 */
final class CopySigns {

    /** Copy, in the languages apps speak. That isn't always the phone's. */
    private static final String[] COPY = {
        "copy", "copiar", "copier", "copia", "copiați", "kopieren", "kopiëren", "kopiera", "kopier", "kopiér", "kopioi", "kopiuj",
        "kopírovat", "kopírovať", "másolás", "kopyala", "salin", "sao chép", "αντιγραφή", "копировать", "скопировать", "копіювати",
        "копирай", "העתק", "نسخ", "कॉपी करें", "คัดลอก", "复制", "複製", "コピー", "복사",
    };

    /**
     * How "copied" starts in every language Android speaks. Since Android 13 the system itself says "Text copied" in the
     * phone's language after each copy, so a language missing here loses copies that show no other sign.
     */
    private static final String[] COPIED = {
        "copied", "copiad", "copió", "copié", "copiat", "kopiert", "gekopieer", "kopierat", "kopieret", "kopioitu", "skopiowan",
        "zkopírov", "skopírov", "másolva", "kopyalan", "disalin", "sao chép", "kopiran", "kopeerit", "kopiatu", "afrit",
        "nukopijuot", "nokopēt", "kopju", "nakopya", "imenakiliwa", "yamenakiliwa", "ukopishiwe", "kukopishiwe", "nusxa", "nuxsa",
        "αντιγράφ", "скопирован", "скопійован", "скапіраван", "копиран", "көшіріл", "көчүрүл", "хуулс", "պատճենվ", "დაკოპირ",
        "הועתק", "نسخ", "کپی", "کاپی", "कॉपी", "कपी", "কপি", "প্ৰতিলিপি", "કૉપિ", "ਕਾਪੀ", "କପି", "కాపీ", "ನಕಲಿಸ", "പകർത്തി", "நகலெடுக்க",
        "පිටපත්", "ተቀድቷል", "คัดลอก", "ສຳເນົາ", "ចម្លង", "ကူး", "复制", "複製", "コピー", "복사",
    };

    /** Longer than any button's name: a list's row, or a whole message. */
    private static final int LONGEST_NAME = 40;

    private CopySigns() {
    }

    /** Whether a button with this name copies. `copy` and `cut` are what Android calls those in the phone's language. */
    static boolean button(CharSequence name, String copy, String cut) {
        if (name == null || name.length() > LONGEST_NAME) return false;
        String said = lower(name);
        if (word(said, lower(copy), true) || said.equals(lower(cut))) return true;
        for (String word : COPY) {
            if (word(said, word, true)) return true;
        }
        return false;
    }

    /** Whether a message says that something was copied. */
    static boolean message(CharSequence text) {
        if (text == null) return false;
        String said = lower(text);
        for (String copied : COPIED) {
            if (word(said, copied, false)) return true;
        }
        return false;
    }

    /** A generic toast or snackbar still needs a copy message. */
    static boolean windowClass(CharSequence className) {
        if (className == null) return false;
        return lower(className).contains("clipboard");
    }

    /** Whether a word of `text` starts with `word`, or is all of it when `whole`. */
    private static boolean word(String text, String word, boolean whole) {
        if (word.isEmpty()) return false;
        int at = text.indexOf(word);
        // Nearly always so. The rest takes far longer, and this runs for every word on what shows on the screen.
        if (at < 0) return false;
        boolean spaced = spaced(word.codePointAt(0));
        for (; at >= 0; at = text.indexOf(word, at + 1)) {
            int end = at + word.length();
            boolean starts = at == 0 || !Character.isLetter(text.codePointBefore(at));
            boolean ends = !whole || end == text.length() || !Character.isLetter(text.codePointAt(end));
            if (!spaced || (starts && ends)) return true;
        }
        return false;
    }

    /** Whether the letter's script sets words apart in a way that tells where one starts. */
    private static boolean spaced(int letter) {
        UnicodeScript script = UnicodeScript.of(letter);
        return script == UnicodeScript.LATIN || script == UnicodeScript.GREEK || script == UnicodeScript.CYRILLIC;
    }

    private static String lower(CharSequence text) {
        return text.toString().trim().toLowerCase(Locale.ROOT);
    }
}
