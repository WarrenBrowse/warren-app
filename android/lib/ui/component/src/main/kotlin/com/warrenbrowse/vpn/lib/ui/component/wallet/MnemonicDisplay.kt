package com.warrenbrowse.vpn.lib.ui.component.wallet

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.isSensitiveData
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.Hyphens
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.warrenbrowse.vpn.lib.ui.resource.R

/**
 * Read-only display of a BIP39 mnemonic.
 *
 * By default the phrase is blurred and the user taps to reveal (defeats
 * clipboard-scraping/over-the-shoulder leaks). Pass [alwaysRevealed] = true to show it unblurred
 * from the start (the backup screen, which mirrors the desktop where the phrase is always visible
 * alongside a copy action).
 *
 * The phrase is drawn as a grid of numbered word cards that serves both lengths: two columns for 12
 * words, three tighter ones for 24, and fewer where the screen or the font would break a word (see
 * [mnemonicGridColumns]).
 *
 * Caller responsibilities:
 * - The `phrase` parameter is the cleartext mnemonic and must only be supplied just-in-time after
 *   `WalletRepository.unlock()`. Once this composable exits scope the reference goes away.
 * - Wrap a navigation-onBack handler that re-locks the wallet (set `WalletState` back to `Locked`)
 *   so the mnemonic does not leak into a paused Activity.
 */
@Composable
fun MnemonicDisplay(
    phrase: String,
    modifier: Modifier = Modifier,
    alwaysRevealed: Boolean = false,
) {
    var revealed by remember { mutableStateOf(alwaysRevealed) }
    val words = remember(phrase, revealed) { mnemonicWordsShown(phrase, revealed) }
    // The grid is sized on the phrase itself, so revealing it moves no cell.
    val sizedOn = remember(phrase) { mnemonicWordsShown(phrase, revealed = true) }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (!alwaysRevealed) {
            Text(
                text =
                    stringResource(
                        if (revealed) R.string.wallet_mnemonic_hide_hint
                        else R.string.wallet_mnemonic_reveal_hint,
                    ),
                style = MaterialTheme.typography.bodyMedium,
                textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth(),
            )
        }
        Box(
            modifier =
                Modifier.fillMaxWidth()
                    .then(
                        if (alwaysRevealed) Modifier
                        else Modifier.clickable { revealed = !revealed },
                    ),
        ) {
            MnemonicGrid(
                words = words,
                sizedOn = sizedOn,
                modifier =
                    Modifier
                        // Keep the recovery words out of the accessibility tree and
                        // screenshots taken by services that honor sensitivity.
                        .semantics { isSensitiveData = true }
                        .then(if (revealed) Modifier else Modifier.blur(BLUR_RADIUS_DP.dp)),
            )
        }
    }
}

