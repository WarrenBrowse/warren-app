package com.warrenbrowse.vpn.app.connect

import com.warrenbrowse.vpn.lib.repository.ExitPin
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import java.util.concurrent.atomic.AtomicInteger
import kotlin.time.Duration.Companion.hours
import kotlin.time.TestTimeSource
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

class WarrenTunnelConfigBuilderTest : WarrenTunnelConfigBuilderFixtures() {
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
        val otherRelay =
            sampleRelay.copy(
                exitId = "ffffffffffffffffffffffffffffffff",
                exitPubkeyHex = "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
                endpoint = "warren-exit-2.warren.brown:443",
            )
        val exitPins = ScriptedExitPins(resolveAnswer = otherRelay.exitId)
        val builder =
            cfgBuilder(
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
        val fr =
            sampleRelay.copy(
                exitId = "ffffffffffffffffffffffffffffffff",
                exitPubkeyHex = "f".repeat(64),
                country = "FR",
                city = "Paris",
            )
        val exitPins = ScriptedExitPins(resolveAnswer = fr.exitId)
        val builder =
            cfgBuilder(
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
        val builder =
            cfgBuilder(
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
        val heaviest =
            sampleRelay.copy(
                exitId = "ffffffffffffffffffffffffffffffff",
                exitPubkeyHex = "f".repeat(64),
                endpoint = "warren-exit-2.warren.brown:443",
                weight = sampleRelay.weight + 100,
            )
        val exitPins = ScriptedExitPins()
        val config =
            cfgBuilder(
                    mockRepo(),
                    mockCatalog(listOf(sampleRelay, heaviest)),
                    exitPins = exitPins,
                )
                .build(pubkey)!!
        assertEquals(heaviest.exitPubkeyHex, config.exitPubkeyHex)
        assertNull(exitPins.resolveAsked, "an automatic pin scopes nothing, so it is not resolved")
        assertEquals(
            listOf(sampleRelay.toSummary(), heaviest.toSummary()),
            exitPins.automaticAsked?.second,
        )
    }

    @Test
    fun `the preferred exit country reaches the unpinned rule rather than a Kotlin filter`() {
        val fr =
            sampleRelay.copy(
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
            )
            .build(pubkey)!!
        assertEquals("FR", exitPins.automaticAsked?.first)
    }

    @Test
    fun `a resolver that could not run refuses the dial instead of widening the scope`() {
        // A partial upgrade, an ABI-split APK carrying an older library: the
        // rule never ran, so a user who pinned a country for a jurisdictional
        // reason must not be silently moved to another one.
        val fr =
            sampleRelay.copy(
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
                )
                .build(pubkey),
        )
        assertNull(
            cfgBuilder(
                    mockRepo(),
                    mockCatalog(listOf(sampleRelay, fr)),
                    exitPins = ScriptedExitPins(automaticFails = true),
                )
                .build(pubkey),
        )
    }

    @Test
    fun `exit country selects a matching relay`() {
        val fr =
            sampleRelay.copy(
                exitId = "ffffffffffffffffffffffffffffffff",
                exitPubkeyHex = "f".repeat(64),
                endpoint = "warren-exit-fr.warren.brown:443",
                country = "FR",
            )
        val config =
            cfgBuilder(
                    mockRepo(exitCountry = "FR"),
                    mockCatalog(listOf(sampleRelay, fr)),
                )
                .build(pubkey)!!
        assertEquals(fr.exitPubkeyHex, config.exitPubkeyHex)
    }

    @Test
    fun `exit country falls back to any active exit when no relay matches`() {
        val config =
            cfgBuilder(
                    mockRepo(exitCountry = "JP"),
                    mockCatalog(listOf(sampleRelay)),
                )
                .build(pubkey)!!
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
    }

    @Test
    fun `entry country does not pin the entry hop (warren-jni auto-selects)`() {
        val fr =
            sampleRelay.copy(
                exitId = "ffffffffffffffffffffffffffffffff",
                exitPubkeyHex = "f".repeat(64),
                endpoint = "warren-exit-fr.warren.brown:443",
                country = "FR",
            )
        val config =
            cfgBuilder(
                    mockRepo(multiHop = true, entryCountry = "FR"),
                    mockCatalog(listOf(sampleRelay, fr)),
                )
                .build(pubkey)!!
        // Exit defaults to the shared pick (the DE sample: same weight as the
        // French row, smaller exit id); the entry hop is present
        // but unpinned (warren-jni picks a distinct entry from the directory).
        assertEquals(sampleRelay.exitPubkeyHex, config.exitPubkeyHex)
        assertNotNull(config.entryHop)
        assertNull(config.entryHop?.relayPubkeyHex)
    }

    @Test
    fun `nat-pmp parameters flow through to the config`() {
        val config =
            cfgBuilder(
                    mockRepo(
                        natPmp = true,
                        natPmpProtocol = "tcp",
                        natPmpExternalPort = 51820,
                        natPmpLifetimeSecs = 21600,
                    ),
                    mockCatalog(),
                )
                .build(pubkey)!!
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
        val config =
            cfgBuilder(
                    mockRepo(ipv6 = true, lockdown = true),
                    mockCatalog(),
                )
                .build(pubkey)!!
        assertTrue(config.enableIpv6)
        assertTrue(config.lockdownMode)
    }

    @Test
    fun `allow lan defaults off and flows through when enabled`() {
        assertFalse(cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!.allowLan)
        val config =
            cfgBuilder(
                    mockRepo(allowLan = true),
                    mockCatalog(),
                )
                .build(pubkey)!!
        assertTrue(config.allowLan)
    }

    @Test
    fun `dns is null in default mode with no content blocking`() {
        val config = cfgBuilder(mockRepo(), mockCatalog()).build(pubkey)!!
        assertNull(config.dns)
    }

    @Test
    fun `custom dns servers flow into the config`() {
        val config =
            cfgBuilder(
                    mockRepo(
                        dnsState = WarrenLocalSettingsRepository.DNS_STATE_CUSTOM,
                        customDns = listOf("9.9.9.9", "149.112.112.112"),
                    ),
                    mockCatalog(),
                )
                .build(pubkey)!!
        assertNotNull(config.dns)
        assertEquals("custom", config.dns?.state)
        assertEquals(listOf("9.9.9.9", "149.112.112.112"), config.dns?.customServers)
    }

    @Test
    fun `content blocking flags produce a default-mode dns config`() {
        val config =
            cfgBuilder(
                    mockRepo(blockAds = true, blockMalware = true),
                    mockCatalog(),
                )
                .build(pubkey)!!
        assertNotNull(config.dns)
        assertEquals("default", config.dns?.state)
        assertTrue(config.dns?.blockAds == true)
        assertTrue(config.dns?.blockMalware == true)
        assertFalse(config.dns?.blockTrackers == true)
        assertTrue(config.dns?.customServers?.isEmpty() == true)
    }

    @Test
    fun `all flags on produces a fully-populated config`() {
        val builder =
            cfgBuilder(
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
        val builder =
            cfgBuilder(
                mockRepo(maxRateBps = 20_000_000L),
                mockCatalog(),
                productFlags = WarrenProductFlags(isBeta = true),
            )
        val config = builder.build(pubkey)!!
        assertEquals(0L, config.maxRateBps)
    }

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
}
