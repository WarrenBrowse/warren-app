package com.warrenbrowse.vpn.app.service

import android.net.ConnectivityManager
import android.net.Network
import android.net.VpnService
import android.os.ParcelFileDescriptor
import com.warrenbrowse.talpid.model.Connectivity
import com.warrenbrowse.talpid.model.IpAvailability
import com.warrenbrowse.vpn.app.connectivity.RelayFamilies
import com.warrenbrowse.vpn.lib.model.AppExit
import com.warrenbrowse.vpn.lib.model.AppRouting
import com.warrenbrowse.vpn.lib.model.SplitTunnelMode
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import io.mockk.every
import io.mockk.mockk
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotEquals
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The network-handover path of [WarrenQuinnAdapter], driven through the
 * [WarrenTunnelPlatform] seam.
 *
 * Two properties are pinned here, and only the second one is about the user's
 * connection: the first is about a leak. A handover must reach the native
 * migration watchdog without tearing anything down, and the fallback that runs
 * when the watchdog gives up must establish the blocking TUN BEFORE it drops
 * the live one. Inverting that order hands traffic back to the physical
 * network with no interface capturing it.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class WarrenQuinnAdapterTest {

    private companion object {
        const val ESTABLISH_LIVE = "establish(live)"
        const val ESTABLISH_BLACKHOLE = "establish(blackhole)"
        const val ESTABLISH_LOCK_GUARD = "establish(lockGuard)"
        const val CLOSE_LOCK_GUARD = "close(lockGuard)"
        const val CONNECT_TUNNEL = "connectTunnel"
        const val DISCONNECT_TUNNEL = "disconnectTunnel"
        const val AWAIT_CLOSED = "awaitTunnelClosed"
        const val NOTIFY_NETWORK_CHANGED = "notifyNetworkChanged"
        const val CLOSE_ACTIVE = "close(activeTun)"
        const val RETIRE_API_POOL = "retireApiPool"
        const val NO_INTERFACE = "noInterfaceOpen"

        const val STATUS_CONNECTED = 2
        const val STATUS_DISCONNECTED = 0
        const val STATUS_RECONNECTING = 3
        const val STATUS_EXIT_LEAVING = 5
        const val STATUS_UNAUTHORIZED = 4
        const val STATUS_BANNED = 6
        const val STATUS_DEVICE_LIMIT = 7
        const val STATUS_NO_REACHABLE_ENTRY = 8
        const val STATUS_NO_SESSION_TOKEN = 9
        const val STATUS_DEVICE_REVOKED = 10
        const val STATUS_CLOCK_SKEW = 11
        const val STATUS_EXIT_BELOW_FLOOR = 12
        const val STATUS_ACCOUNT_CLOSED = 13

        const val SELF_PACKAGE = "com.warrenbrowse.vpn.test"

        const val PHRASE =
            "abandon abandon abandon abandon abandon abandon " +
                "abandon abandon abandon abandon abandon about"

        const val NANOS_PER_MILLI = 1_000_000L
    }

    /**
     * Records every platform call in order and lets a test drive the native
     * status the adapter watches. The file descriptors are mocks that record
     * their own `close()`, which is how the ordering assertion sees the live
     * TUN being dropped.
     *
     * The status generation mirrors the engine's: every published change
     * advances it and wakes a parked `awaitStatusChange`, and the native
     * connect and teardown publish too. [wakeOnChange] off models a wake that
     * was never delivered, so only the caller's timeout can return.
     */
    private class RecordingPlatform : WarrenTunnelPlatform {
        val calls = mutableListOf<String>()

        /** The thread each platform call ran on, by call name (last one wins). */
        val threads = mutableMapOf<String, String>()

        /** How many times the adapter read the native status. */
        val statusReads = AtomicInteger()

        @Volatile
        var wakeOnChange = true

        private val lock = ReentrantLock()
        private val changed = lock.newCondition()
        private var generation = 0L

        @Volatile
        var status: Int = STATUS_CONNECTED
            set(value) {
                field = value
                publish()
            }

        var callback: ConnectivityManager.NetworkCallback? = null

        private fun publish() =
            lock.withLock {
                generation++
                if (wakeOnChange) changed.signalAll()
            }

        /**
         * One interface of this app, kept up by every handle open on it: the adapter's, their
         * dups, and the one handed to the native session until that session stops. Android keeps
         * an interface for as long as one handle is open, and drops it with the last.
         */
        private inner class Interface(val kind: String) {
            var open = 0

            /**
             * Another interface of this app was established over this one: Android moved the
             * routes to it, so this one protects nothing any more, whatever handle stays open.
             */
            var replaced = false
        }

        private val interfaces = java.util.Collections.synchronizedList(mutableListOf<Interface>())

        /** The handles detached for the native side, by the number handed over. */
        private val detached = mutableMapOf<Int, Interface>()
        private var nextFd = 7

        /** The interface the native session reads, closed by its stop. */
        @Volatile private var nativeInterface: Interface? = null

        /**
         * Records [NO_INTERFACE] when no interface of this app is open any more (the lock guard,
         * which holds only the locked apps, does not count): from there every app's traffic is on
         * the physical network.
         */
        private fun noteOpen() {
            if (interfaces.none { it.kind != "lockGuard" && !it.replaced && it.open > 0 }) {
                calls += NO_INTERFACE
            }
        }

        /** How many coming `dup()` calls fail, as when the descriptor table is full. */
        val dupFailures = AtomicInteger(0)

        /** Every UID lookup the adapter made. */
        val uidLookups = AtomicInteger(0)

        /**
         * A handle on [iface], recorded as `close(tag)` when closed. A dup of a live interface's
         * handle is the adapter's own (`activeTun`); the handle `establish()` returns is `liveTun`.
         */
        private fun handle(iface: Interface, tag: String): ParcelFileDescriptor {
            iface.open++
            var owned = true
            val descriptor = mockk<ParcelFileDescriptor>(relaxed = true)
            every { descriptor.close() } answers {
                if (owned) {
                    owned = false
                    calls += "close($tag)"
                    iface.open--
                    noteOpen()
                }
            }
            every { descriptor.dup() } answers {
                if (dupFailures.getAndUpdate { if (it > 0) it - 1 else 0 } > 0) {
                    throw java.io.IOException("dup failed")
                }
                handle(iface, if (iface.kind == "live") "activeTun" else tag)
            }
            every { descriptor.detachFd() } answers {
                // The number now owns the handle: the native session closes it at its stop.
                owned = false
                val number = nextFd++
                detached[number] = iface
                number
            }
            return descriptor
        }

        private fun establishInterface(kind: String, tag: String): ParcelFileDescriptor {
            val iface = Interface(kind)
            if (kind != "lockGuard") {
                synchronized(interfaces) {
                    interfaces.filter { it.kind != "lockGuard" }.forEach { it.replaced = true }
                }
            }
            interfaces += iface
            return handle(iface, tag)
        }

        /** When set, the blocking interface cannot be established. */
        @Volatile
        var blackholeFails = false

        /** Every plan the adapter asked the platform to establish, in order. */
        val plans = java.util.Collections.synchronizedList(mutableListOf<WarrenTunInterfacePlan>())

        /** The packages the device reports as installed. */
        @Volatile
        var installed: Set<String> = emptySet()

        override val selfPackage: String = SELF_PACKAGE

        override fun isAppInstalled(packageName: String): Boolean = packageName in installed

        /** The UID each installed app runs under; a reinstall may give it another one. */
        val uids = java.util.concurrent.ConcurrentHashMap<String, Int>()

        override fun uidOf(packageName: String): Int? {
            uidLookups.incrementAndGet()
            return if (packageName in installed) {
                uids.getOrPut(packageName) { 10_000 + uids.size }
            } else {
                null
            }
        }

        override fun establish(plan: WarrenTunInterfacePlan): ParcelFileDescriptor? {
            val call =
                when {
                    plan.lockGuard -> ESTABLISH_LOCK_GUARD
                    plan.blocking -> ESTABLISH_BLACKHOLE
                    else -> ESTABLISH_LIVE
                }
            calls += call
            plans += plan
            threads[call] = Thread.currentThread().name
            return when {
                plan.lockGuard -> establishInterface("lockGuard", "lockGuard")
                plan.blocking && blackholeFails -> null
                plan.blocking -> establishInterface("blackhole", "blackhole")
                else -> establishInterface("live", "liveTun")
            }
        }

        /** The wire config of every dial, in order. */
        val configs = mutableListOf<String>()

        /** A status the native side reports as soon as a dial is issued, when set. */
        @Volatile
        var statusOnConnect: Int? = null

        /** When set, the dial parks in the native connect until it is opened. */
        @Volatile
        var connectGate: CountDownLatch? = null

        /** Runs inside each dial with its 1-based count, before its status lands. */
        @Volatile
        var beforeConnect: ((Int) -> Unit)? = null

        override fun connectTunnel(tunFd: Int, mnemonic: String, configJson: String): Int {
            nativeInterface = detached.remove(tunFd)
            calls += CONNECT_TUNNEL
            configs += configJson
            threads[CONNECT_TUNNEL] = Thread.currentThread().name
            beforeConnect?.invoke(configs.size)
            connectGate?.await()
            statusOnConnect?.let { status = it }
            publish()
            return 0
        }

        /** Whether the engine placed the entry outside the pinned entry country. */
        @Volatile
        var entryOutsidePinned = false

        override fun entryOutsidePin(): Boolean = entryOutsidePinned

        override fun disconnectTunnel() {
            nativeInterface?.let {
                it.open--
                nativeInterface = null
                noteOpen()
            }
            calls += DISCONNECT_TUNNEL
            threads[DISCONNECT_TUNNEL] = Thread.currentThread().name
            publish()
        }

        /** When set, the close wait parks until it is opened. */
        @Volatile
        var closeGate: CountDownLatch? = null

        override fun retireApiPool() {
            calls += RETIRE_API_POOL
        }

        override fun awaitTunnelClosed(timeoutMs: Long): Boolean {
            calls += AWAIT_CLOSED
            closeGate?.await()
            return true
        }

        override fun notifyNetworkChanged() {
            calls += NOTIFY_NETWORK_CHANGED
        }

        override fun awaitStatusChange(lastSeen: Long, timeoutMs: Long): Long =
            lock.withLock {
                var remainingNanos = timeoutMs * NANOS_PER_MILLI
                while (generation == lastSeen && remainingNanos > 0) {
                    remainingNanos = changed.awaitNanos(remainingNanos)
                }
                generation
            }

        // Read on every wake: recording them would drown the sequence.
        override fun tunnelStatus(): Int {
            statusReads.incrementAndGet()
            return status
        }

        override fun natPmpStatus(): String = "{\"state\":\"idle\"}"

        /** Every exit list the adapter handed the engine, in order. */
        val appRoutes = java.util.Collections.synchronizedList(mutableListOf<String>())

        override fun setAppRoutes(json: String) {
            appRoutes += json
        }

        /** What `getAppRoutesStatus` answers. */
        @Volatile
        var appRoutesStatus: String = "{\"routes\":[]}"
            set(value) {
                field = value
                publish()
            }

        override fun appRoutesStatus(): String = appRoutesStatus

        override fun autoRecoveryCount(): Int = 0

        /** The engine's dial refusal count; [refuse] raises it as a drained exit refuses. */
        @Volatile var refusals = 0L

        override fun dialRefusals(): Long = refusals

        /** The exit refused a redial: counted, and the watch woken as the engine wakes it. */
        fun refuse() {
            refusals += 1
            publish()
        }

        @Volatile
        var health: Int = PATH_HEALTH_HEALTHY
            set(value) {
                field = value
                publish()
            }

        override fun pathHealth(): Int = health

        @Volatile
        var mtuVerdict: Int = 0
            set(value) {
                field = value
                publish()
            }

        override fun effectiveMtu(): Int = mtuVerdict

        @Volatile
        var sealedPostQuantum: Boolean = false
            set(value) {
                field = value
                publish()
            }

        override fun postQuantumSealed(): Boolean = sealedPostQuantum

        @Volatile
        var carrier: Boolean = false
            set(value) {
                field = value
                publish()
            }

        override fun overCarrier(): Boolean = carrier

        /** The exit key of every exit-down report the adapter posted, in order. */
        val exitDownReports = mutableListOf<String>()

        override fun reportExitDown(mnemonic: String, exitPubkeyHex: String): String {
            exitDownReports += exitPubkeyHex
            return """{"ok":true}"""
        }

        override fun registerNetworkCallback(
            callback: ConnectivityManager.NetworkCallback
        ): Boolean {
            this.callback = callback
            return true
        }

        override fun unregisterNetworkCallback(callback: ConnectivityManager.NetworkCallback) {
            this.callback = null
        }

        /** What the fleet publishes; a test drives an IPv6-serving fleet by setting it. */
        var families: RelayFamilies = RelayFamilies.V4_ONLY

        override fun relayFamilies(config: WarrenTunnelConfig): RelayFamilies = families

        /** What `getBanVerdict` answers after a `Banned` edge. */
        @Volatile
        var banVerdict: String = "{}"

        override fun banVerdict(): String = banVerdict
    }

    private fun config() = WarrenTunnelConfig(
        exitPubkeyHex = "ab".repeat(32),
        exitEndpoint = "exit.example:443",
        walletPubkeyHex = "cd".repeat(32),
        lockdownMode = true,
    )

    private fun adapterWith(
        platform: RecordingPlatform,
        dispatcher: CoroutineDispatcher = Dispatchers.IO,
        failoverConfig: (WarrenTunnelConfig) -> WarrenTunnelConfig? = { null },
        hasFailoverExit: (WarrenTunnelConfig) -> Boolean = { false },
        dropRetryGraceMs: Long = 15_000L,
        connectivity: MutableStateFlow<Connectivity> = MutableStateFlow(Connectivity.PresumeOnline),
        splitMode: MutableStateFlow<SplitTunnelMode> = MutableStateFlow(SplitTunnelMode.Off),
        includedApps: MutableStateFlow<Set<String>> = MutableStateFlow(emptySet()),
        appExits: MutableStateFlow<Map<String, AppExit>> = MutableStateFlow(emptyMap()),
        lockedApps: MutableStateFlow<Set<String>> = MutableStateFlow(emptySet()),
        elapsedRealtimeMs: () -> Long = { 0L },
        listReadSchedule: ListReadSchedule? = null,
        readListOutsideTunnel: suspend () -> Boolean = { false },
        exitWithdrawn: (WarrenTunnelConfig) -> Boolean = { false },
        pinReturnRule: PinReturnRule? = null,
        offPinKey: (WarrenTunnelConfig) -> String? = { null },
        readListInTunnel: suspend () -> Boolean = { false },
        pinServable: () -> Boolean = { false },
        pinnedConfig: () -> WarrenTunnelConfig? = { null },
    ): WarrenQuinnAdapter {
        val settings = mockk<WarrenLocalSettingsRepository>(relaxed = true)
        every { settings.lockedApps } returns lockedApps
        every { settings.splitMode } returns splitMode
        every { settings.excludedApps } returns MutableStateFlow(emptySet())
        every { settings.includedApps } returns includedApps
        every { settings.appExits } returns appExits
        every { settings.appExitsEnabled } returns MutableStateFlow(true)
        return WarrenQuinnAdapter(
            vpnService = mockk<VpnService>(relaxed = true),
            connectivityManager = mockk<ConnectivityManager>(relaxed = true),
            settings = settings,
            connectivity = connectivity,
            platform = platform,
            dispatcher = dispatcher,
            failoverConfig = failoverConfig,
            hasFailoverExit = hasFailoverExit,
            dropRetryGraceMs = dropRetryGraceMs,
            elapsedRealtimeMs = elapsedRealtimeMs,
            listReadSchedule = listReadSchedule,
            readListOutsideTunnel = readListOutsideTunnel,
            exitWithdrawn = exitWithdrawn,
            pinReturnRule = pinReturnRule,
            offPinKey = offPinKey,
            readListInTunnel = readListInTunnel,
            pinServable = pinServable,
            pinnedConfig = pinnedConfig,
        )
    }

    /**
     * The shared way back on a test clock: the list read every 50 ms off the pin, and a return
     * once the pin stayed servable for [holdMs], confirmed by a read.
     */
    private class HoldRule(private val holdMs: Long) : PinReturnRule {
        val left = mutableListOf<String>()
        @Volatile var returns = 0
        @Volatile private var servableSince: Long? = null

        private fun now() = System.nanoTime() / NANOS_PER_MILLI

        override fun left(pin: String) {
            left += pin
            servableSince = null
        }

        override fun returned() {
            returns++
        }

        override fun decide(pin: String, servable: Boolean, fresh: Boolean): Long {
            if (!servable) {
                servableSince = null
                return PinReturnRule.STAY
            }
            val since = servableSince ?: now().also { servableSince = it }
            val held = now() - since
            return if (held >= holdMs && fresh) PinReturnRule.RETURN else holdMs - held
        }

        override fun pollDelayMs(jitter: Double): Long =
            servableSince?.let { maxOf(it + holdMs - now(), 1L) } ?: 50L
    }

    /**
     * The desktop rules on a test clock: a refusal reads at once, an outage reads 50 ms in and
     * every 50 ms after.
     */
    private object fastReads : ListReadSchedule {
        override fun outageDueMs(read: Int, jitter: Double): Long = 50L * (read + 1)

        override fun outageGapMs(read: Int): Long = 50L

        override fun refusalReadDue(
            elapsedMs: Long,
            answered: Int,
            failures: Int,
            jitter: Double,
        ): Boolean = elapsedMs < 0 || elapsedMs >= 200

        override fun heldUpMs(): Long = 200L
    }

    /** Counts the list reads a test's adapter takes, each answered. */
    private class ListReader {
        val reads = AtomicInteger()

        /** What the next answered read shows of the exit dialled. */
        @Volatile var withdraws = false

        @Volatile var answeredWithdrawal = false

        suspend fun read(): Boolean {
            reads.incrementAndGet()
            if (withdraws) answeredWithdrawal = true
            return true
        }
    }

    /** A dispatcher whose only thread carries a name an assertion can read. */
    private fun namedDispatcher(name: String): CoroutineDispatcher =
        Executors.newSingleThreadExecutor { runnable -> Thread(runnable, name) }
            .asCoroutineDispatcher()

    /**
     * Connect, then hand back the callback the adapter registered and a
     * recorder cleared of the connect sequence, so an assertion only sees what
     * the handover itself did.
     */
    private suspend fun connectedAdapter(
        platform: RecordingPlatform,
        baseline: Network = mockk<Network>(),
        connectivity: MutableStateFlow<Connectivity> = MutableStateFlow(Connectivity.PresumeOnline),
    ): Pair<WarrenQuinnAdapter, ConnectivityManager.NetworkCallback> {
        val adapter = adapterWith(platform, connectivity = connectivity)
        adapter.connect(config(), Mnemonic(PHRASE))
        val callback = platform.callback
        checkNotNull(callback) { "connect() must register a network callback" }
        // The status watch runs on its own IO thread; let it settle on
        // Connected first, so a handover is never raced by the very transition
        // that clears its pending flag.
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        // First sighting of a network is the session baseline, never a handover.
        callback.onAvailable(baseline)
        platform.calls.clear()
        return adapter to callback
    }

    /**
     * Await [predicate] in REAL time, or fail with what was recorded. The
     * adapter watches the native status on `Dispatchers.IO`, which
     * `runTest`'s virtual clock does not drive.
     *
     * The bound is wall-clock on a shared machine (the self-hosted runner can
     * be building four platforms of a release alongside this suite), and a
     * behaviour that is actually broken never satisfies the predicate at all,
     * so a generous bound costs nothing but the time of a genuine failure.
     * [detail] is read at that moment, to say what was observed instead.
     */
    private suspend fun awaitReal(
        what: String,
        detail: (() -> String)? = null,
        predicate: () -> Boolean,
    ) {
        withContext(Dispatchers.Default) {
            try {
                withTimeout(30_000) {
                    while (!predicate()) delay(20)
                }
            } catch (e: kotlinx.coroutines.TimeoutCancellationException) {
                val observed = detail?.invoke()?.let { ", observed $it" } ?: ""
                throw AssertionError(what + observed, e)
            }
        }
    }

    /**
     * The nominal handover: the adapter tells the native migration watchdog and
     * stops there. The live TUN keeps holding the routes and the session keeps
     * running, so a teardown here would be a 15 s outage the watchdog exists to
     * remove (and a blackhole nobody needs).
     */
    @Test
    fun `handover notifies native and does not tear down`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, callback) = connectedAdapter(platform)

        callback.onAvailable(mockk<Network>())

        val calls = platform.calls.toList()
        assertTrue(
            NOTIFY_NETWORK_CHANGED in calls,
            "a handover must reach the native migration watchdog, got: $calls"
        )
        assertFalse(
            DISCONNECT_TUNNEL in calls,
            "the nominal handover must not tear the session down, got: $calls"
        )
        assertFalse(
            ESTABLISH_BLACKHOLE in calls,
            "the live TUN still holds the routes, so no blackhole is needed, got: $calls"
        )
        assertFalse(
            CLOSE_ACTIVE in calls,
            "the live TUN must survive the migration, got: $calls"
        )
        adapter.disconnect()
    }

    /**
     * A handover reaches the app as two independent system events, and
     * `ConnectivityManager` does not order them. This is the gentle order, the
     * replacement is up before the old network goes away.
     */
    @Test
    fun `handover notifies native when the new network arrives before the old one is lost`() =
        runTest {
            val platform = RecordingPlatform()
            val old = mockk<Network>()
            val new = mockk<Network>()
            val (adapter, callback) = connectedAdapter(platform, baseline = old)

            callback.onAvailable(new)
            callback.onLost(old)

            val calls = platform.calls.toList()
            assertTrue(
                NOTIFY_NETWORK_CHANGED in calls,
                "a handover must reach the native migration watchdog, got: $calls"
            )
            assertFalse(
                DISCONNECT_TUNNEL in calls,
                "losing the network the datapath already left must not tear the session down, " +
                    "got: $calls"
            )
            adapter.disconnect()
        }

    /**
     * The abrupt order, which is what walking out of Wi-Fi range looks like:
     * the network carrying the datapath dies before its replacement is up.
     * Reading that replacement as a fresh session baseline skips the migration
     * silently, leaving the user on the slow teardown-and-redial fallback, so
     * losing the carrying network is itself a change event.
     */
    @Test
    fun `handover notifies native when the old network is lost before the new one arrives`() =
        runTest {
            val platform = RecordingPlatform()
            val old = mockk<Network>()
            val new = mockk<Network>()
            val (adapter, callback) = connectedAdapter(platform, baseline = old)

            callback.onLost(old)
            callback.onAvailable(new)

            val calls = platform.calls.toList()
            assertTrue(
                NOTIFY_NETWORK_CHANGED in calls,
                "the watchdog must be told whichever way the system orders the two events, " +
                    "got: $calls"
            )
            assertFalse(
                DISCONNECT_TUNNEL in calls,
                "the migration must still be tried before any teardown, got: $calls"
            )
            adapter.disconnect()
        }

    /**
     * The fallback, taken when the watchdog escalated and the native status went disconnected:
     * the session's interface holds the routes until the next session is dialled on it. A closed
     * TUN with no successor hands every packet straight back to the physical network, and an
     * interface established over it opens the moment of a swap.
     */
    @Test
    fun `fallback keeps the session's interface until the next session holds it`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, callback) = connectedAdapter(platform)

        callback.onAvailable(mockk<Network>())
        platform.statusOnConnect = STATUS_CONNECTED
        // The watchdog could neither migrate nor redial the path, so it ended
        // the session: that is what Kotlin sees as a disconnect.
        platform.status = STATUS_DISCONNECTED

        awaitReal("the escalation must reconnect on the held interface") {
            CONNECT_TUNNEL in platform.calls.toList()
        }
        assertNoInterfaceSwap(platform.calls.toList().dropWhile { it != RETIRE_API_POOL })
        adapter.disconnect()
    }
    /**
     * The same device, the same IPv6-only network, and a fleet that now
     * publishes an IPv6 entry: the retry must NOT park, because the dial can
     * succeed. This is what makes the gate a measurement rather than the
     * standing assumption that entry hops are IPv4 (topic 210, 2026-09-20).
     */
    @Test
    fun `ensure an ipv6 only network is dialed when the fleet publishes ipv6`() = runTest {
        val platform = RecordingPlatform()
        platform.families = RelayFamilies(RelayFamilies.IPV4 or RelayFamilies.IPV6)
        val connectivity =
            MutableStateFlow<Connectivity>(Connectivity.Online(IpAvailability.Ipv6))
        val adapter = adapterWith(platform, dropRetryGraceMs = 0L, connectivity = connectivity)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected on a v6-only network") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal("the retry must redial rather than park") {
            adapter.state.value is WarrenTunnelState.Connected && platform.configs.size >= 2
        }
        assertFalse(
            adapter.state.value.let {
                it is WarrenTunnelState.Blocking && it.noDialableNetwork
            },
            "a network the fleet can be dialed from must never read as undialable"
        )
        adapter.disconnect()
    }

    /**
     * The engine's own verdict (topic 210): the kernel routes none of the
     * entries this circuit may use. The phone browses fine, so the block must
     * say the network is the cause, and a redial on the same network would
     * only meet the same verdict: the retry waits for the network to change,
     * then dials again.
     */
    @Test
    fun `ensure a network that routes no entry is named and redialed only once it changes`() =
        runTest {
            val platform = RecordingPlatform()
            val connectivity =
                MutableStateFlow<Connectivity>(Connectivity.Online(IpAvailability.Ipv6))
            platform.families = RelayFamilies(RelayFamilies.IPV4 or RelayFamilies.IPV6)
            val adapter =
                adapterWith(platform, dropRetryGraceMs = 0L, connectivity = connectivity)
            platform.statusOnConnect = STATUS_NO_REACHABLE_ENTRY
            adapter.connect(config(), Mnemonic(PHRASE))

            awaitReal("the block must name the network") {
                val state = adapter.state.value
                state is WarrenTunnelState.Blocking && state.noDialableNetwork
            }
            Thread.sleep(300)
            assertEquals(1, platform.configs.size, "no redial on the same network")

            platform.statusOnConnect = STATUS_CONNECTED
            connectivity.value = Connectivity.Online(IpAvailability.Ipv4AndIpv6)
            awaitReal("the retry must dial once the network changed") {
                adapter.state.value is WarrenTunnelState.Connected && platform.configs.size == 2
            }
            adapter.disconnect()
        }

    /**
     * The network changed while the dial that met the verdict was in flight:
     * the verdict is about the network the dial left from, so the retry must
     * not wait for yet another change.
     */
    @Test
    fun `ensure a network that changed during the unroutable dial is dialed at once`() =
        runTest {
            val platform = RecordingPlatform()
            val connectivity =
                MutableStateFlow<Connectivity>(Connectivity.Online(IpAvailability.Ipv6))
            platform.families = RelayFamilies(RelayFamilies.IPV4 or RelayFamilies.IPV6)
            platform.beforeConnect = { dial ->
                if (dial == 1) {
                    connectivity.value = Connectivity.Online(IpAvailability.Ipv4AndIpv6)
                    platform.statusOnConnect = STATUS_NO_REACHABLE_ENTRY
                } else {
                    platform.statusOnConnect = STATUS_CONNECTED
                }
            }
            val adapter =
                adapterWith(platform, dropRetryGraceMs = 0L, connectivity = connectivity)
            adapter.connect(config(), Mnemonic(PHRASE))

            awaitReal("the retry must dial on the network the phone moved to") {
                adapter.state.value is WarrenTunnelState.Connected && platform.configs.size == 2
            }
            adapter.disconnect()
        }

    /**
     * The other park, and the one topic 210 actually hit first: the handover
     * fallback blacks traffic out and resets the state to Disconnected before
     * waiting, so a phone that walked onto an IPv6-only network sits blocked
     * with nothing on screen to explain it. The park raises the blocked state
     * itself here, and drops it again when a dialable network returns, since
     * the reconnect behind it needs Disconnected to pass its guard.
     */
    @Test
    fun `ensure a handover park on an ipv6 only network is named and then handed back`() =
        runTest {
            val platform = RecordingPlatform()
            val connectivity =
                MutableStateFlow<Connectivity>(Connectivity.Online(IpAvailability.Ipv4))
            val (adapter, callback) = connectedAdapter(platform, connectivity = connectivity)

            connectivity.value = Connectivity.Online(IpAvailability.Ipv6)
            callback.onAvailable(mockk<Network>())
            platform.statusOnConnect = STATUS_CONNECTED
            platform.status = STATUS_DISCONNECTED

            awaitReal("the handover park must name the network") {
                val state = adapter.state.value
                state is WarrenTunnelState.Blocking && state.noDialableNetwork
            }

            connectivity.value = Connectivity.Online(IpAvailability.Ipv4)
            awaitReal("the handover must resume once IPv4 is back") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            adapter.disconnect()
        }

    @Test
    fun `ensure a wedged datapath is exposed while the session stays connected`() = runTest {
        // The engine's dead-path watches cannot see this class: the transport
        // stays up and only the goodput prober notices nothing crosses. If the
        // adapter does not surface it, the UI keeps claiming protection on a
        // tunnel that carries nothing.
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        assertFalse(adapter.pathWedged.value, "a healthy path must not read as wedged")

        platform.health = PATH_HEALTH_DEGRADED_BOTH
        awaitReal("the wedge must reach the adapter") { adapter.pathWedged.value }
        assertTrue(adapter.state.value is WarrenTunnelState.Connected, "still Connected")

        // A last-mile shrink is NOT a wedge: it has its own MSS/PMTU handling
        // and must not be reported as a dead datapath.
        platform.health = PATH_HEALTH_DEGRADED_LARGE
        awaitReal("a large-frame degradation must not read as wedged") { !adapter.pathWedged.value }

        platform.health = PATH_HEALTH_HEALTHY
        awaitReal("recovery must clear the wedge") { !adapter.pathWedged.value }
        adapter.disconnect()
    }

    @Test
    fun `ensure a ban blocks with its token and lapse and is never redialed`() = runTest {
        // A suspension is terminal: no exit admits a banned wallet until the ban
        // lapses, so a retry would only knock on the same refusal. The block
        // keeps the verdict's [BANNED*] token, which is what the card keys the
        // suspension message on, and the lapse it dates the message with.
        val platform = RecordingPlatform()
        platform.banVerdict =
            """{"reason":"[BANNED_PORT_FORWARDING] access suspended for port-forwarding abuse",""" +
                """"lapses_at_unix_secs":1821536000}"""
        val adapter = adapterWith(platform, dropRetryGraceMs = 50L)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()

        platform.status = STATUS_BANNED
        awaitReal("the ban must block", { adapter.state.value.toString() }) {
            adapter.state.value is WarrenTunnelState.Blocking
        }

        val blocked = adapter.state.value as WarrenTunnelState.Blocking
        assertTrue(blocked.reason.startsWith("[BANNED_PORT_FORWARDING] "), blocked.reason)
        assertEquals(1_821_536_000L, blocked.banLapsesAtUnixSecs)
        assertFalse(blocked.expired, "a suspension is not an expiry")
        withContext(Dispatchers.Default) { delay(500) }
        assertFalse(CONNECT_TUNNEL in platform.calls, "a banned wallet must not be redialed")
        adapter.disconnect()
    }

    /**
     * Include-only fails closed whatever the lockdown setting: its blackhole holds only the
     * included apps, so a ban must not release them in clear.
     */
    @Test
    fun `ensure a ban in include-only with lockdown off keeps the included apps blocked`() =
        runTest {
            val platform = RecordingPlatform()
            platform.banVerdict =
                """{"reason":"[BANNED_PORT_FORWARDING] access suspended","lapses_at_unix_secs":1}"""
            val adapter =
                includeOnlyAdapter(
                    platform,
                    MutableStateFlow(setOf("org.bank")),
                    installed = setOf("org.bank"),
                    lockdown = false,
                    dropRetryGraceMs = 50L,
                )
            platform.calls.clear()

            platform.status = STATUS_BANNED
            awaitReal("the ban must block", { adapter.state.value.toString() }) {
                adapter.state.value is WarrenTunnelState.Blocking
            }
            assertTrue(ESTABLISH_BLACKHOLE in platform.calls.toList(), "${platform.calls}")
            assertFalse("close(blackhole)" in platform.calls.toList(), "${platform.calls}")
            adapter.disconnect()
        }

    @Test
    fun `ensure a device limit blocks with the too-many-connections token and is never redialed`() =
        runTest {
            // The exit refused another wallet-signed session because the
            // account already uses its maximum number of devices. A redial
            // meets the same count, and the expiry message would send a paying
            // user to renew for nothing: the block carries the token the card
            // reads "too many connections" from.
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 50L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.status = STATUS_DEVICE_LIMIT
            awaitReal("the device limit must block", { adapter.state.value.toString() }) {
                adapter.state.value is WarrenTunnelState.Blocking
            }

            val blocked = adapter.state.value as WarrenTunnelState.Blocking
            assertTrue(blocked.reason.startsWith("[TOO_MANY_CONNECTIONS] "), blocked.reason)
            assertFalse(blocked.expired, "a device limit is not an expiry")
            withContext(Dispatchers.Default) { delay(500) }
            assertFalse(CONNECT_TUNNEL in platform.calls, "a device limit must not be redialed")
            adapter.disconnect()
        }

    @Test
    fun `ensure a clock two exits refused blocks with the clock skew token and is never redialed`() =
        runTest {
            // Rust ends the session with this status once two different exits
            // refused this device's time. A redial meets the same refusal; the
            // block carries the token the card asks for automatic time on.
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 50L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.status = STATUS_CLOCK_SKEW
            awaitReal("a refused clock must block", { adapter.state.value.toString() }) {
                adapter.state.value is WarrenTunnelState.Blocking
            }

            val blocked = adapter.state.value as WarrenTunnelState.Blocking
            assertTrue(blocked.reason.startsWith("[CLOCK_SKEW] "), blocked.reason)
            assertFalse(blocked.expired, "a wrong clock is not an expiry")
            withContext(Dispatchers.Default) { delay(500) }
            assertFalse(CONNECT_TUNNEL in platform.calls, "a refused clock must not be redialed")
            adapter.disconnect()
        }

    @Test
    fun `ensure a session no token admits blocks as a drop under its own cause`() = runTest {
        // Rust ends a tokens-only session with this status when no token the
        // exit admits is at hand, for another reason than every token being
        // in use elsewhere (that one is the device limit). The refresh can
        // bring tokens, so it is a drop the policy blocks and redials after
        // its grace, named so the screens can offer the account's devices.
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        platform.status = STATUS_NO_SESSION_TOKEN
        awaitReal("a session with no token must block", { adapter.state.value.toString() }) {
            adapter.state.value is WarrenTunnelState.Blocking
        }

        val blocked = adapter.state.value as WarrenTunnelState.Blocking
        assertTrue(blocked.reason.startsWith("[NO_SESSION_TOKEN] "), blocked.reason)
        assertFalse(blocked.expired, "no token is not an expiry")
        assertFalse(blocked.flapping, "a drop the policy redials, not a parked tunnel")
        adapter.disconnect()
    }

    @Test
    fun `ensure a revoked device takes its tunnel down without a block and is never redialed`() =
        runTest {
            // Another device of the account revoked this one (warren-core doc
            // 115): the wallet is about to leave the device, so nothing can
            // dial again and a kill switch would hold the phone offline for an
            // app with no account. The tunnel comes down as on a disconnect,
            // lockdown or not.
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 50L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.status = STATUS_DEVICE_REVOKED
            awaitReal("the revocation must end the session", { adapter.state.value.toString() }) {
                adapter.state.value is WarrenTunnelState.Disconnected
            }

            assertTrue(DISCONNECT_TUNNEL in platform.calls, platform.calls.toString())
            assertFalse(ESTABLISH_BLACKHOLE in platform.calls, "a revoked device is not blocked")
            withContext(Dispatchers.Default) { delay(500) }
            assertFalse(CONNECT_TUNNEL in platform.calls, "a revoked device must not be redialed")
            assertEquals(WarrenTunnelState.Disconnected, adapter.state.value)
        }

    @Test
    fun `ensure a closed account takes its tunnel down without a block and is never redialed`() =
        runTest {
            // The API answered account_closed: the account moved to another
            // recovery phrase and the wallet leaves the device next, as on a
            // revoked device.
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 50L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.status = STATUS_ACCOUNT_CLOSED
            awaitReal("a closed account must end the session", { adapter.state.value.toString() }) {
                adapter.state.value is WarrenTunnelState.Disconnected
            }

            assertTrue(DISCONNECT_TUNNEL in platform.calls, platform.calls.toString())
            assertFalse(ESTABLISH_BLACKHOLE in platform.calls, "a closed account is not blocked")
            withContext(Dispatchers.Default) { delay(500) }
            assertFalse(CONNECT_TUNNEL in platform.calls, "a closed account must not be redialed")
            assertEquals(WarrenTunnelState.Disconnected, adapter.state.value)
        }

    @Test
    fun `ensure a dead egress reads as wedged`() = runTest {
        // The in-tunnel egress probe's own verdict: the exit answers the client
        // and forwards nothing to the internet. The goodput prober stays green
        // on it (the exit answers the tunnel gateway), so this value is the only
        // thing that can stop the card claiming protection.
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        assertFalse(adapter.pathWedged.value, "a healthy path must not read as wedged")

        platform.health = PATH_HEALTH_EGRESS_DEAD
        awaitReal("a dead egress must reach the adapter") { adapter.pathWedged.value }
        assertTrue(adapter.state.value is WarrenTunnelState.Connected, "still Connected")

        platform.health = PATH_HEALTH_HEALTHY
        awaitReal("recovery must clear the wedge") { !adapter.pathWedged.value }
        adapter.disconnect()
    }

    @Test
    fun `ensure the verdict that ended the session survives into the drop`() = runTest {
        // The egress verdict ENDS the session it fires on, in the same
        // millisecond, so a poll that read the health only after deciding the
        // session was gone would never see it: the whole detection would be
        // invisible above the FFI. The reading has to be taken before the drop
        // is acted on, so the card keeps saying "interrupted" while the
        // fail-closed policy blocks and redials.
        // The drop path stamps the flap detector off the framework clock.
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        assertFalse(adapter.pathWedged.value, "a healthy path must not read as wedged")

        platform.health = PATH_HEALTH_EGRESS_DEAD
        platform.status = STATUS_DISCONNECTED
        awaitReal("the verdict must survive the teardown it caused") {
            adapter.pathWedged.value
        }
        // The drop armed a 15 s retry that would redial, read the same
        // dead status and stamp the clock again once it is unmocked below,
        // in whichever test class happens to be running by then.
        adapter.disconnect()
    }

    @Test
    fun `ensure an exit switch waits for the old session to close before dialling`() = runTest {
        // Desktop sequences this through a Disconnecting state that awaits the
        // tunnel close event; Android used to signal the cancel and dial 40 ms
        // later, so the new session registered on the exit while the old one
        // still held the sticky inner IP. The exit then handed the downlink to
        // whichever side its takeover rule picked, and the fresh session was
        // black-holed until a probe killed it.
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        platform.calls.clear()

        adapter.reconnectWith(config())

        val closed = platform.calls.indexOf(AWAIT_CLOSED)
        val dialled = platform.calls.indexOf(CONNECT_TUNNEL)
        assertTrue(closed >= 0, "the reconnect must await the old session's close: ${platform.calls}")
        assertTrue(
            closed < dialled,
            "must await the close BEFORE dialling, got ${platform.calls}",
        )
        adapter.disconnect()
    }

    /**
     * A move from one tunnel to the next while the user still wants the VPN: the session stops and
     * the next one dials on the same interface. No interface is established in between (every
     * `establish()` over an interface of this app opens a moment in which a packet leaves on the
     * physical network), and the session's interface is never closed before the next session is
     * dialled on it. [calls] starts at the move.
     */
    private fun assertNoInterfaceSwap(calls: List<String>) {
        val stop = calls.indexOf(DISCONNECT_TUNNEL)
        val dial = calls.indexOf(CONNECT_TUNNEL)
        assertTrue(stop in 0 until dial, "the session stops, then the next one dials, got: $calls")
        assertFalse(
            NO_INTERFACE in calls.subList(stop, dial),
            "an interface of this app stays open from the stop to the next dial, got: $calls",
        )
        assertFalse(
            calls.subList(0, dial).any { it.startsWith("establish(") },
            "no interface is established before the next dial, got: $calls",
        )
        assertFalse(
            "close(blackhole)" in calls.subList(0, dial),
            "nothing is closed under the next session, got: $calls",
        )
    }

    /**
     * The app's own API pool closes before the blackhole goes up and before the session stops:
     * its connections' close goes through the tunnel that still carries them, never out on the
     * physical network with the tunnel's address once the interface is gone.
     */
    @Test
    fun `ensure a reconnect closes the app's api pool while the session still carries it`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)

            adapter.reconnect()

            val calls = platform.calls.toList()
            val retired = calls.indexOf(RETIRE_API_POOL)
            assertTrue(retired >= 0, "the pool must be retired, got: $calls")
            assertTrue(retired < calls.indexOf(DISCONNECT_TUNNEL), "before the stop: $calls")
            assertNoInterfaceSwap(calls)
            adapter.disconnect()
        }

    /** A user reconnect keeps the session's traffic captured from the old tunnel to the new one. */
    @Test
    fun `ensure a reconnect dials on the session's own interface and swaps none`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)

            adapter.reconnect()

            assertNoInterfaceSwap(platform.calls.toList())
            awaitReal("the reconnect must come back up") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            adapter.disconnect()
        }

    /**
     * A location pick, a shuffle, a settings change or the notification's Reconnect: each
     * rebuilds the config and reconnects with it, behind the blackhole of the new one.
     */
    @Test
    fun `ensure a reconnect with a rebuilt config dials on the session's own interface`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        val elsewhere =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")

        adapter.reconnectWith(elsewhere)

        assertNoInterfaceSwap(platform.calls.toList())
        assertTrue(platform.configs.last().contains("ef".repeat(32)))
        adapter.disconnect()
    }

    /**
     * A reconnect asked while the kill switch blocks (port forwarding's "assign a free
     * port" reconnects in any state) keeps the kill switch's blackhole until the next
     * tunnel is up; it used to close it at the teardown.
     */
    @Test
    fun `ensure a reconnect while the kill switch blocks keeps the interface throughout`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 600_000L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.status = STATUS_DISCONNECTED
            awaitReal("the drop must engage the kill switch") {
                adapter.state.value is WarrenTunnelState.Blocking
            }
            platform.calls.clear()
            platform.statusOnConnect = STATUS_CONNECTED

            adapter.reconnect()

            assertNoInterfaceSwap(platform.calls.toList())
            awaitReal("the reconnect must come back up") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            adapter.disconnect()
        }

    /**
     * A reconnect whose interface changes (local network sharing the user just allowed, say)
     * needs a new one: it is established once the session stopped, and the old interface closes
     * only after the new one replaced it, so some interface of this app holds the routes
     * throughout.
     */
    @Test
    fun `ensure a reconnect whose interface changes establishes the new one before the old goes`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)

            adapter.reconnectWith(config().copy(allowLan = true))

            val calls = platform.calls.toList()
            val stop = calls.indexOf(DISCONNECT_TUNNEL)
            val established = calls.indexOf(ESTABLISH_LIVE)
            assertTrue(
                established in stop until calls.lastIndexOf(CLOSE_ACTIVE),
                "the new interface replaces the old one before it closes, got: $calls",
            )
            assertFalse(
                NO_INTERFACE in calls.subList(stop, calls.indexOf(CONNECT_TUNNEL)),
                "an interface of this app stays open throughout, got: $calls",
            )
            adapter.disconnect()
        }
    /**
     * A user who disconnects while a reconnect waits for the old session to close ends
     * disconnected with the network free: the queued dial never runs, and nothing it would have
     * left behind (its blackhole, a kill switch for its failure) stays up.
     */
    @Test
    fun `ensure a disconnect during a reconnect's close wait drops the queued dial`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        val closing = CountDownLatch(1)
        platform.closeGate = closing

        val reconnect = launch(Dispatchers.Default) { adapter.reconnect() }
        awaitReal("the reconnect must wait for the old session to close") {
            AWAIT_CLOSED in platform.calls.toList()
        }
        withContext(Dispatchers.Default) { adapter.disconnect() }
        closing.countDown()
        withContext(Dispatchers.Default) { reconnect.join() }
        withContext(Dispatchers.Default) { delay(200) }

        val calls = platform.calls.toList()
        assertFalse(CONNECT_TUNNEL in calls, "the queued dial must not run, got: $calls")
        assertFalse(ESTABLISH_LIVE in calls, "nor establish a tunnel, got: $calls")
        assertEquals(
            calls.count { it == ESTABLISH_BLACKHOLE },
            calls.count { it == "close(blackhole)" },
            "no blackhole is left up, got: $calls",
        )
        assertEquals(WarrenTunnelState.Disconnected, adapter.state.value)
    }

    /**
     * A drop under lockdown, every app in the tunnel and no local network shared: the dead
     * session's interface already blocks what a blackhole would, so it stays as the kill switch and
     * no interface is swapped. With the local network shared it lets that network through, so a
     * blackhole replaces it, as before.
     */
    @Test
    fun `ensure a kill switch keeps the session's interface when it blocks what a blackhole would`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 600_000L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.status = STATUS_DISCONNECTED
            awaitReal("the drop must engage the kill switch") {
                adapter.state.value is WarrenTunnelState.Blocking
            }
            val calls = platform.calls.toList()
            assertFalse(calls.any { it.startsWith("establish(") }, "nothing swapped, got: $calls")
            assertFalse(CLOSE_ACTIVE in calls, "the session's interface stays, got: $calls")
            adapter.disconnect()

            val lan = RecordingPlatform()
            val shared = adapterWith(lan, dropRetryGraceMs = 600_000L)
            shared.connect(config().copy(allowLan = true), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                shared.state.value is WarrenTunnelState.Connected
            }
            lan.calls.clear()
            lan.status = STATUS_DISCONNECTED
            awaitReal("the drop must engage the kill switch") {
                shared.state.value is WarrenTunnelState.Blocking
            }
            assertTrue(ESTABLISH_BLACKHOLE in lan.calls.toList(), "${lan.calls}")
            shared.disconnect()
        }

    /**
     * A drop, then the retry: the kill switch is the session's own interface, and the retry dials
     * on it, so an interface of this app is open from the drop to the next session.
     */
    @Test
    fun `ensure a drop retry dials on the interface the kill switch held`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, dropRetryGraceMs = 200L)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()
        platform.statusOnConnect = STATUS_CONNECTED

        platform.status = STATUS_DISCONNECTED
        awaitReal("the retry must redial") { CONNECT_TUNNEL in platform.calls.toList() }

        assertNoInterfaceSwap(platform.calls.toList())
        adapter.disconnect()
    }

    /**
     * With local network sharing on, the session's interface lets that network through, so the
     * kill switch is a blackhole; when that blackhole cannot be established, the session's
     * interface stays rather than nothing: blocked, its handle kept.
     */
    @Test
    fun `ensure a kill switch whose blackhole fails keeps the session's interface`() = runTest {
        val platform = RecordingPlatform()
        platform.blackholeFails = true
        val adapter = adapterWith(platform, dropRetryGraceMs = 600_000L)
        adapter.connect(config().copy(allowLan = true), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()

        platform.status = STATUS_DISCONNECTED
        awaitReal("the drop must engage the kill switch") {
            adapter.state.value is WarrenTunnelState.Blocking
        }
        val calls = platform.calls.toList()
        assertTrue(ESTABLISH_BLACKHOLE in calls, "a blackhole was asked for, got: $calls")
        assertFalse(CLOSE_ACTIVE in calls, "the session's interface stays, got: $calls")
        assertFalse(NO_INTERFACE in calls, "an interface stays open, got: $calls")
        adapter.disconnect()
    }

    /**
     * A reconnect while a real blackhole is the kill switch (local network sharing on): the
     * blackhole stays until the next session's interface is established, and closes after.
     */
    @Test
    fun `ensure a reconnect from a blackhole keeps it until the next interface is up`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, dropRetryGraceMs = 600_000L)
        adapter.connect(config().copy(allowLan = true), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.status = STATUS_DISCONNECTED
        awaitReal("the drop must engage the kill switch") {
            adapter.state.value is WarrenTunnelState.Blocking
        }
        platform.calls.clear()
        platform.statusOnConnect = STATUS_CONNECTED

        adapter.reconnect()
        awaitReal("the reconnect must come back up") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        val calls = platform.calls.toList()
        val live = calls.indexOf(ESTABLISH_LIVE)
        val released = calls.indexOf("close(blackhole)")
        assertTrue(live >= 0 && released > live, "the blackhole goes after the new interface: $calls")
        assertFalse(NO_INTERFACE in calls.subList(0, released), "an interface stays open: $calls")
        adapter.disconnect()
    }

    /**
     * The status used to be polled four times a second for the life of the
     * session, which is a permanent wake source on a phone that is otherwise
     * idle. The engine now wakes the watch on every change, so with nothing
     * changing the adapter must read nothing.
     */
    @Test
    fun `ensure an idle session reads the native status only on a wake`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)
        platform.statusReads.set(0)

        withContext(Dispatchers.Default) { delay(700) }

        val reads = platform.statusReads.get()
        assertTrue(reads <= 1, "an idle session must not poll the status: $reads reads in 700 ms")
        adapter.disconnect()
    }

    /**
     * A transition the engine publishes must land on its wake, not on the
     * bounded fallback wait that only exists for a wake that was never
     * delivered.
     */
    @Test
    fun `ensure a native transition reaches the adapter on its wake`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)

        val started = System.nanoTime()
        platform.status = STATUS_RECONNECTING
        awaitReal("the redial must reach the adapter") {
            adapter.state.value is WarrenTunnelState.Reconnecting
        }

        val elapsedMs = (System.nanoTime() - started) / NANOS_PER_MILLI
        assertTrue(
            elapsedMs < 400,
            "the transition must land on the wake, not after the fallback wait: $elapsedMs ms",
        )
        adapter.disconnect()
    }

    /** The card names the exit from the dialled config, so a redial must say which exit it is. */
    @Test
    fun `ensure a redial names the exit it is redialling`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)

        platform.status = STATUS_RECONNECTING
        awaitReal("the redial must reach the adapter") {
            adapter.state.value is WarrenTunnelState.Reconnecting
        }

        val redial = adapter.state.value as WarrenTunnelState.Reconnecting
        assertEquals("ab".repeat(32), redial.exitPubkeyHex)
        adapter.disconnect()
    }

    /**
     * The fallback is the whole safety net: a wake that never arrives must
     * still leave the card telling the truth within a bounded time.
     */
    @Test
    fun `ensure a lost wake is covered by the fallback read`() = runTest {
        val platform = RecordingPlatform()
        platform.wakeOnChange = false
        val (adapter, _) = connectedAdapter(platform)

        platform.status = STATUS_RECONNECTING

        awaitReal("the fallback read must pick the transition up") {
            adapter.state.value is WarrenTunnelState.Reconnecting
        }
        adapter.disconnect()
    }

    /**
     * `VpnService.Builder.establish()` is a Binder round trip into
     * `system_server` and `connectTunnel` parses the config, derives the
     * wallet key (PBKDF2) and registers the TUN with the engine. The service
     * calls the adapter from its lifecycle scope, which is the main thread,
     * so unless the adapter leaves that thread itself the connect animation
     * stalls for the whole sequence on every tap.
     */
    @Test
    fun `ensure connect establishes and dials on the adapter dispatcher`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, dispatcher = namedDispatcher("adapter-io"))
        val caller = Thread.currentThread().name

        adapter.connect(config(), Mnemonic(PHRASE))

        assertNotEquals(caller, "adapter-io", "the test itself must not run on the dispatcher")
        assertEquals(
            "adapter-io",
            platform.threads[ESTABLISH_LIVE],
            "establish() must run on the adapter's dispatcher, got: ${platform.threads}",
        )
        assertEquals(
            "adapter-io",
            platform.threads[CONNECT_TUNNEL],
            "connectTunnel() must run on the adapter's dispatcher, got: ${platform.threads}",
        )
        adapter.disconnect()
    }

    /**
     * The teardown is the other stall: the native session abort plus the fd
     * juggling, reached from the same main-thread lifecycle scope on every
     * Disconnect tap and on every revoke.
     */
    @Test
    fun `ensure disconnect tears the session down on the adapter dispatcher`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, dispatcher = namedDispatcher("adapter-io"))
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.threads.clear()

        adapter.disconnect()

        assertEquals(
            "adapter-io",
            platform.threads[DISCONNECT_TUNNEL],
            "disconnectTunnel() must run on the adapter's dispatcher, got: ${platform.threads}",
        )
    }

    /**
     * Desktop parity (`assemble_failover_for_attempt`): the retry after an
     * unexpected drop dials the alternative the failover rule hands back, and
     * the switch is reported once that dial lands, never before, because the
     * banner promises a working alternative.
     */
    @Test
    fun `ensure a drop retry dials the failover exit and reports the switch once it lands`() =
        runTest {
            val platform = RecordingPlatform()
            val alternative =
                config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
            val adapter =
                adapterWith(platform, failoverConfig = { alternative }, dropRetryGraceMs = 0L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            assertEquals(0, adapter.failoverCount.value)

            platform.statusOnConnect = STATUS_CONNECTED
            platform.status = STATUS_DISCONNECTED
            awaitReal("the retry must dial the alternative exit") {
                platform.configs.lastOrNull()?.contains("ef".repeat(32)) == true
            }
            awaitReal("the landed retry must report one switch") {
                adapter.failoverCount.value == 1
            }
            val landed = adapter.state.value as WarrenTunnelState.Connected
            assertEquals("exit2.example:443", landed.exitEndpointHost)
            adapter.disconnect()
        }

    /**
     * An exit that is leaving (a maintenance drain it announced, or a one-hop
     * node refusing the dial) is left at once for another exit: no drop
     * grace, no exit-down report (the operator drained it), and the blocking
     * TUN is up before the live one goes.
     */
    @Test
    fun `ensure a leaving exit is left at once for an alternative exit`() = runTest {
        val platform = RecordingPlatform()
        val alternative =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        // A drop retry would wait out this grace: only the leaving path can
        // dial the alternative within the test's bound.
        val adapter =
            adapterWith(platform, failoverConfig = { alternative }, dropRetryGraceMs = 600_000L)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()

        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_EXIT_LEAVING
        awaitReal("the leaving exit must be left for the alternative") {
            platform.configs.lastOrNull()?.contains("ef".repeat(32)) == true
        }
        awaitReal("the failover must land") { adapter.failoverCount.value == 1 }

        assertNoInterfaceSwap(platform.calls.toList())
        assertTrue(platform.exitDownReports.isEmpty(), "a drained exit is not down")
        val landed = adapter.state.value as WarrenTunnelState.Connected
        assertEquals("exit2.example:443", landed.exitEndpointHost)
        adapter.disconnect()
    }

    /**
     * An exit below the seal floor (its signed descriptor offers no
     * post-quantum key) stops the session with a status of its own. When the
     * choice was automatic, another exit takes the session at once, as off a
     * leaving exit: no drop grace, and no exit-down report, since the exit is
     * up and only has to be updated.
     */
    @Test
    fun `a session stopped on a floor refusal reconnects through another exit when the choice was automatic`() =
        runTest {
            val platform = RecordingPlatform()
            val alternative =
                config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
            // A drop retry would wait out this grace: only the floor path can
            // dial the alternative within the test's bound.
            val adapter =
                adapterWith(
                    platform,
                    failoverConfig = { alternative },
                    hasFailoverExit = { true },
                    dropRetryGraceMs = 600_000L,
                )
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.statusOnConnect = STATUS_CONNECTED
            platform.status = STATUS_EXIT_BELOW_FLOOR
            awaitReal("the refused exit must be left for the alternative") {
                platform.configs.lastOrNull()?.contains("ef".repeat(32)) == true
            }
            awaitReal("the failover must land") { adapter.failoverCount.value == 1 }

            assertNoInterfaceSwap(platform.calls.toList())
            assertTrue(platform.exitDownReports.isEmpty(), "an exit below the floor is not down")
            val landed = adapter.state.value as WarrenTunnelState.Connected
            assertEquals("exit2.example:443", landed.exitEndpointHost)
            adapter.disconnect()
        }

    /**
     * A pinned exit is never replaced: with no other exit to go to, a redial
     * would meet the same refusal forever, so the session ends on the reason
     * the card names (this exit must be updated) and is not dialled again.
     */
    @Test
    fun `a pinned exit below the floor ends with a named reason and is not replaced`() = runTest {
        val platform = RecordingPlatform()
        val other =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        val adapter =
            adapterWith(
                platform,
                failoverConfig = { other },
                hasFailoverExit = { false },
                dropRetryGraceMs = 50L,
            )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()

        platform.status = STATUS_EXIT_BELOW_FLOOR
        awaitReal("the refusal must end the session", { adapter.state.value.toString() }) {
            adapter.state.value is WarrenTunnelState.Blocking
        }

        val blocked = adapter.state.value as WarrenTunnelState.Blocking
        assertTrue(blocked.reason.startsWith("[EXIT_BELOW_SEAL_FLOOR] "), blocked.reason)
        assertFalse(blocked.expired, "an exit to update is not an expiry")
        withContext(Dispatchers.Default) { delay(500) }
        assertFalse(CONNECT_TUNNEL in platform.calls, "a pinned exit must not be redialed")
        assertTrue(platform.exitDownReports.isEmpty(), "an exit below the floor is not down")
        adapter.disconnect()
    }

    /**
     * The failover is taken once per connection: an alternative refused for
     * the same reason before any connection landed ends the session on the
     * named reason, where a second failover could cycle between exits the
     * list held on the device does not know to be below the floor.
     */
    @Test
    fun `ensure a second floor refusal before a connection ends on the named reason`() = runTest {
        val platform = RecordingPlatform()
        val alternative =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        val adapter =
            adapterWith(
                platform,
                failoverConfig = { alternative },
                hasFailoverExit = { true },
                dropRetryGraceMs = 600_000L,
            )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        platform.statusOnConnect = STATUS_EXIT_BELOW_FLOOR
        platform.status = STATUS_EXIT_BELOW_FLOOR
        awaitReal("the second refusal must end the session", { adapter.state.value.toString() }) {
            val state = adapter.state.value
            state is WarrenTunnelState.Blocking && state.reason.startsWith("[EXIT_BELOW_SEAL_FLOOR] ")
        }
        assertEquals(2, platform.configs.size, "one failover, then no more dials")
        adapter.disconnect()
    }

    /**
     * Leaving is a failover, never a drop: the flap guard would release the
     * traffic to the bare network with lockdown off. An exit leaving again
     * before any connection landed is an ordinary drop, though, so a fleet
     * that refuses everywhere still reaches the flap guard instead of looping.
     */
    @Test
    fun `ensure a leaving exit is not counted as a drop until it repeats without a connection`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 0L)
            adapter.connect(config().copy(lockdownMode = false), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }

            // Three leavings, each followed by a connection: none is a drop.
            repeat(3) { round ->
                platform.statusOnConnect = STATUS_CONNECTED
                platform.status = STATUS_EXIT_LEAVING
                awaitReal("leaving ${round + 1} must redial and land") {
                    platform.configs.size == round + 2 &&
                        adapter.state.value is WarrenTunnelState.Connected
                }
            }
            assertTrue(adapter.state.value is WarrenTunnelState.Connected)
            assertTrue(
                platform.exitDownReports.isEmpty(),
                "a leaving exit took the drop path: ${platform.exitDownReports}",
            )

            // Every dial now leaves at once: the flap guard takes over.
            platform.statusOnConnect = STATUS_EXIT_LEAVING
            platform.status = STATUS_EXIT_LEAVING
            awaitReal("an exit leaving without a connection must reach the flap guard") {
                val state = adapter.state.value
                state is WarrenTunnelState.Failed && state.flapping
            }
        }

    /**
     * A drain on an exit with no other exit to fail over to (a location pinned
     * to a country with one node) must not end the session: ending it would
     * only redial the draining exit, which refuses until it restarts. The
     * native session learns it from its config.
     */
    @Test
    fun `ensure a session with nowhere to fail over to stays on a draining exit`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, hasFailoverExit = { false })
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must be dialled") { platform.configs.isNotEmpty() }

        assertTrue(
            platform.configs.last().contains("\"drain_failover\":false"),
            "the native session must stay on a draining exit, got: ${platform.configs.last()}",
        )
        adapter.disconnect()
    }

    @Test
    fun `ensure a session with another exit leaves a draining exit for it`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, hasFailoverExit = { true })
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must be dialled") { platform.configs.isNotEmpty() }

        assertTrue(
            !platform.configs.last().contains("drain_failover"),
            "a session with an exit to fail over to leaves a draining one, got: " +
                platform.configs.last(),
        )
        adapter.disconnect()
    }

    /**
     * A drained pinned exit with a sibling in its location: the refused dials read the list, and
     * the read that shows the drain moves the session to the sibling at once, without the drop
     * grace and with the blocking TUN up first. The redials of the refused exit never wait on the
     * read.
     */
    @Test
    fun `ensure a refused dial reads the list and moves off the exit it withdraws`() = runTest {
        val platform = RecordingPlatform()
        val sibling =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        val list = ListReader()
        val adapter =
            adapterWith(
                platform,
                failoverConfig = { sibling },
                hasFailoverExit = { true },
                dropRetryGraceMs = 600_000L,
                listReadSchedule = fastReads,
                readListOutsideTunnel = list::read,
                // The drain withdraws the pinned exit, never its sibling.
                exitWithdrawn = {
                    list.answeredWithdrawal && it.exitPubkeyHex != sibling.exitPubkeyHex
                },
            )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        assertEquals(0, list.reads.get(), "no read beside a tunnel that carries traffic")
        platform.calls.clear()

        // The sibling takes the session it is dialled for.
        platform.statusOnConnect = STATUS_CONNECTED
        // The exit is drained: the engine's redials are refused.
        list.withdraws = true
        platform.status = STATUS_RECONNECTING
        platform.refuse()

        awaitReal("the refusal must read the list") { list.reads.get() >= 1 }
        awaitReal("the read must move the session to the sibling") {
            platform.configs.lastOrNull()?.contains("ef".repeat(32)) == true
        }
        assertNoInterfaceSwap(platform.calls.toList())
        awaitReal("the sibling must carry the session") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        val readsWhenUp = list.reads.get()
        delay(300)
        assertEquals(readsWhenUp, list.reads.get(), "no read once a tunnel is up again")
        adapter.disconnect()
    }

    /**
     * A drained pinned exit alone in its location: the read shows the drain and the session stays
     * on its exit, redialling it, since Android never leaves a pinned location; the undrained exit
     * takes the next redial.
     */
    @Test
    fun `ensure a refused dial alone in its location stays on its exit`() = runTest {
        val platform = RecordingPlatform()
        val list = ListReader()
        val adapter =
            adapterWith(
                platform,
                failoverConfig = { null },
                hasFailoverExit = { false },
                dropRetryGraceMs = 600_000L,
                listReadSchedule = fastReads,
                readListOutsideTunnel = list::read,
                exitWithdrawn = { list.answeredWithdrawal },
            )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        val dials = platform.configs.size

        list.withdraws = true
        platform.status = STATUS_RECONNECTING
        platform.refuse()
        awaitReal("the refusal must read the list") { list.answeredWithdrawal }
        delay(300)

        assertEquals(dials, platform.configs.size, "no dial elsewhere: the pin has no other exit")
        assertTrue(adapter.state.value is WarrenTunnelState.Reconnecting)
        // The exit is undrained: the engine's own redial lands.
        platform.status = STATUS_CONNECTED
        awaitReal("the redial onto the undrained exit must land") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        adapter.disconnect()
    }

    /**
     * A session that connected outside its pinned location (the signed list withdrew it) tells the
     * user and starts the way back; a session on its pin ends it.
     */
    @Test
    fun `ensure a session outside its withdrawn location is named and one on it is not`() = runTest {
        val platform = RecordingPlatform()
        // The pin is never servable here, so the hold rule keeps the session where it is.
        val rule = HoldRule(holdMs = 600_000L)
        val elsewhere =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        val adapter =
            adapterWith(
                platform,
                pinReturnRule = rule,
                offPinKey = { if (it.exitPubkeyHex == elsewhere.exitPubkeyHex) "EE" else null },
            )

        adapter.connect(elsewhere, Mnemonic(PHRASE))
        awaitReal("the session elsewhere must be named") { adapter.pinFallbackActive.value }
        assertEquals(listOf("EE"), rule.left)
        platform.calls.clear()

        adapter.reconnectWith(config())
        assertNoInterfaceSwap(platform.calls.toList())
        awaitReal("the session back on its pin must clear the notice") {
            !adapter.pinFallbackActive.value
        }
        assertEquals(1, rule.returns)
        adapter.disconnect()
    }

    /**
     * A two-hop session whose entry the engine placed outside the pinned entry country (the list
     * withdrew every entry there) is named off the pin, as the desktop names it; on one hop the
     * entry country pins nothing.
     */
    @Test
    fun `ensure an entry outside the pinned entry country is named off the pin`() = runTest {
        val platform = RecordingPlatform()
        platform.entryOutsidePinned = true
        val rule = HoldRule(holdMs = 600_000L)
        val adapter = adapterWith(platform, pinReturnRule = rule)

        adapter.connect(config().copy(entryCountry = "se", multihopTwoHop = true), Mnemonic(PHRASE))
        awaitReal("the session off its entry country must be named") {
            adapter.pinFallbackActive.value
        }
        assertEquals(listOf("""{"kind":"entry","country":"SE"}"""), rule.left)
        adapter.disconnect()

        val oneHop = adapterWith(RecordingPlatform().also { it.entryOutsidePinned = true }, pinReturnRule = HoldRule(600_000L))
        oneHop.connect(config().copy(entryCountry = "se", multihopTwoHop = false), Mnemonic(PHRASE))
        awaitReal("the one-hop session must connect") {
            oneHop.state.value is WarrenTunnelState.Connected
        }
        withContext(Dispatchers.Default) { delay(200) }
        assertFalse(oneHop.pinFallbackActive.value, "one hop has no entry pin")
        oneHop.disconnect()
    }

    /**
     * The whole drain sequence of a pinned exit alone in its country: its first refusal reads the
     * list outside the tunnel, the read withdraws the pin and the session moves elsewhere behind
     * the blackhole, the list is read through the tunnel off the pin, it serves the pin again, the
     * hold runs out, and the session goes back to its pin, behind the blackhole too.
     */
    @Test
    fun `ensure a drained pinned exit alone in its country is left and returned to after the hold`() =
        runTest {
            val platform = RecordingPlatform()
            val pinned = config()
            val elsewhere =
                config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
            val list = ListReader()
            val undrained = java.util.concurrent.atomic.AtomicBoolean(false)
            val inTunnelReads = AtomicInteger()
            val rule = HoldRule(holdMs = 300L)
            val drained = { c: WarrenTunnelConfig ->
                list.answeredWithdrawal && !undrained.get() && c.exitPubkeyHex == pinned.exitPubkeyHex
            }
            val adapter =
                adapterWith(
                    platform,
                    // The pin has no other exit: the move widens to another country.
                    failoverConfig = { if (drained(it)) elsewhere else null },
                    hasFailoverExit = drained,
                    dropRetryGraceMs = 600_000L,
                    listReadSchedule = fastReads,
                    readListOutsideTunnel = list::read,
                    exitWithdrawn = drained,
                    pinReturnRule = rule,
                    offPinKey = { if (it.exitPubkeyHex == elsewhere.exitPubkeyHex) "A" else null },
                    readListInTunnel = {
                        inTunnelReads.incrementAndGet()
                        true
                    },
                    pinServable = { undrained.get() },
                    pinnedConfig = { pinned },
                )
            adapter.connect(pinned, Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.statusOnConnect = STATUS_CONNECTED

            // The drain: the engine's redial of the pinned exit is refused.
            list.withdraws = true
            platform.status = STATUS_RECONNECTING
            platform.refuse()
            awaitReal("the session must move elsewhere") {
                platform.configs.lastOrNull()?.contains("ef".repeat(32)) == true
            }
            assertTrue(list.reads.get() >= 1, "the refusal read the list outside the tunnel")
            awaitReal("the user must be told the location is under maintenance") {
                adapter.pinFallbackActive.value &&
                    adapter.state.value is WarrenTunnelState.Connected
            }
            assertEquals(listOf("A"), rule.left)

            // Off the pin, still drained: the list is read through the tunnel and
            // the session stays.
            awaitReal("the list must be read off the pin") { inTunnelReads.get() >= 3 }
            val dialsWhileDrained = platform.configs.size
            assertTrue(platform.configs.last().contains("ef".repeat(32)))

            // The undrain: the list serves the pin again.
            platform.calls.clear()
            val undrainedAtMs = System.nanoTime() / NANOS_PER_MILLI
            undrained.set(true)
            awaitReal("the session must go back to its pin") {
                platform.configs.size > dialsWhileDrained &&
                    platform.configs.last().contains(pinned.exitPubkeyHex)
            }
            val heldMs = System.nanoTime() / NANOS_PER_MILLI - undrainedAtMs
            assertTrue(heldMs >= 300L, "not before the hold ran out, returned after $heldMs ms")
            assertNoInterfaceSwap(platform.calls.toList())
            awaitReal("back on its pin, the notice is gone") {
                !adapter.pinFallbackActive.value &&
                    adapter.state.value is WarrenTunnelState.Connected
            }
            assertEquals(1, rule.returns)
            adapter.disconnect()
        }

    /**
     * The engine's refusal and its Reconnecting edge reach the watch in one wake, and the read the
     * refusal asks for answers before the watch has published that edge: an unconfined dispatcher
     * runs the read and its answer inline, as a loaded machine can on another thread. The answer
     * must still move the session off the withdrawn exit; deciding from a state that still says
     * Connected kept it on the drained exit until a later read, which the refusal floor holds off.
     */
    @Test
    fun `ensure a refusal read answered before its reconnecting edge still moves the session`() =
        runTest {
            val platform = RecordingPlatform()
            val elsewhere =
                config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
            val list = ListReader()
            val withdrawn = { c: WarrenTunnelConfig ->
                list.answeredWithdrawal && c.exitPubkeyHex != elsewhere.exitPubkeyHex
            }
            val adapter =
                adapterWith(
                    platform,
                    dispatcher = Dispatchers.Unconfined,
                    failoverConfig = { if (withdrawn(it)) elsewhere else null },
                    hasFailoverExit = withdrawn,
                    dropRetryGraceMs = 600_000L,
                    listReadSchedule = fastReads,
                    readListOutsideTunnel = list::read,
                    exitWithdrawn = withdrawn,
                )
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.statusOnConnect = STATUS_CONNECTED

            // One wake carries both: the refusal is counted before the edge publishes.
            list.withdraws = true
            platform.refusals += 1
            platform.status = STATUS_RECONNECTING

            awaitReal(
                "the session must move off the withdrawn exit",
                { platform.configs.toString() },
            ) {
                platform.configs.lastOrNull()?.contains(elsewhere.exitPubkeyHex) == true
            }
            adapter.disconnect()
        }

    /** A tunnel that went down reads the list on the outage schedule, and stops once one is up. */
    @Test
    fun `ensure an outage reads the list until a tunnel is up`() = runTest {
        val platform = RecordingPlatform()
        val list = ListReader()
        val adapter =
            adapterWith(
                platform,
                dropRetryGraceMs = 600_000L,
                listReadSchedule = fastReads,
                readListOutsideTunnel = list::read,
            )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        platform.status = STATUS_DISCONNECTED
        awaitReal("the outage must read the list more than once") { list.reads.get() >= 3 }
        adapter.disconnect()
        val readsAtTeardown = list.reads.get()
        delay(300)
        assertTrue(list.reads.get() <= readsAtTeardown + 1, "no read once no tunnel is wanted")
    }

    /** A refusal no redial lifts ends the outage reads: no dial would use what they read. */
    @Test
    fun `ensure a refusal no redial lifts stops the outage reads`() = runTest {
        for (terminal in listOf(STATUS_DEVICE_LIMIT, STATUS_DEVICE_REVOKED, STATUS_UNAUTHORIZED)) {
            val platform = RecordingPlatform()
            val list = ListReader()
            val adapter =
                adapterWith(
                    platform,
                    dropRetryGraceMs = 600_000L,
                    listReadSchedule = fastReads,
                    readListOutsideTunnel = list::read,
                )
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.status = STATUS_RECONNECTING
            awaitReal("the outage must read the list") { list.reads.get() >= 2 }

            platform.status = terminal
            awaitReal("the refusal must land ($terminal)") {
                adapter.state.value.let {
                    it is WarrenTunnelState.Blocking ||
                        it is WarrenTunnelState.Failed ||
                        it is WarrenTunnelState.Disconnected
                }
            }
            withContext(Dispatchers.Default) { delay(100) }
            val readsAtRefusal = list.reads.get()
            withContext(Dispatchers.Default) { delay(300) }
            assertEquals(readsAtRefusal, list.reads.get(), "no read after status $terminal")
            adapter.disconnect()
        }
    }

    /** With no alternative the retry redials the same exit and reports no switch. */
    @Test
    fun `ensure a drop retry without an alternative redials the same exit silently`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, failoverConfig = { null }, dropRetryGraceMs = 0L)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal("the retry must redial") { platform.configs.size == 2 }
        awaitReal("the redial must land") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        assertTrue(platform.configs.last().contains("ab".repeat(32)))
        assertEquals(0, adapter.failoverCount.value)
        adapter.disconnect()
    }

    /**
     * Topic 210 (2026-09-20): a phone that walks off its Wi-Fi onto an
     * IPv6-only mobile network dials nothing (every entry endpoint is an IPv4
     * literal), the kill switch holds its traffic, and the retry parks. The
     * blocked state must say WHICH network condition is holding it, because
     * waiting cannot end this one, and it must hand the state back when a
     * dialable network returns: `connectLocked`'s guard only passes on
     * Disconnected, so a decoration that outlived the park would strand the
     * tunnel down for good.
     */
    @Test
    fun `ensure a park on an ipv6 only network is named and then handed back`() = runTest {
        val platform = RecordingPlatform()
        val connectivity =
            MutableStateFlow<Connectivity>(Connectivity.Online(IpAvailability.Ipv4))
        val adapter = adapterWith(platform, dropRetryGraceMs = 0L, connectivity = connectivity)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }

        // The walk: the network becomes v6-only, then the session drops.
        connectivity.value = Connectivity.Online(IpAvailability.Ipv6)
        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_DISCONNECTED

        awaitReal("the parked block must name the network") {
            val state = adapter.state.value
            state is WarrenTunnelState.Blocking && state.noDialableNetwork
        }
        val parked = adapter.state.value as WarrenTunnelState.Blocking
        assertEquals("tunnel disconnected", parked.reason)
        assertFalse(parked.flapping, "a v6-only network is not a flapping tunnel")

        // Back on a dialable network the retry resumes and the tunnel lands.
        connectivity.value = Connectivity.Online(IpAvailability.Ipv4AndIpv6)
        awaitReal("the retry must redial once IPv4 is back") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        adapter.disconnect()
    }

    /**
     * Desktop parity (`record_failover` in the daemon's tunnel state machine):
     * the retry that follows an unexpected drop tells the operator which exit
     * this client could not reach, so an Android-only outage shows up in the
     * exit-health feed instead of dying on the device. The report names the
     * exit that dropped, never the alternative being dialled: the alternative
     * is the one exit this client has no complaint about.
     */
    @Test
    fun `ensure a drop retry reports the exit it gave up on`() = runTest {
        val platform = RecordingPlatform()
        val alternative =
            config().copy(exitPubkeyHex = "ef".repeat(32), exitEndpoint = "exit2.example:443")
        val adapter =
            adapterWith(platform, failoverConfig = { alternative }, dropRetryGraceMs = 0L)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        assertTrue(
            platform.exitDownReports.isEmpty(),
            "a session that came up reports nothing"
        )

        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal("the drop retry must report the dead exit") {
            platform.exitDownReports.isNotEmpty()
        }
        assertEquals(listOf("ab".repeat(32)), platform.exitDownReports.toList())
        adapter.disconnect()
    }

    /**
     * A handover is the phone changing network, not the exit failing, and the
     * daemon reports nothing on that edge either. Reporting here would file an
     * incident against a healthy exit every time a user walks out of Wi-Fi
     * range, which is exactly the noise the operator feed must not carry.
     */
    @Test
    fun `ensure the handover fallback reports no exit as down`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, callback) = connectedAdapter(platform)

        callback.onAvailable(mockk<Network>())
        // The watchdog could neither migrate nor redial, so it ended the
        // session: the adapter runs its handover fallback.
        platform.status = STATUS_DISCONNECTED
        awaitReal("the escalation must trigger the handover fallback") {
            CLOSE_ACTIVE in platform.calls.toList()
        }

        assertEquals(emptyList<String>(), platform.exitDownReports.toList())
        adapter.disconnect()
    }

    /** A user asking for a reconnect is not an outage, so nothing is filed. */
    @Test
    fun `ensure a user reconnect reports no exit as down`() = runTest {
        val platform = RecordingPlatform()
        val (adapter, _) = connectedAdapter(platform)

        adapter.reconnect()
        awaitReal("the reconnect must dial again") { platform.configs.size == 2 }

        assertEquals(emptyList<String>(), platform.exitDownReports.toList())
        adapter.disconnect()
    }

    /**
     * The engine's "Reduced MTU" verdict rides the status wake like the other
     * datapath facts, and a torn-down session takes its verdict with it: the
     * chip describes the live path, never the previous one.
     */
    @Test
    fun `ensure the reduced MTU verdict reaches the adapter and clears with the session`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)
            assertEquals(null, adapter.effectiveMtu.value)

            platform.mtuVerdict = 1216
            awaitReal("the verdict must reach the adapter") { adapter.effectiveMtu.value == 1216 }

            adapter.disconnect()
            awaitReal("a torn-down session must clear the verdict") {
                adapter.effectiveMtu.value == null
            }
        }

    /**
     * The seal the engine dialled with rides the status wake, and a torn-down
     * session takes it along: the chip says what protects the live session,
     * never the previous one.
     */
    @Test
    fun `ensure the post-quantum seal reaches the adapter and clears with the session`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)
            assertEquals(false, adapter.postQuantumSealed.value)

            platform.sealedPostQuantum = true
            awaitReal("the seal must reach the adapter") { adapter.postQuantumSealed.value }

            adapter.disconnect()
            awaitReal("a torn-down session must clear the seal") {
                !adapter.postQuantumSealed.value
            }
        }

    /**
     * A session that a network dropping UDP put on the TLS-over-TCP carrier says so on the
     * status wake, and a torn-down session takes the reading along: the In row names the
     * transport of the live session, never the previous one.
     */
    @Test
    fun `ensure the carrier transport reaches the adapter and clears with the session`() =
        runTest {
            val platform = RecordingPlatform()
            val (adapter, _) = connectedAdapter(platform)
            assertEquals(false, adapter.overCarrier.value)

            platform.carrier = true
            awaitReal("the carrier reading must reach the adapter") { adapter.overCarrier.value }

            adapter.disconnect()
            awaitReal("a torn-down session must clear the carrier reading") {
                !adapter.overCarrier.value
            }
        }

    /**
     * Releasing traffic is the one drop path that hands the device back to the
     * bare network: a flapping tunnel with lockdown off. The native session
     * must be retired there like on every other teardown: its API connection
     * pool was opened through the interface that just went away, and a pool
     * left standing serves those dead sockets to the next request.
     */
    @Test
    fun `ensure a flapping tunnel without lockdown retires the native session before releasing`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 0L)
            adapter.connect(config().copy(lockdownMode = false), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }

            // Every redial dies on arrival: the flap guard trips and, with
            // lockdown off, the policy releases traffic.
            platform.statusOnConnect = STATUS_DISCONNECTED
            platform.status = STATUS_DISCONNECTED
            awaitReal("the flapping tunnel must release traffic") {
                adapter.state.value is WarrenTunnelState.Failed
            }

            val calls = platform.calls.toList()
            val lastDial = calls.lastIndexOf(CONNECT_TUNNEL)
            val released = calls.lastIndexOf(CLOSE_ACTIVE)
            assertTrue(released > lastDial, "the release closes the live TUN, got: $calls")
            assertTrue(
                DISCONNECT_TUNNEL in calls.subList(lastDial, released),
                "the release must retire the native session before dropping the TUN, got: " +
                    calls.subList(lastDial, calls.size),
            )
        }

    /**
     * The release after flapping is the one state where traffic leaves the
     * VPN without the user asking, so it has to reach the UI as such rather
     * than as a generic failure.
     */
    @Test
    fun `ensure a flapping tunnel without lockdown reports that it released the traffic`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 0L)
            adapter.connect(config().copy(lockdownMode = false), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }

            platform.statusOnConnect = STATUS_DISCONNECTED
            platform.status = STATUS_DISCONNECTED
            awaitReal("the flapping tunnel must release traffic") {
                adapter.state.value is WarrenTunnelState.Failed
            }

            val failed = adapter.state.value as WarrenTunnelState.Failed
            assertTrue(failed.flapping, "the release must name the flap, got: $failed")
        }

    /** An include-only adapter, connected, with [installed] on the device. */
    private suspend fun includeOnlyAdapter(
        platform: RecordingPlatform,
        included: MutableStateFlow<Set<String>>,
        installed: Set<String>,
        lockdown: Boolean = true,
        dropRetryGraceMs: Long = 15_000L,
    ): WarrenQuinnAdapter {
        platform.installed = installed
        val adapter =
            adapterWith(
                platform,
                dropRetryGraceMs = dropRetryGraceMs,
                splitMode = MutableStateFlow(SplitTunnelMode.IncludeOnly),
                includedApps = included,
            )
        adapter.connect(config().copy(lockdownMode = lockdown), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        return adapter
    }

    /**
     * Android captures the UIDs an include-only interface's apps had when it was established, and
     * does not follow an app installed or reinstalled since (measured on the emulator: an included
     * app installed after the connect stayed outside the VPN). So such a change re-establishes the
     * tunnel's interface; one that leaves the listed apps as they were does nothing.
     */
    @Test
    fun `ensure an included app installed or reinstalled after the connect gets a new interface`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter =
                includeOnlyAdapter(
                    platform,
                    MutableStateFlow(setOf("org.bank", "org.mail")),
                    installed = setOf("org.bank"),
                )
            platform.statusOnConnect = STATUS_CONNECTED
            platform.calls.clear()

            adapter.onPackagesChanged()
            withContext(Dispatchers.Default) { delay(300) }
            assertFalse(CONNECT_TUNNEL in platform.calls.toList(), "nothing changed, nothing moves")

            platform.installed = setOf("org.bank", "org.mail")
            adapter.onPackagesChanged()
            awaitReal("an included app installed since must get an interface that captures it") {
                ESTABLISH_LIVE in platform.calls.toList()
            }
            awaitReal("and the session must come back") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()

            platform.uids["org.bank"] = 20_000
            adapter.onPackagesChanged()
            awaitReal("a listed app back under another UID must get a new interface") {
                ESTABLISH_LIVE in platform.calls.toList()
            }
            adapter.disconnect()
        }

    /**
     * The held interface cannot be dup'ed, so the dial establishes a new one; when that one's dup
     * fails too, the new interface's only handle becomes the hold, never closed as if it were a
     * second handle on the held one.
     */
    @Test
    fun `ensure a dial whose held interface could not be reused keeps the new interface`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter = adapterWith(platform, dropRetryGraceMs = 600_000L)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }
            platform.calls.clear()
            platform.dupFailures.set(2)

            adapter.reconnect()
            awaitReal("the reconnect must give up on the dup") {
                adapter.state.value is WarrenTunnelState.Blocking
            }

            val calls = platform.calls.toList()
            assertTrue(ESTABLISH_LIVE in calls, "a new interface replaced the held one: $calls")
            assertFalse("close(liveTun)" in calls, "its only handle stays: $calls")
            assertFalse(NO_INTERFACE in calls, "an interface stays up: $calls")
            adapter.disconnect()
        }

    /**
     * A blackhole up while blocked is re-established only when its listed apps' UIDs changed: an
     * update of any other app, or of a listed one keeping its UID, swaps nothing, since every
     * establish opens a few milliseconds in which an app's packet leaves on the physical network.
     */
    @Test
    fun `ensure a package event re-establishes the blackhole only when its apps' UIDs changed`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter =
                includeOnlyAdapter(
                    platform,
                    MutableStateFlow(setOf("org.bank", "org.mail")),
                    installed = setOf("org.bank"),
                )
            platform.status = STATUS_DISCONNECTED
            awaitReal("the drop must bring the blackhole up") {
                platform.plans.toList().any { it.blocking }
            }
            platform.calls.clear()

            adapter.onPackagesChanged()
            withContext(Dispatchers.Default) { delay(300) }
            assertFalse(
                ESTABLISH_BLACKHOLE in platform.calls.toList(),
                "an unrelated update swaps nothing: ${platform.calls}",
            )

            platform.uids["org.bank"] = 20_000
            adapter.onPackagesChanged()
            awaitReal("a listed app back under another UID gets a blackhole that holds it") {
                ESTABLISH_BLACKHOLE in platform.calls.toList()
            }
            adapter.disconnect()
        }

    /** A dial reads its listed apps' UIDs once, under the lock, not once per check. */
    @Test
    fun `ensure a dial reads its apps' UIDs once`() = runTest {
        val platform = RecordingPlatform()
        val adapter =
            includeOnlyAdapter(
                platform,
                MutableStateFlow(setOf("org.bank", "org.mail")),
                installed = setOf("org.bank", "org.mail"),
            )
        platform.statusOnConnect = STATUS_CONNECTED
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        platform.calls.clear()
        platform.uidLookups.set(0)

        adapter.reconnect()
        awaitReal("the reconnect must come back up") {
            CONNECT_TUNNEL in platform.calls.toList() &&
                adapter.state.value is WarrenTunnelState.Connected
        }

        // The two included apps and the app itself, which include-only always lists.
        val listed = (platform.plans.toList().last().appRouting as AppRouting.OnlyFor).packages
        assertEquals(listed.size, platform.uidLookups.get(), "one lookup per listed app")
        adapter.disconnect()
    }

    /**
     * Include-only hands Android an allow list, and the blackhole a drop brings
     * up captures exactly that list: an included app stays off the bare network
     * while the tunnel is down, and every other app stays online.
     */
    @Test
    fun `ensure include-only tunnels the included apps and blackholes the same apps on a drop`() =
        runTest {
            val platform = RecordingPlatform()
            val adapter =
                includeOnlyAdapter(
                    platform,
                    MutableStateFlow(setOf("org.bank", "org.gone")),
                    installed = setOf("org.bank"),
                )

            platform.status = STATUS_DISCONNECTED
            awaitReal("the drop must bring the blackhole up") {
                platform.plans.toList().any { it.blocking }
            }

            val expected = AppRouting.OnlyFor(setOf("org.bank", SELF_PACKAGE))
            val plans = platform.plans.toList()
            assertEquals(expected, plans.first { !it.blocking }.appRouting)
            assertEquals(expected, plans.first { it.blocking }.appRouting)
            adapter.disconnect()
        }

    /**
     * An include-only list with nothing installed must not reach the builder as
     * an allow list: Android would capture every app while the settings claim
     * only some are protected. The tunnel is a full tunnel instead.
     */
    @Test
    fun `ensure include-only with no installed app dials a full tunnel`() = runTest {
        val platform = RecordingPlatform()
        val adapter =
            includeOnlyAdapter(platform, MutableStateFlow(setOf("org.gone")), installed = emptySet())

        assertEquals(AppRouting.AllApps, platform.plans.toList().single().appRouting)
        adapter.disconnect()
    }

    /**
     * Without lockdown a flapping tunnel hands the whole device back to the
     * bare network. In include-only the blackhole only holds the included
     * apps, so there is nobody to strand and an included app would leak: it
     * stays blocked instead.
     */
    @Test
    fun `ensure a flapping include-only tunnel stays blocked without lockdown`() = runTest {
        val platform = RecordingPlatform()
        val adapter =
            includeOnlyAdapter(
                platform,
                MutableStateFlow(setOf("org.bank")),
                installed = setOf("org.bank"),
                lockdown = false,
                dropRetryGraceMs = 0L,
            )

        platform.statusOnConnect = STATUS_DISCONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal(
            "the flapping tunnel must park behind the blackhole",
            detail = { "${adapter.state.value}" },
        ) {
            (adapter.state.value as? WarrenTunnelState.Blocking)?.flapping == true
        }
        adapter.disconnect()
    }

    /** A lapsed subscription is the error state: an included app stays blocked there too. */
    @Test
    fun `ensure an expired include-only session stays blocked without lockdown`() = runTest {
        val platform = RecordingPlatform()
        val adapter =
            includeOnlyAdapter(
                platform,
                MutableStateFlow(setOf("org.bank")),
                installed = setOf("org.bank"),
                lockdown = false,
            )

        platform.status = STATUS_UNAUTHORIZED
        awaitReal("the expiry must block", detail = { "${adapter.state.value}" }) {
            (adapter.state.value as? WarrenTunnelState.Blocking)?.expired == true
        }
        adapter.disconnect()
    }

    /**
     * An app added to the list while the blackhole is up is an included app
     * the old blackhole does not hold: the blackhole is replaced with the new
     * list before the old one goes, so no interface gap opens either.
     */
    @Test
    fun `ensure a list change while blocked replaces the blackhole with the new list`() = runTest {
        val platform = RecordingPlatform()
        val included = MutableStateFlow(setOf("org.bank"))
        val adapter =
            includeOnlyAdapter(platform, included, installed = setOf("org.bank", "org.mail"))
        platform.status = STATUS_DISCONNECTED
        awaitReal("the drop must bring the blackhole up") {
            adapter.state.value is WarrenTunnelState.Blocking
        }
        platform.calls.clear()

        included.value = setOf("org.bank", "org.mail")
        awaitReal("the blackhole must follow the list", detail = { "${platform.calls}" }) {
            "close(blackhole)" in platform.calls.toList()
        }

        val calls = platform.calls.toList()
        assertTrue(
            calls.indexOf(ESTABLISH_BLACKHOLE) in 0 until calls.indexOf("close(blackhole)"),
            "the new blackhole must be up before the old one closes, got: $calls",
        )
        assertEquals(
            AppRouting.OnlyFor(setOf("org.bank", "org.mail", SELF_PACKAGE)),
            platform.plans.toList().last().appRouting,
        )
        adapter.disconnect()
    }

    /**
     * The system revoke has to return promptly, so its teardown wait is
     * bounded. A dial holding the lock past the bound (a cold native runtime,
     * the key derivation) must not turn the bound into an abandoned session:
     * the teardown, and the wipe of the recovery phrase with it, runs the
     * moment the lock frees.
     */
    @Test
    fun `ensure a bounded disconnect that gives up at the lock still finishes the teardown`() =
        runTest {
            val platform = RecordingPlatform()
            val gate = CountDownLatch(1)
            platform.connectGate = gate
            val adapter = adapterWith(platform)
            val mnemonic = Mnemonic(PHRASE)
            val dial = launch(Dispatchers.IO) { adapter.connect(config(), mnemonic) }
            awaitReal("the dial must be in flight") { CONNECT_TUNNEL in platform.calls.toList() }
            platform.calls.clear()

            val completed = withContext(Dispatchers.Default) { adapter.disconnectWithin(200) }
            assertFalse(completed, "the teardown cannot run while the dial holds the lock")

            gate.countDown()
            dial.join()
            awaitReal("the deferred teardown must drop the native tunnel once the lock frees") {
                DISCONNECT_TUNNEL in platform.calls.toList()
            }
            awaitReal(
                "the deferred teardown must leave the adapter disconnected",
                detail = { adapter.state.value.toString() },
            ) {
                adapter.state.value is WarrenTunnelState.Disconnected
            }
            assertThrows(IllegalStateException::class.java, { mnemonic.phrase }) {
                "the recovery phrase must be wiped by the deferred teardown"
            }
        }

    /** The "Last" row needs the moment the count moved, not only the count. */
    @Test
    fun `ensure a landed recovery stamps the time of the last recovery`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(
            platform,
            failoverConfig = { null },
            dropRetryGraceMs = 0L,
            elapsedRealtimeMs = { 12_345L },
        )
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        assertEquals(null, adapter.lastAutoRecoveryAtMs.value)

        platform.statusOnConnect = STATUS_CONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal("the retry must be counted as a recovery") {
            adapter.autoRecoveryCount.value == 1
        }
        awaitReal("the recovery must be stamped") {
            adapter.lastAutoRecoveryAtMs.value == 12_345L
        }
        adapter.disconnect()
    }

    /**
     * "Country per app": the dial carries the countries in force, and a
     * change while connected reaches the engine live, without a reconnect of
     * the main session (docs/app-routing.md section 2.2).
     */
    @Test
    fun `ensure the countries in force ride the dial and follow a change without a reconnect`() =
        runTest {
            val platform = RecordingPlatform()
            val exits = MutableStateFlow(mapOf("org.browser" to AppExit("de")))
            val adapter = adapterWith(platform, appExits = exits)
            adapter.connect(config(), Mnemonic(PHRASE))
            awaitReal("the session must reach Connected") {
                adapter.state.value is WarrenTunnelState.Connected
            }

            exits.value = mapOf("org.browser" to AppExit("de"), "org.chat" to AppExit("fi", "Helsinki"))
            awaitReal("the new list must reach the engine") {
                platform.appRoutes.toList().lastOrNull()?.contains("org.chat") == true
            }

            val dial = warrenTunnelConfigFromWireJson(platform.configs.single())
            assertEquals(listOf(AppExitWire("org.browser", "de")), dial.appExits)
            assertEquals(
                """[{"app":"org.browser","country":"de"},{"app":"org.chat","country":"fi","city":"Helsinki"}]""",
                platform.appRoutes.toList().last(),
            )
            assertEquals(1, platform.calls.count { it == CONNECT_TUNNEL }, "no reconnect")
            adapter.disconnect()
        }

    /** Choosing a country for an app in include-only is enough to tunnel it. */
    @Test
    fun `ensure an app with a country is tunneled in include-only`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank", "org.browser")
        val adapter =
            adapterWith(
                platform,
                splitMode = MutableStateFlow(SplitTunnelMode.IncludeOnly),
                includedApps = MutableStateFlow(setOf("org.bank")),
                appExits = MutableStateFlow(mapOf("org.browser" to AppExit("se"))),
            )

        adapter.connect(config(), Mnemonic(PHRASE))

        assertEquals(
            AppRouting.OnlyFor(setOf("org.bank", "org.browser", SELF_PACKAGE)),
            platform.plans.toList().first { !it.blocking }.appRouting,
        )
        adapter.disconnect()
    }

    /** The route statuses follow the engine on every wake, and clear with the tunnel. */
    @Test
    fun `ensure the route statuses mirror the engine and clear on teardown`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform)
        adapter.connect(config(), Mnemonic(PHRASE))
        awaitReal("the session must reach Connected") {
            adapter.state.value is WarrenTunnelState.Connected
        }
        val reported = """{"routes":[{"country":"de","state":"connected","apps":["org.browser"]}]}"""

        platform.appRoutesStatus = reported
        awaitReal("the status must be mirrored") { adapter.appRoutesStatus.value == reported }
        adapter.disconnect()

        assertEquals("""{"routes":[]}""", adapter.appRoutesStatus.value)
    }

    /**
     * "Never without the VPN" (docs/app-routing.md section 8): a user disconnect
     * hands the device back to the bare network, except the locked apps, which a
     * blackhole of their own holds. It is up before the live TUN closes, so no
     * gap opens, and it carries only the locked apps: this app's own API calls,
     * and every other app, stay online.
     */
    @Test
    fun `ensure a disconnect holds the locked apps behind a blackhole of their own`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank")
        val adapter =
            adapterWith(platform, lockedApps = MutableStateFlow(setOf("org.bank", "org.gone")))
        adapter.connect(config(), Mnemonic(PHRASE))
        platform.calls.clear()

        adapter.disconnect()

        val calls = platform.calls.toList()
        assertTrue(
            calls.indexOf(ESTABLISH_LOCK_GUARD) in 0 until calls.indexOf(CLOSE_ACTIVE),
            "the guard must be up before the live TUN closes, got: $calls",
        )
        val guard = platform.plans.toList().last()
        assertTrue(guard.blocking && guard.lockGuard)
        assertEquals(AppRouting.OnlyFor(setOf("org.bank")), guard.appRouting)
        assertTrue(adapter.lockGuardActive.value)
    }

    /** An allow list with no app on the device captures every app: no guard then. */
    @Test
    fun `ensure no guard comes up when no locked app is on the device`() = runTest {
        val platform = RecordingPlatform()
        val adapter = adapterWith(platform, lockedApps = MutableStateFlow(setOf("org.gone")))
        adapter.connect(config(), Mnemonic(PHRASE))

        adapter.disconnect()

        assertFalse(ESTABLISH_LOCK_GUARD in platform.calls.toList())
        assertFalse(adapter.lockGuardActive.value)
    }

    /** The guard goes only once the live TUN holds the locked apps. */
    @Test
    fun `ensure a connect replaces the guard only once the live tun is up`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank")
        val adapter = adapterWith(platform, lockedApps = MutableStateFlow(setOf("org.bank")))
        adapter.holdLockedApps()
        assertTrue(adapter.lockGuardActive.value)
        platform.calls.clear()

        adapter.connect(config(), Mnemonic(PHRASE))

        val calls = platform.calls.toList()
        assertTrue(
            calls.indexOf(ESTABLISH_LIVE) in 0 until calls.indexOf(CLOSE_LOCK_GUARD),
            "the live TUN must be up before the guard closes, got: $calls",
        )
        assertFalse(adapter.lockGuardActive.value)
        adapter.disconnect()
    }

    /**
     * Another VPN took the slot, or the system is destroying the service: an
     * interface established then would take the slot back or outlive its owner.
     */
    @Test
    fun `ensure a teardown that must not hold the locked apps leaves no guard`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank")
        val adapter = adapterWith(platform, lockedApps = MutableStateFlow(setOf("org.bank")))
        adapter.holdLockedApps()
        platform.calls.clear()

        adapter.disconnectWithin(1_000, holdLockedApps = false)

        // The bound runs on the test's virtual clock, which can call it spent
        // while the teardown still waits on the adapter's own dispatcher; the
        // teardown then finishes in the background, so its end is awaited.
        awaitReal("the teardown must close the guard", { platform.calls.toString() }) {
            CLOSE_LOCK_GUARD in platform.calls.toList() && !adapter.lockGuardActive.value
        }
        assertFalse(ESTABLISH_LOCK_GUARD in platform.calls.toList())
    }

    /** Without lockdown a flapping tunnel releases the device, never the locked apps. */
    @Test
    fun `ensure released traffic keeps the locked apps held`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank")
        val adapter =
            adapterWith(
                platform,
                dropRetryGraceMs = 0L,
                lockedApps = MutableStateFlow(setOf("org.bank")),
            )
        adapter.connect(config().copy(lockdownMode = false), Mnemonic(PHRASE))

        platform.statusOnConnect = STATUS_DISCONNECTED
        platform.status = STATUS_DISCONNECTED
        awaitReal(
            "the released device must keep the locked apps held",
            detail = { "${adapter.state.value} ${platform.calls}" },
        ) {
            adapter.state.value is WarrenTunnelState.Failed && adapter.lockGuardActive.value
        }
    }

    /** A lock set or lifted with no tunnel reaches the guard at once. */
    @Test
    fun `ensure the guard follows the locked apps while disconnected`() = runTest {
        val platform = RecordingPlatform()
        platform.installed = setOf("org.bank", "org.mail")
        val locked = MutableStateFlow(setOf("org.bank"))
        val adapter = adapterWith(platform, lockedApps = locked)
        adapter.holdLockedApps()

        locked.value = setOf("org.bank", "org.mail")
        awaitReal("the guard must take the new app", detail = { "${platform.plans}" }) {
            platform.plans.toList().last().appRouting ==
                AppRouting.OnlyFor(setOf("org.bank", "org.mail"))
        }

        locked.value = emptySet()
        awaitReal("the guard must go with the last lock") { !adapter.lockGuardActive.value }
    }
}
