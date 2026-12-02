package com.warrenbrowse.vpn.lib.usecase.inappnotification

import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.model.TunnelState
import com.warrenbrowse.vpn.lib.repository.ConnectionProxy
import com.warrenbrowse.vpn.lib.repository.WarrenPinFallbackProvider
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged

/**
 * Tells the user the location they chose is under maintenance while the session runs elsewhere:
 * the signed exit list withdrew every exit there, and the session goes back once one serves again.
 * Shown only over a connected tunnel, the one case where traffic leaves from another location.
 */
class PinFallbackNotificationUseCase(
    private val pinFallbackProvider: WarrenPinFallbackProvider,
    private val connectionProxy: ConnectionProxy,
) : InAppNotificationUseCase {
    override operator fun invoke(): Flow<InAppNotification?> =
        combine(pinFallbackProvider.pinFallbackActive, connectionProxy.tunnelState) {
                active,
                tunnelState ->
                if (active && tunnelState is TunnelState.Connected) {
                    InAppNotification.PinFallback
                } else {
                    null
                }
            }
            .distinctUntilChanged()
}
