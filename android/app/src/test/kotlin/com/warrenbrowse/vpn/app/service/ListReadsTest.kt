package com.warrenbrowse.vpn.app.service

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Test

/**
 * When Android reads the list again while no tunnel carries traffic. The
 * timings themselves are the shared Rust crate's (`warren-list-reads`, tested
 * there); [desktopRules] restates them so the JVM test needs no native library,
 * and these tests pin how the reads are driven: when they start, what skips
 * one, that one never holds a dial, and what is told when one is answered.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class ListReadsTest {

    private object desktopRules : ListReadSchedule {
        private val gaps =
            listOf(15L, 30L, 15L, 15L, 15L, 15L) + List(7) { 30L } + List(50) { 120L }

        override fun outageDueMs(read: Int, jitter: Double): Long =
            gaps.take(read + 1).sum() * 1_000 + (gaps[read] * 200 * jitter).toLong()

        override fun outageGapMs(read: Int): Long = gaps[read] * 1_000

        override fun refusalReadDue(
            elapsedMs: Long,
            answered: Int,
            failures: Int,
            jitter: Double,
        ): Boolean {
            val floor = minOf(2_000L shl (maxOf(failures, 1) - 1).coerceAtMost(8), 30_000L)
            return when {
                elapsedMs < 0 -> true
                answered == 1 -> elapsedMs >= 30_000
                else -> elapsedMs >= floor + (floor * 0.5 * jitter).toLong()
            }
        }

        override fun heldUpMs(): Long = 15_000
    }

    private class Harness(scope: TestScope, answers: () -> Boolean = { true }) {
        val readsAtMs = mutableListOf<Long>()
        var told = 0
        val reads =
            ListReads(
                scope = scope.backgroundScope,
                read = {
                    readsAtMs += scope.testScheduler.currentTime
                    answers()
                },
                onRead = { told++ },
                schedule = desktopRules,
                nowMs = { scope.testScheduler.currentTime },
                // The middle of the spread: no move.
                jitter = { 0.5 },
            )
    }

    @Test
    fun `an outage is read on the desktop schedule until a tunnel comes up`() = runTest {
        val h = Harness(this)

        h.reads.onOutage()
        advanceTimeBy(106_000)
        h.reads.stop()
        advanceTimeBy(600_000)

        assertEquals(listOf(15_000L, 45_000L, 60_000L, 75_000L, 90_000L, 105_000L), h.readsAtMs)
        assertEquals(6, h.told, "each answered read is told")
    }

    @Test
    fun `a tunnel up for less than 15 s keeps the outage schedule`() = runTest {
        val h = Harness(this)

        h.reads.onOutage()
        advanceTimeBy(40_000)
        h.reads.onTunnelUp()
        advanceTimeBy(10_000)
        h.reads.onOutage()
        advanceTimeBy(26_000)

        // The read due at 45 s comes as the tunnel goes down again, at 50 s.
        assertEquals(listOf(15_000L, 50_000L, 60_000L, 75_000L), h.readsAtMs)
    }

    @Test
    fun `a tunnel that stays up 15 s ends the outage and the next one starts afresh`() = runTest {
        val h = Harness(this)

        h.reads.onOutage()
        advanceTimeBy(20_000)
        h.reads.onTunnelUp()
        advanceTimeBy(80_000)
        h.reads.onOutage()
        advanceTimeBy(16_000)

        assertEquals(listOf(15_000L, 115_000L), h.readsAtMs)
    }

    @Test
    fun `a refusal reads at once and the next one waits out the shared floor`() = runTest {
        val h = Harness(this)

        h.reads.onRefusal()
        runCurrent()
        advanceTimeBy(10_000)
        h.reads.onRefusal()
        runCurrent()
        advanceTimeBy(20_000)
        h.reads.onRefusal()
        runCurrent()

        assertEquals(listOf(0L, 30_000L), h.readsAtMs, "an answered read stands for 30 s")
    }

    @Test
    fun `refusals whose reads fail read again after 2 then 4 s with the drawn spread`() = runTest {
        val h = Harness(this, answers = { false })

        repeat(10) {
            h.reads.onRefusal()
            runCurrent()
            advanceTimeBy(1_000)
        }

        // A quarter added to each floor by the drawn 0.5: 2.5 s, then 5 s.
        assertEquals(listOf(0L, 3_000L, 8_000L), h.readsAtMs)
        assertEquals(0, h.told, "an unanswered read moves nothing")
    }

    @Test
    fun `a refusal read answered within the gap skips the outage read`() = runTest {
        val h = Harness(this)

        h.reads.onOutage()
        advanceTimeBy(5_000)
        h.reads.onRefusal()
        runCurrent()
        advanceTimeBy(41_000)

        // 15 s comes 10 s after the refusal's answer, under its 15 s gap; 45 s
        // comes 40 s after it.
        assertEquals(listOf(5_000L, 45_000L), h.readsAtMs)
    }

    /**
     * The refusal and the outage hand their reads to coroutines of their own: both calls return
     * while both reads hang, so the dial that asked goes on.
     */
    @Test
    fun `a read never holds the dial that asked for it`() = runTest {
        val never = CompletableDeferred<Boolean>()
        val inFlight = java.util.concurrent.atomic.AtomicInteger()
        val reads =
            ListReads(
                scope = backgroundScope,
                read = {
                    inFlight.incrementAndGet()
                    never.await()
                },
                onRead = {},
                schedule = desktopRules,
                nowMs = { testScheduler.currentTime },
                // The middle of the draw: the first outage read lands at 15 s.
                jitter = { 0.5 },
            )

        reads.onRefusal()
        reads.onOutage()
        advanceTimeBy(16_000)

        assertEquals(2, inFlight.get(), "the refusal's read and the outage's first one are out")
        assertFalse(never.isCompleted, "and neither has an answer")
    }

    /** Past a read that went out, a tunnel that comes up parks every read due after it. */
    @Test
    fun `no outage read goes out once a tunnel is up`() = runTest {
        val h = Harness(this)

        h.reads.onOutage()
        advanceTimeBy(16_000)
        assertEquals(listOf(15_000L), h.readsAtMs, "the first read went out")
        h.reads.onTunnelUp()
        advanceTimeBy(600_000)

        assertEquals(listOf(15_000L), h.readsAtMs)
    }
}
