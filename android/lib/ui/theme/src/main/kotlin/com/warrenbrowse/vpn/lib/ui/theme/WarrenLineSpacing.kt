package com.warrenbrowse.vpn.lib.ui.theme

import androidx.compose.runtime.Composable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.unit.TextUnit
import java.util.Locale

/**
 * How the app's lines of text are spaced, for the language it is shown in.
 *
 * Burmese, Thai, Arabic, Persian and the other scripts whose marks stack above and below their
 * letters are drawn by a system fallback font, since Instrument Sans lacks them. Android sets each
 * line at the height of the fonts drawn on it, and grows it for such a fallback font, only when the
 * text has no line height of its own: at the design's fixed line heights the marks of one line
 * touched the next. iOS sets the same languages in its system face for the same reason; the list is
 * shared in `fixtures/client-rules/tall_script_languages.json`.
 */
enum class WarrenLineSpacing {
    /** The design's line heights. */
    Designed,

    /** No line height of the app's own: each line is as tall as the fonts drawn on it. */
    Grown;

    companion object {
        /** The languages set in [Grown] lines, by primary subtag. */
        val tallScriptLanguages: Set<String> =
            setOf(
                "ar",
                "bn",
                "bo",
                "dz",
                "fa",
                "gu",
                "hi",
                "hy",
                "km",
                "kn",
                "lo",
                "ml",
                "mr",
                "my",
                "ne",
                "or",
                "pa",
                "si",
                "ta",
                "te",
                "th",
                "ug",
                "ur",
                "vi",
            )

        fun of(locale: Locale): WarrenLineSpacing =
            if (locale.language in tallScriptLanguages) Grown else Designed
    }
}

internal val LocalWarrenLineSpacing = staticCompositionLocalOf { WarrenLineSpacing.Designed }

/**
 * [designed], the line height a text style asks for, in the languages set on the design's line
 * heights, and none in those whose lines grow with their script ([WarrenLineSpacing.Grown]).
 */
@Composable
@ReadOnlyComposable
fun lineHeightFor(designed: TextUnit): TextUnit =
    when (LocalWarrenLineSpacing.current) {
        WarrenLineSpacing.Designed -> designed
        WarrenLineSpacing.Grown -> TextUnit.Unspecified
    }
