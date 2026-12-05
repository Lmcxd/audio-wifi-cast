package app.audiowificast.receiver

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import org.json.JSONObject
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
    private val main = Handler(Looper.getMainLooper())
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
    @Volatile var recNote = ""
    @Volatile var notifyDenied = false

    /** Clave K actual (null = sin emparejar). La lee el hilo de audio. */
    @Volatile var key: ByteArray? = null
        private set
    /** Se incrementa en cada cambio de emparejamiento: el hilo de audio reinicia su secuencia. */
    @Volatile var pairGeneration = 0
        private set

    // --- emparejamiento ---
    private var fails = 0
    @Volatile private var lockUntil = 0L

    @Synchronized
    fun init(ctx: Context) {
        if (::store.isInitialized) return
        store = Store(ctx)
        store.deviceId // fuerza la creacion del id
        store.code     // fuerza la creacion del codigo
        val k = Crypto.unhex(store.keyHex)
        key = if (k != null && k.size == 32 && store.pcId.isNotEmpty()) k else null
        targetFrames = store.prefill
        exportRec(ctx.applicationContext) // rescata una grabacion hecha con la version anterior
    }

    val deviceId: String get() = store.deviceId
    val deviceName: String get() = store.name
    val pcId: String get() = if (key != null) store.pcId else ""
    val pcName: String get() = store.pcName
    val paired: Boolean get() = key != null
    val code: String get() = store.code
    val lockedSecondsLeft: Int
        get() = ((lockUntil - SystemClock.elapsedRealtime() + 999) / 1000).toInt().coerceAtLeast(0)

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

    /** "Olvidar PC" desde el celular: borra clave y pc_id y genera codigo nuevo. */
    @Synchronized
    fun forget() {
        store.clearPairing()
        store.newCode()
        fails = 0
        lockUntil = 0
        key = null
        pairGeneration++
    }

    private fun err(e: String) = JSONObject().put("t", "error").put("e", e).toString()

    /**
     * Procesa un datagrama de control y devuelve la respuesta (o null si se ignora).
     * Corre en el hilo de control del servicio.
     */
    @Synchronized
    fun handleControl(text: String): String? {
        val j = try { JSONObject(text) } catch (e: Exception) { return null }
        return when (j.optString("t")) {
            "info" -> infoJson().toString()
            "pair" -> handlePair(j)
            "unpair" -> handleUnpair(j)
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

    private fun handlePair(j: JSONObject): String? {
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
            fails++
            if (fails >= MAX_FAILS) {
                fails = 0
                store.newCode()
                lockUntil = now + LOCK_MS
            }
            return err("code")
        }
        val n2 = ByteArray(16).also { rnd.nextBytes(it) }
        val k = Crypto.sessionKey(k0, n1, n2)
        store.savePairing(pc, pcName, k)
        store.newCode() // el codigo se regenera tras emparejar
        fails = 0
        lockUntil = 0
        key = k
        pairGeneration++
        val resp = JSONObject().put("t", "paired").put("n2", Crypto.hex(n2))
            .put("proof", Crypto.hex(Crypto.phoneProof(k, n1, n2))).toString()
        lastPairPc = pc; lastPairN1 = n1; lastPairProof = proof; lastPairResp = resp; lastPairAt = now
        return resp
    }

    private fun handleUnpair(j: JSONObject): String? {
        val k = key ?: return err("unpaired")
        val pc = j.optString("pc")
        val mac = Crypto.unhex(j.optString("mac")) ?: return err("format")
        if (pc != store.pcId || !Crypto.constantTimeEquals(Crypto.unpairMac(k, pc), mac)) return err("mac")
        forget()
        return JSONObject().put("t", "unpaired").toString()
    }

    /** Copia la ultima grabacion a la carpeta externa de la app (la lee `adb pull` sin root). */
    fun exportRec(ctx: Context): String? = try {
        val dst = ctx.getExternalFilesDir(null)
        if (dst == null) null else {
            var any = false
            for (n in listOf("out.pcm", "cb.csv", "pkt.csv")) {
                val f = java.io.File(ctx.filesDir, n)
                if (f.exists()) { f.copyTo(java.io.File(dst, n), overwrite = true); any = true }
            }
            if (any) dst.absolutePath else null
        }
    } catch (e: Exception) { null }

    /** Graba `secs` s de salida real + registros en filesDir (leer con adb run-as). */
    fun recordFor(ctx: Context, secs: Int) {
        if (!serviceRunning) { recNote = "inicie el servicio primero"; return }
        if (!NativeAudio.startRec()) { recNote = "sin memoria para grabar"; return }
        val dir = ctx.applicationContext.filesDir.absolutePath
        recNote = "grabando $secs s..."
        main.postDelayed({
            val frames = NativeAudio.stopRec(dir)
            val ext = exportRec(ctx.applicationContext)
            recNote = "guardado: $frames cuadros en ${ext ?: dir}"
        }, secs * 1000L)
    }
}
