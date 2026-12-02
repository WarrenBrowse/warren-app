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
import java.util.concurrent.atomic.AtomicInteger
import kotlin.time.Duration.Companion.hours
import kotlin.time.TestTimeSource
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class WarrenTunnelConfigBuilderTest {

    private val pubkey = WalletAddress("wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB")

    private val sampleRelay = RelayInfo(
        exitId = "2921abad869e94064b56cf48c8da3631",
        exitPubkeyHex = "2921abad869e94064b56cf48c8da3631",
        endpoint = "warren-exit-1.warren.brown:443",
        country = "DE",
        city = "Falkenstein",
        active = true,
        weight = 100,
    )

    private fun mockRepo(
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
        every { repo.exitPin } returns MutableStateFlow(
            exitPin
                ?: selectedExitId?.let { ExitPin.Exit(it) }
                ?: ExitPin.Automatic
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

    private fun mockCatalog(relays: List<RelayInfo> = listOf(sampleRelay)): RelayCatalog {
        val catalog: RelayCatalog = mockk()
        every { catalog.relaysForDial() } returns relays.map { it.toSummary() }
        every { catalog.list() } returns relays.map { it.toSummary() }
        return catalog
    }

    /**
     * The exit choice is the Rust rule behind the JNI (`warren-jni/src/exit_pin.rs`,
     * tested there); the builder only has to dial what it names and fall back when
     * it names nothing, so the tests script the answer and record the question.
     */
    private class ScriptedExitPins(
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
         * The unpinned rule as Rust runs it: the preferred country when it has
         * an active exit, and the heaviest exit anywhere when it does not.
         */
        override fun automatic(exitCountry: String?, relays: List<WarrenRelaySummary>): ExitChoice {
            automaticAsked = exitCountry to relays
            if (automaticFails) return ExitChoice.ResolverFailed
            val active = relays.filter { it.active }
            val preferred =
                exitCountry?.let { c -> active.filter { it.country.equals(c, ignoreCase = true) } }
            val scope = preferred?.takeIf { it.isNotEmpty() } ?: active
            // The shared rule: heaviest first, ties broken by the smallest exit id.
            return scope
                .minWithOrNull(
                    compareByDescending<WarrenRelaySummary> { it.weight }.thenBy { it.exitId }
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
    private fun cfgBuilder(
        repo: WarrenLocalSettingsRepository,
        catalog: RelayCatalog,
        productFlags: WarrenProductFlags = WarrenProductFlags(isBeta = false),
        exitPins: ExitPinResolver = ScriptedExitPins(),
    ) = WarrenTunnelConfigBuilder(repo, productFlags, catalog, exitPins) { stubDirectory }

    private val stubDirectory = "stub-multihop-directory"

    @Test
    fun `default config requests multi-hop (empty entry hop) and no daita`() {
        val builder = cfgBuilder(mockRepo(), mockCatalog())
        val config = builder.build(pubkey)!!

        // Default topology is 2-hop: an empty entry_hop flips warren-jni to
        // auto-select a DISTINCT entry relay, and multihopTwoHop stays true.
        assertNotNull(config.entryHop)
        assertNull(config.entryHop?.relayPubkeyHex)
        assertTrue(config.multihopTwoHop)
        assertNull(config.daita)
        assertFalse(config.natPmpEnabled)
        assertEquals(pubkey.value, config.walletPubkeyHex)
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
    }

    @Test
    fun `multi-hop off requests a single-hop circuit but still rides the multi-hop wire`() {
        val builder = cfgBuilder(mockRepo(multiHop = false), mockCatalog())
        val config = builder.build(pubkey)!!

        // Single-hop: warren-jni collapses the circuit onto the exit node.
        assertFalse(config.multihopTwoHop)
        // The tunnel still rides the multi-hop wire (the fleet speaks only
        // that), so entry_hop and the prefetched directory are still sent.
        assertNotNull(config.entryHop)
        assertNull(config.entryHop?.relayPubkeyHex)
        assertEquals(stubDirectory, config.multihopDirectoryRaw)
    }

    @Test
    fun `daita on injects a Tamaraw spec`() {
        val builder = cfgBuilder(mockRepo(daita = true), mockCatalog())
        val config = builder.build(pubkey)!!

        assertNotNull(config.daita)
        assertEquals("tamaraw", config.daita?.paddingMachine)
        assertTrue(config.daita?.normalizePackets == true)
    }

    @Test
    fun `builder always injects an empty entry hop to trigger multi-hop`() {
        // The fleet runs --multihop-only, so warren-jni routes through
        // run_multi_hop_session: a present-but-empty entry_hop is what flips it
        // to multi-hop (auto entry selection). It must never carry a pinned
        // entry pubkey from the builder (auto-select stays the contract).
        val builder = cfgBuilder(mockRepo(multiHop = true), mockCatalog())
        val config = builder.build(pubkey)!!

        assertNotNull(config.entryHop)
        assertNull(config.entryHop?.relayPubkeyHex)
        assertNull(config.entryHop?.relayEndpoint)
    }

    @Test
    fun `nat pmp toggle flows through`() {
        val builder = cfgBuilder(mockRepo(natPmp = true), mockCatalog())
        val config = builder.build(pubkey)!!
        assertTrue(config.natPmpEnabled)
    }

    @Test
    fun `empty catalogue yields null config`() {
        val builder = cfgBuilder(mockRepo(), mockCatalog(emptyList()))
        assertNull(builder.build(pubkey))
    }

    @Test
    fun `the exit the resolver names for the pin is dialled`() {
        val otherRelay = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            endpoint = "warren-exit-2.warren.brown:443",
        )
        val exitPins = ScriptedExitPins(resolveAnswer = otherRelay.exitId)
        val builder = cfgBuilder(
            mockRepo(exitPin = ExitPin.Exit(otherRelay.exitId)),
            mockCatalog(listOf(sampleRelay, otherRelay)),
            exitPins = exitPins,
        )
        val config = builder.build(pubkey)!!
        assertEquals(otherRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertEquals(otherRelay.endpoint, config.exitEndpoint)
        assertEquals(otherRelay.exitId, config.exitId)
    }

    @Test
    fun `the resolver is asked with the pin and the snapshot the dial reads`() {
        val fr = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            country = "FR",
            city = "Paris",
        )
        val exitPins = ScriptedExitPins(resolveAnswer = fr.exitId)
        val builder = cfgBuilder(
            mockRepo(exitPin = ExitPin.City("FR", "Paris")),
            mockCatalog(listOf(sampleRelay, fr)),
            exitPins = exitPins,
        )
        val config = builder.build(pubkey)!!
        assertEquals(fr.exitPubkeyHex, config.exitPubkeyHex)
        assertEquals(
            ExitPin.City("FR", "Paris") to listOf(sampleRelay.toSummary(), fr.toSummary()),
            exitPins.resolveAsked,
        )
    }

    @Test
    fun `a pin the resolver cannot resolve falls back to the unpinned rule`() {
        // An inactive or unknown target, an empty scope: Rust answers nothing
        // and the unpinned arm of the same rule runs.
        val inactive = sampleRelay.copy(exitId = "deadbeefdeadbeefdeadbeefdeadbeef", active = false)
        val exitPins = ScriptedExitPins()
        val builder = cfgBuilder(
            mockRepo(exitPin = ExitPin.Exit(inactive.exitId)),
            mockCatalog(listOf(sampleRelay, inactive)),
            exitPins = exitPins,
        )
        val config = builder.build(pubkey)!!
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertEquals(sampleRelay.toSummary(), exitPins.automaticAsked?.second?.first())
    }

    @Test
    fun `an unpinned dial goes to the resolver, never to the first row of the catalogue`() {
        // The Kotlin chain this replaced took `relays.firstOrNull { active }`,
        // so the configuration most users run ignored the fleet's weights while
        // the daemon and iOS applied the shared pick to the same directory.
        val heaviest = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            endpoint = "warren-exit-2.warren.brown:443",
            weight = sampleRelay.weight + 100,
        )
        val exitPins = ScriptedExitPins()
        val config = cfgBuilder(
            mockRepo(),
            mockCatalog(listOf(sampleRelay, heaviest)),
            exitPins = exitPins,
        ).build(pubkey)!!
        assertEquals(heaviest.exitPubkeyHex, config.exitPubkeyHex)
        assertNull(exitPins.resolveAsked, "an automatic pin scopes nothing, so it is not resolved")
        assertEquals(listOf(sampleRelay.toSummary(), heaviest.toSummary()), exitPins.automaticAsked?.second)
    }

    @Test
    fun `the preferred exit country reaches the unpinned rule rather than a Kotlin filter`() {
        val fr = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            country = "FR",
            city = "Paris",
        )
        val exitPins = ScriptedExitPins()
        cfgBuilder(
            mockRepo(exitCountry = "FR"),
            mockCatalog(listOf(sampleRelay, fr)),
            exitPins = exitPins,
        ).build(pubkey)!!
        assertEquals("FR", exitPins.automaticAsked?.first)
    }

    @Test
    fun `a resolver that could not run refuses the dial instead of widening the scope`() {
        // A partial upgrade, an ABI-split APK carrying an older library: the
        // rule never ran, so a user who pinned a country for a jurisdictional
        // reason must not be silently moved to another one.
        val fr = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            country = "FR",
            city = "Paris",
        )
        assertNull(
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("FR")),
                mockCatalog(listOf(sampleRelay, fr)),
                exitPins = ScriptedExitPins(resolveFails = true),
            ).build(pubkey)
        )
        assertNull(
            cfgBuilder(
                mockRepo(),
                mockCatalog(listOf(sampleRelay, fr)),
                exitPins = ScriptedExitPins(automaticFails = true),
            ).build(pubkey)
        )
    }

    @Test
    fun `exit country selects a matching relay`() {
        val fr = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            endpoint = "warren-exit-fr.warren.brown:443",
            country = "FR",
        )
        val config = cfgBuilder(
            mockRepo(exitCountry = "FR"),
            mockCatalog(listOf(sampleRelay, fr)),
        ).build(pubkey)!!
        assertEquals(fr.exitPubkeyHex, config.exitPubkeyHex)
    }

    @Test
    fun `exit country falls back to any active exit when no relay matches`() {
        val config = cfgBuilder(
            mockRepo(exitCountry = "JP"),
            mockCatalog(listOf(sampleRelay)),
        ).build(pubkey)!!
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
    }

    @Test
    fun `entry country does not pin the entry hop (warren-jni auto-selects)`() {
        val fr = sampleRelay.copy(
            exitId = "ffffffffffffffffffffffffffffffff",
            exitPubkeyHex = "f".repeat(64),
            endpoint = "warren-exit-fr.warren.brown:443",
            country = "FR",
        )
        val config = cfgBuilder(
            mockRepo(multiHop = true, entryCountry = "FR"),
            mockCatalog(listOf(sampleRelay, fr)),
        ).build(pubkey)!!
        // Exit defaults to the shared pick (the DE sample: same weight as the
        // French row, smaller exit id); the entry hop is present
        // but unpinned (warren-jni picks a distinct entry from the directory).
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertNotNull(config.entryHop)
        assertNull(config.entryHop?.relayPubkeyHex)
    }

    @Test
    fun `nat-pmp parameters flow through to the config`() {
        val config = cfgBuilder(
            mockRepo(natPmp = true, natPmpProtocol = "tcp", natPmpExternalPort = 51820, natPmpLifetimeSecs = 21600),
            mockCatalog(),
        ).build(pubkey)!!
        assertTrue(config.natPmpEnabled)
        assertEquals("tcp", config.natPmpProtocol)
        assertEquals(51820, config.natPmpExternalPort)
        assertEquals(21600, config.natPmpLifetimeSecs)
    }

    @Test
    fun `nat-pmp defaults are udp auto-port one-hour`() {
        val config = cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!
        assertEquals("udp", config.natPmpProtocol)
        assertEquals(0, config.natPmpExternalPort)
        assertEquals(3600, config.natPmpLifetimeSecs)
    }

    @Test
    fun `ipv6 and lockdown default to the leak-safe values`() {
        val config = cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!
        assertFalse(config.enableIpv6)
        assertFalse(config.lockdownMode)
    }

    @Test
    fun `ipv6 and lockdown toggles flow through`() {
        val config = cfgBuilder(
            mockRepo(ipv6 = true, lockdown = true),
            mockCatalog(),
        ).build(pubkey)!!
        assertTrue(config.enableIpv6)
        assertTrue(config.lockdownMode)
    }

    @Test
    fun `allow lan defaults off and flows through when enabled`() {
        assertFalse(cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!.allowLan)
        val config = cfgBuilder(
            mockRepo(allowLan = true),
            mockCatalog(),
        ).build(pubkey)!!
        assertTrue(config.allowLan)
    }

    @Test
    fun `dns is null in default mode with no content blocking`() {
        val config = cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!
        assertNull(config.dns)
    }

    @Test
    fun `custom dns servers flow into the config`() {
        val config = cfgBuilder(
            mockRepo(
                dnsState = WarrenLocalSettingsRepository.DNS_STATE_CUSTOM,
                customDns = listOf("9.9.9.9", "149.112.112.112"),
            ),
            mockCatalog(),
        ).build(pubkey)!!
        assertNotNull(config.dns)
        assertEquals("custom", config.dns?.state)
        assertEquals(listOf("9.9.9.9", "149.112.112.112"), config.dns?.customServers)
    }

    @Test
    fun `content blocking flags produce a default-mode dns config`() {
        val config = cfgBuilder(
            mockRepo(blockAds = true, blockMalware = true),
            mockCatalog(),
        ).build(pubkey)!!
        assertNotNull(config.dns)
        assertEquals("default", config.dns?.state)
        assertTrue(config.dns?.blockAds == true)
        assertTrue(config.dns?.blockMalware == true)
        assertFalse(config.dns?.blockTrackers == true)
        assertTrue(config.dns?.customServers?.isEmpty() == true)
    }

    @Test
    fun `all flags on produces a fully-populated config`() {
        val builder = cfgBuilder(
            mockRepo(daita = true, natPmp = true, multiHop = true),
            mockCatalog(),
        )
        val config = builder.build(pubkey)!!

        assertNotNull(config.entryHop)
        assertNotNull(config.daita)
        assertTrue(config.natPmpEnabled)
        assertEquals(pubkey.value, config.walletPubkeyHex)
    }

    @Test
    fun `user bandwidth cap flows into the config in bits per second`() {
        val builder = cfgBuilder(mockRepo(maxRateBps = 20_000_000L), mockCatalog())
        val config = builder.build(pubkey)!!
        assertEquals(20_000_000L, config.maxRateBps)
    }

    @Test
    fun `beta builds never send the user bandwidth cap`() {
        // The beta cap is network-imposed and server-enforced: whatever
        // value is persisted locally must not reach the tunnel config.
        val builder = cfgBuilder(
            mockRepo(maxRateBps = 20_000_000L),
            mockCatalog(),
            productFlags = WarrenProductFlags(isBeta = true),
        )
        val config = builder.build(pubkey)!!
        assertEquals(0L, config.maxRateBps)
    }

    // Failover: the drop retry moves the dropped session to another exit the
    // pin admits, resolved from the catalogue snapshot already in memory, and
    // redials the same exit when nothing else fits the pin.

    private val secondGermanRelay = sampleRelay.copy(
        exitId = "11111111111111111111111111111111",
        exitPubkeyHex = "1111111111111111111111111111111111111111111111111111111111111111",
        endpoint = "warren-exit-de-2.warren.brown:443",
        city = "Berlin",
        weight = 50,
    )

    private val frenchRelay = sampleRelay.copy(
        exitId = "22222222222222222222222222222222",
        exitPubkeyHex = "2222222222222222222222222222222222222222222222222222222222222222",
        endpoint = "warren-exit-fr.warren.brown:443",
        country = "FR",
        city = "Paris",
        weight = 80,
    )

    /** The session that dropped, as the adapter dialled it. */
    private val previous =
        WarrenTunnelConfig(
            exitPubkeyHex = sampleRelay.exitPubkeyHex,
            exitEndpoint = sampleRelay.endpoint,
            exitId = sampleRelay.exitId,
            walletPubkeyHex = pubkey.value,
            entryHop = WarrenTunnelConfig.EntryHop(),
            multihopDirectoryRaw = "the-directory-the-session-was-dialled-with",
            daita = WarrenTunnelConfig.DaitaSpec(paddingMachine = "tamaraw", normalizePackets = true),
        )

    @Test
    fun `a failover dials the alternative the resolver names`() {
        val exitPins = ScriptedExitPins(failoverAnswer = secondGermanRelay.exitId)
        val builder =
            cfgBuilder(
                mockRepo(exitCountry = "DE"),
                mockCatalog(listOf(sampleRelay, secondGermanRelay, frenchRelay)),
                exitPins = exitPins,
            )
        val config = builder.buildFailover(previous)!!
        assertEquals(secondGermanRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertEquals(secondGermanRelay.endpoint, config.exitEndpoint)
        assertEquals(secondGermanRelay.exitId, config.exitId)
        assertEquals(
            listOf(
                ExitPin.Automatic,
                "DE",
                listOf(sampleRelay, secondGermanRelay, frenchRelay).map { it.toSummary() },
                previous.exitPubkeyHex,
            ),
            exitPins.failoverAsked,
            "the pin, the preferred country, the snapshot and the failed key reach the rule",
        )
    }

    @Test
    fun `no failover when the resolver names no alternative`() {
        val builder =
            cfgBuilder(
                mockRepo(selectedExitId = sampleRelay.exitId),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
            )
        assertNull(builder.buildFailover(previous))
    }

    @Test
    fun `a failover keeps everything else the session was dialled with`() {
        // The directory travels with the session: run_multi_hop_session
        // verifies its signature and expiry at dial, so a stale one fails the
        // dial the way the same-config redial does, and a refetch would only
        // stall the retry behind the blackhole.
        val builder =
            cfgBuilder(
                mockRepo(),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                exitPins = ScriptedExitPins(failoverAnswer = frenchRelay.exitId),
            )
        val config = builder.buildFailover(previous)!!
        assertEquals(previous.multihopDirectoryRaw, config.multihopDirectoryRaw)
        assertEquals(previous.daita, config.daita)
        assertEquals(previous.walletPubkeyHex, config.walletPubkeyHex)
    }

    @Test
    fun `a failover is resolved from the snapshot in memory and fetches nothing`() {
        // The drop retry runs behind the kill-switch blackhole, where no
        // unprotected socket leaves the device: a fetch there can only wait
        // out the transport's timeout before the redial starts. So the
        // failover reads the snapshot however old it is, the way the desktop
        // assemble_failover_for_attempt picks from the daemon's own list.
        val clock = TestTimeSource()
        val relayFetches = AtomicInteger()
        val catalog =
            RelayCatalog(timeSource = clock) {
                relayFetches.incrementAndGet()
                relaysJson(listOf(sampleRelay, frenchRelay))
            }
        runBlocking { catalog.refresh() }
        clock += 2.hours
        val directoryFetches = AtomicInteger()
        val exitPins = ScriptedExitPins(failoverAnswer = frenchRelay.exitId)
        val builder =
            WarrenTunnelConfigBuilder(
                mockRepo(),
                WarrenProductFlags(isBeta = false),
                catalog,
                exitPins,
            ) {
                directoryFetches.incrementAndGet()
                stubDirectory
            }

        val config = builder.buildFailover(previous)

        assertEquals(frenchRelay.exitPubkeyHex, config?.exitPubkeyHex)
        assertEquals(1, relayFetches.get(), "the stale snapshot is used, never refetched")
        assertEquals(0, directoryFetches.get(), "the directory is the session's own")
        assertEquals(
            listOf(sampleRelay, frenchRelay).map { it.toSummary() },
            exitPins.failoverAsked?.get(2),
            "the rule sees the snapshot as it was fetched two hours ago",
        )
    }

    private fun relaysJson(relays: List<RelayInfo>): String =
        relays.joinToString(prefix = "[", postfix = "]") {
            """{"exit_id":"${it.exitId}","exit_pubkey_hex":"${it.exitPubkeyHex}",""" +
                """"endpoint":"${it.endpoint}","country":"${it.country}","city":"${it.city}",""" +
                """"active":${it.active},"weight":${it.weight}}"""
        }

    @Test
    fun `an exit is withdrawn when the catalogue held no longer lets it be dialled`() {
        val asked = mutableListOf<String>()
        val builder =
            WarrenTunnelConfigBuilder(
                mockRepo(),
                WarrenProductFlags(isBeta = false),
                mockCatalog(),
                ScriptedExitPins(),
                { relays, exit ->
                    asked += relays
                    exit != sampleRelay.exitPubkeyHex
                },
            ) { stubDirectory }

        assertTrue(builder.exitWithdrawn(sampleRelay.exitPubkeyHex))
        assertFalse(builder.exitWithdrawn("ef".repeat(32)))
        assertEquals(JniExitPinResolver.encodeRelays(listOf(sampleRelay.toSummary())), asked[0])
    }

    @Test
    fun `an empty catalogue withdraws nothing`() {
        val builder =
            WarrenTunnelConfigBuilder(
                mockRepo(),
                WarrenProductFlags(isBeta = false),
                mockCatalog(emptyList()),
                ScriptedExitPins(),
                { _, _ -> error("nothing to judge") },
            ) { stubDirectory }

        assertFalse(builder.exitWithdrawn(sampleRelay.exitPubkeyHex))
    }

    @Test
    fun `a pinned location the list withdraws yields to an exit elsewhere on failover`() {
        // Germany's exits are drained: the pin resolves to nothing, and the
        // failover inside it names nothing either.
        val exitPins = ScriptedExitPins(unpinnedFailoverAnswer = frenchRelay.exitId)
        val builder =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(sampleRelay.copy(active = false), frenchRelay)),
                exitPins = exitPins,
            )

        assertEquals(frenchRelay.exitPubkeyHex, builder.buildFailover(previous)?.exitPubkeyHex)
    }

    @Test
    fun `a pinned location with an exit to dial never yields`() {
        // Only the exit that dropped is gone: a drop is not a withdrawal.
        val exitPins =
            ScriptedExitPins(
                resolveAnswer = sampleRelay.exitId,
                unpinnedFailoverAnswer = frenchRelay.exitId,
            )
        val builder =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                exitPins = exitPins,
            )

        assertNull(builder.buildFailover(previous))
    }

    @Test
    fun `a session outside the pinned location names the pin it left`() {
        val builder =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
            )

        assertEquals(
            JniExitPinResolver.encodePin(ExitPin.Country("DE")),
            builder.offPinKey(on(frenchRelay)),
        )
        assertNull(builder.offPinKey(on(sampleRelay)), "on the pin")
        val unpinned = cfgBuilder(mockRepo(), mockCatalog(listOf(sampleRelay, frenchRelay)))
        assertNull(unpinned.offPinKey(on(frenchRelay)), "nothing pinned")
    }

    /** The session dialled on [relay], with the location the builder records. */
    private fun on(relay: RelayInfo): WarrenTunnelConfig =
        previous.copy(
            exitPubkeyHex = relay.exitPubkeyHex,
            exitId = relay.exitId,
            exitLocationCountry = relay.country,
            exitLocationCity = relay.city,
        )

    /**
     * An exit the catalogue no longer carries is still where it was: its place is read from the
     * config, so a session on the pinned country is never announced as moved off it.
     */
    @Test
    fun `a session on an exit the catalogue dropped is placed by its own config`() {
        val builder =
            cfgBuilder(mockRepo(exitPin = ExitPin.Country("DE")), mockCatalog(listOf(frenchRelay)))

        assertNull(builder.offPinKey(on(sampleRelay)), "a German exit, on the pin")
        assertEquals(
            JniExitPinResolver.encodePin(ExitPin.Country("DE")),
            builder.offPinKey(on(frenchRelay.copy(exitPubkeyHex = "33".repeat(32)))),
        )
        assertNull(
            builder.offPinKey(previous.copy(exitPubkeyHex = "44".repeat(32))),
            "no location to tell: nothing is announced",
        )
    }

    @Test
    fun `a dial records where its exit is`() {
        val config = cfgBuilder(mockRepo(), mockCatalog(listOf(frenchRelay))).build(pubkey)!!

        assertEquals("FR", config.exitLocationCountry)
        assertEquals("Paris", config.exitLocationCity)
        assertEquals(
            JniExitPinResolver.encodeRelays(listOf(frenchRelay.toSummary())),
            config.relayList,
            "the entry is judged against the catalogue the exit was chosen from",
        )
        val failover =
            cfgBuilder(
                    mockRepo(),
                    mockCatalog(listOf(sampleRelay, frenchRelay)),
                    exitPins = ScriptedExitPins(failoverAnswer = frenchRelay.exitId),
                )
                .buildFailover(on(sampleRelay))!!
        assertEquals("FR", failover.exitLocationCountry)
    }

    /**
     * Process start, nothing in memory, a pinned country whose only exit the signed list
     * withdraws: the fresh connect widens to an exit elsewhere (the pin's own rule answers
     * nothing, the unpinned rule runs), and the session it dials is named as off the pin, which
     * is what raises the notice once it connects.
     */
    @Test
    fun `a fresh connect to a pin the list withdraws dials elsewhere and is named off the pin`() {
        val repo = mockRepo(exitPin = ExitPin.Country("DE"))
        val catalog = mockCatalog(listOf(sampleRelay.copy(active = false), frenchRelay))
        val exitPins = ScriptedExitPins()
        val builder = cfgBuilder(repo, catalog, exitPins = exitPins)

        val config = builder.build(pubkey)!!

        assertEquals(frenchRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertEquals(ExitPin.Country("DE"), exitPins.resolveAsked?.first, "the pin was asked first")
        assertEquals(
            JniExitPinResolver.encodePin(ExitPin.Country("DE")),
            builder.offPinKey(config),
        )
    }

    /**
     * On two hops a pinned entry country is part of the pin, as on the desktop: while the list
     * shows no entry there to go back to, the pin does not serve, whatever its exit country shows.
     */
    @Test
    fun `a pinned entry country with no entry to go back to keeps the pin unservable`() {
        val asked = mutableListOf<Pair<String, String>>()
        var entryServes = false
        val builder =
            WarrenTunnelConfigBuilder(
                mockRepo(exitPin = ExitPin.Country("DE"), entryCountry = "SE"),
                WarrenProductFlags(isBeta = false),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                ScriptedExitPins(resolveAnswer = sampleRelay.exitId),
                { _, _ -> true },
                { country, exit, _ ->
                    asked += country to exit
                    entryServes
                },
            ) { stubDirectory }

        assertFalse(builder.pinServable())
        entryServes = true
        assertTrue(builder.pinServable())
        // The entry is judged in front of the exit the return goes to.
        assertEquals(List(2) { "SE" to sampleRelay.exitPubkeyHex }, asked)
        val oneHop =
            WarrenTunnelConfigBuilder(
                mockRepo(exitPin = ExitPin.Country("DE"), entryCountry = "SE", multiHop = false),
                WarrenProductFlags(isBeta = false),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                ScriptedExitPins(resolveAnswer = sampleRelay.exitId),
                { _, _ -> true },
                { _, _, _ -> error("one hop has no entry country to judge") },
            ) { stubDirectory }
        assertTrue(oneHop.pinServable())
    }

    /** Only a candidate draws the session back: an exit the list can say nothing of does not. */
    @Test
    fun `the return to the pin asks for a candidate rather than a dialable exit`() {
        val exitPins =
            ScriptedExitPins(resolveAnswer = sampleRelay.exitId, returnAnswer = "not-a-candidate")
        val builder =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                exitPins = exitPins,
            )

        assertFalse(builder.pinServable())
        assertEquals(ExitPin.Country("DE"), exitPins.returnAsked?.first)
    }

    @Test
    fun `the pin serves again once the list lets the dial pick an exit in it`() {
        val withdrawn =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(frenchRelay)),
            )
        val back =
            cfgBuilder(
                mockRepo(exitPin = ExitPin.Country("DE")),
                mockCatalog(listOf(sampleRelay, frenchRelay)),
                exitPins = ScriptedExitPins(resolveAnswer = sampleRelay.exitId),
            )

        assertFalse(withdrawn.pinServable())
        assertTrue(back.pinServable())
    }
}
