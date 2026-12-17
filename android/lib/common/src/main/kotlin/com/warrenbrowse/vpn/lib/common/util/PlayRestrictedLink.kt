package com.warrenbrowse.vpn.lib.common.util

import java.net.URI
import java.net.URISyntaxException

/**
 * Whether the build Google Play distributes must not open [url]: a checkout, a page that sells
 * (pricing, terms of sale, refund, withdrawal), or a download outside the store. Play's Payments
 * policy forbids that build to lead its users to a payment method other than Play Billing, and its
 * Device and Network Abuse policy forbids sending them to download the app anywhere but Play.
 *
 * It reads the website's route names in its three locales, on any host, with or without the locale
 * prefix. A link it cannot parse is restricted.
 */
fun isPlayRestrictedLink(url: String): Boolean {
    val uri =
        try {
            URI(url.trim())
        } catch (_: URISyntaxException) {
            null
        }
    val host = uri?.host?.lowercase() ?: return true
    val segments = uri.path.orEmpty().lowercase().split('/').filter { it.isNotEmpty() }
    val route = segments.dropWhile { it in LOCALES }.firstOrNull()
    return host.startsWith(CHECKOUT_HOST_PREFIX) ||
        route in RESTRICTED_ROUTES ||
        uri.fragment == PRICING_SECTION ||
        segments.lastOrNull()?.endsWith(APK_SUFFIX) == true
}

private const val CHECKOUT_HOST_PREFIX = "checkout."
private const val PRICING_SECTION = "pricing"
private const val APK_SUFFIX = ".apk"
private val LOCALES = setOf("fr", "en", "ro")

private val RESTRICTED_ROUTES =
    setOf(
        // Pricing.
        "tarif",
        "pricing",
        "preturi",
        // Terms of sale.
        "cgv",
        "terms-of-sale",
        "conditii-de-vanzare",
        // Refund policy and its request form.
        "remboursement",
        "refund",
        "rambursare",
        // Right of withdrawal.
        "retractation",
        "withdrawal",
        "retragere",
        // The download page, which offers the APK.
        "telecharger",
        "download",
        "descarca",
    )
