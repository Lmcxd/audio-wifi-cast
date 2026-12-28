package app.audiowificast.receiver

import app.audiowificast.receiver.ReplayGuard.Verdict.DUPLICATE
import app.audiowificast.receiver.ReplayGuard.Verdict.OK
import app.audiowificast.receiver.ReplayGuard.Verdict.OLD
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ReplayGuardTest {
    private val t = 1_700_000_000_000_000L // sample ts_us

    @Test fun acceptsInOrderAndSmallReordering() {
        val g = ReplayGuard()
        assertEquals(OK, g.check(t, 1, 0))
        assertEquals(OK, g.check(t + 10_000, 3, 0))
        assertEquals(OK, g.check(t + 5_000, 2, 0))
        assertEquals(t + 10_000, g.maxTs)
    }

    @Test fun rejectsRepeats() {
        val g = ReplayGuard()
        g.check(t, 1, 0)
        assertEquals(DUPLICATE, g.check(t, 1, 0))
        g.check(t + 1_000_000, 2, 0)
        assertEquals(OLD, g.check(t, 1, 0))
        assertEquals(OLD, g.check(t + 800_000, 9, 0)) // right at the edge of the tolerance
        assertEquals(OK, g.check(t + 800_001, 10, 0))
    }

    @Test fun afterRestoreAcceptsNothingEarlier() {
        val g = ReplayGuard()
        g.reset(t)
        assertEquals(OLD, g.check(t - 1000, 1, 0))
        assertEquals(OLD, g.check(t, 2, 0))
        assertEquals(OK, g.check(t + 5000, 3, 0))
        assertEquals(OLD, g.check(t - 1000, 1, 0))
    }

    @Test fun clockBehindIsReportedAndRepairingFixesIt() {
        val g = ReplayGuard()
        g.check(t, 1, 0)
        val back = t - 3_600_000_000L
        assertEquals(OLD, g.check(back, 2, 1000))
        assertFalse(g.blocked(1000))
        for (ms in 1000L..4000L step 500) g.check(back + ms * 1000, ms, ms)
        assertTrue(g.blocked(4100))
        assertFalse(g.blocked(10_000)) // they stopped arriving
        g.reset()
        assertFalse(g.blocked(4100))
        assertEquals(OK, g.check(back, 1, 5000))
    }

    @Test fun recoversWhenTheClockExceedsTheMaximum() {
        val g = ReplayGuard()
        g.check(t, 1, 0)
        for (ms in 0L..3000L step 500) g.check(t - 10_000_000, ms, ms)
        assertEquals(OK, g.check(t + 1, 99, 3100))
        assertFalse(g.blocked(3100))
    }

    @Test fun isolatedOldBurstsDoNotWarn() {
        val g = ReplayGuard()
        g.check(t, 1, 0)
        g.check(t - 1_000_000, 2, 0)
        g.check(t - 1_000_000, 3, 60_000)
        assertFalse(g.blocked(60_000))
    }
}
