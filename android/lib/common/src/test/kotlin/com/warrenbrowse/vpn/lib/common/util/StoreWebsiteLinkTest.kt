package com.warrenbrowse.vpn.lib.common.util

import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures.cases
import com.warrenbrowse.vpn.fixtures.ClientRulesFixtures.string
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test

/**
 * The website links the Play build opens, replayed from
 * `fixtures/client-rules/store_website_links.json`, the file the iOS reader replays for the App
 * Store build.
 */
class StoreWebsiteLinkTest {

    private val cases = ClientRulesFixtures.load("store_website_links.json").cases("cases")

    @Test
    fun `the Play build opens every website link with the site navigation hidden, and no other link`() {
        assertTrue(cases.size >= 20, "only ${cases.size} cases reached this reader")
        for (case in cases) {
            val url = case.string("url")
            assertEquals(
                case.string("store_build"),
                url.appendHideNavOnPlayBuild(isPlayBuild = true),
                case.string("name"),
            )
        }
    }

    @Test
    fun `a build outside the store opens every link as written`() {
        for (case in cases) {
            val url = case.string("url")
            assertEquals(
                url,
                url.appendHideNavOnPlayBuild(isPlayBuild = false),
                case.string("name"),
            )
        }
    }
}
