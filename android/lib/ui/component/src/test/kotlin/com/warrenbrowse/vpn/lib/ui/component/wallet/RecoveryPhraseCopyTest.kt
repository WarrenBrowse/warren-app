package com.warrenbrowse.vpn.lib.ui.component.wallet

import com.warrenbrowse.vpn.lib.ui.component.catalogStrings
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

/**
 * The recovery phrase has one name in Traditional Chinese and one in Japanese, the ones the three
 * clients share. The German register of these screens is GermanCopyTest's, over the whole catalog.
 */
class RecoveryPhraseCopyTest {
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

    private companion object {
        // 片語 alone is the other name in use, 助記詞 the technical one, and 復原字詞 says "words".
        val OTHER_ZH_HANT_NAMES = Regex("片語|助記詞|復原字詞")

        // 復元フレーズ is the name that crept in beside リカバリーフレーズ, the one the desktop and
        // iOS catalogs use throughout; the others are its spellings and synonyms.
        val OTHER_JA_NAMES = Regex("復元フレーズ|リカバリフレーズ|回復フレーズ|シードフレーズ")
    }
}
