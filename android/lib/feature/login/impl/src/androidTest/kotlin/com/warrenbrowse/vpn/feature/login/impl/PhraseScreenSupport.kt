package com.warrenbrowse.vpn.feature.login.impl

import android.content.res.Configuration
import android.content.res.Resources
import android.graphics.Bitmap
import android.os.SystemClock
import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asAndroidBitmap
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.ForcedSize
import androidx.compose.ui.test.Locales
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.then
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.platform.app.InstrumentationRegistry
import com.warrenbrowse.vpn.lib.ui.component.wallet.firstInvalidPhraseWord
import de.mannodermaus.junit5.compose.ComposeContext
import java.io.File
import java.util.Locale
import kotlin.math.roundToInt

// What the recovery phrase screen tests share: the phrases and languages they render, the phone
// they render on, and how they read a node off the screen.

/** The languages a run renders: `phraseLocales=all`, a comma-separated list, or the default set. */
internal fun phraseLocales(): List<String> =
    when (val requested = InstrumentationRegistry.getArguments().getString("phraseLocales")) {
        null -> DEFAULT_LOCALES
        "all" -> ALL_LOCALES
        else -> requested.split(',')
    }

internal data class Case(val locale: String, val phrase: String) {
    val length: Int = phrase.split(' ').size
    val name: String = "$locale-$length"
}

internal fun casesOf(locales: List<String>): List<Case> = locales.flatMap { locale ->
    PHRASES.map { Case(locale, it) }
}

/**
 * A screen that shows or takes a phrase: what draws it, how to reach the step under test from where
 * it opens, its title, and the action that leads on from it.
 */
internal class PhraseSurface(
    val name: String,
    val title: Int,
    val action: Int,
    val reach: ComposeContext.(Resources) -> Unit = {},
    val content: @Composable (phrase: String) -> Unit,
)

internal data class Shown(val surface: PhraseSurface, val case: Case, val fontScale: Float)

@OptIn(ExperimentalTestApi::class)
@Composable
internal fun OnPhone(
    locale: String,
    fontScale: Float = 1f,
    size: DpSize = PHONE,
    content: @Composable () -> Unit,
) {
    DeviceConfigurationOverride(
        DeviceConfigurationOverride.Locales(LocaleList(locale)) then
            DeviceConfigurationOverride.FontScale(fontScale) then
            DeviceConfigurationOverride.ForcedSize(size),
    ) {
        Box(Modifier.testTag(SCREEN_TAG)) { content() }
    }
}

@Composable
internal fun LoginContent(
    importMode: Boolean,
    phrase: String,
    invalidWordPosition: Int? = null,
    onPhraseChange: (String) -> Unit = {},
) {
    WarrenWalletLoginContent(
        importMode = importMode,
        importPhrase = phrase,
        inlineError = null,
        busy = false,
        blockNotice = null,
        onImportPhraseChange = onPhraseChange,
        onImport = {},
        onLeaveImportMode = {},
        onEnterImportMode = {},
        onCreate = {},
        onUnblock = {},
        invalidWordPosition = invalidWordPosition,
    )
}

internal fun strings(locale: String): Resources {
    val context = InstrumentationRegistry.getInstrumentation().targetContext
    val configuration =
        Configuration(context.resources.configuration).apply {
            setLocale(Locale.forLanguageTag(locale))
        }
    return context.createConfigurationContext(configuration).resources
}

