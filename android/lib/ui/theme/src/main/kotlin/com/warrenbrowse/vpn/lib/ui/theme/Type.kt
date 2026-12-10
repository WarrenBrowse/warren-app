package com.warrenbrowse.vpn.lib.ui.theme

import androidx.compose.material3.Typography
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.ReadOnlyComposable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import com.warrenbrowse.vpn.lib.ui.theme.tokens.DesignTokens

/*
The app currently uses the following text styles directly in the code:
headlineLarge (32sp 700 weight) -> Used for title in PrivacyDisclaimer, Welcome and Login
headlineSmall (24sp 600 weight) -> Used for title in DeviceRevoked, ReportAProblem etc
titleLarge (22sp 600 weight) -> Used for Connection status and location
titleMedium (16sp 600 weight) -> Used for cell header text and button text
bodyLarge (16sp 400 weight) -> Used for title in two row cells and some other non-standard cells
bodyMedium (14sp 400 weight) -> Used for descriptions in screens and descriptions for cells
bodySmall (12sp 400 weight) -> Disclaimer texts and error texts under inputs
labelLarge (14sp 500 weight) -> Cell that are not header cells, Dialog texts, device name and expiry
 */

/**
 * The desktop typefaces, bundled from the same files the Electron app ships
 * (`desktop/packages/mullvad-vpn/assets/fonts`): Instrument Sans for every title, body and label,
 * JetBrains Mono for keys, codes and host names. Neither carries Cyrillic; Android falls back to
 * the system face for those glyphs on its own, which is what the desktop's Open Sans fallback does
 * there.
 */
object WarrenFonts {
    val sans: FontFamily =
        FontFamily(
            Font(R.font.instrument_sans_regular, FontWeight.Normal),
            Font(R.font.instrument_sans_medium, FontWeight.Medium),
            Font(R.font.instrument_sans_semibold, FontWeight.SemiBold),
            Font(R.font.instrument_sans_bold, FontWeight.Bold),
        )

    val mono: FontFamily =
        FontFamily(
            Font(R.font.jetbrains_mono_regular, FontWeight.Normal),
            Font(R.font.jetbrains_mono_medium, FontWeight.Medium),
        )
}

/** The Material type scale in the desktop faces, spaced for [lineSpacing]. */
fun warrenMaterial3Typography(lineSpacing: WarrenLineSpacing): Typography =
    when (lineSpacing) {
        WarrenLineSpacing.Designed -> designedMaterial3Typography
        WarrenLineSpacing.Grown -> grownMaterial3Typography
    }

private val designedMaterial3Typography =
    with(Typography()) {
        this.copy(
            displayLarge = displayLarge.merge(fontFamily = WarrenFonts.sans),
            displayMedium = displayMedium.merge(fontFamily = WarrenFonts.sans),
            displaySmall = displaySmall.merge(fontFamily = WarrenFonts.sans),
            headlineLarge =
                headlineLarge.merge(fontFamily = WarrenFonts.sans, fontWeight = FontWeight.Bold),
            headlineMedium =
                headlineMedium.merge(
                    fontFamily = WarrenFonts.sans,
                    fontWeight = FontWeight.SemiBold,
                ),
            headlineSmall =
                headlineSmall.merge(
                    fontFamily = WarrenFonts.sans,
                    fontWeight = FontWeight.SemiBold,
                ),
            titleLarge =
                titleLarge.merge(fontFamily = WarrenFonts.sans, fontWeight = FontWeight.SemiBold),
            titleMedium =
                titleMedium.merge(fontFamily = WarrenFonts.sans, fontWeight = FontWeight.SemiBold),
            titleSmall = titleSmall.merge(fontFamily = WarrenFonts.sans),
            bodyLarge = bodyLarge.merge(fontFamily = WarrenFonts.sans),
            bodyMedium = bodyMedium.merge(fontFamily = WarrenFonts.sans),
            bodySmall = bodySmall.merge(fontFamily = WarrenFonts.sans),
            labelLarge = labelLarge.merge(fontFamily = WarrenFonts.sans),
            labelMedium = labelMedium.merge(fontFamily = WarrenFonts.sans),
            labelSmall = labelSmall.merge(fontFamily = WarrenFonts.sans),
        )
    }

