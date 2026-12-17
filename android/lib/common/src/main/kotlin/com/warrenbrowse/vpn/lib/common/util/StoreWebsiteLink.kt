package com.warrenbrowse.vpn.lib.common.util

import java.net.URI
import java.net.URISyntaxException

/**
 * This link as the Play build opens it: a link to the website carries `hide_nav`, which makes the
 * site paint no menu, install button, breadcrumb or footer. That chrome links the pricing page, and
 * Play's Payments policy forbids an in-app path to a purchase outside Play Billing. Any other link,
 * and every link on another build, is returned as written. The rule is shared with the App Store
 * build in `fixtures/client-rules/store_website_links.json`.
 */
fun String.appendHideNavOnPlayBuild(isPlayBuild: Boolean): String {
    val base = substringBefore('#')
    val query = base.substringAfter('?', missingDelimiterValue = "")
    val marked = query.split('&').any { it == HIDE_NAV || it.startsWith("$HIDE_NAV=") }
    if (!isPlayBuild || marked || !isWebsiteLink(this)) return this
    val separator =
        when {
            '?' !in base -> "?"
            query.isEmpty() -> ""
            else -> "&"
        }
    return "$base$separator$HIDE_NAV${substring(base.length)}"
}

private fun isWebsiteLink(url: String): Boolean {
    val uri =
        try {
            URI(url)
        } catch (_: URISyntaxException) {
            null
        }
    val host = uri?.host?.lowercase() ?: return false
    return uri.scheme?.lowercase() in WEB_SCHEMES &&
        (host == WEBSITE_DOMAIN || host.endsWith(".$WEBSITE_DOMAIN"))
}

private const val HIDE_NAV = "hide_nav"
private const val WEBSITE_DOMAIN = "warren.ro"
private val WEB_SCHEMES = setOf("https", "http")
