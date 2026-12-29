package dev.lumen.screencast.control;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import org.junit.Test;

public class PlayControlConsentTest {
    @Test
    public void directAndroidActivationDoesNotGrantConsent() {
        PlayControlConsent fresh = PlayControlConsent.none();
        assertFalse(fresh.mayConnect());
        assertFalse(PlayControlConsent.from(false, true).mayConnect());
        assertFalse(fresh.observeDisabledSwitch(true).mayConnect());
        assertFalse(fresh.serviceStarted().mayConnect());
    }

    @Test
    public void olderGithubPreferencesAreNotReused() {
        assertEquals("play_remote_control_consent", PlayControlConsent.PREFERENCES);
        assertFalse("access".equals(PlayControlConsent.PREFERENCES));
        assertEquals("disclosure_v1", PlayControlConsent.CONSENT);
    }

    @Test
    public void disclosureRequiresAForegroundActivityAndNoRunningService() {
        assertFalse(PlayControlConsent.canOffer(false, false, false));
        assertFalse(PlayControlConsent.canOffer(true, true, false));
        assertFalse(PlayControlConsent.canOffer(true, false, true));
        assertTrue(PlayControlConsent.canOffer(true, false, false));
    }

    @Test
    public void affirmativeConsentAllowsFirstActivationEvenBeforeTheSwitchIsOn() {
        PlayControlConsent accepted = PlayControlConsent.none().agree();
        assertTrue(accepted.mayConnect());
        assertFalse(accepted.started());
        assertEquals(accepted, accepted.observeDisabledSwitch(false));
        PlayControlConsent running = accepted.serviceStarted();
        assertTrue(running.mayConnect());
        assertTrue(running.started());
        assertEquals(running, running.observeDisabledSwitch(true));
    }

    @Test
    public void explicitDeclineOrUnbindRevokesConsent() {
        PlayControlConsent accepted = PlayControlConsent.none().agree();
        assertEquals(PlayControlConsent.none(), accepted.revoke());
        assertEquals(PlayControlConsent.none(), accepted.serviceStarted().revoke());
        assertFalse(accepted.revoke().observeDisabledSwitch(true).mayConnect());
    }

    @Test
    public void disablingAnAlreadyStartedServiceRequiresFreshConsent() {
        PlayControlConsent revoked = PlayControlConsent.none().agree().serviceStarted().observeDisabledSwitch(false);
        assertEquals(PlayControlConsent.none(), revoked);
        assertFalse(revoked.observeDisabledSwitch(true).mayConnect());
        assertTrue(revoked.agree().mayConnect());
    }
}
