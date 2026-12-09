package com.warrenbrowse.vpn.feature.login.impl

import androidx.activity.compose.BackHandler
import androidx.annotation.StringRes
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.core.text.HtmlCompat
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.warrenbrowse.vpn.common.compose.SecureScreenWhileInView
import com.warrenbrowse.vpn.lib.model.TunnelState
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.model.wallet.WalletState
import com.warrenbrowse.vpn.lib.repository.ConnectionProxy
import com.warrenbrowse.vpn.lib.repository.DeviceRepository
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenQuinnDisconnectInvoker
import com.warrenbrowse.vpn.lib.ui.component.ScaffoldWithTopBar
import com.warrenbrowse.vpn.lib.ui.component.WarrenHelpLink
import com.warrenbrowse.vpn.lib.ui.component.dialog.NegativeConfirmationDialog
import com.warrenbrowse.vpn.lib.ui.component.toAnnotatedString
import com.warrenbrowse.vpn.lib.ui.component.wallet.BiometricPromptAuthorizer
import com.warrenbrowse.vpn.lib.ui.component.wallet.MnemonicInput
import com.warrenbrowse.vpn.lib.ui.component.wallet.PhraseScreenFooter
import com.warrenbrowse.vpn.lib.ui.component.wallet.PhraseScreenTypography
import com.warrenbrowse.vpn.lib.ui.component.wallet.countMnemonicWords
import com.warrenbrowse.vpn.lib.ui.component.wallet.isMnemonicWordCount
import com.warrenbrowse.vpn.lib.ui.designsystem.NegativeButton
import com.warrenbrowse.vpn.lib.ui.designsystem.PrimaryButton
import com.warrenbrowse.vpn.lib.ui.designsystem.PrimaryTextButton
import com.warrenbrowse.vpn.lib.ui.designsystem.VariantButton
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import org.koin.androidx.compose.koinViewModel
import org.koin.compose.koinInject

/**
 * Wallet entry-point screen. Mirrors the desktop login UX: the Warren mark sits in the top bar
 * (like the desktop AppMainHeader), then the non-custodial explanation and two full-width choices.
 *
 * - `Create a new account` (positive/green CTA) emits `BackupGeneratedMnemonic` so the host
 *   NavController routes to `WarrenWalletBackupScreen`.
 * - `I already have a recovery phrase` (primary/blue) opens an inline `MnemonicInput` for a phrase
 *   of either length, then `WarrenWalletViewModel.importWallet`, which emits `WalletReady` on
 *   success. A phrase that has no account yet opens one: importing asks the server nothing.
 *
 * The ViewModel owns the repository interaction, the phrase being typed (so a rotation does not
 * wipe it) and one-shot event dispatch (Channel) so re-emission on config change does not
 * re-navigate.
 */
