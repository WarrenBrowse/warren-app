package com.warrenbrowse.vpn.app.service

import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.net.VpnService
import android.os.Build
import android.os.ParcelFileDescriptor
import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.app.connectivity.RelayFamilies
import com.warrenbrowse.vpn.jni.WarrenJni
import com.warrenbrowse.vpn.jni.WarrenNativeRuntime
import com.warrenbrowse.vpn.lib.model.AppRouting

/**
 * Every platform and native call [WarrenQuinnAdapter] makes, behind one seam.
 *
 * The adapter's fail-closed ordering (a TUN, live or blocking, always holds the routes; the live fd
 * is closed only once its successor is established) cannot be observed through `VpnService` and
 * `WarrenJni` directly: the first is an Android inner-class builder and the second an `object` that
 * loads `libwarren_jni.so` at init, so neither exists off-device. Routing both through this
 * interface is what lets `WarrenQuinnAdapterTest` record the ORDER of the handover sequence.
 * Inverting that order is the one mistake in this class that turns an outage into a leak, so it is
 * pinned by a test.
 */
@Suppress("TooManyFunctions") // one method per platform call: the count is the surface's size
interface WarrenTunnelPlatform {
    /**
     * Apply [plan] to a fresh `VpnService.Builder` and establish it. Returns null when the platform
     * refused the interface; the caller must then keep whatever interface is currently up rather
     * than close it.
     */
    fun establish(plan: WarrenTunInterfacePlan): ParcelFileDescriptor?

    /**
     * Start the native session on [tunFd] (ownership transfers to the native side). Returns 0 on
     * success, negative on a synchronous failure; may throw the native-thrown `RuntimeException`
     * family.
     */
    fun connectTunnel(tunFd: Int, mnemonic: String, configJson: String): Int

    /** Stop the native session. No-op when none is running. */
    fun disconnectTunnel()

    /**
     * Report an underlying-network handover to the native migration watchdog, which rebinds the
     * live QUIC endpoint and revalidates the path in about one RTT instead of re-handshaking. When
     * it cannot, the watchdog ends the session and the status goes `Disconnected`, which is the
     * adapter's signal to run its own handover fallback.
     */
    fun notifyNetworkChanged()

    /**
     * Blocks until the native status generation differs from [lastSeen] or [timeoutMs] elapsed, and
     * returns the generation now seen. Every fact below changes the generation, so one wait covers
     * them all.
     */
    fun awaitStatusChange(lastSeen: Long, timeoutMs: Long): Long

    fun tunnelStatus(): Int

    fun natPmpStatus(): String

    /**
     * Hands the engine the countries in force ("Country per app"), as the JSON array of
     * [appExitsWireJson]; a running tunnel follows it without a reconnect.
     */
    fun setAppRoutes(json: String)

    /** The route statuses of "Country per app" (`{"routes":[..]}`), read on every wake. */
    fun appRoutesStatus(): String

    /** What the last session was blocked for, read on a `Banned` edge. */
    fun banVerdict(): String

    fun autoRecoveryCount(): Int

    /** The dial refusals the engine reported in this process, a count. */
    fun dialRefusals(): Long = 0L

    /** Whether the running session's entry sits outside the pinned entry country. */
    fun entryOutsidePin(): Boolean = false

    /**
     * Close the app's own API pool while the session still carries it, so the close of its
     * connections goes through the tunnel.
     */
    fun retireApiPool() {}

    /** Engine datapath verdict; see the `PATH_HEALTH_*` constants. */
    fun pathHealth(): Int

    /** Engine "Reduced MTU" verdict in bytes, `0` while the path is not reduced. */
    fun effectiveMtu(): Int

    /** Whether the running session seals post-quantum (X-Wing) rather than with X25519 alone. */
    fun postQuantumSealed(): Boolean

    /** Whether the running session rides the TLS-over-TCP carrier rather than UDP. */
    fun overCarrier(): Boolean = false

