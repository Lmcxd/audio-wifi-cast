package app.audiowificast.receiver

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PairLockTest {
    private fun round(l: PairLock, ip: String = "10.0.0.2"): Long {
        repeat(4) { assertEquals(0L, l.fail(ip)) }
        return l.fail(ip)
    }

    @Test fun doublesEachRoundUpToOneHour() {
        val l = PairLock()
        val got = List(10) { round(l) / 1000 }
        assertEquals(listOf(30L, 60, 120, 240, 480, 960, 1920, 3600, 3600, 3600), got)
        assertEquals(50L, l.totalFails)
    }

    @Test fun manyRoundsDoNotOverflow() {
        assertEquals(3_600_000L, PairLock().durationMs(Int.MAX_VALUE))
    }

    @Test fun resetGoesBackToTheStart() {
        val l = PairLock()
        round(l); round(l); l.fail("10.0.0.2")
        l.reset()
        assertEquals(0L, l.totalFails)
        assertEquals(emptyList<String>(), l.sources)
        assertEquals(30_000L, round(l))
    }

    @Test fun restoresWhatWasSaved() {
        val l = PairLock()
        l.restore(4, 2, listOf("10.0.0.9", ""))
        assertEquals(14L, l.totalFails)
        assertEquals(listOf("10.0.0.9"), l.sources)
        assertEquals(120_000L, l.fail("10.0.0.9"))
    }

    @Test fun keepsTheLatestIpsWithoutRepeats() {
        val l = PairLock()
        listOf("a", "b", "a", "c", "d").forEach { l.fail(it) }
        assertEquals(listOf("d", "c", "a"), l.sources)
    }

    @Test fun theSameResentRequestIsNotAnotherAttempt() {
        val l = PairLock()
        assertFalse(l.isResend("a", 1000))
        assertTrue(l.isResend("a", 3000))
        assertFalse(l.isResend("b", 3100))
        assertFalse(l.isResend("a", 3200)) // alternating requests does count
        assertFalse(l.isResend("a", 3200 + PairLock.RESEND_WINDOW_MS)) // expired
        l.reset()
        assertFalse(l.isResend("a", 3300 + PairLock.RESEND_WINDOW_MS))
    }

    @Test fun remainingIsBoundedEvenIfTheClockChanges() {
        val l = PairLock()
        assertEquals(0L, l.remainingMs(1_000_000, 0))
        round(l)
        assertEquals(10_000L, l.remainingMs(50_000, 40_000))
        assertEquals(0L, l.remainingMs(50_000, 60_000))
        assertEquals(30_000L, l.remainingMs(50_000_000, 0)) // clock behind
    }
}
