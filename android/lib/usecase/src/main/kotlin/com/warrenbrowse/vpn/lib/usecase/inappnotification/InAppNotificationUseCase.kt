package com.warrenbrowse.vpn.lib.usecase.inappnotification

import com.warrenbrowse.vpn.lib.model.InAppNotification
import kotlinx.coroutines.flow.Flow

interface InAppNotificationUseCase {
    operator fun invoke(): Flow<InAppNotification?>
}
