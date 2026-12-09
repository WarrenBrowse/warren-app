package com.warrenbrowse.vpn.lib.ui.component

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test

/**
 * The first run speaks to the user in one register: the privacy screen, the welcome screen and
 * every onboarding step after it say Sie in German, as the recovery phrase screens between them
 * and the desktop and iOS onboarding do. A du on the welcome screen above a Sie on the phrase
 * screen reads as two apps.
 */
class OnboardingCopyTest {
    @Test
    fun `every German string of the onboarding addresses the user as Sie`() {
        val onboarding =
            catalogStrings("values-de").filter { (name, _) ->
                ONBOARDING_PREFIXES.any(name::startsWith)
            }

        val informal =
            onboarding
                .filter { (_, text) -> INFORMAL_GERMAN.containsMatchIn(text) }
                .map { (name, _) -> name }

        assertTrue(onboarding.size >= MIN_ONBOARDING_STRINGS, "${onboarding.size} strings read")
        assertEquals(emptyList<String>(), informal)
    }

    private companion object {
        // The privacy screen, the onboarding steps and the beta dialog they open, the sign-in
        // notices of the wallet screen, and the out-of-time screen an unfunded wallet lands on.
        val ONBOARDING_PREFIXES =
            listOf("privacy_disclaimer_", "onboarding_", "beta_dialog_", "login_", "out_of_time_")
        const val MIN_ONBOARDING_STRINGS = 40
    }
}
