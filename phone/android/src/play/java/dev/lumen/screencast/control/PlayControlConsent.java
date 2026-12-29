package dev.lumen.screencast.control;

/** The local disclosure grant is deliberately independent of Android's accessibility switch. */
enum PlayControlConsent {
    NONE, ACCEPTED, STARTED;

    // Separate from the GitHub version: an enabled service is not proof of consent to our disclosure.
    static final String PREFERENCES = "play_remote_control_consent";
    static final String CONSENT = "disclosure_v1";
    static final String STARTED_KEY = "service_started";

    static PlayControlConsent none() { return NONE; }

    static PlayControlConsent from(boolean accepted, boolean started) {
        return !accepted ? NONE : started ? STARTED : ACCEPTED;
    }

    static boolean canOffer(boolean foreground, boolean running, boolean showing) {
        return foreground && !running && !showing;
    }

    boolean mayConnect() { return this != NONE; }
    boolean started() { return this == STARTED; }

    PlayControlConsent agree() { return from(true, started()); }

    PlayControlConsent serviceStarted() { return mayConnect() ? STARTED : NONE; }

    PlayControlConsent revoke() { return NONE; }

    PlayControlConsent observeDisabledSwitch(boolean switchOn) {
        return started() && !switchOn ? revoke() : this;
    }
}
