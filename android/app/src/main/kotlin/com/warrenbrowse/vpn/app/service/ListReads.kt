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

    /** How long a tunnel must stay up to end the outage: a shorter one keeps its schedule. */
    fun heldUpMs(): Long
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

    override fun heldUpMs(): Long = WarrenJni.outageHeldUpMillis()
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
 *   read was answered within that gap. A tunnel that stays up 15 s ends it; one
 *   that goes down again sooner keeps its schedule, the reads it spanned taken
 *   as one read when it goes down.
 *
 * A read never gates a dial: it runs in its own coroutine, the dial goes on
 * with the list held, and [onRead] is told once a read is answered so the
 * caller can move a session off an exit the list now withdraws. [read] goes
 * out on a socket that leaves on the physical network, so none starts while a
 * tunnel is up, and the native side refuses the connect of one under way once
 * the engine has published Connected; a read that connected first may finish
 * beside it, for at most the transport's 15 s.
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
    // The outage under way: when it started, the read due next, and since when
    // a tunnel has been up in it (null while it is down).
    private var outageStartMs: Long? = null
    private var nextRead = 0
    private var upSinceMs: Long? = null
    private var outage: Job? = null
    private var lastRefusalRead: RefusalRead? = null
    private var refusalAnsweredAtMs: Long? = null

    /**
     * The tunnel the user wants went down: read on the outage schedule. A tunnel that came up for
     * less than the held time keeps the outage it interrupted.
     */
    fun onOutage() {
        synchronized(lock) {
            tunnelUp = false
            val upFor = upSinceMs?.let { nowMs() - it }
            upSinceMs = null
            val resumes = outageStartMs != null && (upFor == null || upFor < schedule.heldUpMs())
            if (resumes && outage?.isActive == true) return
            if (!resumes) {
                outageStartMs = nowMs()
                nextRead = 0
            }
            outage?.cancel()
            outage = scope.launch { readThroughOutage() }
        }
    }

    /**
     * A tunnel carries traffic: no read starts beside it. The outage ends once it has stayed up for
     * the held time, and goes on if it drops sooner.
     */
    fun onTunnelUp() {
        synchronized(lock) {
            tunnelUp = true
            if (upSinceMs == null) upSinceMs = nowMs()
        }
    }

    /** No tunnel is wanted: no read goes out until the next outage, which starts afresh. */
    fun stop() {
        synchronized(lock) {
            tunnelUp = true
            outage?.cancel()
            outage = null
            outageStartMs = null
            upSinceMs = null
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

    private suspend fun readThroughOutage() {
        while (true) {
            val (startMs, next) =
                synchronized(lock) {
                    val start = outageStartMs ?: return
                    // The reads a tunnel spanned are one read now.
                    while (start + schedule.outageDueMs(nextRead + 1, 0.0) <= nowMs()) nextRead++
                    start to nextRead
                }
            val dueMs = startMs + schedule.outageDueMs(next, jitter() * 2 - 1)
            val waitMs = dueMs - nowMs()
            if (waitMs > 0) delay(waitMs)
            val skip =
                synchronized(lock) {
                    if (tunnelUp) {
                        // Parked with the read still due: the next outage
                        // takes it, or the held time ends the outage.
                        val heldUp = upSinceMs?.let { nowMs() - it >= schedule.heldUpMs() } == true
                        if (heldUp) outageStartMs = null
                        return
                    }
                    nextRead = next + 1
                    refusalAnsweredAtMs?.let { nowMs() - it < schedule.outageGapMs(next) } == true
                }
            if (!skip && read()) onRead()
        }
    }
}
