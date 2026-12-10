package com.warrenbrowse.vpn.lib.ui.component.wallet

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.isSensitiveData
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.Hyphens
import androidx.compose.ui.unit.dp
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.WarrenFonts
import java.text.Normalizer

/**
 * BIP39 mnemonic input, for a phrase of either length.
 *
 * Single paste-friendly multi-line field that mirrors the desktop `MnemonicTextarea`: the user
 * pastes or types the whole phrase separated by spaces and a live word counter gives BIP39-validity
 * feedback. This replaces the previous per-word grid, where focus did not reliably advance between
 * cells and a pasted phrase landed entirely in the first box.
 *
 * The daemon performs the real wordlist + checksum validation (`WarrenJni.importMnemonic`); the
 * counter is UI feedback only.
 *
 * The field is controlled: [phrase] is the single source of truth and [onPhraseChange] hands back
 * the text verbatim, so what the caller enables its CTA on is always what is on screen.
 * Canonicalize with [normalizeMnemonic] before handing the phrase to the daemon, never on the way
 * in: trimming while the user types would swallow the space between two words.
 */
@Composable
fun MnemonicInput(
    phrase: String,
    onPhraseChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    invalidWordPosition: Int? = null,
    onFocusChange: (Boolean) -> Unit = {},
) {
    val count = remember(phrase) { countMnemonicWords(phrase) }
    // The message appears while the keyboard is up, under a field that already fills the room
    // left: brought into view, it is read; left below, the user sees a red frame and no word named.
    val messageInView = remember { BringIntoViewRequester() }
    LaunchedEffect(invalidWordPosition) {
        if (invalidWordPosition != null) {
            withFrameNanos {}
            messageInView.bringIntoView()
        }
    }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        OutlinedTextField(
            value = phrase,
            onValueChange = onPhraseChange,
            modifier =
                Modifier.fillMaxWidth()
                    .onFocusChanged { onFocusChange(it.isFocused) }
                    // Keep the typed phrase out of the accessibility tree and
                    // sensitivity-honoring screenshots.
                    .semantics { isSensitiveData = true },
            isError = invalidWordPosition != null,
            placeholder = { Text(stringResource(R.string.wallet_import_placeholder)) },
            // A hyphen inside a word of the phrase would read as part of it.
            textStyle =
                MaterialTheme.typography.bodyLarge.copy(
                    fontFamily = WarrenFonts.mono,
                    hyphens = Hyphens.None,
                ),
            minLines = 3,
            maxLines = PHRASE_FIELD_MAX_LINES,
            keyboardOptions =
                KeyboardOptions(
                    capitalization = KeyboardCapitalization.None,
                    autoCorrectEnabled = false,
                    // A password field: keyboards neither suggest nor learn what is
                    // typed into one, and a phrase must not end up in a dictionary.
                    // The words stay visible, with no visual transformation.
                    keyboardType = KeyboardType.Password,
                    imeAction = ImeAction.Done,
                ),
        )
        Text(
            text =
                stringResource(R.string.wallet_import_word_count, count, mnemonicWordTarget(count)),
            modifier = Modifier.testTag(MNEMONIC_WORD_COUNT_TEST_TAG),
            style = MaterialTheme.typography.labelMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        if (invalidWordPosition != null) {
            Text(
                text =
                    stringResource(R.string.wallet_import_error_unknown_word, invalidWordPosition),
                modifier =
                    Modifier.bringIntoViewRequester(messageInView).semantics {
                        liveRegion = LiveRegionMode.Polite
                    },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.error,
            )
        }
    }
}

/** Number of whitespace-separated words in [input]. */
fun countMnemonicWords(input: String): Int =
    input.trim().split(WHITESPACE).count { it.isNotEmpty() }

/**
 * Canonicalizes a pasted BIP39 phrase before handing it to the daemon: trims, lowercases, and
 * collapses runs of whitespace to single spaces. Mirrors the desktop `normalizeMnemonic` so both
 * clients accept identical input.
 */
fun normalizeMnemonic(input: String): String =
    input.trim().lowercase().split(WHITESPACE).filter { it.isNotEmpty() }.joinToString(" ")

const val MNEMONIC_WORD_COUNT_TEST_TAG = "mnemonic_word_count_test_tag"

// A 24-word phrase of the longest words takes twelve lines of this font on a phone 320 dp wide.
// The field grows to show all of it: a phrase scrolled out of its own field cannot be checked
// against the paper it is copied from.
private const val PHRASE_FIELD_MAX_LINES = 12

private val WHITESPACE = Regex("\\s+")

/**
 * The 1-based position of the first complete word of [input] that is no phrase word, or null.
 *
 * A word is complete once whitespace follows it, or once the field has lost focus. The word being
 * typed is never flagged: every prefix of "abandon" is no word, and the field would turn red at
 * each keystroke. [isPhraseWord] is asked the word lowercased and NFKD-normalized, the form the
 * engine's reader compares against the wordlists.
 */
fun firstInvalidPhraseWord(
    input: String,
    fieldFocused: Boolean,
    isPhraseWord: (String) -> Boolean,
): Int? {
    val words = input.split(WHITESPACE).filter { it.isNotEmpty() }
    val beingTyped = fieldFocused && words.isNotEmpty() && !input.last().isWhitespace()
    val complete = if (beingTyped) words.dropLast(1) else words
    val invalid = complete.indexOfFirst {
        !isPhraseWord(Normalizer.normalize(it.lowercase(), Normalizer.Form.NFKD))
    }
    return if (invalid < 0) null else invalid + 1
}