    /** Waits for the previous session to finish winding down. */
    fun awaitTunnelClosed(timeoutMs: Long): Boolean

    /**
     * Report the exit this client just gave up on (`POST /v1/incidents/exit-down`), so an outage
     * only this client can see reaches the operator's exit-health feed instead of dying on the
     * device. Fire and forget: the answer is a class the caller logs and nothing more, and the
     * native side budgets the call so a failover loop cannot drown the feed. Blocks on a network
     * POST, and rides the VpnService-protected socket because it fires with the kill-switch
     * blackhole up.
     */
    fun reportExitDown(mnemonic: String, exitPubkeyHex: String): String

    /**
     * Watch for underlying-network changes. Returns false when the platform denied the
     * registration, in which case the handover path is inert.
     */
    fun registerNetworkCallback(callback: ConnectivityManager.NetworkCallback): Boolean

    fun unregisterNetworkCallback(callback: ConnectivityManager.NetworkCallback)

    /**
     * The address families the entries [config]'s circuit may use publish, read off the verified
     * directory it dials with (the pinned entry country's nodes, or the exit itself on a one-hop
     * circuit). The retry loop compares them against the families the device's network carries, so
     * "no network can reach Warren" is measured against the entries this dial could take rather
     * than the whole fleet. A missing or unverifiable directory answers [RelayFamilies.V4_ONLY],
     * the shape every fleet had until 2026, which keeps the gate behaving as it did rather than
     * guessing.
     */
    fun relayFamilies(config: WarrenTunnelConfig): RelayFamilies

    /** This app's own package name. */
    val selfPackage: String

    /** Whether [packageName] is installed on the device right now. */
    fun isAppInstalled(packageName: String): Boolean

    /**
     * The UID [packageName] runs under right now, null when it is not installed. An interface
     * captures the UIDs its listed apps had when it was established, and Android does not follow a
     * listed app installed or reinstalled since.
     */
    fun uidOf(packageName: String): Int? = null
}

