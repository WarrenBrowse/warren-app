package com.warrenbrowse.vpn.lib.ui.component.wallet

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Test

class PhraseWordCheckTest {
    // Stands in for the engine's ten wordlists: the test is about which words get asked.
    private val wordlist = setOf("abandon", "about", "art")
    private val isWord = { word: String -> word in wordlist }

    @Test
    fun `a word followed by a space is complete and names its position when it is not a word`() {
        assertEquals(2, firstInvalidPhraseWord("abandon abandn about", fieldFocused = true, isWord))
    }

    @Test
    fun `the word being typed is never flagged while the field has focus`() {
        assertNull(firstInvalidPhraseWord("abandon abandn", fieldFocused = true, isWord))
    }

    @Test
    fun `once the field loses focus the last word is complete too`() {
        assertEquals(2, firstInvalidPhraseWord("abandon abandn", fieldFocused = false, isWord))
    }

    @Test
    fun `the first invalid word is the one named`() {
        assertEquals(1, firstInvalidPhraseWord("xyz abandon qqq ", fieldFocused = true, isWord))
    }

    @Test
    fun `a word is asked in lower case, whatever the user typed`() {
        assertNull(firstInvalidPhraseWord("Abandon ABOUT ", fieldFocused = true, isWord))
    }

    @Test
    fun `any whitespace ends a word and runs of it count as one separator`() {
        assertEquals(
            3,
            firstInvalidPhraseWord(" abandon\n\tabout  nope\n", fieldFocused = true, isWord),
        )
    }

    @Test
    fun `an empty field flags nothing`() {
        assertNull(firstInvalidPhraseWord("", fieldFocused = false, isWord))
        assertNull(firstInvalidPhraseWord("   ", fieldFocused = false, isWord))
    }

    @Test
    fun `a word written with a combining accent is asked in its decomposed form`() {
        // The Spanish "abaco" with its accent typed as one precomposed letter: the wordlists are
        // compared after NFKD, which splits it into the letter and the combining accent.
        val asked = mutableListOf<String>()
        firstInvalidPhraseWord("\u00e1baco ", fieldFocused = true) {
            asked += it
            true
        }

        assertEquals(listOf("a\u0301baco"), asked)
    }
}
