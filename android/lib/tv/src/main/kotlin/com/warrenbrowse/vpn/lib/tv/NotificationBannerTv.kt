package com.warrenbrowse.vpn.lib.tv

import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.dp
import com.warrenbrowse.vpn.lib.model.InAppNotification
import com.warrenbrowse.vpn.lib.ui.component.AnimatedNotificationBanner
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.ui.theme.Dimens

@Preview
@Composable
fun PreviewNotificationBannerTv() {
    AppTheme {
        NotificationBannerTv(
            notification = InAppNotification.NewVersionChangelog,
            isPlayBuild = true,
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
    }
}

@Composable
fun NotificationBannerTv(
    modifier: Modifier = Modifier,
    notification: InAppNotification?,
    isPlayBuild: Boolean,
    openAppListing: () -> Unit,
    contentFocusRequester: FocusRequester = FocusRequester(),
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
    AnimatedNotificationBanner(
        modifier = modifier,
        notificationModifier =
            Modifier.width(Dimens.connectionCardMaxWidth)
                .padding(start = Dimens.mediumPadding, end = Dimens.mediumPadding)
                .clip(
                    RoundedCornerShape(
                        bottomEnd = Dimens.mediumPadding,
                        bottomStart = Dimens.mediumPadding,
                        topStart = 0.dp,
                        topEnd = 0.dp,
                    ),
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
