package com.warrenbrowse.vpn.lib.ui.designsystem

import androidx.compose.foundation.layout.Column
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.DeviceConfigurationOverride
import androidx.compose.ui.test.ExperimentalTestApi
import androidx.compose.ui.test.FontScale
import androidx.compose.ui.test.ForcedSize
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.then
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import com.warrenbrowse.vpn.screen.test.createEdgeToEdgeComposeExtension
import com.warrenbrowse.vpn.screen.test.setContentWithTheme
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.extension.RegisterExtension

/**
 * A button label that does not fit one line wraps onto the next, on every button of the design
 * system: an ellipsis hides the end of the action, which in German is the verb that names it.
 */
@OptIn(ExperimentalTestApi::class)
class WarrenButtonLabelTest {
    @JvmField @RegisterExtension val composeExtension = createEdgeToEdgeComposeExtension()

    @Test
    fun aLabelTooLongForOneLineWrapsOnEveryButton() =
        composeExtension.use {
            setContentWithTheme {
                DeviceConfigurationOverride(
                    DeviceConfigurationOverride.FontScale(LARGEST_FONT) then
                        DeviceConfigurationOverride.ForcedSize(DpSize(360.dp, 1200.dp))
                ) {
                    Column {
                        PrimaryButton(onClick = {}, text = LABEL)
                        VariantButton(onClick = {}, text = LABEL)
                        NegativeButton(onClick = {}, text = LABEL)
                        PrimaryTextButton(onClick = {}, text = LABEL)
                        NegativeOutlinedButton(onClick = {}, text = LABEL)
                    }
                }
            }

            val labels =
                onAllNodesWithText(LABEL, useUnmergedTree = true).fetchSemanticsNodes().map {
                    requireNotNull(it.textLayout()) { "a label reports no text layout" }
                }

            assertEquals(BUTTONS, labels.size, "labels found")
            assertEquals(
                List(BUTTONS) { "wrapped whole" },
                labels.map {
                    when {
                        (0 until it.lineCount).any(it::isLineEllipsized) -> "cut with an ellipsis"
                        it.lineCount < 2 -> "fits one line, so proves nothing"
                        else -> "wrapped whole"
                    }
                },
            )
        }

    private fun SemanticsNode.textLayout(): TextLayoutResult? {
        val results = mutableListOf<TextLayoutResult>()
        config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
        return results.firstOrNull()
    }

    private companion object {
        // Longer than the German beta refresh that lost its end at the largest font, so that it
        // overruns the text buttons too, whose padding is narrower.
        const val LABEL = "Den Beta-Zugang jetzt aktualisieren"
        const val BUTTONS = 5
        // The end of the font size setting since Android 14.
        const val LARGEST_FONT = 2f
    }
}
