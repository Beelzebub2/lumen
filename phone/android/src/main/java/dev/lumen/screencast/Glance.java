package dev.lumen.screencast;

/**
 * What the widgets and the Quick Settings tile show, as glance.rs last put it. Not a record: the debug build leaves
 * out a class that records need, and then nothing here loads.
 */
final class Glance {

    /** What `sound` holds: Sound in glance.rs. */
    static final int AWAY = 0;
    static final int READY = 1;
    static final int PLAYING = 2;

    private static volatile Glance now = new Glance(false, 0, false, "", "", "", AWAY, "");

    final boolean live;
    final int viewers;
    final boolean active;
    final String title;
    final String detail;
    final String sharing;
    final int sound;
    final String soundDetail;

    Glance(boolean live, int viewers, boolean active, String title, String detail, String sharing, int sound, String soundDetail) {
        this.live = live;
        this.viewers = viewers;
        this.active = active;
        this.title = title;
        this.detail = detail;
        this.sharing = sharing;
        this.sound = sound;
        this.soundDetail = soundDetail;
    }

    static Glance now() {
        return now;
    }

    static void set(Glance glance) {
        now = glance;
    }
}
