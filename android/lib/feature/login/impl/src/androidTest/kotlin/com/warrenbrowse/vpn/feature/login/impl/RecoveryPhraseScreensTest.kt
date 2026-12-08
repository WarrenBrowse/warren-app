package com.warrenbrowse.vpn.feature.login.impl

import android.content.res.Configuration
import android.content.res.Resources
import android.graphics.Bitmap
import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.focus.FocusManager
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.ForcedSize
import androidx.compose.ui.test.Locales
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.then
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.text.style.Hyphens
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.platform.app.InstrumentationRegistry
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_GRID_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_WORD_COUNT_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_WORD_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.component.wallet.firstInvalidPhraseWord
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.screen.test.createEdgeToEdgeComposeExtension
import com.warrenbrowse.vpn.screen.test.setContentWithTheme
import de.mannodermaus.junit5.compose.ComposeContext
import java.io.File
import java.util.Locale
import kotlin.math.roundToInt
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.RegisterExtension

/**
 * A new wallet is drawn on 24 words and a wallet created on 12 keeps them, so the screens that
 * show a phrase and the ones that take it are rendered here at both lengths, on a phone 360 dp
 * wide, with the widest words of the list. Twice the words on the same screen is where a long
 * sentence pushes the way on out of reach, and a narrow bar is where a long title loses its end,
 * so the default run takes English, the languages with the longest sentences and one that reads
 * right to left.
 *
 * Instrumentation arguments: `phraseLocales=all` renders every language the app ships, and
 * `screenshots=true` writes each surface as a PNG under the test app's external files directory,
 * for whoever changes the copy or the grid.
 */
@OptIn(ExperimentalTestApi::class)
class RecoveryPhraseScreensTest {
    @JvmField @RegisterExtension val composeExtension = createEdgeToEdgeComposeExtension()

    private val locales: List<String> =
        when (val requested = InstrumentationRegistry.getArguments().getString("phraseLocales")) {
            null -> DEFAULT_LOCALES
            "all" -> ALL_LOCALES
            else -> requested.split(',')
        }

    private data class Case(val locale: String, val phrase: String) {
        val length: Int = phrase.split(' ').size
        val name: String = "$locale-$length"
    }

    private val cases = locales.flatMap { locale -> PHRASES.map { Case(locale, it) } }

    @Test
    fun aNewPhraseOfEitherLengthIsShownWholeWithTheWayOnWithinReach() =
        composeExtension.use {
            var case by mutableStateOf(cases.first())
            setContentWithTheme {
                OnPhone(case.locale) {
                    key(case) {
                        WarrenWalletBackupContent(
                            phrase = case.phrase,
                            onCopy = {},
                            onConfirmed = {},
                            onDiscarded = {},
                        )
                    }
                }
            }

            cases.forEach {
                case = it
                waitForIdle()
                val grid = onNodeWithTag(MNEMONIC_GRID_TEST_TAG, useUnmergedTree = true)

                assertEquals(if (it.length > 12) 3 else 2, gridColumns(), "${it.name}: columns")
                assertEquals(numbered(it.phrase), gridTexts(), "${it.name}: every word on one line")
                // The way on is pinned under the content, so the grid may need a scroll, never more
                // than the screen holds: it is read whole at once.
                assertTrue(
                    grid.performScrollTo().fetchSemanticsNode().isWholeOnScreen(),
                    "${it.name}: grid in view",
                )
                assertTitleReadWhole(it, R.string.wallet_backup_title)
                screenshot("backup-${it.name}")

                val strings = strings(it.locale)
                bringIntoView(strings.getString(R.string.cont)).assertIsDisplayed()
                screenshot("backup-${it.name}-end")

                // The check that ends the backup, where the same bar carries another title.
                bringIntoView(strings.getString(R.string.wallet_backup_confirm_cta)).performClick()
                bringIntoView(strings.getString(R.string.cont)).performClick()
                waitForIdle()
                assertTitleReadWhole(it, R.string.wallet_backup_check_title)
                bringIntoView(strings.getString(R.string.cont)).assertIsDisplayed()
                screenshot("backup-${it.name}-check")
            }
        }

