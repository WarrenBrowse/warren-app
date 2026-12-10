package com.warrenbrowse.vpn.lib.ui.theme

import androidx.compose.material3.Typography
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.isSpecified
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures.boolean
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures.cases
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures.string
import java.util.Locale
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import org.junit.jupiter.api.Test

/**
 * The languages set on lines as tall as their script, replayed from
 * `fixtures/client-rules/tall_script_languages.json`, the file the iOS reader replays too, and the
 * styles the theme gives them. That their marks then clear the next line is measured on a device by
 * `TallScriptLinesTest`.
 */
class LineSpacingTest {

    private val fixture = ClientRulesFixtures.load("tall_script_languages.json")

    @Test
    fun `the tall-script languages are the shared ones`() {
        val shared = fixture["languages"]!!.jsonArray.map { it.jsonPrimitive.content }.toSet()
        assertEquals(shared, WarrenLineSpacing.tallScriptLanguages)
    }

    @Test
    fun `every fixture language tag takes the spacing the fixture names`() {
        for (case in fixture.cases("cases")) {
            val tag = case.string("tag")
            val expected =
                if (case.boolean("tall")) WarrenLineSpacing.Grown else WarrenLineSpacing.Designed
            assertEquals(expected, WarrenLineSpacing.of(Locale.forLanguageTag(tag)), tag)
        }
    }

    @Test
    fun `grown lines keep no line height of their own, in the home text and the Material scale`() {
        val styles =
            textStyles(HomeTextStyles.of(WarrenLineSpacing.Grown)) +
                textStyles(warrenMaterial3Typography(WarrenLineSpacing.Grown))
        assertTrue(styles.size > 30, "only ${styles.size} styles found")
        for ((name, style) in styles) {
            assertEquals(TextUnit.Unspecified, style.lineHeight, name)
        }
    }

    @Test
    fun `grown lines change nothing else, and designed lines keep the design's line heights`() {
        val pairs =
            textStyles(HomeTextStyles.of(WarrenLineSpacing.Designed))
                .zip(textStyles(HomeTextStyles.of(WarrenLineSpacing.Grown))) +
                textStyles(warrenMaterial3Typography(WarrenLineSpacing.Designed))
                    .zip(textStyles(warrenMaterial3Typography(WarrenLineSpacing.Grown)))
        for ((designed, grown) in pairs) {
            assertEquals(designed.first, grown.first)
            assertEquals(designed.second.copy(lineHeight = TextUnit.Unspecified), grown.second)
        }
        val home = HomeTextStyles.of(WarrenLineSpacing.Designed)
        for (style in
            listOf(
                home.pill,
                home.title,
                home.subtitle,
                home.footer,
                home.exitRow,
                home.detailsLabel,
                home.detailsChip,
                home.bannerTitle,
                home.bannerBody,
                home.bannerButton,
            )) {
            assertTrue(style.lineHeight.isSpecified, "$style")
        }
        val material = warrenMaterial3Typography(WarrenLineSpacing.Designed)
        val defaults = Typography()
        assertEquals(defaults.bodyMedium.lineHeight, material.bodyMedium.lineHeight)
        assertEquals(defaults.headlineLarge.lineHeight, material.headlineLarge.lineHeight)
    }

    /**
     * Every text style the holder exposes, by getter: a style added later is covered as well. The
     * Material scale's internal emphasized styles (a mangled `$material3` name) are left out: only
     * the library's expressive components read them, and the app has none.
     */
    private fun textStyles(holder: Any): List<Pair<String, TextStyle>> =
        holder.javaClass.methods
            .filter { it.parameterCount == 0 && it.returnType == TextStyle::class.java }
            .filterNot { '$' in it.name }
            .sortedBy { it.name }
            .map { it.name to it.invoke(holder) as TextStyle }
}
