package com.warrenbrowse.vpn.lib.pushnotification

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationManagerCompat
import com.warrenbrowse.vpn.lib.model.Notification
import com.warrenbrowse.vpn.lib.model.NotificationUpdate
import com.warrenbrowse.vpn.lib.pushnotification.forum.toNotification
import com.warrenbrowse.vpn.lib.pushnotification.standing.toNotification
import com.warrenbrowse.vpn.lib.pushnotification.tunnelstate.toNotification
import kotlin.time.Duration.Companion.milliseconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.FlowPreview
import kotlinx.coroutines.flow.debounce
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.launch

@OptIn(FlowPreview::class)
class NotificationManager(
    private val notificationManagerCompat: NotificationManagerCompat,
    notificationProviders: List<NotificationProvider<Notification>>,
    context: Context,
    scope: CoroutineScope,
) {

    init {
        scope.launch {
            notificationProviders
                .map {
                    if (it.debounced) it.notifications.debounce(NOTIFICATION_DEBOUNCE)
                    else it.notifications
                }
                .merge()
                .collect { notificationUpdate ->
                    when (notificationUpdate) {
                        is NotificationUpdate.Cancel ->
                            notificationManagerCompat.cancel(
                                notificationUpdate.notificationId.value,
                            )

                        is NotificationUpdate.Notify -> {
                            val notification = notificationUpdate.value
                            // The application context resolves the system
                            // language below API 33, whatever the picker says.
                            val androidNotification =
                                notification.toAndroidNotification(context.withAppLocale())
                            if (
                                ActivityCompat.checkSelfPermission(
                                    context,
                                    Manifest.permission.POST_NOTIFICATIONS,
                                ) == PackageManager.PERMISSION_GRANTED
                            ) {
                                notificationManagerCompat.notify(
                                    notificationUpdate.notificationId.value,
                                    androidNotification,
                                )
                            }
                        }
                    }
                }
        }
    }

    private fun Notification.toAndroidNotification(context: Context): android.app.Notification =
        when (this) {
            is Notification.Tunnel -> toNotification(context)
            is Notification.Forum -> toNotification(context)
            is Notification.AccountStrike -> toNotification(context)
        }

    companion object {
        // According to testing we are only allowed to send 5 notifications per second at most,
        // otherwise the system will start dropping them. To ensure we don't drop the latest
        // notification debounce if we spam too much.
        val NOTIFICATION_DEBOUNCE = 200.milliseconds
    }
}
