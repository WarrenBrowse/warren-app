package com.warrenbrowse.vpn.feature.home.impl.connect.notificationbanner

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import com.warrenbrowse.vpn.common.compose.isTv
import com.warrenbrowse.vpn.lib.model.ErrorState
import com.warrenbrowse.vpn.lib.model.ErrorStateCause
import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.model.VersionInfo
import com.warrenbrowse.vpn.lib.tv.NotificationBannerTv
import com.warrenbrowse.vpn.lib.ui.component.AnimatedNotificationBanner
import com.warrenbrowse.vpn.lib.ui.component.WarrenTopBar
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.ui.theme.tokens.DesignTokens

private val SHADOW_ROOM = 32.dp

@Preview
@Composable
private fun PreviewNotificationBanner() {
    AppTheme {
        Column(Modifier.background(color = MaterialTheme.colorScheme.surface)) {
            val bannerDataList =
                listOf(
                    InAppNotification.UnsupportedVersion(
                        versionInfo = VersionInfo(currentVersion = "1.0", isSupported = false),
                    ),
                    InAppNotification.TunnelStateBlocked,
                    InAppNotification.TunnelStateError(
                        error = ErrorState(ErrorStateCause.FirewallPolicyError.Generic, true),
                    ),
                    InAppNotification.NewVersionChangelog,
                )

            bannerDataList.forEach {
                WarrenTopBar(
                    containerColor = MaterialTheme.colorScheme.primary,
                    onSettingsClicked = {},
                    onAccountClicked = {},
                    iconTintColor = MaterialTheme.colorScheme.primary,
                )
                NotificationBanner(
                    notification = it,
                    isPlayBuild = false,
                    openAppListing = {},
                    onClickShowAccount = {},
                    onClickShowChangelog = {},
                    onClickShowAndroid16UpgradeInfo = {},
                    onClickDismissChangelog = {},
                    onClickDismissAndroid16UpgradeWarning = {},
                    onClickDismissUpdateAvailable = {},
                    onClickDismissExitSwitched = {},
                    onClickDismissNotice = {},
                    onClickDismissAnnouncement = {},
                    onClickReEnableAfterStandDown = {},
                    onClickManageDevices = {},
                    onClickShowAlwaysOnVpnGuide = {},
                    onClickDismissAlwaysOnVpnAdvice = {},
                )
                Spacer(modifier = Modifier.size(16.dp))
            }
        }
    }
}

@Composable
fun NotificationBanner(
    modifier: Modifier = Modifier,
    notification: InAppNotification?,
    isPlayBuild: Boolean,
    contentFocusRequester: FocusRequester = FocusRequester(),
    openAppListing: () -> Unit,
    onClickShowAccount: () -> Unit,
    onClickShowChangelog: () -> Unit,
    onClickShowAndroid16UpgradeInfo: () -> Unit,
    onClickDismissChangelog: () -> Unit,
    onClickDismissAndroid16UpgradeWarning: () -> Unit,
    onClickDismissUpdateAvailable: () -> Unit,
    onClickDismissExitSwitched: () -> Unit,
    onClickDismissNotice: () -> Unit,
    onClickDismissAnnouncement: () -> Unit,
    onClickReEnableAfterStandDown: () -> Unit,
    onClickManageDevices: () -> Unit,
    onClickShowAlwaysOnVpnGuide: () -> Unit,
    onClickDismissAlwaysOnVpnAdvice: () -> Unit,
) {
    if (isTv()) {
        NotificationBannerTv(
            modifier = modifier,
            notification = notification,
            isPlayBuild = isPlayBuild,
            openAppListing = openAppListing,
            contentFocusRequester = contentFocusRequester,
            onClickShowAccount = onClickShowAccount,
            onClickShowChangelog = onClickShowChangelog,
            onClickShowAndroid16UpgradeInfo = onClickShowAndroid16UpgradeInfo,
            onClickDismissChangelog = onClickDismissChangelog,
            onClickDismissAndroid16UpgradeWarning = onClickDismissAndroid16UpgradeWarning,
            onClickDismissUpdateAvailable = onClickDismissUpdateAvailable,
            onClickDismissExitSwitched = onClickDismissExitSwitched,
            onClickDismissNotice = onClickDismissNotice,
            onClickDismissAnnouncement = onClickDismissAnnouncement,
            onClickReEnableAfterStandDown = onClickReEnableAfterStandDown,
            onClickManageDevices = onClickManageDevices,
            onClickShowAlwaysOnVpnGuide = onClickShowAlwaysOnVpnGuide,
            onClickDismissAlwaysOnVpnAdvice = onClickDismissAlwaysOnVpnAdvice,
        )
    } else {
        AnimatedNotificationBanner(
            modifier = modifier,
            // The toolbar's inset, and room for the card's shadow, inside the banner's clip.
            notificationModifier =
                Modifier.fillMaxWidth()
                    .padding(
                        start = DesignTokens.Home.Hero.HeaderInset,
                        end = DesignTokens.Home.Hero.HeaderInset,
                        bottom = SHADOW_ROOM,
                    ),
            notification = notification,
            isPlayBuild = isPlayBuild,
            openAppListing = openAppListing,
            contentFocusRequester = contentFocusRequester,
            onClickShowAccount = onClickShowAccount,
            onClickShowChangelog = onClickShowChangelog,
            onClickShowAndroid16UpgradeInfo = onClickShowAndroid16UpgradeInfo,
            onClickDismissChangelog = onClickDismissChangelog,
            onClickDismissAndroid16UpgradeWarning = onClickDismissAndroid16UpgradeWarning,
            onClickDismissUpdateAvailable = onClickDismissUpdateAvailable,
            onClickDismissExitSwitched = onClickDismissExitSwitched,
            onClickDismissNotice = onClickDismissNotice,
            onClickDismissAnnouncement = onClickDismissAnnouncement,
            onClickReEnableAfterStandDown = onClickReEnableAfterStandDown,
            onClickManageDevices = onClickManageDevices,
            onClickShowAlwaysOnVpnGuide = onClickShowAlwaysOnVpnGuide,
            onClickDismissAlwaysOnVpnAdvice = onClickDismissAlwaysOnVpnAdvice,
        )
    }
}
