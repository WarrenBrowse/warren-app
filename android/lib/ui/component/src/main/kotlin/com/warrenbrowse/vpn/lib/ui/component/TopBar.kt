@file:OptIn(ExperimentalMaterial3Api::class)

package com.warrenbrowse.vpn.lib.ui.component

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.text.TextAutoSize
import androidx.compose.foundation.text.modifiers.TextAutoSizeLayoutScope
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ContentCopy
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.LocalTextStyle
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.TopAppBarScrollBehavior
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.tooling.preview.Preview
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.warrenbrowse.vpn.lib.ui.tag.TOP_BAR_ACCOUNT_BUTTON_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.tag.TOP_BAR_SETTINGS_BUTTON_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.tag.TOP_BAR_TEST_TAG
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.ui.theme.Dimens
import com.warrenbrowse.vpn.lib.ui.theme.color.positive

@Preview
@Composable
private fun PreviewTopBar() {
    AppTheme {
        WarrenTopBar(
            containerColor = MaterialTheme.colorScheme.positive,
            iconTintColor = MaterialTheme.colorScheme.onSurface,
            onSettingsClicked = null,
            onAccountClicked = {},
        )
    }
}

@Preview(widthDp = 260)
@Composable
private fun PreviewSlimTopBar() {
    AppTheme {
        WarrenTopBar(
            containerColor = MaterialTheme.colorScheme.positive,
            iconTintColor = MaterialTheme.colorScheme.onSurface,
            onSettingsClicked = null,
            onAccountClicked = {},
        )
    }
}

@Preview
@Composable
private fun PreviewNoIconAndLogoTopBar() {
    AppTheme {
        WarrenTopBar(
            containerColor = MaterialTheme.colorScheme.positive,
            iconTintColor = MaterialTheme.colorScheme.onSurface,
            isIconAndLogoVisible = false,
            onSettingsClicked = {},
            onAccountClicked = null,
        )
    }
}

@Preview
@Composable
private fun PreviewNothingTopBar() {
    AppTheme {
        WarrenTopBar(
            containerColor = MaterialTheme.colorScheme.positive,
            iconTintColor = MaterialTheme.colorScheme.onSurface,
            isIconAndLogoVisible = false,
            onSettingsClicked = null,
            onAccountClicked = null,
        )
    }
}

// The desktop warren-wordmark.svg lockup viewport: the ears W and "arren" are
// baked as one glyph run, so the brand always reads as a single word.
private const val WARREN_LOCKUP_ASPECT = 17355f / 5720f

