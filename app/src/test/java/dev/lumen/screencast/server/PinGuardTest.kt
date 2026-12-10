package dev.lumen.screencast.server

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PinGuardTest {
    private var now = 1_000L
    private val guard = PinGuard(maxFailuresPerClient = 3, maxFailuresGlobal = 5, lockoutMillis = 60_000, clock = { now })

    @Test
    fun correctPinIsAccepted() {
        assertTrue(guard.verify("a", "123456", "123456"))
    }

    @Test
    fun clientIsLockedAfterRepeatedFailures() {
        repeat(3) { assertFalse(guard.verify("a", "000000", "123456")) }
        assertEquals(60_000, guard.lockoutRemaining("a"))
        // Even the right PIN is refused while locked.
        assertFalse(guard.verify("a", "123456", "123456"))
        // Other clients are unaffected.
        assertTrue(guard.verify("b", "123456", "123456"))
        now += 60_001
        assertEquals(0, guard.lockoutRemaining("a"))
        assertTrue(guard.verify("a", "123456", "123456"))
    }

    @Test
    fun globalLockStopsDistributedGuessing() {
        assertFalse(guard.verify("a", "1", "123456"))
        assertFalse(guard.verify("b", "1", "123456"))
        assertFalse(guard.verify("c", "1", "123456"))
        assertFalse(guard.verify("d", "1", "123456"))
        assertFalse(guard.verify("e", "1", "123456"))
        assertTrue(guard.lockoutRemaining("fresh") > 0)
    }

    @Test
    fun failuresExpire() {
        repeat(2) { guard.verify("a", "000000", "123456") }
        now += 61_000
        repeat(2) { guard.verify("a", "000000", "123456") }
        assertEquals(0, guard.lockoutRemaining("a"))
    }

    @Test
    fun successResetsClientCounter() {
        repeat(2) { guard.verify("a", "000000", "123456") }
        assertTrue(guard.verify("a", "123456", "123456"))
        repeat(2) { guard.verify("a", "000000", "123456") }
        assertEquals(0, guard.lockoutRemaining("a"))
    }
}
