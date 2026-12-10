package com.warrenbrowse.vpn.app.connect

import com.warrenbrowse.vpn.app.service.WarrenTunnelConfig
import com.warrenbrowse.vpn.lib.model.wallet.WalletAddress
import com.warrenbrowse.vpn.lib.repository.ExitChoice
import com.warrenbrowse.vpn.lib.repository.ExitPin
import com.warrenbrowse.vpn.lib.repository.ExitPinResolver
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenRelaySummary
import io.mockk.every
import io.mockk.mockk
import kotlinx.coroutines.flow.MutableStateFlow

/** The catalogue rows, settings, scripted exit rule and builder the config builder tests share. */
abstract class WarrenTunnelConfigBuilderFixtures {
    protected val pubkey = WalletAddress("wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB")

    protected val sampleRelay =
        RelayInfo(
            exitId = "2921abad869e94064b56cf48c8da3631",
            exitPubkeyHex = "2921abad869e94064b56cf48c8da3631",
            endpoint = "warren-exit-1.warren.brown:443",
            country = "DE",
            city = "Falkenstein",
            active = true,
            weight = 100,
        )

    protected fun mockRepo(
        daita: Boolean = false,
        natPmp: Boolean = false,
        // Mirrors the production default (multi-hop ON): single-hop is opt-in.
        multiHop: Boolean = true,
        maxRateBps: Long = 0L,
        selectedExitId: String? = null,
        exitPin: ExitPin? = null,
        entryCountry: String? = null,
        exitCountry: String? = null,
        natPmpProtocol: String = "udp",
        natPmpExternalPort: Int = 0,
        natPmpLifetimeSecs: Int = 3600,
        ipv6: Boolean = false,
        lockdown: Boolean = false,
        allowLan: Boolean = false,
        dnsState: String = WarrenLocalSettingsRepository.DNS_STATE_DEFAULT,
        customDns: List<String> = emptyList(),
        blockAds: Boolean = false,
        blockTrackers: Boolean = false,
        blockMalware: Boolean = false,
        blockAdult: Boolean = false,
        blockGambling: Boolean = false,
        blockSocial: Boolean = false,
    ): WarrenLocalSettingsRepository {
        val repo: WarrenLocalSettingsRepository = mockk()
        every { repo.daitaEnabled } returns MutableStateFlow(daita)
        every { repo.natPmpEnabled } returns MutableStateFlow(natPmp)
        every { repo.natPmpProtocol } returns MutableStateFlow(natPmpProtocol)
        every { repo.natPmpExternalPort } returns MutableStateFlow(natPmpExternalPort)
        every { repo.natPmpLifetimeSecs } returns MutableStateFlow(natPmpLifetimeSecs)
        every { repo.multiHopEnabled } returns MutableStateFlow(multiHop)
        every { repo.selectedExitId } returns MutableStateFlow(selectedExitId)
        every { repo.exitPin } returns
            MutableStateFlow(
                exitPin ?: selectedExitId?.let { ExitPin.Exit(it) } ?: ExitPin.Automatic,
            )
        every { repo.entryCountry } returns MutableStateFlow(entryCountry)
        every { repo.exitCountry } returns MutableStateFlow(exitCountry)
        every { repo.ipv6Enabled } returns MutableStateFlow(ipv6)
        every { repo.lockdownMode } returns MutableStateFlow(lockdown)
        every { repo.allowLan } returns MutableStateFlow(allowLan)
        every { repo.dnsState } returns MutableStateFlow(dnsState)
        every { repo.customDnsServers } returns MutableStateFlow(customDns)
        every { repo.blockAds } returns MutableStateFlow(blockAds)
        every { repo.blockTrackers } returns MutableStateFlow(blockTrackers)
        every { repo.blockMalware } returns MutableStateFlow(blockMalware)
        every { repo.blockAdultContent } returns MutableStateFlow(blockAdult)
        every { repo.blockGambling } returns MutableStateFlow(blockGambling)
        every { repo.blockSocialMedia } returns MutableStateFlow(blockSocial)
        every { repo.maxRateBps } returns MutableStateFlow(maxRateBps)
        return repo
    }

    protected fun mockCatalog(relays: List<RelayInfo> = listOf(sampleRelay)): RelayCatalog {
        val catalog: RelayCatalog = mockk()
        every { catalog.relaysForDial() } returns relays.map { it.toSummary() }
        every { catalog.list() } returns relays.map { it.toSummary() }
        return catalog
    }

