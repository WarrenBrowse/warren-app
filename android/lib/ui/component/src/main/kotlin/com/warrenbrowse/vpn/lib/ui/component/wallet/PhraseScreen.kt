package com.warrenbrowse.vpn.lib.ui.component.wallet

import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.intl.LocaleList
import androidx.compose.ui.text.style.Hyphens
import androidx.compose.ui.text.style.LineBreak
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import com.warrenbrowse.vpn.lib.ui.theme.color.Alpha20

/**
 * The type of a screen that shows or takes a recovery phrase. At the largest font a German or
 * Russian word is wider than the screen, and without a hyphenation point it would be broken
 * anywhere, with nothing to say the word goes on. The language is the screen's own, since the
 * hyphenation patterns are chosen by it.
 *
 * The words of a phrase are never hyphenated: [MnemonicDisplay] and [MnemonicInput] set their own
 * style, since a hyphen inside a word would be copied onto the paper.
 */
@Composable
fun PhraseScreenTypography(content: @Composable () -> Unit) {
    val locales = LocaleList(LocalConfiguration.current.locales.toLanguageTags())
    MaterialTheme(typography = MaterialTheme.typography.hyphenated(locales), content = content)
}

internal fun Typography.hyphenated(locales: LocaleList): Typography {
    val hyphenate = { style: TextStyle ->
        style.copy(hyphens = Hyphens.Auto, lineBreak = LineBreak.Paragraph, localeList = locales)
    }
    return copy(
        displayLarge = hyphenate(displayLarge),
        displayMedium = hyphenate(displayMedium),
        displaySmall = hyphenate(displaySmall),
        headlineLarge = hyphenate(headlineLarge),
        headlineMedium = hyphenate(headlineMedium),
        headlineSmall = hyphenate(headlineSmall),
        titleLarge = hyphenate(titleLarge),
        titleMedium = hyphenate(titleMedium),
        titleSmall = hyphenate(titleSmall),
        bodyLarge = hyphenate(bodyLarge),
        bodyMedium = hyphenate(bodyMedium),
        bodySmall = hyphenate(bodySmall),
        labelLarge = hyphenate(labelLarge),
        labelMedium = hyphenate(labelMedium),
        labelSmall = hyphenate(labelSmall),
    )
}

/**
 * The action that leads on from a phrase screen, pinned under the content that scrolls. A 24-word
 * phrase at a large font is taller than a small phone, and a button at the end of the scroll is one
 * the user has to go looking for. The rule above it shows while content is hidden under it. The
 * scaffold that holds it pads for the keyboard, which keeps it above the keyboard too.
 */
@Composable
fun PhraseScreenFooter(
    scrollState: ScrollState,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    Surface(modifier = modifier.fillMaxWidth(), color = MaterialTheme.colorScheme.surface) {
        Column {
            if (scrollState.canScrollForward) {
                HorizontalDivider(color = MaterialTheme.colorScheme.onSurface.copy(alpha = Alpha20))
            }
            Column(
                modifier =
                    Modifier.fillMaxWidth()
                        .navigationBarsPadding()
                        .padding(horizontal = Dimens.sideMargin, vertical = Dimens.mediumPadding),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(Dimens.buttonSpacing),
                content = content,
            )
        }
    }
}
