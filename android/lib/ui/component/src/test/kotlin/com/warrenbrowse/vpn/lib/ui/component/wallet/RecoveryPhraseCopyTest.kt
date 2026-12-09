package com.warrenbrowse.vpn.lib.ui.component.wallet

import java.io.File
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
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
            strings("values-zh-rTW")
                .filter { (_, text) -> OTHER_ZH_HANT_NAMES.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertEquals(emptyList<String>(), otherNames)
    }

    @Test
    fun `every Japanese string names the recovery phrase リカバリーフレーズ`() {
        val otherNames =
            strings("values-ja")
                .filter { (_, text) -> OTHER_JA_NAMES.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertEquals(emptyList<String>(), otherNames)
    }

    private fun phraseStrings(values: String): List<Pair<String, String>> =
        strings(values).filter { (name, _) -> name.startsWith("wallet_") || name in PHRASE_STRINGS }

    private fun strings(values: String): List<Pair<String, String>> {
        val catalog = File(RESOURCES, "$values/strings.xml")
        assertTrue(catalog.exists(), "the catalog is read from ${catalog.path}")
        return STRING.findAll(catalog.readText())
            .map { it.groupValues[1] to it.groupValues[2] }
            .toList()
    }

    private companion object {
        // Gradle runs a module's unit tests from the module directory.
        const val RESOURCES = "../resource/src/main/res"
        val STRING = Regex("""<string name="([a-z0-9_]+)"[^>]*>([^<]*)</string>""")

        // The strings outside the wallet_ prefix that a phrase screen or its dialogs show.
        val PHRASE_STRINGS =
            setOf(
                "account_backup_my_phrase",
                "account_erase_body_backup",
                "account_erase_body_device",
                "onboarding_prop_keys_body",
            )

        // The informal pronouns, and the informal imperatives these screens would use.
        val INFORMAL_GERMAN =
            Regex(
                """\b(du|dich|dir|dein|deine|deinen|deinem|deiner|deines|gib|tippe|teile|""" +
                    """speichere|bestätige|versuche|sichere|prüfe|überprüfe|schreibe|bewahre)\b""",
                RegexOption.IGNORE_CASE,
            )

        // 片語 alone is the other name in use, 助記詞 the technical one, and 復原字詞 says "words".
        val OTHER_ZH_HANT_NAMES = Regex("片語|助記詞|復原字詞")

        // 復元フレーズ is the name that crept in beside リカバリーフレーズ, the one the desktop and
        // iOS catalogs use throughout; the others are its spellings and synonyms.
        val OTHER_JA_NAMES = Regex("復元フレーズ|リカバリフレーズ|回復フレーズ|シードフレーズ")
    }
}
