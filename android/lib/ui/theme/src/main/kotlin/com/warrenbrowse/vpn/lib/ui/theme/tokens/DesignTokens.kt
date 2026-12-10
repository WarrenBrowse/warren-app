// GENERATED FILE, DO NOT EDIT.
//
// scripts/design-tokens/gen.mjs writes this object from design-tokens.json, which
// is itself derived from the desktop token sources named in the JSON. The
// desktop is the source of truth for every value; DesignTokensGateTest fails
// when this file was generated from another revision of the JSON, and
// test/unit/design-tokens.spec.ts fails when the JSON is stale against the
// desktop. Regenerate with `node scripts/design-tokens/gen.mjs`.
package com.warrenbrowse.vpn.lib.ui.theme.tokens

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** SHA-256 of design-tokens.json at generation time. */
const val DESIGN_TOKENS_SHA256 = "9e465dc53a93b5f863b9882d28fa6cd6745101e0c236dc889ad549ff7782817c"

@Suppress("MagicNumber", "unused")
object DesignTokens {
    object Colors {
        val White = Color(0xFFF7F7F8)
        val WhiteAlpha80 = Color(0xCCF7F7F8)
        val WhiteAlpha60 = Color(0x99F7F7F8)
        val WhiteAlpha40 = Color(0x66F7F7F8)
        val WhiteAlpha20 = Color(0x33F7F7F8)
        val Black = Color(0xFF000000)
        val BlackAlpha80 = Color(0xCC000000)
        val BlackAlpha60 = Color(0x99000000)
        val BlackAlpha50 = Color(0x80000000)
        val BlackAlpha40 = Color(0x66000000)
        val Red = Color(0xFFCA4C38)
        val NewRed = Color(0xFFD66046)
        val RedAlpha40 = Color(0x66CA4C38)
        val Red80 = Color(0xFFB04434)
        val Red40 = Color(0xFF64322C)
        val Green = Color(0xFF6EA24E)
        val GreenAlpha40 = Color(0x666EA24E)
        val Green80 = Color(0xFF5E8E42)
        val Green40 = Color(0xFF3A5630)
        val Orange = Color(0xFFE07A28)
        val OrangeAlpha40 = Color(0x66E07A28)
        val Orange80 = Color(0xFFC66A22)
        val RedText = Color(0xFFE98E7A)
        val GreenText = Color(0xFF96C474)
        val OrangeText = Color(0xFFF0A360)
        val Yellow = Color(0xFFCA963C)
        val Fur = Color(0xFFD09640)
        val Nose = Color(0xFFE8C896)
        val Blue = Color(0xFF4A4846)
        val DarkBlue = Color(0xFF1F1F20)
        val Dark = Color(0xFF424140)
        val DarkerBlue50 = Color(0xFF1A1A1B)
        val DarkerBlue50Alpha80 = Color(0xCC1A1A1B)
        val DarkerBlue10 = Color(0xFF121213)
        val DarkerBlue10Alpha80 = Color(0xCC121213)
        val DarkerBlue10Alpha40 = Color(0x66121213)
        val Blue10 = Color(0xFF2A2928)
        val Blue20 = Color(0xFF302F2E)
        val Blue40 = Color(0xFF383735)
        val Blue50 = Color(0xFF403E3C)
        val Blue60 = Color(0xFF484644)
        val Blue80 = Color(0xFF504E4B)
        val WhiteOnDarkBlue5 = Color(0xFF323233)
        val WhiteOnDarkBlue10 = Color(0xFF424243)
        val WhiteOnDarkBlue20 = Color(0xFF5C5C5D)
        val WhiteOnDarkBlue40 = Color(0xFF868687)
        val WhiteOnDarkBlue50 = Color(0xFF9E9E9F)
        val WhiteOnDarkBlue60 = Color(0xFFBABABB)
        val WhiteOnDarkBlue80 = Color(0xFFE4E4E5)
        val WhiteOnBlue5 = Color(0xFF4C4B49)
        val WhiteOnBlue10 = Color(0xFF585755)
        val WhiteOnBlue20 = Color(0xFF706F6C)
        val WhiteOnBlue40 = Color(0xFF969592)
        val WhiteOnBlue50 = Color(0xFFAEADAA)
        val WhiteOnBlue60 = Color(0xFFC6C5C2)
        val WhiteOnBlue80 = Color(0xFFE2E2E0)
        val Chalk = Color(0xFFF4F0E8)
        val ChalkAlpha80 = Color(0xCCF4F0E8)
        val ChalkAlpha40 = Color(0x66F4F0E8)
        val Chalk80 = Color(0xFFECE2CC)
        val Transparent = Color(0x00000000)
    }

