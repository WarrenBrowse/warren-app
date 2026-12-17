package com.warrenbrowse.vpn.test.arch

import com.lemonappdev.konsist.api.Konsist
import com.lemonappdev.konsist.api.verify.assertTrue
import org.junit.jupiter.api.Test

/**
 * The store build may open no checkout (Play Payments policy), and the launcher is where that is
 * refused. A screen that minted its own purchase claim would open the checkout past that refusal.
 */
class PurchaseEntryPointTest {
    @Test
    fun `ensure only the checkout launcher starts a purchase`() =
        Konsist.scopeFromProduction()
            .files
            .filter { it.text.contains("PurchaseClaim.mint(") }
            .assertTrue { it.name == "CheckoutLauncher" }
}
