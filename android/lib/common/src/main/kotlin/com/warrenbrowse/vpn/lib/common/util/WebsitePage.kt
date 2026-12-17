package com.warrenbrowse.vpn.lib.common.util

/**
 * The website pages the support links open, and whether the build Google Play distributes may link
 * them.
 *
 * Play's Payments policy forbids that build to lead its users to a payment method other than Play
 * Billing, so a page that exists for buyers stays unlinked there: the refund policy, and the FAQ,
 * whose payment answer links the pricing section of the home page. The privacy policy and the terms
 * stay linked on every build: Play requires the privacy policy inside the app, and the terms are
 * the contract the user is under.
 */
enum class WebsitePage(private val leadsToPurchase: Boolean) {
    FAQ(leadsToPurchase = true),
    TERMS_OF_USE(leadsToPurchase = false),
    REFUND_POLICY(leadsToPurchase = true),
    PRIVACY_POLICY(leadsToPurchase = false);

    fun linkedOn(isPlayBuild: Boolean): Boolean = !(isPlayBuild && leadsToPurchase)
}
