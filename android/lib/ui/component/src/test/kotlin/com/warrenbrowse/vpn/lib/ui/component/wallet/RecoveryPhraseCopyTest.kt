package com.warrenbrowse.vpn.lib.ui.component.wallet

import com.warrenbrowse.vpn.lib.ui.component.INFORMAL_GERMAN
import com.warrenbrowse.vpn.lib.ui.component.catalogStrings
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/**
 * The screens that show or take a recovery phrase speak to the user in one voice: one register in
 * German and one name for the phrase in Traditional Chinese and in Japanese, the ones the three
 * clients share.
 */
class RecoveryPhraseCopyTest {
    @Test
    fun `every German string of the phrase screens addresses the user as Sie`() {
        val informal =
            phraseStrings("values-de")
                .filter { (_, text) -> INFORMAL_GERMAN.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertEquals(emptyList<String>(), informal)
    }

    @Test
    fun `every Traditional Chinese string names the recovery phrase 復原短語`() {
        val otherNames =
            catalogStrings("values-zh-rTW")
                .filter { (_, text) -> OTHER_ZH_HANT_NAMES.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertEquals(emptyList<String>(), otherNames)
    }

    @Test
    fun `every Japanese string names the recovery phrase リカバリーフレーズ`() {
        val otherNames =
            catalogStrings("values-ja")
                .filter { (_, text) -> OTHER_JA_NAMES.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertEquals(emptyList<String>(), otherNames)
    }

    private fun phraseStrings(values: String): List<Pair<String, String>> =
        catalogStrings(values).filter { (name, _) ->
            name.startsWith("wallet_") || name in PHRASE_STRINGS
        }

    private companion object {
        // The strings outside the wallet_ prefix that a phrase screen or its dialogs show.
        val PHRASE_STRINGS =
            setOf(
                "account_backup_my_phrase",
                "account_erase_body_backup",
                "account_erase_body_device",
                "onboarding_prop_keys_body",
            )

        // 片語 alone is the other name in use, 助記詞 the technical one, and 復原字詞 says "words".
        val OTHER_ZH_HANT_NAMES = Regex("片語|助記詞|復原字詞")

        // 復元フレーズ is the name that crept in beside リカバリーフレーズ, the one the desktop and
        // iOS catalogs use throughout; the others are its spellings and synonyms.
        val OTHER_JA_NAMES = Regex("復元フレーズ|リカバリフレーズ|回復フレーズ|シードフレーズ")
    }
}
