package dev.lumen.screencast.update

/** A Lumen release on GitHub with an APK this phone can install. */
data class Release(
    val version: String,
    val apkUrl: String,
    /** Bytes, as GitHub reports them. */
    val apkSize: Long,
    /** SHA-256 of the APK in lowercase hex, from GitHub's own record of the upload. */
    val sha256: String,
)

/** One file attached to a release, as listed by the GitHub API. */
data class ReleaseAsset(val name: String, val url: String, val size: Long, val digest: String)

/** Picks updates out of the GitHub releases API. Kept free of Android so it can be unit tested. */
object Releases {
    const val LATEST_URL = "https://api.github.com/repos/Beelzebub2/lumen/releases/latest"
    private const val DOWNLOAD_PREFIX = "https://github.com/Beelzebub2/lumen/releases/download/"
    private val SHA256 = Regex("[0-9a-f]{64}")

    /**
     * The APK of release [tag], or null when the release has none Lumen can trust: it must be named
     * `lumen-<version>.apk`, come from this repository's releases and have a SHA-256 digest.
     */
    fun pick(tag: String, draft: Boolean, prerelease: Boolean, assets: List<ReleaseAsset>): Release? {
        if (draft || prerelease) return null
        val version = tag.removePrefix("v")
        if (Version.parse(version) == null) return null
        val asset = assets.firstOrNull { it.name == "lumen-$version.apk" } ?: return null
        if (!asset.url.startsWith(DOWNLOAD_PREFIX)) return null
        val sha256 = asset.digest.removePrefix("sha256:").lowercase()
        if (!asset.digest.startsWith("sha256:") || !SHA256.matches(sha256)) return null
        if (asset.size <= 0) return null
        return Release(version, asset.url, asset.size, sha256)
    }
}

/** Plain `major.minor.patch` versions, the only kind Lumen releases use. */
object Version {
    fun parse(text: String): List<Int>? {
        val parts = text.trim().removePrefix("v").substringBefore('-').split('.')
        if (parts.size != 3) return null
        return parts.map { part -> part.toIntOrNull()?.takeIf { it >= 0 } ?: return null }
    }

    /** Whether [candidate] is a later version than [current]. Anything unreadable is never newer. */
    fun isNewer(candidate: String, current: String): Boolean {
        val next = parse(candidate) ?: return false
        val now = parse(current) ?: return false
        for (index in 0 until 3) {
            if (next[index] != now[index]) return next[index] > now[index]
        }
        return false
    }
}
