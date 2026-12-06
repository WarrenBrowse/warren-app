package com.warrenbrowse.vpn.feature.login.impl

import android.content.res.Configuration
import android.content.res.Resources
import android.graphics.Bitmap
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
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
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.test.platform.app.InstrumentationRegistry
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_GRID_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_WORD_COUNT_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.component.wallet.MNEMONIC_WORD_TEST_TAG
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
                assertTrue(grid.fetchSemanticsNode().isWholeOnScreen(), "${it.name}: grid in view")
                assertTitleReadWhole(it, R.string.wallet_backup_title)
                screenshot("backup-${it.name}")

                val strings = strings(it.locale)
                onNodeWithText(strings.getString(R.string.cont)).performScrollTo().assertIsDisplayed()
                screenshot("backup-${it.name}-end")

                // The check that ends the backup, where the same bar carries another title.
                onNodeWithText(strings.getString(R.string.wallet_backup_confirm_cta))
                    .performScrollTo()
                    .performClick()
                onNodeWithText(strings.getString(R.string.cont)).performScrollTo().performClick()
                waitForIdle()
                assertTitleReadWhole(it, R.string.wallet_backup_check_title)
                onNodeWithText(strings.getString(R.string.cont)).performScrollTo().assertIsDisplayed()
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
                assertTrue(grid.fetchSemanticsNode().isWholeOnScreen(), "${it.name}: grid in view")
                assertTitleReadWhole(it, R.string.wallet_settings_recovery_phrase_title)
                screenshot("keys-${it.name}")

                onNodeWithText(strings(it.locale).getString(R.string.wallet_settings_done))
                    .performScrollTo()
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

        onNodeWithText(strings.getString(R.string.wallet_import_cta))
            .performScrollTo()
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
    private fun LoginContent(importMode: Boolean, phrase: String) {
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
        )
    }

    @Composable
    private fun OnPhone(locale: String, fontScale: Float = 1f, content: @Composable () -> Unit) {
        DeviceConfigurationOverride(
            DeviceConfigurationOverride.Locales(LocaleList(locale)) then
                DeviceConfigurationOverride.FontScale(fontScale) then
                DeviceConfigurationOverride.ForcedSize(PHONE)
        ) {
            Box(Modifier.testTag(SCREEN_TAG)) { content() }
        }
    }

    private companion object {
        const val SCREEN_TAG = "phrase_screen"
        // The width most phones have, and the narrowest the three-column grid is built for.
        val PHONE = DpSize(360.dp, 740.dp)
        const val LARGE_FONT = 1.3f
        // The end of the font size setting since Android 14.
        const val LARGEST_FONT = 2f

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
    }
}