    /**
     * The exit choice is the Rust rule behind the JNI (`warren-jni/src/exit_pin.rs`, tested there);
     * the builder only has to dial what it names and fall back when it names nothing, so the tests
     * script the answer and record the question.
     */
    protected class ScriptedExitPins(
        private val resolveAnswer: String? = null,
        private val failoverAnswer: String? = null,
        // What the failover names when asked with no pin, the widening of a
        // withdrawn pinned location; null answers as the pinned one does.
        private val unpinnedFailoverAnswer: String? = null,
        private val resolveFails: Boolean = false,
        private val automaticFails: Boolean = false,
        // What the return asks for names only a candidate; null answers as resolve does.
        private val returnAnswer: String? = null,
    ) : ExitPinResolver {
        var resolveAsked: Pair<ExitPin, List<WarrenRelaySummary>>? = null
        var automaticAsked: Pair<String?, List<WarrenRelaySummary>>? = null
        var failoverAsked: List<Any?>? = null

        override fun resolve(pin: ExitPin, relays: List<WarrenRelaySummary>): ExitChoice {
            resolveAsked = pin to relays
            if (resolveFails) return ExitChoice.ResolverFailed
            return choose(relays, resolveAnswer)
        }

        /**
         * The unpinned rule as Rust runs it: the preferred country when it has an active exit, and
         * the heaviest exit anywhere when it does not.
         */
        override fun automatic(exitCountry: String?, relays: List<WarrenRelaySummary>): ExitChoice {
            automaticAsked = exitCountry to relays
            if (automaticFails) return ExitChoice.ResolverFailed
            val active = relays.filter { it.active }
            val preferred = exitCountry?.let { c ->
                active.filter { it.country.equals(c, ignoreCase = true) }
            }
            val scope = preferred?.takeIf { it.isNotEmpty() } ?: active
            // The shared rule: heaviest first, ties broken by the smallest exit id.
            return scope
                .minWithOrNull(
                    compareByDescending<WarrenRelaySummary> { it.weight }.thenBy { it.exitId },
                )
                ?.let(ExitChoice::Picked) ?: ExitChoice.NoneInScope
        }

        var returnAsked: Pair<ExitPin, List<WarrenRelaySummary>>? = null

        override fun resolveForReturn(pin: ExitPin, relays: List<WarrenRelaySummary>): ExitChoice {
            returnAsked = pin to relays
            return choose(relays, returnAnswer ?: resolveAnswer)
        }

        override fun failover(
            pin: ExitPin,
            exitCountry: String?,
            relays: List<WarrenRelaySummary>,
            failedExitPubkeyHex: String,
        ): ExitChoice {
            failoverAsked = listOf(pin, exitCountry, relays, failedExitPubkeyHex)
            if (pin == ExitPin.Automatic && unpinnedFailoverAnswer != null) {
                return choose(relays, unpinnedFailoverAnswer)
            }
            return choose(relays, failoverAnswer)
        }

        private fun choose(relays: List<WarrenRelaySummary>, exitId: String?): ExitChoice =
            relays.firstOrNull { it.exitId == exitId }?.let(ExitChoice::Picked)
                ?: ExitChoice.NoneInScope
    }

    // Construct the builder with a stub multi-hop directory fetch so the unit
    // tests never touch the native WarrenJni (which would fail to load its lib
    // in the JVM). The stub is non-empty so build() does not short-circuit.
    protected fun cfgBuilder(
        repo: WarrenLocalSettingsRepository,
        catalog: RelayCatalog,
        productFlags: WarrenProductFlags = WarrenProductFlags(isBeta = false),
        exitPins: ExitPinResolver = ScriptedExitPins(),
    ) = WarrenTunnelConfigBuilder(repo, productFlags, catalog, exitPins) { stubDirectory }

    protected val stubDirectory = "stub-multihop-directory"

    // Failover: the drop retry moves the dropped session to another exit the
    // pin admits, resolved from the catalogue snapshot already in memory, and
    // redials the same exit when nothing else fits the pin.

    protected val secondGermanRelay =
        sampleRelay.copy(
            exitId = "11111111111111111111111111111111",
            exitPubkeyHex = "1111111111111111111111111111111111111111111111111111111111111111",
            endpoint = "warren-exit-de-2.warren.brown:443",
            city = "Berlin",
            weight = 50,
        )

    protected val frenchRelay =
        sampleRelay.copy(
            exitId = "22222222222222222222222222222222",
            exitPubkeyHex = "2222222222222222222222222222222222222222222222222222222222222222",
            endpoint = "warren-exit-fr.warren.brown:443",
            country = "FR",
            city = "Paris",
            weight = 80,
        )

    /** The session that dropped, as the adapter dialled it. */
    protected val previous =
        WarrenTunnelConfig(
            exitPubkeyHex = sampleRelay.exitPubkeyHex,
            exitEndpoint = sampleRelay.endpoint,
            exitId = sampleRelay.exitId,
            walletPubkeyHex = pubkey.value,
            entryHop = WarrenTunnelConfig.EntryHop(),
            multihopDirectoryRaw = "the-directory-the-session-was-dialled-with",
            daita =
                WarrenTunnelConfig.DaitaSpec(paddingMachine = "tamaraw", normalizePackets = true),
        )

    protected fun relaysJson(relays: List<RelayInfo>): String =
        relays.joinToString(prefix = "[", postfix = "]") {
            """{"exit_id":"${it.exitId}","exit_pubkey_hex":"${it.exitPubkeyHex}",""" +
                """"endpoint":"${it.endpoint}","country":"${it.country}","city":"${it.city}",""" +
                """"active":${it.active},"weight":${it.weight}}"""
        }
}
