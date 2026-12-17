package com.warrenbrowse.vpn.feature.settings.impl

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.dropUnlessResumed
import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.common.compose.createCopyToClipboardHandle
import com.warrenbrowse.vpn.common.compose.unlessIsDetail
import com.warrenbrowse.vpn.core.Navigator
import com.warrenbrowse.vpn.feature.login.api.WarrenKeysNavKey
import com.warrenbrowse.vpn.feature.login.api.WarrenWalletNavKey
import com.warrenbrowse.vpn.feature.managedevices.api.ManageDevicesNavKey
import com.warrenbrowse.vpn.lib.common.util.AccountStandingText
import com.warrenbrowse.vpn.lib.common.util.runCatchingCancellable
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.model.wallet.shortWarrenAddress
import com.warrenbrowse.vpn.lib.repository.BetaAccessGrantState
import com.warrenbrowse.vpn.lib.repository.DeviceRepository
import com.warrenbrowse.vpn.lib.repository.ForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.MnemonicCache
import com.warrenbrowse.vpn.lib.repository.PurchaseClaim
import com.warrenbrowse.vpn.lib.repository.WalletAuthorizationDeniedException
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenNetworkInfoProvider
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenSubscriptionInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenVoucherOutcome
import com.warrenbrowse.vpn.lib.ui.component.BetaBadge
import com.warrenbrowse.vpn.lib.ui.component.ScaffoldWithSmallTopBar
import com.warrenbrowse.vpn.lib.ui.component.button.NavigateBackIconButton
import com.warrenbrowse.vpn.lib.ui.component.dialog.DeleteAccountConfirmationDialog
import com.warrenbrowse.vpn.lib.ui.component.dialog.LogoutConfirmationDialog
import com.warrenbrowse.vpn.lib.ui.component.wallet.BiometricPromptAuthorizer
import com.warrenbrowse.vpn.lib.ui.component.wallet.PhraseScreenTypography
import com.warrenbrowse.vpn.lib.ui.designsystem.PrimaryButton
import com.warrenbrowse.vpn.lib.ui.designsystem.VariantButton
import com.warrenbrowse.vpn.lib.ui.designsystem.WarrenTextButton
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import com.warrenbrowse.vpn.lib.ui.theme.WarrenFonts
import com.warrenbrowse.vpn.lib.ui.theme.color.Alpha20
import com.warrenbrowse.vpn.lib.ui.theme.color.positive
import com.warrenbrowse.vpn.lib.usecase.WarrenDeleteAccountUseCase
import com.warrenbrowse.vpn.lib.usecase.WarrenLogoutOutcome
import com.warrenbrowse.vpn.lib.usecase.WarrenLogoutUseCase
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.koin.compose.koinInject

