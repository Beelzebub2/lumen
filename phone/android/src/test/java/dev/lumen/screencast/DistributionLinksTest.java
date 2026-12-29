package dev.lumen.screencast;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNull;
import org.junit.Test;

public class DistributionLinksTest {
    @Test
    public void directApkUsesPublicRepoPolicyAndHasNoDeletionUrl() {
        assertEquals("https://github.com/Beelzebub2/phonedesksync/blob/main/docs/privacy.md",
                DistributionLinks.privacyPolicy(false));
        assertNull(DistributionLinks.accountDeletion(false));
    }

    @Test
    public void playPreservesTheStorePolicyAndVerifiedDeletionDestinations() {
        assertEquals("https://phonedesksync.rrmtools.uk/privacy/", DistributionLinks.privacyPolicy(true));
        assertEquals("https://phonedesksync.rrmtools.uk/delete-account/", DistributionLinks.accountDeletion(true));
    }
}
