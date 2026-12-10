package dev.lumen.screencast.server

import java.security.MessageDigest

/**
 * Rate-limits PIN attempts: a client is locked out after [maxFailuresPerClient] wrong PINs, and everyone is
 * locked out after [maxFailuresGlobal] wrong PINs in total, which stops guessing from many addresses.
 * Failure counters reset once no wrong PIN has been seen for [lockoutMillis].
 */
class PinGuard(
    private val maxFailuresPerClient: Int = 5,
    private val maxFailuresGlobal: Int = 20,
    private val lockoutMillis: Long = 60_000,
    private val clock: () -> Long = { System.nanoTime() / 1_000_000 },
) {
    private class Entry {
        var failures = 0
        var lastFailureAt = 0L
        var lockedUntil = Long.MIN_VALUE

        fun recordFailure(now: Long, limit: Int, lockoutMillis: Long) {
            if (failures > 0 && now - lastFailureAt > lockoutMillis) failures = 0
            failures++
            lastFailureAt = now
            if (failures >= limit) {
                failures = 0
                lockedUntil = now + lockoutMillis
            }
        }

        fun remaining(now: Long): Long = if (lockedUntil == Long.MIN_VALUE) 0 else maxOf(0, lockedUntil - now)
    }

    private val clients = HashMap<String, Entry>()
    private val global = Entry()

    /** Milliseconds until [client] may try again, or 0 when it may try now. */
    @Synchronized
    fun lockoutRemaining(client: String): Long {
        val now = clock()
        return maxOf(clients[client]?.remaining(now) ?: 0, global.remaining(now))
    }

    /** Checks [attempt] against [expected] and records the outcome. Returns true when the PIN is correct. */
    @Synchronized
    fun verify(client: String, attempt: String, expected: String): Boolean {
        if (lockoutRemaining(client) > 0) return false
        val ok = MessageDigest.isEqual(attempt.toByteArray(), expected.toByteArray())
        if (ok) {
            clients.remove(client)
            return true
        }
        val now = clock()
        clients.getOrPut(client) { Entry() }.recordFailure(now, maxFailuresPerClient, lockoutMillis)
        global.recordFailure(now, maxFailuresGlobal, lockoutMillis)
        if (clients.size > MAX_TRACKED_CLIENTS) {
            clients.entries.removeAll { it.value.remaining(now) == 0L && now - it.value.lastFailureAt > lockoutMillis }
        }
        return false
    }

    private companion object {
        const val MAX_TRACKED_CLIENTS = 256
    }
}
