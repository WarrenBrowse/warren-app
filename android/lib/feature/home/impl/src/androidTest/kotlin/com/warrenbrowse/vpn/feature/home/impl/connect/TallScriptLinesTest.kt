package com.warrenbrowse.vpn.feature.home.impl.connect

import android.content.Context
import android.content.res.Configuration
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Typeface
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontSynthesis
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.createFontFamilyResolver
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.test.platform.app.InstrumentationRegistry
import com.warrenbrowse.vpn.lib.ui.resource.R
import com.warrenbrowse.vpn.lib.ui.theme.HomeTextStyles
import com.warrenbrowse.vpn.lib.ui.theme.WarrenFonts
import com.warrenbrowse.vpn.lib.ui.theme.WarrenLineSpacing
import com.warrenbrowse.vpn.lib.ui.theme.warrenMaterial3Typography
import java.util.Locale
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.xmlpull.v1.XmlPullParser

/**
 * Burmese stacks its marks above and below the letters, and at the design's fixed line heights the
 * marks of one line touched the next on the home notice, the footer and the connection details.
 * Measured with the fonts the device draws the app's own strings in, for every language the app
 * ships: the languages the theme sets on grown lines keep their marks apart in every text style,
 * and every other language draws no mark beyond those of the accented Latin the design's line
 * heights were drawn for.
 */
class TallScriptLinesTest {
    private val context: Context = InstrumentationRegistry.getInstrumentation().targetContext
    private val density = Density(context)
    private val fontFamilyResolver = createFontFamilyResolver(context)
    private val measurer = TextMeasurer(fontFamilyResolver, density, LayoutDirection.Ltr)
    private val languages = shippedLanguages()

    @Test
    fun theLanguagesOnGrownLinesKeepTheirMarksClearOfTheNextLine() {
        val grown = languages.filter { WarrenLineSpacing.of(it) == WarrenLineSpacing.Grown }
        assertTrue(grown.size >= 4, "only ${grown.map { it.toLanguageTag() }} on grown lines")
        // Marks may touch within a dp, as on iOS within a point: Android's compact Thai face
        // brings a tone mark stacked over a vowel to 0.6 dp of a vowel below, at every size.
        val tolerance = density.density
        val failures = buildList {
            for (locale in grown) {
                val lines = linesOfTheStringsIn(locale)
                val styles =
                    textStyles(HomeTextStyles.of(WarrenLineSpacing.Grown)) +
                        textStyles(warrenMaterial3Typography(WarrenLineSpacing.Grown))
                // Ink grows with the size, so the extreme lines of a face are found once.
                val extremes = HashMap<Typeface, Pair<String, String>>()
                for ((name, style) in styles) {
                    val typeface = typefaceOf(style)
                    val size = with(density) { style.fontSize.toPx() }
                    val (deepest, tallest) =
                        extremes.getOrPut(typeface) {
                            val inks = lines.map { it to ink(it, typeface, REFERENCE_SIZE) }
                            inks.maxBy { it.second.bottom }.first to
                                inks.minBy { it.second.top }.first
                        }
                    val below = ink(deepest, typeface, size).bottom
                    val above = -ink(tallest, typeface, size).top
                    val layout =
                        measurer.measure(
                            "$deepest\n$tallest",
                            style,
                            softWrap = false,
                            constraints = Constraints(),
                        )
                    val pitch = layout.getLineBaseline(1) - layout.getLineBaseline(0)
                    if (pitch < below + above - tolerance) {
                        add(
                            "${locale.toLanguageTag()} $name: lines $pitch px apart, marks " +
                                "need $below + $above, from \"$deepest\" over \"$tallest\"",
                        )
                    }
                }
            }
        }
        assertTrue(failures.isEmpty(), failures.joinToString("\n"))
    }