/**
 * Warren account screen, mirroring the desktop `AccountView` element list and order: a subscription
 * card (big remaining time while active, then the paid-until row), the public-key card with an
 * inline copy confirmation, then the action stack (buy credit where this build sells, redeem
 * voucher, backup row) with the destructive logout and account deletion as ghost red links at the
 * very bottom. The deletion is the in-app path Play's User Data policy asks of an app that creates
 * accounts.
 *
 * Warren has no email/password account: the BIP39 wallet is the identity, and the action that
 * removes it from the device carries the desktop wording ("Log out") so the button, the dialog
 * title and its body say the same thing.
 *
 * The public key is shown whether the wallet is locked or unlocked: it is not a secret. Only
 * revealing the recovery phrase requires an unlock, after which the phrase is shown by the keys
 * screen, a real destination rather than a dialog, so the back gesture behaves and it can lead to
 * the restore step.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WarrenWalletSettings(navigator: Navigator) {
    val activity = LocalContext.current as FragmentActivity
    val walletRepository = koinInject<WalletRepository>()
    val logOut = koinInject<WarrenLogoutUseCase>()
    val deleteAccount = koinInject<WarrenDeleteAccountUseCase>()
    val forumIdentityRepository = koinInject<ForumIdentityRepository>()
    val forumIdentity by forumIdentityRepository.identity.collectAsStateWithLifecycle()
    val subscriptionInvoker = koinInject<WarrenSubscriptionInvoker>()
    val settings = koinInject<WarrenLocalSettingsRepository>()
    val cachedExpiry by settings.cachedSubscriptionExpiry.collectAsStateWithLifecycle()
    // While a new beta wallet's grant is on its way, the out-of-time gate holds its 404 read back,
    // and so does this screen.
    val betaGrantPending by
        koinInject<BetaAccessGrantState>().grantPending.collectAsStateWithLifecycle()
    // Beta program surfaces: payments are masked and the badge explains
    // the free degraded network. The Play build keeps the voucher and sells
    // nothing. Gated on the COMPILED flavor.
    val productFlags = koinInject<WarrenProductFlags>()
    val offer = accountOffer(productFlags)
    val networkInfoProvider = koinInject<WarrenNetworkInfoProvider>()
    val networkInfo by networkInfoProvider.networkInfo.collectAsStateWithLifecycle()
    // The badge holds its note until the cap is known (live feed or the cached
    // last answer), so a cold start never shows one wording and swaps it.
    val cachedRateBps by settings.cachedNetworkRateBps.collectAsStateWithLifecycle()
    val uriHandler = LocalUriHandler.current
    val checkoutUrl = stringResource(R.string.checkout_url)
    val scope = rememberCoroutineScope()

    val state by walletRepository.state.collectAsStateWithLifecycle()
    // The Devices row's count (desktop AccountView): one list call per visit,
    // and a row without a count when it fails, since the list says why.
    val deviceRepository = koinInject<DeviceRepository>()
    val activeDevices by
        produceState<Int?>(initialValue = null, deviceRepository) {
            value = deviceRepository.listDevices().getOrNull()?.devices?.size
        }
    val copyToClipboard = createCopyToClipboardHandle(isSensitive = false)

    var showVoucherDialog by remember { mutableStateOf(false) }
    var viewError by remember { mutableStateOf<String?>(null) }
    var confirmErase by remember { mutableStateOf(false) }
    var confirmDelete by remember { mutableStateOf(false) }
    // The deletion waits on the server: a second tap would send it twice.
    var deleting by remember { mutableStateOf(false) }
    // Purchase awaiting its redeem poll: set when the user opens the checkout,
    // then consumed on the next return to the app (see LifecycleResumeEffect
    // below).
    var pendingPurchase by remember { mutableStateOf<PurchaseClaim?>(null) }

    // Defer the signed redeem poll until the user comes back from the browser
    // after paying: resuming with a pending purchase keeps the flow aligned with
    // the desktop buyCredit poll. The same resume hook refreshes the cached
    // expiry silently (desktop updateAccountData-on-mount parity) so the
    // paid-until row is live data, not a stale cache.
    LifecycleResumeEffect(Unit) {
        pendingPurchase?.let { claim ->
            pendingPurchase = null
            subscriptionInvoker.startPurchasePoll(claim)
        }
        if (walletRepository.state.value !is WalletState.Absent) {
            scope.launch { runCatchingCancellable { subscriptionInvoker.fetch() } }
        }
        onPauseOrDispose {}
    }

    val viewPhraseReason = stringResource(R.string.wallet_biometric_view_phrase_reason)
    val authRequiredError = stringResource(R.string.wallet_settings_auth_required_view_phrase)
    val unableToReadError = stringResource(R.string.wallet_settings_unable_to_read)
    val eraseFailedError = stringResource(R.string.wallet_settings_erase_failed)

    // The reveal is reused by the backup row AND the erase dialog's "Back up my
    // phrase" escape hatch, so it lives outside the button callbacks. The
    // unlocked phrase is staged out of band and read by the keys screen: it
    // must never ride in a NavKey, which Compose Navigation persists.
    val revealPhrase: () -> Unit = {
        scope.launch {
            try {
                val authorizer = BiometricPromptAuthorizer(activity)
                MnemonicCache.put(
                    walletRepository.unlock(authorizer = authorizer, reason = viewPhraseReason),
                )
                viewError = null
                navigator.navigate(WarrenKeysNavKey)
            } catch (e: WalletAuthorizationDeniedException) {
                viewError = authRequiredError
            } catch (e: Exception) {
                Logger.w(throwable = e) { "wallet unlock failed" }
                // The engine message can carry paths or key handles; it stays
                // in the log, never on screen.
                viewError = unableToReadError
            }
        }
    }

    // The public key is the account identity and is always available (locked or
    // ready); only Absent has no identity.
    val pubkey =
        when (val s = state) {
            is WalletState.Ready -> s.pubkey.value
            is WalletState.Locked -> s.pubkey.value
            WalletState.Absent -> null
        }

    // The phrase is named here in its longest form ("Wiederherstellungsphrase"), which the
    // largest font breaks.
    PhraseScreenTypography {
        ScaffoldWithSmallTopBar(
            appBarTitle = stringResource(R.string.settings_account),
            navigationIcon = {
                unlessIsDetail {
                    NavigateBackIconButton(
                        onNavigateBack = dropUnlessResumed { navigator.goBack() },
                    )
                }
            },
        ) { modifier ->
            Column(
                modifier =
                    Modifier.fillMaxSize()
                        .then(modifier)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = Dimens.sideMargin)
                        .padding(top = Dimens.screenTopMargin, bottom = Dimens.screenBottomMargin),
            ) {
                if (pubkey == null) {
                    Text(
                        text = stringResource(R.string.wallet_settings_absent_hint),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    return@Column
                }

                Column(verticalArrangement = Arrangement.spacedBy(Dimens.mediumPadding)) {
                    SubscriptionCard(
                        expiryUnixSecs = cachedExpiry,
                        betaGrantPending = betaGrantPending,
                    )
                    if (offer.showsBetaNotice) {
                        BetaBadge(
                            capBps =
                                if (networkInfo != null) networkInfo?.defaultRateBps
                                else cachedRateBps,
                            capResolved = networkInfo != null || cachedRateBps != null,
                        )
                    }
                    PubkeyCard(pubkey = pubkey, onCopy = { copyToClipboard(pubkey, null) })
                    // Desktop "Forum name" row: shown once a sign-in or a report
                    // taught the app the handle this wallet posts under.
                    forumIdentity?.let { ForumHandleCard(handle = it.handle) }
                }

                viewError?.let { msg ->
                    Text(
                        text = msg,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(top = Dimens.smallPadding),
                    )
                }

                Spacer(modifier = Modifier.weight(1f).heightIn(min = Dimens.mediumPadding))

                Column(verticalArrangement = Arrangement.spacedBy(Dimens.smallPadding)) {
                    if (offer.offersPurchase) {
                        VariantButton(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = {
                                pendingPurchase =
                                    uriHandler.openCheckout(productFlags, checkoutUrl, pubkey)
                            },
                            text = stringResource(R.string.account_buy_more_credit),
                            icon = {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Rounded.OpenInNew,
                                    contentDescription = null,
                                )
                            },
                        )
                    }
                    if (offer.offersVoucher) {
                        PrimaryButton(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = { showVoucherDialog = true },
                            text = stringResource(R.string.subscription_redeem_voucher),
                        )
                    }

                    DevicesRow(
                        activeDevices = activeDevices,
                        onClick = dropUnlessResumed { navigator.navigate(ManageDevicesNavKey) },
                    )
                    BackupPhraseRow(onClick = revealPhrase)

                    // Rare and destructive: ghost red links kept visually apart
                    // from the everyday actions above (desktop LogoutButton).
                    DestructiveLink(
                        text = stringResource(R.string.wallet_settings_erase),
                        enabled = !deleting,
                        onClick = { confirmErase = true },
                    )
                    DestructiveLink(
                        text = stringResource(R.string.account_delete),
                        enabled = !deleting,
                        onClick = { confirmDelete = true },
                    )
                }
            }
        }

        if (showVoucherDialog) {
            RedeemVoucherDialog(onDismiss = { showVoucherDialog = false })
        }

        if (confirmErase) {
            val dismiss = { confirmErase = false }
            LogoutConfirmationDialog(
                onBackUpPhrase = {
                    dismiss()
                    revealPhrase()
                },
                onLogOut = {
                    dismiss()
                    scope.launch {
                        val outcome = logOut()
                        if (outcome != WarrenLogoutOutcome.LoggedOut) {
                            Logger.w(
                                throwable = (outcome as? WarrenLogoutOutcome.EraseFailed)?.cause,
                            ) {
                                "logout did not complete, wallet kept: ${outcome::class.simpleName}"
                            }
                            // A dead coroutine would leave the user on an account
                            // screen for a wallet that is still there, with no sign
                            // anything went wrong.
                            viewError = eraseFailedError
                            return@launch
                        }
                        // Sign-out: route back to the wallet login screen,
                        // clearing the stack (mirrors Mullvad logout ->
                        // NavigateToLogin). Without this the user is stranded
                        // on an empty account screen after erasing.
                        navigator.navigate(WarrenWalletNavKey(), clearBackStack = true)
                    }
                },
                onDismiss = dismiss,
            )
        }

        if (confirmDelete) {
            val dismiss = { confirmDelete = false }
            DeleteAccountConfirmationDialog(
                onDelete = {
                    dismiss()
                    deleting = true
                    scope.launch {
                        val outcome = deleteAccount()
                        deleting = false
                        val error = accountDeletionError(outcome)
                        if (error == null) {
                            navigator.navigate(WarrenWalletNavKey(), clearBackStack = true)
                        } else {
                            Logger.w { "account deletion incomplete: ${outcome::class.simpleName}" }
                            viewError = activity.getString(error)
                        }
                    }
                },
                onDismiss = dismiss,
            )
        }
    }
}

/** A ghost red link for a rare, destructive account action. */
@Composable
private fun ColumnScope.DestructiveLink(text: String, enabled: Boolean, onClick: () -> Unit) {
    WarrenTextButton(
        modifier = Modifier.align(Alignment.CenterHorizontally),
        enabled = enabled,
        colors =
            ButtonDefaults.textButtonColors(
                contentColor = MaterialTheme.colorScheme.error,
            ),
        onClick = onClick,
    ) {
        Text(text = text, style = MaterialTheme.typography.titleSmall)
    }
}

