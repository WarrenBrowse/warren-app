package com.warrenbrowse.vpn.lib.ui.component.wallet

/**
 * The two lengths a recovery phrase may have. A new wallet is drawn on the longer one and a phrase
 * of either length opens its wallet, so every screen that shows or takes a phrase serves both.
 */
val MNEMONIC_WORD_COUNTS = listOf(12, 24)

fun isMnemonicWordCount(count: Int): Boolean = count in MNEMONIC_WORD_COUNTS

/**
 * The length the counter under a phrase field counts up to: the shorter one until the phrase goes
 * past it, then the longer. One field serves both phrases without asking which one is being typed.
 */
fun mnemonicWordTarget(count: Int): Int =
    MNEMONIC_WORD_COUNTS.firstOrNull { count <= it } ?: MNEMONIC_WORD_COUNTS.last()

/**
 * How many columns the grid of a shown phrase takes: as many as hold its widest word whole, side by
 * side. A 12-word phrase takes two at most, the look it has always had. A longer one takes up to
 * three, so twice the words do not make a screen twice as tall. Either gives up a column on a
 * narrow screen or a large font, down to one, where another column would break a word over two
 * lines.
 */
internal fun mnemonicGridColumns(
    wordCount: Int,
    availablePx: Int,
    widestCellPx: Int,
    gapPx: Int,
): Int {
    val most = if (wordCount > MNEMONIC_WORD_COUNTS.first()) GRID_COLUMNS_WIDE else GRID_COLUMNS
    return (most downTo 1).firstOrNull { columns ->
        widestCellPx * columns + gapPx * (columns - 1) <= availablePx
    } ?: 1
}

private const val GRID_COLUMNS = 2
private const val GRID_COLUMNS_WIDE = 3