    object Radius {
        val Radius4 = 4.dp
        val Radius8 = 8.dp
        val Radius12 = 12.dp
        val Radius16 = 16.dp
        val Radius20 = 20.dp
        val Radius24 = 24.dp
        val Radius32 = 32.dp
        val Radius48 = 48.dp
        val RadiusFull = 1000.dp
    }

    object Spacing {
        val Spc4 = 4.dp
        val Spc8 = 8.dp
        val Spc16 = 16.dp
        val Spc24 = 24.dp
        val Spc32 = 32.dp
    }

    object FontFamilies {
        const val Sans = "Instrument Sans"
        const val Mono = "JetBrains Mono"
        const val Nunito = "Nunito"
    }

    object FontWeights {
        const val Regular = 400
        const val SemiBold = 600
        const val Bold = 700
    }

    object FontSizes {
        val Big = 32.sp
        val Large = 24.sp
        val Medium = 18.sp
        val Small = 14.sp
        val Tiny = 12.sp
        val Mini = 10.sp
    }

    object LineHeights {
        val Big = 34.sp
        val Large = 28.sp
        val Medium = 24.sp
        val Small = 20.sp
        val Tiny = 18.sp
        val Mini = 15.sp
    }

    object Surfaces {
        object Dark {
            val Card = Color(0xFF282623)
            val Line = Color(0xFF45423C)
            val ShadowSoft = Color(0x59000000)
            val ShadowStrong = Color(0x73000000)
            val Pill = Color(0xFFD9A441)
            val PillText = Color(0xFF231A06)
            val Text = Color(0xFFF2EFE6)
            val TextSecondary = Color(0xFFD6D2C8)
            val TextMuted = Color(0xFFB5B0A4)
            val Button = Color(0xFF3A3834)
            val ButtonHover = Color(0xFF45423D)
            val ButtonPressed = Color(0xFF312F2B)
            val ButtonLine = Color(0xFF55524B)
            val Exposed = Color(0xFFF08A6E)
            val ExposedWell = Color(0xFF4A2A22)
            val Connecting = Color(0xFFF0A360)
            val ConnectingWell = Color(0xFF4A341C)
            val Protected = Color(0xFF9FD07E)
            val ProtectedWell = Color(0xFF243A1F)
            val Connect = Color(0xFF3F6B2E)
            val ConnectHover = Color(0xFF487A35)
            val ConnectPressed = Color(0xFF355A27)
            val Disconnect = Color(0xFFA8381F)
            val DisconnectHover = Color(0xFFB84126)
            val DisconnectPressed = Color(0xFF8F2F1A)
            val Cancel = Color(0xFFA05818)
            val CancelHover = Color(0xFFB0621C)
            val CancelPressed = Color(0xFF8A4C15)
            val ActionText = Color(0xFFFFFFFF)
            val HomePage = Color(0xFF141311)
            val HomeText = Color(0xFFEFE9DF)
            val HomeTextSecondary = Color(0xFF9D9488)
            val HomeTextMono = Color(0xFF8A8175)
            val HomeField = Color(0xFF211F1C)
            val HomeFieldHover = Color(0xFF2B2824)
            val HomeFieldPressed = Color(0xFF1C1A18)
            val HomeFieldIcon = Color(0xFFD6CEC2)
            val HomeFooter = Color(0xFF1B1917)
            val HomeChipText = Color(0xFFC3BAAD)
            val HomeChipLine = Color(0xFF36322D)
            val HomeToolbar = Color(0xB8141311)
            val HomeToolbarLine = Color(0x0FFFFFFF)
            val HomeToolbarShadow = Color(0x00000000)
            val HomeBadge = Color(0xFFEFB062)
            val HomeBadgeRing = Color(0xFF1D1B18)
            val HomeScrim = Color(0x66141311)
            val HomeLogoGlow = Color(0xB3FAF7F0)
            val HomePillExposed = Color(0xFFE98664)
            val HomePillExposedText = Color(0xFF1C0F0A)
            val HomePillProtected = Color(0xFF7FC581)
            val HomePillProtectedText = Color(0xFF0D160C)
            val HomePillPending = Color(0xFFEFB062)
            val HomePillPendingText = Color(0xFF211404)
            val HomePillBlocked = Color(0xFFD6CEC2)
            val HomePillBlockedText = Color(0xFF141311)
            val HomeConnect = Color(0xFF7DBD7F)
            val HomeConnectHover = Color(0xFF8CC98D)
            val HomeConnectPressed = Color(0xFF6FAC71)
            val HomeConnectText = Color(0xFF0F140E)
            val HomeDisconnectLine = Color(0xFF924D35)
            val HomeDisconnectText = Color(0xFFF6A88D)
            val HomeDisconnectHover = Color(0x1AE98664)
            val HomeCancelLine = Color(0xFF936831)
            val HomeCancelText = Color(0xFFF1C17F)
            val HomeCancelHover = Color(0x1AEFB062)
            val HomeBeta = Color(0xFFD6BB78)
            val HomeNotice = Color(0xCC141311)
            val HomeNoticeLine = Color(0x12FFFFFF)
            val HomeNoticeShadow = Color(0x99000000)
            val HomeNoticeTextSecondary = Color(0xFFA39A8D)
            val HomeNoticeUpdate = Color(0xFFEEBA70)
            val HomeNoticeAnnouncement = Color(0xFF94CCF3)
            val HomeDetails = Color(0xFF1D1B18)
            val HomeDetailsLine = Color(0xFF2C2925)
            val HomeActive = Color(0xFF6CB26F)
            val HomeActiveWell = Color(0x2E72B875)
            val HomeLoad = Color(0xFF72B875)
            val HomeLoadTrack = Color(0xFF3A352F)
            val HomeFlagLine = Color(0x1F000000)
        }

