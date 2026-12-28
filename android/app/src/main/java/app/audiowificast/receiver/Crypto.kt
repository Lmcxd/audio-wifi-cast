package app.audiowificast.receiver

import java.security.MessageDigest
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Cryptographic functions of protocol v1 (docs/protocol-v1.md).
 * PURE file: uses only the JVM standard library (no Android dependencies),
 * so the unit tests run on the PC.
 */
object Crypto {
    const val MAGIC = 0xA7
    const val VERSION = 1
    const val HEADER_LEN = 16
    const val SIG_LEN = 8
    const val MIN_PACKET = 28 // header (16) + signature (8) + at least 1 frame (4)

    fun sha256(data: ByteArray): ByteArray = MessageDigest.getInstance("SHA-256").digest(data)

    fun hmacSha256(key: ByteArray, data: ByteArray): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        return mac.doFinal(data)
    }

    /** H(k, a, b, ...) = HMAC-SHA256(k, a || 0x00 || b || ...): parts separated by a 0x00 byte. */
    fun h(key: ByteArray, vararg parts: ByteArray): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        parts.forEachIndexed { i, p ->
            if (i > 0) out.write(0)
            out.write(p)
        }
        return hmacSha256(key, out.toByteArray())
    }

    private fun s(text: String) = text.toByteArray(Charsets.UTF_8)

    /** k0 = SHA256("awc1|" + code) */
    fun k0(code: String): ByteArray = sha256(s("awc1|$code"))

    /** PC proof: H(k0, "pair", pc_id, n1) */
    fun pairProof(k0: ByteArray, pcId: String, n1: ByteArray): ByteArray =
        h(k0, s("pair"), s(pcId), n1)

    /** Session key: K = H(k0, "key", n1, n2) */
    fun sessionKey(k0: ByteArray, n1: ByteArray, n2: ByteArray): ByteArray =
        h(k0, s("key"), n1, n2)

    /** Phone proof: H(K, "phone", n1, n2) */
    fun phoneProof(key: ByteArray, n1: ByteArray, n2: ByteArray): ByteArray =
        h(key, s("phone"), n1, n2)

    /** Forget MAC: H(K, "unpair", pc_id) */
    fun unpairMac(key: ByteArray, pcId: String): ByteArray = h(key, s("unpair"), s(pcId))

    /** MAC of the address challenge sent by the PC: H(K, "alive-req", pc_id, n, ip) */
    fun aliveRequestMac(key: ByteArray, pcId: String, n: ByteArray, ip: String): ByteArray =
        h(key, s("alive-req"), s(pcId), n, s(ip))

    /** Phone's reply to the challenge: H(K, "alive", n, ip) */
    fun aliveMac(key: ByteArray, n: ByteArray, ip: String): ByteArray = h(key, s("alive"), n, s(ip))

    /**
     * Decides whether to answer an address challenge and with which MAC (null = do not answer). Only if
     * we are paired (`key`) with that PC, the request is signed and `ip` is one of our own addresses:
     * this way a middleman announcing our id with its IP cannot forward the challenge to us.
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

    /** Constant-time comparison. */
    fun constantTimeEquals(a: ByteArray, b: ByteArray): Boolean = MessageDigest.isEqual(a, b)

    /** Audio packet signature: HMAC(K, header(16) || PCM)[0..8]. `len` = length of header+PCM. */
    fun signature(key: ByteArray, buf: ByteArray, len: Int): ByteArray {
        val mac = Mac.getInstance("HmacSHA256")
        mac.init(SecretKeySpec(key, "HmacSHA256"))
        mac.update(buf, 0, len)
        return mac.doFinal().copyOfRange(0, SIG_LEN)
    }

    /** Builds a complete packet (header + PCM + signature). Used by the tests (the PC has its own version). */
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

    /** Verifies magic, version, length (>= 28) and signature (constant time). */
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

    /** Returns null if the text is not valid hex (even length). */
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