@Composable
fun WarrenTopBar(
    containerColor: Color,
    onSettingsClicked: (() -> Unit)?,
    onAccountClicked: (() -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
    iconTintColor: Color,
    isIconAndLogoVisible: Boolean = true,
    // The desktop header's first slot: the forum bell or lifebuoy, before the
    // account and settings glyphs. Null when the setting removed it.
    forumSlot: ForumHeaderSlot? = null,
    onForumClicked: (() -> Unit)? = null,
    // Wizard steps need a back affordance without losing the brand lockup this
    // bar exists for, so the slot lives here rather than forcing them onto the
    // titled small top bar.
    navigationIcon: @Composable () -> Unit = {},
) {
    TopAppBar(
        modifier = modifier.testTag(TOP_BAR_TEST_TAG),
        navigationIcon = navigationIcon,
        title = {
            if (isIconAndLogoVisible) {
                // Single "Warren" lockup (desktop warren-wordmark.svg): never
                // split into mark + text, the W IS the ears mark.
                BoxWithConstraints {
                    val fits = remember(maxWidth) { maxWidth > 120.dp }
                    if (fits) {
                        Icon(
                            painter = painterResource(id = R.drawable.wordmark_warren),
                            contentDescription = null, // Decorative brand lockup.
                            tint = iconTintColor,
                            modifier =
                                Modifier.height(Dimens.topBarLockupHeight)
                                    .width(Dimens.topBarLockupHeight * WARREN_LOCKUP_ASPECT),
                        )
                    }
                }
            }
        },
        actions = {
            if (forumSlot != null && onForumClicked != null) {
                ForumHeaderButton(
                    slot = forumSlot,
                    tint = iconTintColor,
                    enabled = enabled,
                    onClick = onForumClicked,
                )
            }

            if (onAccountClicked != null) {
                IconButton(
                    modifier = Modifier.testTag(TOP_BAR_ACCOUNT_BUTTON_TEST_TAG),
                    enabled = enabled,
                    onClick = onAccountClicked,
                ) {
                    Icon(
                        painter = painterResource(id = R.drawable.ic_account_outline),
                        tint = iconTintColor,
                        contentDescription = stringResource(id = R.string.settings_account),
                        modifier = Modifier.size(Dimens.topBarActionIconSize),
                    )
                }
            }

            if (onSettingsClicked != null) {
                IconButton(
                    modifier = Modifier.testTag(TOP_BAR_SETTINGS_BUTTON_TEST_TAG),
                    enabled = enabled,
                    onClick = onSettingsClicked,
                ) {
                    Icon(
                        painter = painterResource(id = R.drawable.ic_settings_outline),
                        tint = iconTintColor,
                        contentDescription = stringResource(id = R.string.settings),
                        modifier = Modifier.size(Dimens.topBarActionIconSize),
                    )
                }
            }
        },
        colors =
            TopAppBarDefaults.topAppBarColors(
                containerColor = containerColor,
                actionIconContentColor = iconTintColor,
            ),
    )
}

@Composable
fun WarrenSmallTopBar(
    title: String,
    navigationIcon: @Composable () -> Unit = {},
    actions: @Composable RowScope.() -> Unit = {},
    // Wired by the scaffold so the bar takes Material's scroll-linked container
    // transition. The title stays visible: a persistent small title is the
    // Android idiom, and only the container change was missing.
    scrollBehavior: TopAppBarScrollBehavior? = null,
    wrapTitle: Boolean = false,
) {
    if (wrapTitle) {
        WrappingTitleTopBar(title, navigationIcon, actions, scrollBehavior)
        return
    }
    TopAppBar(
        // The screen's title is its heading: TalkBack's heading navigation
        // lands on it first.
        title = {
            Text(
                text = title,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                // A title wider than the bar shrinks before it loses its end: on a phone
                // 360 dp wide "Back up your recovery phrase" was cut in twenty languages.
                autoSize =
                    TextAutoSize.StepBased(
                        minFontSize = TITLE_MIN_SP.sp,
                        maxFontSize = LocalTextStyle.current.fontSize,
                        stepSize = 1.sp,
                    ),
                modifier = Modifier.semantics { heading() },
            )
        },
        navigationIcon = navigationIcon,
        colors =
            TopAppBarDefaults.topAppBarColors(
                containerColor = MaterialTheme.colorScheme.surface,
                actionIconContentColor = MaterialTheme.colorScheme.onSurface,
            ),
        actions = actions,
        scrollBehavior = scrollBehavior,
    )
}

/**
 * Second header row for the home screen, reproducing the desktop AppMainHeader: the short public
 * key with a copy action on the left, and the remaining subscription time on the right, both over
 * the same header background.
 */
@Composable
fun WarrenMainHeaderSubRow(
    containerColor: Color,
    tintColor: Color,
    shortPubkey: String?,
    timeLeft: String?,
    onCopyPubkey: (() -> Unit)?,
) {
    Row(
        modifier =
            Modifier.fillMaxWidth()
                .background(containerColor)
                .padding(
                    start = Dimens.mediumPadding,
                    end = Dimens.smallPadding,
                    bottom = Dimens.smallPadding,
                ),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (shortPubkey != null) {
            Text(
                text = shortPubkey,
                style = MaterialTheme.typography.labelMedium,
                color = tintColor,
                maxLines = 1,
            )
            if (onCopyPubkey != null) {
                IconButton(
                    onClick = onCopyPubkey,
                    modifier = Modifier.size(Dimens.mediumPadding * 2),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ContentCopy,
                        contentDescription = stringResource(R.string.copy),
                        tint = tintColor,
                        modifier = Modifier.size(Dimens.mediumPadding),
                    )
                }
            }
        }
        Spacer(modifier = Modifier.weight(1f))
        if (timeLeft != null) {
            Text(
                text = timeLeft,
                style = MaterialTheme.typography.labelMedium,
                color = tintColor,
                maxLines = 1,
            )
        }
    }
}