    @Test
    fun theSettingsViewShowsAPhraseOfEitherLengthWholeWithTheWayOutWithinReach() =
        composeExtension.use {
            var case by mutableStateOf(cases.first())
            setContentWithTheme {
                OnPhone(case.locale) {
                    key(case) {
                        WarrenKeysContent(
                            phrase = case.phrase,
                            onCopy = {},
                            onDone = {},
                            onRestoreOtherPhrase = {},
                        )
                    }
                }
            }

            cases.forEach {
                case = it
                waitForIdle()
                val grid = onNodeWithTag(MNEMONIC_GRID_TEST_TAG, useUnmergedTree = true)

                assertEquals(if (it.length > 12) 3 else 2, gridColumns(), "${it.name}: columns")
                assertEquals(numbered(it.phrase), gridTexts(), "${it.name}: every word on one line")
                // The way on is pinned under the content, so the grid may need a scroll, never more
                // than the screen holds: it is read whole at once.
                assertTrue(
                    grid.performScrollTo().fetchSemanticsNode().isWholeOnScreen(),
                    "${it.name}: grid in view",
                )
                assertTitleReadWhole(it, R.string.wallet_settings_recovery_phrase_title)
                screenshot("keys-${it.name}")

                bringIntoView(strings(it.locale).getString(R.string.wallet_settings_done))
                    .assertIsDisplayed()
                screenshot("keys-${it.name}-end")
            }
        }

    @Test
    fun aLargeFontFallsBackToTwoColumnsRatherThanCutAWord() =
        composeExtension.use {
            setContentWithTheme {
                OnPhone("en", fontScale = LARGE_FONT) {
                    WarrenWalletBackupContent(
                        phrase = PHRASE_24,
                        onCopy = {},
                        onConfirmed = {},
                        onDiscarded = {},
                    )
                }
            }

            assertEquals(2, gridColumns())
            assertEquals(numbered(PHRASE_24), gridTexts())
            screenshot("backup-en-24-large-font")
        }

    @Test
    fun theLargestFontFallsBackToOneColumnRatherThanBreakAWord() =
        composeExtension.use {
            var phrase by mutableStateOf(PHRASE_12)
            setContentWithTheme {
                OnPhone("en", fontScale = LARGEST_FONT) {
                    key(phrase) {
                        WarrenWalletBackupContent(
                            phrase = phrase,
                            onCopy = {},
                            onConfirmed = {},
                            onDiscarded = {},
                        )
                    }
                }
            }

            PHRASES.forEach {
                phrase = it
                waitForIdle()
                val length = it.split(' ').size

                assertEquals(1, gridColumns(), "$length words: columns")
                assertEquals(numbered(it), gridTexts(), "$length words: every word on one line")
                screenshot("backup-en-$length-largest-font")
            }
        }

    @Test
    fun theLoginStepTakesAPhraseOfEitherLengthInAFieldThatShowsAllOfIt() =
        composeExtension.use {
            var case by mutableStateOf(cases.first())
            setContentWithTheme {
                OnPhone(case.locale) {
                    key(case) { LoginContent(importMode = true, phrase = case.phrase) }
                }
            }

            cases.forEach {
                case = it
                waitForIdle()
                assertTakesThePhrase(it)
                screenshot("login-import-${it.name}")
            }
        }

    @Test
    fun theRestoreScreenTakesAPhraseOfEitherLengthInAFieldThatShowsAllOfIt() =
        composeExtension.use {
            var case by mutableStateOf(cases.first())
            setContentWithTheme {
                OnPhone(case.locale) {
                    key(case) {
                        WarrenRestoreMnemonicContent(
                            phrase = case.phrase,
                            onPhraseChange = {},
                            inlineError = null,
                            busy = false,
                            onImport = {},
                            onNavigateBack = {},
                        )
                    }
                }
            }

            cases.forEach {
                case = it
                waitForIdle()
                assertTakesThePhrase(it)
                assertTitleReadWhole(it, R.string.wallet_import_title)
                screenshot("restore-${it.name}")
            }
        }

