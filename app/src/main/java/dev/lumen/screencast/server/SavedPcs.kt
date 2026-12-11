package dev.lumen.screencast.server

import java.security.MessageDigest
import java.security.SecureRandom
import java.util.UUID
import java.util.concurrent.CopyOnWriteArrayList

/**
 * PCs that connect without the PIN. Saving a PC gives it a random 256-bit key; the phone keeps only the key's
 * SHA-256 hash, so the stored list alone can't be used to connect.
 *
 * The list is stored as text through [read] and [write]: one PC per line, fields separated by tabs.
 */
class SavedPcs(
    private val read: () -> String?,
    private val write: (String) -> Unit,
    private val clock: () -> Long = System::currentTimeMillis,
    private val random: SecureRandom = SecureRandom(),
    private val limit: Int = MAX_SAVED,
) {
    data class Pc(
        val id: String,
        val name: String,
        val keyHash: String,
        /** Milliseconds since the epoch. */
        val addedAt: Long,
        val lastSeenAt: Long,
    )

    private var pcs: List<Pc> = decode(read())
    private val listeners = CopyOnWriteArrayList<(List<Pc>) -> Unit>()

    /** The saved PCs, most recently seen first. */
    @Synchronized
    fun all(): List<Pc> = pcs

    /** Calls [listener] with the list now and after every change. */
    fun observe(listener: (List<Pc>) -> Unit) {
        listeners += listener
        listener(all())
    }

    /**
     * Saves a PC called [name]. Returns it with its key, which exists only here and on that PC.
     *
     * [pcId] is the PC's own lasting ID, if it sent one: saving the same PC again replaces its old entry and key
     * instead of listing it twice.
     */
    fun add(name: String, pcId: String? = null): Pair<Pc, String> {
        val key = ByteArray(KEY_BYTES).also(random::nextBytes).toHex()
        val now = clock()
        val id = pcId?.takeIf(PC_ID_PATTERN::matches) ?: UUID.randomUUID().toString()
        val pc = Pc(id, cleanName(name), hash(key), addedAt = now, lastSeenAt = now)
        // Past the limit, the PCs not seen for the longest are forgotten.
        update { current -> (listOf(pc) + current.filterNot { it.id == id }).take(limit) }
        return pc to key
    }

    /** The PC holding [key], or null. A match counts as the PC being seen now. */
    fun find(key: String): Pc? {
        if (!KEY_PATTERN.matches(key)) return null
        val hash = hash(key).toByteArray()
        var found: Pc? = null
        update { current ->
            val match = current.firstOrNull { MessageDigest.isEqual(it.keyHash.toByteArray(), hash) }
            if (match == null) {
                current
            } else {
                val seen = match.copy(lastSeenAt = clock())
                found = seen
                listOf(seen) + (current - match)
            }
        }
        return found
    }

    fun forget(id: String) {
        update { current -> current.filterNot { it.id == id } }
    }

    private fun update(change: (List<Pc>) -> List<Pc>) {
        val next: List<Pc>
        synchronized(this) {
            val before = pcs
            next = change(before)
            if (next == before) return
            pcs = next
            write(encode(next))
        }
        listeners.forEach { it(next) }
    }

    companion object {
        const val MAX_SAVED = 20
        private const val KEY_BYTES = 32
        private const val MAX_NAME = 48
        private val KEY_PATTERN = Regex("[0-9a-f]{${KEY_BYTES * 2}}")
        private val PC_ID_PATTERN = Regex("[A-Za-z0-9_-]{16,64}")
        private val MULTIPLE_SPACES = Regex(" {2,}")

        /** A name fit to show on the phone: one line, single spaces, not too long, never empty. */
        fun cleanName(name: String): String =
            name.map { if (it.isISOControl() || it.isWhitespace()) ' ' else it }
                .joinToString("")
                .replace(MULTIPLE_SPACES, " ")
                .trim()
                .take(MAX_NAME)
                .trim()
                .ifEmpty { "A PC" }

        private fun hash(key: String): String =
            MessageDigest.getInstance("SHA-256").digest(key.toByteArray(Charsets.US_ASCII)).toHex()

        private fun ByteArray.toHex(): String = joinToString("") { "%02x".format(it) }

        private fun encode(pcs: List<Pc>): String =
            pcs.joinToString("\n") { listOf(it.id, it.keyHash, it.addedAt, it.lastSeenAt, it.name).joinToString("\t") }

        /** Reads the stored list, skipping any line that isn't whole. */
        private fun decode(text: String?): List<Pc> =
            text.orEmpty().lineSequence().mapNotNull { line ->
                val fields = line.split('\t', limit = 5)
                if (fields.size != 5) return@mapNotNull null
                val (id, keyHash, added, seen, name) = fields
                val addedAt = added.toLongOrNull() ?: return@mapNotNull null
                val lastSeenAt = seen.toLongOrNull() ?: return@mapNotNull null
                if (id.isBlank() || !Regex("[0-9a-f]{64}").matches(keyHash)) return@mapNotNull null
                Pc(id, cleanName(name), keyHash, addedAt, lastSeenAt)
            }.sortedByDescending { it.lastSeenAt }.toList()
    }
}
