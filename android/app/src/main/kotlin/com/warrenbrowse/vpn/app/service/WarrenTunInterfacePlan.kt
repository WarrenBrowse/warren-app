package com.warrenbrowse.vpn.app.service

import com.warrenbrowse.vpn.lib.model.AppRouting

/**
 * Pure description of the `VpnService.Builder` interface to establish for a given
 * [WarrenTunnelConfig]. Extracted from [WarrenQuinnAdapter] so the leak-prevention logic (IPv6
 * blackholing, DNS-in-tunnel, kill-switch blocking interface) can be unit-tested without a real
 * `VpnService`.
 *
 * The adapter translates a plan onto the builder verbatim: every [addresses] entry becomes
 * `addAddress`, every [routes] entry becomes `addRoute`, every [dnsServers] entry becomes
 * `addDnsServer`.
 */
data class WarrenTunInterfacePlan(
    val session: String,
    val addresses: List<TunCidr>,
    val routes: List<TunCidr>,
    val dnsServers: List<String>,
    val mtu: Int,
    /**
     * When true the interface is a kill-switch blackhole: it captures all traffic but no packet
     * pump is attached, so everything is dropped. Used to keep traffic from leaking to the physical
     * network while the real tunnel is down and `lockdownMode` is enabled.
     */
    val blocking: Boolean,
    /**
     * Which apps the interface captures (split tunnelling). A [blocking] plan captures every app,
     * except in include-only where it captures exactly the allow list of the live plan (see
     * [planTunInterface]).
     */
    val appRouting: AppRouting = AppRouting.AllApps,
    /**
     * A [blocking] interface that holds only the apps locked to the VPN while no tunnel runs
     * ([planLockGuard]).
     */
    val lockGuard: Boolean = false,
    /**
     * Whether the interface reports its traffic as metered. The platform default from API 29 is
     * metered, which would make apps defer their work on an unmetered network as soon as the tunnel
     * is up.
     */
    val metered: Boolean = true,
) {
    data class TunCidr(val address: String, val prefixLength: Int)
}

/** Tunnel-internal addressing, matching the Warren exit gateway layout. */
object WarrenTunDefaults {
    /** Client address assigned inside the tunnel (legacy fixed pair). */
    const val IPV4_ADDRESS = "10.64.0.1"
    const val IPV4_PREFIX = 32

    /** Unique-local IPv6 client address, only assigned when IPv6 is enabled. */
    const val IPV6_ADDRESS = "fd00::1"
    const val IPV6_PREFIX = 128

    const val IPV4_DEFAULT_ROUTE = "0.0.0.0"
    const val IPV6_DEFAULT_ROUTE = "::"

    /**
     * Warren exit DNS resolver address (`10.66.0.1:53`). Used as the default in-tunnel resolver so
     * DNS queries egress through the tunnel instead of the LAN resolver. See `warren-exit
     * --dns-listen`.
     */
    const val EXIT_DNS_RESOLVER = "10.66.0.1"

    /**
     * The resolver a blocking interface names (TEST-NET-1, never answered): with no DNS server on
     * an active VPN, Android lets `getaddrinfo` query the physical network's resolver. Inside the
     * blackhole's default route, so a query to it dies there.
     */
    const val BLACKHOLE_DNS_SERVER = "192.0.2.1"

    // Largest usable TUN MTU for the Warren QUIC tunnel and the default. The
    // QUIC datagram path cannot carry more, so this doubles as the ceiling the
    // user-configurable MTU is clamped to (the user may only lower it).
    const val MTU = 1280
}

/**
 * Compute the TUN interface plan for [config].
 *
 * Privacy rules enforced here:
 * - IPv4 is always routed into the tunnel (`0.0.0.0/0`).
 * - IPv6 default route (`::/0`) is **always** installed so IPv6 can never leak to the physical
 *   network. When [WarrenTunnelConfig.enableIpv6] is false no IPv6 address is assigned, so captured
 *   IPv6 traffic is blackholed (apps get no global v6 address and any stray packet is dropped).
 *   When true, the ULA address is assigned and IPv6 is carried through the tunnel.
 * - DNS always points at an in-tunnel resolver (custom servers when the user provides them,
 *   otherwise the exit resolver) so DNS cannot leak.
 *
 * @param blocking when true, returns a kill-switch blackhole plan: full capture, no DNS, no pump.
 *   Used while the real tunnel is down under lockdown so traffic stays blocked rather than falling
 *   back to the physical network.
 * @param appRouting the apps the interface captures, from [tunAppRouting]. The blackhole ignores a
 *   bypass list (an excluded app is blocked with the rest) and keeps an include-only allow list:
 *   every included app stays captured, and every other app keeps the network the mode left it on.
 */
