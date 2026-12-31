package dev.h82.evenrealities

import dev.h82.evenrealities.bindings.DeviceRole
import dev.h82.evenrealities.bindings.SessionDiagnostic
import org.junit.Assert.*
import org.junit.Test

class AuthDiagnosticTest {
    @Test fun onlyAuthLabelsSurviveAndHexIsAlwaysRedacted() {
        val entries = listOf(
            SessionDiagnostic("G2_AUTH_TX", DeviceRole.G2_RIGHT, 1u, "private-auth", 12u, 2u),
            SessionDiagnostic("R1_PAIR_AUTH_TX", DeviceRole.R1, 2u, "private-pair", 8u, 1u),
            SessionDiagnostic("G2_BRIGHTNESS_TX", DeviceRole.G2_RIGHT, 2u, "private-brightness", 8u, 1u),
            SessionDiagnostic("G2_SILENT_TX", DeviceRole.G2_RIGHT, 2u, "private-silent", 8u, 1u),
            SessionDiagnostic("G2_WEAR_TX", DeviceRole.G2_RIGHT, 2u, "private-wear", 8u, 1u),
            SessionDiagnostic("G2_SETTING_INFO_RX", DeviceRole.G2_RIGHT, 2u, "private-reply", 8u, 1u),
            SessionDiagnostic("R1_DFU_REJECTED", DeviceRole.R1, 2u, "private-ring", 0u, 0u),
            SessionDiagnostic("OTHER", DeviceRole.R1, 2u, "private-payload", 8u, 1u),
        )
        val safe = safeSessionDiagnostics(entries)
        assertEquals(listOf("G2_AUTH_TX", "R1_PAIR_AUTH_TX", "G2_BRIGHTNESS_TX", "G2_SILENT_TX", "G2_WEAR_TX", "G2_SETTING_INFO_RX", "R1_DFU_REJECTED"), safe.map { it.label })
        assertTrue(safe.all { it.hex == "[redacted]" })
        assertFalse(safe.toString().contains("private"))
    }
}
