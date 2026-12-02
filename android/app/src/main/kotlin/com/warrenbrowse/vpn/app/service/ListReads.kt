package com.warrenbrowse.vpn.app.service

import com.warrenbrowse.vpn.jni.WarrenJni
import kotlin.random.Random
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * When the list is read again, from the crate the desktop daemon reads it on
 * (`warren-list-reads`, across JNI): the outage schedule and the refusal floors.
 */
interface ListReadSchedule {
    /** Milliseconds from the start of an outage to the read numbered [read]. */
    fun outageDueMs(read: Int, jitter: Double): Long

    /** Milliseconds between the outage read numbered [read] and the one before it. */
    fun outageGapMs(read: Int): Long

    /** Whether a refusal asks for a read, given the last one a refusal asked for. */
    fun refusalReadDue(elapsedMs: Long, answered: Int, failures: Int, jitter: Double): Boolean
}

/** The production [ListReadSchedule]: the shared Rust crate. */
object JniListReadSchedule : ListReadSchedule {
    override fun outageDueMs(read: Int, jitter: Double): Long =
        WarrenJni.outageReadDueMillis(read, jitter)

    override fun outageGapMs(read: Int): Long = WarrenJni.outageReadGapMillis(read)

    override fun refusalReadDue(
        elapsedMs: Long,
        answered: Int,
        failures: Int,
        jitter: Double,
    ): Boolean = WarrenJni.refusalReadDue(elapsedMs, answered, failures, jitter)
}

/**
 * The reads of the signed exit list Android takes while no tunnel carries
 * traffic, on the desktop daemon's rules. The catalogue the dials pick from is
 * otherwise an hour old, while a stale mark is believed for only 600 s after
 * its read and a drain shows only in a list read since it started.
 *
 * - A dial refusal (a maintenance drain closing the setup) reads the list at
 *   once, then no sooner than 30 s after an answered read, or after 2, 4, 8, 16
 *   then 30 s with jitter while the reads fail.
 * - An outage (the tunnel the user wants went down) reads it 15 s and 45 s in,
 *   every 15 s from 60 s to 105 s, every 30 s to about 5 min, then every 2 min,
 *   each moved by up to a fifth of its gap; a read is skipped when a refusal's
 *   read was answered within that gap. A tunnel that comes up ends it.
 *
 * A read never gates a dial: it runs in its own coroutine, the dial goes on
 * with the list held, and [onRead] is told once a read is answered so the
 * caller can move a session off an exit the list now withdraws. [read] goes
 * out on a socket that leaves on the physical network, so it is never asked
 * for while a tunnel is up.
 */
class ListReads(
    private val scope: CoroutineScope,
    /** Reads the list outside the tunnel and publishes it: true when the API answered. */
    private val read: suspend () -> Boolean,
    private val onRead: suspend () -> Unit,
    private val schedule: ListReadSchedule,
    private val nowMs: () -> Long,
    private val jitter: () -> Double = { Random.nextDouble() },
) {
    private data class RefusalRead(
        val askedAtMs: Long,
        /** -1 while it runs, 0 failed, 1 answered. */
        val answered: Int,
        val failures: Int,
        val jitter: Double,
    )

    private val lock = Any()
    private var tunnelUp = false
    private var outage: Job? = null
    private var lastRefusalRead: RefusalRead? = null
    private var refusalAnsweredAtMs: Long? = null

    /** The tunnel the user wants went down: read on the outage schedule until one comes up. */
    fun onOutage() {
        synchronized(lock) {
            tunnelUp = false
            if (outage?.isActive == true) return
            val startMs = nowMs()
            outage = scope.launch { readThroughOutage(startMs) }
        }
    }

    /** A tunnel carries traffic again, or none is wanted: no read goes out until the next outage. */
    fun stop() {
        synchronized(lock) {
            tunnelUp = true
            outage?.cancel()
            outage = null
        }
    }

    /**
     * A dial was refused: read now, unless the shared floors say the last read still stands. A
     * refusal only comes from a dial, so no tunnel carries traffic when it is told.
     */
    fun onRefusal() {
        val asked =
            synchronized(lock) {
                val last = lastRefusalRead
                val due =
                    schedule.refusalReadDue(
                        elapsedMs = last?.let { nowMs() - it.askedAtMs } ?: -1L,
                        answered = last?.answered ?: -1,
                        failures = last?.failures ?: 0,
                        jitter = last?.jitter ?: 0.0,
                    )
                if (!due) return
                val failures = last?.takeIf { it.answered != 1 }?.failures ?: 0
                RefusalRead(nowMs(), -1, failures, jitter()).also { lastRefusalRead = it }
            }
        scope.launch {
            val answered = read()
            synchronized(lock) {
                if (lastRefusalRead?.askedAtMs == asked.askedAtMs) {
                    lastRefusalRead =
                        asked.copy(
                            answered = if (answered) 1 else 0,
                            failures = if (answered) 0 else asked.failures + 1,
                        )
                }
                if (answered) refusalAnsweredAtMs = nowMs()
            }
            if (answered) onRead()
        }
    }

    private suspend fun readThroughOutage(startMs: Long) {
        var next = 0
        while (true) {
            val dueMs = startMs + schedule.outageDueMs(next, jitter() * 2 - 1)
            val waitMs = dueMs - nowMs()
            if (waitMs > 0) delay(waitMs)
            val skip =
                synchronized(lock) {
                    tunnelUp ||
                        refusalAnsweredAtMs?.let { nowMs() - it < schedule.outageGapMs(next) } ==
                            true
                }
            if (!skip && read()) onRead()
            next++
        }
    }
}