fun planTunInterface(
    config: WarrenTunnelConfig,
    blocking: Boolean = false,
    appRouting: AppRouting = AppRouting.AllApps,
): WarrenTunInterfacePlan {
    val addresses =
        mutableListOf(
            WarrenTunInterfacePlan.TunCidr(
                WarrenTunDefaults.IPV4_ADDRESS,
                WarrenTunDefaults.IPV4_PREFIX,
            ),
        )
    if (config.enableIpv6) {
        addresses +=
            WarrenTunInterfacePlan.TunCidr(
                WarrenTunDefaults.IPV6_ADDRESS,
                WarrenTunDefaults.IPV6_PREFIX,
            )
    }

    // Capture everything. The IPv6 default route is present regardless of
    // the toggle: with no v6 address it acts as a blackhole (no leak); with
    if (blocking) {
        // Kill-switch interface: capture EVERYTHING (LAN included), resolve
        // nothing, pump nothing. "Allow LAN" never weakens the kill switch.
        // It still names a resolver, one inside its own blackhole.
        return WarrenTunInterfacePlan(
            session = BLOCKING_SESSION,
            addresses = addresses,
            routes =
                listOf(
                    WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV4_DEFAULT_ROUTE, 0),
                    WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV6_DEFAULT_ROUTE, 0),
                ),
            dnsServers = listOf(WarrenTunDefaults.BLACKHOLE_DNS_SERVER),
            mtu = WarrenTunDefaults.MTU,
            blocking = true,
            appRouting = appRouting as? AppRouting.OnlyFor ?: AppRouting.AllApps,
        )
    }

    val dnsServers = resolveDnsServers(config.dns)

    // IPv4 capture. By default the whole internet (0.0.0.0/0) is tunnelled.
    // With "allow LAN", the RFC1918 / link-local ranges are excluded so LAN
    // hosts are reachable directly; the in-tunnel resolver(s) (the exit
    // resolver 10.66.0.1 or a content-blocking 10.66.255.x, both inside 10/8) are
    // re-added as /32 routes so DNS still travels through the tunnel and never
    // leaks to the LAN resolver.
    //
    // The exit gateway is re-added even when it is not the configured resolver:
    // it is what the in-tunnel egress probe queries, so leaving it in the
    // excluded 10/8 would make the probe report "the exit forwards nothing" on
    // a healthy tunnel and tear it down.
    val ipv4Routes =
        if (config.allowLan) {
            ipv4RoutesExcluding(LAN_EXCLUDED_IPV4) +
                (dnsServers.filter { !it.contains(':') } + WarrenTunDefaults.EXIT_DNS_RESOLVER)
                    .distinct()
                    .map { WarrenTunInterfacePlan.TunCidr(it, 32) }
        } else {
            listOf(WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV4_DEFAULT_ROUTE, 0))
        }

    // The IPv6 default route is present regardless of the toggles: with no
    // v6 address it acts as a blackhole (no leak); with a v6 address it
    // carries IPv6 through the tunnel. IPv6 LAN sharing is not offered.
    val routes =
        ipv4Routes + WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV6_DEFAULT_ROUTE, 0)

    return WarrenTunInterfacePlan(
        session = ACTIVE_SESSION,
        addresses = addresses,
        routes = routes,
        dnsServers = dnsServers,
        // Clamp defensively: never above the Warren QUIC ceiling (raising it
        // risks black-holing oversized encapsulated packets), never below a
        // usable minimum. This caps to the ceiling, so the MTU can only be
        // lowered, never raised. When IPv6 is enabled the floor is raised to
        // the IPv6 minimum link MTU (1280): a smaller MTU with a v6 address
        // makes VpnService.Builder.establish() throw "Cannot set address".
        mtu = config.mtu.coerceIn(if (config.enableIpv6) IPV6_MIN_MTU else MIN_MTU, MAX_MTU),
        blocking = false,
        appRouting = appRouting,
        metered = false,
    )
}

/**
 * The blackhole that holds the apps locked to the VPN while no tunnel runs (docs/app-routing.md
 * section 8): exactly [routing]'s apps, every address family, no pump, no resolver but its own.
 * This app is not on it, so its own API calls, like every app that is not locked, keep the network.
 * "Allow LAN" does not open it, as it does not open the kill switch.
 */