/**
 * The small top bar for a screen whose title must read whole at every font size: it keeps one line
 * while the title fits on one at a size no smaller than [TITLE_MIN_SP], as the other bars do, and
 * past that wraps the title over as many lines as it takes and grows to hold them. At twice the
 * font, one line holds a few words of a German or Russian title, and the rest would be cut.
 */
@Composable
private fun WrappingTitleTopBar(
    title: String,
    navigationIcon: @Composable () -> Unit,
    actions: @Composable RowScope.() -> Unit,
    scrollBehavior: TopAppBarScrollBehavior?,
) {
    val colors =
        TopAppBarDefaults.topAppBarColors(
            containerColor = MaterialTheme.colorScheme.surface,
            actionIconContentColor = MaterialTheme.colorScheme.onSurface,
        )
    val minHeightPx =
        with(LocalDensity.current) { TopAppBarDefaults.TopAppBarExpandedHeight.toPx() }
    // The state only reports content scrolled under the bar once it knows the bar's height.
    SideEffect {
        if (scrollBehavior != null && scrollBehavior.state.heightOffsetLimit != -minHeightPx) {
            scrollBehavior.state.heightOffsetLimit = -minHeightPx
        }
    }
    val overlapped = (scrollBehavior?.state?.overlappedFraction ?: 0f) > OVERLAP_THRESHOLD
    val containerColor by
        animateColorAsState(
            targetValue = if (overlapped) colors.scrolledContainerColor else colors.containerColor,
            animationSpec = tween(durationMillis = CONTAINER_COLOR_MS),
        )
    val titleStyle = MaterialTheme.typography.titleLarge
    val autoSize =
        remember(titleStyle.fontSize) {
            OneLineThenWrap(minFontSize = TITLE_MIN_SP.sp, maxFontSize = titleStyle.fontSize)
        }

    Surface(color = containerColor) {
        Row(
            modifier =
                Modifier.fillMaxWidth()
                    .windowInsetsPadding(TopAppBarDefaults.windowInsets)
                    .heightIn(min = TopAppBarDefaults.TopAppBarExpandedHeight)
                    .padding(horizontal = TOP_BAR_HORIZONTAL_PADDING),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            CompositionLocalProvider(
                LocalContentColor provides colors.navigationIconContentColor,
                content = navigationIcon,
            )
            Text(
                text = title,
                style = titleStyle,
                color = colors.titleContentColor,
                autoSize = autoSize,
                modifier =
                    Modifier.weight(1f)
                        .padding(horizontal = TITLE_INSET, vertical = TITLE_VERTICAL_PADDING)
                        .semantics { heading() },
            )
            CompositionLocalProvider(LocalContentColor provides colors.actionIconContentColor) {
                Row(verticalAlignment = Alignment.CenterVertically, content = actions)
            }
        }
    }
}

/**
 * The largest size, down to [minFontSize], at which the text holds on one line, as
 * [TextAutoSize.StepBased] would pick. Where no size does, the smallest, over as many lines as it
 * takes: a title is cut by no ellipsis and by no line it is not given.
 */
private data class OneLineThenWrap(val minFontSize: TextUnit, val maxFontSize: TextUnit) :
    TextAutoSize {
    override fun TextAutoSizeLayoutScope.getFontSize(
        constraints: Constraints,
        text: AnnotatedString,
    ): TextUnit {
        var size = maxFontSize.value
        while (size > minFontSize.value) {
            val layout = performLayout(constraints, text, size.sp)
            if (layout.lineCount == 1 && !layout.didOverflowWidth) return size.sp
            size -= 1f
        }
        return minFontSize
    }
}

// The size of a body text: a title smaller than what it heads would no longer read as one.
private const val TITLE_MIN_SP = 16
// Material's small top bar with a navigation icon: the row's own padding, and the title's padding
// past the icon, which puts the title 56 dp from the edge.
private val TOP_BAR_HORIZONTAL_PADDING = 4.dp
private val TITLE_INSET = 4.dp
private val TITLE_VERTICAL_PADDING = 8.dp
private const val OVERLAP_THRESHOLD = 0.01f
private const val CONTAINER_COLOR_MS = 200