/** The production [WarrenTunnelPlatform]: real `VpnService`, real JNI. */
@Suppress("TooManyFunctions") // one method per platform call, mirroring the interface
class AndroidTunnelPlatform(
    private val vpnService: VpnService,
    private val connectivityManager: ConnectivityManager,
) : WarrenTunnelPlatform {

    // Registered with the first interface rather than at construction: the
    // service builds this platform on the main thread, and the first call into
    // WarrenJni waits for the engine library the application loads in the
    // background. Every tunnel comes after an interface.
    private var flowOwnerResolverRegistered = false

    private fun registerFlowOwnerResolver() {
        if (flowOwnerResolverRegistered) return
        flowOwnerResolverRegistered = true
        // The socket protector and the physical resolver, before the first
        // interface: a kill switch up before any connect sends the protected
        // requests of an outage, which must leave and resolve on the physical
        // network. Here rather than in onCreate for the reason above.
        WarrenNativeRuntime.awaitReadyBlocking()
        WarrenJni.registerVpnService(vpnService)
        // "Country per app" names a flow's app through the platform, which
        // answers only the active VPN app and only from Android 10 on. Below
        // that nothing is registered, and the engine routes no app.
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            WarrenJni.setFlowOwnerResolver(
                FlowOwnerResolver(connectivityManager, vpnService.packageManager),
            )
        }
    }

    override fun establish(plan: WarrenTunInterfacePlan): ParcelFileDescriptor? {
        registerFlowOwnerResolver()
        val builder = vpnService.Builder().setSession(plan.session).setMtu(plan.mtu)
        plan.addresses.forEach {
            try {
                builder.addAddress(it.address, it.prefixLength)
            } catch (e: IllegalArgumentException) {
                Logger.w(throwable = e) {
                    "skipping invalid address ${it.address}/${it.prefixLength}"
                }
            }
        }
        plan.routes.forEach {
            try {
                builder.addRoute(it.address, it.prefixLength)
            } catch (e: IllegalArgumentException) {
                Logger.w(throwable = e) {
                    "skipping invalid route ${it.address}/${it.prefixLength}"
                }
            }
        }
        val acceptedDns =
            plan.dnsServers.count {
                try {
                    builder.addDnsServer(it)
                    true
                } catch (e: IllegalArgumentException) {
                    Logger.w(throwable = e) { "skipping invalid DNS server $it" }
                    false
                }
            }
        // An interface with no resolver lets Android query the physical
        // network's: name one nothing answers instead, so DNS fails closed.
        if (acceptedDns == 0) {
            builder.addDnsServer(WarrenTunDefaults.BLACKHOLE_DNS_SERVER)
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            builder.setMetered(plan.metered)
        }
        applyAppRouting(builder, plan.appRouting)
        // establish() validates the full config in the system process and
        // throws IllegalArgumentException ("Cannot set address") on a rejected
        // combination (e.g. an IPv6 address with MTU < the 1280 v6 minimum).
        // Fail closed by returning null - the caller routes that into
        // onSessionDown - instead of letting it crash the VpnService.
        return try {
            builder.establish()
        } catch (e: IllegalArgumentException) {
            Logger.e(throwable = e) { "VpnService.Builder.establish() rejected the plan" }
            null
        }
    }

    // A package uninstalled since the plan was made throws
    // NameNotFoundException; skip it rather than abort the whole interface.
    // The package is not logged: which apps a user routes is theirs.
    // An allow list can never end up empty here (which would capture every
    // app): include-only always carries this app, installed by definition.
    private fun applyAppRouting(builder: VpnService.Builder, routing: AppRouting) {
        when (routing) {
            AppRouting.AllApps -> Unit
            is AppRouting.Bypass ->
                routing.packages.forEach { pkg ->
                    try {
                        builder.addDisallowedApplication(pkg)
                    } catch (_: PackageManager.NameNotFoundException) {
                        Logger.w { "skipping an excluded app that is no longer installed" }
                    }
                }
            is AppRouting.OnlyFor ->
                routing.packages.forEach { pkg ->
                    try {
                        builder.addAllowedApplication(pkg)
                    } catch (_: PackageManager.NameNotFoundException) {
                        Logger.w { "skipping an included app that is no longer installed" }
                    }
                }
        }
    }

    override fun connectTunnel(tunFd: Int, mnemonic: String, configJson: String): Int {
        // The engine runtime is what the session runs on; the adapter calls
        // this on its own dispatcher, so the wait never touches the main thread.
        WarrenNativeRuntime.awaitReadyBlocking()
        return WarrenJni.connectTunnel(vpnService, tunFd, mnemonic, configJson)
    }

    override fun disconnectTunnel() = WarrenJni.disconnectTunnel()

    override fun notifyNetworkChanged() = WarrenJni.notifyNetworkChanged()

    override fun awaitStatusChange(lastSeen: Long, timeoutMs: Long): Long =
        WarrenJni.awaitStatusChange(lastSeen, timeoutMs.toInt())

    override fun tunnelStatus(): Int = WarrenJni.getTunnelStatus()

    override fun natPmpStatus(): String = WarrenJni.getNatPmpStatus()

    override fun setAppRoutes(json: String) = WarrenJni.setAppRoutes(json)

    override fun appRoutesStatus(): String = WarrenJni.getAppRoutesStatus()

    override fun banVerdict(): String = WarrenJni.getBanVerdict()

    override fun autoRecoveryCount(): Int = WarrenJni.getAutoRecoveryCount()

    override fun dialRefusals(): Long = WarrenJni.dialRefusals()

    override fun entryOutsidePin(): Boolean = WarrenJni.entryOutsidePin()

    override fun retireApiPool() = WarrenJni.retireApiPool()

    override fun pathHealth(): Int = WarrenJni.getPathHealth()

    override fun effectiveMtu(): Int = WarrenJni.getEffectiveMtu()

    override fun postQuantumSealed(): Boolean = WarrenJni.isPostQuantumSealed()

    override fun overCarrier(): Boolean = WarrenJni.isOverCarrier()

    override fun awaitTunnelClosed(timeoutMs: Long): Boolean =
        WarrenJni.awaitTunnelClosed(timeoutMs.toInt()) == 1

    override fun reportExitDown(mnemonic: String, exitPubkeyHex: String): String {
        WarrenNativeRuntime.awaitReadyBlocking()
        return WarrenJni.reportExitDown(mnemonic, exitPubkeyHex)
    }

    override fun registerNetworkCallback(callback: ConnectivityManager.NetworkCallback): Boolean {
        // NET_CAPABILITY_NOT_VPN keeps our own TUN out of the stream, so the
        // interface we just established is never read as a handover.
        val request =
            NetworkRequest.Builder()
                .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                .build()
        return try {
            connectivityManager.registerNetworkCallback(request, callback)
            true
        } catch (e: SecurityException) {
            Logger.w(throwable = e) {
                "registerNetworkCallback denied (missing permission?); handover reconnect disabled"
            }
            false
        }
    }

    override fun unregisterNetworkCallback(callback: ConnectivityManager.NetworkCallback) {
        try {
            connectivityManager.unregisterNetworkCallback(callback)
        } catch (e: IllegalArgumentException) {
            Logger.w(throwable = e) {
                "unregisterNetworkCallback failed (callback was not registered)"
            }
        }
    }

    override fun relayFamilies(config: WarrenTunnelConfig): RelayFamilies {
        val raw =
            config.multihopDirectoryRaw?.takeIf { it.isNotBlank() } ?: return RelayFamilies.V4_ONLY
        val mask =
            WarrenJni.circuitEntryFamilies(
                raw,
                config.exitPubkeyHex,
                config.multihopTwoHop,
                config.entryCountry.orEmpty(),
                config.entryHop?.relayPubkeyHex.orEmpty(),
            )
        // `0` is a directory that carries nothing dialable, did not verify, or
        // does not list the exit.
        // Falling back to the historical shape keeps the gate from parking a
        // device for a fault that is not its network's.
        return if (mask == 0) RelayFamilies.V4_ONLY else RelayFamilies(mask)
    }

    override val selfPackage: String
        get() = vpnService.packageName

    override fun isAppInstalled(packageName: String): Boolean =
        try {
            vpnService.packageManager.getApplicationInfo(packageName, 0)
            true
        } catch (_: PackageManager.NameNotFoundException) {
            false
        }

    override fun uidOf(packageName: String): Int? =
        try {
            vpnService.packageManager.getApplicationInfo(packageName, 0).uid
        } catch (_: PackageManager.NameNotFoundException) {
            null
        }
}

/** Paired goodput probes deliver at both size classes. */
const val PATH_HEALTH_HEALTHY = 0

/**
 * Large probes die while small ones survive: a last-mile shrink. Deliberately NOT a wedge, it has
 * its own MSS-clamp / PMTU handling and a re-dial cannot cure it.
 */
const val PATH_HEALTH_DEGRADED_LARGE = 1

/** Both probe sizes die while the session stays up: a wedged datapath. */
const val PATH_HEALTH_DEGRADED_BOTH = 2

/**
 * The in-tunnel egress probe's verdict: the exit answers the client and forwards nothing to the
 * internet. Kept distinct from [PATH_HEALTH_DEGRADED_BOTH] because the goodput prober stays green
 * on this class (the exit answers the tunnel gateway it echoes off), so a log that conflated the
 * two could not tell a client-side wedge from a broken exit. Both read as wedged to the UI.
 */
const val PATH_HEALTH_EGRESS_DEAD = 3
