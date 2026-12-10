package com.warrenbrowse.vpn.app.connect

import com.warrenbrowse.vpn.lib.model.AccountBan
import com.warrenbrowse.vpn.lib.model.AccountStanding
import com.warrenbrowse.vpn.lib.repository.AccountRequestFailure
import com.warrenbrowse.vpn.lib.repository.NEVER_ACTIVATED_EXPIRY_UNIX_SECS
import com.warrenbrowse.vpn.lib.repository.WarrenSubscriptionOutcome
import com.warrenbrowse.vpn.lib.repository.WarrenVoucherOutcome
import kotlin.test.assertEquals
import org.junit.jupiter.api.Test

class WarrenVoucherJsonTest {

    @Test
    fun `a redeemed voucher carries the new expiry`() {
        assertEquals(
            WarrenVoucherOutcome.Success(1_800_000_000),
            parseVoucherJson("""{"ok":true,"expires_at":1800000000}"""),
        )
    }

    @Test
    fun `a ban refusal is its own outcome with the lapse when known`() {
        val outcome =
            parseVoucherJson(
                """{"ok":false,"error":"banned",""" +
                    """"ban":{"reason":"port_forwarding_abuse","lapses_at_unix_secs":1821536000}}""",
            )

        assertEquals(
            WarrenVoucherOutcome.Banned(
                AccountBan(portForwarding = true, lapsesAtUnixSecs = 1_821_536_000, inForce = true),
            ),
            outcome,
        )
    }

    @Test
    fun `a ban refusal without a lapse is a ban with no known end`() {
        val outcome =
            parseVoucherJson(
                """{"ok":false,"error":"banned","ban":{"reason":"other","lapses_at_unix_secs":null}}""",
            )

        assertEquals(
            WarrenVoucherOutcome.Banned(
                AccountBan(portForwarding = false, lapsesAtUnixSecs = null, inForce = true),
            ),
            outcome,
        )
    }

    @Test
    fun `a verdict on the voucher itself is its own outcome`() {
        assertEquals(
            WarrenVoucherOutcome.Rejected,
            parseVoucherJson("""{"ok":false,"error":"voucher rejected"}"""),
        )
    }

    @Test
    fun `a pulled voucher comes back as itself`() {
        assertEquals(
            PurchasePull.Pulled("QWRT-YPLK-JHGF-DSAZ"),
            parsePullJson("""{"ok":true,"voucher":"QWRT-YPLK-JHGF-DSAZ"}"""),
        )
    }

    @Test
    fun `a purchase the payment has not settled has nothing to pull yet`() {
        assertEquals(
            PurchasePull.NotReady,
            parsePullJson("""{"ok":false,"error":"purchase pending"}"""),
        )
    }

    @Test
    fun `a failed or malformed pull is a failure, never a voucher`() {
        assertEquals(
            PurchasePull.Failed,
            parsePullJson("""{"ok":false,"error":"not a purchase"}"""),
        )
        assertEquals(PurchasePull.Failed, parsePullJson("""{"ok":true,"voucher":""}"""))
        assertEquals(PurchasePull.Failed, parsePullJson("not json"))
    }

    @Test
    fun `any other refusal is a failure that carries no server text`() {
        assertEquals(
            WarrenVoucherOutcome.Failure(AccountRequestFailure.Refused),
            parseVoucherJson(
                """{"ok":false,"error":"register failed: server returned status 409"}""",
            ),
        )
    }

    @Test
    fun `a fetched subscription carries its expiry, no subscription reads as never activated`() {
        assertEquals(
            listOf(
                WarrenSubscriptionOutcome.Success(1_900_000_000),
                WarrenSubscriptionOutcome.Success(NEVER_ACTIVATED_EXPIRY_UNIX_SECS),
            ),
            listOf(
                parseSubscriptionJson("""{"ok":true,"expires_at":1900000000}"""),
                parseSubscriptionJson("""{"ok":false,"status":404,"error":"not found"}"""),
            ),
        )
    }

    @Test
    fun `a failed subscription fetch is typed and carries no server text`() {
        assertEquals(
            listOf(
                WarrenSubscriptionOutcome.Failure(AccountRequestFailure.Refused),
                WarrenSubscriptionOutcome.Failure(AccountRequestFailure.MalformedResponse),
                WarrenSubscriptionOutcome.Failure(AccountRequestFailure.MalformedResponse),
            ),
            listOf(
                parseSubscriptionJson("""{"ok":false,"status":502,"error":"bad gateway"}"""),
                parseSubscriptionJson("""{"ok":true}"""),
                parseSubscriptionJson("not json"),
            ),
        )
    }

    @Test
    fun `an answer that is not the redeem envelope is a malformed response`() {
        assertEquals(
            listOf(
                WarrenVoucherOutcome.Failure(AccountRequestFailure.MalformedResponse),
                WarrenVoucherOutcome.Failure(AccountRequestFailure.MalformedResponse),
            ),
            listOf(parseVoucherJson("not json"), parseVoucherJson("""{"ok":true}""")),
        )
    }

    @Test
    fun `a ban refusal shows before any standing answer`() {
        val ban = AccountBan(portForwarding = true, lapsesAtUnixSecs = null, inForce = true)

        assertEquals(AccountStanding(emptyList(), 0, 0, ban), withRefusalBan(null, ban))
    }

    @Test
    fun `a ban refusal leaves the ban the standing answered, which knows its lapse`() {
        val known =
            AccountBan(portForwarding = true, lapsesAtUnixSecs = 1_821_536_000, inForce = true)
        val standing = AccountStanding(emptyList(), 3, 90, known)

        val merged =
            withRefusalBan(
                standing,
                AccountBan(portForwarding = true, lapsesAtUnixSecs = null, inForce = true),
            )

        assertEquals(standing, merged)
    }
}
