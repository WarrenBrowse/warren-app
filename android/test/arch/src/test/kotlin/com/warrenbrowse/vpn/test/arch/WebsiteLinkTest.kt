package com.warrenbrowse.vpn.test.arch

import com.lemonappdev.konsist.api.Konsist
import com.lemonappdev.konsist.api.verify.assertFalse
import com.lemonappdev.konsist.api.verify.assertTrue
import java.io.File
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test

/**
 * The Play build opens every website link with `hide_nav` (`appendHideNavOnPlayBuild`), so that the
 * site paints none of its chrome, which links the pricing page. The activity that hosts every
 * screen applies it to whatever it starts, dialogs included; a screen that marked a link itself, or
 * opened one from outside that activity, would sit outside the rule.
 */
class WebsiteLinkTest {
    @Test
    fun `ensure every activity marks the links it starts`() {
        val activities =
            Konsist.scopeFromProduction().classes().filter {
                it.hasParentWithName(
                    "AppCompatActivity",
                    "FragmentActivity",
                    "ComponentActivity",
                    "Activity",
                )
            }

        assertTrue(activities.isNotEmpty(), "no activity hosts the screens")
        activities.assertTrue { activity ->
            activity.functions().any {
                it.name == "startActivity" &&
                    it.hasOverrideModifier &&
                    it.text.contains("appendHideNavOnPlayBuild(")
            }
        }
    }

    @Test
    fun `ensure no screen marks a website link itself`() =
        Konsist.scopeFromProduction()
            .files
            .filter { it.text.contains("appendHideNavOnPlayBuild(") }
            .assertTrue { it.name == "StoreWebsiteLink" || it.name == "MainActivity" }

    @Test
    fun `ensure no website link is opened from outside the activity`() {
        val websiteLinks = websiteLinkResources()

        assertTrue(websiteLinks.size >= 5, "only $websiteLinks read as website links")
        Konsist.scopeFromProduction()
            .files
            .filter { file -> websiteLinks.any { file.text.contains("R.string.$it") } }
            .assertFalse { file ->
                OUTSIDE_THE_ACTIVITY.any { file.text.contains(it) }
            }
    }

    /** The string resources whose value is a page of the website, in the prod flavor. */
    private fun websiteLinkResources(): List<String> {
        val strings =
            File(androidDir(), "lib/ui/resource/src/main/res/values/strings_non_translatable.xml")
        return WEBSITE_LINK_RESOURCE.findAll(strings.readText()).map { it.groupValues[1] }.toList()
    }

    private fun androidDir(): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            if (File(dir, "lib/ui/resource").isDirectory) return dir
            dir = dir.parentFile
        }
        error("could not locate the android project from ${File("").absolutePath}")
    }

    private companion object {
        val WEBSITE_LINK_RESOURCE =
            Regex("""<string name="([a-z_]+)"[^>]*>https://(?:[a-z.]+\.)?warren\.ro[/<]""")
        val OUTSIDE_THE_ACTIVITY =
            listOf("PendingIntent", "applicationContext", "FLAG_ACTIVITY_NEW_TASK")
    }
}
