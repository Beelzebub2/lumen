package dev.lumen.screencast.control;

import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

public class PanelTrustTest {

    private static final String SYSTEM = "google/oriole/oriole:14/UP1A.231005.007/10754064:user/release-keys";

    private static PanelTrust after(int copies) {
        PanelTrust trust = new PanelTrust(SYSTEM, null);
        for (int i = 0; i < copies; i++) trust.saw();
        return trust;
    }

    @Test
    public void trustsThePanelAfterThreeCopiesInARow() {
        assertFalse(after(2).isEnough());
        assertTrue(after(3).isEnough());
        PanelTrust trust = after(2);
        assertTrue(trust.missed());
        trust.saw();
        trust.saw();
        assertFalse(trust.isEnough());
        trust.saw();
        assertTrue(trust.isEnough());
    }

    @Test
    public void stopsTrustingItOnceACopyComesWithoutIt() {
        PanelTrust trust = after(3);
        assertFalse(trust.saw());
        assertTrue(trust.missed());
        assertFalse(trust.isEnough());
        assertFalse(trust.missed());
    }

    @Test
    public void remembersUntilTheSystemChanges() {
        String saved = after(3).toString();
        assertTrue(new PanelTrust(SYSTEM, saved).isEnough());
        assertFalse(new PanelTrust(SYSTEM + " 2", saved).isEnough());
        PanelTrust two = new PanelTrust(SYSTEM, after(2).toString());
        assertTrue(two.saw());
        assertTrue(two.isEnough());
    }

    @Test
    public void startsOverWithWhatItCantRead() {
        for (String saved : new String[] {"", " ", SYSTEM, "x " + SYSTEM, " " + SYSTEM, "-4 " + SYSTEM}) {
            PanelTrust trust = new PanelTrust(SYSTEM, saved);
            assertFalse(saved, trust.isEnough());
            trust.saw();
            trust.saw();
            assertFalse(saved, trust.isEnough());
        }
    }
}
