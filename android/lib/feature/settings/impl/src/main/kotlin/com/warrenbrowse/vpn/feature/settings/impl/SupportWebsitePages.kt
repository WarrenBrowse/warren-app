package com.warrenbrowse.vpn.feature.settings.impl

import com.warrenbrowse.vpn.lib.common.util.WebsitePage

/**
 * The website rows of the settings support block, in the desktop Support page order, as this build
 * may link them.
 */
internal fun supportWebsitePages(isPlayBuild: Boolean): List<WebsitePage> =
    listOf(
            WebsitePage.FAQ,
            WebsitePage.TERMS_OF_USE,
            WebsitePage.REFUND_POLICY,
            WebsitePage.PRIVACY_POLICY,
        )
        .filter { it.linkedOn(isPlayBuild) }
