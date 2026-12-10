package com.warrenbrowse.vpn.app.connect

import com.warrenbrowse.vpn.app.service.WarrenTunnelConfig
import com.warrenbrowse.vpn.lib.repository.ExitPin
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The config builder's part in a pinned location the signed list withdraws: the exits it judges
 * withdrawn, the failover that widens past the pin, the pin a session runs outside of, and the
 * return to it.
 */
class WarrenTunnelConfigBuilderPinTest : WarrenTunnelConfigBuilderFixtures() {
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
            ) {
                stubDirectory
            }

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
            ) {
                stubDirectory
            }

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
     * Process start, nothing in memory, a pinned country whose only exit the signed list withdraws:
     * the fresh connect widens to an exit elsewhere (the pin's own rule answers nothing, the
     * unpinned rule runs), and the session it dials is named as off the pin, which is what raises
     * the notice once it connects.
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
            ) {
                stubDirectory
            }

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
            ) {
                stubDirectory
            }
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
