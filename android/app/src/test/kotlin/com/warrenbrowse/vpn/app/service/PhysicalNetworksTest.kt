package com.warrenbrowse.vpn.app.service

import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import io.mockk.every
import io.mockk.mockk
import io.mockk.verify
import java.net.InetAddress
import java.net.UnknownHostException
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/**
 * The physical network the native side resolves the API host on: never the VPN, a validated network
 * first, and the lookup made on that network itself, not through the app's default one.
 */
class PhysicalNetworksTest {

    private fun network(
        handle: Long,
        vpn: Boolean,
        validated: Boolean,
    ): Pair<Network, NetworkCapabilities> {
        val network = mockk<Network>()
        every { network.networkHandle } returns handle
        val caps = mockk<NetworkCapabilities>()
        every { caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_VPN) } returns !vpn
        every { caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) } returns true
        every { caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_VALIDATED) } returns validated
        return network to caps
    }

    private fun manager(vararg networks: Pair<Network, NetworkCapabilities>): ConnectivityManager {
        val cm = mockk<ConnectivityManager>()
        @Suppress("DEPRECATION")
        every { cm.allNetworks } returns networks.map { it.first }.toTypedArray()
        networks.forEach { (network, caps) ->
            every { cm.getNetworkCapabilities(network) } returns caps
        }
        return cm
    }

    @Test
    fun `the physical network is never the vpn and a validated one comes first`() {
        val vpn = network(1, vpn = true, validated = true)
        val unvalidated = network(2, vpn = false, validated = false)
        val wifi = network(3, vpn = false, validated = true)

        assertEquals(3L, PhysicalNetworks(manager(vpn, unvalidated, wifi)).handle())
        assertEquals(2L, PhysicalNetworks(manager(vpn, unvalidated)).handle())
        assertEquals(0L, PhysicalNetworks(manager(vpn)).handle(), "no physical network")
    }

    /**
     * A protected socket leaves on the system's default network, so that is the one the host is
     * resolved on, even when another physical network is validated and listed first.
     */
    @Test
    fun `the physical network is the system default one once it is known`() {
        val vpn = network(1, vpn = true, validated = true)
        val wifi = network(3, vpn = false, validated = true)
        val cellular = network(4, vpn = false, validated = true)
        val watchers = mutableListOf<ConnectivityManager.NetworkCallback>()
        val networks =
            PhysicalNetworks(manager(vpn, wifi, cellular)) { callback ->
                watchers += callback
                true
            }

        networks.start()
        val watcher = watchers.single()
        assertEquals(3L, networks.handle(), "nothing named yet")
        watcher.onAvailable(cellular.first)
        assertEquals(4L, networks.handle())
        watcher.onLost(cellular.first)
        assertEquals(3L, networks.handle(), "the default lost")
    }

    @Test
    fun `the host is resolved on the physical network it names, never on the vpn`() {
        val vpn = network(1, vpn = true, validated = true)
        val wifi = network(3, vpn = false, validated = true)
        every { wifi.first.getAllByName("api.example.test") } returns
            arrayOf(
                InetAddress.getByAddress(byteArrayOf(192.toByte(), 0, 2, 7)),
                InetAddress.getByAddress(ByteArray(16).also { it[15] = 1 }),
            )
        val networks = PhysicalNetworks(manager(vpn, wifi))

        assertEquals("192.0.2.7\n0:0:0:0:0:0:0:1", networks.resolve(3, "api.example.test"))
        assertEquals(
            "",
            networks.resolve(1, "api.example.test"),
            "the vpn is not a physical network",
        )
        verify(exactly = 0) { vpn.first.getAllByName(any()) }
    }

    @Test
    fun `a network that answers nothing gives no address`() {
        val wifi = network(3, vpn = false, validated = true)
        every { wifi.first.getAllByName(any()) } throws UnknownHostException("no answer")

        assertEquals("", PhysicalNetworks(manager(wifi)).resolve(3, "api.example.test"))
        assertEquals("", PhysicalNetworks(manager(wifi)).resolve(9, "api.example.test"), "gone")
    }
}