        object Light {
            val Card = Color(0xFFF7F1E3)
            val Line = Color(0xFFD9CDB2)
            val ShadowSoft = Color(0x2E3C321E)
            val ShadowStrong = Color(0x473C321E)
            val Pill = Color(0xFF7A5412)
            val PillText = Color(0xFFFFFFFF)
            val Text = Color(0xFF2A2822)
            val TextSecondary = Color(0xFF4A463D)
            val TextMuted = Color(0xFF5C574C)
            val Button = Color(0xFFEBE3D0)
            val ButtonHover = Color(0xFFE4DAC3)
            val ButtonPressed = Color(0xFFDCD0B6)
            val ButtonLine = Color(0xFFCFC2A5)
            val Exposed = Color(0xFFA3321C)
            val ExposedWell = Color(0xFFF3D9CF)
            val Connecting = Color(0xFF8A4B0F)
            val ConnectingWell = Color(0xFFF3E0C8)
            val Protected = Color(0xFF2F6A2A)
            val ProtectedWell = Color(0xFFD8E8CC)
            val Connect = Color(0xFF3F6B2E)
            val ConnectHover = Color(0xFF487A35)
            val ConnectPressed = Color(0xFF355A27)
            val Disconnect = Color(0xFFA8381F)
            val DisconnectHover = Color(0xFFB84126)
            val DisconnectPressed = Color(0xFF8F2F1A)
            val Cancel = Color(0xFFA05818)
            val CancelHover = Color(0xFFB0621C)
            val CancelPressed = Color(0xFF8A4C15)
            val ActionText = Color(0xFFFFFFFF)
            val HomePage = Color(0xFFF4F0E8)
            val HomeText = Color(0xFF221E19)
            val HomeTextSecondary = Color(0xFF6F675C)
            val HomeTextMono = Color(0xFF7A7266)
            val HomeField = Color(0xFFE8E2D6)
            val HomeFieldHover = Color(0xFFDFD8CA)
            val HomeFieldPressed = Color(0xFFD6CFC0)
            val HomeFieldIcon = Color(0xFF3A342C)
            val HomeFooter = Color(0xFFEBE5DA)
            val HomeChipText = Color(0xFF5E564B)
            val HomeChipLine = Color(0xFFD6CDBD)
            val HomeToolbar = Color(0xCCFAF7F0)
            val HomeToolbarLine = Color(0x14281E14)
            val HomeToolbarShadow = Color(0x40281E14)
            val HomeBadge = Color(0xFFD97230)
            val HomeBadgeRing = Color(0xFFFAF7F0)
            val HomeScrim = Color(0x59F4F0E8)
            val HomeLogoGlow = Color(0xB3FAF7F0)
            val HomePillExposed = Color(0xFFDF7752)
            val HomePillExposedText = Color(0xFF1C0F0A)
            val HomePillProtected = Color(0xFF67B36A)
            val HomePillProtectedText = Color(0xFF0D160C)
            val HomePillPending = Color(0xFFDF9B44)
            val HomePillPendingText = Color(0xFF211404)
            val HomePillBlocked = Color(0xFF3A342C)
            val HomePillBlockedText = Color(0xFFF4F0E8)
            val HomeConnect = Color(0xFF3B793F)
            val HomeConnectHover = Color(0xFF448648)
            val HomeConnectPressed = Color(0xFF326A36)
            val HomeConnectText = Color(0xFFFFFFFF)
            val HomeDisconnectLine = Color(0xFFC26B4C)
            val HomeDisconnectText = Color(0xFF9E4421)
            val HomeDisconnectHover = Color(0x1AC26B4C)
            val HomeCancelLine = Color(0xFFBD853F)
            val HomeCancelText = Color(0xFF8D5406)
            val HomeCancelHover = Color(0x1ABD853F)
            val HomeBeta = Color(0xFF81520A)
            val HomeNotice = Color(0xE0FAF7F0)
            val HomeNoticeLine = Color(0x14281E14)
            val HomeNoticeShadow = Color(0x59281E14)
            val HomeNoticeTextSecondary = Color(0xFF6F675C)
            val HomeNoticeUpdate = Color(0xFFA75C00)
            val HomeNoticeAnnouncement = Color(0xFF1F689D)
            val HomeDetails = Color(0xFFEBE5DA)
            val HomeDetailsLine = Color(0xFFDDD4C4)
            val HomeActive = Color(0xFF6CB26F)
            val HomeActiveWell = Color(0x2E72B875)
            val HomeLoad = Color(0xFF72B875)
            val HomeLoadTrack = Color(0xFFD6CDBD)
            val HomeFlagLine = Color(0x1F000000)
        }
    }

