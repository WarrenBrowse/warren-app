package com.warrenbrowse.vpn.lib.ui.component.wallet

import java.io.File
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

// A new wallet is drawn on 24 words and a wallet created on 12 keeps them, so no screen may be
// built for one length.
class MnemonicLengthTest {
    @Test
    fun `a phrase opens at 12 and at 24 words and at no other count`() {
        val counts = listOf(0, 11, 12, 13, 15, 18, 21, 23, 24, 25)

        assertEquals(listOf(12, 24), counts.filter(::isMnemonicWordCount))
    }

    @Test
    fun `the counter counts up to 12 until the phrase goes past it, then to 24`() {
        assertEquals(listOf(12, 12, 12), listOf(0, 5, 12).map(::mnemonicWordTarget))
        assertEquals(listOf(24, 24, 24), listOf(13, 24, 30).map(::mnemonicWordTarget))
    }

    @Test
    fun `a 12-word phrase keeps its two columns however wide the screen`() {
        assertEquals(2, mnemonicGridColumns(12, availablePx = 2000, widestCellPx = 100, gapPx = 8))
    }

    @Test
    fun `a 24-word phrase takes three columns when three of its widest cells fit`() {
        // Three cells of 100 and two gaps of 8 are 316 wide.
        assertEquals(3, mnemonicGridColumns(24, availablePx = 316, widestCellPx = 100, gapPx = 8))
    }

    @Test
    fun `a 24-word phrase falls back to two columns where a third would cut a word`() {
        assertEquals(2, mnemonicGridColumns(24, availablePx = 315, widestCellPx = 100, gapPx = 8))
    }

    @Test
    fun `a phrase of either length falls back to one column where a second would break a word`() {
        // Two cells of 100 and one gap of 8 are 208 wide.
        assertEquals(2, mnemonicGridColumns(12, availablePx = 208, widestCellPx = 100, gapPx = 8))
        assertEquals(1, mnemonicGridColumns(12, availablePx = 207, widestCellPx = 100, gapPx = 8))
        assertEquals(1, mnemonicGridColumns(24, availablePx = 207, widestCellPx = 100, gapPx = 8))
    }

    @Test
    fun `no sentence about the recovery phrase names a single length, in any language`() {
        val offenders =
            catalogs().flatMap { catalog ->
                STRING.findAll(catalog.readText())
                    .filter { it.groupValues[1] in PHRASE_STRINGS }
                    // A sentence may state the two lengths a phrase can have, never one.
                    .filter { namesOneLength(it.groupValues[2]) }
                    .map { "${catalog.parentFile?.name}/${it.groupValues[1]}" }
                    .toList()
            }

        assertEquals(emptyList<String>(), offenders)
    }

    @Test
    fun `every language says that a phrase with no account yet opens one`() {
        val missing =
            catalogs()
                .filterNot { it.readText().contains("\"wallet_import_new_account_hint\"") }
                .map { it.parentFile?.name }

        assertEquals(emptyList<String?>(), missing)
    }

    /** The catalogs that translate the wallet screens: the default one and one per language. */
    private fun catalogs(): List<File> {
        val catalogs =
            File(RESOURCES)
                .listFiles { dir -> dir.isDirectory && dir.name.startsWith("values") }
                .orEmpty()
                .map { File(it, "strings.xml") }
                .filter { it.exists() && it.readText().contains("\"wallet_login_subtitle\"") }
        assertTrue(catalogs.size > 20, "the catalogs are read from $RESOURCES")
        return catalogs
    }

    private fun namesOneLength(text: String): Boolean =
        TWELVE.containsMatchIn(text) != TWENTY_FOUR.containsMatchIn(text)

    private companion object {
        // Gradle runs a module's unit tests from the module directory.
        const val RESOURCES = "../resource/src/main/res"
        val STRING = Regex("""<string name="([a-z0-9_]+)"[^>]*>([^<]*)</string>""")
        val PHRASE_STRINGS =
            setOf(
                "wallet_backup_warning",
                "wallet_backup_body",
                "wallet_login_import_prompt",
                "wallet_login_subtitle",
                "wallet_import_error_word_count",
                "wallet_import_new_account_hint",
                "wallet_import_entry_cta",
                "onboarding_prop_keys_body",
            )
        // Twelve and twenty-four in the digits the catalogs write numbers in: Western,
        // Arabic-Indic, Persian and Burmese.
        val TWELVE = Regex("12|١٢|۱۲|၁၂")
        val TWENTY_FOUR = Regex("24|٢٤|۲۴|၂၄")
    }
}
