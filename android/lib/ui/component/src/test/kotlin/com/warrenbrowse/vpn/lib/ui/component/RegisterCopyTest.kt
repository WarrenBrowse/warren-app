package com.warrenbrowse.vpn.lib.ui.component

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The app speaks to the user in one register per language, the one the desktop and iOS catalogs use
 * too and the one the phone around the app speaks: German says Sie, Dutch je, Spanish tú, Romanian
 * dumneavoastră and Chinese 您. The strings taken over from upstream and the ones Warren wrote held
 * opposite registers, so a u on one screen sat beside a je on the next and read as two apps, until
 * 2026-12-10.
 */
class RegisterCopyTest {
    @Test
    fun `every German string addresses the user as Sie`() =
        assertOneRegister("values-de", INFORMAL_GERMAN)

    @Test
    fun `every Dutch string addresses the user as je`() =
        assertOneRegister("values-nl", FORMAL_DUTCH)

    @Test
    fun `every Spanish string addresses the user as tu`() =
        assertOneRegister("values-es", FORMAL_SPANISH)

    @Test
    fun `every Romanian string addresses the user as dumneavoastra`() =
        assertOneRegister("values-ro", INFORMAL_ROMANIAN)

    @Test
    fun `every Simplified Chinese string addresses the user as nin`() =
        assertOneRegister("values-zh-rCN", INFORMAL_CHINESE)

    @Test
    fun `every Traditional Chinese string addresses the user as nin`() =
        assertOneRegister("values-zh-rTW", INFORMAL_CHINESE)

    private fun assertOneRegister(values: String, otherRegister: Regex) {
        val texts = catalogTexts(values)
        val offenders =
            texts.filter { (_, text) -> otherRegister.containsMatchIn(text) }.map { it.first }

        assertTrue(texts.size >= MIN_STRINGS, "${texts.size} strings read from $values")
        assertEquals(emptyList<String>(), offenders)
    }

    private companion object {
        const val MIN_STRINGS = 700

        /**
         * Whole words, case aside, each argument a group of `|`-separated forms. The boundaries are
         * Unicode letters: Java's `\b` counts ASCII letters only, and misses "Überprüfe" or "îți".
         */
        fun words(vararg forms: String) =
            Regex("""(?<!\p{L})(${forms.joinToString("|")})(?!\p{L})""", RegexOption.IGNORE_CASE)

        /**
         * The informal pronouns, the verb forms that go with du, and the informal imperatives the
         * German catalogs of the three platforms have used, the same list as the desktop and iOS
         * tests. Each imperative is a form no string needs in another sense, which is why the noun
         * Versuche is told apart by the "es" of "versuche es erneut".
         */
        val INFORMAL_GERMAN =
            words(
                "du|dich|dir|dein|deine|deinen|deinem|deiner|deines",
                "euch|euer|eure|euren|eurem|eurer|eures",
                "hast|bist|kannst|willst|musst|möchtest",
                "gib|tippe|speichere|bestätige|versuche es|prüfe|überprüfe|schreibe|schreib|bewahre",
                "wähle|verbinde|leite|richte|kaufe|starte|aktiviere|aktualisiere|öffne|melde|warte",
                "wende|lies|kopiere|entferne|schalte|trenne|erreiche|sende|fordere|setze|lege|lehne",
                "begrenze|beginne|erfahre|werde|nutze|wechsle|lass|löse|klicke|drücke|ändere|füge",
                "probiere|vergiss",
            )

        /**
         * The formal pronouns: every formal Dutch sentence says u or uw. A u after a number is the
         * hour of the tunnel lifetime labels ("24 u"), which stays.
         */
        val FORMAL_DUTCH =
            Regex("""(?<!\p{L})(?<!\d )(u|uw|uzelf)(?!\p{L})""", RegexOption.IGNORE_CASE)

        /**
         * Usted, and the formal imperatives the Spanish catalogs have used. A bare formal
         * imperative is also a third person subjunctive ("cuando el dispositivo se desconecte",
         * "permite que la aplicación elija"), so the list holds the forms with an attached pronoun,
         * which only an imperative takes, and the few bare ones no string uses in the third person.
         */
        val FORMAL_SPANISH =
            words(
                "usted|ustedes|haga clic|intente|introduzca|pulse|toque",
                "inténtelo|infórmelo|asegúrese|conéctese|desconéctese|reconéctese|póngase",
                "actívelo|desactívelo|habilítelo|deshabilítela|cámbielo|quítelo|déjelo",
                "configúrelo|úselo|corríjalo|anótelas|guárdelas|ciérrela",
            )

        /**
         * The informal pronouns and possessives, the verb forms that go with tu, and the informal
         * imperatives no string needs as a third person: "încearcă" alone is also what Warren does
         * ("Warren încearcă în continuare").
         */
        val INFORMAL_ROMANIAN =
            words(
                "tu|te|ți|îți|ție|tău|ta|tale|tăi|poți|vrei|ești|fii|introdu",
                "încearcă din nou|verifică conexiunea",
            )

        /** 你 is the familiar you; the polite one is 您. */
        val INFORMAL_CHINESE = Regex("你")
    }
}