    object Home {
        object Hero {
            val HeaderInset = 14.dp
            val ClearMargin = 6.dp
            val LogoHeight = 37.dp
            val LogoInset = 6.dp
            const val ScrimStop = 0.34f
            val GlowWidth = 300.dp
            val GlowHeight = 150.dp
            const val FrameMs = 900
            const val CrossfadeMs = 700
            const val BulaMs = 550
            val BlurRadius = 14.dp
        }

        object Toolbar {
            val Height = 48.dp
            val Radius = 14.dp
            val PaddingHorizontal = 6.dp
            val Button = 38.dp
            val Icon = 23.dp
            val Badge = 8.dp
            val BadgeInset = 7.dp
            val BadgeRing = 2.dp
            val Blur = 10.dp
        }

        object Notice {
            val MarginTop = 10.dp
            val MaxWidth = 250.dp
            val Radius = 14.dp
            val Blur = 12.dp
            val Gap = 10.dp
            val PaddingVertical = 9.dp
            val PaddingStart = 12.dp
            val PaddingEnd = 10.dp
            val ButtonInset = 8.dp
            val Icon = 20.dp
            val Close = 18.dp
            val TitleSize = 13.sp
            const val TitleWeight = 600
            val BodySize = 11.sp
            val BodyGap = 1.dp
            val ButtonHeight = 30.dp
            val ButtonPaddingHorizontal = 12.dp
            val ButtonRadius = 9.dp
            val ButtonTextSize = 12.sp
            const val ButtonTextWeight = 600
        }

