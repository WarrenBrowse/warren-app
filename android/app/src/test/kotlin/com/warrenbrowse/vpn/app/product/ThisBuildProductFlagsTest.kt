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

    @Test
    fun `only the store flavor is the Play build`() {
        // The Play build sends updates to its store listing and links no website page that
        // leads to a purchase; the sideloaded beta and staging APKs keep their website links.
        val storeBuild = BuildConfig.FLAVOR == "prod"

        assertEquals(storeBuild, thisBuildProductFlags().isPlayBuild)
    }
}
