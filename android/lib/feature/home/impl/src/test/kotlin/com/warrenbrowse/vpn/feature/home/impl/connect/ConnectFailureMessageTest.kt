package com.warrenbrowse.vpn.feature.home.impl.connect

import com.warrenbrowse.vpn.lib.repository.ConnectFailure
import com.warrenbrowse.vpn.lib.ui.resource.R
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Test

class ConnectFailureMessageTest {
    @Test
    fun `a catalogue with no exit to dial says no server is available, not a generic error`() {
        assertEquals(
            R.string.connect_no_server_available,
            connectFailureMessage(ConnectFailure.NoRelayAvailable),
        )
        assertEquals(R.string.error_occurred, connectFailureMessage(ConnectFailure.WalletRead))
    }
}
