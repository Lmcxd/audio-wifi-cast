package app.audiowificast.receiver

/**
 * Freno a la fuerza bruta del codigo de emparejamiento: cada ronda de [maxFails] fallos bloquea el
 * doble que la anterior (30 s, 60, 120... hasta 1 h). Solo se reinicia con [reset] (emparejamiento
 * exitoso u "Olvidar PC" en el celular). Archivo PURO (sin Android) para poder probarlo en la PC.
 */
class PairLock(
    private val maxFails: Int = 5,
    private val baseMs: Long = 30_000L,
    private val maxMs: Long = 3_600_000L
) {
    /** Fallos de la ronda en curso. */
    var fails = 0
        private set
    /** Rondas completas (bloqueos aplicados). */
    var rounds = 0
        private set
    private var ips = listOf<String>()
    private var lastAttempt = ""
    private var lastAttemptAt = 0L

    val totalFails: Long get() = rounds.toLong() * maxFails + fails
    /** IPs de origen de los ultimos intentos fallidos (la mas reciente primero, sin repetir). */
    val sources: List<String> get() = ips

    fun restore(fails: Int, rounds: Int, sources: List<String>) {
        this.fails = fails.coerceIn(0, maxFails - 1)
        this.rounds = rounds.coerceAtLeast(0)
        ips = sources.filter { it.isNotEmpty() }.take(MAX_SOURCES)
    }

    /**
     * true si `attempt` es el mismo pedido erroneo reenviado hace poco (la PC repite el datagrama
     * si la respuesta tarda o se pierde): no es otro intento. Si no lo es, lo recuerda.
     */
    fun isResend(attempt: String, nowMs: Long): Boolean {
        if (attempt == lastAttempt && nowMs - lastAttemptAt < RESEND_WINDOW_MS) return true
        lastAttempt = attempt
        lastAttemptAt = nowMs
        return false
    }

    /** Anota un intento fallido. Devuelve cuanto hay que bloquear (ms) si cerro una ronda; si no, 0. */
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

    /** Duracion del bloqueo de la ronda `round` (la primera es 1). */
    fun durationMs(round: Int): Long {
        if (round <= 0) return 0
        var d = baseMs
        var i = 1
        while (i < round && d < maxMs) { d *= 2; i++ }
        return minOf(d, maxMs)
    }

    /**
     * Lo que queda del bloqueo al volver a abrir la app, a partir del fin guardado en reloj de pared.
     * Nunca supera la duracion de la ronda (por si el reloj retrocedio).
     */
    fun remainingMs(endWallMs: Long, nowWallMs: Long): Long =
        (endWallMs - nowWallMs).coerceIn(0L, durationMs(rounds))

    companion object {
        const val MAX_SOURCES = 3
        const val RESEND_WINDOW_MS = 10_000L
    }
}