    @Test
    fun theChoiceToEnterAPhraseIsReadWholeInEveryLanguage() =
        composeExtension.use {
            var locale by mutableStateOf(locales.first())
            setContentWithTheme {
                OnPhone(locale) { key(locale) { LoginContent(importMode = false, phrase = "") } }
            }

            locales.forEach {
                locale = it
                waitForIdle()
                val strings = strings(it)

                onNodeWithText(strings.getString(R.string.wallet_login_subtitle)).assertIsDisplayed()
                val label =
                    onNodeWithText(
                            strings.getString(R.string.wallet_import_entry_cta),
                            useUnmergedTree = true,
                        )
                        .assertIsDisplayed()
                        .fetchSemanticsNode()
                assertTrue(label.textLayout()!!.isReadWholeOn(lines = 2), "$it: label cut")
                screenshot("login-entry-$it")
            }
        }

    // One test per screen: each runs every case against the extension's one-minute limit.
    @Test fun onTheSmallestPhoneTheBackupLeadsOnWithoutScrolling() = assertWayOnInView("backup")

    @Test
    fun onTheSmallestPhoneTheBackupCheckLeadsOnWithoutScrolling() = assertWayOnInView("backup-check")

    @Test fun onTheSmallestPhoneTheSettingsViewLeadsOutWithoutScrolling() = assertWayOnInView("keys")

    @Test
    fun onTheSmallestPhoneTheLoginImportLeadsOnWithoutScrolling() = assertWayOnInView("login-import")

    @Test fun onTheSmallestPhoneTheRestoreLeadsOnWithoutScrolling() = assertWayOnInView("restore")

    /** On a 360x640 dp phone, at the default and the largest font, the action is whole in view. */
    private fun assertWayOnInView(surfaceName: String) =
        composeExtension.use {
            val surface = phraseSurfaces.single { it.name == surfaceName }
            var shown by mutableStateOf(Shown(surface, cases.first(), 1f))
            setContentWithTheme {
                OnPhone(shown.case.locale, fontScale = shown.fontScale, size = SMALL_PHONE) {
                    key(shown) { shown.surface.content(shown.case.phrase) }
                }
            }

            val scrolledAway = mutableListOf<String>()
            cases
                .flatMap { case -> FONT_SCALES.map { Shown(surface, case, it) } }
                .forEach {
                    shown = it
                    waitForIdle()
                    val strings = strings(it.case.locale)
                    surface.reach(this, strings)
                    val name = "${surface.name}-${it.case.name}-${fontLabel(it.fontScale)}"
                    val action =
                        onNodeWithText(strings.getString(surface.action), useUnmergedTree = true)
                            .fetchSemanticsNode()
                    val labelWhole =
                        action.textLayout()?.isReadWholeOn(lines = Int.MAX_VALUE) != false
                    if (!action.isWholeOnScreen() || !labelWhole) scrolledAway += name
                    screenshot("reach-$name")
                }
            assertEquals(emptyList<String>(), scrolledAway, "the way on is out of view or cut")
        }

