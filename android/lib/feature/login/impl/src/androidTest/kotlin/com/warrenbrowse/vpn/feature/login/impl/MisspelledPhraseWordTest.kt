package com.warrenbrowse.vpn.feature.login.impl

import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.Locales
import androidx.compose.ui.test.hasScrollAction
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.then
import androidx.compose.ui.text.intl.LocaleList
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.screen.test.createEdgeToEdgeComposeExtension
import com.warrenbrowse.vpn.screen.test.setContentWithTheme
import de.mannodermaus.junit5.compose.ComposeContext
import kotlin.math.abs
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.RegisterExtension

/**
 * The phrase field names a word that is in no wordlist by its position, on both screens that take a
 * phrase, in every language and at both ends of the font setting. Same instrumentation arguments as
 * [RecoveryPhraseScreensTest].
 */
@OptIn(ExperimentalTestApi::class)
class MisspelledPhraseWordTest {
    @JvmField @RegisterExtension val composeExtension = createEdgeToEdgeComposeExtension()

    private val cases = casesOf(phraseLocales())

    @Test
    fun aMisspelledWordAtLoginIsNamedByItsPositionAndHoldsTheWayOn() =
        assertMisspelledWordHoldsTheWayOn("login-import")

    @Test
    fun aMisspelledWordAtRestoreIsNamedByItsPositionAndHoldsTheWayOn() =
        assertMisspelledWordHoldsTheWayOn("restore")

    /**
     * The field turns to its error style, the message names the word by its position and never
     * repeats it, it reads whole on the smallest phone, and the way on stays shut.
     */
    private fun assertMisspelledWordHoldsTheWayOn(surfaceName: String) = composeExtension.use {
        val surface = misspelledSurfaces.single { it.name == surfaceName }
        var shown by mutableStateOf(Shown(surface, cases.first(), 1f))
        setContentWithTheme {
            OnPhone(shown.case.locale, fontScale = shown.fontScale, size = SMALL_PHONE) {
                key(shown) { shown.surface.content(misspelled(shown.case.phrase)) }
            }
        }

        val wrong = mutableListOf<String>()
        cases
            .flatMap { case -> FONT_SCALES.map { Shown(surface, case, it) } }
            .forEach {
                shown = it
                waitForIdle()
                val strings = strings(it.case.locale)
                val name = "${surface.name}-${it.case.name}-${fontLabel(it.fontScale)}"
                val message =
                    strings.getString(
                        R.string.wallet_import_error_unknown_word,
                        MISSPELLED_POSITION,
                    )
                val shownMessage = bringIntoView(message).fetchSemanticsNode()
                val fieldInError =
                    onNode(hasSetTextAction())
                        .fetchSemanticsNode()
                        .config
                        .contains(SemanticsProperties.Error)
                val actionEnabled =
                    onNodeWithText(strings.getString(surface.action))
                        .fetchSemanticsNode()
                        .config
                        .getOrNull(SemanticsProperties.Disabled) == null
                val messageWhole =
                    shownMessage.isWholeOnScreen() &&
                        shownMessage.textLayout()?.isReadWholeOn(lines = Int.MAX_VALUE) == true
                if (!fieldInError || actionEnabled || !messageWhole) {
                    wrong +=
                        "$name: error style $fieldInError, way on $actionEnabled, message whole $messageWhole"
                }
                screenshot("word-$name")
            }
        assertEquals(emptyList<String>(), wrong, "a misspelled word is not held")
    }