@Composable
private fun MnemonicGrid(
    words: List<String>,
    sizedOn: List<String>,
    modifier: Modifier = Modifier,
) {
    val compact = words.size > MNEMONIC_WORD_COUNTS.first()
    val metrics = if (compact) GridMetrics.Compact else GridMetrics.Regular
    // A hyphen inside a word of the phrase would be copied onto the paper with it.
    val wordStyle =
        MaterialTheme.typography.bodyMedium.copy(hyphens = Hyphens.None).let {
            if (compact) it.copy(fontSize = COMPACT_WORD_SP.sp, letterSpacing = 0.sp) else it
        }
    // A number followed by a period holds no letter, so in a right-to-left language it would
    // take the direction of the layout and read ".1".
    val indexStyle =
        MaterialTheme.typography.labelMedium.copy(textDirection = TextDirection.Ltr).let {
            if (compact) it.copy(letterSpacing = 0.sp) else it
        }
    val measurer = rememberTextMeasurer()
    val density = LocalDensity.current

    BoxWithConstraints(modifier = modifier.fillMaxWidth()) {
        val availablePx = constraints.maxWidth
        val columns =
            remember(sizedOn, availablePx, wordStyle, indexStyle, density, metrics) {
                val widestWordPx = sizedOn.maxOf { measurer.measure(it, wordStyle).size.width }
                // The last number is not always the widest one: a 0 can be wider than a 4.
                val widestIndexPx =
                    (1..sizedOn.size).maxOf { measurer.measure("$it.", indexStyle).size.width }
                val chromePx =
                    with(density) { (metrics.horizontalPadding * 2 + metrics.indexGap).roundToPx() }
                mnemonicGridColumns(
                    wordCount = sizedOn.size,
                    availablePx = availablePx,
                    widestCellPx = widestWordPx + widestIndexPx + chromePx,
                    gapPx = with(density) { metrics.columnGap.roundToPx() },
                )
            }

        Column(
            modifier = Modifier.fillMaxWidth().testTag(MNEMONIC_GRID_TEST_TAG),
            verticalArrangement = Arrangement.spacedBy(metrics.rowGap),
        ) {
            words.chunked(columns).forEachIndexed { row, rowWords ->
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(metrics.columnGap),
                ) {
                    rowWords.forEachIndexed { column, word ->
                        MnemonicWord(
                            position = row * columns + column + 1,
                            word = word,
                            metrics = metrics,
                            indexStyle = indexStyle,
                            wordStyle = wordStyle,
                            modifier = Modifier.weight(1f),
                        )
                    }
                    // A last row with fewer words keeps the cells of the rows above it.
                    repeat(columns - rowWords.size) { Spacer(Modifier.weight(1f)) }
                }
            }
        }
    }
}

@Composable
private fun MnemonicWord(
    position: Int,
    word: String,
    metrics: GridMetrics,
    indexStyle: TextStyle,
    wordStyle: TextStyle,
    modifier: Modifier = Modifier,
) {
    Surface(
        modifier = modifier.testTag(MNEMONIC_WORD_TEST_TAG),
        shape = RoundedCornerShape(WORD_CORNER_DP.dp),
        color = MaterialTheme.colorScheme.surfaceVariant,
    ) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(metrics.cellPadding),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "$position.",
                style = indexStyle,
                modifier = Modifier.padding(end = metrics.indexGap),
            )
            Text(text = word, style = wordStyle)
        }
    }
}

/**
 * The spacing of the grid. The regular one is the spacing a 12-word phrase has always had. The
 * compact one, with [COMPACT_WORD_SP] and no letter spacing, is what lets three columns hold the
 * widest words of the list ("mushroom", "remember") side by side on a phone 360 dp wide, so that a
 * 24-word grid is no taller than the 12-word one.
 */
private enum class GridMetrics(
    val columnGap: Dp,
    val rowGap: Dp,
    val horizontalPadding: Dp,
    val verticalPadding: Dp,
    val indexGap: Dp,
) {
    Regular(
        columnGap = 8.dp,
        rowGap = 16.dp,
        horizontalPadding = 12.dp,
        verticalPadding = 12.dp,
        indexGap = 8.dp,
    ),
    Compact(
        columnGap = 6.dp,
        rowGap = 6.dp,
        horizontalPadding = 6.dp,
        verticalPadding = 8.dp,
        indexGap = 4.dp,
    );

    val cellPadding: PaddingValues
        get() = PaddingValues(horizontal = horizontalPadding, vertical = verticalPadding)
}

private const val COMPACT_WORD_SP = 13

const val MNEMONIC_GRID_TEST_TAG = "mnemonic_grid_test_tag"
const val MNEMONIC_WORD_TEST_TAG = "mnemonic_word_test_tag"

/**
 * The words the grid draws: the phrase once revealed, the same placeholder in every cell before.
 * The blur alone is not enough, since Compose ignores it before Android 12 and the words would then
 * be readable without a tap.
 */
internal fun mnemonicWordsShown(phrase: String, revealed: Boolean): List<String> {
    val words = phrase.trim().split(' ')
    return if (revealed) words else List(words.size) { HIDDEN_WORD }
}

private const val HIDDEN_WORD = "••••••"
private const val BLUR_RADIUS_DP = 12
private const val WORD_CORNER_DP = 8