    /** The device's own window, not a forced size: the keyboard is laid over the real one. */
    @Test
    fun withTheKeyboardUpTheWayOnSitsAboveIt() =
        composeExtension.use {
            val importSurfaces = phraseSurfaces.filter { it.name in setOf("login-import", "restore") }
            val shownCases = cases.filter { it.locale in setOf("de", "ru") }.ifEmpty { cases }
            var shown by mutableStateOf(Shown(importSurfaces.first(), shownCases.first(), 1f))
            lateinit var view: View
            lateinit var focusManager: FocusManager
            setContentWithTheme {
                view = LocalView.current
                focusManager = LocalFocusManager.current
                DeviceConfigurationOverride(
                    DeviceConfigurationOverride.Locales(LocaleList(shown.case.locale)) then
                        DeviceConfigurationOverride.FontScale(shown.fontScale)
                ) {
                    Box(Modifier.testTag(SCREEN_TAG)) {
                        key(shown) { shown.surface.content(shown.case.phrase) }
                    }
                }
            }

            val hidden = mutableListOf<String>()
            importSurfaces
                .flatMap { surface ->
                    shownCases.flatMap { case -> FONT_SCALES.map { Shown(surface, case, it) } }
                }
                .forEach {
                    shown = it
                    waitForIdle()
                    val name = "${it.surface.name}-${it.case.name}-${fontLabel(it.fontScale)}"
                    onNode(hasSetTextAction()).performScrollTo().performClick()
                    waitUntil(KEYBOARD_TIMEOUT_MS) { view.keyboardHeight() > 0 }
                    waitForIdle()

                    val action =
                        onNodeWithText(strings(it.case.locale).getString(it.surface.action))
                            .fetchSemanticsNode()
                    val bottom = action.boundsInWindow.bottom
                    val keyboardTop = view.rootView.height - view.keyboardHeight()
                    if (!action.isWholeOnScreen() || bottom > keyboardTop) {
                        hidden += "$name: ends at $bottom, keyboard at $keyboardTop"
                    }
                    screenshot("keyboard-$name")
                    runOnIdle { focusManager.clearFocus() }
                    waitUntil(KEYBOARD_TIMEOUT_MS) { view.keyboardHeight() == 0 }
                }
            assertEquals(emptyList<String>(), hidden, "the way on is under the keyboard")
        }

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
    private fun assertMisspelledWordHoldsTheWayOn(surfaceName: String) =
        composeExtension.use {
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
                        strings.getString(R.string.wallet_import_error_unknown_word, MISSPELLED_POSITION)
                    val shownMessage = bringIntoView(message).fetchSemanticsNode()
                    val fieldInError =
                        onNode(hasSetTextAction()).fetchSemanticsNode().config.contains(SemanticsProperties.Error)
                    val actionEnabled =
                        onNodeWithText(strings.getString(surface.action))
                            .fetchSemanticsNode()
                            .config
                            .getOrNull(SemanticsProperties.Disabled) == null
                    val messageWhole =
                        shownMessage.isWholeOnScreen() &&
                            shownMessage.textLayout()?.isReadWholeOn(lines = Int.MAX_VALUE) == true
                    if (!fieldInError || actionEnabled || !messageWhole) {
                        wrong += "$name: error style $fieldInError, way on $actionEnabled, message whole $messageWhole"
                    }
                    screenshot("word-$name")
                }
            assertEquals(emptyList<String>(), wrong, "a misspelled word is not held")
        }

    @Test fun atTwiceTheFontTheBackupTitleReadsWhole() = assertTitleWholeAtLargestFont("backup")

    @Test
    fun atTwiceTheFontTheBackupCheckTitleReadsWhole() =
        assertTitleWholeAtLargestFont("backup-check")

    @Test fun atTwiceTheFontTheSettingsViewTitleReadsWhole() = assertTitleWholeAtLargestFont("keys")

    @Test
    fun atTwiceTheFontTheLoginImportTitleReadsWhole() =
        assertTitleWholeAtLargestFont("login-import")

    @Test fun atTwiceTheFontTheRestoreTitleReadsWhole() = assertTitleWholeAtLargestFont("restore")

    /** No ellipsis, and no line of the title clipped by the bar that holds it. */
    private fun assertTitleWholeAtLargestFont(surfaceName: String) =
        composeExtension.use {
            val surface = phraseSurfaces.single { it.name == surfaceName }
            var shown by mutableStateOf(Shown(surface, cases.first(), LARGEST_FONT))
            setContentWithTheme {
                OnPhone(shown.case.locale, fontScale = LARGEST_FONT, size = SMALL_PHONE) {
                    key(shown) { shown.surface.content(shown.case.phrase) }
                }
            }

            val cut = mutableListOf<String>()
            cases.forEach { case ->
                shown = Shown(surface, case, LARGEST_FONT)
                waitForIdle()
                val strings = strings(case.locale)
                surface.reach(this, strings)
                val name = "${surface.name}-${case.name}"
                val title =
                    onNodeWithText(strings.getString(surface.title), useUnmergedTree = true)
                        .fetchSemanticsNode()
                val layout = title.textLayout()!!
                val whole =
                    layout.isReadWholeOn(lines = Int.MAX_VALUE) &&
                        layout.multiParagraph.height <= title.size.height
                if (!whole) cut += name
                screenshot("title-$name")
            }
            assertEquals(emptyList<String>(), cut, "title cut")
        }

    @Test
    fun atTwiceTheFontALongWordBreaksWithAHyphen() =
        composeExtension.use {
            val hyphenated = locales.filter { it in HYPHENATED_LOCALES }.ifEmpty { listOf("de") }
            val shownCases = hyphenated.map { Case(it, PHRASE_24) }
            var shown by mutableStateOf(Shown(phraseSurfaces.first(), shownCases.first(), LARGEST_FONT))
            setContentWithTheme {
                OnPhone(shown.case.locale, fontScale = LARGEST_FONT, size = SMALL_PHONE) {
                    key(shown) { shown.surface.content(shown.case.phrase) }
                }
            }

            val broken = mutableListOf<String>()
            (phraseSurfaces + entrySurface).forEach { surface ->
                shownCases.forEach { case ->
                    shown = Shown(surface, case, LARGEST_FONT)
                    waitForIdle()
                    surface.reach(this, strings(case.locale))
                    val name = "${surface.name}-${case.name}"
                    broken +=
                        onAllNodes(hasAnyAncestor(hasTestTag(SCREEN_TAG)), useUnmergedTree = true)
                            .fetchSemanticsNodes()
                            .mapNotNull { it.textLayout() }
                            .flatMap { it.wordsBrokenWithoutAHyphen() }
                            .map { "$name: $it" }
                    screenshot("hyphen-$name")
                }
            }
            assertEquals(emptyList<String>(), broken, "words broken with no hyphen")
        }

    /** The bar holds one line: a title wider than it loses its end to an ellipsis. */
    private fun ComposeContext.assertTitleReadWhole(case: Case, title: Int) {
        val layout =
            onNodeWithText(strings(case.locale).getString(title), useUnmergedTree = true)
                .fetchSemanticsNode()
                .textLayout()!!
        assertTrue(layout.isReadWholeOn(lines = 1), "${case.name}: title cut")
    }

    /** What both import surfaces owe a phrase: the sentence, the count, the field, the way on. */
    private fun ComposeContext.assertTakesThePhrase(case: Case) {
        val strings = strings(case.locale)

        onNodeWithText(strings.getString(R.string.wallet_login_import_prompt)).assertIsDisplayed()
        onNodeWithText(strings.getString(R.string.wallet_import_new_account_hint))
            .assertIsDisplayed()
        onNodeWithTag(MNEMONIC_WORD_COUNT_TEST_TAG)
            .assertTextEquals(
                strings.getString(R.string.wallet_import_word_count, case.length, case.length)
            )

        // A field shorter than its text scrolls it, and a phrase scrolled out of its own field
        // cannot be checked against the paper it is copied from.
        val field = onNode(hasSetTextAction()).fetchSemanticsNode()
        val text = field.textLayout()!!
        assertTrue(
            text.multiParagraph.height <= field.size.height,
            "${case.name}: ${text.lineCount} lines in a field ${field.size.height} px tall",
        )

        bringIntoView(strings.getString(R.string.wallet_import_cta))
            .assertIsDisplayed()
            .assertIsEnabled()
    }

    /** How many word cells sit on the first row of the grid. */
    private fun ComposeContext.gridColumns(): Int {
        val cells =
            onAllNodes(hasTestTag(MNEMONIC_WORD_TEST_TAG), useUnmergedTree = true)
                .fetchSemanticsNodes()
        return cells.count { it.positionInRoot.y == cells.first().positionInRoot.y }
    }

    /**
     * The texts of the grid that are laid out whole on one line, in reading order. A word too
     * wide for its cell is broken over two lines, and is then missing from this list.
     */
    private fun ComposeContext.gridTexts(): List<String> =
        onAllNodes(hasAnyAncestor(hasTestTag(MNEMONIC_GRID_TEST_TAG)), useUnmergedTree = true)
            .fetchSemanticsNodes()
            .filter { it.textLayout()?.isReadWholeOn(lines = 1) == true }
            .map { it.config[SemanticsProperties.Text].joinToString("") { text -> text.text } }

    // `hasVisualOverflow` is no witness here: the layout a plain text reports through semantics
    // is as wide as the room it was offered, which reads as an overflow whenever room is left.
    private fun TextLayoutResult.isReadWholeOn(lines: Int): Boolean =
        lineCount <= lines && (0 until lineCount).none { isLineEllipsized(it) }

    private fun numbered(phrase: String): List<String> =
        phrase.split(' ').flatMapIndexed { index, word -> listOf("${index + 1}.", word) }

    private fun SemanticsNode.textLayout(): TextLayoutResult? {
        val results = mutableListOf<TextLayoutResult>()
        config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
        return results.firstOrNull()
    }

    /** Clipping shortens `boundsInRoot`, so a node whose bounds match its size is all in view. */
    private fun SemanticsNode.isWholeOnScreen(): Boolean =
        boundsInRoot.width.roundToInt() == size.width &&
            boundsInRoot.height.roundToInt() == size.height

    private fun strings(locale: String): Resources {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val configuration =
            Configuration(context.resources.configuration).apply {
                setLocale(Locale.forLanguageTag(locale))
            }
        return context.createConfigurationContext(configuration).resources
    }

    private fun ComposeContext.screenshot(name: String) {
        val wanted = InstrumentationRegistry.getArguments().getString("screenshots") == "true"
        if (!wanted) return
        waitForIdle()
        val dir =
            File(
                InstrumentationRegistry.getInstrumentation().targetContext.getExternalFilesDir(null),
                "screenshots/phrase",
            )
        dir.mkdirs()
        File(dir, "$name.png").outputStream().use {
            onNodeWithTag(SCREEN_TAG)
                .captureToImage()
                .asAndroidBitmap()
                .compress(Bitmap.CompressFormat.PNG, 100, it)
        }
    }

    @Composable
    private fun LoginContent(importMode: Boolean, phrase: String, invalidWordPosition: Int? = null) {
        WarrenWalletLoginContent(
            importMode = importMode,
            importPhrase = phrase,
            inlineError = null,
            busy = false,
            blockNotice = null,
            onImportPhraseChange = {},
            onImport = {},
            onLeaveImportMode = {},
            onEnterImportMode = {},
            onCreate = {},
            onUnblock = {},
            invalidWordPosition = invalidWordPosition,
        )
    }

    /**
     * Both import surfaces with [MISSPELLED_POSITION] misspelled and followed by a space, the field
     * still focused: what a user sees once the word is typed and before the phrase is done.
     */
    private val misspelledSurfaces =
        listOf(
            PhraseSurface("login-import", R.string.wallet_import_title, R.string.wallet_import_cta) {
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

    private fun flagged(phrase: String): Int? =
        firstInvalidPhraseWord(phrase, fieldFocused = true) { it in PHRASE_24.split(' ') }

    private fun misspelled(phrase: String): String =
        phrase
            .split(' ')
            .mapIndexed { index, word -> if (index == MISSPELLED_POSITION - 1) word.dropLast(1) + "q" else word }
            .joinToString(" ") + " "

    @Composable
    private fun OnPhone(
        locale: String,
        fontScale: Float = 1f,
        size: DpSize = PHONE,
        content: @Composable () -> Unit,
    ) {
        DeviceConfigurationOverride(
            DeviceConfigurationOverride.Locales(LocaleList(locale)) then
                DeviceConfigurationOverride.FontScale(fontScale) then
                DeviceConfigurationOverride.ForcedSize(size)
        ) {
            Box(Modifier.testTag(SCREEN_TAG)) { content() }
        }
    }

    /**
     * A screen that shows or takes a phrase: what draws it, how to reach the step under test from
     * where it opens, its title, and the action that leads on from it.
     */
    private class PhraseSurface(
        val name: String,
        val title: Int,
        val action: Int,
        val reach: ComposeContext.(Resources) -> Unit = {},
        val content: @Composable (phrase: String) -> Unit,
    )

    private data class Shown(val surface: PhraseSurface, val case: Case, val fontScale: Float)

    private val phraseSurfaces =
        listOf(
            PhraseSurface("backup", R.string.wallet_backup_title, R.string.cont) { BackupContent(it) },
            PhraseSurface(
                "backup-check",
                R.string.wallet_backup_check_title,
                R.string.cont,
                reach = { strings ->
                    bringIntoView(strings.getString(R.string.wallet_backup_confirm_cta)).performClick()
                    bringIntoView(strings.getString(R.string.cont)).performClick()
                    waitForIdle()
                },
            ) {
                BackupContent(it)
            },
            PhraseSurface(
                "keys",
                R.string.wallet_settings_recovery_phrase_title,
                R.string.wallet_settings_done,
            ) {
                WarrenKeysContent(phrase = it, onCopy = {}, onDone = {}, onRestoreOtherPhrase = {})
            },
            PhraseSurface("login-import", R.string.wallet_import_title, R.string.wallet_import_cta) {
                LoginContent(importMode = true, phrase = it)
            },
            PhraseSurface("restore", R.string.wallet_import_title, R.string.wallet_import_cta) {
                WarrenRestoreMnemonicContent(
                    phrase = it,
                    onPhraseChange = {},
                    inlineError = null,
                    busy = false,
                    onImport = {},
                    onNavigateBack = {},
                )
            },
        )

    // The choice that leads to the import step: "Willkommen" is the long word of its title.
    private val entrySurface =
        PhraseSurface("login-entry", R.string.wallet_login_title, R.string.wallet_create_cta) {
            LoginContent(importMode = false, phrase = "")
        }

    @Composable
    private fun BackupContent(phrase: String) {
        WarrenWalletBackupContent(phrase = phrase, onCopy = {}, onConfirmed = {}, onDiscarded = {})
    }

    /** A node scrolled out of view is scrolled to; one in a pinned footer is left where it is. */
    private fun ComposeContext.bringIntoView(text: String): SemanticsNodeInteraction {
        val node = onNodeWithText(text)
        if (!node.fetchSemanticsNode().isWholeOnScreen()) node.performScrollTo()
        return node
    }

    /**
     * The words a line break cuts in a text that is not hyphenated, so cut anywhere with nothing to
     * say the word goes on. Where hyphenation is on, the platform breaks at the language's
     * hyphenation points and draws the hyphen, which the layout does not report: the renders show it.
     */
    private fun TextLayoutResult.wordsBrokenWithoutAHyphen(): List<String> {
        if (layoutInput.style.hyphens == Hyphens.Auto) return emptyList()
        val text = layoutInput.text.text
        return (0 until lineCount - 1).mapNotNull { line ->
            val end = getLineEnd(line)
            val insideAWord = end in 1 until text.length && text[end - 1].isLetter() && text[end].isLetter()
            if (!insideAWord) return@mapNotNull null
            val start = text.lastIndexOf(' ', end - 1) + 1
            val stop = text.indexOf(' ', end).let { if (it < 0) text.length else it }
            text.substring(start, stop)
        }
    }

    private fun fontLabel(fontScale: Float): String = "font${(fontScale * 100).roundToInt()}"

    private fun View.keyboardHeight(): Int =
        ViewCompat.getRootWindowInsets(this)?.getInsets(WindowInsetsCompat.Type.ime())?.bottom ?: 0


    private companion object {
        const val SCREEN_TAG = "phrase_screen"
        // The width most phones have, and the narrowest the three-column grid is built for.
        val PHONE = DpSize(360.dp, 740.dp)
        // The smallest phone the app supports: the way on must be in view there without scrolling.
        val SMALL_PHONE = DpSize(360.dp, 640.dp)
        const val LARGE_FONT = 1.3f
        // The end of the font size setting since Android 14.
        const val LARGEST_FONT = 2f
        val FONT_SCALES = listOf(1f, LARGEST_FONT)
        const val KEYBOARD_TIMEOUT_MS = 10_000L
        // The shipped languages Android carries hyphenation patterns for. Finnish, Romanian and
        // Turkish have none on the platform, and the others break lines without hyphens.
        val HYPHENATED_LOCALES =
            setOf("en", "da", "de", "es", "fr", "it", "nb", "nl", "pl", "pt", "ru", "sv", "uk")

        val DEFAULT_LOCALES = listOf("en", "de", "ru", "fi", "ar", "my")
        val ALL_LOCALES =
            listOf(
                "en", "ar", "da", "de", "es", "fa", "fi", "fr", "it", "ja", "ko", "my", "nb", "nl",
                "pl", "pt", "ro", "ru", "sv", "th", "tr", "uk", "zh-CN", "zh-TW",
            )

        // The 24 widest words of the list in the app's typeface, widest first: a grid that holds
        // these holds any phrase. Not a wallet: the words carry no checksum.
        const val PHRASE_24 =
            "mushroom remember document december hedgehog maximum champion cinnamon announce " +
                "tomorrow exchange mechanic mountain minimum cupboard awesome symptom empower " +
                "mosquito kangaroo economy resemble company someone"
        val PHRASE_12 = PHRASE_24.split(' ').take(12).joinToString(" ")
        val PHRASES = listOf(PHRASE_12, PHRASE_24)
        const val MISSPELLED_POSITION = 2
    }
}