internal fun ComposeContext.screenshot(name: String) {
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

/** A node scrolled out of view is scrolled to; one in a pinned footer is left where it is. */
internal fun ComposeContext.bringIntoView(text: String): SemanticsNodeInteraction {
    val node = onNodeWithText(text)
    if (!node.fetchSemanticsNode().isWholeOnScreen()) node.performScrollTo()
    return node
}

internal fun SemanticsNode.textLayout(): TextLayoutResult? {
    val results = mutableListOf<TextLayoutResult>()
    config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
    return results.firstOrNull()
}

/** Clipping shortens `boundsInRoot`, so a node whose bounds match its size is all in view. */
internal fun SemanticsNode.isWholeOnScreen(): Boolean =
    boundsInRoot.width.roundToInt() == size.width && boundsInRoot.height.roundToInt() == size.height

// `hasVisualOverflow` is no witness here: the layout a plain text reports through semantics
// is as wide as the room it was offered, which reads as an overflow whenever room is left.
internal fun TextLayoutResult.isReadWholeOn(lines: Int): Boolean =
    lineCount <= lines && (0 until lineCount).none { isLineEllipsized(it) }

internal fun fontLabel(fontScale: Float): String = "font${(fontScale * 100).roundToInt()}"

internal fun View.keyboardHeight(): Int =
    ViewCompat.getRootWindowInsets(this)?.getInsets(WindowInsetsCompat.Type.ime())?.bottom ?: 0

/**
 * Waits until the keyboard is up and [bottom] has held still for [SETTLED_MS]. The window reports
 * the keyboard's final height as soon as it starts to slide in, while `imePadding` lifts the screen
 * frame by frame behind it: a reading taken on the first non-zero height caught the way on halfway
 * up, a different set of cases on every run.
 */
internal fun ComposeContext.awaitKeyboardSettled(view: View, bottom: () -> Float) {
    var last: Pair<Float, Int>? = null
    var stillSince = 0L
    waitUntil(KEYBOARD_TIMEOUT_MS) {
        val now = bottom() to view.keyboardHeight()
        val time = SystemClock.uptimeMillis()
        if (now != last) {
            last = now
            stillSince = time
        }
        now.second > 0 && time - stillSince >= SETTLED_MS
    }
}

/** The position of the first misspelled word of [phrase] while the field still has focus. */
internal fun flagged(phrase: String): Int? =
    firstInvalidPhraseWord(phrase, fieldFocused = true) { it in PHRASE_24.split(' ') }

/** [phrase] with its word at [MISSPELLED_POSITION] misspelled, and a space to end that word. */
internal fun misspelled(phrase: String): String =
    phrase
        .split(' ')
        .mapIndexed { index, word ->
            if (index == MISSPELLED_POSITION - 1) word.dropLast(1) + "q" else word
        }
        .joinToString(" ") + " "

internal const val SCREEN_TAG = "phrase_screen"
// The width most phones have, and the narrowest the three-column grid is built for.
internal val PHONE = DpSize(360.dp, 740.dp)
// The smallest phone the app supports: the way on must be in view there without scrolling.
internal val SMALL_PHONE = DpSize(360.dp, 640.dp)
internal const val LARGE_FONT = 1.3f
// The end of the font size setting since Android 14.
internal const val LARGEST_FONT = 2f
internal val FONT_SCALES = listOf(1f, LARGEST_FONT)
internal const val KEYBOARD_TIMEOUT_MS = 10_000L
// Longer than the keyboard's slide, which moves the layout on every frame until it ends.
internal const val SETTLED_MS = 500L
// The shipped languages Android carries hyphenation patterns for. Finnish, Romanian and
// Turkish have none on the platform, and the others break lines without hyphens.
internal val HYPHENATED_LOCALES =
    setOf("en", "da", "de", "es", "fr", "it", "nb", "nl", "pl", "pt", "ru", "sv", "uk")

internal val DEFAULT_LOCALES = listOf("en", "de", "ru", "fi", "ar", "my")
internal val ALL_LOCALES =
    listOf(
        "en",
        "ar",
        "da",
        "de",
        "es",
        "fa",
        "fi",
        "fr",
        "it",
        "ja",
        "ko",
        "my",
        "nb",
        "nl",
        "pl",
        "pt",
        "ro",
        "ru",
        "sv",
        "th",
        "tr",
        "uk",
        "zh-CN",
        "zh-TW",
    )

// The 24 widest words of the list in the app's typeface, widest first: a grid that holds
// these holds any phrase. Not a wallet: the words carry no checksum.
internal const val PHRASE_24 =
    "mushroom remember document december hedgehog maximum champion cinnamon announce " +
        "tomorrow exchange mechanic mountain minimum cupboard awesome symptom empower " +
        "mosquito kangaroo economy resemble company someone"
internal val PHRASE_12 = PHRASE_24.split(' ').take(12).joinToString(" ")
internal val PHRASES = listOf(PHRASE_12, PHRASE_24)
internal const val MISSPELLED_POSITION = 2
