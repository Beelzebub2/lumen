package dev.lumen.screencast;

import java.nio.charset.StandardCharsets;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.HashMap;
import java.util.Map;
import java.util.HashSet;
import java.util.Set;

/** Private, process-local guards for one-time Google sign-in copies. Never stores the code itself. */
final class LocalSignInClipboard {
    static final String MARKER = "PhoneDeskSync.LocalSignIn.v1";
    static final String PAGE = "https://relay.lumen.rrmtools.uk/v1/google/start";
    private static final long TTL_MS = 300_000;
    private static final int CAPACITY = 64;
    private static final String[] PACKAGES = {
        "dev.lumen.screencast", "dev.lumen.screencast.debug", "uk.rrmtools.phonedesksync"
    };
    interface Installed { boolean has(String packageName); }

    private final Map<String, Long> codes = new HashMap<>();

    static boolean canCopy(int sdk, String own, Installed installed) {
        if (sdk < 33 || own == null) return false;
        boolean known = false;
        for (String packageName : PACKAGES) {
            if (packageName.equals(own)) known = true;
            else if (installed.has(packageName)) return false;
        }
        // An older sibling could share clipboard content without honoring our marker.
        return known;
    }

    static boolean valid(String text) {
        if (text == null || text.length() != 64) return false;
        for (int i = 0; i < text.length(); i++) {
            char c = text.charAt(i);
            if (!(c >= '0' && c <= '9') && !(c >= 'a' && c <= 'f')) return false;
        }
        return true;
    }

    static String digest(String text) {
        if (!valid(text)) return null;
        try {
            byte[] digest = MessageDigest.getInstance("SHA-256").digest(text.getBytes(StandardCharsets.US_ASCII));
            StringBuilder result = new StringBuilder(64);
            for (byte b : digest) {
                result.append(Character.forDigit((b & 0xff) >>> 4, 16));
                result.append(Character.forDigit(b & 0xf, 16));
            }
            return result.toString();
        } catch (NoSuchAlgorithmException ignored) {
            return null;
        }
    }

    private void prune(long now) {
        codes.values().removeIf(at -> now - at >= TTL_MS || now < at);
    }

    synchronized boolean prepare(String text, long now, java.util.function.Predicate<String> persist) {
        prune(now);
        String digest = digest(text);
        if (digest == null || (codes.size() >= CAPACITY && !codes.containsKey(digest))) return false;
        if (!persist.test(digest)) return false;
        codes.put(digest, now);
        return true;
    }

    /** Registers an app-displayed code, even when the user has to type it manually. No persistence. */
    synchronized boolean track(String text, long now) {
        return prepare(text, now, digest -> true);
    }

    /** Persist only an irreversible digest, tagged with the OS boot counter and monotonic clock. */
    private static final class Issued {
        final String digest;
        final int boot;
        final long at;
        Issued(String digest, int boot, long at) { this.digest = digest; this.boot = boot; this.at = at; }
        static Issued parse(String record) {
            if (record == null) return null;
            String[] fields = record.split(":", -1);
            if (fields.length != 3 || !valid(fields[2])) return null;
            try {
                int boot = Integer.parseInt(fields[0]);
                long at = Long.parseLong(fields[1]);
                return boot < 0 || at < 0 ? null : new Issued(fields[2], boot, at);
            } catch (NumberFormatException ignored) {
                return null;
            }
        }
        boolean expired(int currentBoot, long now) {
            return currentBoot >= 0 && now >= 0
                && (boot < currentBoot || (boot == currentBoot && now >= at && now - at >= TTL_MS));
        }
    }

    /** Null denotes uncertain or corrupt private state; never authorize a new copy in that case. */
    static Set<String> pruneHistory(Set<String> history, int boot, long now) {
        if (history == null || history.size() > CAPACITY || boot < 0 || now < 0) return null;
        Set<String> kept = new HashSet<>();
        for (String entry : history) {
            Issued issued = Issued.parse(entry);
            if (issued == null || issued.boot > boot || (issued.boot == boot && issued.at > now)) return null;
            if (!issued.expired(boot, now)) kept.add(entry);
        }
        return kept;
    }

    static Set<String> addHistory(Set<String> history, String digest, int boot, long now) {
        if (!valid(digest)) return null;
        Set<String> kept = pruneHistory(history, boot, now);
        if (kept == null) return null;
        kept.removeIf(entry -> Issued.parse(entry).digest.equals(digest));
        if (kept.size() >= CAPACITY) return null;
        kept.add(boot + ":" + now + ":" + digest);
        return kept;
    }

    static boolean blocksHistory(Set<String> history, String text, int boot, long now) {
        if (!valid(text)) return false;
        String digest = digest(text);
        if (digest == null || history == null || history.size() > CAPACITY) return true;
        for (String entry : history) {
            Issued issued = Issued.parse(entry);
            if (issued == null) return true;
            if (issued.digest.equals(digest) && !issued.expired(boot, now)) return true;
        }
        return false;
    }

    synchronized boolean blocks(boolean marked, String text, long now, String persistedDigest) {
        if (marked) return true;
        prune(now);
        String digest = digest(text);
        return digest != null && (digest.equals(persistedDigest) || codes.containsKey(digest));
    }
}
