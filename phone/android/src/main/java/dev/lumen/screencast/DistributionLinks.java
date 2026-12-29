package dev.lumen.screencast;

/** Fixed, distribution-specific privacy destinations. No network lookups or implicit redirects. */
final class DistributionLinks {
    private DistributionLinks() {}

    static String privacyPolicy(boolean play) {
        return play ? "https://phonedesksync.rrmtools.uk/privacy/"
                : "https://github.com/Beelzebub2/phonedesksync/blob/main/docs/privacy.md";
    }

    /** The direct APK does not expose the unready account deletion flow. */
    static String accountDeletion(boolean play) {
        return play ? "https://phonedesksync.rrmtools.uk/delete-account/" : null;
    }
}