private val grownMaterial3Typography =
    with(designedMaterial3Typography) {
        copy(
            displayLarge = displayLarge.grown(),
            displayMedium = displayMedium.grown(),
            displaySmall = displaySmall.grown(),
            headlineLarge = headlineLarge.grown(),
            headlineMedium = headlineMedium.grown(),
            headlineSmall = headlineSmall.grown(),
            titleLarge = titleLarge.grown(),
            titleMedium = titleMedium.grown(),
            titleSmall = titleSmall.grown(),
            bodyLarge = bodyLarge.grown(),
            bodyMedium = bodyMedium.grown(),
            bodySmall = bodySmall.grown(),
            labelLarge = labelLarge.grown(),
            labelMedium = labelMedium.grown(),
            labelSmall = labelSmall.grown(),
        )
    }

private fun TextStyle.grown(): TextStyle = copy(lineHeight = TextUnit.Unspecified)

private fun TextStyle.spacedFor(lineSpacing: WarrenLineSpacing): TextStyle =
    when (lineSpacing) {
        WarrenLineSpacing.Designed -> this
        WarrenLineSpacing.Grown -> grown()
    }

/**
 * The home screen's text, at the desktop home sizes (`homeTokens`): the status pill, the title and
 * its subtitle, the location row, the action button, the chips, the beta line and the footer,
 * spaced for [lineSpacing]. Colours come from the surfaces of the resolved theme, so none is set
 * here. Read through [HomeTypography], which follows the language the app is shown in.
 */