@Composable
fun WarrenWalletLoginScreen(
    onWalletCreated: (Mnemonic) -> Unit,
    onWalletReady: () -> Unit,
    modifier: Modifier = Modifier,
    onSettingsClicked: (() -> Unit)? = null,
    vm: WarrenWalletViewModel = koinViewModel(),
) {
    val state by vm.state.collectAsStateWithLifecycle()
    val busy by vm.busy.collectAsStateWithLifecycle()
    val importPhrase by vm.importPhrase.collectAsStateWithLifecycle()
    val invalidWordPosition by vm.invalidWordPosition.collectAsStateWithLifecycle()

    // Desktop LoginView `BlockMessage`: a user who logged out under lockdown, or
    // whose tunnel dropped while the kill switch holds, is offline and this
    // screen is the only one telling them why and how to release it.
    val connectionProxy = koinInject<ConnectionProxy>()
    val localSettings = koinInject<WarrenLocalSettingsRepository>()
    val disconnectInvoker = koinInject<WarrenQuinnDisconnectInvoker>()
    val tunnelState by
        connectionProxy.tunnelState.collectAsStateWithLifecycle(
            initialValue = TunnelState.Disconnected()
        )
    val lockdownMode by localSettings.lockdownMode.collectAsStateWithLifecycle()
    val blockNotice = loginBlockNotice(tunnelState, lockdownMode)
    // The wallet left because the API answered that its account moved to another phrase.
    val accountClosed by koinInject<DeviceRepository>().accountClosed.collectAsStateWithLifecycle()

    // Used only when hardware-bound keystore auth is enabled: the encrypt step
    // at wallet create/import is gated by a CryptoObject prompt. With the flag
    // off the authorizer is ignored, so no prompt appears at creation.
    val activity = LocalContext.current as FragmentActivity
    val authorizer = remember(activity) { BiometricPromptAuthorizer(activity) }

    // Only the mode is saveable: the phrase itself lives in the ViewModel,
    // which survives a rotation without writing the secret to the
    // system-managed saved-state Bundle.
    var importMode by rememberSaveable { mutableStateOf(false) }
    var inlineError by remember { mutableStateOf<String?>(null) }
    var confirmOverwrite by remember { mutableStateOf(false) }

    val wrongWordCountError = stringResource(R.string.wallet_import_error_word_count)
    val invalidPhraseError = stringResource(R.string.wallet_import_error_invalid)
    val importFailedError = stringResource(R.string.wallet_import_error_failed)
    val createFailedError = stringResource(R.string.wallet_create_error)

    LaunchedEffect(Unit) {
        vm.events.collect { event ->
            when (event) {
                is WarrenWalletEvent.BackupGeneratedMnemonic -> onWalletCreated(event.mnemonic)
                WarrenWalletEvent.WalletReady -> onWalletReady()
                is WarrenWalletEvent.Error ->
                    inlineError =
                        when (event.reason) {
                            WalletErrorReason.WrongWordCount -> wrongWordCountError
                            WalletErrorReason.InvalidPhrase -> invalidPhraseError
                            WalletErrorReason.CreateFailed -> createFailedError
                            WalletErrorReason.ImportFailed -> importFailedError
                        }
            }
        }
    }

    val leaveImportMode = {
        importMode = false
        inlineError = null
    }
    // The in-page Back button and the system back must do the same thing: this
    // screen is normally the only back-stack entry, so an unhandled system back
    // quits the app in the middle of typing a recovery phrase.
    BackHandler(enabled = importMode) { leaveImportMode() }

    // Creating over an existing wallet silently replaces an identity whose
    // phrase may never have been written down, and which may already hold
    // credit. Desktop cannot reach this screen with a wallet present.
    val walletPresent = state !is WalletState.Absent
    val startCreate = {
        inlineError = null
        if (walletPresent) confirmOverwrite = true else vm.createWallet(authorizer)
    }

    WarrenWalletLoginContent(
        importMode = importMode,
        importPhrase = importPhrase,
        inlineError = inlineError,
        busy = busy,
        blockNotice = blockNotice,
        accountClosedNotice = accountClosedNotice(accountClosed),
        onImportPhraseChange = { phrase ->
            vm.setImportPhrase(phrase)
            inlineError = null
        },
        onImport = { vm.importWallet(authorizer) },
        onLeaveImportMode = leaveImportMode,
        onEnterImportMode = {
            inlineError = null
            importMode = true
        },
        onCreate = startCreate,
        onUnblock = {
            // Disabling lockdown alone leaves the blackhole up until the adapter
            // acts; the release is the disconnect, exactly as desktop's `unlock`.
            if (blockNotice == LoginBlockNotice.LockdownMode) {
                localSettings.setLockdownMode(false)
            }
            disconnectInvoker.disconnect()
        },
        modifier = modifier,
        onSettingsClicked = onSettingsClicked,
        invalidWordPosition = invalidWordPosition,
        onPhraseFieldFocusChange = vm::setPhraseFieldFocused,
    )

    if (confirmOverwrite) {
        NegativeConfirmationDialog(
            message = stringResource(R.string.wallet_create_overwrite_confirm),
            confirmationText = stringResource(R.string.wallet_create_overwrite_action),
            onConfirm = {
                confirmOverwrite = false
                vm.createWallet(authorizer)
            },
            onBack = { confirmOverwrite = false },
        )
    }
}

