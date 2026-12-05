package app.audiowificast.receiver

import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Funciones criptograficas del protocolo v1 (docs/protocol-v1.md).
 * Archivo PURO: solo usa la biblioteca estandar de la JVM (sin dependencias de Android),
 * asi las pruebas unitarias corren en la PC.
 */
object Crypto {
    const val MAGIC = 0xA7
    const val VERSION = 1
    const val HEADER_LEN = 16
    const val SIG_LEN = 8
    const val MIN_PACKET = 28 // encabezado (16) + firma (8) + al menos 1 cuadro (4)

    fun sha256(data: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(data)

    fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    /** H(k, a, b, ...) = HMAC-SHA256(k, a || 0x00 || b || ...): partes separadas por un byte 0x00. */
    fun h(key: ByteArray, vararg parts: ByteArray): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        parts.forEachIndexed { i, p ->
            if (i > 0) out.write(0)
            out.write(p)
        }
        return hmacSha256(key, out.toByteArray())
    }

    private fun s(text: String) = text.toByteArray(Charsets.UTF_8)

    /** k0 = SHA256("awc1|" + codigo) */
    fun k0(code: String): ByteArray = sha256(s("awc1|$code"))

    /** Prueba de la PC: H(k0, "pair", pc_id, n1) */
    fun pairProof(k0: ByteArray, pcId: String, n1: ByteArray): ByteArray =
        h(k0, s("pair"), s(pcId), n1)

    /** Clave de sesion: K = H(k0, "key", n1, n2) */
    fun sessionKey(k0: ByteArray, n1: ByteArray, n2: ByteArray): ByteArray =
        h(k0, s("key"), n1, n2)

    /** Prueba del celular: H(K, "phone", n1, n2) */
    fun phoneProof(key: ByteArray, n1: ByteArray, n2: ByteArray): ByteArray =
        h(key, s("phone"), n1, n2)

    /** MAC de olvidar: H(K, "unpair", pc_id) */
    fun unpairMac(key: ByteArray, pcId: String): ByteArray = h(key, s("unpair"), s(pcId))

    /** MAC del desafio de direccion que manda la PC: H(K, "alive-req", pc_id, n, ip) */
    fun aliveRequestMac(key: ByteArray, pcId: String, n: ByteArray, ip: String): ByteArray =
        h(key, s("alive-req"), s(pcId), n, s(ip))

    /** Respuesta del celular al desafio: H(K, "alive", n, ip) */
    fun aliveMac(key: ByteArray, n: ByteArray, ip: String): ByteArray = h(key, s("alive"), n, s(ip))

    /**
     * Decide si se contesta un desafio de direccion y con que MAC (null = no contestar). Solo si se
     * esta emparejado (`key`) con esa PC, el pedido viene firmado y `ip` es una direccion propia:
     * asi un intermediario que anuncia nuestro id con su IP no puede reenviarnos el desafio.
     */
    fun aliveReply(
        key: ByteArray?, pairedPc: String, pc: String, ip: String, n: ByteArray?, mac: ByteArray?,
        localIps: () -> Collection<String>
    ): ByteArray? {
        if (key == null || pc != pairedPc || n == null || n.size != 16 || mac == null) return null
        if (!constantTimeEquals(aliveRequestMac(key, pc, n, ip), mac)) return null
        if (ip !in localIps()) return null
        return aliveMac(key, n, ip)
    }

    /** Comparacion en tiempo constante. */
    fun constantTimeEquals(a: ByteArray, b: ByteArray): Boolean = MessageDigest.isEqual(a, b)

    /** Firma de paquete de audio: HMAC(K, encabezado(16) || PCM)[0..8]. `len` = largo de encabezado+PCM. */
    fun signature(key: ByteArray, buf: ByteArray, len: Int): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        mac.update(buf, 0, len)
        return mac.doFinal().copyOfRange(0, SIG_LEN)
    }

    /** Arma un paquete completo (encabezado + PCM + firma). Lo usan las pruebas (la PC tiene su propia version). */
    fun buildPacket(key: ByteArray, seq: Long, tsUs: Long, pcm: ByteArray): ByteArray {
        val total = HEADER_LEN + pcm.size + SIG_LEN
        val out = ByteArray(total)
        out[0] = MAGIC.toByte()
        out[1] = VERSION.toByte()
        // flags (2 bytes) = 0
        for (i in 0 until 4) out[4 + i] = (seq ushr (8 * i)).toByte()
        for (i in 0 until 8) out[8 + i] = (tsUs ushr (8 * i)).toByte()
        System.arraycopy(pcm, 0, out, HEADER_LEN, pcm.size)
        val sig = signature(key, out, HEADER_LEN + pcm.size)
        System.arraycopy(sig, 0, out, HEADER_LEN + pcm.size, SIG_LEN)
        return out
    }

    enum class PacketCheck { OK, BAD_FORMAT, BAD_SIGNATURE }

    /** Verifica magic, version, longitud (>= 28) y firma (tiempo constante). */
    fun verifyPacket(key: ByteArray, buf: ByteArray, len: Int): PacketCheck {
        if (len < MIN_PACKET) return PacketCheck.BAD_FORMAT
        if ((buf[0].toInt() and 0xff) != MAGIC || (buf[1].toInt() and 0xff) != VERSION) return PacketCheck.BAD_FORMAT
        val body = len - SIG_LEN
        val expected = signature(key, buf, body)
        val got = buf.copyOfRange(body, len)
        return if (constantTimeEquals(expected, got)) PacketCheck.OK else PacketCheck.BAD_SIGNATURE
    }

    fun seqOf(buf: ByteArray): Long =
        (buf[4].toLong() and 0xff) or ((buf[5].toLong() and 0xff) shl 8) or
            ((buf[6].toLong() and 0xff) shl 16) or ((buf[7].toLong() and 0xff) shl 24)

    fun tsOf(buf: ByteArray): Long {
        var v = 0L
        for (i in 7 downTo 0) v = (v shl 8) or (buf[8 + i].toLong() and 0xff)
        return v
    }

    private const val HEXCHARS = "0123456789abcdef"

    fun hex(b: ByteArray): String {
        val sb = StringBuilder(b.size * 2)
        for (x in b) {
            sb.append(HEXCHARS[(x.toInt() shr 4) and 0xf]).append(HEXCHARS[x.toInt() and 0xf])
        }
        return sb.toString()
    }

    /** Devuelve null si el texto no es hex valido (largo par). */
    fun unhex(t: String): ByteArray? {
        if (t.length % 2 != 0) return null
        val out = ByteArray(t.length / 2)
        for (i in out.indices) {
            val hi = Character.digit(t[2 * i], 16)
            val lo = Character.digit(t[2 * i + 1], 16)
            if (hi < 0 || lo < 0) return null
            out[i] = ((hi shl 4) or lo).toByte()
        }
        return out
    }
}
