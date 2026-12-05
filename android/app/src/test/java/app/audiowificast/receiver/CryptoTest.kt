package app.audiowificast.receiver

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Verifica EXACTAMENTE los vectores de prueba de docs/protocol-v1.md. */
class CryptoTest {
    private val code = "123456"
    private val pcId = "pc-test"
    private val n1 = Crypto.unhex("000102030405060708090a0b0c0d0e0f")!!
    private val n2 = Crypto.unhex("101112131415161718191a1b1c1d1e1f")!!
    private val k0 = Crypto.k0(code)
    private val key = Crypto.sessionKey(k0, n1, n2)

    @Test fun k0Vector() =
        assertEquals("52e9e67bd4115ea7b4030ef97195276603eeca136f839e507b76ed32a42d1283", Crypto.hex(k0))

    @Test fun pcProofVector() =
        assertEquals("8ff7d83761d3933a1c36a91307627e4b7a249c5b8853710265a1b9f001858902",
            Crypto.hex(Crypto.pairProof(k0, pcId, n1)))

    @Test fun keyVector() =
        assertEquals("a95d7a534df93be1b13b411bdd3d88735ffa9a510bab22918302cac6f02bbc73", Crypto.hex(key))

    @Test fun phoneProofVector() =
        assertEquals("87453cb5d6b4c449aba5544cc7568f0adb4faa9f930ab9b92bd902f3af21032f",
            Crypto.hex(Crypto.phoneProof(key, n1, n2)))

    @Test fun unpairMacVector() =
        assertEquals("18cc45c584bff3ae4a1e965a0d20c72b1f40980c1b89057de33c782feaf84c3c",
            Crypto.hex(Crypto.unpairMac(key, pcId)))

    private val aliveN = Crypto.unhex("202122232425262728292a2b2c2d2e2f")!!
    private val aliveIp = "192.0.2.10"

    @Test fun aliveVectors() {
        assertEquals("1957c6ed5d263fff35bc2448445e4c06fc33c326ff2a8f29d4b56981aea11869",
            Crypto.hex(Crypto.aliveRequestMac(key, pcId, aliveN, aliveIp)))
        assertEquals("4bb54dc04e7d4368249ba0318ad2a0988035c1b77c8f4da7a08f9524369f3b3b",
            Crypto.hex(Crypto.aliveMac(key, aliveN, aliveIp)))
    }

    @Test fun aliveOnlyAnswersOwnPcAndOwnIp() {
        val req = Crypto.aliveRequestMac(key, pcId, aliveN, aliveIp)
        val mine = { listOf(aliveIp) }
        assertEquals(Crypto.hex(Crypto.aliveMac(key, aliveN, aliveIp)),
            Crypto.hex(Crypto.aliveReply(key, pcId, pcId, aliveIp, aliveN, req, mine)!!))
        // sin emparejar, otra PC, pedido sin firma valida, n mal formado
        assertNull(Crypto.aliveReply(null, "", pcId, aliveIp, aliveN, req, mine))
        assertNull(Crypto.aliveReply(key, "otra-pc", pcId, aliveIp, aliveN, req, mine))
        assertNull(Crypto.aliveReply(key, pcId, pcId, aliveIp, aliveN, ByteArray(32), mine))
        assertNull(Crypto.aliveReply(key, pcId, pcId, aliveIp, null, req, mine))
        assertNull(Crypto.aliveReply(key, pcId, pcId, aliveIp, ByteArray(8), req, mine))
        // desafio reenviado por un intermediario: la IP no es nuestra
        val other = "192.0.2.66"
        val relayed = Crypto.aliveRequestMac(key, pcId, aliveN, other)
        assertNull(Crypto.aliveReply(key, pcId, pcId, other, aliveN, relayed, mine))
        // y si cambia la IP para que sea la nuestra, la firma del pedido ya no vale
        assertNull(Crypto.aliveReply(key, pcId, pcId, aliveIp, aliveN, relayed, mine))
    }

    @Test fun audioPacketVector() {
        val pcm = Crypto.unhex("0100ffff0200feff")!!
        val pkt = Crypto.buildPacket(key, 42, 1234567890123L, pcm)
        assertEquals("a70100002a000000cb04fb711f010000", Crypto.hex(pkt.copyOfRange(0, 16)))
        assertEquals("0100ffff0200feff", Crypto.hex(pkt.copyOfRange(16, 24)))
        assertEquals("ce6cadebe0561871", Crypto.hex(pkt.copyOfRange(24, 32)))
        assertEquals(Crypto.PacketCheck.OK, Crypto.verifyPacket(key, pkt, pkt.size))
        assertEquals(42L, Crypto.seqOf(pkt))
        assertEquals(1234567890123L, Crypto.tsOf(pkt))
    }

    @Test fun rejectsBadPackets() {
        val pkt = Crypto.buildPacket(key, 1, 2, ByteArray(960))
        val badSig = pkt.copyOf().also { it[100] = (it[100] + 1).toByte() }
        assertEquals(Crypto.PacketCheck.BAD_SIGNATURE, Crypto.verifyPacket(key, badSig, badSig.size))
        val badMagic = pkt.copyOf().also { it[0] = 0 }
        assertEquals(Crypto.PacketCheck.BAD_FORMAT, Crypto.verifyPacket(key, badMagic, badMagic.size))
        val badVer = pkt.copyOf().also { it[1] = 2 }
        assertEquals(Crypto.PacketCheck.BAD_FORMAT, Crypto.verifyPacket(key, badVer, badVer.size))
        assertEquals(Crypto.PacketCheck.BAD_FORMAT, Crypto.verifyPacket(key, pkt, 27))
        assertEquals(Crypto.PacketCheck.BAD_SIGNATURE, Crypto.verifyPacket(ByteArray(32), pkt, pkt.size))
    }

    @Test fun hexRoundTrip() {
        assertEquals("00ff10", Crypto.hex(Crypto.unhex("00ff10")!!))
        assertNull(Crypto.unhex("zz"))
        assertNull(Crypto.unhex("abc"))
    }
}