/**
 * The login screen without its wallet plumbing: the two entry choices, or the import step once
 * the user says they hold a phrase. It takes its state as plain values so a device test can render
 * the import step with a phrase of either length.
 */
@Composable
fun WarrenWalletLoginContent(
    importMode: Boolean,
    importPhrase: String,
    inlineError: String?,
    busy: Boolean,
    blockNotice: LoginBlockNotice?,
    @StringRes accountClosedNotice: Int? = null,
    onImportPhraseChange: (String) -> Unit,
    onImport: () -> Unit,
    onLeaveImportMode: () -> Unit,
    onEnterImportMode: () -> Unit,
    onCreate: () -> Unit,
    onUnblock: () -> Unit,
    modifier: Modifier = Modifier,
    onSettingsClicked: (() -> Unit)? = null,
    invalidWordPosition: Int? = null,
    onPhraseFieldFocusChange: (Boolean) -> Unit = {},
) {
    val scrollState = remember(importMode) { ScrollState(0) }
    PhraseScreenTypography {
        ScaffoldWithTopBar(
            // The import step pins its action above the keyboard; this scaffold does not pad for
            // it on its own.
            modifier = modifier.imePadding(),
            topBarColor = MaterialTheme.colorScheme.surface,
            onSettingsClicked = onSettingsClicked,
            onAccountClicked = null,
            bottomBar = {
                if (importMode) {
                    PhraseScreenFooter(scrollState) {
                        VariantButton(
                            modifier = Modifier.fillMaxWidth(),
                            onClick = onImport,
                            text = stringResource(R.string.wallet_import_cta),
                            isEnabled =
                                isMnemonicWordCount(countMnemonicWords(importPhrase)) &&
                                    invalidWordPosition == null,
                            isLoading = busy,
                            maxLines = Int.MAX_VALUE,
                        )
                    }
                }
            },
        ) { pv ->
            Column(
                modifier =
                    Modifier.fillMaxSize()
                        .background(MaterialTheme.colorScheme.surface)
                        .padding(pv)
                        .verticalScroll(scrollState)
                        .padding(
                            start = Dimens.sideMargin,
                            end = Dimens.sideMargin,
                            top = Dimens.screenTopMargin,
                            bottom = Dimens.screenBottomMargin,
                        ),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(Dimens.mediumPadding),
            ) {
                if (importMode) {
                    ImportStep(
                        phrase = importPhrase,
                        onPhraseChange = onImportPhraseChange,
                        invalidWordPosition = invalidWordPosition,
                        onFocusChange = onPhraseFieldFocusChange,
                        inlineError = inlineError,
                        busy = busy,
                        onBack = onLeaveImportMode,
                    )
                } else {
                    if (blockNotice != null) {
                        BlockMessage(notice = blockNotice, onUnblock = onUnblock)
                    }
                    EntryStep(
                        accountClosedNotice = accountClosedNotice,
                        inlineError = inlineError,
                        busy = busy,
                        onCreate = onCreate,
                        onImport = onEnterImportMode,
                    )
                }
            }
        }
    }
}

