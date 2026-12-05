package app.audiowificast.receiver

import java.util.TreeSet

/**
 * Proteccion contra repeticion de audio grabado (docs/protocol-v1.md, seccion 3). Solo recibe paquetes
 * con la firma ya verificada. Acepta un paquete si su ts_us es mayor que el maximo aceptado con la
 * misma clave menos [toleranceUs] (reordenamiento) y no se acepto antes. Tras [reset] con un maximo
 * guardado no hay tolerancia: no se sabe cuales de los anteriores ya sonaron.
 *
 * Si la PC manda horas atrasadas (reloj atrasado y programa reiniciado), sus paquetes quedan
 * rechazados hasta que supere el maximo o hasta volver a emparejar; [blocked] sirve para avisarlo. No se recupera solo a proposito: una
 * grabacion reproducida se veria igual. Archivo PURO (sin Android).
 */
class ReplayGuard(
    private val toleranceUs: Long = 200_000L,
    private val blockedAfterMs: Long = 2000L
) {
    enum class Verdict { OK, DUPLICATE, OLD }

    private data class Seen(val ts: Long, val seq: Long)

    /** Aceptados dentro de la ventana de tolerancia. */
    private val seen = TreeSet<Seen>(compareBy<Seen> { it.ts }.thenBy { it.seq })
    /** Maximo ts_us aceptado (es lo que se persiste). */
    var maxTs = 0L
        private set
    private var floor = 0L
    private var oldSince = -1L
    private var lastOld = -1L

    /** Clave nueva (stored = 0) o arranque de la app con el maximo guardado. */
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

    /** true si hace rato que solo llegan paquetes viejos. */
    fun blocked(nowMs: Long): Boolean =
        oldSince >= 0 && lastOld - oldSince >= blockedAfterMs && nowMs - lastOld < blockedAfterMs
}