/**
 * Desktop SubscriptionCard: the remaining time as a big positive headline only while the
 * subscription is active, over the "Paid until" labelled row whose value is the red OUT OF TIME
 * when expired and "Currently unavailable" when the expiry is unknown.
 */
@Composable
private fun SubscriptionCard(expiryUnixSecs: Long, betaGrantPending: Boolean) {
    val nowSecs = System.currentTimeMillis() / 1000
    AccountCard {
        when (val remaining = remainingTime(expiryUnixSecs, nowSecs)) {
            RemainingTime.None -> Unit
            else ->
                Text(
                    text = remainingTimeText(remaining),
                    style = MaterialTheme.typography.headlineSmall,
                    color = MaterialTheme.colorScheme.positive,
                    modifier = Modifier.padding(bottom = Dimens.smallPadding),
                )
        }
        val display = paidUntilDisplay(expiryUnixSecs, nowSecs, betaGrantPending)
        if (display.showsPaidUntilLabel) {
            Text(
                text = stringResource(R.string.account_paid_until),
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        when (display) {
            PaidUntilDisplay.OutOfTime ->
                Text(
                    text = stringResource(R.string.account_out_of_time),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.error,
                )
            PaidUntilDisplay.BetaAccessPending ->
                Text(
                    text = stringResource(R.string.account_beta_access_activating),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            is PaidUntilDisplay.Date ->
                Text(
                    text = formatExpiryDateTime(display.expiryUnixSecs),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
            PaidUntilDisplay.Unavailable ->
                Text(
                    text = stringResource(R.string.account_expiry_unavailable),
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurface,
                )
        }
    }
}

/** Shared with the voucher success line, which names the duration it credited. */
@Composable
internal fun remainingTimeText(remaining: RemainingTime): String =
    when (remaining) {
        RemainingTime.None -> ""
        RemainingTime.LessThanADay -> stringResource(R.string.account_remaining_less_than_day)
        is RemainingTime.Days ->
            pluralStringResource(
                R.plurals.account_remaining_days,
                remaining.days.toInt(),
                remaining.days.toInt(),
            )
        is RemainingTime.Months ->
            pluralStringResource(
                R.plurals.account_remaining_months,
                remaining.months.toInt(),
                remaining.months.toInt(),
            )
        is RemainingTime.Years ->
            pluralStringResource(
                R.plurals.account_remaining_years,
                remaining.years.toInt(),
                remaining.years.toInt(),
            )
    }

/**
 * Desktop pubkey card: the full-form label, the shortened address, and a copy button that swaps to
 * a green checkmark for two seconds instead of raising a snackbar. The copy still yields the full
 * address.
 */
@Composable
private fun PubkeyCard(pubkey: String, onCopy: () -> Unit) {
    var justCopied by remember { mutableStateOf(false) }
    LaunchedEffect(justCopied) {
        if (justCopied) {
            delay(COPIED_ICON_DURATION_MS)
            justCopied = false
        }
    }

    AccountCard {
        Text(
            text = stringResource(R.string.account_pubkey_card_label),
            style = MaterialTheme.typography.labelLarge,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(
                text = pubkey.shortWarrenAddress(),
                style = MaterialTheme.typography.bodyMedium,
                fontFamily = WarrenFonts.mono,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.weight(1f),
            )
            if (justCopied) {
                Icon(
                    imageVector = Icons.Rounded.Check,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.positive,
                    modifier = Modifier.padding(Dimens.smallPadding),
                )
            } else {
                IconButton(
                    onClick = {
                        onCopy()
                        justCopied = true
                    },
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ContentCopy,
                        contentDescription = stringResource(R.string.copy),
                    )
                }
            }
        }
    }
}

/** Desktop `ForumHandleRow`: the anonymous name this wallet posts under. */
@Composable
private fun ForumHandleCard(handle: String) {
    AccountCard {
        Text(
            text = stringResource(R.string.account_forum_name_label),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Text(
            text = handle,
            style = MaterialTheme.typography.bodyLarge.copy(fontFamily = WarrenFonts.mono),
            modifier = Modifier.padding(top = Dimens.tinyPadding),
        )
    }
}

/** Desktop account Card: a lifted rounded surface for the account facts. */
@Composable
private fun AccountCard(content: @Composable () -> Unit) {
    Column(
        modifier =
            Modifier.fillMaxWidth()
                .background(
                    color = MaterialTheme.colorScheme.surfaceContainer,
                    shape = RoundedCornerShape(Dimens.mediumPadding),
                )
                .padding(Dimens.mediumPadding),
    ) {
        content()
    }
}

/**
 * Desktop "Devices" row: the account's devices with the active count, styled as the backup row
 * since both are navigation.
 */
@Composable
private fun DevicesRow(activeDevices: Int?, onClick: () -> Unit) {
    OutlinedNavigationRow(onClick = onClick) {
        Text(
            text = stringResource(R.string.devices_title),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.weight(1f),
        )
        activeDevices?.let {
            Text(
                text = it.toString(),
                style = MaterialTheme.typography.titleSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(end = Dimens.smallPadding),
            )
        }
    }
}

/**
 * Desktop BackupRow: the phrase backup is navigation, not a coloured command, so it renders as an
 * outlined row with a trailing chevron, distinct from the solid buy/voucher buttons above it. The
 * biometric gate on the reveal is the intentional Android posture and is kept.
 */
@Composable
private fun BackupPhraseRow(onClick: () -> Unit) {
    OutlinedNavigationRow(onClick = onClick) {
        Text(
            text = stringResource(R.string.wallet_settings_view_phrase),
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.weight(1f),
        )
    }
}

/** An outlined row with a trailing chevron: navigation, not a coloured command. */
@Composable
private fun OutlinedNavigationRow(
    onClick: () -> Unit,
    content: @Composable androidx.compose.foundation.layout.RowScope.() -> Unit,
) {
    Row(
        modifier =
            Modifier.fillMaxWidth()
                .border(
                    border =
                        BorderStroke(
                            width = Dimens.outLineButtonBorderWidth,
                            color = MaterialTheme.colorScheme.onSurface.copy(alpha = Alpha20),
                        ),
                    shape = RoundedCornerShape(12.dp),
                )
                .clickable(onClick = onClick)
                .padding(horizontal = Dimens.mediumPadding, vertical = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        content()
        Icon(
            imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** Render a [WarrenVoucherOutcome] as a user-facing line. */
internal fun voucherLabel(
    context: android.content.Context,
    outcome: WarrenVoucherOutcome,
    locale: java.util.Locale = java.util.Locale.getDefault(),
): String =
    when (outcome) {
        is WarrenVoucherOutcome.Success -> {
            val date =
                java.time.Instant.ofEpochSecond(outcome.expiresAtUnixSecs)
                    .atZone(java.time.ZoneId.systemDefault())
                    .toLocalDate()
                    .toString()
            context.getString(R.string.subscription_voucher_redeemed, date)
        }
        WarrenVoucherOutcome.AuthorizationDenied ->
            context.getString(R.string.subscription_authorization_cancelled)
        WarrenVoucherOutcome.WalletNotReady ->
            context.getString(R.string.subscription_wallet_not_ready)
        // The refusal consumed nothing: say why, and that
        // the voucher is still worth its time once the suspension ends.
        is WarrenVoucherOutcome.Banned ->
            AccountStandingText.ban(context, outcome.ban, locale) +
                " " +
                context.getString(R.string.voucher_kept_while_banned)
        WarrenVoucherOutcome.Rejected,
        is WarrenVoucherOutcome.Failure ->
            context.getString(R.string.subscription_voucher_redeem_failed)
    }

private const val COPIED_ICON_DURATION_MS = 2_000L