        object Panel {
            val PaddingHorizontal = 22.dp
            val Overlap = 18.dp
            val Gap = 4.dp
        }

        object Pill {
            val PaddingVertical = 7.dp
            val PaddingStart = 10.dp
            val PaddingEnd = 13.dp
            val Gap = 7.dp
            val Icon = 16.dp
            val TextSize = 13.sp
            const val TextWeight = 700
        }

        object Title {
            val MarginTop = 8.dp
            val TextSize = 26.sp
            const val TextWeight = 600
            const val LetterSpacingEm = -0.01f
        }

        object Subtitle {
            val MarginTop = 2.dp
            val PaddingVertical = 4.dp
            val LineHeight = 20.dp
            val TextSize = 13.sp
            val MonoSize = 12.sp
        }

        object ExitRow {
            val MarginTop = 2.dp
            val Outset = 8.dp
            val PaddingVertical = 4.dp
            val Radius = 8.dp
            val Gap = 10.dp
            val TextSize = 12.sp
            val Ring = 11.dp
            val RingHole = 3.dp
            val Person = 15.dp
            val PartGap = 4.dp
            val Chevron = 20.dp
            const val ChevronMs = 300
        }

        object Details {
            val MarginTop = 6.dp
            val Radius = 12.dp
            val PaddingVertical = 12.dp
            val PaddingHorizontal = 14.dp
            val ColumnGap = 16.dp
            val RowGap = 7.dp
            val TextSize = 12.sp
            const val ValueWeight = 500
            val MonoSize = 11.sp
            val DividerMargin = 2.dp
            val ChipSize = 10.sp
            const val ChipWeight = 600
            val ChipPaddingVertical = 1.dp
            val ChipPaddingHorizontal = 6.dp
        }

        object Controls {
            val MarginTop = 16.dp
            val Gap = 8.dp
            val RowHeight = 46.dp
            val Radius = 10.dp
            val Thumb = 28.dp
            val ThumbLine = 1.dp
            val PaddingStart = 10.dp
            val PaddingEnd = 14.dp
            val RowGap = 10.dp
            val LabelSize = 15.sp
            const val LabelWeight = 500
            val ChangeSize = 13.sp
            val ButtonHeight = 50.dp
            val ButtonTextSize = 15.sp
            const val ButtonTextWeight = 600
            val OutlineWidth = 1.dp
        }

        object Chips {
            val MarginTop = 12.dp
            val Height = 23.dp
            val Gap = 6.dp
            val TextSize = 11.sp
            val PaddingVertical = 3.dp
            val PaddingHorizontal = 9.dp
            val BorderWidth = 1.dp
        }

        object Footer {
            val PaddingVertical = 12.dp
            val PaddingHorizontal = 22.dp
            val TextSize = 12.sp
            val Icon = 16.dp
            val Gap = 6.dp
        }
    }

    object Navigation {
        const val Duration = 450
        const val PushNewFrom = 1f
        const val PushOldTo = -0.33f
    }
}
