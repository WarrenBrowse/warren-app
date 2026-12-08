package com.warrenbrowse.vpn.feature.login.impl

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.fragment.app.FragmentActivity
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.warrenbrowse.vpn.common.compose.SecureScreenWhileInView
import com.warrenbrowse.vpn.lib.ui.component.ScaffoldWithSmallTopBar
import com.warrenbrowse.vpn.lib.ui.component.WarrenHelpLink
import com.warrenbrowse.vpn.lib.ui.component.button.NavigateBackIconButton
import com.warrenbrowse.vpn.lib.ui.component.dialog.NegativeConfirmationDialog
import com.warrenbrowse.vpn.lib.ui.component.wallet.BiometricPromptAuthorizer
import com.warrenbrowse.vpn.lib.ui.component.wallet.MnemonicInput
import com.warrenbrowse.vpn.lib.ui.component.wallet.PhraseScreenFooter
import com.warrenbrowse.vpn.lib.ui.component.wallet.PhraseScreenTypography
import com.warrenbrowse.vpn.lib.ui.component.wallet.countMnemonicWords
import com.warrenbrowse.vpn.lib.ui.component.wallet.isMnemonicWordCount
import com.warrenbrowse.vpn.lib.ui.designsystem.VariantButton
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import org.koin.androidx.compose.koinViewModel

/**
 * Restore another wallet from its recovery phrase without erasing the current
 * one first (desktop `RestoreMnemonicView`, pushed from the keys view).
 *
 * The import overwrites the persisted wallet, so it goes through an explicit
 * confirmation: unlike the login screen, the user reaching this screen already
 * holds an identity that only its own phrase can bring back.
 */
@Composable
fun WarrenRestoreMnemonicScreen(
    onRestored: () -> Unit,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    vm: WarrenWalletViewModel = koinViewModel(),
) {
    val activity = LocalContext.current as FragmentActivity
    val authorizer = remember(activity) { BiometricPromptAuthorizer(activity) }

    val busy by vm.busy.collectAsStateWithLifecycle()
    val phrase by vm.importPhrase.collectAsStateWithLifecycle()
    val invalidWordPosition by vm.invalidWordPosition.collectAsStateWithLifecycle()
    var inlineError by remember { mutableStateOf<String?>(null) }

    val wrongWordCountError = stringResource(R.string.wallet_import_error_word_count)
    val invalidPhraseError = stringResource(R.string.wallet_import_error_invalid)
    val importFailedError = stringResource(R.string.wallet_import_error_failed)
    val createFailedError = stringResource(R.string.wallet_create_error)

    LaunchedEffect(Unit) {
        vm.events.collect { event ->
            when (event) {
                WarrenWalletEvent.WalletReady -> onRestored()
                is WarrenWalletEvent.Error ->
                    inlineError =
                        when (event.reason) {
                            WalletErrorReason.WrongWordCount -> wrongWordCountError
                            WalletErrorReason.InvalidPhrase -> invalidPhraseError
                            WalletErrorReason.CreateFailed -> createFailedError
                            WalletErrorReason.ImportFailed -> importFailedError
                        }
                // This screen never mints a wallet.
                is WarrenWalletEvent.BackupGeneratedMnemonic -> Unit
            }
        }
    }

    // The phrase being typed is on screen; block screenshots and Recents.
    SecureScreenWhileInView()

    WarrenRestoreMnemonicContent(
        phrase = phrase,
        onPhraseChange = {
            vm.setImportPhrase(it)
            inlineError = null
        },
        inlineError = inlineError,
        busy = busy,
        onImport = { vm.importWallet(authorizer) },
        onNavigateBack = onNavigateBack,
        modifier = modifier,
        invalidWordPosition = invalidWordPosition,
        onPhraseFieldFocusChange = vm::setPhraseFieldFocused,
    )
}

/**
 * The restore step without its wallet plumbing, so a device test can render it with a phrase of
 * either length. The import replaces the wallet in place, hence the confirmation before
 * [onImport].
 */
@Composable
fun WarrenRestoreMnemonicContent(
    phrase: String,
    onPhraseChange: (String) -> Unit,
    inlineError: String?,
    busy: Boolean,
    onImport: () -> Unit,
    onNavigateBack: () -> Unit,
    modifier: Modifier = Modifier,
    invalidWordPosition: Int? = null,
    onPhraseFieldFocusChange: (Boolean) -> Unit = {},
) {
    var confirmOverwrite by remember { mutableStateOf(false) }
    val scrollState = rememberScrollState()

    PhraseScreenTypography {
        ScaffoldWithSmallTopBar(
            modifier = modifier,
            appBarTitle = stringResource(R.string.wallet_import_title),
            navigationIcon = { NavigateBackIconButton(onNavigateBack = onNavigateBack) },
            wrapTitle = true,
            bottomBar = {
                PhraseScreenFooter(scrollState) {
                    VariantButton(
                        modifier = Modifier.fillMaxWidth(),
                        onClick = { confirmOverwrite = true },
                        text = stringResource(R.string.wallet_import_cta),
                        isEnabled =
                            isMnemonicWordCount(countMnemonicWords(phrase)) &&
                                invalidWordPosition == null,
                        isLoading = busy,
                        maxLines = Int.MAX_VALUE,
                    )
                }
            },
        ) { scaffoldModifier ->
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .then(scaffoldModifier)
                    .background(MaterialTheme.colorScheme.surface)
                    .verticalScroll(scrollState)
                    .padding(
                        start = Dimens.sideMargin,
                        end = Dimens.sideMargin,
                        top = Dimens.screenTopMargin,
                        bottom = Dimens.screenBottomMargin,
                    ),
                verticalArrangement = Arrangement.spacedBy(Dimens.mediumPadding),
            ) {
                RestoreForm(
                    phrase = phrase,
                    onPhraseChange = onPhraseChange,
                    invalidWordPosition = invalidWordPosition,
                    onFocusChange = onPhraseFieldFocusChange,
                    inlineError = inlineError,
                )
            }
        }

        if (confirmOverwrite) {
            NegativeConfirmationDialog(
                message = stringResource(R.string.wallet_restore_overwrite_confirm),
                confirmationText = stringResource(R.string.wallet_import_cta),
                onConfirm = {
                    confirmOverwrite = false
                    onImport()
                },
                onBack = { confirmOverwrite = false },
            )
        }
    }
}

@Composable
private fun RestoreForm(
    phrase: String,
    onPhraseChange: (String) -> Unit,
    invalidWordPosition: Int?,
    onFocusChange: (Boolean) -> Unit,
    inlineError: String?,
) {
    Text(
        text = stringResource(R.string.wallet_login_import_prompt),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )
    Text(
        text = stringResource(R.string.wallet_import_new_account_hint),
        style = MaterialTheme.typography.bodyMedium,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
    )

    MnemonicInput(
        phrase = phrase,
        onPhraseChange = onPhraseChange,
        invalidWordPosition = invalidWordPosition,
        onFocusChange = onFocusChange,
    )

    inlineError?.let { message ->
        Text(
            text = message,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.error,
        )
        WarrenHelpLink()
    }
}
