package com.warrenbrowse.vpn.feature.appinfo.impl

import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.tooling.preview.PreviewParameter
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.dropUnlessResumed
import com.warrenbrowse.vpn.common.compose.CollectSideEffectWithLifecycle
import com.warrenbrowse.vpn.common.compose.safeOpenUri
import com.warrenbrowse.vpn.common.compose.showSnackbarImmediately
import com.warrenbrowse.vpn.common.compose.unlessIsDetail
import com.warrenbrowse.vpn.core.Navigator
import com.warrenbrowse.vpn.feature.appinfo.api.ChangelogNavKey
import com.warrenbrowse.vpn.feature.appinfo.api.LicensesNavKey
import com.warrenbrowse.vpn.lib.common.Lc
import com.warrenbrowse.vpn.lib.ui.component.ScaffoldWithSmallTopBar
import com.warrenbrowse.vpn.lib.ui.component.button.NavigateBackIconButton
import com.warrenbrowse.vpn.lib.ui.component.drawVerticalScrollbar
import com.warrenbrowse.vpn.lib.ui.component.listitem.ExternalLinkListItem
import com.warrenbrowse.vpn.lib.ui.component.listitem.NavigationListItem
import com.warrenbrowse.vpn.lib.ui.designsystem.Position
import com.warrenbrowse.vpn.lib.ui.designsystem.PrimaryButton
import com.warrenbrowse.vpn.lib.ui.designsystem.WarrenCircularProgressIndicatorLarge
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import com.warrenbrowse.vpn.lib.ui.theme.color.AlphaScrollbar
import org.koin.androidx.compose.koinViewModel

@OptIn(ExperimentalMaterial3Api::class)
@Preview("Loading|Supported|Unsupported")
@Composable
private fun PreviewAppInfoScreen(
    @PreviewParameter(AppInfoUiStatePreviewParameterProvider::class)
    state: Lc<Unit, AppInfoUiState>,
) {
    AppTheme {
        AppInfo(
            state = state,
            snackbarHostState = SnackbarHostState(),
            onBackClick = {},
            navigateToChangelog = {},
            navigateToLicenses = {},
            openAppListing = {},
        )
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AppInfo(navigator: Navigator) {
    val vm = koinViewModel<AppInfoViewModel>()
    val state by vm.uiState.collectAsStateWithLifecycle()

    val uriHandler = LocalUriHandler.current
    val snackbarHostState = remember { SnackbarHostState() }

    CollectSideEffectWithLifecycle(vm.uiSideEffect) { sideEffect ->
        when (sideEffect) {
            is AppInfoSideEffect.OpenUri -> {
                uriHandler
                    .safeOpenUri(sideEffect.uri.toString(), sideEffect.fallbackUri?.toString())
                    .onLeft {
                        snackbarHostState.showSnackbarImmediately(message = sideEffect.errorMessage)
                    }
            }
        }
    }

    AppInfo(
        state = state,
        snackbarHostState = snackbarHostState,
        onBackClick = dropUnlessResumed { navigator.goBack() },
        navigateToChangelog = dropUnlessResumed { navigator.navigate(ChangelogNavKey()) },
        navigateToLicenses = { version -> navigator.navigate(LicensesNavKey(version)) },
        openAppListing = dropUnlessResumed { vm.openAppListing() },
    )
}

@ExperimentalMaterial3Api
@Composable
fun AppInfo(
    state: Lc<Unit, AppInfoUiState>,
    snackbarHostState: SnackbarHostState,
    onBackClick: () -> Unit,
    navigateToChangelog: () -> Unit,
    navigateToLicenses: (version: String) -> Unit,
    openAppListing: () -> Unit,
) {
    ScaffoldWithSmallTopBar(
        appBarTitle = stringResource(id = R.string.app_info),
        navigationIcon = {
            unlessIsDetail { NavigateBackIconButton(onNavigateBack = onBackClick) }
        },
        snackbarHostState = snackbarHostState,
    ) { modifier ->
        val scrollState = rememberScrollState()
        Column(
            horizontalAlignment = Alignment.CenterHorizontally,
            modifier =
                modifier
                    .drawVerticalScrollbar(
                        state = scrollState,
                        color = MaterialTheme.colorScheme.onSurface.copy(alpha = AlphaScrollbar),
                    )
                    .verticalScroll(state = scrollState)
                    .animateContentSize()
                    .padding(horizontal = Dimens.sideMarginNew),
        ) {
            when (state) {
                is Lc.Loading -> Loading()
                is Lc.Content ->
                    AppInfoContent(
                        state = state.value,
                        navigateToChangelog = navigateToChangelog,
                        navigateToLicenses = navigateToLicenses,
                        openAppListing = openAppListing,
                    )
            }
        }
    }
}

@Composable
private fun AppInfoContent(
    state: AppInfoUiState,
    navigateToChangelog: () -> Unit,
    navigateToLicenses: (version: String) -> Unit,
    openAppListing: () -> Unit,
) {
    Column(modifier = Modifier.padding(bottom = Dimens.smallPadding).animateContentSize()) {
        ChangelogRow(navigateToChangelog)
        HorizontalDivider()
        AppVersionRow(state, openAppListing)
        NavigationListItem(
            title = stringResource(R.string.licenses_title),
            onClick = { navigateToLicenses(state.version.currentVersion) },
            position = Position.Single,
            modifier = Modifier.padding(top = Dimens.mediumPadding),
        )
    }
}

@Composable
private fun AppVersionRow(state: AppInfoUiState, openAppListing: () -> Unit) {
    Column {
        ExternalLinkListItem(
            title = stringResource(id = R.string.version),
            subtitle = state.version.currentVersion,
            subTitleTextDirection = TextDirection.Ltr,
            showWarning = !state.version.isSupported,
            position = Position.Bottom,
            onClick = openAppListing,
        )

        val upgrade = state.version.availableUpgrade
        when {
            !state.version.isSupported ->
                VersionHint(stringResource(id = R.string.unsupported_version_description))
            upgrade != null -> {
                VersionHint(stringResource(id = R.string.app_info_update_available, upgrade))
                PrimaryButton(
                    modifier =
                        Modifier.fillMaxWidth()
                            .padding(
                                start = Dimens.cellStartPadding,
                                end = Dimens.cellStartPadding,
                                bottom = Dimens.mediumPadding,
                            ),
                    onClick = openAppListing,
                    text = stringResource(id = R.string.update_now),
                )
            }
            // Mirrors the desktop "You are using the latest version" success copy.
            else -> VersionHint(stringResource(id = R.string.app_info_up_to_date))
        }
    }
}

@Composable
private fun VersionHint(text: String) {
    Text(
        text = text,
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier =
            Modifier.fillMaxWidth()
                .padding(
                    start = Dimens.cellStartPadding,
                    end = Dimens.cellStartPadding,
                    top = Dimens.smallPadding,
                    bottom = Dimens.mediumPadding,
                ),
    )
}

@Composable
private fun ChangelogRow(navigateToChangelog: () -> Unit) {
    NavigationListItem(
        title = stringResource(R.string.changelog_title),
        onClick = navigateToChangelog,
        position = Position.Top,
    )
}

@Composable
private fun Loading() {
    WarrenCircularProgressIndicatorLarge()
}
