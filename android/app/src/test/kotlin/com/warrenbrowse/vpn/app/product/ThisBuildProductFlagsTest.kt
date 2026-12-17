package com.warrenbrowse.vpn.app.product

import com.warrenbrowse.vpn.BuildConfig
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/**
 * The prod flavor is the Google Play build, and Play's Payments policy forbids leading the user of
 * an app that sells a digital subscription to any other payment method. So the flags the app binds
 * for that flavor must close every purchase entry point; beta and staging, distributed outside the
 * store, keep theirs.
 *
 * `testAllUnitTests` runs the prod flavor only, which is the row this test exists for.
 */
class ThisBuildProductFlagsTest {

    @Test
    fun `the store flavor is compiled without a purchase entry point`() {
        val storeBuild = BuildConfig.FLAVOR == "prod"

        assertEquals(!storeBuild, thisBuildProductFlags().offersPurchase)
    }
}
