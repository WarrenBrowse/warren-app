package com.warrenbrowse.vpn.app.connect

import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.app.service.WarrenTunnelConfig
import com.warrenbrowse.vpn.jni.WarrenJni
import com.warrenbrowse.vpn.jni.WarrenNativeRuntime
import com.warrenbrowse.vpn.lib.model.wallet.WalletAddress
import com.warrenbrowse.vpn.lib.repository.ExitChoice
import com.warrenbrowse.vpn.lib.repository.ExitPin
import com.warrenbrowse.vpn.lib.repository.ExitPinResolver
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenRelaySummary
import com.warrenbrowse.vpn.lib.repository.relayOrNull

/**
 * Composes a [WarrenTunnelConfig] from in-memory state.
 *
 * Reads the user's toggles from [WarrenLocalSettingsRepository] and resolves the actual exit /
 * entry relays via [RelayCatalog] (which is itself backed by `WarrenJni.listRelays()`, on the
 * daemon's hourly refresh cadence). The picker pin can name a country, a city or one exit, so it is
 * resolved through [exitPins] (the shared Rust rule, over the snapshot) to the single concrete exit
 * the engine dials; with nothing pinned, or nothing active in the pinned scope, the unpinned arm of
 * the same rule runs, which prefers the exit country and otherwise picks the heaviest exit
 * anywhere.
 */
