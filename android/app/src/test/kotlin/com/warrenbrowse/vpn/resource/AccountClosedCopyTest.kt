package com.warrenbrowse.vpn.resource

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.test.assertEquals
import kotlin.test.assertTrue
import org.junit.jupiter.api.Test
import org.w3c.dom.Element

/**
 * The words the login screen says after an `account_closed` logout, under the key every platform
 * shares: the product's English and French, and a translation in every shipped locale.
 */
class AccountClosedCopyTest {

    @Test
    fun `the default locale carries the product's words`() {
        assertEquals(ENGLISH, accountClosed(File(resDir(), "values/strings.xml")))
    }

    @Test
    fun `the French locale carries the product's words`() {
        assertEquals(FRENCH, accountClosed(File(resDir(), "values-fr/strings.xml")))
    }

    @Test
    fun `every shipped locale translates it`() {
        val locales =
            resDir()
                .listFiles { file -> file.isDirectory && file.name.startsWith("values-") }
                .orEmpty()
                .map { File(it, "strings.xml") }
                .filter { it.isFile }
        assertTrue(locales.isNotEmpty())
        val missing = locales.filter { accountClosed(it).isNullOrBlank() }.map { it.parent }
        assertTrue(missing.isEmpty(), "account_closed missing in $missing")
    }

    /** The body of `account_closed` in [file], resource escapes undone. */
    private fun accountClosed(file: File): String? {
        val document =
            DocumentBuilderFactory.newInstance().newDocumentBuilder().parse(file).documentElement
        val nodes = document.getElementsByTagName("string")
        return (0 until nodes.length)
            .map { nodes.item(it) as Element }
            .firstOrNull { it.getAttribute("name") == "account_closed" }
            ?.textContent
            ?.replace("\\'", "'")
    }

    private fun resDir(): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            val candidate = File(dir, RES_PATH)
            if (candidate.isDirectory) return candidate
            dir = dir.parentFile
        }
        error("could not locate $RES_PATH from ${File("").absolutePath}")
    }

    private companion object {
        const val RES_PATH = "lib/ui/resource/src/main/res"
        const val ENGLISH =
            "This account moved to another recovery phrase. " +
                "Sign in with the new phrase to keep using Warren."
        const val FRENCH =
            "Ce compte a été déplacé vers une autre phrase de récupération. " +
                "Connectez-vous avec la nouvelle phrase pour continuer à utiliser Warren."
    }
}