    /**
     * The message appears while the keyboard is up, under a field that already fills the room left:
     * it must come into view on its own, or the user sees a red frame and nothing that says which
     * word. The device's own window, not a forced size: the keyboard is laid over the real one.
     */
    @Test
    fun withTheKeyboardUpAMisspelledWordIsNamedInView() = composeExtension.use {
        val shownCases = cases.filter { it.locale in setOf("de", "ru") }.ifEmpty { cases }
        var shown by mutableStateOf(Shown(typedSurfaces.first(), shownCases.first(), 1f))
        lateinit var view: View
        lateinit var focusManager: FocusManager
        setContentWithTheme {
            view = LocalView.current
            focusManager = LocalFocusManager.current
            DeviceConfigurationOverride(
                DeviceConfigurationOverride.Locales(LocaleList(shown.case.locale)) then
                    DeviceConfigurationOverride.FontScale(shown.fontScale),
            ) {
                Box(Modifier.testTag(SCREEN_TAG)) {
                    key(shown) { shown.surface.content(shown.case.phrase) }
                }
            }
        }

        val unseen = mutableListOf<String>()
        typedSurfaces
            .flatMap { surface ->
                shownCases.flatMap { case -> FONT_SCALES.map { Shown(surface, case, it) } }
            }
            .forEach {
                shown = it
                waitForIdle()
                val name = "${it.surface.name}-${it.case.name}-${fontLabel(it.fontScale)}"
                val field = onNode(hasSetTextAction())
                field.performScrollTo().performClick()
                // A person types once the keyboard is up. Text set while it still slides in
                // brings the message into view in a room that is still shrinking.
                awaitKeyboardSettled(view) { field.fetchSemanticsNode().boundsInWindow.bottom }
                field.performTextInput(misspelled(it.case.phrase))
                val messageNode =
                    onNodeWithText(
                        strings(it.case.locale)
                            .getString(
                                R.string.wallet_import_error_unknown_word,
                                MISSPELLED_POSITION,
                            ),
                    )
                awaitKeyboardSettled(view) {
                    messageNode.fetchSemanticsNode().boundsInWindow.bottom
                }

                val message = messageNode.fetchSemanticsNode()
                val bottom = message.boundsInWindow.bottom
                val keyboardTop = view.rootView.height - view.keyboardHeight()
                val inView = message.isWholeOnScreen() || fillsTheRoomFromItsStart(message)
                if (!inView || bottom > keyboardTop) {
                    unseen += "$name: message ends at $bottom, keyboard at $keyboardTop"
                }
                screenshot("typed-$name")
                runOnIdle { focusManager.clearFocus() }
                waitUntil(KEYBOARD_TIMEOUT_MS) { view.keyboardHeight() == 0 }
            }
        assertEquals(emptyList<String>(), unseen, "the misspelled word is named out of view")
    }

    /**
     * At twice the font on the smallest phone, the keyboard and the pinned way on leave less room
     * than the message takes: it cannot be whole there, so it must start in view, where it names
     * the word, and fill the room the scrolling column has left.
     */
    private fun ComposeContext.fillsTheRoomFromItsStart(message: SemanticsNode): Boolean {
        val shown = message.boundsInRoot
        val room =
            onAllNodes(hasScrollAction())
                .fetchSemanticsNodes()
                .map { it.boundsInRoot }
                .firstOrNull { it.contains(shown.center) } ?: return false
        val startsInView = abs(shown.top - message.positionInRoot.y) < 1f
        return startsInView && message.size.height > room.height
    }

    /**
     * Both import surfaces with [MISSPELLED_POSITION] misspelled and followed by a space, the field
     * still focused: what a user sees once the word is typed and before the phrase is done.
     */
    private val misspelledSurfaces =
        listOf(
            PhraseSurface(
                "login-import",
                R.string.wallet_import_title,
                R.string.wallet_import_cta,
            ) {
                LoginContent(importMode = true, phrase = it, invalidWordPosition = flagged(it))
            },
            PhraseSurface("restore", R.string.wallet_import_title, R.string.wallet_import_cta) {
                WarrenRestoreMnemonicContent(
                    phrase = it,
                    onPhraseChange = {},
                    inlineError = null,
                    busy = false,
                    onImport = {},
                    onNavigateBack = {},
                    invalidWordPosition = flagged(it),
                )
            },
        )

    /** Both import surfaces with a field that takes what is typed, starting empty. */
    private val typedSurfaces =
        listOf(
            PhraseSurface(
                "login-import",
                R.string.wallet_import_title,
                R.string.wallet_import_cta,
            ) {
                var phrase by remember { mutableStateOf("") }
                LoginContent(
                    importMode = true,
                    phrase = phrase,
                    invalidWordPosition = flagged(phrase),
                    onPhraseChange = { typed -> phrase = typed },
                )
            },
            PhraseSurface("restore", R.string.wallet_import_title, R.string.wallet_import_cta) {
                var phrase by remember { mutableStateOf("") }
                WarrenRestoreMnemonicContent(
                    phrase = phrase,
                    onPhraseChange = { typed -> phrase = typed },
                    inlineError = null,
                    busy = false,
                    onImport = {},
                    onNavigateBack = {},
                    invalidWordPosition = flagged(phrase),
                )
            },
        )
}
