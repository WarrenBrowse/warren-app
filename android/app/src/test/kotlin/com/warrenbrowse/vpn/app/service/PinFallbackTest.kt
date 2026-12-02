package com.warrenbrowse.vpn.app.service

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runTest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * How Android drives the way back to a pin. The hold and the cadence are the shared Rust crate's
 * (`warren-pin-return`, tested there and in `warren-jni/src/pin_fallback.rs`); [heldRule] restates
 * them on the test clock so the JVM test needs no native library.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PinFallbackTest {

    private class heldRule(private val scope: TestScope) : PinReturnRule {
        val left = mutableListOf<String>()
        var returns = 0
        private var polls = 0
        private var servableSince: Long? = null

        override fun left(pin: String) {
            left += pin
            polls = 0
            servableSince = null
        }

        override fun returned() {
            returns++
        }

        override fun decide(pin: String, servable: Boolean, fresh: Boolean): Long {
            val now = scope.testScheduler.currentTime
            if (!servable) {
                servableSince = null
                return PinReturnRule.STAY
            }
            val since = servableSince ?: now.also { servableSince = it }
            val held = now - since
            return if (held >= 60_000 && fresh) PinReturnRule.RETURN else 60_000 - held
        }

        override fun pollDelayMs(jitter: Double): Long {
            val since = servableSince
            return when {
                left.isEmpty() -> -1
                since != null ->
                    (since + 60_000 - scope.testScheduler.currentTime).takeIf { it > 0 } ?: 30_000
                else -> minOf(30_000L shl polls++, 120_000L)
            }
        }
    }

    private class Harness(scope: TestScope) {
        val rule = heldRule(scope)
        val readsAtMs = mutableListOf<Long>()
        var servable = false
        var returnedAtMs: Long? = null
        val fallback =
            PinFallback(
                scope = scope.backgroundScope,
                rule = rule,
                readList = {
                    readsAtMs += scope.testScheduler.currentTime
                    true
                },
                pinServable = { servable },
                returnToPin = { returnedAtMs = scope.testScheduler.currentTime },
            )
    }

    @Test
    fun `off the pin the list is read on the shared cadence and the user is told`() = runTest {
        val h = Harness(this)

        h.fallback.onConnected("EE")
        advanceTimeBy(211_000)

        assertTrue(h.fallback.active.value)
        assertEquals(listOf("EE"), h.rule.left)
        assertEquals(listOf(30_000L, 90_000L, 210_000L), h.readsAtMs)
    }

    @Test
    fun `the session returns to the pin once it stayed servable for the hold`() = runTest {
        val h = Harness(this)
        h.fallback.onConnected("EE")
        advanceTimeBy(31_000)

        // The drain ends: the next read finds the pin servable and the hold starts.
        h.servable = true
        advanceTimeBy(60_000)
        assertEquals(null, h.returnedAtMs, "not before the hold")
        advanceTimeBy(60_000)

        assertEquals(150_000L, h.returnedAtMs)
        h.fallback.onConnected(null)
        assertFalse(h.fallback.active.value)
        assertEquals(1, h.rule.returns)
    }

    @Test
    fun `a pin still withdrawn keeps the session where it is`() = runTest {
        val h = Harness(this)
        h.fallback.onConnected("EE")

        advanceTimeBy(600_000)

        assertEquals(null, h.returnedAtMs)
        assertTrue(h.fallback.active.value)
    }

    @Test
    fun `no read goes out through a tunnel that is down`() = runTest {
        val h = Harness(this)
        h.fallback.onConnected("EE")
        h.fallback.pause()

        advanceTimeBy(600_000)

        assertTrue(h.readsAtMs.isEmpty())
        assertTrue(h.fallback.active.value, "still off the pin")
    }

    @Test
    fun `a disconnect clears the notice`() = runTest {
        val h = Harness(this)
        h.fallback.onConnected("EE")

        h.fallback.stop()

        assertFalse(h.fallback.active.value)
    }
}
