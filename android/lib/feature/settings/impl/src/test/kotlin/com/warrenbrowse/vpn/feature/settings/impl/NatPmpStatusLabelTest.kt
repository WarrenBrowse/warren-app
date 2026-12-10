package com.warrenbrowse.vpn.feature.settings.impl

import android.content.Context
import com.warrenbrowse.vpn.lib.ui.resource.R
import io.mockk.MockKAnswerScope
import io.mockk.every
import io.mockk.mockk
import kotlin.test.assertEquals
import kotlin.test.assertNull
import org.junit.jupiter.api.Test

// getString(int, vararg Any) delivers its format args as a single Array in
// invocation.args[1] (mockk does not flatten varargs); fall back to flattened
// args defensively.
private fun MockKAnswerScope<String, *>.fmtArgs(): List<Any?> =
    (invocation.args.getOrNull(1) as? Array<*>)?.toList() ?: invocation.args.drop(1)

class NatPmpStatusLabelTest {

    // Resolve the NAT-PMP status resources to their English templates so this
    // pure JSON-parsing test stays JVM-only while still asserting the composed
    // label per state.
    private val context: Context = mockk {
        every { getString(R.string.tunnel_natpmp_status_idle) } returns
            "Status: idle (no active mapping)"
        every { getString(R.string.tunnel_natpmp_status_waiting_tunnel) } returns
            "Status: waiting for an active tunnel connection to set up the port mappings."
        every { getString(R.string.tunnel_natpmp_status_requesting) } returns
            "Status: requesting a port…"
        every { getString(R.string.tunnel_natpmp_status_mapped) } returns "Status: mapped"
        every { getString(R.string.tunnel_natpmp_status_rate_limited) } returns
            "Status: rate-limited"
        every { getString(R.string.tunnel_natpmp_status_failed) } returns "Status: failed"
        every { getString(R.string.tunnel_natpmp_status_failed_port_in_use) } returns
            " - this public port is already in use on this exit. Switch exit or change the port."
        every { getString(eq(R.string.tunnel_natpmp_status_mapped_port), any()) } answers
            {
                " - external port ${fmtArgs()[0]}"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_mapped_lifetime), any()) } answers
            {
                " (lifetime ${fmtArgs()[0]}s)"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_rate_limited_retry), any()) } answers
            {
                " - retry in ${fmtArgs()[0]}s"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_failed_reason), any()) } answers
            {
                " - ${fmtArgs()[0]}"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_refused_no_entitlement), any()) } answers
            {
                "Status: port entitlement unavailable, retrying in ${fmtArgs()[0]}s"
            }
        every { getString(R.string.tunnel_natpmp_status_refused_clock_off) } returns
            "Status: the clock of this device is off, turn on automatic time"
        every { getString(eq(R.string.tunnel_natpmp_status_refused_clock_ahead), any()) } answers
            {
                "Status: the clock of this device is ${fmtArgs()[0]} s ahead, turn on automatic time"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_refused_clock_behind), any()) } answers
            {
                "Status: the clock of this device is ${fmtArgs()[0]} s behind, turn on automatic time"
            }
        every { getString(eq(R.string.tunnel_natpmp_status_refused_entitlement), any()) } answers
            {
                "Status: refused, retrying in ${fmtArgs()[0]}s"
            }
    }

    @Test
    fun `a refusal for want of an entitlement says so and when it is asked again`() {
        assertEquals(
            "Status: port entitlement unavailable, retrying in 30s",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"refused","refusal":"no_entitlement","retry_in_secs":30}""",
            ),
        )
    }

    // Forum topic 219: every mint was refused for a clock 91 s fast, and the
    // line said the entitlements were used up.
    @Test
    fun `a refusal for the device clock says how far ahead it is and what to do`() {
        assertEquals(
            "Status: the clock of this device is 91 s ahead, turn on automatic time",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json =
                    """{"state":"refused","refusal":"clock_skew","retry_in_secs":30,"clock_offset_secs":-91}""",
            ),
        )
    }

    @Test
    fun `a refusal for a device clock running behind says so`() {
        assertEquals(
            "Status: the clock of this device is 1200 s behind, turn on automatic time",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json =
                    """{"state":"refused","refusal":"clock_skew","retry_in_secs":30,"clock_offset_secs":1200}""",
            ),
        )
    }

    @Test
    fun `a refusal for the device clock without an offset still names the clock`() {
        assertEquals(
            "Status: the clock of this device is off, turn on automatic time",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"refused","refusal":"clock_skew","retry_in_secs":30}""",
            ),
        )
    }

    @Test
    fun `a refused entitlement says it was refused and when it is asked again`() {
        assertEquals(
            "Status: refused, retrying in 2s",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"refused","refusal":"entitlement_refused","retry_in_secs":2}""",
            ),
        )
    }

    @Test
    fun `idle and empty render the idle label`() {
        assertEquals(
            "Status: idle (no active mapping)",
            natPmpStatusLabel(context, tunnelConnected = true, json = """{"state":"idle"}"""),
        )
        assertEquals(
            "Status: idle (no active mapping)",
            natPmpStatusLabel(context, tunnelConnected = true, json = "{}"),
        )
    }

    @Test
    fun `with no tunnel the fallback names the cause instead of saying idle`() {
        // "idle" leaves the user unable to tell a broken feature from one that
        // is simply waiting for a tunnel; only a live tunnel can be idle.
        assertEquals(
            "Status: waiting for an active tunnel connection to set up the port mappings.",
            natPmpStatusLabel(context, tunnelConnected = false, json = """{"state":"idle"}"""),
        )
    }

    @Test
    fun `a live mapping status is rendered whatever the tunnel flag says`() {
        assertEquals(
            "Status: mapped - external port 51820",
            natPmpStatusLabel(
                context,
                tunnelConnected = false,
                json = """{"state":"mapped","external_port":51820}""",
            ),
        )
    }

    @Test
    fun `requesting renders progress`() {
        assertEquals(
            "Status: requesting a port…",
            natPmpStatusLabel(context, tunnelConnected = true, json = """{"state":"requesting"}"""),
        )
    }

    @Test
    fun `mapped renders port and lifetime`() {
        val json = """{"state":"mapped","external_port":51820,"lifetime_secs":3600}"""
        assertEquals(
            "Status: mapped - external port 51820 (lifetime 3600s)",
            natPmpStatusLabel(context, tunnelConnected = true, json = json),
        )
    }

    @Test
    fun `rate limited renders retry countdown`() {
        assertEquals(
            "Status: rate-limited - retry in 30s",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"rate_limited","retry_after_secs":30}""",
            ),
        )
    }

    @Test
    fun `failed renders the reason category`() {
        assertEquals(
            "Status: failed - Unreachable",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"failed","reason":"Unreachable"}""",
            ),
        )
    }

    @Test
    fun `failed with a port conflict renders a friendly actionable message`() {
        // A followed port taken by another client on a new exit must not
        // surface the raw enum name; show what happened and how to recover.
        assertEquals(
            "Status: failed - this public port is already in use on this exit. " +
                "Switch exit or change the port.",
            natPmpStatusLabel(
                context,
                tunnelConnected = true,
                json = """{"state":"failed","reason":"SuggestedPortInUse"}""",
            ),
        )
    }

    @Test
    fun `port conflict is detected only for a failed suggested-port-in-use status`() {
        assertEquals(
            true,
            natPmpIsPortConflict("""{"state":"failed","reason":"SuggestedPortInUse"}"""),
        )
        // A different failure is not a port conflict.
        assertEquals(false, natPmpIsPortConflict("""{"state":"failed","reason":"Unreachable"}"""))
        // A healthy mapping is not a conflict.
        assertEquals(false, natPmpIsPortConflict("""{"state":"mapped","external_port":51820}"""))
    }

    @Test
    fun `jsonField extracts strings and numbers and returns null when absent`() {
        val json = """{"state":"mapped","external_port":51820,"reason":"x"}"""
        assertEquals("mapped", jsonField(json, "state"))
        assertEquals("51820", jsonField(json, "external_port"))
        assertEquals("x", jsonField(json, "reason"))
        assertNull(jsonField(json, "missing"))
    }
}
