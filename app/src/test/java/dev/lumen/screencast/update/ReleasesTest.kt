package dev.lumen.screencast.update

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ReleasesTest {
    private val sha = "f92c6a5f5d6f473a288325bc4a6f3704d0437969b0aed32a53d867503d3653c5"
    private val apk = ReleaseAsset(
        name = "lumen-1.2.0.apk",
        url = "https://github.com/Beelzebub2/lumen/releases/download/v1.2.0/lumen-1.2.0.apk",
        size = 21_000_000,
        digest = "sha256:$sha",
    )
    private val checksum = apk.copy(name = "lumen-1.2.0.apk.sha256", size = 82)

    @Test
    fun picksTheApkOfTheRelease() {
        val release = Releases.pick("v1.2.0", draft = false, prerelease = false, assets = listOf(checksum, apk))
        assertEquals(Release("1.2.0", apk.url, 21_000_000, sha), release)
    }

    @Test
    fun refusesWhatItCannotTrust() {
        assertNull(Releases.pick("v1.2.0", draft = true, prerelease = false, assets = listOf(apk)))
        assertNull(Releases.pick("v1.2.0", draft = false, prerelease = true, assets = listOf(apk)))
        // The APK must carry the release's own version.
        assertNull(Releases.pick("v1.3.0", draft = false, prerelease = false, assets = listOf(apk)))
        assertNull(Releases.pick("nightly", draft = false, prerelease = false, assets = listOf(apk)))
        // Only this repository's downloads, and only with a SHA-256 digest.
        assertNull(Releases.pick("v1.2.0", false, false, listOf(apk.copy(url = "https://example.com/lumen-1.2.0.apk"))))
        assertNull(Releases.pick("v1.2.0", false, false, listOf(apk.copy(digest = ""))))
        assertNull(Releases.pick("v1.2.0", false, false, listOf(apk.copy(digest = "sha1:abc"))))
        assertNull(Releases.pick("v1.2.0", false, false, listOf(apk.copy(size = 0))))
    }

    @Test
    fun comparesVersions() {
        assertTrue(Version.isNewer("1.2.0", "1.1.9"))
        assertTrue(Version.isNewer("1.10.0", "1.9.0"))
        assertTrue(Version.isNewer("2.0.0", "1.99.99"))
        assertFalse(Version.isNewer("1.1.0", "1.1.0"))
        assertFalse(Version.isNewer("1.0.9", "1.1.0"))
        // A debug build's suffix doesn't count.
        assertFalse(Version.isNewer("1.1.0", "1.1.0-debug"))
        assertTrue(Version.isNewer("1.1.1", "1.1.0-debug"))
        assertFalse(Version.isNewer("garbage", "1.0.0"))
        assertFalse(Version.isNewer("1.2", "1.0.0"))
    }
}
