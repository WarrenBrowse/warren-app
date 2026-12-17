package com.warrenbrowse.vpn.lib.usecase.inappnotification

import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.repository.BetaAccessGrantState
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged

/**
 * Subscription expiry banner, fed by the cached expiry the subscription fetch and the purchase poll
 * both write.
 *
 * It is an ordinary in-app notification rather than a strip of its own, so it competes for the
 * single banner slot and loses to a tunnel error or an unsupported version, exactly as on desktop.
 * Before this it was drawn above the banner, which let the connect screen show two cards at once.
 */
class AccountExpiryNotificationUseCase(
    private val localSettings: WarrenLocalSettingsRepository,
    private val betaGrant: BetaAccessGrantState,
    private val offersPurchase: Boolean,
    private val now: () -> Long = { System.currentTimeMillis() / 1000 },
) : InAppNotificationUseCase {
    // A wallet just created in a beta build reads as never activated until its grant lands: the
    // out-of-time gate holds that verdict back while the grant is pending, and so does this banner.
    // A live subscription's days left are not a verdict the grant can change, so they still show.
    override operator fun invoke(): Flow<InAppNotification?> =
        combine(localSettings.cachedSubscriptionExpiry, betaGrant.grantPending) { expiry, pending ->
                closeToExpiryNotification(expiry, now(), offersPurchase).takeUnless {
                    pending && it?.daysLeft == 0L
                }
            }
            .distinctUntilChanged()

    companion object {
        private const val DAY_SECS = 86_400L

        // Desktop closeToExpiry window. The home header hides "Time left"
        // inside it, so the banner is what carries the remaining time.
        private const val WARNING_WINDOW_SECS = 3L * DAY_SECS

        fun closeToExpiryNotification(
            expiryUnixSecs: Long,
            nowSecs: Long,
            offersPurchase: Boolean,
        ): InAppNotification.CloseToExpiry? =
            when {
                expiryUnixSecs <= 0L -> null
                expiryUnixSecs <= nowSecs ->
                    InAppNotification.CloseToExpiry(daysLeft = 0, offersPurchase = offersPurchase)
                expiryUnixSecs - nowSecs <= WARNING_WINDOW_SECS ->
                    InAppNotification.CloseToExpiry(
                        // Rounded up: the last hours of a subscription still
                        // read as a day left rather than as zero.
                        daysLeft = (expiryUnixSecs - nowSecs + DAY_SECS - 1) / DAY_SECS,
                        offersPurchase = offersPurchase,
                    )
                else -> null
            }
    }
}
