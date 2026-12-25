package dev.lumen.screencast.control;

/**
 * Whether Android's clipboard panel alone tells of every copy on this phone, so that nothing else has to be listened to.
 * Some makers leave the panel out or show their own, and an update can change that. So it is trusted only once it came
 * with several copies in a row, and only until a copy turns up that it did not come with, or the phone gets an update.
 */
final class PanelTrust {

    private static final int ENOUGH = 3;

    private final String system;
    private int seen;

    /** `system` names what runs on the phone, and `saved` is what `toString` gave there or on an earlier system. */
    PanelTrust(String system, String saved) {
        this.system = system;
        int split = saved == null ? -1 : saved.indexOf(' ');
        if (split <= 0 || !saved.substring(split + 1).equals(system)) return;
        try {
            seen = Math.max(0, Math.min(ENOUGH, Integer.parseInt(saved.substring(0, split))));
        } catch (NumberFormatException e) {
            // Not written by this class: start over.
            seen = 0;
        }
    }

    boolean isEnough() {
        return seen >= ENOUGH;
    }

    /** The panel came with a copy. True when that is news to save. */
    boolean saw() {
        if (isEnough()) return false;
        seen++;
        return true;
    }

    /** Something was copied and no panel came. True when that is news to save. */
    boolean missed() {
        if (seen == 0) return false;
        seen = 0;
        return true;
    }

    @Override
    public String toString() {
        return seen + " " + system;
    }
}
