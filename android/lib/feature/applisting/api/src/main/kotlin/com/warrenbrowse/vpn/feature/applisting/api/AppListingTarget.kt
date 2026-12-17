package com.warrenbrowse.vpn.feature.applisting.api

/**
 * Where this install is updated from. [fallbackUri] is opened when no app answers [listingUri]: a
 * device with no store app still reaches the store listing in its browser.
 */
data class AppListingTarget(
    val listingUri: String,
    val errorMessage: String,
    val fallbackUri: String? = null,
)
