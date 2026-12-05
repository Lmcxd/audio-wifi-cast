package app.audiowificast.receiver

import android.content.Context
import android.os.SystemClock
import org.json.JSONObject
import java.net.Inet4Address
import java.net.NetworkInterface
import java.security.SecureRandom

/**
 * Estado compartido entre el servicio y la pantalla (mismo proceso) + logica de emparejamiento
 * (seccion 2 de docs/protocol-v1.md). Los contadores los escribe el servicio y los lee la pantalla.
 */
object ReceiverState {
    const val AUDIO_PORT = 5004
    const val CTRL_PORT = 5006
    const val BEACON_PORT = 5003
    const val MAX_FAILS = 5
    const val LOCK_MS = 30_000L
    const val STEP = 120 // 2,5 ms
    const val RATE = 48000

    private val rnd = SecureRandom()
    private lateinit var store: Store

    // --- estado del servicio / audio ---
    @Volatile var serviceRunning = false
    @Volatile var rx = 0L          // paquetes de audio validos
    @Volatile var bad = 0L         // rechazados (firma, magic, version, largo, o sin emparejar)
    @Volatile var lost = 0L        // perdidos por numero de secuencia
    @Volatile var pktFrames = 0
    @Volatile var gapMaxUs = 0L
    @Volatile var gapDevUs = 0.0
    @Volatile var error: String? = null
    @Volatile var targetFrames = 720
    @Volatile var notifyDenied = false

    /** Clave K actual (null = sin emparejar). La lee el hilo de audio. */
    @Volatile var key: ByteArray? = null
        private set
    /** Se incrementa en cada cambio de emparejamiento: el hilo de audio reinicia su secuencia. */
    @Volatile var pairGeneration = 0
        private set

    // --- repeticion de audio (ver ReplayGuard) ---
    private val replayLock = Any() // protege replay, replaySaved y el cambio de clave
    private val replay = ReplayGuard()
    private var replaySaved = 0L

    /** Decide si un paquete firmado con `usedKey` se reproduce. Lo llama el hilo de audio. */
    fun checkReplay(usedKey: ByteArray, tsUs: Long, seq: Long): ReplayGuard.Verdict = synchronized(replayLock) {
        // si el emparejamiento cambio mientras se verificaba, el paquete se ignora sin tocar el maximo
        if (usedKey !== key) ReplayGuard.Verdict.DUPLICATE
        else replay.check(tsUs, seq, SystemClock.elapsedRealtime())
    }

    /** Hace rato que solo llega audio con hora anterior a la ya aceptada. */
    val replayBlocked: Boolean get() = synchronized(replayLock) { replay.blocked(SystemClock.elapsedRealtime()) }

    /** Persiste el maximo si cambio (el servicio lo llama cada segundo y al detenerse). */
    fun saveReplay() = synchronized(replayLock) {
        if (::store.isInitialized && key != null && replay.maxTs != replaySaved) {
            replaySaved = replay.maxTs
            store.replayMax = replaySaved
        }
    }

    /** Clave nueva o sin clave: se empieza de cero. Llamar con replayLock tomado. */
    private fun restartReplay(stored: Long = 0L) {
        replay.reset(stored)
        replaySaved = stored
    }

    // --- emparejamiento ---
    private val lock = PairLock(MAX_FAILS, LOCK_MS)
    @Volatile private var lockUntil = 0L // reloj elapsedRealtime
    /** Intentos fallidos desde el ultimo reinicio del bloqueo, y de que IPs vinieron (para la pantalla). */
    @Volatile var failCount = 0L
        private set
    @Volatile var failSources = ""
        private set

    @Synchronized
    fun init(ctx: Context) {
        if (::store.isInitialized) return
        store = Store(ctx)
        store.deviceId // fuerza la creacion del id
        store.code     // fuerza la creacion del codigo
        val k = Crypto.unhex(store.keyHex)
        key = if (k != null && k.size == 32 && store.pcId.isNotEmpty()) k else null
        synchronized(replayLock) { restartReplay(if (key != null) store.replayMax else 0L) }
        targetFrames = store.prefill
        lock.restore(store.lockFails, store.lockRounds, store.lockSources)
        val left = lock.remainingMs(store.lockEnd, System.currentTimeMillis())
        lockUntil = if (left > 0) SystemClock.elapsedRealtime() + left else 0
        publishLock()
    }

    val deviceId: String get() = store.deviceId
    val deviceName: String get() = store.name
    val pcId: String get() = if (key != null) store.pcId else ""
    val pcName: String get() = store.pcName
    val paired: Boolean get() = key != null
    val code: String get() = store.code
    val lockedSecondsLeft: Int
        get() = ((lockUntil - SystemClock.elapsedRealtime() + 999) / 1000).toInt().coerceAtLeast(0)

    private fun publishLock() {
        failCount = lock.totalFails
        failSources = lock.sources.joinToString(", ")
    }

    private fun saveLock() {
        val left = (lockUntil - SystemClock.elapsedRealtime()).coerceAtLeast(0)
        store.saveLock(lock.fails, lock.rounds, if (left > 0) System.currentTimeMillis() + left else 0, lock.sources)
        publishLock()
    }

    private fun resetLock() {
        lock.reset()
        lockUntil = 0
        saveLock()
    }

    fun setTarget(frames: Int) {
        targetFrames = frames.coerceIn(STEP, 4800)
        store.prefill = targetFrames
        if (serviceRunning) NativeAudio.setTargetFrames(targetFrames)
    }

    /** Cuerpo del anuncio (seccion 1). */
    fun beaconJson(): JSONObject = JSONObject().apply {
        put("awc", 1)
        put("id", deviceId)
        put("name", deviceName)
        put("audio", AUDIO_PORT)
        put("ctrl", CTRL_PORT)
        put("paired", pcId)
    }