    /**
     * The design's line heights are the desktop's, drawn for Instrument Sans: its accented capitals
     * (the Nordic ring, the Romanian circumflex) and its deepest marks (the Romanian comma below,
     * the Polish ogonek, brackets) are the extremes they were set for. A language whose strings a
     * fallback font draws further than that needs grown lines.
     */
    @Test
    fun theLanguagesOnTheDesignedLinesDrawNoMarkBeyondTheDesignsLatin() {
        val designed = languages.filter { WarrenLineSpacing.of(it) == WarrenLineSpacing.Designed }
        assertTrue(designed.size > 15, "only ${designed.map { it.toLanguageTag() }} designed")
        val sans = typefaceOf(TextStyle(fontFamily = WarrenFonts.sans))
        val latin = ink(DESIGN_LATIN, sans, REFERENCE_SIZE)
        // A pixel at the reference size: a hundredth of the font size.
        val tolerance = REFERENCE_SIZE / 100
        val failures = buildList {
            for (locale in designed) {
                val beyond =
                    linesOfTheStringsIn(locale)
                        .map { it to ink(it, sans, REFERENCE_SIZE) }
                        .filter { (_, ink) ->
                            ink.top < latin.top - tolerance || ink.bottom > latin.bottom + tolerance
                        }
                if (beyond.isNotEmpty()) {
                    val (line, ink) = beyond.maxBy { (_, ink) -> ink.height() }
                    add(
                        "${locale.toLanguageTag()}: ${beyond.size} lines beyond the design's " +
                            "Latin ${latin.top}..${latin.bottom}, up to ${ink.top}..${ink.bottom} " +
                            "for \"$line\"",
                    )
                }
            }
        }
        assertTrue(failures.isEmpty(), failures.joinToString("\n"))
    }

    /** The languages the picker offers, from the locale config the manifest points at. */
    private fun shippedLanguages(): List<Locale> {
        val parser = context.resources.getXml(R.xml.locales_config)
        val languages = buildList {
            while (parser.next() != XmlPullParser.END_DOCUMENT) {
                if (parser.eventType == XmlPullParser.START_TAG && parser.name == "locale") {
                    add(Locale.forLanguageTag(parser.getAttributeValue(ANDROID_NS, "name")))
                }
            }
        }
        assertTrue(languages.size > 20, "only $languages in the locale config")
        return languages
    }

    /** Every line of every string the app shows, in [locale]. */
    private fun linesOfTheStringsIn(locale: Locale): List<String> {
        val configuration = Configuration(context.resources.configuration)
        configuration.setLocale(locale)
        val localized = context.createConfigurationContext(configuration)
        val lines =
            R.string::class
                .java
                .fields
                .map { localized.getString(it.getInt(null)) }
                .flatMap { it.lines() }
                .filter { it.isNotBlank() }
                .distinct()
        assertTrue(lines.size > 100, "${locale.toLanguageTag()}: only ${lines.size} lines")
        return lines
    }

    private fun typefaceOf(style: TextStyle): Typeface =
        fontFamilyResolver
            .resolve(
                style.fontFamily,
                style.fontWeight ?: FontWeight.Normal,
                FontStyle.Normal,
                FontSynthesis.All,
            )
            .value as Typeface

    /**
     * The ink of [text] around its baseline, drawn by [typeface] and the system fallbacks: the
     * bounds of the glyph outlines, unrounded.
     */
    private fun ink(text: String, typeface: Typeface, size: Float): RectF {
        val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        paint.typeface = typeface
        paint.textSize = size
        val outline = Path()
        paint.getTextPath(text, 0, text.length, 0f, 0f, outline)
        val bounds = RectF()
        outline.computeBounds(bounds, true)
        return bounds
    }

    /**
     * Every text style the holder exposes, by getter: a style added later is measured as well. The
     * Material scale's internal emphasized styles (a mangled `$material3` name) are left out: only
     * the library's expressive components read them, and the app has none.
     */
    private fun textStyles(holder: Any): List<Pair<String, TextStyle>> =
        holder.javaClass.methods
            .filter { it.parameterCount == 0 && it.returnType == TextStyle::class.java }
            .filterNot { '$' in it.name }
            .map { it.name.removePrefix("get") to it.invoke(holder) as TextStyle }

    private companion object {
        const val ANDROID_NS = "http://schemas.android.com/apk/res/android"
        const val REFERENCE_SIZE = 100f

        /** The highest and deepest marks of the Latin alphabets the app ships. */
        const val DESIGN_LATIN = "ÅÂÎÉ gjpqy ąçşț ()[]|"
    }
}
