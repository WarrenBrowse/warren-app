package com.warrenbrowse.vpn.lib.ui.component

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The app speaks to the user in one register: every German string says Sie, as the desktop and iOS
 * catalogs do. A du on the forum or troubleshooting screens beside a Sie on the phrase screens
 * reads as two apps, and the onboarding alone kept one register until 2026-12-10 while 90 other
 * strings still said du.
 */
class GermanCopyTest {
    @Test
    fun `every German string addresses the user as Sie`() {
        val german = catalogTexts("values-de")

        val informal =
            german.filter { (_, text) -> INFORMAL_GERMAN.containsMatchIn(text) }.map { it.first }

        assertTrue(german.size >= MIN_GERMAN_STRINGS, "${german.size} strings read")
        assertEquals(emptyList<String>(), informal)
    }

    private companion object {
        const val MIN_GERMAN_STRINGS = 700

        /**
         * The informal pronouns, the verb forms that go with du, and the informal imperatives the
         * German catalogs of the three platforms have used, the same list as the desktop and iOS
         * tests. Each imperative is a form no string needs in another sense, which is why the noun
         * Versuche is told apart by the "es" of "versuche es erneut". The boundaries are Unicode
         * letters: Java's `\b` counts ASCII letters only, and misses "Überprüfe" or "Öffne".
         */
        val INFORMAL_GERMAN =
            Regex(
                """(?<!\p{L})(""" +
                    """du|dich|dir|dein|deine|deinen|deinem|deiner|deines|""" +
                    """euch|euer|eure|euren|eurem|eurer|eures|""" +
                    """hast|bist|kannst|willst|musst|möchtest|""" +
                    """gib|tippe|speichere|bestätige|versuche es|prüfe|überprüfe|schreibe|""" +
                    """schreib|bewahre|wähle|verbinde|leite|richte|kaufe|starte|aktiviere|""" +
                    """aktualisiere|öffne|melde|warte|wende|lies|kopiere|entferne|schalte|""" +
                    """trenne|erreiche|sende|fordere|setze|lege|lehne|begrenze|beginne|""" +
                    """erfahre|werde|nutze|wechsle|lass|löse|klicke|drücke|ändere|füge|""" +
                    """probiere|vergiss""" +
                    """)(?!\p{L})""",
                RegexOption.IGNORE_CASE,
            )
    }
}