fun planLockGuard(routing: AppRouting.OnlyFor): WarrenTunInterfacePlan =
    WarrenTunInterfacePlan(
        session = BLOCKING_SESSION,
        addresses =
            listOf(
                WarrenTunInterfacePlan.TunCidr(
                    WarrenTunDefaults.IPV4_ADDRESS,
                    WarrenTunDefaults.IPV4_PREFIX,
                ),
            ),
        routes =
            listOf(
                WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV4_DEFAULT_ROUTE, 0),
                WarrenTunInterfacePlan.TunCidr(WarrenTunDefaults.IPV6_DEFAULT_ROUTE, 0),
            ),
        dnsServers = listOf(WarrenTunDefaults.BLACKHOLE_DNS_SERVER),
        mtu = WarrenTunDefaults.MTU,
        blocking = true,
        appRouting = routing,
        lockGuard = true,
    )

/**
 * The routing the interface applies for [routing] resolved from the settings.
 *
 * Include-only carries this app too: the in-tunnel egress probe and the NAT-PMP client are sockets
 * of this app aimed at the tunnel gateway, and outside the allow list they would reach the physical
 * network instead, where the probe convicts a healthy exit. The rest is as in a full tunnel: the
 * relay and token-mint sockets are protected by the engine, and this app's other API calls go
 * through the tunnel.
 */
fun tunAppRouting(routing: AppRouting, selfPackage: String): AppRouting =
    when (routing) {
        is AppRouting.OnlyFor -> AppRouting.OnlyFor(routing.packages + selfPackage)
        AppRouting.AllApps,
        is AppRouting.Bypass -> routing
    }

private const val MIN_MTU = 576
private const val MAX_MTU = WarrenTunDefaults.MTU

/** IPv6 minimum link MTU (RFC 8200). VpnService rejects a v6 address below it. */
private const val IPV6_MIN_MTU = 1280

/**
 * RFC1918 private ranges + link-local, excluded from the TUN routes when "allow LAN" is on so local
 * hosts are reachable off-tunnel.
 */
private val LAN_EXCLUDED_IPV4 =
    listOf(
        WarrenTunInterfacePlan.TunCidr("10.0.0.0", 8),
        WarrenTunInterfacePlan.TunCidr("172.16.0.0", 12),
        WarrenTunInterfacePlan.TunCidr("192.168.0.0", 16),
        WarrenTunInterfacePlan.TunCidr("169.254.0.0", 16),
    )

/**
 * Compute the IPv4 route set that covers `0.0.0.0/0` minus [excluded], expressed as a minimal list
 * of aligned CIDR blocks. Used to build the "allow LAN" split-route table without an OS
 * `excludeRoute` call (which only exists on API 33+). Pure 32-bit arithmetic; unit-tested.
 */
fun ipv4RoutesExcluding(
    excluded: List<WarrenTunInterfacePlan.TunCidr>,
): List<WarrenTunInterfacePlan.TunCidr> {
    var kept = listOf(0L to 0) // (network base, prefix), starting at 0.0.0.0/0
    for (ex in excluded) {
        val exBase = ipv4ToLong(ex.address)
        kept = kept.flatMap { (base, prefix) -> subtractV4(base, prefix, exBase, ex.prefixLength) }
    }
    return kept
        .sortedBy { it.first }
        .map { (base, prefix) -> WarrenTunInterfacePlan.TunCidr(longToIpv4(base), prefix) }
}

/** Subtract the CIDR [exBase]/[exPrefix] from [base]/[prefix]. */
private fun subtractV4(
    base: Long,
    prefix: Int,
    exBase: Long,
    exPrefix: Int,
): List<Pair<Long, Int>> =
    when {
        // No overlap: keep the block whole.
        !v4Overlaps(base, prefix, exBase, exPrefix) -> listOf(base to prefix)
        // Block fully inside the excluded range: drop it.
        v4Contains(exBase, exPrefix, base, prefix) -> emptyList()
        // Partial overlap: split into two halves and recurse (terminates once
        // each half is either disjoint from or contained in the excluded range).
        else -> {
            val childPrefix = prefix + 1
            val half = 1L shl (32 - childPrefix)
            subtractV4(base, childPrefix, exBase, exPrefix) +
                subtractV4(base + half, childPrefix, exBase, exPrefix)
        }
    }

/** True if a/aPrefix fully contains b/bPrefix. */
private fun v4Contains(aBase: Long, aPrefix: Int, bBase: Long, bPrefix: Int): Boolean =
    aPrefix <= bPrefix && (bBase and v4Mask(aPrefix)) == aBase

/** Two aligned CIDRs overlap iff one contains the other. */
private fun v4Overlaps(aBase: Long, aPrefix: Int, bBase: Long, bPrefix: Int): Boolean =
    v4Contains(aBase, aPrefix, bBase, bPrefix) || v4Contains(bBase, bPrefix, aBase, aPrefix)

private fun v4Mask(prefix: Int): Long =
    if (prefix == 0) 0L else (0xFFFFFFFFL shl (32 - prefix)) and 0xFFFFFFFFL