    /**
     * "Olvidar PC" desde el celular: borra clave y pc_id, genera codigo nuevo y reinicia el bloqueo.
     * (Tambien lo usa "unpair" de la PC; estando emparejado el bloqueo ya esta en cero.)
     */
    @Synchronized
    fun forget() {
        synchronized(replayLock) {
            key = null
            store.clearPairing()
            restartReplay()
        }
        store.newCode()
        resetLock()
        pairGeneration++
    }

    private fun err(e: String) = JSONObject().put("t", "error").put("e", e).toString()

    /**
     * Procesa un datagrama de control y devuelve la respuesta (o null si se ignora).
     * `from` es la IP de origen. Corre en el hilo de control del servicio.
     */
    @Synchronized
    fun handleControl(text: String, from: String): String? {
        val j = try { JSONObject(text) } catch (e: Exception) { return null }
        return when (j.optString("t")) {
            "info" -> infoJson().toString()
            "pair" -> handlePair(j, from)
            "unpair" -> handleUnpair(j)
            "alive" -> handleAlive(j)
            else -> null
        }
    }

    private fun infoJson(): JSONObject = beaconJson().apply {
        put("t", "info")
        put("rx", rx)
        put("bad", bad)
        put("lost", lost)
        var under = 0L
        if (serviceRunning) {
            val s = LongArray(16)
            NativeAudio.getStats(s)
            under = s[10]
            put("dropped", s[1]); put("burst", s[4]); put("prefill_eff", s[13]); put("consumed", s[14]); put("adapt", s[15]); put("xruns", s[9]); put("buf", s[3])
        }
        put("underruns", under)
    }

    // Ultimo emparejamiento hecho: si la respuesta "paired" se pierde (UDP) y la PC repite el MISMO
    // pedido (mismo pc, n1 y prueba) dentro de unos segundos, se le reenvia la misma respuesta.
    private var lastPairPc = ""
    private var lastPairN1: ByteArray? = null
    private var lastPairProof: ByteArray? = null
    private var lastPairResp: String? = null
    private var lastPairAt = 0L
    private val REPEAT_WINDOW_MS = 10_000L

    private fun handlePair(j: JSONObject, from: String): String? {
        val now = SystemClock.elapsedRealtime()
        val pc = j.optString("pc")
        val pcName = j.optString("pcname")
        val n1 = Crypto.unhex(j.optString("n1"))
        val proof = Crypto.unhex(j.optString("proof"))
        if (key != null) {
            val same = lastPairResp != null && now - lastPairAt < REPEAT_WINDOW_MS && pc == lastPairPc &&
                n1 != null && proof != null &&
                Crypto.constantTimeEquals(n1, lastPairN1 ?: ByteArray(0)) &&
                Crypto.constantTimeEquals(proof, lastPairProof ?: ByteArray(0))
            return if (same) lastPairResp else err("already")
        }
        if (now < lockUntil) return null // bloqueado: se ignora
        if (pc.isEmpty() || n1 == null || n1.size != 16 || proof == null || proof.size != 32) return err("format")

        val k0 = Crypto.k0(store.code)
        val expected = Crypto.pairProof(k0, pc, n1)
        if (!Crypto.constantTimeEquals(expected, proof)) {
            // el mismo pedido reenviado no cuenta otra vez (repetirlo no prueba otro codigo)
            if (lock.isResend("$pc|${Crypto.hex(n1)}|${Crypto.hex(proof)}", now)) return err("code")
            val block = lock.fail(from)
            if (block > 0) {
                store.newCode()
                lockUntil = now + block
            }
            saveLock()
            return err("code")
        }
        val n2 = ByteArray(16).also { rnd.nextBytes(it) }
        val k = Crypto.sessionKey(k0, n1, n2)
        synchronized(replayLock) {
            store.savePairing(pc, pcName, k)
            restartReplay()
            key = k
        }
        store.newCode() // el codigo se regenera tras emparejar
        resetLock()
        pairGeneration++
        val resp = JSONObject().put("t", "paired").put("n2", Crypto.hex(n2))
            .put("proof", Crypto.hex(Crypto.phoneProof(k, n1, n2))).toString()
        lastPairPc = pc; lastPairN1 = n1; lastPairProof = proof; lastPairResp = resp; lastPairAt = now
        return resp
    }

    /** Desafio de direccion (la PC lo pide antes de mandar audio). Si no corresponde, silencio. */
    private fun handleAlive(j: JSONObject): String? {
        val mac = Crypto.aliveReply(
            key, pcId, j.optString("pc"), j.optString("ip"),
            Crypto.unhex(j.optString("n")), Crypto.unhex(j.optString("mac")), ::localIpv4
        ) ?: return null
        return JSONObject().put("t", "alive").put("mac", Crypto.hex(mac)).toString()
    }

    /** Direcciones IPv4 propias en la red local (sin loopback ni enlaces punto a punto como una VPN). */
    private fun localIpv4(): List<String> = try {
        NetworkInterface.getNetworkInterfaces().toList()
            .filter { it.isUp && !it.isLoopback && !it.isPointToPoint }
            .flatMap { it.inetAddresses.toList() }
            .filterIsInstance<Inet4Address>()
            .mapNotNull { it.hostAddress }
    } catch (e: Exception) {
        emptyList()
    }

    private fun handleUnpair(j: JSONObject): String? {
        val k = key ?: return err("unpaired")
        val pc = j.optString("pc")
        val mac = Crypto.unhex(j.optString("mac")) ?: return err("format")
        if (pc != store.pcId || !Crypto.constantTimeEquals(Crypto.unpairMac(k, pc), mac)) return err("mac")
        forget()
        return JSONObject().put("t", "unpaired").toString()
    }
}
