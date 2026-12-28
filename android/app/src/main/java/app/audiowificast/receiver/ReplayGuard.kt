package app.audiowificast.receiver

import java.util.TreeSet

/**
 * Protection against replay of recorded audio (docs/protocol-v1.md, section 3). Only receives packets
 * whose signature has already been verified. Accepts a packet if its ts_us is greater than the maximum
 * accepted with the same key minus [toleranceUs] (reordering) and it was not accepted before. After
 * [reset] with a saved maximum there is no tolerance: it is unknown which earlier ones already played.
 *
 * If the PC sends timestamps in the past (clock behind and program restarted), its packets are
 * rejected until it exceeds the maximum or until pairing is redone; [blocked] is used to report this.
 * It does not recover on its own, on purpose: a replayed recording would look the same.
 * PURE file (no Android).
 */
class ReplayGuard(
    private val toleranceUs: Long = 200_000L,
    private val blockedAfterMs: Long = 2000L
) {
    enum class Verdict { OK, DUPLICATE, OLD }

    private data class Seen(val ts: Long, val seq: Long)

    /** Accepted within the tolerance window. */
    private val seen = TreeSet<Seen>(compareBy<Seen> { it.ts }.thenBy { it.seq })
    /** Maximum accepted ts_us (this is what gets persisted). */
    var maxTs = 0L
        private set
    private var floor = 0L
    private var oldSince = -1L
    private var lastOld = -1L

    /** New key (stored = 0) or app start with the saved maximum. */
    fun reset(stored: Long = 0L) {
        maxTs = stored
        floor = stored
        seen.clear()
        oldSince = -1
        lastOld = -1
    }

    fun check(tsUs: Long, seq: Long, nowMs: Long): Verdict {
        if (tsUs <= floor || tsUs <= maxTs - toleranceUs) {
            if (oldSince < 0 || nowMs - lastOld > blockedAfterMs) oldSince = nowMs
            lastOld = nowMs
            return Verdict.OLD
        }
        if (!seen.add(Seen(tsUs, seq))) return Verdict.DUPLICATE
        if (tsUs > maxTs) maxTs = tsUs
        while (seen.first().ts <= maxTs - toleranceUs) seen.pollFirst()
        oldSince = -1
        return Verdict.OK
    }

    /** true if for a while now only old packets have been arriving. */
    fun blocked(nowMs: Long): Boolean =
        oldSince >= 0 && lastOld - oldSince >= blockedAfterMs && nowMs - lastOld < blockedAfterMs
}
