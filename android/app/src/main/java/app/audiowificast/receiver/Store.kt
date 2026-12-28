package app.audiowificast.receiver

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import java.security.SecureRandom

/** SharedPreferences persistence: id, name, paired PC, key K (hex), current code, buffer. */
class Store(ctx: Context) {
    private val p: SharedPreferences = ctx.applicationContext.getSharedPreferences("awc", Context.MODE_PRIVATE)
    private val rnd = SecureRandom()

    /** Device id: 16 random hex digits, generated only once. */
    val deviceId: String
        get() = p.getString("id", null) ?: Crypto.hex(ByteArray(8).also { rnd.nextBytes(it) }).also {
            p.edit().putString("id", it).apply()
        }

    var name: String
        get() = p.getString("name", null) ?: Build.MODEL
        set(v) { p.edit().putString("name", v).apply() }

    var pcId: String
        get() = p.getString("pc_id", "") ?: ""
        private set(v) { p.edit().putString("pc_id", v).apply() }

    var pcName: String
        get() = p.getString("pc_name", "") ?: ""
        private set(v) { p.edit().putString("pc_name", v).apply() }

    /** Key K in hex ("" if not paired). */
    var keyHex: String
        get() = p.getString("K", "") ?: ""
        private set(v) { p.edit().putString("K", v).apply() }

    /** Current 6-digit code (created the first time). */
    var code: String
        get() = p.getString("code", null) ?: newCode()
        private set(v) { p.edit().putString("code", v).apply() }

    var prefill: Int
        get() = p.getInt("prefill", 720)
        set(v) { p.edit().putInt("prefill", v).apply() }

    // --- lock after failed attempts (see PairLock) ---
    val lockFails: Int get() = p.getInt("lock_fails", 0)
    val lockRounds: Int get() = p.getInt("lock_rounds", 0)
    /** End of the lock in wall-clock time (ms): survives phone reboots. */
    val lockEnd: Long get() = p.getLong("lock_end", 0L)
    val lockSources: List<String> get() = (p.getString("lock_ips", "") ?: "").split(',').filter { it.isNotEmpty() }

    fun saveLock(fails: Int, rounds: Int, endWallMs: Long, sources: List<String>) {
        p.edit().putInt("lock_fails", fails).putInt("lock_rounds", rounds).putLong("lock_end", endWallMs)
            .putString("lock_ips", sources.joinToString(",")).apply()
    }

    fun newCode(): String {
        val c = "%06d".format(rnd.nextInt(1_000_000))
        code = c
        return c
    }

    /** Maximum audio ts_us accepted with the current key (see ReplayGuard). */
    var replayMax: Long
        get() = p.getLong("ts_max", 0L)
        set(v) { p.edit().putLong("ts_max", v).apply() }

    fun savePairing(pcId: String, pcName: String, key: ByteArray) {
        p.edit().putString("pc_id", pcId).putString("pc_name", pcName).putString("K", Crypto.hex(key))
            .remove("ts_max").commit()
    }

    fun clearPairing() {
        p.edit().remove("pc_id").remove("pc_name").remove("K").remove("ts_max").commit()
    }
}
