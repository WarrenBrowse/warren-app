package com.warrenbrowse.vpn.app.service

import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import co.touchlab.kermit.Logger
import java.net.UnknownHostException

/**
 * The physical network under every tunnel, where the native side resolves the API host for its
 * protected sockets (`warren-jni/src/protected_transport.rs`, `PhysicalResolver`). While this app's
 * VPN is up the system resolver answers it through that VPN, where the exit's resolver could choose
 * the address; a protected socket leaves from the phone's real address and must never dial such an
 * answer. The VPN's owner may resolve on the networks under it, as it may protect a socket.
 */
class PhysicalNetworks(private val connectivityManager: ConnectivityManager) {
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
            Logger.w { "the API host did not resolve on the physical network (${e::class.simpleName})" }
            ""
        } catch (e: SecurityException) {
            Logger.w { "resolving on the physical network was refused (${e::class.simpleName})" }
            ""
        }
    }

    /** A validated physical network when there is one, else any physical network with internet. */
    private fun current(): Network? {
        val physical = physical()
        return physical.firstOrNull {
            connectivityManager
                .getNetworkCapabilities(it)
                ?.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) == true
        } ?: physical.firstOrNull()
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