/** The field that takes a recovery phrase of either length, and what a phrase with no account does. */
@Composable
private fun ImportStep(
    phrase: String,
    onPhraseChange: (String) -> Unit,
    invalidWordPosition: Int?,
    onFocusChange: (Boolean) -> Unit,
    inlineError: String?,
    busy: Boolean,
    onBack: () -> Unit,
) {
    // The phrase being entered is on screen; block screenshots and Recents.
    SecureScreenWhileInView()
    Text(
        text = stringResource(R.string.wallet_import_title),
        style = MaterialTheme.typography.headlineSmall,
        color = MaterialTheme.colorScheme.onSurface,
        textAlign = TextAlign.Center,
    )
    Text(
        text = stringResource(R.string.wallet_login_import_prompt),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
    Text(
        text = stringResource(R.string.wallet_import_new_account_hint),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )

    MnemonicInput(
        phrase = phrase,
        onPhraseChange = onPhraseChange,
        invalidWordPosition = invalidWordPosition,
        onFocusChange = onFocusChange,
    )
    InlineError(inlineError)

    // The way back stays with the content: the footer holds the way on.
    PrimaryTextButton(onClick = onBack, text = stringResource(R.string.back), isEnabled = !busy)
}

/** The non-custodial explanation and the two ways in: a new wallet, or a phrase already held. */
@Composable
private fun EntryStep(
    @StringRes accountClosedNotice: Int?,
    inlineError: String?,
    busy: Boolean,
    onCreate: () -> Unit,
    onImport: () -> Unit,
) {
    Text(
        text = stringResource(R.string.wallet_login_title),
        style = MaterialTheme.typography.headlineSmall,
        color = MaterialTheme.colorScheme.onSurface,
        textAlign = TextAlign.Center,
    )
    if (accountClosedNotice != null) {
        Text(
            text = stringResource(accountClosedNotice),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurface,
            textAlign = TextAlign.Center,
        )
    }
    Text(
        text = stringResource(R.string.wallet_login_subtitle),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        textAlign = TextAlign.Center,
    )
    InlineError(inlineError)

    Column(
        modifier = Modifier.fillMaxWidth().padding(top = Dimens.mediumPadding),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(Dimens.buttonSpacing),
    ) {
        VariantButton(
            modifier = Modifier.fillMaxWidth(),
            onClick = onCreate,
            text = stringResource(R.string.wallet_create_cta),
            isLoading = busy,
        )
        PrimaryButton(
            modifier = Modifier.fillMaxWidth(),
            onClick = onImport,
            text = stringResource(R.string.wallet_import_entry_cta),
            isEnabled = !busy,
            maxLines = ENTRY_LABEL_MAX_LINES,
        )
    }
}

// "I already have a recovery phrase" is wider than the label of a button on a phone 360 dp wide
// in German, Danish and Norwegian, where one line would end in an ellipsis.
private const val ENTRY_LABEL_MAX_LINES = 2

/** Desktop `BlockMessage`: title, cause, and the one destructive action that releases traffic. */
@Composable
private fun BlockMessage(notice: LoginBlockNotice, onUnblock: () -> Unit) {
    val message =
        when (notice) {
            LoginBlockNotice.LockdownMode ->
                stringResource(
                    R.string.login_blocking_lockdown,
                    stringResource(R.string.tunnel_lockdown_mode_title),
                )
            LoginBlockNotice.KillSwitch -> stringResource(R.string.login_blocking_kill_switch)
        }
    Column(
        modifier = Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(Dimens.smallPadding),
    ) {
        Text(
            text = stringResource(R.string.blocking_internet),
            style = MaterialTheme.typography.titleMedium,
            color = MaterialTheme.colorScheme.error,
            textAlign = TextAlign.Center,
        )
        Text(
            text =
                HtmlCompat.fromHtml(message, HtmlCompat.FROM_HTML_MODE_COMPACT)
                    .toAnnotatedString(boldSpanStyle = SpanStyle(fontWeight = FontWeight.Bold)),
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
            textAlign = TextAlign.Center,
        )
        NegativeButton(
            modifier = Modifier.fillMaxWidth(),
            onClick = onUnblock,
            text =
                stringResource(
                    if (notice == LoginBlockNotice.LockdownMode) R.string.disable
                    else R.string.unblock
                ),
        )
    }
}

/** Error line plus the help-page link desktop shows under every login error. */
@Composable
private fun InlineError(message: String?) {
    message ?: return
    Text(
        text = message,
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.error,
        textAlign = TextAlign.Center,
    )
    WarrenHelpLink()
}
