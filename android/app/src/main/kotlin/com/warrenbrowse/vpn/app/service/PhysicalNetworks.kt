package com.warrenbrowse.vpn.app.service

import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.net.NetworkRequest
import android.os.Build
import android.os.Handler
import android.os.Looper
import co.touchlab.kermit.Logger
import java.net.UnknownHostException

/**
 * The physical network under every tunnel, where the native side resolves the API host for its
 * protected sockets (`warren-jni/src/protected_transport.rs`, `PhysicalResolver`). While this app's
 * VPN is up the system resolver answers it through that VPN, where the exit's resolver could choose
 * the address; a protected socket leaves from the phone's real address and must never dial such an
 * answer. The VPN's owner may resolve on the networks under it, as it may protect a socket.
 */
class PhysicalNetworks(
    private val connectivityManager: ConnectivityManager,
    // Registers a callback told of the system's default network under every VPN, the one a
    // protected socket leaves on; false where the platform offers no such callback (before
    // Android 12). A lambda so a JVM test needs no NetworkRequest.
    private val watchSystemDefault: (ConnectivityManager.NetworkCallback) -> Boolean = { callback ->
        registerBestMatching(connectivityManager, callback)
    },
) {
    // The system's default physical network, as the best-matching callback last named it.
    @Volatile private var systemDefault: Network? = null
    private var callback: ConnectivityManager.NetworkCallback? = null

    /** Follows the system's default physical network until [stop]. */
    fun start() {
        if (callback != null) return
        val watcher =
            object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    systemDefault = network
                }

                override fun onLost(network: Network) {
                    if (network == systemDefault) systemDefault = null
                }
            }
        if (watchSystemDefault(watcher)) callback = watcher
    }

    fun stop() {
        val watcher = callback ?: return
        callback = null
        systemDefault = null
        try {
            connectivityManager.unregisterNetworkCallback(watcher)
        } catch (_: IllegalArgumentException) {
            // Not registered: nothing to undo.
        }
    }

    /** The handle of the physical network protected sockets leave on, 0 when there is none. */
    fun handle(): Long = current()?.networkHandle ?: 0L

    /**
     * [host] resolved on the physical network of [handle], one address per line; empty when that
     * network is gone or answered nothing. No address is logged.
     */
    fun resolve(handle: Long, host: String): String {
        val network = physical().firstOrNull { it.networkHandle == handle } ?: return ""
        return try {
            network.getAllByName(host).mapNotNull { it.hostAddress }.joinToString("\n")
        } catch (e: UnknownHostException) {
            Logger.w {
                "the API host did not resolve on the physical network (${e::class.simpleName})"
            }
            ""
        } catch (e: SecurityException) {
            Logger.w { "resolving on the physical network was refused (${e::class.simpleName})" }
            ""
        }
    }

    /**
     * The system's default physical network, where a protected socket leaves: a lookup on any other
     * network could answer an address the socket's own network does not route the same way. Before
     * the callback has named one (or before Android 12), a validated physical network when there is
     * one, else any physical network with internet.
     */
    private fun current(): Network? {
        val physical = physical()
        systemDefault
            ?.let { known -> physical.firstOrNull { it == known } }
            ?.let {
                return it
            }
        return physical.firstOrNull {
            connectivityManager
                .getNetworkCapabilities(it)
                ?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true
        } ?: physical.firstOrNull()
    }

    private companion object {
        /**
         * The best-matching network for a non-VPN internet request is the system's default network
         * under every VPN (the per-app default of the VPN's owner is the VPN itself). Android 12+.
         */
        fun registerBestMatching(
            connectivityManager: ConnectivityManager,
            callback: ConnectivityManager.NetworkCallback,
        ): Boolean {
            if (Build.VERSION.SDK_INT < Build.VERSION_CODES.S) return false
            val request =
                NetworkRequest.Builder()
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
                    .addCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN)
                    .build()
            return try {
                connectivityManager.registerBestMatchingNetworkCallback(
                    request,
                    callback,
                    Handler(Looper.getMainLooper()),
                )
                true
            } catch (e: SecurityException) {
                Logger.w {
                    "the system default network cannot be followed (${e::class.simpleName})"
                }
                false
            }
        }
    }

    // `allNetworks` is the one list that holds the networks under the VPN: the per-app default
    // network of the VPN's owner is the VPN itself.
    @Suppress("DEPRECATION")
    private fun physical(): List<Network> =
        connectivityManager.allNetworks.filter { network ->
            connectivityManager.getNetworkCapabilities(network)?.let {
                it.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) &&
                    it.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
            } == true
        }
}