private fun ipv4ToLong(addr: String): Long =
    addr.split('.').fold(0L) { acc, octet -> (acc shl 8) or (octet.toLong() and 0xFF) }

private fun longToIpv4(value: Long): String =
    "${(value shr 24) and 0xFF}.${(value shr 16) and 0xFF}.${(value shr 8) and 0xFF}.${value and 0xFF}"

/**
 * Resolve the DNS servers to install. Custom valid resolvers win; otherwise the exit resolver is
 * used so DNS always travels through the tunnel.
 */
private fun resolveDnsServers(dns: WarrenTunnelConfig.DnsConfig?): List<String> {
    if (dns != null && dns.state == WarrenTunnelConfig.DnsConfig.STATE_CUSTOM) {
        val valid = dns.customServers.filter { isValidIpLiteral(it) }
        if (valid.isNotEmpty()) return valid
        // Custom mode with no usable address: fall back to the in-tunnel
        // resolver rather than leaving DNS unset (which would leak to the
        // LAN resolver).
    }
    // Default mode with content blocking on: point DNS at the exit's encoded
    // per-category resolver (10.66.255.<mask>), which serves the blocklists.
    // Mirrors talpid_types::net::content_blocking_resolver. No blockers => the
    // vanilla resolver.
    if (dns != null && dns.state == WarrenTunnelConfig.DnsConfig.STATE_DEFAULT) {
        val mask = contentBlockingMask(dns)
        if (mask != 0) return listOf("$DNS_BLOCKING_IP_PREFIX$mask")
    }
    return listOf(WarrenTunDefaults.EXIT_DNS_RESOLVER)
}

/**
 * OR-together the enabled content-blocking categories into the last byte of the `10.66.255.x`
 * resolver address. Bit layout matches the exit and the desktop daemon: ads=1, trackers=2,
 * malware=4, adult=8, gambling=16, social=32.
 */
private fun contentBlockingMask(dns: WarrenTunnelConfig.DnsConfig): Int {
    var mask = 0
    if (dns.blockAds) mask = mask or 0x01
    if (dns.blockTrackers) mask = mask or 0x02
    if (dns.blockMalware) mask = mask or 0x04
    if (dns.blockAdultContent) mask = mask or 0x08
    if (dns.blockGambling) mask = mask or 0x10
    if (dns.blockSocialMedia) mask = mask or 0x20
    return mask
}

/**
 * Base of the exit's per-category blocking resolvers (10.66.255.0/26), inside the tunnel pool.
 * Never inside 100.64.0.0/10, which Tailscale and other overlays claim.
 */
private const val DNS_BLOCKING_IP_PREFIX = "10.66.255."

/**
 * Minimal IPv4/IPv6 literal validation. Rejects empty, host:port and obviously malformed values
 * before they reach `addDnsServer` (which would throw and abort tunnel establishment).
 */
fun isValidIpLiteral(value: String): Boolean {
    val v = value.trim()
    if (v.isEmpty()) return false
    if (v.contains(':') && v.contains('.')) return false // no host:port v4
    return if (v.contains(':')) isValidIpv6(v) else isValidIpv4(v)
}

private fun isValidIpv4(v: String): Boolean {
    val parts = v.split('.')
    if (parts.size != 4) return false
    return parts.all { part ->
        part.isNotEmpty() && part.length <= 3 && part.all(Char::isDigit) && part.toInt() in 0..255
    }
}

private fun isValidIpv6(v: String): Boolean {
    // The standard hextet form with at most one "::" compression, eight
    // hextets in all: a form VpnService.Builder refuses would leave the
    // interface without the resolver the user chose.
    if (v.count { it == ':' } < 2) return false
    val doubleColons = Regex("::").findAll(v).count()
    if (doubleColons > 1) return false
    val hextets = v.split(':').filter { it.isNotEmpty() }
    val sizeOk = if (doubleColons == 1) hextets.size <= 7 else hextets.size == 8
    return sizeOk &&
        hextets.all {
            it.length <= 4 && it.all { c -> c.isDigit() || c.lowercaseChar() in 'a'..'f' }
        }
}

// One constant VpnService session name for every interface (active OR
// blackhole). The name is just the OS-level identity of the VPN app; encoding
// transient state into it made the Android NetworkAgent label go stale (it
// kept showing "(blocking)" after recovery, because establish() does not
// reliably refresh the session string). The real active/blocking state is
// carried by WarrenTunnelState (app UI) + the persistent notification, never
// by this string. The `blocking` boolean on the plan stays the discriminator.
private const val ACTIVE_SESSION = "Warren VPN"
private const val BLOCKING_SESSION = ACTIVE_SESSION
