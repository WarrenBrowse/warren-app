package com.warrenbrowse.vpn.app.service

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.jni.WarrenJni
import kotlin.random.Random
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * The way back to a location pin, the shared rule of `warren-pin-return` the desktop daemon and the
 * SDK run, across JNI.
 */
interface PinReturnRule {
    /** The session connected outside [pin]. */
    fun left(pin: String)

    /** The session is back on its pin. */
    fun returned()

    /** [FREE], [STAY], [RETURN], or the milliseconds the hold has left. */
    fun decide(pin: String, servable: Boolean, fresh: Boolean): Long

    /** Milliseconds to the next read of the list off the pin, -1 on the pin. */
    fun pollDelayMs(jitter: Double): Long

    companion object {
        const val FREE = -1L
        const val STAY = -2L
        const val RETURN = -3L
    }
}

/** The production [PinReturnRule]: the shared Rust crate. */
object JniPinReturnRule : PinReturnRule {
    override fun left(pin: String) = WarrenJni.pinLeft(pin)

    override fun returned() = WarrenJni.pinReturned()

    override fun decide(pin: String, servable: Boolean, fresh: Boolean): Long =
        WarrenJni.pinDecide(pin, servable, fresh)

    override fun pollDelayMs(jitter: Double): Long = WarrenJni.pinPollDelayMillis(jitter)
}

/**
 * A pinned location yields to a withdrawal the operator signed, for as long as the withdrawal lasts
 * (the desktop rule, incident 2026-12-01): when the signed list withdraws every usable exit of the
 * pin, the session connects through another location, the user is told the chosen one is under
 * maintenance, and the session goes back once the pin stayed servable for the hold.
 *
 * While the session runs elsewhere the list is read on the shared cadence (30 s after leaving, then
 * 60 s, then every 120 s, every 30 min after an hour), through the tunnel ([readList] takes the
 * app's ordinary socket, which the tunnel carries), and [returnToPin] dials the pin once [rule]
 * says so. A read never moves the session by itself: [pinServable] judges the list the read
 * published.
 */
class PinFallback(
    private val scope: CoroutineScope,
    private val rule: PinReturnRule,
    /** Reads the list through the tunnel and publishes it: true when the API answered. */
    private val readList: suspend () -> Boolean,
    /** Whether the list held now finds an exit in the pin to dial. */
    private val pinServable: () -> Boolean,
    /** Dials the pin again: false when no config on the pin could be built, so nothing moved. */
    private val returnToPin: suspend () -> Boolean,
    private val jitter: () -> Double = { Random.nextDouble() },
) {
    private val _active = MutableStateFlow(false)

    /** True while the session runs outside the pin the user chose. */
    val active: StateFlow<Boolean> = _active.asStateFlow()

    private val lock = Any()
    private var pin: String? = null
    private var polls: Job? = null

    /**
     * A session is up: outside the pin keyed [offPin], or on it (null). Off the pin, the reads
     * start; back on it, the episode ends.
     */
    fun onConnected(offPin: String?) {
        synchronized(lock) {
            if (offPin == null) {
                if (pin != null) rule.returned()
                pin = null
                polls?.cancel()
                polls = null
                _active.value = false
                return
            }
            if (pin != offPin) rule.left(offPin)
            pin = offPin
            _active.value = true
            if (polls?.isActive == true) return
            polls = scope.launch { readUntilReturn(offPin) }
        }
    }

    /** No session carries traffic: the reads through the tunnel stop until one is up again. */
    fun pause() {
        synchronized(lock) {
            polls?.cancel()
            polls = null
        }
    }

    /**
     * No session will carry traffic again without the user (a disconnect, a refusal no redial
     * lifts): nothing is shown, the shared rule forgets the episode, and the next connect decides
     * afresh.
     */
    fun stop() {
        synchronized(lock) {
            polls?.cancel()
            polls = null
            if (pin != null) rule.returned()
            pin = null
            _active.value = false
        }
    }

    /**
     * Reads on the shared cadence until the rule says to go back, then goes back. A return that
     * cannot be dialled (no config on the pin could be built) leaves the session where it is, still
     * named, and the reads go on.
     */
    private suspend fun readUntilReturn(offPin: String) {
        var reading = true
        while (reading) {
            val wait = rule.pollDelayMs(jitter())
            if (wait < 0) break
            delay(wait)
            val fresh = readList()
            reading =
                when (rule.decide(offPin, pinServable(), fresh)) {
                    PinReturnRule.FREE -> false
                    PinReturnRule.RETURN -> !goBack()
                    else -> true
                }
        }
    }

    private suspend fun goBack(): Boolean {
        Logger.i("PinFallback: the pinned location served through the hold; returning")
        val moved = returnToPin()
        if (!moved)
            Logger.w("PinFallback: no config on the pinned location could be built; staying")
        return moved
    }
}
