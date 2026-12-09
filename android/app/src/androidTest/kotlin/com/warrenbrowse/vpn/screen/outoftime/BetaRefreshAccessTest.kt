package com.warrenbrowse.vpn.screen.outoftime

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toPixelMap
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.ForcedSize
import androidx.compose.ui.test.Locales
import androidx.compose.ui.test.captureToImage
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.then
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import com.warrenbrowse.vpn.lib.ui.theme.color.positive
import com.warrenbrowse.vpn.screen.test.createEdgeToEdgeComposeExtension
import com.warrenbrowse.vpn.screen.test.setContentWithTheme
import kotlin.math.abs
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.RegisterExtension

/**
 * The beta out-of-time screen has one way back, the refresh of the free access. Its label is read
 * whole in the longest language at the largest font, and it takes the positive style desktop gives
 * it (`variant="success"`), not the charcoal of a secondary action.
 */
@OptIn(ExperimentalTestApi::class)
class BetaRefreshAccessTest {
    @JvmField @RegisterExtension val composeExtension = createEdgeToEdgeComposeExtension()

    @Test
    fun theRefreshLabelWrapsInGermanAtTheLargestFontInsteadOfLosingItsEnd() =
        composeExtension.use {
            setContentWithTheme {
                OnNarrowPhone(locale = "de", fontScale = LARGEST_FONT) {
                    BetaRefreshAccess(refreshFailed = false, checking = false, onRefresh = {})
                }
            }

            val label = onNodeWithText(GERMAN_REFRESH, useUnmergedTree = true).fetchSemanticsNode()
            val layout = requireNotNull(label.textLayout()) { "the label reports no text layout" }

            assertTrue(
                (0 until layout.lineCount).none { layout.isLineEllipsized(it) },
                "the label is cut with an ellipsis",
            )
            // The label does not fit one line here, so this is the case that used to cut it.
            assertTrue(layout.lineCount > 1, "the label fits ${layout.lineCount} line here")
        }

    @Test
    fun theRefreshTakesThePositiveButtonStyle() =
        composeExtension.use {
            var positive = Color.Unspecified
            setContentWithTheme {
                positive = MaterialTheme.colorScheme.positive
                OnNarrowPhone(locale = "en", fontScale = 1f) {
                    BetaRefreshAccess(refreshFailed = false, checking = false, onRefresh = {})
                }
            }

            val button = onNode(hasText(ENGLISH_REFRESH) and hasClickAction()).captureToImage()
            // Inside the container, clear of the rounded corner and of the centred label.
            val container = button.toPixelMap()[button.width / CONTAINER_SAMPLE, button.height / 2]

            assertTrue(positive.closeTo(container), "container $container, positive $positive")
        }

    private fun SemanticsNode.textLayout(): TextLayoutResult? {
        val results = mutableListOf<TextLayoutResult>()
        config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
        return results.firstOrNull()
    }

    private fun Color.closeTo(other: Color): Boolean =
        abs(red - other.red) < TOLERANCE &&
            abs(green - other.green) < TOLERANCE &&
            abs(blue - other.blue) < TOLERANCE

    private companion object {
        const val GERMAN_REFRESH = "Beta-Zugang aktualisieren"
        const val ENGLISH_REFRESH = "Refresh beta access"
        // The end of the font size setting since Android 14.
        const val LARGEST_FONT = 2f
        const val CONTAINER_SAMPLE = 20
        const val TOLERANCE = 0.02f
    }
}

@OptIn(ExperimentalTestApi::class)
@Composable
private fun OnNarrowPhone(locale: String, fontScale: Float, content: @Composable () -> Unit) {
    DeviceConfigurationOverride(
        DeviceConfigurationOverride.Locales(LocaleList(locale)) then
            DeviceConfigurationOverride.FontScale(fontScale) then
            DeviceConfigurationOverride.ForcedSize(DpSize(360.dp, 640.dp))
    ) {
        content()
    }
}
