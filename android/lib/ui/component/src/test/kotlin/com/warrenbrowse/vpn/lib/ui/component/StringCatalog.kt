package com.warrenbrowse.vpn.lib.ui.component

import java.io.File
import org.junit.jupiter.api.Assertions.assertTrue

// What the copy tests share: the shipped string catalogs, read as name and text pairs, and the
// German forms that address the user as du.

/** The strings of one `values*` catalog, by name. */
internal fun catalogStrings(values: String): List<Pair<String, String>> {
    val catalog = File(RESOURCES, "$values/strings.xml")
    assertTrue(catalog.exists(), "the catalog is read from ${catalog.path}")
    return STRING.findAll(catalog.readText()).map { it.groupValues[1] to it.groupValues[2] }.toList()
}

/**
 * The informal pronouns, the verb forms that go with du, and the informal imperatives these
 * screens would use. Every German screen of the app's first run speaks to the user as Sie.
 */
internal val INFORMAL_GERMAN =
    Regex(
        """\b(du|dich|dir|dein|deine|deinen|deinem|deiner|deines|""" +
            """hast|bist|kannst|willst|musst|möchtest|""" +
            """gib|tippe|teile|speichere|bestätige|versuche|sichere|prüfe|überprüfe|schreibe|""" +
            """bewahre|wähle|verbinde|leite|richte|kaufe|starte|aktiviere|öffne|melde|warte|""" +
            """wende|lies|kopiere|entferne|schalte|trenne)\b""",
        RegexOption.IGNORE_CASE,
    )

// Gradle runs a module's unit tests from the module directory.
private const val RESOURCES = "../resource/src/main/res"
private val STRING = Regex("""<string name="([a-z0-9_]+)"[^>]*>([^<]*)</string>""")
