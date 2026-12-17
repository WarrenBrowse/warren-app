package com.warrenbrowse.vpn.feature.applisting.impl

import android.content.res.Resources
import com.warrenbrowse.vpn.feature.applisting.api.AppListingTarget
import com.warrenbrowse.vpn.feature.applisting.api.ResolveAppListingUseCase
import com.warrenbrowse.vpn.lib.model.PackageName
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * The Play build, and any install a store made, is updated from the store listing only (Play's
 * Device and Network Abuse policy forbids an app Play distributes to send its users to download an
 * APK). A sideloaded beta or staging APK has no listing and opens its channel's download page.
 */
class ResolveAppListingUseCaseImpl(
    private val resources: Resources,
    private val packageName: PackageName,
    private val isPlayBuild: Boolean,
    private val installSourceProvider: InstallSourceProvider,
) : ResolveAppListingUseCase {
    override fun invoke(): AppListingTarget =
        if (isPlayBuild || installSourceProvider.isInstalledFromStore()) {
            AppListingTarget(
                listingUri = resources.getString(R.string.market_uri, packageName.value),
                errorMessage = resources.getString(R.string.uri_market_app_not_found),
                fallbackUri = resources.getString(R.string.play_web_listing_uri, packageName.value),
            )
        } else {
            AppListingTarget(
                listingUri = resources.getString(R.string.download_url),
                errorMessage = resources.getString(R.string.uri_browser_app_not_found),
            )
        }
}
