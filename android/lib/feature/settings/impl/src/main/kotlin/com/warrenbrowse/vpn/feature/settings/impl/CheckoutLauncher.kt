package com.warrenbrowse.vpn.feature.settings.impl

import androidx.compose.ui.platform.UriHandler
import com.warrenbrowse.vpn.common.compose.safeOpenUri
import com.warrenbrowse.vpn.lib.model.wallet.shortWarrenAddress
import com.warrenbrowse.vpn.lib.repository.PurchaseClaim
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import java.net.URLEncoder

/**
 * Opens the web checkout for an app-initiated purchase, bound to a fresh claim's wpid and
 * pull-secret hash, and returns that claim: the caller arms the signed redeem poll with it once the
 * user comes back from the browser, so the unlock prompt lands after the payment. The short address
 * rides in the fragment for the landing page only and never reaches the server.
 *
 * Returns null and opens nothing on a build that sells nothing in the app (the Play build, see
 * [WarrenProductFlags.offersPurchase]), so a purchase button a screen forgot to hide stays inert.
 */
fun UriHandler.openCheckout(
    productFlags: WarrenProductFlags,
    checkoutUrl: String,
    pubkey: String?,
): PurchaseClaim? {
    if (!productFlags.offersPurchase) return null
    val claim = PurchaseClaim.mint()
    val acct = pubkey?.let { URLEncoder.encode(it.shortWarrenAddress(), "UTF-8") }.orEmpty()
    safeOpenUri("${claim.checkoutUrl(checkoutUrl)}#acct=$acct")
    return claim
}
