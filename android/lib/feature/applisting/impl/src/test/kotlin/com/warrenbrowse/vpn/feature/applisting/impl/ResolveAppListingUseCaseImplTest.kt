package com.warrenbrowse.vpn.feature.applisting.impl

import android.content.res.Resources
import com.warrenbrowse.vpn.lib.model.PackageName
import com.warrenbrowse.vpn.lib.ui.resource.R
import io.mockk.every
import io.mockk.mockk
import kotlin.test.assertEquals
import kotlin.test.assertNull
import org.junit.jupiter.api.Test

class ResolveAppListingUseCaseImplTest {

    private val mockResources: Resources = mockk()

    @Test
    fun `the Play build opens the store app and falls back to the Play web listing`() {
        // Arrange
        val useCase = createUseCase(isPlayBuild = true, isStoreInstall = false)

        // Act
        val result = useCase()

        // Assert
        assertEquals(MARKET_URI, result.listingUri)
        assertEquals(PLAY_WEB_URI, result.fallbackUri)
        assertEquals(MARKET_ERROR, result.errorMessage)
    }

    @Test
    fun `when store install should return market uri`() {
        // Arrange
        val useCase = createUseCase(isPlayBuild = false, isStoreInstall = true)

        // Act
        val result = useCase()

        // Assert
        assertEquals(MARKET_URI, result.listingUri)
        assertEquals(MARKET_ERROR, result.errorMessage)
    }

    @Test
    fun `a sideloaded build opens its download page and nothing else`() {
        // Arrange
        val useCase = createUseCase(isPlayBuild = false, isStoreInstall = false)

        // Act
        val result = useCase()

        // Assert
        assertEquals(DOWNLOAD_URL, result.listingUri)
        assertNull(result.fallbackUri)
        assertEquals(BROWSER_ERROR, result.errorMessage)
    }

    private fun createUseCase(
        isPlayBuild: Boolean,
        isStoreInstall: Boolean,
    ): ResolveAppListingUseCaseImpl {
        every { mockResources.getString(R.string.market_uri, PACKAGE_NAME.value) } returns
            MARKET_URI
        every { mockResources.getString(R.string.play_web_listing_uri, PACKAGE_NAME.value) } returns
            PLAY_WEB_URI
        every { mockResources.getString(R.string.download_url) } returns DOWNLOAD_URL
        every { mockResources.getString(R.string.uri_market_app_not_found) } returns MARKET_ERROR
        every { mockResources.getString(R.string.uri_browser_app_not_found) } returns BROWSER_ERROR

        return ResolveAppListingUseCaseImpl(
            resources = mockResources,
            packageName = PACKAGE_NAME,
            isPlayBuild = isPlayBuild,
            installSourceProvider = InstallSourceProvider { isStoreInstall },
        )
    }

    companion object {
        private val PACKAGE_NAME = PackageName("com.warrenbrowse.vpn")
        private const val MARKET_URI = "market://details?id=com.warrenbrowse.vpn"
        private const val PLAY_WEB_URI =
            "https://play.google.com/store/apps/details?id=com.warrenbrowse.vpn"
        private const val DOWNLOAD_URL = "https://warren.ro/telecharger"
        private const val MARKET_ERROR = "No Android app store installed, could not open link"
        private const val BROWSER_ERROR = "No browser app installed, could not open link"
    }
}