class WarrenTunnelConfigBuilder(
    private val localSettings: WarrenLocalSettingsRepository,
    private val productFlags: WarrenProductFlags,
    private val relayCatalog: RelayCatalog,
    // The exit choice runs in Rust; the default only touches WarrenJni when a
    // config is built, so constructing the builder in a JVM test loads no
    // native library. Tests pass a scripted resolver.
    private val exitPins: ExitPinResolver = JniExitPinResolver(),
    // Whether an exit may still be dialled over a `listRelays` array, judged
    // in Rust; a lambda, so constructing the builder in a JVM test loads no
    // native library.
    private val exitDialable: (relaysJson: String, exitPubkeyHex: String) -> Boolean =
        { relays, exit ->
            WarrenJni.exitDialable(relays, exit)
        },
    // Whether a pinned entry country has an entry a return may take, judged in Rust: not the exit
    // the return goes to (empty when unknown), a candidate in the list, routed by this network.
    private val entryCountryServable:
        (country: String, exitPubkeyHex: String, relaysJson: String) -> Boolean =
        { country, exit, relays ->
            WarrenJni.entryCountryServable(country, exit, relays)
        },
    // Injectable so the builder stays unit-testable without the native lib.
    // Production binds the JNI prefetch (signed multi-hop directory, fetched on
    // the physical network before the TUN is up); tests pass a stub. Wrapped in
    // a lambda (not a `::` reference) so constructing the builder never triggers
    // WarrenJni's static loadLibrary in a JVM test.
    private val fetchMultihopDirectory: () -> String = {
        WarrenNativeRuntime.awaitReadyBlocking()
        WarrenJni.fetchMultihopDirectory()
    },
) {

    /**
     * Build a config or `null` if the relay catalogue is empty (no available exit). Callers should
     * surface a "no exit reachable" message to the user when this happens.
     */
    fun build(walletPubkey: WalletAddress): WarrenTunnelConfig? {
        val daitaEnabled = localSettings.daitaEnabled.value
        val natPmpEnabled = localSettings.natPmpEnabled.value
        val ipv6Enabled = localSettings.ipv6Enabled.value
        val lockdownMode = localSettings.lockdownMode.value
        val allowLan = localSettings.allowLan.value

        // The fresh snapshot, or a fetch when it is stale: an exit switch dials
        // from the list the user just picked from instead of refetching it.
        val relays = relayCatalog.relaysForDial()
        val exitCountry = localSettings.exitCountry.value
        val multiHopEnabled = localSettings.multiHopEnabled.value

        // Exit precedence: explicit picker > the unpinned rule (preferred
        // country, then anywhere). Both arms are the Rust choice, so an
        // Android dial lands on the node the daemon and iOS dial from the same
        // directory; the picker pin can name a country or a city, and either
        // way it is resolved to one concrete exit here, because the engine
        // only ever accepts a single exit.
        val pin = localSettings.exitPin.value
        val exit =
            when (val choice = chooseExit(pin, exitCountry, relays)) {
                is ExitChoice.Picked -> choice.relay
                ExitChoice.NoneInScope -> {
                    Logger.e("WarrenTunnelConfigBuilder: no active relay in catalogue")
                    return null
                }
                // The rule never ran, so every wider scope is a guess: dialling one
                // would put a user who pinned a country on an exit somewhere else
                // with nothing said. Refuse instead and let the caller surface it.
                ExitChoice.ResolverFailed -> {
                    Logger.e(
                        "WarrenTunnelConfigBuilder: the exit choice could not run, not dialling",
                    )
                    return null
                }
            }

        // Always ride the multi-hop wire: the production exit fleet runs the
        // unified `:443` dispatcher (`warren-exit --multihop`), which ONLY
        // accepts a `WarrenMultihopFrame` (exit_id + setup) as the first frame.
        // A bare `Setup` (no `WarrenMultihopFrame` wrapper) cannot be decoded
        // by the dispatcher and is silently dropped (the client then sees
        // "read SetupAck: connection lost"). So we always send a
        // present-but-empty `entry_hop` to route warren-jni through
        // `run_multi_hop_session`. Whether that yields TWO hops or ONE is the
        // user's choice: `multihopTwoHop` from the multi-hop toggle. On
        // `true` warren-jni auto-selects a DISTINCT entry relay (HPKE entry
        // then exit, real 2-hop); on `false` it collapses the circuit onto the
        // exit node itself (a 1-hop circuit on the same wire, faster but the
        // node sees both the user IP and the destination). Default `true`
        // preserves today's Android behavior.
        // Prefetch the signed multi-hop directory here, on the physical network,
        // BEFORE the VpnService TUN is established. warren-jni verifies + uses
        // this blob in run_multi_hop_session; fetching it there (post-TUN) would
        // route the request into the half-open tunnel and blackhole it.
        val multihopDirectory = fetchMultihopDirectory()
        if (multihopDirectory.isEmpty()) {
            Logger.e("WarrenTunnelConfigBuilder: multi-hop directory fetch returned empty")
            return null
        }

        return WarrenTunnelConfig(
            exitPubkeyHex = exit.exitPubkeyHex,
            exitEndpoint = exit.endpoint,
            exitId = exit.exitId,
            exitLocationCountry = exit.country,
            exitLocationCity = exit.city,
            relayList = JniExitPinResolver.encodeRelays(relays),
            walletPubkeyHex = walletPubkey.value,
            entryHop = WarrenTunnelConfig.EntryHop(),
            // Preferred entry country (null = auto). Honoured natively by
            // run_multi_hop_session once the .so carries the entry_country field.
            entryCountry = localSettings.entryCountry.value,
            multihopTwoHop = multiHopEnabled,
            multihopDirectoryRaw = multihopDirectory,
            daita =
                if (daitaEnabled) {
                    WarrenTunnelConfig.DaitaSpec(
                        paddingMachine = DEFAULT_DAITA_MACHINE,
                        normalizePackets = true,
                    )
                } else null,
            natPmpEnabled = natPmpEnabled,
            natPmpProtocol = localSettings.natPmpProtocol.value,
            natPmpExternalPort = localSettings.natPmpExternalPort.value,
            natPmpLifetimeSecs = localSettings.natPmpLifetimeSecs.value,
            enableIpv6 = ipv6Enabled,
            lockdownMode = lockdownMode,
            dns = buildDnsConfig(),
            allowLan = allowLan,
            // Beta builds never send a user bandwidth value: the beta cap
            // is network-imposed and enforced by the exits.
            maxRateBps = if (productFlags.isBeta) 0 else localSettings.maxRateBps.value,
        )
    }

    /**
     * The one exit a dial goes to: the pinned scope first, and the unpinned rule when nothing is
     * pinned or the pinned scope holds nothing active. A [ExitChoice.ResolverFailed]
     * short-circuits: a scope the rule never evaluated must not be widened.
     */
    private fun chooseExit(
        pin: ExitPin,
        exitCountry: String?,
        relays: List<WarrenRelaySummary>,
    ): ExitChoice {
        if (pin != ExitPin.Automatic) {
            when (val pinned = exitPins.resolve(pin, relays)) {
                is ExitChoice.Picked,
                ExitChoice.ResolverFailed -> return pinned
                ExitChoice.NoneInScope -> Unit
            }
        }
        return exitPins.automatic(exitCountry, relays)
    }

    /**
     * Whether the signed list withdraws every exit of [pin]: the pin names a location, and the
     * catalogue, which holds exits, lets the dial pick none in it (drained, parked, marked stale
     * while the list is believed, or no longer carried). An automatic pin withdraws nothing.
     */
    private fun pinWithdrawn(pin: ExitPin, relays: List<WarrenRelaySummary>): Boolean =
        pin != ExitPin.Automatic &&
            relays.isNotEmpty() &&
            exitPins.resolve(pin, relays) == ExitChoice.NoneInScope

    /**
     * The pin key of the location [config]'s exit lies outside of, when the session runs there
     * because the signed list withdrew the pin; null when it is on the pin or nothing is pinned.
     * The exit's place is read from the catalogue row, else from the config's own location (an exit
     * the list stopped carrying is still where it was); a config that carries neither is taken as
     * on the pin, so nothing is announced that cannot be told.
     */
    fun offPinKey(config: WarrenTunnelConfig): String? {
        val pin = localSettings.exitPin.value
        if (pin == ExitPin.Automatic) return null
        val row =
            relayCatalog.list().firstOrNull {
                it.exitPubkeyHex.equals(config.exitPubkeyHex, ignoreCase = true)
            }
        val onPin =
            when {
                row != null -> pinAdmits(pin, row)
                config.exitLocationCountry == null -> true
                else ->
                    pinAdmits(
                        pin,
                        country = config.exitLocationCountry,
                        city = config.exitLocationCity.orEmpty(),
                        exitId = config.exitId.orEmpty(),
                    )
            }
        return if (onPin) null else JniExitPinResolver.encodePin(pin)
    }

    /**
     * Whether the catalogue held now shows an exit in the pinned location the session may go back
     * to: a candidate, never an exit of unknown standing.
     */
    fun pinServable(): Boolean {
        val pin = localSettings.exitPin.value
        val exit =
            when (pin) {
                ExitPin.Automatic -> null
                else ->
                    (exitPins.resolveForReturn(pin, relayCatalog.list()) as? ExitChoice.Picked)
                        ?.relay ?: return false
            }
        return entryServes(exit?.exitPubkeyHex.orEmpty())
    }

    /**
     * Whether the pinned entry country, on two hops, shows an entry the session may go back to in
     * front of the exit [exitPubkeyHex] the return goes to (empty when the return does not know
     * it).
     */
    private fun entryServes(exitPubkeyHex: String): Boolean {
        val country = localSettings.entryCountry.value?.takeIf { it.isNotBlank() }
        if (!localSettings.multiHopEnabled.value || country == null) return true
        return entryCountryServable(
            country,
            exitPubkeyHex,
            JniExitPinResolver.encodeRelays(relayCatalog.list()),
        )
    }

    private fun pinAdmits(pin: ExitPin, row: WarrenRelaySummary): Boolean =
        pinAdmits(pin, row.country, row.city, row.exitId)

    private fun pinAdmits(pin: ExitPin, country: String, city: String, exitId: String): Boolean =
        when (pin) {
            ExitPin.Automatic -> true
            is ExitPin.Country -> country.equals(pin.country, ignoreCase = true)
            is ExitPin.City ->
                country.equals(pin.country, ignoreCase = true) &&
                    city.equals(pin.city, ignoreCase = true)
            is ExitPin.Exit -> exitId.equals(pin.exitId, ignoreCase = true)
        }

    /**
     * Whether the catalogue held now withdraws [exitPubkeyHex]: a drain, a stale mark the list is
     * believed on, or an exit it no longer carries. Read from memory; an empty catalogue withdraws
     * nothing, since it says nothing.
     */
    fun exitWithdrawn(exitPubkeyHex: String): Boolean {
        val relays = relayCatalog.list()
        if (relays.isEmpty()) return false
        return !exitDialable(JniExitPinResolver.encodeRelays(relays), exitPubkeyHex)
    }

    /**
     * The config a drop retry dials instead of [previous]: the same session moved to an alternative
     * exit the pin admits, or `null` when the catalogue snapshot holds none (the retry then redials
     * [previous]).
     *
     * Resolved from memory alone, the way the desktop `assemble_failover_for_attempt` picks from
     * the daemon's own list: the retry runs behind the kill-switch blackhole, where no unprotected
     * socket leaves the device, so a fetch here could only wait out the transport's timeout before
     * the redial starts. The snapshot is read whatever its age, and the directory blob travels with
     * the session: `run_multi_hop_session` verifies its signature and its expiry at dial, so a
     * stale one fails the dial exactly as the same-config redial does.
     */
    fun buildFailover(previous: WarrenTunnelConfig): WarrenTunnelConfig? {
        // Both a refusal and a failure leave the retry on `previous`, which is
        // the fail-safe move here: the session redials the exit it was on.
        val pin = localSettings.exitPin.value
        val relays = relayCatalog.list()
        val alternative =
            exitPins
                .failover(pin, localSettings.exitCountry.value, relays, previous.exitPubkeyHex)
                .relayOrNull()
                // The pinned location yields to a withdrawal the signed list
                // made of every exit it has, for as long as it lasts: the
                // alternative is then any exit the list lets the session dial.
                ?: exitPins
                    .failover(ExitPin.Automatic, null, relays, previous.exitPubkeyHex)
                    .relayOrNull()
                    ?.takeIf { pinWithdrawn(pin, relays) }
                ?: return null
        return previous.copy(
            exitPubkeyHex = alternative.exitPubkeyHex,
            exitEndpoint = alternative.endpoint,
            exitId = alternative.exitId,
            exitLocationCountry = alternative.country,
            exitLocationCity = alternative.city,
            relayList = JniExitPinResolver.encodeRelays(relays),
        )
    }

    /**
     * Compose the [WarrenTunnelConfig.DnsConfig] from the persisted DNS settings. Returns `null`
     * when DNS is in default mode with no content blocking, so the tunnel uses the exit resolver
     * with no extra payload.
     */
    private fun buildDnsConfig(): WarrenTunnelConfig.DnsConfig? {
        val state = localSettings.dnsState.value
        val custom = localSettings.customDnsServers.value
        val blockAds = localSettings.blockAds.value
        val blockTrackers = localSettings.blockTrackers.value
        val blockMalware = localSettings.blockMalware.value
        val blockAdult = localSettings.blockAdultContent.value
        val blockGambling = localSettings.blockGambling.value
        val blockSocial = localSettings.blockSocialMedia.value

        val isCustom = state == WarrenLocalSettingsRepository.DNS_STATE_CUSTOM
        val anyBlocking =
            blockAds || blockTrackers || blockMalware || blockAdult || blockGambling || blockSocial

        if (!isCustom && !anyBlocking) return null

        return WarrenTunnelConfig.DnsConfig(
            state =
                if (isCustom) {
                    WarrenTunnelConfig.DnsConfig.STATE_CUSTOM
                } else {
                    WarrenTunnelConfig.DnsConfig.STATE_DEFAULT
                },
            customServers = if (isCustom) custom else emptyList(),
            blockAds = blockAds,
            blockTrackers = blockTrackers,
            blockMalware = blockMalware,
            blockAdultContent = blockAdult,
            blockGambling = blockGambling,
            blockSocialMedia = blockSocial,
        )
    }

    private companion object {
        // Tamaraw is the single padding machine warren-core ships today.
        const val DEFAULT_DAITA_MACHINE = "tamaraw"
    }
}
