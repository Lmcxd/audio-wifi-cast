package app.audiowificast.receiver

/**
 * Brute-force brake for the pairing code: each round of [maxFails] failures locks for
 * twice as long as the previous one (30 s, 60, 120... up to 1 h). Only reset by [reset] (successful
 * pairing or "Forget PC" on the phone). PURE file (no Android) so it can be tested on the PC.
 */
class PairLock(
    private val maxFails: Int = 5,
    private val baseMs: Long = 30_000L,
    private val maxMs: Long = 3_600_000L
) {
    /** Failures in the current round. */
    var fails = 0
        private set
    /** Completed rounds (locks applied). */
    var rounds = 0
        private set
    private var ips = listOf<String>()
    private var lastAttempt = ""
    private var lastAttemptAt = 0L

    val totalFails: Long get() = rounds.toLong() * maxFails + fails
    /** Source IPs of the latest failed attempts (most recent first, no repeats). */
    val sources: List<String> get() = ips

    fun restore(fails: Int, rounds: Int, sources: List<String>) {
        this.fails = fails.coerceIn(0, maxFails - 1)
        this.rounds = rounds.coerceAtLeast(0)
        ips = sources.filter { it.isNotEmpty() }.take(MAX_SOURCES)
    }

    /**
     * true if `attempt` is the same wrong request resent a moment ago (the PC repeats the datagram
     * if the reply is slow or lost): it is not another attempt. If it is not, it remembers it.
     */
    fun isResend(attempt: String, nowMs: Long): Boolean {
        if (attempt == lastAttempt && nowMs - lastAttemptAt < RESEND_WINDOW_MS) return true
        lastAttempt = attempt
        lastAttemptAt = nowMs
        return false
    }

    /** Records a failed attempt. Returns how long to lock (ms) if a round closed; otherwise 0. */
    fun fail(ip: String): Long {
        if (ip.isNotEmpty()) ips = (listOf(ip) + ips.filter { it != ip }).take(MAX_SOURCES)
        if (++fails < maxFails) return 0
        fails = 0
        if (rounds < Int.MAX_VALUE) rounds++
        return durationMs(rounds)
    }

    fun reset() {
        fails = 0
        rounds = 0
        ips = emptyList()
        lastAttempt = ""
    }

    /** Lock duration of round `round` (the first is 1). */
    fun durationMs(round: Int): Long {
        if (round <= 0) return 0
        var d = baseMs
        var i = 1
        while (i < round && d < maxMs) { d *= 2; i++ }
        return minOf(d, maxMs)
    }

    /**
     * What remains of the lock when the app is reopened, from the end time saved in wall-clock time.
     * Never exceeds the round's duration (in case the clock went backwards).
     */
    fun remainingMs(endWallMs: Long, nowWallMs: Long): Long =
        (endWallMs - nowWallMs).coerceIn(0L, durationMs(rounds))

    companion object {
        const val MAX_SOURCES = 3
        const val RESEND_WINDOW_MS = 10_000L
    }
}
