package dev.lumen.screencast.control;

/**
 * The list Android keeps of the accessibility services that are on: their "package/class" names with colons between.
 * Other apps' services are in it too, and stay as they are written.
 */
final class EnabledServices {

    private EnabledServices() {
    }

    static boolean has(String list, String app, String service) {
        for (String entry : entries(list)) {
            if (is(entry, app, service)) return true;
        }
        return false;
    }

    static String with(String list, String app, String service) {
        if (has(list, app, service)) return list;
        String entry = app + "/" + service;
        String others = without(list, app, service);
        return others.isEmpty() ? entry : others + ":" + entry;
    }

    static String without(String list, String app, String service) {
        StringBuilder rest = new StringBuilder();
        for (String entry : entries(list)) {
            if (entry.isEmpty() || is(entry, app, service)) continue;
            if (rest.length() > 0) rest.append(':');
            rest.append(entry);
        }
        return rest.toString();
    }

    private static String[] entries(String list) {
        return list == null ? new String[0] : list.split(":");
    }

    /** A class in the app's own package may be written without it: "app/.Service". */
    private static boolean is(String entry, String app, String service) {
        int slash = entry.indexOf('/');
        if (slash < 0 || !entry.substring(0, slash).equals(app)) return false;
        String name = entry.substring(slash + 1);
        return (name.startsWith(".") ? app + name : name).equals(service);
    }
}
