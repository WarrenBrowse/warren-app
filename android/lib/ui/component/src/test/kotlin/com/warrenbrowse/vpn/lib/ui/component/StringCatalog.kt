package com.warrenbrowse.vpn.lib.ui.component

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import org.junit.jupiter.api.Assertions.assertTrue
import org.w3c.dom.Element

// What the copy tests share: the shipped string catalogs, read as name and text pairs.

/** The strings of one `values*` catalog, by name. */
internal fun catalogStrings(values: String): List<Pair<String, String>> {
    val catalog = File(RESOURCES, "$values/strings.xml")
    assertTrue(catalog.exists(), "the catalog is read from ${catalog.path}")
    return STRING.findAll(catalog.readText())
        .map { it.groupValues[1] to it.groupValues[2] }
        .toList()
}

/**
 * Every text of one `values*` catalog, the plurals and arrays included, by name, with any markup
 * inside a string read as its text.
 */
internal fun catalogTexts(values: String): List<Pair<String, String>> {
    val catalog = File(RESOURCES, "$values/strings.xml")
    assertTrue(catalog.exists(), "the catalog is read from ${catalog.path}")
    val root =
        DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(catalog).documentElement
    return root.childElements().flatMap { resource ->
        val name = resource.getAttribute("name")
        when (resource.tagName) {
            "string" -> listOf(name to resource.textContent)
            "plurals",
            "string-array" ->
                resource.childElements().mapIndexed { index, item ->
                    val which = item.getAttribute("quantity").ifEmpty { index.toString() }
                    "$name[$which]" to item.textContent
                }
            else -> emptyList()
        }
    }
}

private fun Element.childElements(): List<Element> =
    (0 until childNodes.length).map { childNodes.item(it) }.filterIsInstance<Element>()

// Gradle runs a module's unit tests from the module directory.
private const val RESOURCES = "../resource/src/main/res"
private val STRING = Regex("""<string name="([a-z0-9_]+)"[^>]*>([^<]*)</string>""")
