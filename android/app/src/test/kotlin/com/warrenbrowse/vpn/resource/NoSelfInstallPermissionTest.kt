package com.warrenbrowse.vpn.resource

import java.io.File
import javax.xml.parsers.DocumentBuilderFactory
import kotlin.test.assertEquals
import org.junit.jupiter.api.Test
import org.w3c.dom.Element

/**
 * The app installs no package: Google Play's Device and Network Abuse policy forbids an app it
 * distributes to update itself by any means but Play, and `REQUEST_INSTALL_PACKAGES` is the
 * permission that would let it. No module asks for it today, so the shared manifest strips it from
 * the merge, which keeps a library that declares it from slipping it into every build.
 */
class NoSelfInstallPermissionTest {

    @Test
    fun `the shared manifest strips the install-packages permission from the merge`() {
        val removed =
            usesPermissions(File(androidRoot(), MAIN_MANIFEST))
                .filter { it.getAttribute("tools:node") == "remove" }
                .map { it.getAttribute("android:name") }

        assertEquals(true, INSTALL_PACKAGES in removed, "removed from the merge: $removed")
    }

    private fun usesPermissions(manifest: File): List<Element> {
        val nodes =
            DocumentBuilderFactory.newInstance()
                .newDocumentBuilder()
                .parse(manifest)
                .documentElement
                .getElementsByTagName("uses-permission")
        return (0 until nodes.length).map { nodes.item(it) as Element }
    }

    private fun androidRoot(): File {
        var dir: File? = File("").absoluteFile
        while (dir != null) {
            if (File(dir, MAIN_MANIFEST).isFile) return dir
            dir = dir.parentFile
        }
        error("could not locate $MAIN_MANIFEST from ${File("").absolutePath}")
    }

    private companion object {
        const val MAIN_MANIFEST = "app/src/main/AndroidManifest.xml"
        const val INSTALL_PACKAGES = "android.permission.REQUEST_INSTALL_PACKAGES"
    }
}
