package app.audiowificast.receiver

import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import java.security.SecureRandom

/** Persistencia en SharedPreferences: id, nombre, PC emparejada, clave K (hex), codigo actual, colchon. */
class Store(ctx: Context) {
    private val p: SharedPreferences = ctx.applicationContext.getSharedPreferences("awc", Context.MODE_PRIVATE)
    private val rnd = SecureRandom()

    /** Id del dispositivo: 16 hex aleatorios, se genera una sola vez. */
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

    /** Clave K en hex ("" si no esta emparejado). */
    var keyHex: String
        get() = p.getString("K", "") ?: ""
        private set(v) { p.edit().putString("K", v).apply() }

    /** Codigo de 6 digitos vigente (se crea la primera vez). */
    var code: String
        get() = p.getString("code", null) ?: newCode()
        private set(v) { p.edit().putString("code", v).apply() }

    var prefill: Int
        get() = p.getInt("prefill", 720)
        set(v) { p.edit().putInt("prefill", v).apply() }

    fun newCode(): String {
        val c = "%06d".format(rnd.nextInt(1_000_000))
        code = c
        return c
    }

    fun savePairing(pcId: String, pcName: String, key: ByteArray) {
        p.edit().putString("pc_id", pcId).putString("pc_name", pcName).putString("K", Crypto.hex(key)).commit()
    }

    fun clearPairing() {
        p.edit().remove("pc_id").remove("pc_name").remove("K").commit()
    }
}
