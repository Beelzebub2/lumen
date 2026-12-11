package dev.lumen.screencast.server

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SavedPcsTest {
    private var stored: String? = null
    private var now = 1_000L

    private fun store(limit: Int = SavedPcs.MAX_SAVED) =
        SavedPcs(read = { stored }, write = { stored = it }, clock = { now }, limit = limit)

    @Test
    fun aSavedPcIsFoundByItsKeyOnly() {
        val pcs = store()
        val (pc, key) = pcs.add("Office PC")
        assertEquals(64, key.length)
        assertEquals(pc.id, pcs.find(key)?.id)
        assertNull(pcs.find(key.replaceRange(0, 1, if (key[0] == 'a') "b" else "a")))
        assertNull(pcs.find(""))
        assertNull(pcs.find("not a key"))
    }

    @Test
    fun theKeyItselfIsNeverStored() {
        val (_, key) = store().add("Office PC")
        assertFalse(stored!!.contains(key))
    }

    @Test
    fun theListSurvivesARestart() {
        val (pc, key) = store().add("Office PC")
        now = 5_000L
        val reopened = store()
        assertEquals(listOf(pc), reopened.all())
        assertEquals(5_000L, reopened.find(key)?.lastSeenAt)
        assertEquals(5_000L, store().all().single().lastSeenAt)
    }

    @Test
    fun forgettingStopsTheKey() {
        val pcs = store()
        val (pc, key) = pcs.add("Office PC")
        val (other, otherKey) = pcs.add("Laptop")
        pcs.forget(pc.id)
        assertNull(pcs.find(key))
        assertEquals(other.id, pcs.find(otherKey)?.id)
        assertEquals(listOf(other.id), store().all().map { it.id })
    }

    @Test
    fun pastTheLimitTheLongestUnseenGoes() {
        val pcs = store(limit = 2)
        val (first, firstKey) = pcs.add("First")
        now += 1
        val (second, secondKey) = pcs.add("Second")
        now += 1
        pcs.find(firstKey)
        now += 1
        pcs.add("Third")
        assertNotNull(pcs.find(firstKey))
        assertNull(pcs.find(secondKey))
        assertEquals(2, pcs.all().size)
        assertNotEquals(second.id, first.id)
    }

    @Test
    fun savingTheSamePcAgainReplacesIt() {
        val pcs = store()
        val pcId = "pc-0123456789abcdef"
        val (first, oldKey) = pcs.add("Office PC", pcId)
        val (second, newKey) = pcs.add("Office PC", pcId)
        assertEquals(pcId, first.id)
        assertEquals(listOf(second), pcs.all())
        assertNull(pcs.find(oldKey))
        assertNotNull(pcs.find(newKey))
        // An ID that doesn't look like one is replaced by a fresh one.
        assertNotEquals("bad id", pcs.add("Laptop", "bad id").first.id)
        assertEquals(2, pcs.all().size)
    }

    @Test
    fun namesAreCleaned() {
        assertEquals("A PC", SavedPcs.cleanName("  \n\t "))
        assertEquals("Office PC", SavedPcs.cleanName(" Office\tPC\n"))
        assertEquals(48, SavedPcs.cleanName("x".repeat(100)).length)
    }

    @Test
    fun damagedLinesAreSkipped() {
        val (pc, _) = store().add("Office PC")
        stored = "garbage\n" + stored + "\nid\tnothex\t1\t2\tname"
        assertEquals(listOf(pc), store().all())
    }

    @Test
    fun listenersHearEveryChange() {
        val pcs = store()
        val heard = mutableListOf<Int>()
        pcs.observe { heard += it.size }
        val (pc, _) = pcs.add("Office PC")
        pcs.forget(pc.id)
        assertEquals(listOf(0, 1, 0), heard)
    }

    @Test
    fun aKeyLetsInWithoutThePinAndDuringALockout() {
        val pcs = store()
        val (_, key) = pcs.add("Office PC")
        val guard = PinGuard(maxFailuresPerClient = 1, maxFailuresGlobal = 1)
        val gate = Gatekeeper("123456", guard, pcs)
        assertTrue(gate.admit("a", "000000", "", remember = false) is Gatekeeper.Outcome.Refused)
        assertEquals(Gatekeeper.LOCKED, (gate.admit("b", "123456", "", remember = false) as Gatekeeper.Outcome.Refused).code)
        val admitted = gate.admit("b", "", key, remember = false) as Gatekeeper.Outcome.Admitted
        assertEquals("Office PC", admitted.savedPc?.name)
    }

    @Test
    fun anUnknownKeyIsRefusedWithoutCountingAsAWrongPin() {
        val guard = PinGuard(maxFailuresPerClient = 1, maxFailuresGlobal = 1)
        val gate = Gatekeeper("123456", guard, store())
        val refused = gate.admit("a", "", "0".repeat(64), remember = false) as Gatekeeper.Outcome.Refused
        assertEquals(Gatekeeper.UNKNOWN_KEY, refused.code)
        assertEquals(0, guard.lockoutRemaining("a"))
        assertEquals(Gatekeeper.Outcome.Admitted(null, save = true), gate.admit("a", "123456", "", remember = true))
    }
}
