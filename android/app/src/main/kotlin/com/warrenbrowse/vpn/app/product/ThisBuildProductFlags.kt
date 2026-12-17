package com.warrenbrowse.vpn.app.product

import com.warrenbrowse.vpn.BuildConfig
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags

/**
 * The product flags this flavor was compiled with, bound once in the app DI for the lib modules.
 */
internal fun thisBuildProductFlags(): WarrenProductFlags =
    WarrenProductFlags(
        isBeta = BuildConfig.FLAVOR == "beta",
        offersPurchase = BuildConfig.OFFERS_PURCHASE,
        isPlayBuild = BuildConfig.PLAY_BUILD,
    )
