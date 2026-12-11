package dev.lumen.screencast.server

/**
 * Decides who may watch: a saved PC by its key, anyone else by the PIN.
 *
 * A saved PC's key is checked before the PIN lockout, so someone guessing PINs on the network can't keep
 * saved PCs out. A wrong key isn't counted as a wrong PIN: keys are far too long to guess.
 */
class Gatekeeper(
    private val pin: String,
    private val guard: PinGuard,
    private val saved: SavedPcs,
) {
    sealed interface Outcome {
        /** Let in. [savedPc] is set when a saved PC used its key; [save] when the PC asked to be saved. */
        data class Admitted(val savedPc: SavedPcs.Pc?, val save: Boolean) : Outcome

        data class Refused(val code: String, val retryAfterMs: Long = 0) : Outcome
    }

    fun admit(client: String, pin: String, key: String, remember: Boolean): Outcome {
        if (key.isNotEmpty()) {
            val pc = saved.find(key) ?: return Outcome.Refused(UNKNOWN_KEY)
            return Outcome.Admitted(pc, save = false)
        }
        val waitMs = guard.lockoutRemaining(client)
        if (waitMs > 0) return Outcome.Refused(LOCKED, waitMs)
        if (!guard.verify(client, pin, this.pin)) {
            val lockedFor = guard.lockoutRemaining(client)
            return if (lockedFor > 0) Outcome.Refused(LOCKED, lockedFor) else Outcome.Refused(BAD_PIN)
        }
        return Outcome.Admitted(savedPc = null, save = remember)
    }

    /** Saves the PC that just got in with the PIN. Returns it with the key to hand over. */
    fun save(name: String, pcId: String?): Pair<SavedPcs.Pc, String> = saved.add(name, pcId)

    companion object {
        const val UNKNOWN_KEY = "unknown_key"
        const val LOCKED = "locked"
        const val BAD_PIN = "bad_pin"
    }
}