@Immutable
class HomeTextStyles private constructor(lineSpacing: WarrenLineSpacing) {
    val pill =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight(DesignTokens.Home.Pill.TextWeight),
                fontSize = DesignTokens.Home.Pill.TextSize,
                lineHeight = DesignTokens.Home.Pill.TextSize * LINE_HEIGHT_TIGHT,
            )
            .spacedFor(lineSpacing)
    val title =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight(DesignTokens.Home.Title.TextWeight),
                fontSize = DesignTokens.Home.Title.TextSize,
                lineHeight = DesignTokens.Home.Title.TextSize * LINE_HEIGHT_TIGHT,
                letterSpacing = DesignTokens.Home.Title.LetterSpacingEm.em,
            )
            .spacedFor(lineSpacing)
    val subtitle =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight.Normal,
                fontSize = DesignTokens.Home.Subtitle.TextSize,
                lineHeight = DesignTokens.Home.Subtitle.LineHeight.value.sp,
            )
            .spacedFor(lineSpacing)
    val subtitleMono =
        TextStyle(
            fontFamily = WarrenFonts.mono,
            fontWeight = FontWeight.Normal,
            fontSize = DesignTokens.Home.Subtitle.MonoSize,
        )
    val location =
        TextStyle(
            fontFamily = WarrenFonts.sans,
            fontWeight = FontWeight(DesignTokens.Home.Controls.LabelWeight),
            fontSize = DesignTokens.Home.Controls.LabelSize,
        )
    val change =
        TextStyle(
            fontFamily = WarrenFonts.sans,
            fontWeight = FontWeight.Normal,
            fontSize = DesignTokens.Home.Controls.ChangeSize,
        )
    val button =
        TextStyle(
            fontFamily = WarrenFonts.sans,
            fontWeight = FontWeight(DesignTokens.Home.Controls.ButtonTextWeight),
            fontSize = DesignTokens.Home.Controls.ButtonTextSize,
        )
    val chip =
        TextStyle(
            fontFamily = WarrenFonts.sans,
            fontWeight = FontWeight.Normal,
            fontSize = DesignTokens.Home.Chips.TextSize,
        )
    val footer =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight.Normal,
                fontSize = DesignTokens.Home.Footer.TextSize,
                lineHeight = FOOTER_LINE_HEIGHT,
            )
            .spacedFor(lineSpacing)
    val footerMono = footer.copy(fontFamily = WarrenFonts.mono)
    val exitLoad =
        TextStyle(
            fontFamily = WarrenFonts.sans,
            fontWeight = FontWeight.SemiBold,
            fontSize = DesignTokens.Home.Subtitle.MonoSize,
            fontFeatureSettings = "tnum",
        )
    // The beta label and its cap open the footer's end in bold (desktop FooterBeta, mockup 8d).
    val footerBeta = footer.copy(fontWeight = FontWeight.Bold)
    // The exit row's host name (desktop StyledExitText), in the mono face.
    val exitRow =
        TextStyle(
                fontFamily = WarrenFonts.mono,
                fontWeight = FontWeight.Normal,
                fontSize = DesignTokens.Home.ExitRow.TextSize,
                lineHeight = DesignTokens.Home.Subtitle.LineHeight.value.sp,
            )
            .spacedFor(lineSpacing)
    // The connection details card: labels and values at 12, addresses in the mono face at 11,
    // the "active" chip at 10.
    val detailsLabel =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight.Normal,
                fontSize = DesignTokens.Home.Details.TextSize,
                lineHeight = DesignTokens.Home.Details.TextSize * LINE_HEIGHT_DETAILS,
            )
            .spacedFor(lineSpacing)
    val detailsValue = detailsLabel
    val detailsValueStrong =
        detailsLabel.copy(fontWeight = FontWeight(DesignTokens.Home.Details.ValueWeight))
    val detailsMono =
        detailsLabel.copy(
            fontFamily = WarrenFonts.mono,
            fontSize = DesignTokens.Home.Details.MonoSize,
        )
    val detailsChip =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight(DesignTokens.Home.Details.ChipWeight),
                fontSize = DesignTokens.Home.Details.ChipSize,
                lineHeight = DesignTokens.Home.Details.ChipSize * LINE_HEIGHT_TIGHT,
            )
            .spacedFor(lineSpacing)
    // The home notice (desktop NotificationBanner, mockup): a 13 title over an 11 body, and the
    // 12 label of its button.
    val bannerTitle =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight(DesignTokens.Home.Notice.TitleWeight),
                fontSize = DesignTokens.Home.Notice.TitleSize,
                lineHeight = BANNER_TITLE_LINE_HEIGHT,
            )
            .spacedFor(lineSpacing)
    val bannerBody =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight.Normal,
                fontSize = DesignTokens.Home.Notice.BodySize,
                lineHeight = BANNER_BODY_LINE_HEIGHT,
            )
            .spacedFor(lineSpacing)
    val bannerButton =
        TextStyle(
                fontFamily = WarrenFonts.sans,
                fontWeight = FontWeight(DesignTokens.Home.Notice.ButtonTextWeight),
                fontSize = DesignTokens.Home.Notice.ButtonTextSize,
                lineHeight = BANNER_BUTTON_LINE_HEIGHT,
            )
            .spacedFor(lineSpacing)

    companion object {
        private val designed = HomeTextStyles(WarrenLineSpacing.Designed)
        private val grown = HomeTextStyles(WarrenLineSpacing.Grown)

        fun of(lineSpacing: WarrenLineSpacing): HomeTextStyles =
            when (lineSpacing) {
                WarrenLineSpacing.Designed -> designed
                WarrenLineSpacing.Grown -> grown
            }
    }
}

internal val LocalHomeTextStyles = staticCompositionLocalOf {
    HomeTextStyles.of(WarrenLineSpacing.Designed)
}

/** The home screen's text in the language the app is shown in. */
val HomeTypography: HomeTextStyles
    @Composable @ReadOnlyComposable get() = LocalHomeTextStyles.current

private const val LINE_HEIGHT_TIGHT = 1.2f
// The desktop details grid sets its text at line-height 1.25.
private const val LINE_HEIGHT_DETAILS = 1.25f
private val FOOTER_LINE_HEIGHT = 16.sp
private val BANNER_TITLE_LINE_HEIGHT = 17.sp
private val BANNER_BODY_LINE_HEIGHT = 15.sp
private val BANNER_BUTTON_LINE_HEIGHT = 16.sp
